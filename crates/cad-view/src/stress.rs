use crate::{
    camera::{self, Line, Projection, View},
    print_profile::PrintProfile,
    simulation::input,
};
use cad_model::{Body, BodyId, Document, FaceId, Mesh};
use cad_occt::OcctKernel;
use cad_sim::elasticity::{
    beam_comparison, Cantilever, Filament, Material, Orthotropic, PrintFailure, PrintSettings,
    SolidResult, SolidStudy, SurfaceTriangle,
};
use egui::Color32;
use glam::{DVec3, Vec2};
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, TryRecvError};

type Outcome = Result<Analysis, &'static str>;

struct Analysis {
    baseline: SolidResult,
    turned: Option<Result<PrintFailure, &'static str>>,
    wire: Vec<[[f64; 3]; 2]>,
}

impl Analysis {
    fn run(settings: SolidStudy, triangles: &[SurfaceTriangle]) -> Outcome {
        let baseline = settings.run(triangles)?;
        let turned = if let Material::Printed(print) = settings.material {
            Some(
                SolidStudy {
                    material: Material::Printed(print.turned()),
                    ..settings
                }
                .run(triangles)
                .and_then(|result| result.print_failure.ok_or("Missing orientation results.")),
            )
        } else {
            None
        };
        let stride = triangles.len().div_ceil(1600).max(1);
        let wire = triangles
            .iter()
            .step_by(stride)
            .flat_map(|triangle| {
                let [a, b, c] = triangle.points;
                [[a, b], [b, c], [c, a]]
            })
            .collect();
        Ok(Self {
            baseline,
            turned,
            wire,
        })
    }
}

#[derive(Clone, Copy)]
struct Site {
    face: FaceId,
    point: [f64; 3],
}

#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Support,
    Load,
    Direction,
    Bed,
    Probe,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Isotropic,
    Wood,
    Print,
    Carbon,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Isotropic => "Isotropic",
            Self::Wood => "Wood",
            Self::Print => "3D print",
            Self::Carbon => "Carbon laminate",
        }
    }

    fn axes(self) -> &'static str {
        match self {
            Self::Isotropic => "",
            Self::Wood => "1 grain · 2 radial · 3 tangential",
            Self::Print => "1 and 2 in layer · 3 through layers",
            Self::Carbon => "1 fibre reference · 2 in-plane transverse · 3 through thickness",
        }
    }
}

#[derive(Clone)]
struct Setup {
    support: Option<Site>,
    load: Option<Site>,
    force: f64,
    yaw: f64,
    pitch: f64,
    kind: Kind,
    young: f64,
    poisson: f64,
    directional: Orthotropic,
    resolution: usize,
    print: PrintSettings,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            support: None,
            load: None,
            force: 20.,
            yaw: 0.,
            pitch: -90.,
            kind: Kind::Isotropic,
            young: 200_000.,
            poisson: 0.3,
            // Directional values are entered for a particular specimen or laminate.
            directional: Orthotropic {
                young_mpa: [0.; 3],
                shear_mpa: [0.; 3],
                poisson: [0.; 3],
                angles_deg: [0.; 3],
            },
            resolution: 24,
            print: PrintSettings::default(),
        }
    }
}

impl Setup {
    fn direction(&self) -> DVec3 {
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        DVec3::new(cy * cp, sy * cp, sp)
    }
    fn study(&self) -> Option<SolidStudy> {
        Some(SolidStudy {
            support: self.support?.face.0,
            load: self.load?.face.0,
            force_n: (self.direction() * self.force).to_array(),
            resolution: self.resolution,
            material: match self.kind {
                Kind::Isotropic => Material::Isotropic {
                    young_mpa: self.young,
                    poisson: self.poisson,
                },
                Kind::Print => Material::Printed(self.print),
                _ => Material::Orthotropic(self.directional),
            },
        })
    }
}

#[derive(Default)]
struct Study {
    setup: Setup,
    pending: Option<Receiver<Outcome>>,
    discard_pending: bool,
    result: Option<Outcome>,
    probe: Option<[f64; 3]>,
}

impl Study {
    fn invalidate(&mut self) {
        self.discard_pending = self.pending.is_some();
        self.result = None;
        self.probe = None;
    }

    fn analysis(&self) -> Option<&Analysis> {
        self.result.as_ref()?.as_ref().ok()
    }

    fn result(&self) -> Option<&SolidResult> {
        Some(&self.analysis()?.baseline)
    }

