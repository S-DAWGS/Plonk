//! The selected body's steps, in order, in the Inspector. Each step's main size can
//! be changed and the body rebuilt from its recipe; a step can be removed. Both are
//! one undo step, and a rebuild that fails shows the kernel's reason instead.
use cad_model::{Body, BodyId, Document, Feature};
use cad_occt::OcctKernel;
use egui::{Color32, RichText};

#[derive(Default)]
pub struct History {
    /// A step being edited: body, step index and the new size typed so far.
    editing: Option<(BodyId, usize, f64)>,
    error: Option<String>,
}

/// A step's name and its main size, with the size's label and unit.
pub fn describe(feature: &Feature) -> (String, Option<(&'static str, f64, &'static str)>) {
    match feature {
        Feature::Thread(t) => (
            format!(
                "{} thread Ø{} × {}",
                if t.internal { "Internal" } else { "External" },
                t.diameter,
                t.pitch
            ),
            Some(("length", t.length, "mm")),
        ),
        Feature::Hole { diameter, .. } => ("Hole".into(), Some(("Ø", *diameter, "mm"))),
        Feature::Fillet { radius, .. } => ("Fillet".into(), Some(("R", *radius, "mm"))),
        Feature::Chamfer { distance, .. } => ("Chamfer".into(), Some(("", *distance, "mm"))),
        Feature::Round { edges, size, bevel } => (
            format!(
                "{} on {} edge{}",
                if *bevel { "Chamfer" } else { "Fillet" },
                edges.len(),
                if edges.len() == 1 { "" } else { "s" }
            ),
            Some((if *bevel { "" } else { "R" }, *size, "mm")),
        ),
        Feature::Shell { thickness, .. } => ("Shell".into(), Some(("wall", *thickness, "mm"))),
        Feature::Push { distance, .. } => ("Push face".into(), Some(("", *distance, "mm"))),
        Feature::Extrude { distance, .. } => (
            if *distance > 0. { "Boss" } else { "Pocket" }.into(),
            Some(("", *distance, "mm")),
        ),
        Feature::Draft { angle, .. } => ("Draft".into(), Some(("", *angle, "°"))),
        Feature::RemoveFace { .. } => ("Delete face".into(), None),
        Feature::OffsetFace { distance, .. } => ("Offset face".into(), Some(("", *distance, "mm"))),
        Feature::Boolean { op, .. } => (op.label().into(), None),
    }
}

/// The step with its main size set to `value`.
pub fn resized(feature: &Feature, value: f64) -> Feature {
    let mut f = feature.clone();
    match &mut f {
        Feature::Thread(thread) => thread.length = value,
        Feature::Hole { diameter, .. } => *diameter = value,
        Feature::Fillet { radius, .. } => *radius = value,
        Feature::Chamfer { distance, .. }
        | Feature::Push { distance, .. }
        | Feature::Extrude { distance, .. }
        | Feature::OffsetFace { distance, .. } => *distance = value,
        Feature::Round { size, .. } => *size = value,
        Feature::Shell { thickness, .. } => *thickness = value,
        Feature::Draft { angle, .. } => *angle = value,
        Feature::Boolean { .. } | Feature::RemoveFace { .. } => {}
    }
    f
}

/// What the body started as, before any step.
fn base(body: &Body) -> String {
    if let Some((_, distance)) = body.profile() {
        format!("Extruded outline, {} mm", round(distance))
    } else if body.profile_solid().is_some() {
        "Revolve / loft / sweep".into()
    } else if body.is_mesh() {
        "Imported STL mesh (no editable faces)".into()
    } else if let Body::Imported { .. } = body {
        "Imported STEP solid".into()
    } else {
        let s = body.size();
        format!(
            "Block {} × {} × {} mm",
            round(s[0]),
            round(s[1]),
            round(s[2])
        )
    }
}

fn round(v: f64) -> f64 {
    (v * 1e6).round() / 1e6 + 0.
}

