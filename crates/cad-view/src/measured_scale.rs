//! Inspector section for STL meshes: scale the whole body to a length measured
//! with calipers.
use cad_model::{longest_axis, mesh_size, BodyId, Document};

pub struct Panel {
    axis: Option<usize>,
    text: String,
    message: Option<Result<String, String>>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            axis: None,
            text: String::new(),
            message: None,
        }
    }
}

/// Read a typed length in mm; commas and a trailing "mm" are fine.
pub fn parse_mm(text: &str) -> Result<f64, &'static str> {
    let t = text.trim().trim_end_matches("mm").trim().replace(',', ".");
    t.parse::<f64>()
        .map_err(|_| "Type the length as a number, like 42.0")
}

impl Panel {
    pub fn ui(&mut self, ui: &mut egui::Ui, doc: &mut Document, id: BodyId) {
        let Some(size) = doc.index_of(id).and_then(|i| mesh_size(&doc.bodies()[i])) else {
            return;
        };
        ui.separator();
        egui::CollapsingHeader::new("Scale to measured size")
            .id_source("measured-scale-panel")
            .show(ui, |ui| {
                ui.label(format!(
                    "Size now: {:.2} × {:.2} × {:.2} mm (W × D × H)",
                    size[0], size[1], size[2]
                ));
                let axis = *self.axis.get_or_insert_with(|| longest_axis(size));
                let mut pick = axis;
                ui.horizontal(|ui| {
                    ui.label("Measured side");
                    for (i, name) in ["X width", "Y depth", "Z height"].into_iter().enumerate() {
                        ui.selectable_value(&mut pick, i, name);
                    }
                });
                self.axis = Some(pick);
                ui.horizontal(|ui| {
                    ui.label("Real length");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.text)
                            .desired_width(70.)
                            .hint_text("42.0"),
                    );
                    ui.label("mm");
                });
                if ui
                    .button("Scale to measured size")
                    .on_hover_text("The whole body scales evenly, so its shape stays the same")
                    .clicked()
                {
                    self.message = Some(
                        parse_mm(&self.text)
                            .and_then(|mm| doc.scale_to_measured(id, pick, mm))
                            .map(|()| "Scaled. ⌘Z undoes it.".to_owned())
                            .map_err(str::to_owned),
                    );
                }
                match &self.message {
                    Some(Ok(text)) => {
                        ui.weak(text);
                    }
                    Some(Err(text)) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, text);
                    }
                    None => {}
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_typed_lengths() {
        assert_eq!(parse_mm(" 42.0 mm ").unwrap(), 42.0);
        assert_eq!(parse_mm("4,5").unwrap(), 4.5);
        assert!(parse_mm("abc").is_err());
        assert!(parse_mm("").is_err());
    }
}
