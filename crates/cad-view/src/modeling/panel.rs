//! The toolbar, the status bar hints and the tool options panel on the right.
use super::*;

impl Modeling {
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
            Tool::HolePick => "Click a planar face to place a through-hole",
            Tool::Hole(_) => "Click to reposition, or enter the centre  ·  Enter to drill",
            Tool::FilletPick { .. } if self.chamfer => "Click a highlighted straight edge to bevel",
            Tool::FilletPick { .. } => "Click a highlighted straight edge",
            Tool::Fillet { .. } if self.chamfer => "Drag the handle or press Tab to type the distance  ·  Shift-click more edges  ·  Enter to apply",
            Tool::Fillet { .. } => "Drag the handle or press Tab to type the radius  ·  Shift-click more edges  ·  Enter to apply",
            Tool::PushFace { .. } => "Release to apply  ·  Hold Shift to move freely  ·  Tab to type",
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
                            for (label, action) in [
                                ("Open…", Request::Open),
                                ("Save", Request::Save),
                                ("Save As…", Request::SaveAs),
                                ("Import STEP…", Request::ImportStep),
                                ("Export STL…", Request::ExportStl),
                                ("Export 3MF…", Request::Export3mf),
                                ("Export STEP…", Request::ExportStep),
                            ] {
                                if ui.button(label).clicked() {
                                    self.ask(action);
                                    ui.close_menu();
                                }
                            }
                        });
                    });
                });
                let center = egui::Rect::from_center_size(bar.center(), egui::vec2(260., 34.));
                ui.allocate_ui_at_rect(center, |ui| {
                    ui.with_layout(layout(egui::Direction::LeftToRight), |ui| {
                        egui::Frame::none()
                            .fill(ui.visuals().faint_bg_color)
                            .rounding(9.)
                            .inner_margin(3.)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 2.;
                                let current = if animation {
                                    Request::Animate
                                } else {
                                    Request::Simulation
                                };
                                for (label, active, action) in [
                                    ("Model", !simulation && !animation, current),
                                    ("Simulate", simulation, Request::Simulation),
                                    ("Animate", animation, Request::Animate),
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

    pub fn tool_shelf(
        &mut self,
        ctx: &egui::Context,
        viewport: egui::Rect,
        selected: Option<BodyId>,
    ) {
        use crate::theme::{glass, Icon};
        let width = (viewport.width() - 28.).clamp(140., 489.);
        glass(
            ctx,
            "model-shelf",
            egui::Align2::CENTER_TOP,
            egui::pos2(viewport.center().x, viewport.top() + 12.),
            width,
            |ui| {
                let active = match self.tool {
                    Tool::Select => 0,
                    Tool::SketchLine { .. } => 1,
                    Tool::SketchCircle { .. } => 2,
                    Tool::SketchArc { .. } => 3,
                    Tool::ExtrudePick | Tool::SketchExtrude { .. } => 4,
                    Tool::Rectangle
                    | Tool::Corner { .. }
                    | Tool::FaceCorner { .. }
                    | Tool::Extrude { .. } => 5,
                    Tool::PickFace | Tool::DragFace { .. } | Tool::PushFace { .. } => 6,
                    Tool::HolePick | Tool::Hole(_) => 7,
                    Tool::FilletPick { .. } | Tool::Fillet { .. } if self.chamfer => 15,
                    Tool::FilletPick { .. } | Tool::Fillet { .. } => 8,
                    Tool::ShellPick | Tool::Shell { .. } => 16,
                    Tool::SketchRect { .. } => 17,
                    Tool::SketchPolygon { .. } => 18,
                    Tool::PatternPick | Tool::Pattern { .. } => 19,
                    // Tools only on the keyboard and the command search.
                    Tool::SketchSpline { .. }
                    | Tool::Trim { .. }
                    | Tool::RoundCorner
                    | Tool::DragHandle { .. }
                    | Tool::SplitPick
                    | Tool::Split { .. }
                    | Tool::DraftPick
                    | Tool::Draft { .. }
                    | Tool::FacePointPick { .. }
                    | Tool::OffsetOutline { .. }
                    | Tool::RemoveFace { .. }
                    | Tool::OffsetFace { .. } => usize::MAX,
                    Tool::TransformPick { rotate: false }
                    | Tool::Move { .. }
                    | Tool::PlaceOnFace { .. } => 9,
                    Tool::TransformPick { rotate: true } | Tool::Rotate { .. } => 10,
                    Tool::CombinePick { .. } | Tool::Combine { .. } => 11,
                    Tool::Measure { .. } => 12,
                    Tool::ProfileSolid => match self.shape_tool.as_ref().unwrap().kind() {
                        ShapeKind::Revolve => 13,
                        ShapeKind::Loft => 14,
                        ShapeKind::Sweep => 20,
                        ShapeKind::Pipe => 21,
                    },
                };
                let tools = [
                    (
                        "Select",
                        "Esc",
                        "Click to select, drag to orbit, scroll to zoom",
                    ),
                    (
                        "Line",
                        "I",
                        "Draw lines on a flat face or the ground; click the first point to close",
                    ),
                    ("Circle", "C", "Click a centre, then a point on the circle"),
                    (
                        "Arc",
                        "A",
                        "Click a centre, a start and an end (counter-clockwise)",
                    ),
                    (
                        "Extrude",
                        "X",
                        "Turn a closed sketch shape into a solid: new body, boss or pocket",
                    ),
                    (
                        "Rectangle",
                        "R",
                        "Draw a rectangle on the ground grid, then extrude it",
                    ),
                    (
                        "Pull",
                        "P",
                        "Drag any flat face to push it out or pull it in",
                    ),
                    ("Hole", "H", "Drill a through-all hole into a flat face"),
                    ("Fillet", "L", "Round a straight edge"),
                    (
                        "Move",
                        "M",
                        "Slide a body along X, Y or Z: drag an arrow or type offsets",
                    ),
                    (
                        "Rotate",
                        "T",
                        "Turn a body about X, Y or Z through its centre",
                    ),
                    ("Combine", "U", "Union, subtract or intersect two bodies"),
                    (
                        "Measure",
                        "D",
                        "Distance between two points, with X, Y and Z parts",
                    ),
                    ("Revolve", "V", "Spin a closed profile around an axis"),
                    ("Loft", "J", "Join two or more closed profiles into a solid"),
                    ("Chamfer", "K", "Bevel a straight edge with a flat cut"),
                    (
                        "Shell",
                        "W",
                        "Hollow a body with even walls, leaving one face open",
                    ),
                    ("Rect", "⇧R", "Sketch a rectangle on a face or the ground"),
                    (
                        "Polygon",
                        "⇧P",
                        "Sketch a regular polygon from its centre and a corner",
                    ),
                    (
                        "Pattern",
                        "N",
                        "Mirror a body, or repeat it in a row or a circle",
                    ),
                    (
                        "Sweep",
                        "",
                        "Carry a closed section along a tangent sketch path",
                    ),
                    ("Pipe", "", "Sweep a circular section with an optional wall"),
                ];
                let mut chosen = None;
                let core = [
                    (0, Icon::Select),
                    (4, Icon::Extrude),
                    (6, Icon::Pull),
                    (8, Icon::Fillet),
                    (15, Icon::Chamfer),
                    (7, Icon::Hole),
                    (12, Icon::Measure),
                ];
                let count = if width < 280. { 5 } else { core.len() };
                ui.spacing_mut().item_spacing.x = 4.;
                ui.horizontal_wrapped(|ui| {
                    let labels = width >= 470.;
                    for &(index, icon) in core.iter().take(1) {
                        let (name, key, tip) = tools[index];
                        if icon
                            .button(ui, name, active == index, labels)
                            .on_hover_text(format!("{name} · {key}\n{tip}"))
                            .clicked()
                        {
                            chosen = Some(index);
                        }
                    }
                    let sketch =
                        ui.menu_button(if labels { "     Sketch" } else { "      " }, |ui| {
                            for index in [1, 17, 18, 2, 3] {
                                let (name, key, tip) = tools[index];
                                if ui
                                    .add(
                                        egui::Button::new(name)
                                            .selected(active == index)
                                            .shortcut_text(crate::commands::shortcut_label(key)),
                                    )
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    chosen = Some(index);
                                    ui.close_menu();
                                }
                            }
                        });
                    crate::theme::sketch_icon(ui, sketch.response.rect);
                    sketch
                        .response
                        .on_hover_text("Sketch · Line, rectangle, polygon, circle and arc");
                    for &(index, icon) in core.iter().take(count).skip(1) {
                        let (name, key, tip) = tools[index];
                        if icon
                            .button(ui, name, active == index, labels)
                            .on_hover_text(format!("{name} · {key}\n{tip}"))
                            .clicked()
                        {
                            chosen = Some(index);
                        }
                    }
                    ui.menu_button("More", |ui| {
                        ui.set_min_width(177.);
                        for (label, indices) in [
                            ("Create", &[5, 13, 14, 20, 21][..]),
                            ("Modify", &[16, 11][..]),
                            ("Transform", &[9, 10, 19][..]),
                            ("Tools", &[7, 12][..]),
                        ] {
                            let mut indices = indices
                                .iter()
                                .copied()
                                .filter(|index| {
                                    !core.iter().take(count).any(|&(shown, _)| shown == *index)
                                })
                                .peekable();
                            if indices.peek().is_none() {
                                continue;
                            }
                            ui.label(egui::RichText::new(label).small().weak());
                            for index in indices {
                                let (name, key, tip) = tools[index];
                                if ui
                                    .add(
                                        egui::Button::new(name)
                                            .selected(active == index)
                                            .shortcut_text(crate::commands::shortcut_label(key)),
                                    )
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    chosen = Some(index);
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                        }
                        if ui
                            .add_enabled(
                                selected.is_some(),
                                egui::Button::new("Center on XY origin").shortcut_text("Shift+C"),
                            )
                            .clicked()
                        {
                            self.ask(Request::Center);
                            ui.close_menu();
                        }
                    });
                });

                match chosen {
                    Some(0) => self.cancel(),
                    Some(1) => self.line(),
                    Some(2) => self.circle(),
                    Some(3) => self.arc(),
                    Some(4) => self.extrude_sketch(),
                    Some(5) => self.rectangle(),
                    Some(6) => self.pull(),
                    Some(7) => self.hole(),
                    Some(8) => self.ask(Request::Fillet),
                    Some(9) => self.move_body(selected),
                    Some(10) => self.rotate_body(selected),
                    Some(11) => self.combine(selected),
                    Some(12) => self.measure_tool(),
                    Some(13) => self.profile_solid(ShapeKind::Revolve),
                    Some(14) => self.profile_solid(ShapeKind::Loft),
                    Some(15) => self.ask(Request::Chamfer),
                    Some(16) => self.shell(),
                    Some(17) => self.rect_sketch(),
                    Some(18) => self.polygon(),
                    Some(19) => self.ask(Request::Pattern(selected)),
                    Some(20) => self.profile_solid(ShapeKind::Sweep),
                    Some(21) => self.profile_solid(ShapeKind::Pipe),
                    _ => {}
                }
                // Space repeats a tool started from the toolbar too.
                if let Some(action) = chosen.and_then(toolbar_action) {
                    self.last_command = Some(action);
                }
            },
        );
    }

    pub fn status_bar(&self, ctx: &egui::Context, preview_error: Option<&str>) {
        egui::TopBottomPanel::bottom("status")
            .show_separator_line(false)
            .frame(crate::theme::status_frame(ctx))
            .show(ctx, |ui| {
                let error = self.error.as_deref().or(preview_error);
                let message = error.or(self.status.as_deref()).unwrap_or(self.hint_text());
                let colour = if error.is_some() {
                    Color32::LIGHT_RED
                } else {
                    ui.visuals().text_color()
                };
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(message.lines().next().unwrap_or("")).color(colour),
                    )
                    .truncate(true),
                )
                .on_hover_text(message);
            });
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
                if ui.button("Extrude").clicked() || enter {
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
            Tool::SketchPolygon { plane, .. } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
                ui.horizontal(|ui| {
                    ui.label("Sides");
                    ui.add(egui::DragValue::new(&mut self.polygon_sides).clamp_range(3..=64));
                });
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
                let bounds = doc.index_of(id).map(|i| doc.bodies()[i].bounds());
                if let Some((low, high)) = bounds {
                    let axis = self.split_axis;
                    if axis != before {
                        self.split_at = round(0.5 * (low[axis] + high[axis]));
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
                if let Some((_, Ok(_))) = self.split_pieces(doc) {
                    if ui.button("Split").clicked() || enter {
                        self.commit(doc, kernel);
                    }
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
                let bounds = doc.index_of(id).map(|i| doc.bodies()[i].bounds());
                if p.axis != before {
                    if let Some((low, high)) = bounds {
                        p.at = high[p.axis];
                        p.spacing = round(high[p.axis] - low[p.axis] + 5.);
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
                                    p.at = 0.5 * (low[p.axis] + high[p.axis]);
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
                        }
                        ui.horizontal(|ui| {
                            ui.label("Count");
                            ui.add(egui::DragValue::new(&mut p.count).clamp_range(1..=50));
                        });
                        numeric(ui, "Spacing", &mut p.spacing, false);
                        ui.horizontal(|ui| {
                            ui.label("And along");
                            for (k, name) in AXES.iter().enumerate() {
                                if k != p.axis {
                                    ui.selectable_value(&mut p.axis2, k, *name);
                                }
                            }
                        });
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
                ui.checkbox(&mut p.join, "Join into one body")
                    .on_hover_text("Union the copies with the original (they must touch)");
                if !self.pattern.join {
                    match self.pattern_copies(doc) {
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
                            ui.label(format!("{} curves, corners rounded outside", curves.len()));
                        }
                        Some(Err(e)) => {
                            ui.colored_label(Color32::LIGHT_RED, e.clone());
                        }
                        None => {}
                    }
                    if ui.button("Add outline   Enter").clicked() || enter {
                        self.commit_outline(doc);
                    }
                }
            }
            Tool::ShellPick => {
                ui.label("Click the face to leave open, like the top of a cup");
                numeric(ui, "Wall", &mut self.thickness, true);
            }
            Tool::Shell { normal, .. } => {
                ui.label(format!("Open face   {}", facing(*normal)));
                numeric(ui, "Wall", &mut self.thickness, true);
            }
            Tool::ExtrudePick => {
                ui.label(format!(
                    "Closed shapes   {}",
                    closed_loops(&doc.visible_curves()).len()
                ));
            }
            Tool::SketchExtrude { distance, .. } => {
                let hosted = matches!(self.extrude, Some((_, Some(_))));
                ui.label(if hosted {
                    "+ adds material, − cuts"
                } else {
                    "Makes a new body"
                });
                numeric(ui, "Distance", distance, false);
                if !hosted {
                    match self.new_body(doc) {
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
                    ui.horizontal(|ui| {
                        ui.label("Radius");
                        ui.add(
                            egui::DragValue::new(&mut self.sketch_radius)
                                .speed(0.1)
                                .clamp_range(0.001..=f64::MAX)
                                .suffix(" mm"),
                        );
                    });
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
        if let Some((id, candidate)) = self.candidate(doc) {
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
                                kernel.largest_round(
                                    &doc.bodies()[doc.index_of(id).unwrap()],
                                    &edges,
                                    self.chamfer,
                                    self.size(),
                                ),
                            ));
                        }
                        match self.hint {
                            Some((_, Some(r))) => ui.add(
                                egui::Label::new(format!(
                                    "Largest that works: {r:.9} mm. Press Max to use it."
                                ))
                                .wrap(true),
                            ),
                            _ => {
                                ui.add(egui::Label::new("No size works on these edges").wrap(true))
                            }
                        };
                    }
                }
            }
        }
        if self.active() && ui.button("Cancel   Esc").clicked() {
            self.cancel();
        }
        error
    }
}

/// The command behind toolbar button `index`, for Space to repeat.
fn toolbar_action(index: usize) -> Option<crate::commands::Action> {
    use crate::commands::Action::*;
    const ACTIONS: [crate::commands::Action; 21] = [
        Line,
        Circle,
        Arc,
        Extrude,
        Rectangle,
        Pull,
        Hole,
        Fillet,
        Move,
        Rotate,
        Combine,
        Measure,
        Revolve,
        Loft,
        Chamfer,
        Shell,
        SketchRectangle,
        Polygon,
        Pattern,
        Sweep,
        Pipe,
    ];
    ACTIONS.get(index.checked_sub(1)?).copied()
}
