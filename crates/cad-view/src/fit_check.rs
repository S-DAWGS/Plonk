//! Fit Check: pick two faces, save the pair as a named check, and enter sizes
//! measured on the real parts to see the gap you'll actually get.
//!
//! Checks are worked out with the parts as modelled (not where Motion Studio has
//! moved them), because measured sizes refer to the parts themselves.
use crate::camera::{Line, View};
use cad_fit::measured_fit::{self, SampleShape};
use cad_fit::{Allowance, FeatureKind, FeatureRef, FitCheck, FitReport, Part, Study};
use cad_model::{BodyId, Document, FaceId, Mesh, Point, Surface};
use crate::engine_setting::Kernel;
use egui::{Color32, RichText};
use glam::DVec3;
use std::rc::{Rc, Weak};

#[derive(Default)]
pub struct FitCheckPanel {
    pub open: bool,
    first: Option<FeatureRef>,
    second: Option<FeatureRef>,
    name: String,
    /// The check whose gap is drawn in the viewport.
    shown: Option<usize>,
    /// Each saved check's result and the inputs it was worked out for.
    reports: Vec<(FitCheck, Option<[Weak<Mesh>; 2]>, Result<FitReport, String>)>,
    /// The print profile's allowance the reports were judged by.
    judged_by: Option<Allowance>,
    /// What the last "Make fit coupon" did.
    message: Option<Result<String, String>>,
    measured_test: MeasuredTest,
}

/// The analytic fallback is useful for display, not for measured geometry.
/// Require evaluated valid parts before resolving a fit feature or computing a gap.
fn checked_fit_mesh(doc: &Document, kernel: &Kernel, id: BodyId) -> Result<Rc<Mesh>, String> {
    let body = &doc.bodies()[doc.index_of(id).ok_or("A fit part no longer exists")?];
    let name = doc.body_info(id).name;
    let evaluated = kernel.evaluate(body);
    let solid = evaluated.as_ref().as_ref().map_err(|error| format!("Fit check cannot evaluate {name}: {error}"))?;
    if !solid.facts.valid || solid.mesh.mesh.triangles.is_empty() {
        return Err(format!("Fit check cannot measure {name}: its actual geometry is invalid or empty."));
    }
    Ok(solid.mesh.mesh.clone())
}

type MeasuredPick = (BodyId, FaceId, SampleShape, f64);

struct MeasuredTest {
    manual: Option<SampleShape>,
    picked: Option<MeasuredPick>,
    // OCCT returns the identical Rc while geometry is unchanged. A Weak
    // keeps its allocation identity unique without retaining the full mesh.
    checked: Option<(MeasuredPick, std::rc::Weak<cad_model::Mesh>)>,
    measured: String,
    clearance: f64,
    step: f64,
    depth: f64,
    status: Option<String>,
}

impl Default for MeasuredTest {
    fn default() -> Self {
        Self {
            manual: None,
            picked: None,
            checked: None,
            measured: String::new(),
            clearance: 0.2,
            step: 0.1,
            depth: 5.,
            status: None,
        }
    }
}

impl MeasuredTest {
    fn pick(doc: &Document, kernel: &Kernel, id: BodyId, face: FaceId) -> Option<MeasuredPick> {
        let mesh = checked_fit_mesh(doc, kernel, id).ok()?;
        Self::pick_mesh(id, face, &mesh)
    }

    fn pick_mesh(id: BodyId, face: FaceId, mesh: &cad_model::Mesh) -> Option<MeasuredPick> {
        let Surface::Cylinder { radius } = *mesh.faces.get(face.0)? else { return None };
        let shape = SampleShape::from_feature(Part::new(id, mesh).feature_kind(face))?;
        Some((id, face, shape, radius * 2.))
    }

    fn select_manual(&mut self, shape: SampleShape) {
        if self.manual != Some(shape) {
            self.measured.clear();
            self.status = None;
        }
        self.picked = None;
        self.checked = None;
        self.manual = Some(shape);
    }

    fn shape(&mut self, doc: &Document, kernel: &Kernel) -> Option<SampleShape> {
        if let Some(shape) = self.manual {
            return Some(shape);
        }
        let picked = self.picked?;
        let (id, face, shape, diameter) = picked;
        // A face ID can be reused when the geometry changes. Recheck its
        // cylinder role and diameter on a new mesh, not on every UI frame.
        if let Ok(mesh) = checked_fit_mesh(doc, kernel, id) {
            let identity = Rc::downgrade(&mesh);
            if self.checked.as_ref().is_some_and(|(last, cached)| {
                *last == picked && cached.ptr_eq(&identity)
            }) {
                return Some(shape);
            }
            if matches!(Self::pick_mesh(id, face, &mesh),
                Some((_, _, actual, d)) if actual == shape && (d - diameter).abs() < 1e-8) {
                self.checked = Some((picked, identity));
                return Some(shape);
            }
        }
        self.picked = None;
        self.checked = None;
        self.measured.clear();
        self.status = Some("That face changed. Select it again.".into());
        None
    }

