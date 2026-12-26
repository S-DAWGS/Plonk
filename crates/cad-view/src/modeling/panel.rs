//! The toolbar, the status bar hints and the tool options panel on the right.
use super::*;
use crate::files::AutosaveStatus;

fn recovery_copy_age(at: std::time::Instant) -> String {
    let minutes = at.elapsed().as_secs() / 60;
    if minutes == 0 {
        "<1 min ago".into()
    } else {
        format!("{minutes} min ago")
    }
}

fn measurement_tsv(from: Point, to: Point) -> String {
    let [dx, dy, dz] = std::array::from_fn(|i| to[i] - from[i]);
    format!("{:.3}\t{dx:.3}\t{dy:.3}\t{dz:.3}", distance(from, to))
}

fn copy_measurement(ui: &mut egui::Ui, points: Option<(Point, Point)>) {
    let id = ui.make_persistent_id("copied measurement");
    let Some((from, to)) = points else {
        ui.data_mut(|data| data.remove::<(Point, Point)>(id));
        return;
    };
    let copied = ui.data(|data| data.get_temp::<(Point, Point)>(id)) == Some((from, to));
    if ui.small_button(if copied { "Copied" } else { "Copy" })
        .on_hover_text("Copy distance and signed X, Y and Z offsets in mm")
        .clicked()
    {
        ui.output_mut(|output| output.copied_text = measurement_tsv(from, to));
        ui.data_mut(|data| data.insert_temp(id, (from, to)));
        ui.ctx().request_repaint();
    }
}

impl Modeling {
    /// The extrusion's operation picker, and for Join, Cut or Intersect the body
    /// it works on. The preview and Apply below the tool cover the result.
    fn extrude_op_ui(&mut self, ui: &mut egui::Ui, doc: &Document) {
        ui.horizontal_wrapped(|ui| {
            for op in ExtrudeOp::ALL {
                ui.selectable_value(&mut self.extrude_op, op, op.label());
            }
        });
        if self.extrude_op.boolean().is_none() {
            return;
        }
        let name = |id: BodyId| {
            let name = doc.body_info(id).name;
            // Bodies can share a name: number the repeats so each can be told apart.
            let same = doc.ids().filter(|&other| doc.body_info(other).name == name).count();
            match doc.index_of(id) {
                Some(index) if same > 1 => format!("{name} · #{}", index + 1),
                _ => name,
            }
        };
        let chosen = self.extrude_target(doc);
        egui::ComboBox::from_label("Body")
            .selected_text(chosen.map_or_else(|| "None in the way".to_string(), name))
            .show_ui(ui, |ui| {
                for id in doc.ids() {
                    if doc.is_body_shown(id) && !doc.is_body_locked(id) {
                        ui.selectable_value(&mut self.extrude_target, Some(id), name(id));
                    }
                }
            });
        // No body to work on, or the shape can't be set up: the preview can't say why.
        if let Some(Err(e)) = self.extrude_operation(doc) {
            ui.colored_label(Color32::LIGHT_RED, e);
        }
    }