    fn update(&mut self) {
        if let Some(job) = &self.pending {
            match job.try_recv() {
                Ok(value) => {
                    if !self.discard_pending {
                        self.result = Some(value);
                    }
                    self.pending = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.result = Some(Err("The stress worker stopped unexpectedly."));
                    self.pending = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Display {
    #[default]
    Tension,
    Compression,
    VonMises,
    LayerTension,
    Displacement,
}

impl Display {
    fn value(self, p: cad_sim::elasticity::Probe) -> f64 {
        match self {
            Self::Tension => p.max_principal_mpa.max(0.),
            Self::Compression => (-p.min_principal_mpa).max(0.),
            Self::VonMises => p.von_mises_mpa,
            Self::LayerTension => p.split_utilization,
            Self::Displacement => DVec3::from_array(p.displacement_mm).length(),
        }
    }
    fn scale(self, result: &SolidResult) -> f64 {
        match self {
            Self::Tension => result.peak_tension_mpa,
            Self::Compression => result.peak_compression_mpa,
            Self::VonMises => result.peak_von_mises_mpa,
            Self::LayerTension => result
                .print_failure
                .map_or(1., |p| p.split_utilization.max(1.)),
            Self::Displacement => result.peak_displacement_mm,
        }
    }
}

struct BeamEstimate {
    span_mm: f64,
    load_n: f64,
    width_mm: f64,
    thickness_mm: f64,
    young_mpa: f64,
}

impl Default for BeamEstimate {
    fn default() -> Self {
        Self {
            span_mm: 100.,
            load_n: 10.,
            width_mm: 10.,
            thickness_mm: 10.,
            young_mpa: 2000.,
        }
    }
}

#[derive(Default)]
pub struct Panel {
    body: Option<(BodyId, Body)>,
    studies: [Study; 2],
    active: usize,
    has_duplicate: bool,
    pick: Option<Pick>,
    bed_face: Option<FaceId>,
    error: Option<&'static str>,
    display: Display,
    results: bool,
    deform: bool,
    exaggeration: f64,
    beam: BeamEstimate,
    quick_beam: QuickBeam,
}

#[derive(Clone)]
struct QuickBeam {
    span_mm: f64,
    width_mm: f64,
    force_n: f64,
    young_mpa: f64,
    first_thickness_mm: f64,
}

impl Default for QuickBeam {
    fn default() -> Self {
        Self {
            span_mm: 40.,
            width_mm: 10.,
            force_n: 10.,
            young_mpa: 2000.,
            first_thickness_mm: 1.,
        }
    }
}

impl Panel {
    pub fn set_print_profile(&mut self, profile: PrintProfile) {
        let filament = if profile.material().name == "PETG" {
            Filament::Petg
        } else {
            Filament::Pla
        };
        let layer_mm = profile.quality().layer_mm;
        for study in &mut self.studies {
            let print = &mut study.setup.print;
            if (print.filament, print.layer_mm) != (filament, layer_mm) {
                print.filament = filament;
                print.layer_mm = layer_mm;
                if study.setup.kind == Kind::Print {
                    study.invalidate();
                }
            }
        }
    }

    /// One plain line on the active study's print-strength result.
    pub fn verdict(&self) -> Option<crate::sim_hub::Verdict> {
        let failure = self.studies.get(self.active)?.result()?.print_failure?;
        Some(crate::sim_hub::stress_verdict(
            failure.safety_factor,
            failure.split_utilization,
        ))
    }

    /// The active study's result as a saveable sheet; none until it has run.
    pub(crate) fn sheet(&self, verdict: Option<&crate::sim_hub::Verdict>) -> Option<crate::sim_export::Sheet> {
        use crate::sim_export::{num, ramp_legend, Sheet};
        let study = self.studies.get(self.active)?;
        let result = study.result()?;
        let setup = &study.setup;
        let mut sheet = Sheet::new("Stress")
            .input("Force", setup.force, 2, "N")
            .input("Force direction yaw", setup.yaw, 1, "°")
            .input("Force direction pitch", setup.pitch, 1, "°")
            .input_text("Material type", setup.kind.label())
            .input("Grid resolution", setup.resolution as f64, 0, "cells");
        if setup.kind == Kind::Print {
            sheet = sheet
                .input_text("Filament", if setup.print.filament == Filament::Petg { "PETG" } else { "PLA" })
                .input("Layer height", setup.print.layer_mm, 2, "mm")
                .input("Infill", setup.print.infill * 100., 0, "%");
        } else if setup.kind == Kind::Isotropic {
            sheet = sheet
                .input("Young’s modulus", setup.young, 0, "MPa")
                .input("Poisson ratio", setup.poisson, 2, "");
        }
        sheet = sheet
            .result("Peak tension", result.peak_tension_mpa, 4, "MPa")
            .result("Peak compression", result.peak_compression_mpa, 4, "MPa")
            .result("Peak von Mises", result.peak_von_mises_mpa, 4, "MPa")
            .result("Peak displacement", result.peak_displacement_mm, 6, "mm")
            .result("Deflection along the load", result.load_displacement_mm, 6, "mm")
            .result("Tetrahedra", result.tetrahedra as f64, 0, "")
            .result("Relative force residual", result.residual, 6, "");
        let mut rows = Vec::new();
        if let Some(failure) = result.print_failure {
            sheet = sheet
                .result("Safety factor", failure.safety_factor, 2, "x")
                .result("First failure load", failure.first_failure_n, 2, "N")
                .result("Layer split vs bond limit", failure.split_utilization, 2, "x");
            let point = |label: &str, at: [f64; 3], value: f64, unit: &str| {
                vec![label.to_string(), num(at[0], 2), num(at[1], 2), num(at[2], 2), num(value, 2), unit.to_string()]
            };
            rows.push(point("Weakest point", failure.hotspot_mm, failure.safety_factor, "safety factor"));
            rows.push(point("Layer split hotspot", failure.split_hotspot_mm, failure.split_utilization, "x bond limit"));
        }
        if let Some((point, sample)) = study.probe.and_then(|p| Some((p, result.probe(p)?))) {
            let at = |v: f64| num(v, 4);
            let [x, y, z] = point;
            for (label, value, unit) in [
                ("Probe displacement", DVec3::from_array(sample.displacement_mm).length(), "mm"),
                ("Probe max principal stress", sample.max_principal_mpa, "MPa"),
                ("Probe min principal stress", sample.min_principal_mpa, "MPa"),
                ("Probe von Mises", sample.von_mises_mpa, "MPa"),
            ] {
                rows.push(vec![label.into(), num(x, 2), num(y, 2), num(z, 2), at(value), unit.into()]);
            }
        }
        if !rows.is_empty() {
            sheet = sheet.points("Stress points", &["Point", "X (mm)", "Y (mm)", "Z (mm)", "Value", "Unit"], rows);
        }
        let (title, unit) = match self.display {
            Display::Tension => ("Tension", "MPa"),
            Display::Compression => ("Compression", "MPa"),
            Display::VonMises => ("von Mises", "MPa"),
            Display::LayerTension => ("Layer tension", "x bond limit"),
            Display::Displacement => ("Displacement", "mm"),
        };
        let top = self.display.scale(result);
        Some(
            sheet
                .verdict(verdict)
                .legend(ramp_legend(
                    &format!("{title} ({unit})"),
                    format!("0 {unit}"),
                    format!("{} {unit}", num(top, 3)),
                    |t| ramp(t).map(|c| (c.clamp(0., 1.) * 255.) as u8),
                )),
        )
    }

    pub fn picking(&self) -> bool {
        self.pick.is_some()
    }
    pub fn cancel_pick(&mut self) {
        self.pick = None;
    }
    pub fn pending(&self) -> bool {
        self.studies.iter().any(|s| s.pending.is_some())
    }

    fn current_body(&self, doc: &Document) -> Option<BodyId> {
        let (id, snapshot) = self.body.as_ref()?;
        (doc.is_body_shown(*id) && doc.bodies().get(doc.index_of(*id)?) == Some(snapshot))
            .then_some(*id)
    }

    pub fn click(
        &mut self,
        position: [f32; 2],
        view: View,
        projection: &Projection,
        doc: &Document,
    ) {
        let Some(action) = self.pick else {
            return;
        };
        let hit = camera::pick_with_depth(projection, position);
        if action == Pick::Direction {
            let study = &mut self.studies[self.active];
            let Some(site) = study.setup.load else {
                return;
            };
            let depth = hit.map_or(view.project(site.point)[2], |(_, depth)| depth);
            let vector =
                DVec3::from_array(view.unproject(position, depth)) - DVec3::from_array(site.point);
            if vector.length_squared() > 1e-10 {
                study.setup.yaw = vector.y.atan2(vector.x).to_degrees();
                study.setup.pitch = vector.z.atan2(vector.x.hypot(vector.y)).to_degrees();
                study.invalidate();
                self.pick = None;
            }
            return;
        }
        let Some(((id, face), depth)) = hit else {
            return;
        };
        let point = view.unproject(position, depth);
        if self.current_body(doc) != Some(id) {
            if action != Pick::Support {
                self.error = Some("Pick a face on the supported body.");
                return;
            }
            let Some(index) = doc.index_of(id) else {
                return;
            };
            self.reset_sites();
            self.body = Some((id, doc.bodies()[index].clone()));
        }
        let study = &mut self.studies[self.active];
        let site = Some(Site { face, point });
        match action {
            Pick::Support => {
                study.setup.support = site;
                study.invalidate();
            }
            Pick::Load => {
                study.setup.load = site;
                study.invalidate();
            }
            Pick::Probe => study.probe = Some(point),
            Pick::Bed => self.bed_face = Some(face),
            Pick::Direction => unreachable!(),
        }
        self.error = None;
        self.pick = None;
    }

    fn reset_sites(&mut self) {
        self.body = None;
        self.bed_face = None;
        for study in &mut self.studies {
            study.setup.support = None;
            study.setup.load = None;
            study.invalidate();
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &OcctKernel) {
        if self.body.is_some() && self.current_body(doc).is_none() {
            self.reset_sites();
            self.pick = None;
            self.error = Some("The study body changed. Pick its faces again.");
        }
        if let (Some(face), Some((_, body))) = (self.bed_face.take(), &self.body) {
            let evaluated = kernel.evaluate(body);
            let plane = evaluated
                .as_ref()
                .as_ref()
                .ok()
                .and_then(|value| value.mesh.planes.get(face.0))
                .copied()
                .flatten();
            if let Some(plane) = plane {
                let study = &mut self.studies[self.active];
                study.setup.print.bed_angles_deg = bed_angles(plane.normal);
                study.invalidate();
            } else {
                self.error = Some("Pick a planar face to sit on the print bed.");
            }
        }
        let waiting = self.studies[self.active].pending.is_some();
        for study in &mut self.studies {
            study.update();
        }
        if waiting && self.studies[self.active].result().is_some() {
            self.results = true;
            self.pick = None;
            ui.scroll_to_cursor(Some(egui::Align::TOP));
        }
        if self.studies[self.active].result().is_none() {
            self.results = false;
        }
        crate::units::section_header(ui, "Static stress");
        ui.weak("Linear elasticity · one solid");
        egui::CollapsingHeader::new("Quick bracket sag estimate")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("cantilever-estimate").show(ui, |ui| {
                    input(ui, "Span", &mut self.beam.span_mm, " mm", 1.);
                    input(ui, "Tip load", &mut self.beam.load_n, " N", 1.);
                    input(ui, "Width", &mut self.beam.width_mm, " mm", 1.);
                    input(ui, "Vertical thickness", &mut self.beam.thickness_mm, " mm", 1.);
                    input(ui, "Young’s modulus", &mut self.beam.young_mpa, " MPa", 100.);
                });
                let beam = Cantilever {
                    span_mm: self.beam.span_mm,
                    load_n: self.beam.load_n,
                    width_mm: self.beam.width_mm,
                    thickness_mm: self.beam.thickness_mm,
                    young_mpa: self.beam.young_mpa,
                };
                match beam.tip_deflection_mm() {
                    Ok(deflection) => {
                        ui.strong(format!("Estimated tip deflection: {deflection:.3} mm"));
                        ui.weak("Assumes a straight, uniform rectangular cantilever, fixed at one end, with a point load at the tip. Small-deflection, isotropic Euler–Bernoulli beam; printed layer direction, joints, and local geometry are ignored.");
                    }
                    Err(message) => {
                        ui.colored_label(Color32::LIGHT_RED, message);
                    }
                }
            });
        if let Some(id) = self.current_body(doc) {
            ui.label(doc.body_info(id).name);
        }
        ui.horizontal_wrapped(|ui| {
            if self.has_duplicate {
                let old = self.active;
                ui.selectable_value(&mut self.active, 0, "Study A");
                ui.selectable_value(&mut self.active, 1, "Study B");
                if self.active != old {
                    self.pick = None;
                    self.error = None;
                }
            } else if ui
                .add_enabled(
                    self.studies[0].setup.load.is_some(),
                    egui::Button::new("Duplicate study"),
                )
                .clicked()
            {
                self.studies[1].setup = self.studies[0].setup.clone();
                self.has_duplicate = true;
                self.active = 1;
                self.pick = None;
            }
        });
        ui.horizontal(|ui| {
            if ui.selectable_label(!self.results, "Setup").clicked() {
                self.results = false;
                self.pick = None;
            }
            if ui
                .add_enabled(
                    self.studies[self.active].result().is_some(),
                    egui::SelectableLabel::new(self.results, "Results"),
                )
                .clicked()
            {
                self.results = true;
                self.pick = None;
            }
        });
        ui.separator();
        if !self.results {
            let study = &mut self.studies[self.active];
            ui.collapsing("Quick beam comparison", |ui| {
                ui.weak("Simply supported flat bar · centre point load · linear elastic estimate");
                egui::Grid::new("quick-beam-inputs").show(ui, |ui| {
                    input(ui, "Span", &mut self.quick_beam.span_mm, " mm", 1.);
                    input(ui, "Width", &mut self.quick_beam.width_mm, " mm", 0.5);
                    input(ui, "Centre load", &mut self.quick_beam.force_n, " N", 1.);
                    input(ui, "Young’s modulus", &mut self.quick_beam.young_mpa, " MPa", 100.);
                    input(ui, "First thickness", &mut self.quick_beam.first_thickness_mm, " mm", 0.2);
                });
                let first = self.quick_beam.first_thickness_mm;
                let candidates = [first, first * 1.25, first * 1.5, first * 2., first * 3.];
                match beam_comparison(
                    self.quick_beam.span_mm,
                    self.quick_beam.width_mm,
                    self.quick_beam.force_n,
                    self.quick_beam.young_mpa,
                    &candidates,
                ) {
                    Ok(estimates) => {
                        egui::Grid::new("quick-beam-results")
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("Thickness");
                                ui.strong("Centre sag");
                                ui.end_row();
                                for estimate in estimates {
                                    ui.label(format!("{:.2} mm", estimate.thickness_mm));
                                    ui.label(format!("{:.4} mm", estimate.deflection_mm));
                                    ui.end_row();
                                }
                            });
                        ui.weak("Starting-size guide only. Printed infill, supports and layer direction change stiffness.");
                    }
                    Err(error) => {
                        ui.colored_label(Color32::LIGHT_RED, error);
                    }
                }
            });
            let before = study.setup.study();
            ui.horizontal_wrapped(|ui| {
                for (action, label, enabled) in [
                    (Pick::Support, "Pick support", true),
                    (Pick::Load, "Pick load", study.setup.support.is_some()),
                    (Pick::Direction, "Aim force", study.setup.load.is_some()),
                ] {
                    if ui
                        .add_enabled(
                            enabled,
                            egui::SelectableLabel::new(self.pick == Some(action), label),
                        )
                        .clicked()
                    {
                        self.pick = Some(action);
                        self.error = None;
                    }
                }
            });
            if let Some(action) = self.pick {
                ui.weak(match action {
                Pick::Support => "Click the face to clamp.",
                Pick::Load => "Click a face on the supported body to distribute the force.",
                Pick::Direction => "Click the point the force should aim toward. Empty space keeps the arrow’s depth.",
                Pick::Bed => "Click the planar face that rests on the print bed.",
                Pick::Probe => "Click the result surface to probe its nearest solid cell.",
            });
            }
            ui.horizontal_wrapped(|ui| {
                if let Some(site) = study.setup.support {
                    ui.colored_label(
                        Color32::LIGHT_BLUE,
                        format!("Clamp · face {}", site.face.0 + 1),
                    );
                }
                if let Some(site) = study.setup.load {
                    ui.colored_label(Color32::GOLD, format!("Load · face {}", site.face.0 + 1));
                }
            });
            egui::Grid::new("stress-force").show(ui, |ui| {
                input(ui, "Force", &mut study.setup.force, " N", 0.5);
                input(ui, "Yaw (+X)", &mut study.setup.yaw, "°", 1.);
                input(ui, "Pitch (XY)", &mut study.setup.pitch, "°", 1.);
            });
            if ui.small_button("Flip force").clicked() {
                study.setup.yaw = (study.setup.yaw + 180.).rem_euclid(360.);
                study.setup.pitch = -study.setup.pitch;
            }
            ui.separator();
            egui::ComboBox::from_label("Material")
                .selected_text(study.setup.kind.label())
                .show_ui(ui, |ui| {
                    for kind in [Kind::Isotropic, Kind::Wood, Kind::Print, Kind::Carbon] {
                        ui.selectable_value(&mut study.setup.kind, kind, kind.label());
                    }
                });
            if study.setup.kind == Kind::Isotropic {
                egui::Grid::new("isotropic").show(ui, |ui| {
                    input(ui, "Young’s modulus", &mut study.setup.young, " MPa", 100.);
                    input(ui, "Poisson ratio", &mut study.setup.poisson, "", 0.005);
                });
            } else if study.setup.kind == Kind::Print {
                print_controls(ui, &mut study.setup.print);
                if ui
                    .add_enabled(
                        study.setup.support.is_some(),
                        egui::SelectableLabel::new(self.pick == Some(Pick::Bed), "Pick bed face"),
                    )
                    .clicked()
                {
                    self.pick = Some(Pick::Bed);
                    self.error = None;
                }
            } else {
                ui.weak(study.setup.kind.axes());
                ui.weak("Viewport axes  1 red · 2 green · 3 blue");
                ui.collapsing("Material constants (measured)", |ui| {
                ui.weak("Enter effective elastic constants for your specimen. νij measures strain on j under load on i.");
                egui::Grid::new("orthotropic").show(ui, |ui| {
                    for i in 0..3 {
                        input(ui,["E1","E2","E3"][i],&mut study.setup.directional.young_mpa[i]," MPa",50.);
                        input(ui,["G12","G23","G31"][i],&mut study.setup.directional.shear_mpa[i]," MPa",25.);
                        input(ui,["ν12","ν23","ν31"][i],&mut study.setup.directional.poisson[i],"",0.005);
                    }
                });
            });
                egui::Grid::new("material-orientation").show(ui, |ui| {
                    for (label, value) in ["Material yaw", "Material pitch", "Material roll"]
                        .into_iter()
                        .zip(&mut study.setup.directional.angles_deg)
                    {
                        input(ui, label, value, "°", 1.);
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label("Cells along longest side");
                ui.add(egui::Slider::new(&mut study.setup.resolution, 8..=96));
            });
            let after = study.setup.study();
            if before != after {
                study.invalidate();
            }
            let setup = crate::sim_setup::stress(&crate::sim_setup::StressInput {
                has_body: self.body.is_some(),
                support: study.setup.support.is_some(),
                load: study.setup.load.is_some(),
                same_face: after.is_some_and(|s| s.support == s.load),
                force_n: study.setup.force,
            });
            if let Some(crate::sim_setup::Fix::SetForce(n)) = crate::sim_setup::show(ui, &setup) {
                study.setup.force = n;
            }
            let ready = after.filter(|s| {
                s.support != s.load && study.setup.force.is_finite() && study.setup.force > 0.
            });
            if let Some(s) = after {
                if s.support == s.load {
                    ui.colored_label(
                        Color32::LIGHT_RED,
                        "Choose separate support and load faces.",
                    );
                }
            }
            if ui
                .add_enabled(
                    ready.is_some() && study.pending.is_none(),
                    egui::Button::new("Solve stress"),
                )
                .clicked()
            {
                let settings = ready.unwrap();
                let value = self
                    .body
                    .as_ref()
                    .map(|(_, body)| surface(kernel, body))
                    .expect("picked body");
                match value {
                    Ok(triangles) => {
                        let (tx, rx) = mpsc::channel();
                        let launch = std::thread::Builder::new()
                            .name("cascade-stress".into())
                            .spawn(move || {
                                let _ = tx.send(Analysis::run(settings, &triangles));
                            });
                        study.invalidate();
                        if launch.is_ok() {
                            study.pending = Some(rx);
                        } else {
                            study.result = Some(Err("Could not start the stress solver."));
                        }
                    }
                    Err(error) => study.result = Some(Err(error)),
                }
            }
            if study.pending.is_some() {
                ui.spinner();
                ui.weak(if study.discard_pending {
                    "Finishing previous solve…"
                } else {
                    "Solving voxel stress…"
                });
            }
            if let Some(error) = self.error {
                ui.colored_label(Color32::LIGHT_RED, error);
            }
            if let Some(Err(error)) = study.result {
                ui.colored_label(Color32::LIGHT_RED, error);
            }

            return;
        }
        let study = &self.studies[self.active];
        if let Some(analysis) = study.analysis() {
            let result = &analysis.baseline;
            if result.print_failure.is_none() && self.display == Display::LayerTension {
                self.display = Display::Tension;
            }
            ui.strong(format!(
                "Load-direction deflection {:.6} mm",
                result.load_displacement_mm
            ));
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.display, Display::Tension, "Tension");
                ui.selectable_value(&mut self.display, Display::Compression, "Compression");
                ui.selectable_value(&mut self.display, Display::VonMises, "von Mises");
                if result.print_failure.is_some() {
                    ui.selectable_value(&mut self.display, Display::LayerTension, "Layer tension");
                }
                ui.selectable_value(&mut self.display, Display::Displacement, "Displacement");
            });
            let unit = match self.display {
                Display::Displacement => "mm",
                Display::LayerTension => "× bond limit",
                _ => "MPa",
            };
            ui.label(format!(
                "Colour scale 0–{:.5} {unit}",
                self.display.scale(result)
            ));
            let (bar, painter) =
                ui.allocate_painter(egui::vec2(ui.available_width(), 7.), egui::Sense::hover());
            for i in 0..24 {
                let width = bar.rect.width() / 24.;
                let rect = egui::Rect::from_min_size(
                    egui::pos2(bar.rect.left() + width * i as f32, bar.rect.top()),
                    egui::vec2(width + 0.25, 7.),
                );
                let [r, g, b] = ramp(i as f32 / 23.).map(|v| (v * 255.) as u8);
                painter.rect_filled(rect, 0., Color32::from_rgb(r, g, b));
            }
            if let Some(failure) = result.print_failure {
                print_results(ui, failure, analysis.turned);
            }
            ui.checkbox(&mut self.deform, "Deformed outline");
            if self.deform {
                if self.exaggeration == 0. {
                    self.exaggeration = 10.;
                }
                ui.add(
                    egui::Slider::new(&mut self.exaggeration, 1.0..=1000.)
                        .logarithmic(true)
                        .suffix("×"),
                );
            }
            if ui
                .selectable_label(self.pick == Some(Pick::Probe), "Probe surface")
                .clicked()
            {
                self.pick = Some(Pick::Probe);
            }
            if let Some(sample) = study.probe.and_then(|point| result.probe(point)) {
                ui.label(format!(
                    "Probe displacement {:.6} mm",
                    DVec3::from_array(sample.displacement_mm).length()
                ));
                ui.label(format!(
                    "Principal stress {:.4} to {:.4} MPa",
                    sample.min_principal_mpa, sample.max_principal_mpa
                ));
                if result.print_failure.is_some() {
                    ui.label(format!(
                        "Layer tension {:.2}× local bond limit",
                        sample.split_utilization
                    ));
                }
            }
            ui.collapsing("Mesh and balance", |ui| {
                let [x,y,z] = result.cell_mm;
                let [fx,fy,fz] = result.reaction_n;
                ui.label(format!("{} tetrahedra · {x:.3} × {y:.3} × {z:.3} mm cells", result.tetrahedra));
                ui.label(format!("Gridded volume {:.3} mm³",result.volume_mm3));
                ui.label(format!("Reaction [{fx:.4}, {fy:.4}, {fz:.4}] N"));
                ui.label(format!("Relative force residual {:.1e}",result.residual));
                ui.weak("Surface colours sample nearby cells. Refine the grid to check deflection and stress.");
            });
        }
        if let Some(error) = self.error {
            ui.colored_label(Color32::LIGHT_RED, error);
        }
        if let (Some(a), Some(b)) = (self.studies[0].result(), self.studies[1].result()) {
            ui.separator();
            ui.label(format!(
                "Deflection along the load · A {:.6} mm · B {:.6} mm",
                a.load_displacement_mm, b.load_displacement_mm
            ));
        }
    }

    pub fn decorate(&self, doc: &Document, projection: &mut Projection, view: View) {
        let Some(body) = self.current_body(doc) else {
            return;
        };
        let study = &self.studies[self.active];
        if let Some(analysis) = study.analysis().filter(|_| self.results) {
            let result = &analysis.baseline;
            let scale = self.display.scale(result);
            let spacing = result.cell_mm.into_iter().fold(f64::INFINITY, f64::min);
            projection.tint_body(body, view, spacing, |point| {
                result.probe(point).map(|p| {
                    let t =
                        (self.display.value(p) / scale.max(f64::MIN_POSITIVE)).clamp(0., 1.) as f32;
                    if self.display == Display::LayerTension && p.split_utilization >= 1. {
                        [1., 0.12, 0.45]
                    } else {
                        ramp(t)
                    }
                })
            });
            if let Some(failure) = result.print_failure {
                marker(projection, view, failure.hotspot_mm, [1., 0.72, 0.23]);
                if failure.split_utilization >= 1. {
                    marker(projection, view, failure.split_hotspot_mm, [1., 0.22, 0.54]);
                }
            }
            if self.deform {
                deformed_outline(projection, view, analysis, self.exaggeration);
            }
        }
        for (site, colour) in [
            (study.setup.support, [0.35, 0.78, 1.]),
            (
                study.probe.map(|point| Site {
                    point,
                    face: FaceId(0),
                }),
                [0.9, 0.55, 1.],
            ),
        ] {
            if let Some(site) = site {
                let [x, y, _] = view.project(site.point);
                for (dx, dy) in [(0.012, 0.), (0., 0.012)] {
                    projection.lines.push(line(
                        Vec2::new(x - dx, y - dy),
                        Vec2::new(x + dx, y + dy),
                        colour,
                    ));
                }
            }
        }
        if let Some(site) = study
            .setup
            .support
            .filter(|_| study.setup.kind != Kind::Isotropic)
        {
            let [x, y, _] = view.project(site.point);
            let tail = Vec2::new(x, y);
            let material = if study.setup.kind == Kind::Print {
                study.setup.print.elastic()
            } else {
                study.setup.directional
            };
            for (axis, color) in material.axes().into_iter().zip([
                [1., 0.41, 0.42],
                [0.45, 0.94, 0.65],
                [0.44, 0.69, 1.],
            ]) {
                if !axis.into_iter().all(f64::is_finite) {
                    continue;
                }
                let tip = std::array::from_fn(|i| site.point[i] + axis[i]);
                let [x, y, _] = view.project(tip);
                let delta = (Vec2::new(x, y) - tail).normalize_or_zero();
                projection
                    .lines
                    .push(line(tail, tail + delta * 0.06, color));
            }
        }
        if let Some(site) = study.setup.load {
            let [x, y, _] = view.project(site.point);
            let origin = Vec2::new(x, y);
            let world = DVec3::from_array(site.point) + study.setup.direction();
            let [x, y, _] = view.project(world.to_array());
            let direction = (Vec2::new(x, y) - origin).normalize_or_zero();
            let end = origin + 0.12 * direction;
            let side = Vec2::new(-direction.y, direction.x);
            let gold = [1., 0.71, 0.23];
            if direction != Vec2::ZERO {
                projection.lines.extend([
                    line(origin, end, gold),
                    line(end, end - 0.026 * direction + 0.016 * side, gold),
                    line(end, end - 0.026 * direction - 0.016 * side, gold),
                ]);
            } else {
                projection.lines.push(line(
                    origin - Vec2::splat(0.012),
                    origin + Vec2::splat(0.012),
                    gold,
                ));
            }
        }
    }
}

fn bed_angles(outward: [f64; 3]) -> [f64; 2] {
    // A face down on the bed has outward normal pointing against the build axis.
    let [x, y, z] = outward.map(|v| -v);
    let horizontal = x.hypot(y);
    let yaw = if horizontal < 1e-12 {
        0.
    } else {
        y.atan2(x).to_degrees()
    };
    [yaw, horizontal.atan2(z).to_degrees()]
}

fn print_controls(ui: &mut egui::Ui, print: &mut PrintSettings) {
    ui.label(format!(
        "Print profile · {} · {:.2} mm layers",
        print.filament.label(),
        print.layer_mm
    ));
    let mut percent = print.infill * 100.;
    if ui
        .add(
            egui::Slider::new(&mut percent, 5.0..=100.)
                .text("Infill")
                .suffix("%"),
        )
        .changed()
    {
        print.infill = percent / 100.;
    }
    ui.add(egui::Slider::new(&mut print.walls, 0..=10).text("Walls"));
    ui.add(egui::Slider::new(&mut print.skins, 0..=12).text("Top/bottom layers"));
    ui.add(egui::Slider::new(&mut print.bond_ratio, 0.05..=1.).text("Bond strength / XY"));
    ui.label("Build direction in part coordinates · blue axis");
    ui.horizontal(|ui| {
        for (label, angles) in [("+Z", [0., 0.]), ("+X", [0., 90.]), ("+Y", [90., 90.])] {
            if ui
                .selectable_label(print.bed_angles_deg == angles, label)
                .clicked()
            {
                print.bed_angles_deg = angles;
            }
        }
    });
    egui::Grid::new("print-bed-angles").show(ui, |ui| {
        let [yaw, pitch] = &mut print.bed_angles_deg;
        input(ui, "Bed yaw", yaw, "°", 1.);
        input(ui, "Bed tilt", pitch, "°", 1.);
    });
    ui.weak("Match the orientation on the bed. The second solve tilts it 90° along the chosen yaw, with the load and clamp unchanged.");
}

fn print_results(
    ui: &mut egui::Ui,
    result: PrintFailure,
    turned: Option<Result<PrintFailure, &'static str>>,
) {
    ui.separator();
    ui.strong(format!("Safety factor {:.2}×", result.safety_factor));
    ui.label(format!(
        "First failure estimate {:.2} N · gold marker",
        result.first_failure_n
    ));
    if result.split_utilization >= 1. {
        ui.colored_label(
            Color32::from_rgb(255, 90, 145),
            format!(
                "Layers split here · {:.2}× bond limit",
                result.split_utilization
            ),
        );
    } else {
        ui.label(format!(
            "Peak through-layer tension {:.2}× bond limit",
            result.split_utilization
        ));
    }
    match turned {
        Some(Ok(other)) => {
            ui.label(format!(
                "90° orientation · {:.2} N first failure",
                other.first_failure_n
            ));
            if other.first_failure_n > result.first_failure_n * 1.05 {
                ui.strong("The 90° orientation is stronger in this load case.");
            } else if other.first_failure_n < result.first_failure_n * 0.95 {
                ui.label("Keep the current orientation for this load case.");
            } else {
                ui.label("Neither orientation has a clear advantage.");
            }
        }
        Some(Err(reason)) => {
            ui.colored_label(
                Color32::LIGHT_RED,
                format!("90° comparison failed: {reason}"),
            );
        }
        None => {}
    }
    ui.weak(format!("{:.0}% effective solid skin · linear estimate. Check mesh convergence and test the actual print.", 100. * result.shell_volume_fraction));
}

fn marker(projection: &mut Projection, view: View, point: [f64; 3], color: [f32; 3]) {
    let [x, y, _] = view.project(point);
    let p = Vec2::new(x, y);
    for direction in [Vec2::X, Vec2::Y] {
        projection
            .lines
            .push(line(p - direction * 0.018, p + direction * 0.018, color));
    }
}

fn deformed_outline(projection: &mut Projection, view: View, analysis: &Analysis, factor: f64) {
    let spacing = analysis
        .baseline
        .cell_mm
        .into_iter()
        .fold(f64::INFINITY, f64::min);
    let project = |p: DVec3| {
        let shift = analysis
            .baseline
            .probe(p.to_array())
            .map_or(DVec3::ZERO, |probe| {
                DVec3::from_array(probe.displacement_mm) * factor
            });
        let [x, y, _] = view.project((p + shift).to_array());
        Vec2::new(x, y)
    };
    for &[a, b] in &analysis.wire {
        let [a, b] = [a, b].map(DVec3::from_array);
        let count = (a.distance(b) / spacing).ceil().clamp(1., 24.) as u32;
        let mut previous = project(a);
        for i in 1..=count {
            let next = project(a.lerp(b, f64::from(i) / f64::from(count)));
            let mut segment = line(previous, next, [0.48, 0.92, 0.82]);
            segment.width = 1.;
            projection.lines.push(segment);
            previous = next;
        }
    }
}

fn ramp(t: f32) -> [f32; 3] {
    [0.15 + 0.83 * t, 0.58 - 0.32 * t, 0.86 - 0.64 * t]
}

fn line(a: Vec2, b: Vec2, color: [f32; 3]) -> Line {
    Line {
        a: [a.x, a.y, 0.],
        b: [b.x, b.y, 0.],
        color,
        width: 3.0,
        bias: 0.,
    }
}

const BAD_ANALYSIS_MESH: &str =
    "The CAD solid is valid, but Plonk could not make a closed stress mesh that matches it. No result was calculated.";

fn surface(kernel: &OcctKernel, body: &Body) -> Result<Vec<SurfaceTriangle>, &'static str> {
    let evaluated = kernel.evaluate(body);
    let s = evaluated
        .as_ref()
        .as_ref()
        .map_err(|_| "The CAD body could not be evaluated.")?;
    if !s.facts.valid || s.facts.solids != 1 {
        return Err("Stress requires one valid CAD solid.");
    }
    analysis_surface(&s.mesh.mesh, s.facts.volume).ok_or(BAD_ANALYSIS_MESH)
}

