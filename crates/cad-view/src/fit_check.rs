//! Fit Check: pick two faces, save the pair as a named check, and enter sizes
//! measured on the real parts to see the gap you'll actually get.
//!
//! Checks are worked out with the parts as modelled (not where Motion Studio has
//! moved them), because measured sizes refer to the parts themselves.
use crate::camera::{Line, View};
use cad_fit::{Allowance, FeatureKind, FeatureRef, FitCheck, FitReport, Part, Study};
use cad_model::{BodyId, Document, FaceId, Point, Tessellator};
use cad_occt::OcctKernel;
use egui::{Color32, RichText};
use glam::DVec3;
use std::rc::Rc;

#[derive(Default)]
pub struct FitCheckPanel {
    pub open: bool,
    first: Option<FeatureRef>,
    second: Option<FeatureRef>,
    name: String,
    /// The check whose gap is drawn in the viewport.
    shown: Option<usize>,
    /// Each saved check's result and the inputs it was worked out for.
    reports: Vec<(FitCheck, [usize; 2], Result<FitReport, String>)>,
    /// The print profile's allowance the reports were judged by.
    judged_by: Option<Allowance>,
    /// What the last "Make fit coupon" did.
    message: Option<String>,
}

impl FitCheckPanel {
    /// Forget picks and results (another scene was opened).
    pub fn reset(&mut self) {
        let open = self.open;
        *self = Self::default();
        self.open = open;
    }

