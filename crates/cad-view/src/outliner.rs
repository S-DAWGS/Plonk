//! Left-hand outliner: layers with show/lock switches, and the bodies and sketches
//! on each. Names rename on double-click; a dropdown moves an item between layers.
use cad_model::{BodyId, Document, SketchId};
use egui::{Color32, RichText};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Layer(usize),
    Body(BodyId),
    Sketch(SketchId),
}

#[derive(Default)]
pub struct Outliner {
    /// The item being renamed and its text so far.
    renaming: Option<(Item, String)>,
    /// Focus the rename field once, on the frame it appears; afterwards clicking
    /// elsewhere ends the rename.
    focus_rename: bool,
    workplanes: crate::workplanes::Panel,
}

impl Outliner {
    /// Draws the panel. Returns a body the user clicked, to select it.
    pub fn draw(
        &mut self,
        ctx: &egui::Context,
        doc: &mut Document,
        selected: Option<BodyId>,
    ) -> Option<BodyId> {
        let mut clicked = None;
        egui::SidePanel::left("outliner")
            .exact_width(200.)
            .resizable(false)
            .show(ctx, |ui| {
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.heading("Outliner");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("➕ Layer")
                            .on_hover_text("Add a layer")
                            .clicked()
                        {
                            let index = doc.add_layer(&format!("Layer {}", doc.layers().len() + 1));
                            self.renaming =
                                Some((Item::Layer(index), doc.layers()[index].name.clone()));
                            self.focus_rename = true;
                        }
                    });
                });
                ui.separator();
                self.workplanes.draw(ui, doc);
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for layer in 0..doc.layers().len() {
                            self.layer_row(ui, doc, layer);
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
                                if doc.ids().all(|id| doc.body_info(id).layer != layer)
                                    && doc
                                        .sketches()
                                        .iter()
                                        .all(|(id, _)| doc.sketch_info(*id).layer != layer)
                                {
                                    ui.label(RichText::new("empty").weak().italics());
                                }
                            });
                            ui.add_space(4.);
                        }
                    });
            });
        clicked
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
            let mut locked = layer.locked;
            let lock = if locked { "🔒" } else { "🔓" };
            if ui
                .toggle_value(&mut locked, lock)
                .on_hover_text("Locked items stay visible but can't be selected or edited")
                .changed()
            {
                doc.layer_mut(index).unwrap().locked = locked;
            }
            if let Named::Renamed(name) =
                self.name_response(ui, Item::Layer(index), &layer.name, false)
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
            match self.name_response(ui, Item::Body(id), &info.name, selected) {
                Named::Renamed(name) => {
                    info.name = name;
                    changed = true;
                }
                Named::Clicked => clicked = true,
                Named::Nothing => {}
            }
            changed |= layer_picker(ui, doc, ("body layer", id), &mut info.layer);
            if changed {
                doc.set_body_info(id, info);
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
                self.name_response(ui, Item::Sketch(id), &info.name, false)
            {
                info.name = name;
                changed = true;
            }
            ui.label(RichText::new(format!("{curves}")).weak())
                .on_hover_text(format!(
                    "{curves} curve{}",
                    if curves == 1 { "" } else { "s" }
                ));
            changed |= layer_picker(ui, doc, ("sketch layer", id), &mut info.layer);
            if changed {
                doc.set_sketch_info(id, info);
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
        let response = ui
            .add_sized([96., 18.], label)
            .on_hover_text("Double-click to rename");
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
    let colour = if *visible {
        Color32::from_gray(220)
    } else {
        Color32::from_gray(90)
    };
    let mut response = ui.add(egui::Button::new(RichText::new("👁").color(colour)).frame(false));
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
