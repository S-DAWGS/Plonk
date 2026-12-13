//! An inlet preview draws straight trajectories up to their first contact with
//! the visible solid meshes. The pipe solver lives separately in cad-sim.
use crate::{
    camera::{self, Line, Projection, View},
    simulation::input,
};
use cad_model::{Body, BodyId, Document, Point};
use cad_occt::OcctKernel;
use cad_sim::external::fan_sweep_l_min;
use cad_plop::Plop;
use egui::{Color32, RichText};
use glam::DVec3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Fluid {
    #[default]
    Air,
    Water,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    Source,
    Aim,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Inlet {
    source: Point,
    yaw_deg: f64,
    pitch_deg: f64,
    speed: f64,
    diameter: f64,
    length: f64,
}

impl Inlet {
    fn direction(self) -> DVec3 {
        let (s, c) = self.yaw_deg.to_radians().sin_cos();
        let (z, xy) = self.pitch_deg.to_radians().sin_cos();
        DVec3::new(c * xy, s * xy, z)
    }

    fn aim_at(&mut self, point: Point) -> bool {
        let delta = DVec3::from_array(point) - DVec3::from_array(self.source);
        let distance = delta.length();
        if distance < 1e-6 {
            return false;
        }
        self.yaw_deg = delta.y.atan2(delta.x).to_degrees();
        self.pitch_deg = delta.z.atan2(delta.x.hypot(delta.y)).to_degrees();
        self.length = distance;
        true
    }

    fn valid(self) -> bool {
        self.source.into_iter().all(f64::is_finite)
            && self.yaw_deg.is_finite()
            && self.pitch_deg.is_finite()
            && [self.speed, self.diameter, self.length]
                .into_iter()
                .all(|value| value.is_finite() && value > 0.)
    }

    fn lanes(self) -> Vec<DVec3> {
        let direction = self.direction();
        let (u, v) = basis(direction);
        let source = DVec3::from_array(self.source);
        let mut lanes = vec![source];
        for (radius, count) in [(0.23, 6), (0.46, 12)] {
            for i in 0..count {
                let (s, c) = (std::f64::consts::TAU * i as f64 / count as f64).sin_cos();
                lanes.push(source + (u * c + v * s) * (radius * self.diameter));
            }
        }
        lanes
    }
}

fn basis(direction: DVec3) -> (DVec3, DVec3) {
    let axis = if direction.z.abs() > 0.9 {
        DVec3::X
    } else {
        DVec3::Z
    };
    let u = direction.cross(axis).normalize();
    (u, direction.cross(u))
}

fn ray_hit(origin: DVec3, direction: DVec3, triangle: [DVec3; 3]) -> Option<f64> {
    let [a, b, c] = triangle;
    let ab = b - a;
    let ac = c - a;
    let p = direction.cross(ac);
    let det = ab.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let from_a = origin - a;
    let u = from_a.dot(p) / det;
    let q = from_a.cross(ab);
    let v = direction.dot(q) / det;
    let t = ac.dot(q) / det;
    if u < -1e-9 || v < -1e-9 || u + v > 1. + 1e-9 {
        return None;
    }
    if t > 1e-5 {
        Some(t)
    } else if t >= -1e-5 && det > 0. {
        // A source picked on a face can emit outward. An inward ray is already
        // at contact, allowing for the viewport's single-precision hit point.
        Some(0.)
    } else {
        None
    }
}

struct Trajectories {
    inlet: Inlet,
    scene: Vec<(BodyId, Body)>,
    lanes: Vec<(DVec3, f64)>,
}

#[derive(Default)]
pub struct Preview {
    inlet: Option<Inlet>,
    fluid: Fluid,
    pick: Option<Pick>,
    visible: bool,
    message: Option<&'static str>,
    trajectories: Option<Trajectories>,
    clearance: Option<(Inlet, Option<f64>)>,
}

impl Preview {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        selected: Option<BodyId>,
        kernel: &OcctKernel,
    ) {
        let inlet = self
            .inlet
            .get_or_insert_with(|| default_inlet(doc, selected));
        crate::units::section_header(ui, "Inlet conditions");
        ui.weak("See where incoming air or water first contacts your part.");
        ui.weak("Quick fan check (air): compare a gentle and a stronger setting.");
        ui.horizontal(|ui| {
            if ui.button("Gentle · 1.5 m/s").clicked() {
                inlet.speed = 1.5;
            }
            if ui.button("Strong · 3 m/s").clicked() {
                inlet.speed = 3.;
            }
        });
        if let Ok([gentle, strong]) = fan_sweep_l_min(inlet.diameter, [1.5, 3.]) {
            ui.label(format!("Estimated inlet airflow: {gentle:.1} vs {strong:.1} L/min"));
        }
        ui.add_space(6.);
        egui::ComboBox::from_id_source("inlet-fluid")
            .selected_text(match self.fluid {
                Fluid::Air => "Air",
                Fluid::Water => "Water",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.fluid, Fluid::Air, "Air");
                ui.selectable_value(&mut self.fluid, Fluid::Water, "Water");
            });
        ui.add_space(4.);
        ui.horizontal(|ui| {
            let label = if self.visible {
                "Hide preview"
            } else {
                "Show preview"
            };
            let button = egui::Button::new(
                RichText::new(label)
                    .strong()
                    .color(ui.visuals().selection.stroke.color),
            )
            .fill(ui.visuals().selection.bg_fill);
            if ui.add_enabled(inlet.valid(), button).clicked() {
                self.visible = !self.visible;
                self.pick = None;
            }
            if ui.button("Reset inlet").clicked() {
                *inlet = default_inlet(doc, selected);
                self.message = None;
                self.pick = None;
            }
        });
        ui.horizontal(|ui| {
            for (pick, label) in [(Pick::Source, "Pick inlet"), (Pick::Aim, "Pick target")] {
                if ui
                    .selectable_label(self.pick == Some(pick), label)
                    .clicked()
                {
                    self.pick = (self.pick != Some(pick)).then_some(pick);
                    self.message = None;
                }
            }
        });
        if let Some(pick) = self.pick {
            ui.label(
                RichText::new(match pick {
                    Pick::Source => "Click a surface or the grid to place the inlet.",
                    Pick::Aim => "Click a surface or the grid to aim at that point.",
                })
                .color(Color32::LIGHT_BLUE),
            );
        }
        if let Some(message) = self.message {
            ui.colored_label(Color32::LIGHT_RED, message);
        }

        egui::Grid::new("inlet-coordinates")
            .num_columns(2)
            .min_col_width(98.)
            .show(ui, |ui| {
                for (axis, coordinate) in ["Inlet X", "Inlet Y", "Inlet Z"]
                    .into_iter()
                    .zip(&mut inlet.source)
                {
                    input(ui, axis, coordinate, " mm", 0.5);
                }
                input(ui, "Yaw (+X)", &mut inlet.yaw_deg, "°", 0.5);
                input(ui, "Pitch (XY)", &mut inlet.pitch_deg, "°", 0.5);
                input(ui, "Speed", &mut inlet.speed, " m/s", 0.1);
                input(ui, "Inlet diameter", &mut inlet.diameter, " mm", 0.5);
                input(ui, "Travel distance", &mut inlet.length, " mm", 1.);
            });
        if !inlet.valid() {
            ui.colored_label(
                Color32::LIGHT_RED,
                "Enter finite coordinates and positive speed, diameter and distance.",
            );
        }
        if self.visible {
            let direction = inlet.direction();
            ui.weak(format!(
                "Direction [{:+.2}, {:+.2}, {:+.2}] · Animation slowed",
                direction.x, direction.y, direction.z
            ));
            let distance = match self.clearance {
                Some((cached, distance)) if cached == *inlet => distance,
                _ => {
                    let distance = centreline_hit(doc, kernel, *inlet);
                    self.clearance = Some((*inlet, distance));
                    distance
                }
            };
            if let Some(distance) = distance.filter(|distance| *distance <= inlet.length) {
                if nearby_obstruction(distance, inlet.diameter) {
                    ui.colored_label(
                        Color32::YELLOW,
                        format!("Nearby obstruction: {} ahead", crate::units::mm(distance)),
                    );
                } else {
                    ui.weak(format!("Clear for at least {}", crate::units::mm(inlet.length.min(distance))));
                }
            } else {
                ui.weak(format!("Clear for at least {}", crate::units::mm(inlet.length)));
            }
        }
    }

    /// The traced paths as a saveable sheet: the inlet, then one row per lane.
    pub(crate) fn sheet(&self, verdict: Option<&crate::sim_hub::Verdict>) -> Option<crate::sim_export::Sheet> {
        use crate::sim_export::{num, Sheet};
        let paths = self.trajectories.as_ref()?;
        let inlet = self.inlet.as_ref()?;
        let blocked = paths.lanes.iter().filter(|(_, stop)| *stop < inlet.length - 1e-6).count();
        let shortest = paths.lanes.iter().map(|(_, stop)| *stop).fold(f64::INFINITY, f64::min);
        let rows = paths
            .lanes
            .iter()
            .enumerate()
            .map(|(i, (start, stop))| {
                vec![
                    (i + 1).to_string(),
                    num(start.x, 2),
                    num(start.y, 2),
                    num(start.z, 2),
                    num(*stop, 2),
                    if *stop < inlet.length - 1e-6 { "hits the part" } else { "clear" }.into(),
                ]
            })
            .collect();
        Some(
            Sheet::new("Inlet")
                .input_text("Fluid", match self.fluid {
                    Fluid::Air => "Air",
                    Fluid::Water => "Water",
                })
                .input("Inlet X", inlet.source[0], 2, "mm")
                .input("Inlet Y", inlet.source[1], 2, "mm")
                .input("Inlet Z", inlet.source[2], 2, "mm")
                .input("Yaw", inlet.yaw_deg, 1, "°")
                .input("Pitch", inlet.pitch_deg, 1, "°")
                .input("Speed", inlet.speed, 2, "m/s")
                .input("Inlet diameter", inlet.diameter, 2, "mm")
                .input("Path length", inlet.length, 1, "mm")
                .result("Paths traced", paths.lanes.len() as f64, 0, "")
                .result("Paths that hit the part", blocked as f64, 0, "")
                .result("Shortest clear distance", shortest, 2, "mm")
                .verdict(verdict)
                .points("Incoming paths", &["Path", "Start X (mm)", "Start Y (mm)", "Start Z (mm)", "Travels (mm)", "Result"], rows),
        )
    }

    /// One plain line once the incoming paths have been traced.
    pub fn verdict(&self) -> Option<crate::sim_hub::Verdict> {
        let paths = self.trajectories.as_ref()?;
        Some(crate::sim_hub::Verdict::new(
            crate::sim_hub::Level::Ok,
            format!("OK: traced {} incoming paths", paths.lanes.len()),
        ))
    }

    pub fn is_picking(&self) -> bool {
        self.pick.is_some()
    }

    pub fn cancel_pick(&mut self) {
        self.pick = None;
    }

    pub fn click(&mut self, position: [f32; 2], view: View, display: &Projection, doc: &Document) {
        let Some((pick, inlet)) = self.pick.zip(self.inlet.as_mut()) else {
            return;
        };
        let point = camera::frontmost_face(display, position)
            .map(|(_, depth)| view.unproject(position, depth))
            .or_else(|| {
                let mut origin = [0.; 3];
                let mut normal = [0.; 3];
                let axis = if let Some(plane) = doc.active_workplane() {
                    let axis = plane.axis().perpendicular_axis();
                    origin[axis] = plane.offset();
                    axis
                } else {
                    2
                };
                normal[axis] = 1.;
                view.on_plane(position, origin, normal)
            });
        let Some(point) = point else {
            self.message = Some("Orbit to see the grid, or click a visible surface.");
            return;
        };
        match pick {
            Pick::Source => inlet.source = point,
            Pick::Aim if !inlet.aim_at(point) => {
                self.message = Some("Choose a target away from the inlet.");
                return;
            }
            Pick::Aim => {}
        }
        self.pick = None;
        self.message = None;
        self.visible = true;
    }

    fn active(&self) -> Option<Inlet> {
        self.inlet.filter(|inlet| self.visible && inlet.valid())
    }

    pub fn angles(&self) -> Option<[f64; 2]> {
        self.inlet.map(|inlet| [inlet.yaw_deg, inlet.pitch_deg])
    }

    pub fn animated(&self) -> bool {
        self.active().is_some()
    }

    pub fn fit(&self, view: View) -> View {
        let Some(inlet) = self.active() else {
            return view;
        };
        let source = DVec3::from_array(inlet.source);
        let end = source + inlet.direction() * inlet.length;
        let padding = inlet.diameter * 0.5;
        view.including_bounds(
            (source.min(end) - DVec3::splat(padding)).to_array(),
            (source.max(end) + DVec3::splat(padding)).to_array(),
        )
    }

    pub fn lines(
        &mut self,
        doc: &Document,
        kernel: &dyn Plop,
        view: View,
        time: f64,
    ) -> Vec<Line> {
        let Some(inlet) = self.active() else {
            return Vec::new();
        };
        let bodies = || {
            doc.ids()
                .zip(doc.bodies())
                .filter(|(id, _)| doc.is_body_shown(*id))
        };
        // Speed and fluid colour do not alter geometric intersections.
        let geometry = Inlet { speed: 1., ..inlet };
        if !self.trajectories.as_ref().is_some_and(|cache| {
            cache.inlet == geometry && bodies().eq(cache.scene.iter().map(|(id, body)| (*id, body)))
        }) {
            self.clearance = None;
            let mut lanes: Vec<_> = geometry
                .lanes()
                .into_iter()
                .map(|p| (p, inlet.length))
                .collect();
            let direction = inlet.direction();
            let scene: Vec<_> = bodies().map(|(id, body)| (id, body.clone())).collect();
            for (_, body) in &scene {
                let Ok(mesh) = kernel.mesh(body) else {
                    continue;
                };
                for indices in &mesh.triangles {
                    let triangle = indices.map(|i| DVec3::from_array(mesh.vertices[i]));
                    for (start, stop) in &mut lanes {
                        if let Some(distance) = ray_hit(*start, direction, triangle) {
                            *stop = stop.min(distance);
                        }
                    }
                }
            }
            self.trajectories = Some(Trajectories {
                inlet: geometry,
                scene,
                lanes,
            });
        }
        let direction = inlet.direction();
        let (u, v) = basis(direction);
        let source = DVec3::from_array(inlet.source);
        let tint = match self.fluid {
            Fluid::Air => [0.24, 0.67, 1.],
            Fluid::Water => [0.13, 0.84, 0.8],
        };
        let mut lines = Vec::new();
        let mut push = |a: DVec3, b: DVec3, color, width| {
            lines.push(Line {
                a: view.project(a.to_array()),
                b: view.project(b.to_array()),
                color,
                width,
                bias: 0.00015,
            });
        };
        let ring = |i: usize| {
            let (s, c) = (std::f64::consts::TAU * i as f64 / 36.).sin_cos();
            source + (u * c + v * s) * inlet.diameter * 0.5
        };
        for i in 0..36 {
            push(ring(i), ring(i + 1), tint, 1.6);
        }
        // Use a readable range of playback speeds in the viewport.
        let phase = time * (inlet.speed.ln_1p() * 0.48).clamp(0.12, 3.0);
        for (i, &(start, stop)) in self.trajectories.as_ref().unwrap().lanes.iter().enumerate() {
            push(start, start + direction * stop, tint.map(|c| c * 0.45), 1.);
            for j in 0..4 {
                let end =
                    ((phase + i as f64 * 0.135 + j as f64 * 0.25).rem_euclid(1.)) * inlet.length;
                if end <= stop {
                    push(
                        start + direction * (end - 0.065 * inlet.length).max(0.),
                        start + direction * end,
                        tint,
                        2.,
                    );
                }
            }
        }
        // A visible arrow shows direction even in a still screenshot.
        let end = source + direction * inlet.length.min(inlet.diameter * 0.65);
        let head = inlet.diameter.min(inlet.length) * 0.18;
        push(source, end, tint, 2.);
        push(end, end - direction * head + u * head * 0.6, tint, 2.);
        push(end, end - direction * head - u * head * 0.6, tint, 2.);
        lines
    }
}

