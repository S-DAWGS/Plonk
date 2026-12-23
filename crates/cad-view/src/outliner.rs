//! Left-hand outliner: layers with show/lock switches, and the bodies and sketches
//! on each. Names rename on double-click. Drag a row onto another layer (or use
//! its dropdown) to move it there; Undo puts it back.
use crate::theme::Icon;
use crate::versions::{self, Version};
use cad_model::{BodyId, Document, SketchId};
use egui::RichText;
use std::path::{Path, PathBuf};

/// The left panel shows layers, or the step list and saved versions.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Layers,
    History,
    Params,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Layer(usize),
    Body(BodyId),
    Sketch(SketchId),
}

#[derive(Default)]
pub struct Outliner {
    /// The Sizes (parameters) tab.
    params: crate::params::Panel,
    /// The item being renamed and its text so far.
    renaming: Option<(Item, String)>,
    /// Focus the rename field once, on the frame it appears; afterwards clicking
    /// elsewhere ends the rename.
    focus_rename: bool,
    workplanes: crate::workplanes::Panel,
    /// A message for the status bar, e.g. why a drop was refused.
    pub status: Option<String>,
    pub tab: Tab,
    /// A History step was clicked: the app resets its tools and selection.
    pub jumped: bool,
    /// A version the user asked to restore, for the app to load.
    pub restore: Option<Version>,
    /// Re-read the versions folder on the next draw (after a save).
    pub refresh_versions: bool,
    versions: Vec<Version>,
    versions_for: Option<PathBuf>,
    /// The name being typed for a new version.
    naming: Option<String>,
}

/// What a dragged row carries.
#[derive(Clone, Copy)]
enum Dragged {
    Body(BodyId),
    Sketch(SketchId),
}

impl Outliner {
    /// Keep History open and its saved versions, but forget pending sizes from
    /// the replaced scene. Only call after the replacement succeeds.
    pub fn version_restored(&mut self) {
        self.params.discard_scene_work();
        self.refresh_versions = true;
    }

    pub fn cancel_engine_work(&mut self) {
        self.params.cancel_engine_work();
    }

    pub fn template_busy(&self) -> bool {
        self.params.template_busy()
    }

    pub fn poll_template(&mut self, doc: &mut Document) -> Option<crate::template_meshes::Prepared> {
        let (meshes, error) = self.params.poll_template(doc);
        if let Some(error) = error { self.status = Some(error); }
        meshes
    }

    /// Draws the panel. Returns a body the user clicked, to select it.
    /// Open the History tab with the "Save version" name field ready.
    pub fn start_naming(&mut self) {
        self.tab = Tab::History;
        self.naming = Some(String::new());
        self.focus_rename = true;
    }

