use crate::{
    camera::{self, Line, Projection, View},
    simulation::input,
};
use cad_model::{Body, BodyId, Document, FaceId};
use cad_occt::OcctKernel;
use cad_sim::elasticity::{Material, Orthotropic, SolidResult, SolidStudy, SurfaceTriangle};
use egui::Color32;
use glam::{DVec3, Vec2};
use std::sync::mpsc::{self, Receiver, TryRecvError};

type Outcome = Result<SolidResult, &'static str>;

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
            material: if self.kind == Kind::Isotropic {
                Material::Isotropic {
                    young_mpa: self.young,
                    poisson: self.poisson,
                }
            } else {
                Material::Orthotropic(self.directional)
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

    fn result(&self) -> Option<&SolidResult> {
        self.result.as_ref()?.as_ref().ok()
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
    Displacement,
}

impl Display {
    fn value(self, p: cad_sim::elasticity::Probe) -> f64 {
        match self {
            Self::Tension => p.max_principal_mpa.max(0.),
            Self::Compression => (-p.min_principal_mpa).max(0.),
            Self::Displacement => DVec3::from_array(p.displacement_mm).length(),
        }
    }
    fn scale(self, result: &SolidResult) -> f64 {
        match self {
            Self::Tension => result.peak_tension_mpa,
            Self::Compression => result.peak_compression_mpa,
            Self::Displacement => result.peak_displacement_mm,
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
    error: Option<&'static str>,
    display: Display,
    results: bool,
}

impl Panel {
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
            Pick::Direction => unreachable!(),
        }
        self.error = None;
        self.pick = None;
    }

    fn reset_sites(&mut self) {
        self.body = None;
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
        ui.heading("Static stress");
        ui.weak("Linear elasticity · one solid");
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
                ui.add(egui::DragValue::new(&mut study.setup.resolution).clamp_range(8..=96));
            });
            let after = study.setup.study();
            if before != after {
                study.invalidate();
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
                                let _ = tx.send(settings.run(&triangles));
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
                    "Solving displacement…"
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
        if let Some(result) = study.result() {
            ui.strong(format!(
                "Load-direction deflection {:.6} mm",
                result.load_displacement_mm
            ));
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.display, Display::Tension, "Tension");
                ui.selectable_value(&mut self.display, Display::Compression, "Compression");
                ui.selectable_value(&mut self.display, Display::Displacement, "Displacement");
            });
            let unit = if self.display == Display::Displacement {
                "mm"
            } else {
                "MPa"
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
        if let Some(result) = study.result() {
            let scale = self.display.scale(result);
            let spacing = result.cell_mm.into_iter().fold(f64::INFINITY, f64::min);
            projection.tint_body(body, view, spacing, |point| {
                result.probe(point).map(|p| {
                    let t =
                        (self.display.value(p) / scale.max(f64::MIN_POSITIVE)).clamp(0., 1.) as f32;
                    ramp(t)
                })
            });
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
            for (axis, color) in study.setup.directional.axes().into_iter().zip([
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

fn surface(kernel: &OcctKernel, body: &Body) -> Result<Vec<SurfaceTriangle>, &'static str> {
    let evaluated = kernel.evaluate(body);
    let s = evaluated
        .as_ref()
        .as_ref()
        .map_err(|_| "The CAD body could not be evaluated.")?;
    if !s.facts.valid || s.facts.solids != 1 || !s.mesh.manifold {
        return Err("Stress requires a valid, closed CAD solid.");
    }
    let mesh = &s.mesh.mesh;
    Ok(mesh
        .triangles
        .iter()
        .zip(&mesh.triangle_faces)
        .map(|(indices, face)| SurfaceTriangle {
            points: indices.map(|i| mesh.vertices[i]),
            face: face.0,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face_on(triangles: &[SurfaceTriangle], axis: usize, value: f64) -> usize {
        triangles
            .iter()
            .find(|t| t.points.iter().all(|p| (p[axis] - value).abs() < 1e-6))
            .expect("fixture plane")
            .face
    }

    #[test]
    fn picked_face_cantilever_converges_toward_beam_deflection() {
        let kernel = OcctKernel::default();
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
            resolution: 80,
            ..settings
        }
        .run(&triangles)
        .unwrap();
        let err = |result: &SolidResult| (result.load_displacement_mm / expected - 1.).abs();
        println!("Cantilever 100×10×10 mm, 10 N: theory {expected} mm; coarse {:.8} mm (error {:.2}%, {} tets), fine {:.8} mm (error {:.2}%, {} tets), reaction {:?}",
            coarse.load_displacement_mm, 100.*err(&coarse), coarse.tetrahedra,
            fine.load_displacement_mm, 100.*err(&fine), fine.tetrahedra, fine.reaction_n);
        assert!(err(&fine) < 0.1 && err(&fine) < err(&coarse));
        assert!(fine.peak_tension_mpa > 0. && fine.peak_compression_mpa > 0.);
        assert!((fine.reaction_n[2] - 10.).abs() < 1e-5);
    }

    #[test]
    fn drilling_removes_cells_from_the_load_path() {
        let kernel = OcctKernel::default();
        let doc = cad_io::decode(include_str!("../../../examples/drilled-block.cadscene")).unwrap();
        let triangles = surface(&kernel, &doc.bodies()[0]).unwrap();
        let result = SolidStudy {
            support: face_on(&triangles, 2, 0.),
            load: face_on(&triangles, 2, 8.),
            force_n: [0., 0., 30.],
            material: Material::Isotropic {
                young_mpa: 200_000.,
                poisson: 0.3,
            },
            resolution: 40,
        }
        .run(&triangles)
        .unwrap();
        assert!((result.volume_mm3 - 1499.469).abs() < 10.);
        assert!(result.probe([10., 5., 4.]).is_none());
        assert!(result.probe([10., 2., 4.]).is_some());
        assert!((result.reaction_n[2] + 30.).abs() < 1e-6);
    }

    #[test]
    fn filleted_bracket_responds_to_ninety_degree_material_rotation() {
        let kernel = OcctKernel::default();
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