    fn samples(&self, shape: SampleShape) -> Result<[measured_fit::Sample; 3], String> {
        self.measured.trim().parse::<f64>()
            .map_err(|_| "Enter a measured diameter in millimetres.".to_string())
            .and_then(|d| measured_fit::samples(shape, d, self.clearance, self.step, self.depth))
    }

    fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        selected_face: Option<(BodyId, FaceId)>,
        kernel: &crate::engine_setting::Kernel,
    ) {
        ui.collapsing("Match a real part", |ui| {
            ui.label("Choose a sample type, or use a curved face in your design.");
            ui.horizontal_wrapped(|ui| {
                for (label, shape) in [("Make sockets", SampleShape::Socket), ("Make pegs", SampleShape::Peg)] {
                    if ui.selectable_label(self.manual == Some(shape), label).clicked() {
                        self.select_manual(shape);
                    }
                }
            });
            ui.weak("No CAD model needed when choosing sockets or pegs manually.");
            if ui.add_enabled(selected_face.is_some(), egui::Button::new("Use selected face"))
                .on_hover_text("Select the curved face of a round socket or peg (press 3 for faces).").clicked() {
                self.manual = None;
                self.checked = None;
                self.picked = selected_face.and_then(|(id, face)| Self::pick(doc, kernel, id, face));
                self.status = self.picked.is_none().then(|| "Pick a straight cylindrical surface, not a flat end or rounded lip.".into());
                self.measured.clear();
            }
            if let Some(shape) = self.shape(doc, kernel) {
                let part = if shape == SampleShape::Socket { "socket" } else { "peg" };
                let mate = if shape == SampleShape::Socket { "Real part outside Ø" } else { "Real part inside Ø" };
                if let Some((id, _, _, diameter)) = self.picked {
                    ui.label(format!("{} · {part} Ø{diameter:.2} mm", doc.body_info(id).name));
                } else {
                    ui.label(format!("Manual {part} samples"));
                }
                if ui.horizontal(|ui| {
                    ui.label(mate);
                    let changed = ui.add(egui::TextEdit::singleline(&mut self.measured)
                        .desired_width(65.).hint_text("Measured")).changed();
                    ui.label("mm");
                    changed
                }).inner {
                    self.status = None;
                }
                number(ui, "Middle sample clearance (diameter difference)", &mut self.clearance, -2.0..=5.);
                number(ui, "Clearance step", &mut self.step, 0.01..=2.);
                number(ui, "Contact depth", &mut self.depth, 1.0..=50.);
                ui.weak("Plain cylinders only; no lip or taper is copied. In your slicer, match the final part’s orientation, material and settings.");
                let measurement = self.measured.trim();
                if measurement.is_empty() {
                    ui.weak("Measure the real mating part first.");
                } else {
                    match self.samples(shape) {
                        Ok(samples) => {
                            for p in &samples {
                                ui.label(format!("{} notch{} · Ø{:.2} mm · {:+.2} mm clearance", p.marks, if p.marks == 1 { "" } else { "es" }, p.diameter_mm, p.clearance_mm));
                            }
                            let mut format = None;
                            ui.horizontal(|ui| {
                                if ui.button("Export 3MF…").on_hover_text("Three separately named parts").clicked() {
                                    format = Some("3mf");
                                }
                                if ui.button("Export STL…").clicked() {
                                    format = Some("stl");
                                }
                            });
                            if let Some(format) = format {
                                self.status = export_measured_samples(samples, kernel, format);
                            }
                        }
                        Err(e) => { ui.label(e); }
                    }
                }
            }
            if let Some(status) = &self.status {
                ui.label(status);
            }
        });
        ui.separator();
    }
}

fn number(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(
            egui::DragValue::new(value)
                .clamp_range(range)
                .speed(0.05)
                .fixed_decimals(2)
                .suffix(" mm"),
        );
    });
}

fn samples_document(samples: [measured_fit::Sample; 3]) -> Document {
    let mut doc = Document::default();
    for sample in samples {
        let id = doc.add_all(vec![sample.body])[0];
        let mut info = doc.body_info(id);
        info.name = format!(
            "{} {} · Ø{:.2} mm",
            sample.marks,
            ["Tightest", "Middle", "Loosest"][sample.marks - 1],
            sample.diameter_mm
        );
        doc.set_body_info(id, info);
    }
    doc
}

fn sample_bytes(doc: &Document, kernel: &dyn cad_plop::Plop, format: &str) -> Result<Vec<u8>, String> {
    for body in doc.bodies() {
        match kernel.facts(body) {
            Ok(facts) if facts.valid && facts.solids == 1 => {}
            _ => return Err("One fit sample could not be made as a closed solid.".into()),
        }
    }
    if format == "3mf" {
        Ok(cad_io::write_3mf(doc, &cad_plop::Shown(kernel))?.bytes)
    } else {
        Ok(cad_io::prepare_stl(doc, &cad_plop::Shown(kernel))?.0)
    }
}