    /// `allowance` and `material` come from the print profile chosen in Slice &
    /// Export; verdicts follow it.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        study: &mut Study,
        selected_face: Option<(BodyId, FaceId)>,
        kernel: &OcctKernel,
        allowance: Allowance,
        material: &str,
    ) {
        ui.heading("Fit Check");
        if self.judged_by != Some(allowance) {
            self.reports.clear();
            self.judged_by = Some(allowance);
        }
        // The panel only reads the document, except "Make fit coupon", which adds
        // bodies once everything else is drawn.
        let mut coupon_for = None;
        let doc_mut: &mut Document = doc;
        let doc: &Document = &*doc_mut;
        let name = |id: BodyId| doc.body_info(id).name;
        let describe = |feature: &Option<FeatureRef>| match feature {
            Some(f) if doc.index_of(f.body).is_some() => name(f.body),
            _ => "—".to_string(),
        };

        // Picking the two faces.
        let picked = selected_face.and_then(|(body, face)| {
            let mesh = kernel.shared_mesh(&doc.bodies()[doc.index_of(body)?]);
            point_on_face(&mesh, face).map(|point| FeatureRef { body, point })
        });
        if picked.is_none() && self.first.is_none() {
            ui.label(
                RichText::new(
                    "Pick a face (Face selection, key 3), then use it as the first or second side.",
                )
                .weak(),
            );
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(picked.is_some(), egui::Button::new("Use as first"))
                .clicked()
            {
                self.first = picked;
            }
            ui.label(describe(&self.first));
        });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(picked.is_some(), egui::Button::new("Use as second"))
                .clicked()
            {
                self.second = picked;
            }
            ui.label(describe(&self.second));
        });
        if let (Some(a), Some(b)) = (self.first, self.second) {
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut self.name);
            });
            if ui.button("Save fit check").clicked() {
                let title = if self.name.trim().is_empty() {
                    format!("{} to {}", name(a.body), name(b.body))
                } else {
                    self.name.trim().to_string()
                };
                study.fits.push(FitCheck::new(title, a, b));
                self.shown = Some(study.fits.len() - 1);
                (self.first, self.second, self.name) = (None, None, String::new());
            }
        }

        // Saved checks.
        study
            .fits
            .retain(|f| f.features.iter().all(|r| doc.index_of(r.body).is_some()));
        self.refresh(doc, study, kernel);
        let mut remove = None;
        for (index, fit) in study.fits.iter_mut().enumerate() {
            let report = self.reports.get(index).map(|(_, _, r)| r.clone());
            let title = match &report {
                Some(Ok(r)) => format!(
                    "{} · {} ({:.3} mm)",
                    fit.name,
                    r.verdict.label(),
                    r.predicted_mm
                ),
                _ => fit.name.clone(),
            };
            egui::CollapsingHeader::new(title)
                .id_source(("fit", index))
                .show(ui, |ui| {
                    match &report {
                        Some(Ok(r)) => {
                            ui.label(format!("As modelled {:.3} mm", r.design.mm));
                            if r.overlapping {
                                ui.colored_label(
                                    Color32::LIGHT_RED,
                                    "The modelled faces already overlap",
                                );
                            }
                            for (side, kind) in r.kinds.iter().enumerate() {
                                measured_size(ui, side, *kind, &mut fit.measured[side]);
                            }
                            optional_mm(ui, "Measured gap", &mut fit.measured_gap, r.design.mm);
                            let colour = match r.verdict {
                                cad_fit::Verdict::Interference => Color32::from_rgb(255, 110, 96),
                                cad_fit::Verdict::Tight => Color32::from_rgb(255, 196, 92),
                                _ => Color32::from_rgb(140, 220, 150),
                            };
                            ui.colored_label(
                                colour,
                                format!("Expect {:.3} mm · {}", r.predicted_mm, r.verdict.label()),
                            );
                        }
                        Some(Err(problem)) => {
                            ui.colored_label(Color32::LIGHT_RED, problem);
                        }
                        None => {}
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(self.shown == Some(index), "Show")
                            .clicked()
                        {
                            self.shown = (self.shown != Some(index)).then_some(index);
                        }
                        if ui.small_button("Delete").clicked() {
                            remove = Some(index);
                        }
                        if matches!(&report, Some(Ok(_)))
                            && ui
                                .small_button("Make fit coupon")
                                .on_hover_text(
                                    "Add a test print: five pegs (or tabs) around this gap",
                                )
                                .clicked()
                        {
                            coupon_for = Some(index);
                        }
                    });
                });
        }
        if let Some(index) = remove {
            study.fits.remove(index);
            self.shown = None;
        }
        if let Some(message) = &self.message {
            ui.label(RichText::new(message).color(Color32::from_rgb(140, 220, 150)));
        }
        ui.label(
            RichText::new(format!(
                "Verdicts for {material} (set in Slice & Export): tight under {:.2} mm, loose over {:.2} mm.",
                allowance.tight_below, allowance.loose_above
            ))
            .weak()
            .small(),
        );
        if let Some(index) = coupon_for {
            self.make_coupon(doc_mut, study, index);
        }
    }

    /// Add the coupon for check `index` beside the model, as one undo step.
    fn make_coupon(&mut self, doc: &mut Document, study: &Study, index: usize) {
        let Some((_, _, Ok(report))) = self.reports.get(index) else {
            return;
        };
        let right = doc
            .bodies()
            .iter()
            .map(|b| b.bounds().1[0])
            .fold(0., f64::max);
        let front = doc
            .bodies()
            .iter()
            .map(|b| b.bounds().0[1])
            .fold(f64::INFINITY, f64::min);
        let corner = [right + 10., if front.is_finite() { front } else { 0. }, 0.];
        match cad_fit::coupon::coupon(report, corner) {
            Ok(coupon) => {
                let name = &study.fits[index].name;
                let ids = doc.add_all(coupon.bodies);
                for (id, part) in ids.into_iter().zip(["holes", "pegs"]) {
                    let mut info = doc.body_info(id);
                    info.name = format!("Coupon {part} · {name}");
                    doc.set_body_info(id, info);
                }
                self.message = Some(format!("Added a fit coupon. {}", coupon.description));
            }
            Err(problem) => self.message = Some(problem),
        }
    }

    /// Work out any check whose inputs changed.
    fn refresh(&mut self, doc: &Document, study: &Study, kernel: &OcctKernel) {
        self.reports.truncate(study.fits.len());
        for (index, fit) in study.fits.iter().enumerate() {
            let meshes = fit.features.map(|f| {
                let body = &doc.bodies()[doc.index_of(f.body).expect("kept above")];
                kernel.shared_mesh(body)
            });
            let key = meshes.clone().map(|m| Rc::as_ptr(&m) as usize);
            let current = self
                .reports
                .get(index)
                .is_some_and(|(old, k, _)| old == fit && *k == key);
            if current {
                continue;
            }
            let parts = [0, 1].map(|i| Part::new(fit.features[i].body, &meshes[i]));
            let report =
                fit.evaluate_with([&parts[0], &parts[1]], self.judged_by.unwrap_or_default());
            let entry = (fit.clone(), key, report);
            if index < self.reports.len() {
                self.reports[index] = entry;
            } else {
                self.reports.push(entry);
            }
        }
    }

    /// The shown check's gap, between its two closest points.
    pub fn overlay_lines(&self, view: View) -> Vec<Line> {
        let Some(Some((_, _, Ok(report)))) = self
            .shown
            .filter(|_| self.open)
            .map(|i| self.reports.get(i))
        else {
            return Vec::new();
        };
        let [a, b] = report.design.points.map(|p| {
            let [x, y, _] = view.project(p);
            [x, y, 0.0005]
        });
        let mut lines = vec![Line {
            a,
            b,
            color: [0.55, 0.95, 0.60],
            width: 2.2,
            bias: 0.,
        }];
        // Short ticks at both ends, so a tiny gap still shows.
        for end in [a, b] {
            lines.push(Line {
                a: [end[0] - 0.012, end[1], end[2]],
                b: [end[0] + 0.012, end[1], end[2]],
                color: [0.55, 0.95, 0.60],
                width: 2.2,
                bias: 0.,
            });
        }
        lines
    }
}