/// OCCT can emit zero-area triangles at the poles of curved faces. After the
/// kernel's 1e-8 mm weld, these are triangles with a repeated vertex index.
/// Drop only those redundant triangles, never move vertices or fill holes,
/// and independently verify the remaining closed, oriented surface.
fn analysis_surface(mesh: &Mesh, cad_volume: f64) -> Option<Vec<SurfaceTriangle>> {
    if mesh.triangles.len() != mesh.triangle_faces.len()
        || !cad_volume.is_finite()
        || cad_volume <= 0.
    {
        return None;
    }
    let origin = DVec3::from_array(*mesh.vertices.first()?);
    let mut volume = 0.;
    let mut next = HashMap::with_capacity(mesh.triangles.len() * 3);
    let mut degree = vec![0; mesh.vertices.len()];
    let mut neighbor = vec![0; mesh.vertices.len()];
    let mut faces_seen = vec![false; mesh.faces.len()];
    let mut triangles = Vec::with_capacity(mesh.triangles.len());
    for (&[a, b, c], &FaceId(face)) in mesh.triangles.iter().zip(&mesh.triangle_faces) {
        let points = [
            *mesh.vertices.get(a)?,
            *mesh.vertices.get(b)?,
            *mesh.vertices.get(c)?,
        ];
        let seen = faces_seen.get_mut(face)?;
        // A repeated index represents a collapsed edge and two opposite copies
        // of the same other edge. Removing it cannot change surface area or volume.
        if a == b || b == c || c == a {
            continue;
        }
        let [x, y, z] = points.map(|p| DVec3::from_array(p) - origin);
        let area = (y - x).cross(z - x).length_squared();
        if !area.is_finite() || area <= 0. {
            return None;
        }
        volume += x.dot(y.cross(z)) / 6.;
        *seen = true;
        triangles.push(SurfaceTriangle { points, face });
        // Each directed edge may appear just once, with a partner below.
        // (v, from) -> to is also a step around the triangle fan at v.
        for (v, from, to) in [(a, b, c), (b, c, a), (c, a, b)] {
            if next.insert((v, from), to).is_some() {
                return None;
            }
            degree[v] += 1;
            neighbor[v] = from;
        }
    }
    if triangles.is_empty()
        || !faces_seen.into_iter().all(|seen| seen)
        || next.keys().any(|&(a, b)| !next.contains_key(&(b, a)))
        || !volume.is_finite()
        || volume <= 0.
        // Guard against a closed but materially different approximation. This
        // is a preflight sanity bound, not an accuracy claim about the solve.
        || (volume - cad_volume).abs() / cad_volume > 0.005
    {
        return None;
    }
    for (v, (&count, &start)) in degree.iter().zip(&neighbor).enumerate() {
        if count == 0 {
            continue;
        }
        let mut at = start;
        for step in 1..=count {
            at = *next.get(&(v, at))?;
            // Distinct surface fans touching at a point still pass the edge
            // check, but return to their own start before visiting all faces.
            if (at == start) != (step == count) {
                return None;
            }
        }
    }
    Some(triangles)
}