fn export_measured_samples(
    samples: [measured_fit::Sample; 3],
    kernel: &dyn cad_plop::Plop,
    format: &str,
) -> Option<String> {
    let doc = samples_document(samples);
    let bytes = match sample_bytes(&doc, kernel, format) {
        Ok(bytes) => bytes,
        Err(err) => return Some(err),
    };
    let path = rfd::FileDialog::new()
        .set_title("Export fit samples")
        .set_file_name(format!("Plonk Fit Check.{format}"))
        .add_filter(
            if format == "3mf" {
                "3MF model"
            } else {
                "Binary STL"
            },
            &[format],
        )
        .save_file()?;
    let path = path.with_extension(format);
    Some(match crate::recovery::write_export(&path, &bytes, None) {
        Ok(()) => format!(
            "Exported three samples to {}. Your model is unchanged.",
            path.display()
        ),
        Err(err) => format!("Could not save the fit samples: {err}"),
    })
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
        kernel: &crate::engine_setting::Kernel,
        allowance: Allowance,
        material: &str,
    ) {
        crate::units::section_header(ui, "Fit Check");
        ui.heading("Fit Check");
        crate::sim_trust::assumes_line(ui, crate::sim_trust::Sim::Fit);
        self.measured_test.ui(ui, doc, selected_face, kernel);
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
            let mesh = checked_fit_mesh(doc, kernel, body).ok()?;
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
        if let (Some(a), Some(b)) = (
            self.first.filter(|feature| doc.index_of(feature.body).is_some()),
            self.second.filter(|feature| doc.index_of(feature.body).is_some()),
        ) {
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

        // Preserve checks whose parts were deleted until Undo can restore
        // them. Refresh reports missing parts as unavailable; rendering the
        // panel must never rewrite the saved study or create a history edit.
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
                            ui.label(format!("As modelled {}", crate::units::mm(r.design.mm)));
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
                        let record = self.current_report_record(index, fit, doc, kernel, allowance, material);
                        if ui.add_enabled(record.is_some(), egui::Button::new("Copy fit report").small())
                            .on_hover_text("Copy the current measured and modelled fit data with millimetre units")
                            .clicked()
                        {
                            if let Some(record) = record { ui.output_mut(|output| output.copied_text = record); }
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
        match &self.message {
            Some(Ok(message)) => { ui.label(RichText::new(message).color(Color32::from_rgb(140, 220, 150))); }
            Some(Err(problem)) => { ui.colored_label(Color32::LIGHT_RED, problem); }
            None => {}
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
            self.make_coupon(doc_mut, study, index, kernel);
        }
    }

    /// Measurements may change later in a frame than `refresh`. Copy only
    /// an actual report for the current fit parameters, allowance, and meshes.
    fn current_report_record(&self, index: usize, fit: &FitCheck, doc: &Document,
        kernel: &Kernel, allowance: Allowance, material: &str) -> Option<String> {
        let (previous, Some(identities), Ok(report)) = self.reports.get(index)? else { return None; };
        if previous != fit || self.judged_by != Some(allowance) { return None; }
        for (feature, identity) in fit.features.iter().zip(identities) {
            let mesh = checked_fit_mesh(doc, kernel, feature.body).ok()?;
            if !identity.ptr_eq(&Rc::downgrade(&mesh)) { return None; }
        }
        fit_record(fit, report, fit.features.map(|f| doc.body_info(f.body).name), allowance, material)
    }

    /// Add the coupon for check `index` beside the model, as one undo step.
    fn make_coupon(&mut self, doc: &mut Document, study: &Study, index: usize, kernel: &Kernel) {
        let Some((_, _, Ok(report))) = self.reports.get(index) else {
            return;
        };
        let Some(fit) = study.fits.get(index) else { return };
        // A base recipe's bounds can omit a later additive feature. Include
        // hidden parts as they might be shown again after adding the coupon.
        let corner = (|| -> Result<[f64; 3], String> {
            let mut right: f64 = 0.;
            let mut front = f64::INFINITY;
            for (id, body) in doc.ids().zip(doc.bodies()) {
                let name = doc.body_info(id).name;
                let unknown = || format!("Couldn't place fit coupons beside {name}: its actual geometry bounds are unknown or invalid.");
                let evaluated = kernel.evaluate(body);
                let solid = evaluated.as_ref().as_ref().map_err(|_| unknown())?;
                let facts = &solid.facts;
                if !facts.valid || (0..3).any(|axis| {
                    !facts.lower[axis].is_finite() || !facts.upper[axis].is_finite()
                        || facts.lower[axis] > facts.upper[axis]
                }) {
                    return Err(unknown());
                }
                right = right.max(facts.upper[0]);
                front = front.min(facts.lower[1]);
            }
            let x = right + 10.;
            if !x.is_finite() || x <= right {
                return Err("The model is too large to place a fit coupon beside it.".into());
            }
            Ok([x, if front.is_finite() { front } else { 0. }, 0.])
        })();
        let prepared = corner.and_then(|corner| {
            let coupon = cad_fit::coupon::coupon(report, corner)?;
            // Evaluate both recipes before touching the document. A kernel
            // failure or invalid solid must not leave half a coupon behind.
            for (part, body) in ["hole plate", "peg bar"].into_iter().zip(&coupon.bodies) {
                let evaluated = kernel.evaluate(body);
                let solid = evaluated.as_ref().as_ref()
                    .map_err(|error| format!("Fit coupon {part} could not build: {error}"))?;
                if !solid.facts.valid || solid.facts.solids != 1 || !solid.facts.volume.is_finite() || solid.facts.volume <= 0. {
                    return Err(format!("Fit coupon {part} is not a valid solid. No changes made."));
                }
                if !solid.facts.lower[0].is_finite() || solid.facts.lower[0] < corner[0] - 1e-6 {
                    return Err(format!("Fit coupon {part} did not stay beside the model. No changes made."));
                }
            }
            Ok(coupon)
        });
        match prepared {
            Ok(coupon) => {
                let name = &fit.name;
                let ids = doc.add_all(coupon.bodies);
                for (id, part) in ids.into_iter().zip(["holes", "pegs"]) {
                    let mut info = doc.body_info(id);
                    info.name = format!("Coupon {part} · {name}");
                    doc.set_body_info(id, info);
                }
                self.message = Some(Ok(format!("Added a fit coupon. {}", coupon.description)));
            }
            Err(problem) => self.message = Some(Err(problem)),
        }
    }

    /// Work out any check whose inputs changed.
    fn refresh(&mut self, doc: &Document, study: &Study, kernel: &crate::engine_setting::Kernel) {
        self.reports.truncate(study.fits.len());
        for (index, fit) in study.fits.iter().enumerate() {
            let meshes = (|| -> Result<[Rc<Mesh>; 2], String> {
                Ok([checked_fit_mesh(doc, kernel, fit.features[0].body)?, checked_fit_mesh(doc, kernel, fit.features[1].body)?])
            })();
            let (key, report) = match meshes {
                Ok(meshes) => {
                    // A dropped mesh's raw address could be reused after eviction.
                    // Weak identity prevents false cache matches without retaining
                    // the old geometry allocation's payload.
                    let key = meshes.each_ref().map(Rc::downgrade);
                    let current = self.reports.get(index).is_some_and(|(old, cached, _)| {
                        old == fit && cached.as_ref().is_some_and(|cached| {
                            cached.iter().zip(&key).all(|(old, new)| old.ptr_eq(new))
                        })
                    });
                    if current { continue; }
                    let parts = [0, 1].map(|i| Part::new(fit.features[i].body, &meshes[i]));
                    let report = fit.evaluate_with([&parts[0], &parts[1]], self.judged_by.unwrap_or_default());
                    (Some(key), report)
                }
                Err(error) => (None, Err(error)),
            };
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

/// Plain-text report, using only modeled geometry and measurements actually
/// used by the selected fit. The allowance is a guide, not a guarantee.
fn fit_record(fit: &FitCheck, report: &FitReport, names: [String; 2], allowance: Allowance, material: &str) -> Option<String> {
    if ![report.design.mm, report.predicted_mm, allowance.tight_below, allowance.loose_above].into_iter().all(f64::is_finite) {
        return None;
    }
    let single_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut lines = vec![format!("Fit report: {}", single_line(&fit.name))];
    let mut measured_diameters = false;
    for (side, name) in names.iter().enumerate() {
        let (kind, diameter) = match report.kinds[side] {
            FeatureKind::Boss { diameter } => ("boss", Some(diameter)),
            FeatureKind::Hole { diameter } => ("hole", Some(diameter)),
            FeatureKind::Flat => ("flat face", None),
            FeatureKind::Other => ("curved face", None),
        };
        let mut line = format!("{}: {} · {kind}", ["First", "Second"][side], single_line(name));
        if let Some(diameter) = diameter {
            if !diameter.is_finite() || diameter <= 0. { return None; }
            line.push_str(&format!(" Ø{diameter:.3} mm"));
            if let Some(measured) = fit.measured[side] {
                if !measured.is_finite() || measured <= 0. { return None; }
                line.push_str(&format!("; measured Ø{measured:.3} mm"));
                measured_diameters = true;
            }
        }
        lines.push(line);
    }
    lines.push(format!("As modelled gap: {:.3} mm", report.design.mm));
    lines.push(format!("Modelled faces overlap: {}", if report.overlapping { "yes" } else { "no" }));
    if let Some(measured) = fit.measured_gap {
        if !measured.is_finite() { return None; }
        lines.push(format!("Measured gap: {measured:.3} mm (used directly)"));
    } else if measured_diameters {
        lines.push("Estimate uses entered diameters; unmeasured diameters use the modelled sizes.".into());
    } else {
        lines.push("No measured inputs; design-only estimate.".into());
    }
    lines.push(format!("Expected gap: {:.3} mm", report.predicted_mm));
    lines.push(format!("Verdict: {}", report.verdict.label()));
    lines.push(format!("Material setting: {}", single_line(material)));
    lines.push(format!("Allowance guide: tight below {:.3} mm; loose above {:.3} mm", allowance.tight_below, allowance.loose_above));
    lines.push("Verify the physical fit; this is a guide, not a guarantee.".into());
    Some(lines.join("\n"))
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

#[cfg(test)]
mod measured_tests {
    use super::*;
    use cad_model::Tessellator;

    #[test]
    fn deleted_fit_part_preserves_study_until_undo() {
        let kernel = Kernel::default();
        let mut doc = Document::from_bodies(vec![
            cad_model::Body::new([0.; 3], [10.; 3]).unwrap(),
            cad_model::Body::new([12., 0., 0.], [10.; 3]).unwrap(),
        ]);
        let a = doc.id_at(0).unwrap();
        let b = doc.id_at(1).unwrap();
        let mut fit = FitCheck::new("Saved measured fit",
            FeatureRef { body: a, point: [10., 5., 5.] },
            FeatureRef { body: b, point: [12., 5., 5.] });
        fit.measured_gap = Some(0.23);
        let mut study = Study::default();
        study.fits.push(fit.clone());
        let original = study.encode();
        doc.set_study(original.clone());
        let ctx = egui::Context::default();
        let mut panel = FitCheckPanel::default();
        let frame = |panel: &mut FitCheckPanel, doc: &mut Document, study: &mut Study| {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| panel.ui(
                    ui, doc, study, None, &kernel, Allowance::default(), "PETG"));
            });
            // Same settled-UI commit path as main.
            doc.change_study(study.encode());
        };
        frame(&mut panel, &mut doc, &mut study);
        assert!(panel.reports[0].2.is_ok());
        assert!(doc.delete(b));
        frame(&mut panel, &mut doc, &mut study);
        assert_eq!(doc.study(), original, "render must not silently delete a fit");
        assert_eq!(doc.history_depth(), 1, "only the body delete is an edit");
        assert!(panel.reports[0].2.is_err());
        assert!(panel.current_report_record(0, &fit, &doc, &kernel, Allowance::default(), "PETG").is_none());
        assert!(doc.undo());
        study = Study::decode(doc.study(), |n| doc.body_numbered(n)).unwrap();
        frame(&mut panel, &mut doc, &mut study);
        assert_eq!(study.fits, vec![fit]);
        assert!(panel.reports[0].2.is_ok());
        assert_eq!(doc.history_depth(), 0);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(Study::decode(reopened.study(), |n| reopened.body_numbered(n)).unwrap().fits, study.fits);
        assert!(doc.redo());
        study = Study::decode(doc.study(), |n| doc.body_numbered(n)).unwrap();
        frame(&mut panel, &mut doc, &mut study);
        assert_eq!(doc.study(), original);
        assert!(study.fits.is_empty());
        assert_eq!(doc.history_depth(), 1);
        // Existing file format omits references to deleted parts on save.
        // Reopening must not revive them using a different body position.
        bytes.clear();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert!(reopened.study().is_empty());
        assert_eq!(reopened.bodies().len(), 1);
    }

    #[test]
    fn invalid_fit_coupon_leaves_document_untouched_and_valid_coupon_is_one_step() {
        let kernel = Kernel::default();
        let mut doc = Document::from_bodies(vec![cad_model::Body::new([0.; 3], [10.; 3]).unwrap()]);
        let id = doc.id_at(0).unwrap();
        let mut study = Study::default();
        let feature = FeatureRef { body: id, point: [0.; 3] };
        let fit = FitCheck::new("Small peg", feature, feature);
        study.fits.push(fit.clone());
        let before = doc.bodies().to_vec();
        let report = FitReport {
            design: cad_fit::Clearance { mm: 3., points: [[0.; 3]; 2], parts: [id; 2] },
            overlapping: false,
            kinds: [FeatureKind::Boss { diameter: 5.8 }, FeatureKind::Hole { diameter: 6.2 }],
            predicted_mm: 3.,
            verdict: cad_fit::Verdict::Loose,
        };
        let mut panel = FitCheckPanel::default();
        panel.reports.push((fit.clone(), None, Ok(report.clone())));
        panel.make_coupon(&mut doc, &study, 0, &kernel);
        assert!(panel.message.as_ref().unwrap().as_ref().unwrap_err().contains("peg zero or negative"));
        assert_eq!(doc.bodies(), before.as_slice());
        assert_eq!(doc.history_depth(), 0);
        let mut valid = report;
        valid.design.mm = 0.2;
        panel.reports[0] = (fit, None, Ok(valid));
        panel.make_coupon(&mut doc, &study, 0, &kernel);
        assert!(panel.message.as_ref().unwrap().is_ok());
        assert_eq!(doc.bodies().len(), 3);
        assert_eq!(doc.history_depth(), 1);
        for body in &doc.bodies()[1..] {
            let evaluated = kernel.evaluate(body);
            let facts = &evaluated.as_ref().as_ref().unwrap().facts;
            assert!(facts.valid && facts.solids == 1 && facts.volume > 0.);
        }
        assert!(doc.undo());
        assert_eq!(doc.bodies(), before.as_slice());
    }

    #[test]
    fn copy_fit_report_requires_current_valid_geometry_and_explicit_click() {
        use cad_model::{Body, Curve, Feature, Profile};
        fn frame(ctx: &egui::Context, panel: &mut FitCheckPanel, doc: &mut Document,
            study: &mut Study, kernel: &Kernel, time: f64, events: Vec<egui::Event>) -> egui::FullOutput {
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 700.))),
                time: Some(time), events, ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    panel.ui(ui, doc, study, None, kernel, Allowance::default(), "PETG");
                });
            })
        }
        fn find(output: &egui::FullOutput, needle: &str) -> Option<egui::Pos2> {
            fn in_shape(shape: &egui::Shape, needle: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(text) if text.galley.job.text == needle => Some(text.pos + text.galley.size() / 2.),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| in_shape(shape, needle)),
                    _ => None,
                }
            }
            output.shapes.iter().find_map(|s| in_shape(&s.shape, needle))
        }
        let ctx = egui::Context::default();
        let kernel = Kernel::default();
        let first = Body::new([0.; 3], [10.; 3]).unwrap();
        let second = Body::new([12., 0., 0.], [10.; 3]).unwrap();
        let mut doc = Document::from_bodies(vec![first.clone(), second]);
        let ids = doc.ids().collect::<Vec<_>>();
        for (id, name) in ids.iter().zip(["Plate A", "Plate B"]) {
            let mut info = doc.body_info(*id);
            info.name = name.into();
            doc.set_body_info(*id, info);
        }
        let mut study = Study::default();
        let mut fit = FitCheck::new("Face gap", FeatureRef { body: ids[0], point: [10., 5., 5.] }, FeatureRef { body: ids[1], point: [12., 5., 5.] });
        fit.measured_gap = Some(0.2);
        study.fits.push(fit.clone());
        let original = doc.bodies().to_vec();
        let mut panel = FitCheckPanel::default();
        let initial = frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0., vec![]);
        assert!(initial.platform_output.copied_text.is_empty());
        let header = find(&initial, "Face gap · Good fit (0.200 mm)").expect("saved fit header");
        let click = |pos, pressed| egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0.02, vec![egui::Event::PointerMoved(header), click(header, true)]);
        frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0.04, vec![click(header, false)]);
        let opened = frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0.4, vec![]);
        let button = find(&opened, "Copy fit report").expect("open fit report button");
        assert!(opened.platform_output.copied_text.is_empty());
        let down = frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0.42, vec![egui::Event::PointerMoved(button), click(button, true)]);
        assert!(down.platform_output.copied_text.is_empty());
        let up = frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0.44, vec![click(button, false)]);
        let copied = &up.platform_output.copied_text;
        assert_eq!(copied, "Fit report: Face gap\nFirst: Plate A · flat face\nSecond: Plate B · flat face\nAs modelled gap: 2.000 mm\nModelled faces overlap: no\nMeasured gap: 0.200 mm (used directly)\nExpected gap: 0.200 mm\nVerdict: Good fit\nMaterial setting: PETG\nAllowance guide: tight below 0.100 mm; loose above 0.500 mm\nVerify the physical fit; this is a guide, not a guarantee.");
        assert!(frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0.46, vec![]).platform_output.copied_text.is_empty());
        assert_eq!(doc.bodies(), original.as_slice());
        assert_eq!(doc.history_depth(), 0);
        assert_eq!(study.fits, vec![fit]);

        study.fits[0].measured_gap = None;
        assert!(panel.current_report_record(0, &study.fits[0], &doc, &kernel, Allowance::default(), "PETG").is_none());
        frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0.48, vec![]);
        let current = panel.current_report_record(0, &study.fits[0], &doc, &kernel, Allowance::default(), "PETG").unwrap();
        assert!(current.contains("No measured inputs; design-only estimate.") && !current.contains("Measured gap:"));
        let normal = [0., 0., 1.];
        let invalid = first.drawn().with_feature(Feature::Extrude { profile: Profile {
            normal, curves: vec![Curve::Circle { centre: [100., 100., 20.], normal, radius: 2. }],
        }, distance: 5. }).unwrap();
        doc.modify(ids[0], invalid).unwrap();
        assert!(panel.current_report_record(0, &study.fits[0], &doc, &kernel, Allowance::default(), "PETG").is_none());
        let output = frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0.5, vec![]);
        let disabled = find(&output, "Copy fit report").unwrap();
        frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0.52, vec![egui::Event::PointerMoved(disabled), click(disabled, true)]);
        let up = frame(&ctx, &mut panel, &mut doc, &mut study, &kernel, 0.54, vec![click(disabled, false)]);
        assert!(up.platform_output.copied_text.is_empty());
    }

    #[test]
    fn fit_report_records_only_relevant_measurements_and_refuses_nonfinite_data() {
        let doc = Document::from_bodies(vec![cad_model::Body::new([0.; 3], [10.; 3]).unwrap()]);
        let id = doc.id_at(0).unwrap();
        let feature = FeatureRef { body: id, point: [0.; 3] };
        let mut fit = FitCheck::new("Diameter fit", feature, feature);
        fit.measured = [Some(5.9), None];
        let report = FitReport { design: cad_fit::Clearance { mm: 0.3, points: [[0.; 3]; 2], parts: [id; 2] },
            overlapping: false, kinds: [FeatureKind::Boss { diameter: 5.8 }, FeatureKind::Hole { diameter: 6.4 }],
            predicted_mm: 0.25, verdict: cad_fit::Verdict::Good };
        let make = |fit: &FitCheck| fit_record(fit, &report, ["Peg".into(), "Socket".into()], Allowance::default(), "PP");
        let text = make(&fit).unwrap();
        assert!(text.contains("First: Peg · boss Ø5.800 mm; measured Ø5.900 mm"));
        assert!(text.contains("Second: Socket · hole Ø6.400 mm\n"));
        assert!(text.contains("unmeasured diameters use the modelled sizes"));
        fit.measured[0] = Some(f64::NAN);
        assert!(make(&fit).is_none());
    }

    #[test]
    fn fit_report_does_not_claim_a_gap_from_an_invalid_analytic_fallback() {
        use cad_model::{Body, Curve, Feature, Profile};
        let mut kernel = Kernel::default();
        let first = Body::new([0.; 3], [10.; 3]).unwrap();
        let second = Body::new([12., 0., 0.], [10.; 3]).unwrap();
        let mut doc = Document::from_bodies(vec![first.clone(), second]);
        let a = doc.id_at(0).unwrap();
        let b = doc.id_at(1).unwrap();
        let mut info = doc.body_info(a);
        info.name = "Actual first part".into();
        doc.set_body_info(a, info);
        let mut study = Study::default();
        study.fits.push(FitCheck::new("Face gap", FeatureRef { body: a, point: [10., 5., 5.] }, FeatureRef { body: b, point: [12., 5., 5.] }));
        let mut panel = FitCheckPanel::default();
        panel.refresh(&doc, &study, &kernel);
        assert!((panel.reports[0].2.as_ref().unwrap().design.mm - 2.).abs() < 1e-6);
        let original_identity = panel.reports[0].1.as_ref().unwrap().clone();
        panel.refresh(&doc, &study, &kernel);
        assert!(panel.reports[0].1.as_ref().unwrap().iter().zip(&original_identity).all(|(a, b)| a.ptr_eq(b)));
        let normal = [0., 0., 1.];
        let invalid = first.drawn().with_feature(Feature::Extrude { profile: Profile {
            normal, curves: vec![Curve::Circle { centre: [100., 100., 20.], normal, radius: 2. }],
        }, distance: 5. }).unwrap();
        assert!(kernel.evaluate(&invalid).is_err());
        doc.modify(a, invalid).unwrap();
        let before = doc.history_depth();
        panel.refresh(&doc, &study, &kernel);
        let error = panel.reports[0].2.as_ref().expect_err("invalid CAD geometry must not report an analytic fit gap");
        assert!(error.contains("Actual first part"));
        assert!(panel.reports[0].1.is_none());
        let mut measured = MeasuredTest::default();
        measured.select_manual(SampleShape::Peg);
        assert_eq!(measured.shape(&doc, &kernel), Some(SampleShape::Peg));
        panel.make_coupon(&mut doc, &study, 0, &kernel);
        assert_eq!(doc.history_depth(), before);
        assert_eq!(doc.bodies().len(), 2);
        let repaired = Body::new([0.; 3], [8., 10., 10.]).unwrap();
        doc.modify(a, repaired).unwrap();
        // Simulate cache eviction by replacing the kernel. The old weak
        // allocation identity cannot be confused with the new valid meshes.
        kernel = Kernel::default();
        panel.refresh(&doc, &study, &kernel);
        assert!((panel.reports[0].2.as_ref().unwrap().design.mm - 4.).abs() < 1e-6);
        assert!(panel.reports[0].1.as_ref().unwrap().iter().zip(&original_identity).all(|(a, b)| !a.ptr_eq(b)));
    }

    #[test]
    fn fit_coupon_placement_clears_evaluated_hidden_extended_solid() {
        use cad_model::{Body, Curve, Feature, Profile};
        let points = [[40., 0., 0.], [40., 30., 0.], [40., 30., 20.], [40., 0., 20.]];
        let hidden = Body::new([0.; 3], [40., 30., 20.]).unwrap().drawn()
            .with_feature(Feature::Extrude { profile: Profile {
                normal: [1., 0., 0.],
                curves: (0..4).map(|i| Curve::Line { a: points[i], b: points[(i + 1) % 4] }).collect(),
            }, distance: 100. }).unwrap();
        assert_eq!(hidden.bounds().1[0], 40.);
        let visible = Body::new([0., 50., 0.], [10.; 3]).unwrap();
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let actual = kernel.evaluate(&hidden);
            let actual_right = actual.as_ref().as_ref().unwrap().facts.upper[0];
            assert!((actual_right - 140.).abs() < 1e-6);
            let before = vec![visible.clone(), hidden.clone()];
            let mut doc = Document::from_bodies(before.clone());
            let id = doc.id_at(0).unwrap();
            let hidden_id = doc.id_at(1).unwrap();
            let mut info = doc.body_info(hidden_id);
            info.visible = false;
            doc.set_body_info(hidden_id, info.clone());
            let feature = FeatureRef { body: id, point: [0.; 3] };
            let fit = FitCheck::new("Extended-model fit", feature, feature);
            let mut study = Study::default();
            study.fits.push(fit.clone());
            let report = FitReport {
                design: cad_fit::Clearance { mm: 0.2, points: [[0.; 3]; 2], parts: [id; 2] },
                overlapping: false,
                kinds: [FeatureKind::Boss { diameter: 5.8 }, FeatureKind::Hole { diameter: 6.2 }],
                predicted_mm: 0.2,
                verdict: cad_fit::Verdict::Loose,
            };
            let mut panel = FitCheckPanel::default();
            panel.reports.push((fit, None, Ok(report)));
            panel.make_coupon(&mut doc, &study, 0, &kernel);
            assert!(panel.message.as_ref().unwrap().is_ok());
            assert_eq!(doc.history_depth(), 1);
            assert_eq!(doc.bodies().len(), 4);
            for body in &doc.bodies()[2..] {
                let evaluated = kernel.evaluate(body);
                let facts = &evaluated.as_ref().as_ref().unwrap().facts;
                assert!(facts.valid && facts.solids == 1);
                assert!(facts.lower[0] >= actual_right + 10. - 1e-6, "coupon starts at {}, hidden model ends at {actual_right}", facts.lower[0]);
            }
            assert_eq!(doc.body_info(hidden_id), info);
            assert!(doc.undo());
            assert_eq!(doc.bodies(), before.as_slice());

            // A disjoint additive feature cannot supply a checked actual
            // solid. Even if hidden, refuse rather than guessing its bounds.
            let normal = [0., 0., 1.];
            let invalid = visible.drawn().with_feature(Feature::Extrude { profile: Profile {
                normal, curves: vec![Curve::Circle { centre: [500., 40., 20.], normal, radius: 2. }],
            }, distance: 5. }).unwrap();
            doc.modify(hidden_id, invalid).unwrap();
            let before = doc.bodies().to_vec();
            let depth = doc.history_depth();
            panel.make_coupon(&mut doc, &study, 0, &kernel);
            let message = panel.message.as_ref().unwrap().as_ref().unwrap_err();
            assert!(message.contains(&info.name) && message.contains("bounds"), "{message}");
            assert_eq!(doc.bodies(), before.as_slice());
            assert_eq!(doc.history_depth(), depth);
        }
    }

    #[test]
    fn measured_part_samples_export_as_closed_stl_and_three_named_3mf_objects() {
        let kernel = Kernel::default();
        let model = Document::default();
        let mut test = MeasuredTest::default();
        for (shape, diameters) in [
            (SampleShape::Socket, [20.1, 20.2, 20.3]),
            (SampleShape::Peg, [19.9, 19.8, 19.7]),
        ] {
            test.select_manual(shape);
            assert!(test.measured.is_empty());
            test.measured = "20".into();
            test.depth = 6.;
            let use_shape = test.shape(&model, &kernel).unwrap();
            let samples = test.samples(use_shape).unwrap();
            for (sample, diameter) in samples.iter().zip(diameters) {
                assert!((sample.diameter_mm - diameter).abs() < 1e-8);
            }
            let doc = samples_document(samples);
            assert!(model.bodies().is_empty());
            let bytes = sample_bytes(&doc, &kernel, "stl").unwrap();
            let check = cad_io::check_stl(&cad_io::read_stl(&bytes).unwrap());
            assert!(check.closed && check.oriented && check.volume > 0.);
            assert!(doc
                .ids()
                .zip(["1 Tightest", "2 Middle", "3 Loosest"])
                .all(|(id, label)| doc.body_info(id).name.starts_with(label)));
            let packaged = cad_io::write_3mf(&doc, &kernel).unwrap();
            assert_eq!(packaged.objects, 3);
            assert_eq!(sample_bytes(&doc, &kernel, "3mf").unwrap(), packaged.bytes);
            test.measured = "NaN".into();
            assert!(test.samples(use_shape).is_err());
        }
    }

    #[test]
    fn a_stale_picked_face_role_cannot_be_used_even_with_matching_diameter() {
        let kernel = Kernel::default();
        let sample = measured_fit::samples(SampleShape::Socket, 10., 0., 0.1, 5.).unwrap();
        let mut doc = Document::from_bodies(vec![sample[1].body.clone()]);
        let id = doc.ids().next().unwrap();
        let mesh = kernel.shared_mesh(&doc.bodies()[0]);
        let picked = mesh.faces.iter().enumerate().find_map(|(i, _)| {
            MeasuredTest::pick(&doc, &kernel, id, FaceId(i))
                .filter(|(_, _, shape, _)| *shape == SampleShape::Socket)
        }).unwrap();
        let mut test = MeasuredTest::default();
        test.picked = Some(picked);
        assert_eq!(test.shape(&doc, &kernel), Some(SampleShape::Socket));
        test.picked = Some((picked.0, picked.1, SampleShape::Peg, picked.3));
        test.measured = "10".into();
        assert_eq!(test.shape(&doc, &kernel), None);
        assert!(test.picked.is_none() && test.measured.is_empty());
        assert!(test.status.as_deref().unwrap().contains("face changed"));

        test.picked = Some(picked);
        assert_eq!(test.shape(&doc, &kernel), Some(SampleShape::Socket));
        assert!(test.checked.is_some());
        assert_eq!(test.shape(&doc, &kernel), Some(SampleShape::Socket));
        doc.modify(id, cad_model::Body::new([0.; 3], [10.; 3]).unwrap()).unwrap();
        assert_eq!(test.shape(&doc, &kernel), None);
        assert!(test.checked.is_none());
    }
}
