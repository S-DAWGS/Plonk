use cad_model::{Document, PlaneAxis, Workplane};
use egui::{self, Ui};

struct Draft {
    index: Option<usize>,
    name: String,
    axis: PlaneAxis,
    offset: f64,
}

#[derive(Default)]
pub struct Panel {
    draft: Option<Draft>,
}

impl Panel {
    pub fn draw(&mut self, ui: &mut Ui, doc: &mut Document) {
        let mut selected = doc.active_workplane_index();
        ui.horizontal(|ui| {
            ui.strong("Workplane");
            if ui
                .small_button("+")
                .on_hover_text("Add a named workplane")
                .clicked()
            {
                self.draft = Some(Draft {
                    index: None,
                    name: format!("Plane {}", doc.workplanes().len() + 1),
                    axis: PlaneAxis::XY,
                    offset: 0.,
                });
            }
            if let Some(index) = selected {
                if ui.small_button("Edit").clicked() {
                    let plane = &doc.workplanes()[index];
                    self.draft = Some(Draft {
                        index: Some(index),
                        name: plane.name().into(),
                        axis: plane.axis(),
                        offset: plane.offset(),
                    });
                }
            }
        });
        egui::ComboBox::from_id_source("active-workplane")
            .width(ui.available_width() - 10.)
            .selected_text(
                doc.active_workplane()
                    .map_or("Auto · face or XY", Workplane::name),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selected, None, "Auto · face or XY");
                for (index, plane) in doc.workplanes().iter().enumerate() {
                    ui.selectable_value(
                        &mut selected,
                        Some(index),
                        format!(
                            "{} · {} {} mm",
                            plane.name(),
                            plane.axis().label(),
                            plane.offset()
                        ),
                    );
                }
            });
        if doc.active_workplane_index() != selected {
            doc.activate_workplane(selected)
                .expect("workplane selected from the current list");
            self.draft = None;
        }
        if let Some(draft) = &mut self.draft {
            ui.add(egui::TextEdit::singleline(&mut draft.name).hint_text("Workplane name"));
            ui.horizontal(|ui| {
                for axis in PlaneAxis::ALL {
                    ui.selectable_value(&mut draft.axis, axis, axis.label());
                }
            });
            ui.horizontal(|ui| {
                ui.label("Offset");
                ui.add(
                    egui::DragValue::new(&mut draft.offset)
                        .speed(0.1)
                        .suffix(" mm"),
                );
            });
            let value = Workplane::new(&draft.name, draft.axis, draft.offset);
            let mut close = false;
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(value.is_ok(), egui::Button::new("Apply"))
                    .clicked()
                {
                    let plane = value.expect("validated workplane");
                    let index = if let Some(index) = draft.index {
                        doc.replace_workplane(index, plane);
                        index
                    } else {
                        doc.add_workplane(plane)
                    };
                    doc.activate_workplane(Some(index))
                        .expect("workplane exists");
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
                if let Some(index) = draft.index {
                    if ui.small_button("Remove").clicked() {
                        doc.remove_workplane(index);
                        close = true;
                    }
                }
            });
            if close {
                self.draft = None;
            }
        }
    }
}