#[cfg(test)]
mod tests {
    /// One engine for every test here.
    fn kernel() -> OcctKernel {
        OcctKernel::default()
    }

    use super::*;

    fn face_on(triangles: &[SurfaceTriangle], axis: usize, value: f64) -> usize {
        triangles
            .iter()
            .find(|t| t.points.iter().all(|p| (p[axis] - value).abs() < 1e-6))
            .expect("fixture plane")
            .face
    }

    #[test]
    fn rounded_mesh_can_drop_only_redundant_triangles() {
        let doc = cad_io::decode(include_str!(
            "../../../examples/parts/filleted-l-bracket.cadscene"
        ))
        .unwrap();
        let kernel = kernel();
        let cached = kernel.evaluate(&doc.bodies()[0]);
        let rounded = cached.as_ref().as_ref().unwrap();
        let original = analysis_surface(&rounded.mesh.mesh, rounded.facts.volume).unwrap();
        let mut mesh = (*rounded.mesh.mesh).clone();
        let [a, b, _] = mesh.triangles[0];
        mesh.triangles.push([a, a, b]);
        mesh.triangle_faces.push(mesh.triangle_faces[0]);
        let corrected = analysis_surface(&mesh, rounded.facts.volume).unwrap();
        assert_eq!(corrected.len(), original.len());
        assert!(corrected
            .iter()
            .zip(original)
            .all(|(a, b)| a.points == b.points && a.face == b.face));

        // Neither an actual missing triangle nor a mismatched volume may pass.
        mesh.triangles.swap_remove(0);
        mesh.triangle_faces.swap_remove(0);
        assert!(analysis_surface(&mesh, rounded.facts.volume).is_none());
        assert!(analysis_surface(&rounded.mesh.mesh, rounded.facts.volume * 1.1).is_none());
    }