fn nearby_obstruction(distance: f64, diameter: f64) -> bool {
    distance.is_finite() && diameter.is_finite() && distance >= 0. && diameter > 0. && distance <= diameter
}

fn centreline_hit(doc: &Document, kernel: &OcctKernel, inlet: Inlet) -> Option<f64> {
    let origin = DVec3::from_array(inlet.source);
    let direction = inlet.direction();
    let mut nearest: Option<f64> = None;
    for (id, body) in doc.ids().zip(doc.bodies()) {
        if !doc.is_body_shown(id) {
            continue;
        }
        let evaluated = kernel.evaluate(body);
        let Ok(solid) = evaluated.as_ref() else { continue };
        let mesh = &solid.mesh.mesh;
        for indices in &mesh.triangles {
            let triangle = indices.map(|i| DVec3::from_array(mesh.vertices[i]));
            if let Some(distance) = ray_hit(origin, direction, triangle) {
                if distance <= inlet.length && nearest.is_none_or(|current| distance < current) {
                    nearest = Some(distance);
                }
            }
        }
    }
    nearest
}

fn default_inlet(doc: &Document, selected: Option<BodyId>) -> Inlet {
    let (low, high) = selected
        .and_then(|id| doc.index_of(id))
        .and_then(|index| doc.bodies().get(index))
        .or_else(|| {
            doc.ids()
                .zip(doc.bodies())
                .find(|(id, _)| doc.is_body_shown(*id))
                .map(|(_, body)| body)
        })
        .map_or(([-10., -5., 0.], [10., 5., 10.]), Body::bounds);
    let span = (high[0] - low[0])
        .max(high[1] - low[1])
        .max(high[2] - low[2]);
    Inlet {
        source: [
            (low[0] + high[0]) * 0.5,
            low[1] - span * 0.6,
            (low[2] + high[2]) * 0.5,
        ],
        yaw_deg: 90.,
        pitch_deg: 0.,
        speed: 2.,
        diameter: span * 0.55,
        length: span * 1.25,
    }
}