/// A point inside face `face`: the middle of its largest triangle.
fn point_on_face(mesh: &cad_model::Mesh, face: FaceId) -> Option<Point> {
    mesh.triangles
        .iter()
        .zip(&mesh.triangle_faces)
        .filter(|(_, f)| **f == face)
        .map(|(t, _)| t.map(|i| DVec3::from_array(mesh.vertices[i])))
        .max_by(|a, b| area(a).total_cmp(&area(b)))
        .map(|[a, b, c]| ((a + b + c) / 3.).to_array())
}

fn area([a, b, c]: &[DVec3; 3]) -> f64 {
    (*b - *a).cross(*c - *a).length()
}

/// The designed size of one side, and a field for its measured diameter.
fn measured_size(ui: &mut egui::Ui, side: usize, kind: FeatureKind, measured: &mut Option<f64>) {
    let which = if side == 0 { "First" } else { "Second" };
    match kind {
        FeatureKind::Boss { diameter } => optional_mm(
            ui,
            &format!("{which}: boss Ø{diameter:.3}, measured Ø"),
            measured,
            diameter,
        ),
        FeatureKind::Hole { diameter } => optional_mm(
            ui,
            &format!("{which}: hole Ø{diameter:.3}, measured Ø"),
            measured,
            diameter,
        ),
        FeatureKind::Flat => {
            ui.label(format!("{which}: flat face"));
        }
        FeatureKind::Other => {
            ui.label(format!("{which}: curved face"));
        }
    }
}

/// A number that may be left out: "Enter" to add it, "Clear" to remove it.
fn optional_mm(ui: &mut egui::Ui, label: &str, value: &mut Option<f64>, start: f64) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        match value {
            Some(v) => {
                ui.add(
                    egui::DragValue::new(v)
                        .speed(0.01)
                        .suffix(" mm")
                        .max_decimals(3),
                );
                if ui.small_button("Clear").clicked() {
                    *value = None;
                }
            }
            None => {
                if ui.small_button("Enter").clicked() {
                    *value = Some((start * 1000.).round() / 1000.);
                }
            }
        }
    });
}