    pub(super) fn hint_text(&self) -> &'static str {
        if self.typing() {
            return "Type exact values  ·  Tab next value  ·  Enter or click to apply  ·  Esc cancels";
        }
        match self.tool {
            Tool::ProfileSolid => self.shape_tool.as_ref().unwrap().hint(),
            Tool::Select => "Click to select  ·  Drag to orbit  ·  Scroll to zoom  ·  G grid  ·  Hold Shift to place freely",
            Tool::Rectangle => "Click the first corner, on a body's face or the ground  ·  Hold Shift to place freely",
            Tool::Corner { .. } | Tool::FaceCorner { .. } => "Click the opposite corner  ·  Esc to cancel",
            Tool::Extrude { .. } => "Move vertically and click to extrude  ·  Tab to type dimensions",
            Tool::PickFace => "Drag any flat face to push or pull it",
            Tool::DragFace { .. } => "Release to apply  ·  Tab to type the distance  ·  Esc to cancel",
            Tool::HolePick => "Click a planar face to place a round hole",
            Tool::Hole(_) => "Click to reposition, or enter the centre  ·  Enter to drill",
            Tool::FilletPick { .. } if self.chamfer => "Click a highlighted straight edge to bevel",
            Tool::FilletPick { .. } => "Click a highlighted straight edge",
            Tool::Fillet { .. } if self.chamfer => "Drag the handle or press Tab to type the distance  ·  Shift-click more edges  ·  Enter to apply",
            Tool::Fillet { .. } => "Drag the handle or press Tab to type the radius  ·  Shift-click more edges  ·  Enter to apply",
            Tool::PushFace { .. } => "Release to apply  ·  Hold Shift to move freely  ·  Tab to type",
            Tool::OffsetSolidPick => "Click a box or cylinder (pulled sides are fine)",
            Tool::OffsetSolid { .. } => "Tab to type the offset  ·  Enter to apply  ·  Esc cancels",
            Tool::OffsetOutline { picked: false } => "Click inside a closed sketch shape",
            Tool::OffsetOutline { picked: true } => "Set the distance (+ outside, − inside)  ·  Enter to add  ·  Click another shape to change",
            Tool::FacePointPick { offset: false } => "Click the face to delete (fillets, holes, bosses…)",
            Tool::FacePointPick { offset: true } => "Press on a face and drag; the faces around it follow",
            Tool::RemoveFace { .. } => "Enter to delete the face  ·  Click another face to change",
            Tool::OffsetFace { .. } => "Release to apply  ·  Hold Shift to move freely",
            Tool::SketchRect { start: None, .. } => "Click a corner, on a flat face or the ground",
            Tool::SketchRect { .. } => "Click the opposite corner",
            Tool::SketchPolygon { centre: None, .. } => "Click the centre, on a flat face or the ground",
            Tool::SketchPolygon { .. } => "Click a corner (set the number of sides in the panel)",
            Tool::PatternPick => "Click the body to mirror or repeat",
            Tool::SketchSpline { plane: None } => "Click the first point, on a flat face or the ground",
            Tool::SketchSpline { .. } => "Click more points  ·  First point closes it  ·  Enter to finish",
            Tool::Trim { .. } => "Click the piece of a sketch curve to cut away",
            Tool::RoundCorner => "Click where two sketch lines meet  ·  Set the radius in the panel",
            Tool::DragHandle { .. } => "Release to place the point",
            Tool::SplitPick => "Click the body to split",
            Tool::Split { .. } => "Choose the plane  ·  Enter to split",
            Tool::DraftPick => "Click a flat side face to tilt",
            Tool::Draft { .. } => "Set the angle  ·  Enter to apply",
            Tool::Pattern { .. } => "Choose Mirror, Row or Circle and its settings  ·  Enter to apply",
            Tool::ShellPick => "Click the flat face to leave open",
            Tool::Shell { .. } => "Set the wall thickness  ·  Enter to apply  ·  Click another face to change",
            Tool::ExtrudePick => "Click inside a closed sketch shape to extrude it",
            Tool::SketchExtrude { .. } => "Move along the arrow or type a distance  ·  Click or Enter to extrude",
            Tool::SketchLine { plane: None } => "Click the first point, on a flat face or the ground",
            Tool::SketchLine { .. } => "Click the next point  ·  First point closes  ·  Enter to finish",
            Tool::SketchCircle { centre: None, .. } => "Click the centre, on a flat face or the ground",
            Tool::SketchCircle { .. } => "Click a point on the circle, or type the radius",
            Tool::SketchArc { centre: None, .. } => "Click the arc's centre",
            Tool::SketchArc { start: None, .. } => "Click where the arc starts",
            Tool::SketchArc { .. } => "Click where the arc ends (counter-clockwise)",
            Tool::TransformPick { rotate: false } => "Click the body to move",
            Tool::TransformPick { rotate: true } => "Click the body to turn",
            Tool::PlaceOnFace { .. } => "Point at a flat face on another body  ·  Click to place  ·  Shift toggles snap",
            Tool::Move { .. } | Tool::Rotate { .. } if self.grip_drag.is_some() => "Release to apply  ·  Hold Shift to move freely",
            Tool::Move { .. } => "Drag an arrow or a square, or press Tab to type offsets  ·  Click another body to switch",
            Tool::Rotate { .. } => "Drag a ring (15° steps, Shift: free), or press Tab to type an angle",
            Tool::Measure { first: None, .. } => "Click a point: corners, edge middles, centres and faces snap",
            Tool::Measure { second: None, .. } => "Click the second point",
            Tool::Measure { .. } => "Click to start a new measurement  ·  Esc to finish",
            Tool::CombinePick { first: None } => "Click the body to keep",
            Tool::CombinePick { .. } => "Click the body to combine with it",
            Tool::Combine { .. } => "Choose Union, Subtract or Intersect  ·  Enter to apply",
        }
    }

    pub fn toolbar(
        &mut self,
        ctx: &egui::Context,
        simulation: bool,
        animation: bool,
        print: bool,
        sidebars: [bool; 2],
        history: [bool; 2],
    ) -> ToolbarControls {
        use crate::theme::Icon;
        let [layers, inspector] = sidebars;
        let [can_undo, can_redo] = history;
        let mut controls = ToolbarControls::default();
        egui::TopBottomPanel::top("tools")
            .show_separator_line(false)
            .frame(crate::theme::toolbar_frame(ctx))
            .show(ctx, |ui| {
                let (bar, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 34.),
                    egui::Sense::hover(),
                );
                let layout = |direction| {
                    egui::Layout::from_main_dir_and_cross_align(direction, egui::Align::Center)
                };
                ui.allocate_ui_at_rect(bar, |ui| {
                    ui.with_layout(layout(egui::Direction::LeftToRight), |ui| {
                        controls.layers = Icon::Sidebar
                            .button(ui, "Layers", layers, false)
                            .on_hover_text(if layers { "Hide layers" } else { "Show layers" })
                            .clicked();
                        ui.add_space(8.);
                        for (icon, title, key, enabled, action) in [
                            (Icon::Undo, "Undo", "⌘Z", can_undo, Request::Undo),
                            (Icon::Redo, "Redo", "⇧⌘Z", can_redo, Request::Redo),
                        ] {
                            let clicked = ui
                                .add_enabled_ui(enabled, |ui| {
                                    icon.button(ui, title, false, false)
                                        .on_hover_text(format!("{title} · {key}"))
                                        .clicked()
                                })
                                .inner;
                            if clicked {
                                self.ask(action);
                            }
                        }
                        #[cfg(not(target_os = "macos"))]
                        ui.menu_button("File", |ui| {
                            use crate::menu_commands::{EXPORTS, IMPORTS};
                            for (label, action) in [
                                ("New from Template…", Request::NewFromTemplate),
                                ("Open…", Request::Open),
                                ("Save", Request::Save),
                                ("Save As…", Request::SaveAs),
                                ("Import STEP…", Request::ImportStep),
                                ("Import STL…", Request::ImportStl),
                                ("Export STL…", Request::ExportStl),
                                ("Export 3MF…", Request::Export3mf),
                                ("Export Parts Report (CSV)…", Request::ExportPartsReport),
                                ("Export STEP…", Request::ExportStep),
                            ] {
                                if ui.button(label).clicked() {
                                    self.ask(action);
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            for (title, table) in [("Import", IMPORTS), ("Export", EXPORTS)] {
                                ui.menu_button(title, |ui| {
                                    for &(label, action) in table {
                                        if ui.button(label).clicked() {
                                            self.ask(action);
                                            ui.close_menu();
                                        }
                                    }
                                });
                            }
                        });
                    });
                });
                let center = egui::Rect::from_center_size(bar.center(), egui::vec2(346., 34.));
                ui.allocate_ui_at_rect(center, |ui| {
                    ui.with_layout(layout(egui::Direction::LeftToRight), |ui| {
                        egui::Frame::none()
                            .fill(ui.visuals().faint_bg_color)
                            .rounding(9.)
                            .inner_margin(3.)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 2.;
                                let current = if print {
                                    Request::PrintWorkspace
                                } else if animation {
                                    Request::Animate
                                } else {
                                    Request::Simulation
                                };
                                for (label, active, action) in [
                                    ("Model", !simulation && !animation && !print, current),
                                    ("Simulate", simulation, Request::Simulation),
                                    ("Animate", animation, Request::Animate),
                                    ("3D Print", print, Request::PrintWorkspace),
                                ] {
                                    let text = egui::RichText::new(label).color(if active {
                                        Color32::WHITE
                                    } else {
                                        ui.visuals().weak_text_color()
                                    });
                                    let fill = if active {
                                        Color32::from_rgb(83, 85, 93)
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    let button = egui::Button::new(text)
                                        .fill(fill)
                                        .min_size(egui::vec2(82., 24.));
                                    if ui.add(button).clicked() && !active {
                                        self.ask(action);
                                    }
                                }
                            });
                    });
                });
                ui.allocate_ui_at_rect(bar, |ui| {
                    ui.with_layout(layout(egui::Direction::RightToLeft), |ui| {
                        controls.inspector = ui
                            .add_enabled_ui(!simulation && !self.active(), |ui| {
                                Icon::Inspector
                                    .button(ui, "Inspector", inspector, false)
                                    .on_hover_text(if inspector {
                                        "Hide inspector"
                                    } else {
                                        "Show inspector"
                                    })
                                    .clicked()
                            })
                            .inner;
                        if Icon::Search
                            .button(ui, "Commands", false, false)
                            .on_hover_text("Search commands · ⌘K")
                            .clicked()
                        {
                            self.ask(Request::CommandPalette);
                        }
                        ui.add_space(8.);
                        ui.menu_button("Canvas", |ui| {
                            ui.set_min_width(170.);
                            ui.toggle_value(&mut self.grid, "Show grid");
                            ui.toggle_value(&mut self.snap.on, "Snap to grid");
                            ui.separator();
                            egui::ComboBox::from_id_source("snap step")
                                .selected_text(format!("{} mm", self.snap.step))
                                .show_ui(ui, |ui| {
                                    for step in SNAP_STEPS {
                                        ui.selectable_value(
                                            &mut self.snap.step,
                                            step,
                                            format!("{step} mm"),
                                        );
                                    }
                                })
                                .response
                                .on_hover_text("Snap step");
                            ui.separator();
                            let mut touch = crate::theme::touch_mode(ctx);
                            if ui
                                .checkbox(&mut touch, "Touch mode")
                                .on_hover_text("Bigger buttons, an on-screen key bar and a number pad, for fingers and Apple Pencil")
                                .changed()
                            {
                                crate::theme::set_touch_mode(ctx, touch);
                            }
                            ui.separator();
                            ui.label("Panel opacity");
                            let mut percent = crate::theme::panel_opacity(ctx) * 100.;
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut percent,
                                        crate::theme::MIN_OPACITY * 100. ..=100.,
                                    )
                                    .step_by(1.)
                                    .suffix("%"),
                                )
                                .on_hover_text("100% is solid. Lower lets the model show through the panels.")
                                .changed()
                            {
                                crate::theme::set_panel_opacity(ctx, percent / 100.);
                            }
                        });
                    });
                });
            });
        controls
    }

    /// The tool running now, as the command that starts it (for the shelf).
    pub fn active_action(&self) -> Option<crate::commands::Action> {
        use crate::commands::Action as A;
        Some(match self.tool {
            Tool::Select => A::Select,
            Tool::SketchLine { .. } => A::Line,
            Tool::SketchCircle { .. } => A::Circle,
            Tool::SketchArc { .. } => A::Arc,
            Tool::SketchRect { .. } => A::SketchRectangle,
            Tool::SketchPolygon { .. } => A::Polygon,
            Tool::SketchSpline { .. } => A::Spline,
            Tool::Trim { .. } => A::Trim,
            Tool::RoundCorner => A::Corner,
            Tool::OffsetSolidPick | Tool::OffsetSolid { .. } => A::OffsetSolid,
            Tool::OffsetOutline { .. } => A::OffsetOutline,
            Tool::ExtrudePick | Tool::SketchExtrude { .. } => A::Extrude,
            Tool::Rectangle | Tool::Corner { .. } | Tool::FaceCorner { .. } | Tool::Extrude { .. } => A::Rectangle,
            Tool::PickFace | Tool::DragFace { .. } | Tool::PushFace { .. } => A::Pull,
            Tool::HolePick | Tool::Hole(_) => A::Hole,
            Tool::FilletPick { .. } | Tool::Fillet { .. } if self.chamfer => A::Chamfer,
            Tool::FilletPick { .. } | Tool::Fillet { .. } => A::Fillet,
            Tool::ShellPick | Tool::Shell { .. } => A::Shell,
            Tool::PatternPick | Tool::Pattern { .. } => A::Pattern,
            Tool::SplitPick | Tool::Split { .. } => A::Split,
            Tool::DraftPick | Tool::Draft { .. } => A::Draft,
            Tool::FacePointPick { offset: true } | Tool::OffsetFace { .. } => A::OffsetFace,
            Tool::FacePointPick { offset: false } | Tool::RemoveFace { .. } => A::DeleteFace,
            Tool::TransformPick { rotate: false } | Tool::Move { .. } | Tool::PlaceOnFace { .. } => A::Move,
            Tool::TransformPick { rotate: true } | Tool::Rotate { .. } => A::Rotate,
            Tool::CombinePick { .. } | Tool::Combine { .. } => A::Combine,
            Tool::Measure { .. } => A::Measure,
            Tool::ProfileSolid => match self.shape_tool.as_ref()?.kind() {
                ShapeKind::Revolve => A::Revolve,
                ShapeKind::Loft => A::Loft,
                ShapeKind::Sweep => A::Sweep,
                ShapeKind::Pipe => A::Pipe,
                ShapeKind::DripLip => A::DripLip,
            },
            Tool::DragHandle { .. } => return None,
        })
    }

    pub(crate) fn status_bar(
        &self,
        ctx: &egui::Context,
        preview_error: Option<&str>,
        autosave: &AutosaveStatus,
    ) -> bool {
        let mut open_recovery = false;
        egui::TopBottomPanel::bottom("status")
            .show_separator_line(false)
            .frame(crate::theme::status_frame(ctx))
            .show(ctx, |ui| {
                let (label, detail) = match autosave {
                    AutosaveStatus::Clean => (
                        "No unsaved changes".into(),
                        "There are no unsaved changes to this scene.".into(),
                    ),
                    AutosaveStatus::Pending => (
                        "Autosave pending".into(),
                        "Plonk keeps a local recovery copy about every two minutes. Use Save to update your project file.".into(),
                    ),
                    AutosaveStatus::Saved { at } => (
                        format!("Recovery copy · {}", recovery_copy_age(*at)),
                        "A local recovery copy was written. Use Save to update your project file.".into(),
                    ),
                    AutosaveStatus::Failed { last_success, message } => (
                        "Autosave failed · will retry".into(),
                        match last_success {
                            Some(at) => format!("{message}\nLast recovery copy: {}. Plonk will retry automatically.", recovery_copy_age(*at)),
                            None => format!("{message}\nNo recovery copy was written this session. Plonk will retry automatically."),
                        },
                    ),
                };
                let error = self.error.as_deref().or(preview_error);
                let message = error.or(self.status.as_deref()).unwrap_or(self.hint_text());
                let colour = if error.is_some() {
                    Color32::LIGHT_RED
                } else {
                    ui.visuals().text_color()
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    open_recovery = ui.small_button("Recovery…")
                        .on_hover_text("Open local recovery copies without restarting Plonk.")
                        .clicked();
                    let width = (ui.available_width() * 0.42).min(225.);
                    let height = ui.text_style_height(&egui::TextStyle::Body);
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, height),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            let text = egui::RichText::new(label);
                            let text = if matches!(autosave, AutosaveStatus::Failed { .. }) {
                                text.color(Color32::LIGHT_RED)
                            } else {
                                text.weak()
                            };
                            ui.add(egui::Label::new(text).truncate(true)).on_hover_text(detail);
                        },
                    );
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(message.lines().next().unwrap_or("")).color(colour),
                            )
                            .truncate(true),
                        )
                        .on_hover_text(message);
                    });
                });
            });
        open_recovery
    }

    pub fn controls(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &OcctKernel,
    ) -> Option<String> {
        if let Some(tool) = &mut self.shape_tool {
            let (body, error) = tool.controls(ui, doc, kernel);
            let name = tool.kind().label();
            if let Some(body) = body {
                let id = doc.next_body_id();
                doc.add(body);
                self.cancel();
                self.committed = Some(id);
                self.status = Some(format!("{name} created a solid"));
            } else if ui.button("Cancel   Esc").clicked() {
                self.cancel();
            }
            return error;
        }
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        fn numeric(ui: &mut egui::Ui, name: &str, value: &mut f64, positive: bool) {
            ui.horizontal(|ui| {
                ui.label(name);
                // Up to 9 decimals, so a size like 4.999999180 isn't shown as 5.000.
                let mut field = egui::DragValue::new(value)
                    .custom_parser(crate::params::parse)
                    .speed(0.1)
                    .custom_formatter(|v, _| exact_mm(v))
                    .suffix(" mm");
                if positive {
                    field = field.clamp_range(0.001..=f64::MAX);
                }
                ui.add(field);
            });
        }
        let mut quick_turn = None;
        let mut placement = None;
        let mut want_max = false;
        // The flat face left beside the chosen edges, measured on the previewed solid.
        let strip = self.fillet_edges().and_then(|(id, edges)| {
            let (_, rounded) = self.candidate(doc)?;
            let base = &doc.bodies()[doc.index_of(id)?];
            kernel.flat_strip(base, &rounded.ok()?, &edges)
        });
        match &mut self.tool {
            Tool::Extrude {
                profile, height, ..
            } => {
                numeric(ui, "Width", &mut profile.width, true);
                numeric(ui, "Depth", &mut profile.depth, true);
                numeric(ui, "Height", height, false);
                self.extrude_op_ui(ui, doc);
                // Join, Cut and Intersect change a body: Apply below covers those.
                if self.extrude_op.boolean().is_none() && (ui.button("Extrude").clicked() || enter) {
                    self.commit(doc, kernel);
                }
            }
            Tool::Hole(p) => {
                for k in 0..2 {
                    numeric(ui, AXES[p.axes[k]], &mut p.uv[k], false);
                }
                // Distances from the centre to the face's edges, also editable.
                if let Some(area) = p.area {
                    for k in 0..2 {
                        let name = AXES[p.axes[k]];
                        let from_low = p.uv[k] - area.low[k];
                        let mut edit = round(from_low);
                        numeric(ui, &format!("{name}− edge"), &mut edit, false);
                        if edit != round(from_low) {
                            p.uv[k] = area.low[k] + edit;
                        }
                        let from_high = area.high[k] - p.uv[k];
                        let mut edit = round(from_high);
                        numeric(ui, &format!("{name}+ edge"), &mut edit, false);
                        if edit != round(from_high) {
                            p.uv[k] = area.high[k] - edit;
                        }
                    }
                }
                let place = *p;
                self.hole_kind_ui(ui, doc, kernel, place);
            }
            Tool::Fillet { edge, .. } => {
                let (name, size) = if self.chamfer {
                    ("Distance", &mut self.chamfer_distance)
                } else {
                    ("Radius", &mut self.radius)
                };
                ui.horizontal(|ui| {
                    numeric(ui, name, size, true);
                    if ui
                        .button("Max")
                        .on_hover_text(
                            "Largest size Open CASCADE builds on all the chosen edges together",
                        )
                        .clicked()
                    {
                        want_max = true;
                    }
                });
                if let Some((typed, max)) = self.max_applied {
                    if *size == max {
                        ui.label(format!("Requested   {} mm", round(typed)));
                        ui.label(format!("Applied   {max:.9} mm (largest verified)"));
                        if ui.button(format!("Use {} mm", round(typed))).clicked() {
                            *size = typed;
                        }
                    }
                }
                if let Some(strip) = strip {
                    ui.label(format!("Flat strip left   {strip:.6} mm"))
                        .on_hover_text(
                            "Narrowest flat face beside these edges, measured on the rounded solid",
                        );
                }
                if self.more_edges.is_empty() {
                    ui.label(format!("Edge length {} mm", round(edge.length())));
                } else {
                    ui.label(format!("{} edges in one step", self.more_edges.len() + 1));
                    if ui.button("Clear extra edges").clicked() {
                        self.more_edges.clear();
                    }
                }
            }
            Tool::SketchRect { plane, .. } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
            }
            Tool::SketchPolygon { plane, centre } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
                ui.horizontal(|ui| {
                    ui.label("Sides");
                    ui.add(egui::DragValue::new(&mut self.polygon_sides).clamp_range(3..=64));
                });
                if let (Some(centre), Some(plane)) = (*centre, *plane) {
                    numeric(ui, "Radius", &mut self.sketch_radius, true);
                    if ui.button("Add polygon").clicked() || enter {
                        let reference = if plane.normal[0].abs() < 0.9 {
                            [1., 0., 0.]
                        } else {
                            [0., 1., 0.]
                        };
                        let direction = cross(plane.normal, reference);
                        let length = distance([0.; 3], direction);
                        let corner = [0, 1, 2].map(|i| {
                            centre[i] + self.sketch_radius * direction[i] / length
                        });
                        if let Some(corners) = polygon_corners(
                            centre,
                            corner,
                            plane.normal,
                            self.polygon_sides,
                        ) {
                            let label = format!("a {}-sided polygon", self.polygon_sides);
                            self.add_shape(doc, corners, &label);
                        }
                    }
                }
            }
            Tool::PatternPick => {
                ui.label("Click the body to mirror or repeat");
            }
            Tool::SketchSpline { plane } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
                ui.label(format!("Points   {}", self.sketch_points.len()));
                if self.sketch_points.len() >= 2 && (ui.button("Finish spline").clicked() || enter)
                {
                    self.finish_spline(doc, false);
                }
            }
            Tool::Trim { .. } => {
                ui.label("Click a curve between the places other curves cross it. That piece is removed.");
            }
            Tool::RoundCorner => {
                numeric(ui, "Radius", &mut self.corner_radius, true);
                ui.label("Click the corner of two lines");
            }
            Tool::SplitPick => {
                ui.label("Click the body to split");
            }
            Tool::Split { id } => {
                let id = *id;
                ui.label(egui::RichText::new(doc.body_info(id).name).strong());
                let before = self.split_axis;
                ui.horizontal(|ui| {
                    ui.label("Across");
                    for (k, name) in AXES.iter().enumerate() {
                        ui.selectable_value(&mut self.split_axis, k, *name);
                    }
                });
                let bounds = doc.index_of(id).and_then(|i| split_pin::source_bounds(kernel, &doc.bodies()[i]).ok());
                if let Some((low, high)) = bounds {
                    let axis = self.split_axis;
                    if axis != before {
                        self.split_at = round(0.5 * (low[axis] + high[axis]));
                        self.split_pin.centre_on((low, high));
                    }
                    numeric(
                        ui,
                        &format!("Plane {} =", AXES[axis]),
                        &mut self.split_at,
                        false,
                    );
                    ui.weak(format!(
                        "Body runs {} to {}",
                        round(low[axis]),
                        round(high[axis])
                    ));
                }
                ui.checkbox(&mut self.split_pin.enabled, "Separate alignment pin");
                if self.split_pin.enabled {
                    numeric(ui, "Pin Ø", &mut self.split_pin.diameter, true);
                    numeric(ui, "Pin length", &mut self.split_pin.length, true);
                    numeric(ui, "Socket Ø minus pin Ø", &mut self.split_pin.clearance, false);
                    numeric(ui, "Extra depth per end", &mut self.split_pin.extra_depth, true);
                    numeric(ui, "Minimum material around socket", &mut self.split_pin.wall, true);
                    for axis in 0..3 {
                        if axis != self.split_axis {
                            numeric(ui, &format!("Pin centre {}", AXES[axis]), &mut self.split_pin.centre[axis], false);
                        }
                    }
                    ui.weak("One blind round socket in each half and a separate upright pin beside the source. Arrange it in the slicer. Clearance is diametral; negative means interference. Print a fit sample first. Geometry is checked when applied, not strength or actual fit.");
                }
                match self.split_pieces(doc, kernel) {
                    Some((_, Ok(_))) => {
                        if ui.button("Split").clicked() || enter {
                            self.commit(doc, kernel);
                        }
                    }
                    Some((_, Err(error))) => { ui.colored_label(Color32::LIGHT_RED, error); }
                    None => {}
                }
            }
            Tool::DraftPick => {
                ui.label("Click a flat side face");
            }
            Tool::Draft { id, normal, .. } => {
                let id = *id;
                ui.label(format!("Face   {}", facing(*normal)));
                ui.horizontal(|ui| {
                    ui.label("Angle");
                    ui.add(
                        egui::DragValue::new(&mut self.draft_angle)
                            .speed(0.5)
                            .clamp_range(-44.9..=44.9)
                            .suffix("°"),
                    );
                });
                // The same tilt as a distance: how far the face moves at the
                // far end, over the body's length along the pull axis.
                if let Some(span) = draft_span(doc, id, self.draft_axis) {
                    let mut shift = draft_shift(self.draft_angle, span);
                    ui.horizontal(|ui| {
                        ui.label("Far end moves");
                        if ui
                            .add(
                                egui::DragValue::new(&mut shift)
                                    .speed(0.05)
                                    .custom_formatter(|v, _| exact_mm(v))
                                    .suffix(" mm"),
                            )
                            .on_hover_text(format!("Over the body's {} mm length", round(span)))
                            .changed()
                        {
                            self.draft_angle = draft_angle_for(shift, span);
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.label("Pull");
                    for (k, name) in AXES.iter().enumerate() {
                        ui.selectable_value(&mut self.draft_axis, k, *name);
                    }
                });
                ui.checkbox(&mut self.draft_top, "Pivot at the top")
                    .on_hover_text("The face keeps its size where it meets this end");
            }
            Tool::Pattern { id } => {
                let id = *id;
                ui.label(egui::RichText::new(doc.body_info(id).name).strong());
                let p = &mut self.pattern;
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut p.kind, PatternKind::Mirror, "Mirror");
                    ui.selectable_value(&mut p.kind, PatternKind::Row, "Row");
                    ui.selectable_value(&mut p.kind, PatternKind::Grid, "Grid");
                    ui.selectable_value(&mut p.kind, PatternKind::Circle, "Circle");
                });
                let before = p.axis;
                ui.horizontal(|ui| {
                    ui.label(if p.kind == PatternKind::Mirror {
                        "Across"
                    } else {
                        "Along"
                    });
                    for (k, name) in AXES.iter().enumerate() {
                        ui.selectable_value(&mut p.axis, k, *name);
                    }
                });
                let bounds = pattern_bounds(doc, kernel, id);
                if p.axis != before {
                    if let Some(bounds) = bounds {
                        p.at = bounds.1[p.axis];
                        p.spacing = default_pattern_spacing(bounds, p.axis);
                    }
                    if p.axis2 == p.axis {
                        p.axis2 = (p.axis + 1) % 3;
                        if let Some(bounds) = bounds {
                            p.spacing2 = default_pattern_spacing(bounds, p.axis2);
                        }
                    }
                }
                match p.kind {
                    PatternKind::Mirror => {
                        numeric(ui, &format!("Plane {} =", AXES[p.axis]), &mut p.at, false);
                        if let Some((low, high)) = bounds {
                            ui.horizontal(|ui| {
                                if ui.small_button("Low side").clicked() {
                                    p.at = low[p.axis];
                                }
                                if ui.small_button("Middle").clicked() {
                                    p.at = 0.5 * low[p.axis] + 0.5 * high[p.axis];
                                }
                                if ui.small_button("High side").clicked() {
                                    p.at = high[p.axis];
                                }
                            });
                        }
                    }
                    PatternKind::Grid => {
                        if p.axis2 == p.axis {
                            p.axis2 = (p.axis + 1) % 3;
                            if let Some(bounds) = bounds {
                                p.spacing2 = default_pattern_spacing(bounds, p.axis2);
                            }
                        }
                        ui.horizontal(|ui| {
                            ui.label("Count");
                            ui.add(egui::DragValue::new(&mut p.count).clamp_range(1..=50));
                        });
                        numeric(ui, "Spacing", &mut p.spacing, false);
                        let before2 = p.axis2;
                        ui.horizontal(|ui| {
                            ui.label("And along");
                            for (k, name) in AXES.iter().enumerate() {
                                if k != p.axis {
                                    ui.selectable_value(&mut p.axis2, k, *name);
                                }
                            }
                        });
                        if p.axis2 != before2 {
                            if let Some(bounds) = bounds {
                                p.spacing2 = default_pattern_spacing(bounds, p.axis2);
                            }
                        }
                        ui.horizontal(|ui| {
                            ui.label("Count");
                            ui.add(egui::DragValue::new(&mut p.count2).clamp_range(1..=50));
                        });
                        numeric(ui, "Spacing ", &mut p.spacing2, false);
                        ui.weak(format!("{} in all", p.count * p.count2));
                    }
                    PatternKind::Row => {
                        ui.horizontal(|ui| {
                            ui.label("Count");
                            ui.add(egui::DragValue::new(&mut p.count).clamp_range(2..=100));
                        });
                        numeric(ui, "Spacing", &mut p.spacing, false);
                    }
                    PatternKind::Circle => {
                        ui.horizontal(|ui| {
                            ui.label("Count");
                            ui.add(egui::DragValue::new(&mut p.count).clamp_range(2..=100));
                        });
                        ui.label("Centre of the circle");
                        for (k, name) in AXES.iter().enumerate() {
                            numeric(ui, name, &mut p.centre[k], false);
                        }
                    }
                }
                if matches!(p.kind, PatternKind::Row | PatternKind::Grid) {
                    ui.weak("Initial spacing uses this body's overall size + 5 mm. Other parts are not checked.");
                }
                ui.checkbox(&mut p.join, "Join into one body")
                    .on_hover_text("Union the copies with the original (they must touch)");
                if !self.pattern.join {
                    match self.pattern_copies(doc, kernel) {
                        Some(Ok(copies)) => {
                            let errors: Vec<String> = copies
                                .iter()
                                .filter_map(|c| kernel.evaluate(c).as_ref().as_ref().err().cloned())
                                .collect();
                            if let Some(e) = errors.first() {
                                ui.colored_label(Color32::LIGHT_RED, e);
                            } else if ui
                                .button(format!(
                                    "Make {} cop{}",
                                    copies.len(),
                                    if copies.len() == 1 { "y" } else { "ies" }
                                ))
                                .clicked()
                                || enter
                            {
                                self.commit(doc, kernel);
                            }
                        }
                        Some(Err(e)) => {
                            ui.colored_label(Color32::LIGHT_RED, e);
                        }
                        None => {}
                    }
                }
            }
            Tool::OffsetSolidPick => {
                ui.label("Click a box or cylinder to offset it. Pulled sides are fine.");
            }
            Tool::OffsetSolid { id, distance } => {
                ui.label(doc.body_info(*id).name);
                ui.weak("Same distance on every side. + grows, − shrinks.");
                numeric(ui, "Offset per side", distance, false);
                match self.candidate(doc) {
                    Some((_, Ok(body))) => {
                        match kernel.evaluate(&body).as_ref() {
                            Ok(evaluated) => {
                                let f = &evaluated.facts;
                                let [x, y, z] = std::array::from_fn(|i| round(f.upper[i] - f.lower[i]));
                                ui.weak(format!("{x} × {y} × {z} mm"));
                                if ui.button("Apply offset").clicked() || (enter && !self.typing()) {
                                    self.commit(doc, kernel);
                                }
                            }
                            Err(error) => { ui.colored_label(Color32::LIGHT_RED, error); }
                        }
                    }
                    Some((_, Err(message))) => { ui.colored_label(Color32::LIGHT_RED, message); }
                    _ => {}
                }
            }
            Tool::OffsetOutline { picked } => {
                let picked = *picked;
                ui.label(if picked {
                    "+ grows the shape, − shrinks it"
                } else {
                    "Click inside a closed sketch shape"
                });
                numeric(ui, "Distance", &mut self.outline_distance, false);
                if picked {
                    match self.outline_result() {
                        Some(Ok(curves)) => {
                            let description = if matches!(curves.as_slice(), [Curve::Circle { .. }]) {
                                "Circle stays centred".to_owned()
                            } else {
                                format!("{} curves, corners rounded outside", curves.len())
                            };
                            ui.label(description);
                        }
                        Some(Err(e)) => {
                            ui.colored_label(Color32::LIGHT_RED, e.clone());
                        }
                        None => {}
                    }
                    if ui.button("Add outline   Enter").clicked() || enter {
                        self.commit(doc, kernel);
                    }
                }
            }
            Tool::ShellPick => {
                ui.label("Click the face to leave open, like the top of a cup");
                numeric(ui, "Wall", &mut self.thickness, true);
            }
            Tool::Shell { normal, .. } => {
                ui.label(format!("Open face   {}", facing(*normal)));
                if let Some(direction) = crate::shape_tools::format_face_normal(*normal) {
                    ui.horizontal(|ui| {
                        ui.label("Normal");
                        ui.add(egui::Label::new(direction.clone()).selectable(true));
                        if ui.small_button("Copy").clicked() {
                            ui.output_mut(|output| output.copied_text = direction);
                        }
                    });
                }
                numeric(ui, "Wall", &mut self.thickness, true);
            }
            Tool::ExtrudePick => {
                let curves = doc.visible_curves();
                ui.label(format!("Closed shapes   {}", closed_loops(&curves).len()));
                ui.label(format!("Total perimeter   {:.3} mm", closed_loop_perimeter(&curves)));
            }
            Tool::SketchExtrude { distance, .. } => {
                let hosted = matches!(self.extrude, Some((_, Some(_))));
                ui.label(match (self.extrude_op, hosted) {
                    (ExtrudeOp::Auto, true) => "+ adds material, − cuts",
                    (ExtrudeOp::Auto | ExtrudeOp::New, _) => "Makes a new body",
                    (ExtrudeOp::Join, _) => "Adds to the body",
                    (ExtrudeOp::Cut, _) => "Cuts from the body",
                    (ExtrudeOp::Intersect, _) => "Keeps only the overlap",
                });
                numeric(ui, "Distance", distance, false);
                self.extrude_op_ui(ui, doc);
                {
                    match self.new_body(doc, kernel) {
                        Some(Ok(body)) => match kernel.evaluate(&body).as_ref() {
                            Ok(e) => {
                                ui.label(format!("Preview {:.3} mm³", e.facts.volume));
                                if ui.button("Extrude").clicked() || enter {
                                    self.commit(doc, kernel);
                                }
                            }
                            Err(e) => {
                                ui.colored_label(Color32::LIGHT_RED, e);
                            }
                        },
                        Some(Err(e)) => {
                            ui.colored_label(Color32::LIGHT_RED, e);
                        }
                        None => {}
                    }
                }
            }
            Tool::SketchLine { plane } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
                ui.label(format!("Points   {}", self.sketch_points.len()));
                if self.sketch_points.len() >= 2 && (ui.button("Finish line").clicked() || enter) {
                    self.finish_line(doc);
                }
            }
            Tool::SketchCircle { plane, centre } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
                if let (Some(c), Some(pl)) = (*centre, *plane) {
                    let mut d = 2. * self.sketch_radius;
                    super::insert_ui::round_fields(ui, &mut d);
                    self.sketch_radius = d / 2.;
                    if ui.button("Add circle").clicked() || enter {
                        let curve = Curve::Circle {
                            centre: c,
                            normal: pl.normal,
                            radius: self.sketch_radius,
                        };
                        self.add_curve(doc, curve, "a circle");
                    }
                }
            }
            Tool::SketchArc { plane, .. } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
            }
            Tool::Measure { first, second } => {
                let end = second.or(first.and(self.measure_hover.map(|(p, _)| p)));
                match (*first, end) {
                    (Some(a), Some(b)) => {
                        ui.label(
                            egui::RichText::new(format!("{} mm", millimetres(distance(a, b))))
                                .size(20.)
                                .strong(),
                        );
                        for (k, name) in AXES.iter().enumerate() {
                            ui.label(format!("Δ{name}   {} mm", millimetres((b[k] - a[k]).abs())));
                        }
                        ui.label(egui::RichText::new(format!("From {}", format_point(a))).weak());
                        ui.label(egui::RichText::new(format!("To {}", format_point(b))).weak());
                    }
                    (Some(a), None) => {
                        ui.label(format!("From {}", format_point(a)));
                    }
                    _ => {
                        ui.label("Click the first point");
                    }
                }
                copy_measurement(ui, first.zip(*second));
                if first.is_some() && ui.button("Clear").clicked() {
                    *first = None;
                    *second = None;
                }
            }
            Tool::CombinePick { first } => {
                ui.label(match first {
                    None => "Click the body to keep".to_string(),
                    Some(id) => format!("Keep {}; click the other body", doc.body_info(*id).name),
                });
            }
            Tool::Combine { target, tool, op } => {
                ui.label(format!("Keep   {}", doc.body_info(*target).name));
                ui.label(format!("With   {}", doc.body_info(*tool).name));
                for choice in BooleanOp::ALL {
                    ui.selectable_value(op, choice, choice.label());
                }
                ui.label(
                    egui::RichText::new(match op {
                        BooleanOp::Union => "Join both into one body",
                        BooleanOp::Subtract => "Cut the second body out of the first",
                        BooleanOp::Intersect => "Keep only where they overlap",
                    })
                    .weak(),
                );
                if ui
                    .button("Swap")
                    .on_hover_text("Keep the other body instead")
                    .clicked()
                {
                    std::mem::swap(target, tool);
                }
            }
            Tool::TransformPick { rotate } => {
                ui.label(if *rotate {
                    "Click the body to turn"
                } else {
                    "Click the body to move"
                });
            }
            Tool::Move { id, offset, .. } => {
                ui.label(egui::RichText::new(doc.body_info(*id).name).strong());
                ui.label("Move by");
                for (k, value) in offset.iter_mut().enumerate() {
                    numeric(ui, AXES[k], value, false);
                }
                if ui.button("Place on Face").clicked() {
                    placement = Some(*id);
                }
            }
            Tool::PlaceOnFace { .. } => {
                ui.label("Click a flat face on another body");
                ui.label(egui::RichText::new("Shift toggles snapping").weak());
            }
            Tool::Rotate { id, axis, angle } => {
                ui.label(egui::RichText::new(doc.body_info(*id).name).strong());
                ui.horizontal(|ui| {
                    ui.label("Axis");
                    for (k, name) in AXES.iter().enumerate() {
                        ui.selectable_value(axis, k, *name);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Angle");
                    ui.add(egui::DragValue::new(angle).speed(1.).suffix("°"));
                });
                ui.horizontal(|ui| {
                    for step in [-90., 90.] {
                        if ui.button(format!("{step:+}°")).clicked() {
                            quick_turn = Some(step);
                        }
                    }
                });
                ui.label(egui::RichText::new("Turns about the body's centre").weak());
            }
            Tool::Corner { .. } | Tool::Rectangle => {
                ui.label("Sketch plane   XY");
                ui.label(if self.snap.active() {
                    format!("Grid snap   {} mm", self.snap.step)
                } else {
                    "Grid snap   off".to_string()
                });
            }
            _ => {}
        }
        if let Some(id) = placement {
            self.place_on_face(id);
        }
        if want_max {
            self.apply_max(doc, kernel);
        }
        if let Some(step) = quick_turn {
            if let Tool::Rotate { angle, .. } = &mut self.tool {
                *angle = step;
            }
            self.commit(doc, kernel);
        }
        let mut error = None;
        // Move is validated when the drag is committed, not at every cursor position.
        let moving = matches!(self.tool, Tool::Move { .. }) && self.dragging();
        if let Some((id, candidate)) = (!moving).then(|| self.checked_candidate(doc, kernel)).flatten() {
            match candidate.and_then(|body| {
                kernel
                    .evaluate(&body)
                    .as_ref()
                    .as_ref()
                    .map(|e| e.facts.volume)
                    .map_err(Clone::clone)
            }) {
                Ok(volume) => {
                    ui.label(format!("Preview {volume:.3} mm³"));
                    if !self.dragging() && (ui.button("Apply").clicked() || enter) {
                        self.commit(doc, kernel);
                    }
                }
                Err(e) => {
                    error = Some(e);
                    if let Some((_, edges)) = self.fillet_edges() {
                        let key = self.size().to_bits();
                        if self.hint.is_none_or(|(k, _)| k != key) {
                            self.hint = Some((
                                key,
                                kernel.suggest_round(
                                    &doc.bodies()[doc.index_of(id).unwrap()],
                                    &edges,
                                    self.chamfer,
                                    self.size(),
                                ),
                            ));
                        }
                        match self.hint {
                            Some((_, Some(r))) => {
                                if ui.button(format!("Try {r:.1} mm instead")).clicked() {
                                    *self.size_mut() = r;
                                    self.error = None;
                                }
                                ui.add(
                                    egui::Label::new("Or press Max for the largest size that works.")
                                        .wrap(true),
                                )
                            }
                            _ => {
                                ui.add(egui::Label::new("No size works on these edges").wrap(true))
                            }
                        };
                    }
                }
            }
        }
        if matches!(self.tool,
            Tool::SketchLine { .. } | Tool::SketchCircle { .. } | Tool::SketchArc { .. }
            | Tool::SketchRect { .. } | Tool::SketchPolygon { .. } | Tool::SketchSpline { .. })
        {
            for (index, profile) in closed_loops(&doc.visible_curves()).iter().enumerate() {
                ui.weak(format!(
                    "Closed sketch {}   Area {:.3} mm² · Perimeter {:.3} mm",
                    index + 1, profile.area(), profile.perimeter(),
                ));
            }
        }
        if self.active() && ui.button("Cancel   Esc").clicked() {
            self.cancel();
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measurement_pastes_as_four_mm_values() {
        assert_eq!(measurement_tsv([1., 2., 3.], [4., 6., 3.]), "5.000\t3.000\t4.000\t0.000");
        assert_eq!(measurement_tsv([4., 6., 3.], [1., 2., 3.]), "5.000\t-3.000\t-4.000\t0.000");
    }

    #[test]
    fn copy_button_requires_two_picked_points_and_copies_the_values() {
        let ctx = egui::Context::default();
        let mut doc = Document::default();
        let kernel = crate::test_engine::kernel();
        let mut model = Modeling::default();
        model.measure_tool();
        let a = [0.; 3];
        let b = [3., 4., 0.];
        let mut draw = |first, second, events| {
            model.tool = Tool::Measure { first, second };
            model.measure_hover = Some((b, None));
            ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| model.controls(ui, &mut doc, &kernel));
            })
        };
        let label_pos = |frame: &egui::FullOutput, label: &str| {
            frame.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos + text.galley.size() / 2.),
                _ => None,
            })
        };
        assert!(label_pos(&draw(None, None, vec![]), "Copy").is_none());
        let preview = draw(Some(a), None, vec![]);
        assert!(label_pos(&preview, "5 mm").is_some());
        assert!(label_pos(&preview, "Copy").is_none());

        let done = draw(Some(a), Some(b), vec![]);
        let pos = label_pos(&done, "Copy").expect("a finished measurement can be copied");
        let click = |pressed| egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
        };
        draw(Some(a), Some(b), vec![egui::Event::PointerMoved(pos), click(true)]);
        let copied = draw(Some(a), Some(b), vec![click(false)]);
        assert_eq!(copied.platform_output.copied_text, "5.000\t3.000\t4.000\t0.000");
        assert!(label_pos(&draw(Some(a), Some(b), vec![]), "Copied").is_some());
        assert!(label_pos(&draw(Some(a), None, vec![]), "Copied").is_none());
    }

    #[test]
    fn sketch_panel_shows_closed_profile_area_and_perimeter_only() {
        let ctx = egui::Context::default();
        let mut doc = Document::default();
        doc.sketch(vec![
            Curve::Line { a: [0., 0., 0.], b: [12., 0., 0.] },
            Curve::Line { a: [12., 0., 0.], b: [12., 5., 0.] },
            Curve::Line { a: [12., 5., 0.], b: [0., 5., 0.] },
            Curve::Line { a: [0., 5., 0.], b: [0., 0., 0.] },
            Curve::Line { a: [20., 0., 0.], b: [22., 0., 0.] },
        ]).unwrap();
        let kernel = crate::test_engine::kernel();
        let mut model = Modeling { tool: Tool::SketchLine { plane: None }, ..Modeling::default() };
        let frame = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { model.controls(ui, &mut doc, &kernel); });
        });
        let labels: Vec<_> = frame.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_string()),
            _ => None,
        }).collect();
        assert!(labels.iter().any(|text| text.contains("Area 60.000 mm² · Perimeter 34.000 mm")), "{labels:?}");
        assert_eq!(labels.iter().filter(|text| text.contains("Closed sketch")).count(), 1);
    }
}