#[cfg(test)]
mod tests {
    use cad_occt::OcctKernel;
    use super::*;

    #[test]
    fn target_sets_angles_and_distance() {
        let mut inlet = default_inlet(&Document::default(), None);
        inlet.source = [2., 3., -1.];
        assert!(!inlet.aim_at(inlet.source));
        let target = [-1., 5., 8.];
        assert!(inlet.aim_at(target));
        assert!(
            (DVec3::from_array(inlet.source) + inlet.direction() * inlet.length)
                .abs_diff_eq(DVec3::from_array(target), 1e-10)
        );
    }

    #[test]
    fn preview_stops_at_first_visible_solid_and_reuses_intersections() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [10.; 3]).unwrap());
        doc.add(Body::new([0., -3., 0.], [10., 2., 10.]).unwrap());
        let kernel = OcctKernel::default();
        let mut inlet = default_inlet(&doc, None);
        inlet.source = [5., -10., 5.];
        let mut preview = Preview {
            inlet: Some(inlet),
            visible: true,
            ..Preview::default()
        };
        let view = View::new(doc.bodies(), &camera::Camera::default(), 1.5);
        assert!(!preview.lines(&doc, &kernel, view, 0.).is_empty());
        assert!((preview.trajectories.as_ref().unwrap().lanes[0].1 - 7.).abs() < 1e-9);
        preview.inlet.as_mut().unwrap().speed = 12.;
        preview.lines(&doc, &kernel, view, 1.);
        assert!((preview.trajectories.as_ref().unwrap().lanes[0].1 - 7.).abs() < 1e-9);
        doc.delete(doc.id_at(1).unwrap());
        preview.lines(&doc, &kernel, view, 2.);
        assert!((preview.trajectories.as_ref().unwrap().lanes[0].1 - 10.).abs() < 1e-9);
    }

    #[test]
    fn inlet_clearance_flags_nearby_wall_and_leaves_open_path_clear() {
        let kernel = OcctKernel::default();
        let mut inlet = Inlet {
            source: [5., 0., 5.],
            yaw_deg: 90.,
            pitch_deg: 0.,
            speed: 1.,
            diameter: 4.,
            length: 30.,
        };
        let mut wall = Document::default();
        wall.add(Body::new([0., 2., 0.], [10., 3., 10.]).unwrap());
        let distance = centreline_hit(&wall, &kernel, inlet).unwrap();
        assert!((distance - 2.).abs() < 1e-6);
        assert!(nearby_obstruction(distance, inlet.diameter));

        inlet.source = [5., -20., 5.];
        let mut open = Document::default();
        open.add(Body::new([0., 0., 0.], [10., 10., 10.]).unwrap());
        let distance = centreline_hit(&open, &kernel, inlet).unwrap();
        assert!(!nearby_obstruction(distance, inlet.diameter));

        let empty = Document::default();
        assert_eq!(centreline_hit(&empty, &kernel, inlet), None);
    }

    #[test]
    fn clearance_threshold_rejects_invalid_values_and_includes_boundary() {
        assert!(nearby_obstruction(4., 4.));
        assert!(!nearby_obstruction(4.01, 4.));
        assert!(!nearby_obstruction(-1., 4.));
        assert!(!nearby_obstruction(f64::NAN, 4.));
        assert!(!nearby_obstruction(1., 0.));
    }
}