    #[test]
    fn tangent_bore_is_rejected_even_though_the_cad_solid_is_valid() {
        // Use the native kernel directly: Plonk's normal hole tool already
        // rejects tangent holes in blocks, but imported CAD can contain them.
        let stock = cad_occt::Solid::cuboid([0.; 3], [20., 10., 8.]).unwrap();
        let tool = cad_occt::Solid::z_cylinder([2., 5., -1.], 2., 10.).unwrap();
        let cut = stock.cut(&tool).unwrap();
        let facts = cut.facts().unwrap();
        let mesh = cut.tessellate(cad_occt::Tolerance::default()).unwrap();
        assert!(facts.valid);
        assert_eq!(facts.solids, 1);
        assert!(mesh.overused_edges > 0);
        assert!(analysis_surface(&mesh.mesh, facts.volume).is_none());
    }

    #[test]
    fn two_closed_triangle_fans_touching_at_one_vertex_are_not_manifold() {
        let a = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
        let b = [[0, 4, 5], [0, 6, 4], [0, 5, 6], [4, 6, 5]];
        let mesh = Mesh {
            faces: vec![cad_model::Surface::Plane; 8],
            triangle_faces: (0..8).map(FaceId).collect(),
            vertices: vec![
                [0., 0., 0.],
                [1., 0., 0.],
                [0., 1., 0.],
                [0., 0., 1.],
                [-1., 0., 0.],
                [0., -1., 0.],
                [0., 0., -1.],
            ],
            triangles: a.into_iter().chain(b).collect(),
        };
        assert!(analysis_surface(&mesh, 1. / 3.).is_none());
    }