    pub fn draw(
        &mut self,
        ctx: &egui::Context,
        doc: &mut Document,
        kernel: &crate::engine_setting::Kernel,
        selected: Option<BodyId>,
        scene: Option<&Path>,
        dock: &mut crate::panel_dock::Layout,
        template_meshes: &crate::template_meshes::TemplateMeshes,
    ) -> Option<BodyId> {
        let mut clicked = None;
        crate::panel_dock::show(
            ctx,
            dock,
            crate::panel_dock::Panel::Layers,
            200.,
            185. ..=320.,
            crate::theme::sidebar_frame(ctx),
            |ui| {
                ui.horizontal(|ui| {
                    for (tab, name) in [(Tab::Layers, "Layers"), (Tab::History, "History"), (Tab::Params, "Sizes")] {
                        let text = RichText::new(name).size(13.5);
                        let text = if self.tab == tab { text.strong() } else { text.weak() };
                        if ui.selectable_label(self.tab == tab, text).clicked() {
                            self.tab = tab;
                        }
                    }
                    if self.tab != Tab::Layers {
                        return;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("+").on_hover_text("Add a layer").clicked() {
                            let index = doc.add_layer(&format!("Layer {}", doc.layers().len() + 1));
                            self.renaming =
                                Some((Item::Layer(index), doc.layers()[index].name.clone()));
                            self.focus_rename = true;
                        }
                    });
                });
                ui.separator();
                if self.tab == Tab::History {
                    self.history(ui, doc, scene);
                    return;
                }
                if self.tab == Tab::Params {
                    self.params.ui(ui, doc, kernel, template_meshes);
                    return;
                }
                self.workplanes.draw(ui, doc);
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let dragging =
                            egui::DragAndDrop::payload::<Dragged>(ctx).map(|p| *p);
                        for layer in 0..doc.layers().len() {
                            let group = ui.vertical(|ui| {
                                self.layer_row(ui, doc, layer);
                                if crate::board::is_board_layer(doc, layer)
                                    && ui
                                        .small_button("Copy board as one part")
                                        .on_hover_text("Adds the whole circuit board, parts and all, as one solid on the Parts layer. Use it to cut a pocket in a case, join it to a model, or export it.")
                                        .clicked()
                                {
                                    self.status = Some(match crate::board::copy_as_one(doc, kernel) {
                                        Ok((id, name)) => {
                                            clicked = Some(id);
                                            format!("Added {name} as one part. ⌘Z takes it away.")
                                        }
                                        Err(error) => format!("Couldn't copy the board: {error}"),
                                    });
                                }
                                ui.indent(("layer items", layer), |ui| {
                                    let bodies: Vec<BodyId> = doc
                                        .ids()
                                        .filter(|&id| doc.body_info(id).layer == layer)
                                        .collect();
                                    for id in bodies {
                                        if self.body_row(ui, doc, id, selected == Some(id)) {
                                            clicked = Some(id);
                                        }
                                    }
                                    let sketches: Vec<(SketchId, usize)> = doc
                                        .sketches()
                                        .into_iter()
                                        .filter(|(id, _)| doc.sketch_info(*id).layer == layer)
                                        .map(|(id, members)| (id, members.len()))
                                        .collect();
                                    for (id, count) in sketches {
                                        self.sketch_row(ui, doc, id, count);
                                    }
                                });
                            });
                            // The whole layer (its row and its items) is the drop target.
                            let rect = group.response.rect.expand2(egui::vec2(4., 2.));
                            if let Some(payload) = dragging {
                                if ui.rect_contains_pointer(rect) {
                                    ui.painter().rect_stroke(
                                        rect,
                                        6.,
                                        egui::Stroke::new(1.5, ui.visuals().selection.stroke.color),
                                    );
                                    if ui.input(|i| i.pointer.any_released()) {
                                        egui::DragAndDrop::clear_payload(ctx);
                                        self.drop_on(doc, payload, layer);
                                    }
                                }
                            }
                            ui.add_space(4.);
                        }
                    });
            },
        );
        // The row being dragged follows the pointer.
        if let (Some(payload), Some(at)) = (
            egui::DragAndDrop::payload::<Dragged>(ctx),
            ctx.pointer_interact_pos(),
        ) {
            let name = match *payload {
                Dragged::Body(id) => doc.body_info(id).name,
                Dragged::Sketch(id) => doc.sketch_info(id).name,
            };
            egui::Area::new(egui::Id::new("outliner-drag"))
                .order(egui::Order::Tooltip)
                .fixed_pos(at + egui::vec2(12., 6.))
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(name);
                    });
                });
        }
        clicked
    }

    /// The step list (click one to go back or forward to it) and the scene's
    /// saved versions.
    fn history(&mut self, ui: &mut egui::Ui, doc: &mut Document, scene: Option<&Path>) {
        let (done, undone) = doc.steps();
        let (done, undone): (Vec<String>, Vec<String>) = (
            done.into_iter().map(str::to_owned).collect(),
            undone.into_iter().map(str::to_owned).collect(),
        );
        ui.strong("Steps");
        let mut jump = None;
        egui::ScrollArea::vertical()
            .id_source("history-steps")
            .max_height(ui.available_height() * 0.55)
            .stick_to_bottom(true)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let now = done.len();
                let rows = std::iter::once("Start".to_owned())
                    .chain(done.iter().cloned())
                    .chain(undone.iter().cloned());
                for (depth, name) in rows.enumerate() {
                    let text = if depth > now {
                        RichText::new(&name).weak().italics()
                    } else {
                        RichText::new(&name)
                    };
                    let row = ui.selectable_label(depth == now, text);
                    let row = if depth > now {
                        row.on_hover_text("Undone. Click to bring it back.")
                    } else if depth < now {
                        row.on_hover_text("Click to go back to here")
                    } else {
                        row
                    };
                    if row.clicked() && depth != now {
                        jump = Some(depth);
                    }
                }
            });
        if !undone.is_empty() {
            ui.label(
                RichText::new("Greyed steps are undone. Changing something now drops them.")
                    .small()
                    .weak(),
            );
        }
        if let Some(depth) = jump {
            if doc.jump_to(depth) {
                self.jumped = true;
            }
        }
        ui.separator();
        ui.strong("Versions");
        let Some(scene) = scene else {
            ui.label(RichText::new("Save the scene once (⌘S) to keep versions of it.").weak());
            return;
        };
        if self.refresh_versions || self.versions_for.as_deref() != Some(scene) {
            self.versions = versions::list(scene);
            self.versions_for = Some(scene.to_owned());
            self.refresh_versions = false;
        }
        if let Some(name) = &mut self.naming {
            let field = ui.add(
                egui::TextEdit::singleline(name)
                    .hint_text("Name, e.g. before fillets")
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.focus_rename) {
                field.request_focus();
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape));
            ui.horizontal(|ui| {
                let save = ui.button("Save version").clicked() || enter;
                if save {
                    let name = name.trim().to_owned();
                    self.status = Some(
                        match versions::save(scene, doc, &name, false) {
                            Ok(_) => format!("Saved version \"{}\"", if name.is_empty() { "Untitled" } else { &name }),
                            Err(e) => format!("Couldn't save the version: {e}"),
                        },
                    );
                    self.refresh_versions = true;
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
            if close {
                self.naming = None;
            }
        } else if ui
            .button("Save version…")
            .on_hover_text("Keep this moment with a name · ⌥⌘S")
            .clicked()
        {
            self.start_naming();
        }
        if self.versions.is_empty() {
            ui.label(
                RichText::new("None yet. Each ⌘S keeps one automatically, too.")
                    .small()
                    .weak(),
            );
        }
        egui::ScrollArea::vertical()
            .id_source("history-versions")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for version in &self.versions {
                    ui.horizontal(|ui| {
                        let title = if version.auto {
                            RichText::new("Saved").weak()
                        } else {
                            RichText::new(&version.name).strong()
                        };
                        ui.label(title);
                        ui.label(RichText::new(versions::ago(version.saved)).small().weak());
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .small_button("Restore")
                            .on_hover_text("Go back to this version. What you have now is kept as a version first.")
                            .clicked()
                        {
                            self.restore = Some(version.clone());
                        }
                        if ui
                            .small_button("Save copy…")
                            .on_hover_text("Save this version as its own scene file")
                            .clicked()
                        {
                            let stem = scene
                                .file_stem()
                                .map_or("scene".into(), |s| s.to_string_lossy().into_owned());
                            if let Some(mut to) = rfd::FileDialog::new()
                                .set_title("Save this version as a scene")
                                .set_file_name(format!("{stem} - {}.cadscene", version.name))
                                .add_filter("Plonk scene", &["cadscene"])
                                .save_file()
                            {
                                if to.extension().is_none() {
                                    to.set_extension("cadscene");
                                }
                                self.status = Some(match std::fs::copy(&version.path, &to) {
                                    Ok(_) => format!("Saved a copy at {}", to.display()),
                                    Err(e) => format!("Couldn't save the copy: {e}"),
                                });
                            }
                        }
                    });
                    ui.add_space(2.);
                }
            });
    }

    /// Move a dropped row to `layer`, unless that would mix the circuit
    /// board's own pieces with other bodies.
    fn drop_on(&mut self, doc: &mut Document, payload: Dragged, layer: usize) {
        let board = crate::board::LAYER;
        let on_board = |doc: &Document, layer: usize| {
            !doc.pcb().is_empty() && doc.layers().get(layer).is_some_and(|l| l.name == board)
        };
        let (bodies, sketches, from) = match payload {
            Dragged::Body(id) => (vec![id], vec![], doc.body_info(id).layer),
            Dragged::Sketch(id) => (vec![], vec![id], doc.sketch_info(id).layer),
        };
        if from != layer && (on_board(doc, from) || on_board(doc, layer)) {
            self.status = Some(format!(
                "The \"{board}\" layer holds the PCB's 3D pieces, so things can't be dragged on or off it. Duplicate a piece (⌘D) to get a copy you can move."
            ));
            return;
        }
        if doc.move_to_layer(&bodies, &sketches, layer) {
            self.status = Some(format!("Moved to {}. ⌘Z puts it back.", doc.layers()[layer].name));
        }
    }

    fn layer_row(&mut self, ui: &mut egui::Ui, doc: &mut Document, index: usize) {
        let layer = doc.layers()[index].clone();
        ui.horizontal(|ui| {
            let mut visible = layer.visible;
            if eye(ui, &mut visible)
                .on_hover_text("Show or hide everything on this layer")
                .changed()
            {
                doc.layer_mut(index).unwrap().visible = visible;
            }
            let icon = if layer.locked {
                Icon::Lock
            } else {
                Icon::Unlock
            };
            if icon
                .button(ui, "Lock layer", layer.locked, false)
                .on_hover_text(if layer.locked {
                    "Unlock layer"
                } else {
                    "Lock layer"
                })
                .clicked()
            {
                doc.layer_mut(index).unwrap().locked = !layer.locked;
            }
            if let Named::Renamed(name) =
                self.name_response(ui, Item::Layer(index), &layer.name, false, None)
            {
                doc.layer_mut(index).unwrap().name = name;
            }
        });
    }

    /// Returns true when the body's name was clicked.
    fn body_row(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        id: BodyId,
        selected: bool,
    ) -> bool {
        let mut info = doc.body_info(id);
        let mut clicked = false;
        ui.horizontal(|ui| {
            let mut changed = eye(ui, &mut info.visible)
                .on_hover_text("Show or hide this body")
                .changed();
            match self.name_response(ui, Item::Body(id), &info.name, selected, Dragged::Body(id)) {
                Named::Renamed(name) => {
                    info.name = name;
                    changed = true;
                }
                Named::Clicked => clicked = true,
                Named::Nothing => {}
            }
            let mut layer = info.layer;
            if changed {
                doc.set_body_info(id, info);
            }
            if layer_picker(ui, doc, ("body layer", id), &mut layer) {
                self.drop_on(doc, Dragged::Body(id), layer);
            }
        });
        clicked
    }

    fn sketch_row(&mut self, ui: &mut egui::Ui, doc: &mut Document, id: SketchId, curves: usize) {
        let mut info = doc.sketch_info(id);
        ui.horizontal(|ui| {
            let mut changed = eye(ui, &mut info.visible)
                .on_hover_text("Show or hide this sketch")
                .changed();
            if let Named::Renamed(name) =
                self.name_response(ui, Item::Sketch(id), &info.name, false, Dragged::Sketch(id))
            {
                info.name = name;
                changed = true;
            }
            ui.label(RichText::new(format!("{curves}")).weak())
                .on_hover_text(format!(
                    "{curves} curve{}",
                    if curves == 1 { "" } else { "s" }
                ));
            let mut layer = info.layer;
            if changed {
                doc.set_sketch_info(id, info);
            }
            if layer_picker(ui, doc, ("sketch layer", id), &mut layer) {
                self.drop_on(doc, Dragged::Sketch(id), layer);
            }
        });
    }

    /// A name label that selects on click and turns into a text field on double-click.
    fn name_response(
        &mut self,
        ui: &mut egui::Ui,
        item: Item,
        name: &str,
        selected: bool,
        drag: impl Into<Option<Dragged>>,
    ) -> Named {
        if let Some((editing, text)) = &mut self.renaming {
            if *editing == item {
                let field = ui.add(egui::TextEdit::singleline(text).desired_width(90.));
                if std::mem::take(&mut self.focus_rename) {
                    field.request_focus();
                }
                let done = ui.input(|i| i.key_pressed(egui::Key::Enter)) || field.lost_focus();
                let cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
                if cancel {
                    self.renaming = None;
                } else if done {
                    let text = text.trim().to_string();
                    self.renaming = None;
                    if !text.is_empty() && text != name {
                        return Named::Renamed(text);
                    }
                }
                return Named::Nothing;
            }
        }
        let label = egui::SelectableLabel::new(selected, name);
        let drag = drag.into();
        let mut response = ui.add_sized([72., 20.], label);
        if let Some(payload) = drag {
            response = response.interact(egui::Sense::click_and_drag());
            if response.drag_started() {
                egui::DragAndDrop::set_payload(ui.ctx(), payload);
            }
            if response.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
        }
        let response = response.on_hover_text(if drag.is_some() {
            "Double-click to rename · Drag onto another layer to move it"
        } else {
            "Double-click to rename"
        });
        if response.double_clicked() {
            self.renaming = Some((item, name.to_string()));
            self.focus_rename = true;
            Named::Nothing
        } else if response.clicked() {
            Named::Clicked
        } else {
            Named::Nothing
        }
    }
}