impl History {
    /// Draw the list for body `id`. Returns true when the body was rebuilt.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &OcctKernel,
        id: BodyId,
    ) -> bool {
        let Some(index) = doc.index_of(id) else {
            return false;
        };
        if self.editing.is_some_and(|(e, ..)| e != id) {
            self.editing = None;
            self.error = None;
        }
        let body = doc.bodies()[index].clone();
        let steps = body.features().to_vec();
        crate::units::section_header(ui, "History");
        ui.label(RichText::new(format!("0  {}", base(&body))).weak());
        let mut rebuilt: Option<Vec<Feature>> = None;
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        for (k, step) in steps.iter().enumerate() {
            let (name, size) = describe(step);
            ui.horizontal(|ui| {
                ui.label(format!("{}  {name}", k + 1));
                if let Some((label, value, unit)) = size {
                    let editing = matches!(self.editing, Some((_, i, _)) if i == k);
                    let mut shown = if let (true, Some((_, _, v))) = (editing, self.editing) {
                        v
                    } else {
                        value
                    };
                    if !label.is_empty() {
                        ui.label(label);
                    }
                    let field = egui::DragValue::new(&mut shown)
                        .custom_parser(crate::params::parse)
                        .speed(0.1)
                        .custom_formatter(|v, _| {
                            let t = format!("{v:.6}");
                            t.trim_end_matches('0').trim_end_matches('.').to_string()
                        })
                        .suffix(format!(" {unit}"));
                    if ui.add(field).changed() {
                        self.editing = Some((id, k, shown));
                        self.error = None;
                    }
                    if label == "Ø" {
                        ui.weak(format!("R {}", (shown / 2. * 1e6).round() / 1e6));
                    }
                }
                if size.is_some() {
                    if let Some(e) = crate::params::link_menu(ui, doc, kernel, id, k) {
                        self.error = Some(e);
                    }
                }
                if ui
                    .small_button("×")
                    .on_hover_text("Remove this step and rebuild the later ones")
                    .clicked()
                {
                    let mut list = steps.clone();
                    list.remove(k);
                    rebuilt = Some(list);
                }
            });
            if let Some((_, i, value)) = self.editing {
                if i == k {
                    ui.horizontal(|ui| {
                        if ui.button("Apply").clicked() || enter {
                            let mut list = steps.clone();
                            list[k] = resized(step, value);
                            rebuilt = Some(list);
                        }
                        if ui.button("Cancel").clicked() {
                            self.editing = None;
                            self.error = None;
                        }
                    });
                }
            }
        }
        if steps.is_empty() {
            ui.label(RichText::new("No steps yet: holes, fillets and the like appear here").weak());
        }
        if let Some(list) = rebuilt {
            let result = body
                .with_steps(list)
                .map_err(str::to_owned)
                .and_then(|new| {
                    kernel
                        .evaluate(&new)
                        .as_ref()
                        .as_ref()
                        .map_err(Clone::clone)?;
                    doc.modify(id, new).map_err(str::to_owned)
                });
            match result {
                Ok(()) => {
                    self.editing = None;
                    self.error = None;
                    return true;
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(Color32::LIGHT_RED, format!("Not rebuilt: {error}"));
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Point;

    #[test]
    fn edit_and_remove_steps_rebuild_the_body() {
        let kernel = OcctKernel::default();
        let hole = |d: f64| Feature::Hole {
            centre: [10., 5., 8.],
            direction: [0., 0., -1.],
            diameter: d,
        };
        let fillet = Feature::Fillet {
            start: [20., 0., 0.] as Point,
            end: [20., 0., 8.],
            radius: 1.,
        };
        let body = Body::extrude_rectangle([0.; 3], 20., 10., 8.)
            .unwrap()
            .with_feature(hole(4.))
            .unwrap()
            .with_feature(fillet.clone())
            .unwrap();
        let mut doc = Document::from_bodies(vec![body.clone()]);
        let id = doc.ids().next().unwrap();
        let volume = |b: &Body| kernel.evaluate(b).as_ref().as_ref().unwrap().facts.volume;
        // Widen the hole to 6 mm: the fillet is rebuilt after it.
        let steps = body.features().to_vec();
        let wider = body
            .with_steps(vec![resized(&steps[0], 6.), steps[1].clone()])
            .unwrap();
        doc.modify(id, wider.clone()).unwrap();
        let removed = std::f64::consts::PI * (9. - 4.) * 8.;
        assert!((volume(&body) - volume(&wider) - removed).abs() < 1e-6);
        // Remove the hole step: only the fillet is left.
        let no_hole = wider.with_steps(vec![steps[1].clone()]).unwrap();
        assert_eq!(no_hole.features(), &[fillet]);
        assert!(doc.undo());
        assert_eq!(doc.bodies()[0], body);
        assert_eq!(describe(&steps[0]).1, Some(("Ø", 4., "mm")));
    }
}