    #[test]
    fn picked_face_cantilever_converges_toward_beam_deflection() {
        let kernel = kernel();
        let beam = Body::new([0.; 3], [100., 10., 10.]).unwrap();
        let triangles = surface(&kernel, &beam).unwrap();
        let settings = SolidStudy {
            support: face_on(&triangles, 0, 0.),
            load: face_on(&triangles, 0, 100.),
            force_n: [0., 0., -10.],
            material: Material::Isotropic {
                young_mpa: 200_000.,
                poisson: 0.3,
            },
            resolution: 40,
        };
        let expected = 0.02;
        let coarse = settings.run(&triangles).unwrap();
        let fine = SolidStudy {
            resolution: 96,
            ..settings
        }
        .run(&triangles)
        .unwrap();
        let err = |result: &SolidResult| (result.load_displacement_mm / expected - 1.).abs();
        println!("Cantilever 100×10×10 mm, 10 N: theory {expected} mm; coarse {:.8} mm (error {:.2}%, {} tets), fine {:.8} mm (error {:.2}%, {} tets), reaction {:?}",
            coarse.load_displacement_mm, 100.*err(&coarse), coarse.tetrahedra,
            fine.load_displacement_mm, 100.*err(&fine), fine.tetrahedra, fine.reaction_n);
        assert!(err(&fine) < 0.05 && err(&fine) < err(&coarse));
        assert!(fine.peak_tension_mpa > 0. && fine.peak_compression_mpa > 0.);
        assert!((fine.reaction_n[2] - 10.).abs() < 1e-5);
    }