enum Named {
    Nothing,
    Clicked,
    Renamed(String),
}

/// Eye toggle: bright when shown, dim when hidden.
fn eye(ui: &mut egui::Ui, visible: &mut bool) -> egui::Response {
    let icon = if *visible { Icon::Eye } else { Icon::EyeOff };
    let mut response = icon.button(ui, "Visibility", false, false);
    if response.clicked() {
        *visible = !*visible;
        response.mark_changed();
    }
    response
}

/// A small dropdown of layer names. Returns true when the layer changed.
fn layer_picker(
    ui: &mut egui::Ui,
    doc: &Document,
    id: impl std::hash::Hash,
    layer: &mut usize,
) -> bool {
    let before = *layer;
    let current = doc
        .layers()
        .get(*layer)
        .map_or("?", |l| l.name.as_str())
        .to_string();
    egui::ComboBox::from_id_source(id)
        .width(18.)
        .selected_text("")
        .show_ui(ui, |ui| {
            ui.label(RichText::new("Move to layer").weak());
            for (index, l) in doc.layers().iter().enumerate() {
                ui.selectable_value(layer, index, &l.name);
            }
        })
        .response
        .on_hover_text(format!("On layer: {current}"));
    *layer != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Body;

    #[test]
    fn version_restored_keeps_history_open_and_requests_refresh() {
        let mut outliner = Outliner { tab: Tab::History, ..Outliner::default() };
        outliner.version_restored();
        assert!(outliner.tab == Tab::History);
        assert!(outliner.refresh_versions);
        assert!(!outliner.template_busy());
    }

    #[test]
    fn dropping_moves_to_the_layer_but_keeps_the_board_layer_apart() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
        let id = doc.id_at(0).unwrap();
        let hardware = doc.add_layer("Hardware");
        let mut outliner = Outliner::default();
        outliner.drop_on(&mut doc, Dragged::Body(id), hardware);
        assert_eq!(doc.body_info(id).layer, hardware);
        assert!(outliner.status.take().unwrap().starts_with("Moved to Hardware"));
        doc.undo();
        assert_eq!(doc.body_info(id).layer, cad_model::PARTS_LAYER);

        // With a PCB in the scene, its layer is off limits both ways.
        let kernel = crate::test_engine::kernel();
        let pcb = cad_pcb::Pcb::rectangle(20., 10.);
        crate::board::import(&mut doc, &kernel, &cad_pcb::kicad::write(&pcb), "test").unwrap();
        let board_layer = doc
            .layers()
            .iter()
            .position(|l| l.name == crate::board::LAYER)
            .unwrap();
        outliner.drop_on(&mut doc, Dragged::Body(id), board_layer);
        assert_eq!(doc.body_info(id).layer, cad_model::PARTS_LAYER);
        assert!(outliner.status.take().unwrap().contains("can't be dragged"));
        let piece = doc.ids().find(|&b| doc.body_info(b).layer == board_layer).unwrap();
        outliner.drop_on(&mut doc, Dragged::Body(piece), hardware);
        assert_eq!(doc.body_info(piece).layer, board_layer);
    }
}