    #[test]
    fn selected_bed_face_points_build_axis_into_the_solid() {
        for normal in [[0., 0., -1.], [1., 0., 0.], [0., 1., 0.], [0.6, 0., 0.8]] {
            let print = PrintSettings {
                bed_angles_deg: bed_angles(normal),
                ..PrintSettings::default()
            };
            let up = DVec3::from_array(print.elastic().axes()[2]);
            assert!((up + DVec3::from_array(normal)).length() < 1e-12);
            assert!(
                up.dot(DVec3::from_array(print.turned().elastic().axes()[2]))
                    .abs()
                    < 1e-12
            );
        }
    }

    #[test]
    fn saved_stress_sheet_has_units_verdict_and_points() {
        let kernel = kernel();
        let beam = Body::new([0.; 3], [60., 12., 10.]).unwrap();
        let triangles = surface(&kernel, &beam).unwrap();
        let settings = SolidStudy {
            support: face_on(&triangles, 0, 0.),
            load: face_on(&triangles, 0, 60.),
            force_n: [0., 0., -50.],
            material: Material::Printed(PrintSettings::default()),
            resolution: 24,
        };
        let mut panel = Panel::default();
        panel.studies[0].setup.kind = Kind::Print;
        panel.studies[0].result = Some(Analysis::run(settings, &triangles));
        panel.studies[0].probe = Some([30., 6., 5.]);
        let verdict = panel.verdict();
        let csv = panel.sheet(verdict.as_ref()).unwrap().to_csv("Beam");
        assert!(csv.contains("Section,Name,Value,Unit\r\n"));
        assert!(csv.contains("Result,Peak von Mises,"));
        assert!(csv.contains(",MPa\r\n"));
        assert!(csv.contains("Verdict,"));
        assert!(csv.contains("Weakest point,"));
        assert!(csv.contains("Probe von Mises,"));
    }

    #[test]
    fn printed_beam_has_orientation_and_shell_effects() {
        let kernel = kernel();
        let beam = Body::new([0.; 3], [60., 12., 10.]).unwrap();
        let triangles = surface(&kernel, &beam).unwrap();
        let print = PrintSettings::default();
        let settings = SolidStudy {
            support: face_on(&triangles, 0, 0.),
            load: face_on(&triangles, 0, 60.),
            force_n: [0., 0., -50.],
            material: Material::Printed(print),
            resolution: 36,
        };
        let analysis = Analysis::run(settings, &triangles).unwrap();
        let flat = analysis.baseline.print_failure.unwrap();
        let upright = analysis.turned.unwrap().unwrap();
        println!(
            "PLA cantilever at 50 N: Z bed normal {:.3} N onset (split {:.3}×); X bed normal {:.3} N onset (split {:.3}×); skin {:.1}%",
            flat.first_failure_n, flat.split_utilization, upright.first_failure_n,
            upright.split_utilization, 100. * flat.shell_volume_fraction
        );
        assert!(flat.first_failure_n > upright.first_failure_n * 1.10);
        assert!(flat.split_utilization < 1. && upright.split_utilization > 1.);
        assert!((flat.first_failure_n - 50. * flat.safety_factor).abs() < 1e-10);
        let more_material = |walls, infill| {
            SolidStudy {
                material: Material::Printed(PrintSettings {
                    walls,
                    infill,
                    ..print
                }),
                ..settings
            }
            .run(&triangles)
            .unwrap()
        };
        let thicker = more_material(4, print.infill);
        let dense = more_material(print.walls, 1.);
        assert!(thicker.print_failure.unwrap().shell_volume_fraction > flat.shell_volume_fraction);
        assert!(thicker.load_displacement_mm < analysis.baseline.load_displacement_mm);
        assert!(dense.load_displacement_mm < analysis.baseline.load_displacement_mm);
        println!(
            "20% infill deflection: 2 walls {:.5} mm, 4 walls {:.5} mm. 100% infill {:.5} mm.",
            analysis.baseline.load_displacement_mm,
            thicker.load_displacement_mm,
            dense.load_displacement_mm
        );
    }

    #[test]
    fn drilling_removes_cells_from_the_load_path() {
        let kernel = kernel();
        let doc = cad_io::decode(include_str!("../../../examples/drilled-block.cadscene")).unwrap();
        let triangles = surface(&kernel, &doc.bodies()[0]).unwrap();
        let result = SolidStudy {
            support: face_on(&triangles, 2, 0.),
            load: face_on(&triangles, 2, 8.),
            force_n: [0., 0., 30.],
            material: Material::Printed(PrintSettings {
                filament: Filament::Petg,
                layer_mm: 0.28,
                ..PrintSettings::default()
            }),
            resolution: 40,
        }
        .run(&triangles)
        .unwrap();
        assert!((result.volume_mm3 - 1499.469).abs() < 10.);
        assert!(result.probe([10., 5., 4.]).is_none());
        assert!(result.probe([10., 2., 4.]).is_some());
        assert!((result.reaction_n[2] + 30.).abs() < 1e-6);
        let failure = result.print_failure.unwrap();
        assert!(failure.shell_volume_fraction > 0. && failure.shell_volume_fraction < 1.);
        assert!(failure.first_failure_n.is_finite() && failure.first_failure_n > 0.);
        println!(
            "Drilled PETG block: voxel volume {:.3} mm³; onset {:.2} N.",
            result.volume_mm3, failure.first_failure_n
        );
    }

    #[test]
    fn filleted_bracket_responds_to_ninety_degree_material_rotation() {
        let kernel = kernel();
        let doc = cad_io::decode(include_str!(
            "../../../examples/parts/filleted-l-bracket.cadscene"
        ))
        .unwrap();
        let triangles = surface(&kernel, &doc.bodies()[0]).unwrap();
        // Synthetic engineering constants exercise rotation without claiming a material preset.
        let mut properties = Orthotropic {
            young_mpa: [12_000., 2_000., 1_200.],
            shear_mpa: [1000., 600., 800.],
            poisson: [0.2, 0.2, 0.08],
            angles_deg: [0.; 3],
        };
        let settings = SolidStudy {
            support: face_on(&triangles, 2, 0.),
            load: face_on(&triangles, 2, 23.),
            force_n: [20., 0., 0.],
            material: Material::Orthotropic(properties),
            resolution: 72,
        };
        let a = settings.run(&triangles).unwrap();
        properties.angles_deg[1] = 90.;
        let b = SolidStudy {
            material: Material::Orthotropic(properties),
            ..settings
        }
        .run(&triangles)
        .unwrap();
        println!("Filleted bracket 20 N: deflection {:.8} → {:.8} mm; voxel volume {:.3} mm³, {} tets; reaction A {:?}, B {:?}",
            a.load_displacement_mm, b.load_displacement_mm, a.volume_mm3, a.tetrahedra, a.reaction_n, b.reaction_n);
        assert!(
            a.load_displacement_mm > b.load_displacement_mm * 1.1 && b.load_displacement_mm > 0.
        );
        // The removed corner must survive voxelization as a volume loss.
        assert!(a.volume_mm3 < 6480. && a.volume_mm3 > 6450.);
        assert!(a.probe([2., 12., 23.]).is_some());
    }
}
