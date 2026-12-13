use crate::{camera::View, modeling::Snap};
use cad_model::{
    closed_loops, sweep_start, Body, Curve, Document, Point, Profile, ProfileSolid, SketchId,
};
use cad_occt::OcctKernel;
use glam::DVec3;

/// Format a face normal as a normalized, readable X/Y/Z direction.
/// Zero-length and non-finite vectors have no direction.
pub fn format_face_normal(normal: [f64; 3]) -> Option<String> {
    let normal = DVec3::from_array(normal).try_normalize()?;
    normal.is_finite().then(|| {
        format!("X {:+.3} · Y {:+.3} · Z {:+.3}", normal.x, normal.y, normal.z)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Revolve,
    Loft,
    Sweep,
    Pipe,
    DripLip,
}

impl ShapeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Revolve => "Revolve",
            Self::Loft => "Loft",
            Self::Sweep => "Sweep",
            Self::Pipe => "Pipe",
            Self::DripLip => "Drip lip",
        }
    }
}

pub struct ShapeTool {
    kind: ShapeKind,
    sections: Vec<Profile>,
    axis: [Option<Point>; 2],
    angle: f64,
    section_index: usize,
    path: Option<SketchId>,
    reverse: bool,
    diameter: f64,
    wall: f64,
    lip_length: f64,
    lip_projection: f64,
    lip_drop: f64,
    lip_thickness: f64,
    lip_origin: Point,
}

impl ShapeTool {
    pub fn new(kind: ShapeKind) -> Self {
        Self {
            kind,
            sections: Vec::new(),
            axis: [None; 2],
            angle: 360.,
            section_index: 0,
            path: None,
            reverse: false,
            diameter: 8.,
            wall: 1.,
            lip_length: 40.,
            lip_projection: 8.,
            lip_drop: 5.,
            lip_thickness: 1.,
            lip_origin: [0.; 3],
        }
    }

    pub fn kind(&self) -> ShapeKind {
        self.kind
    }

    pub fn hint(&self) -> &'static str {
        match self.kind {
            ShapeKind::Revolve if self.sections.is_empty() => "Revolve · Pick a closed sketch",
            ShapeKind::Revolve if self.axis[0].is_none() => "Revolve · Pick the first axis point",
            ShapeKind::Revolve if self.axis[1].is_none() => "Revolve · Pick the second axis point",
            ShapeKind::Revolve => "Revolve · Set the angle and apply",
            ShapeKind::Loft => "Loft · Pick closed sketches in order, then apply",
            ShapeKind::Sweep => "Sweep · Pick a closed profile and an open sketch path",
            ShapeKind::Pipe => "Pipe · Choose an open sketch path and set the outside diameter",
            ShapeKind::DripLip => "Drip lip · Set the edge location and profile dimensions",
        }
    }

    fn take_section(&mut self, profile: Profile) {
        if !self.sections.contains(&profile) {
            if self.kind != ShapeKind::Loft {
                self.sections.clear();
                self.axis = [None; 2];
            }
            self.sections.push(profile);
        }
    }

    pub fn press(&mut self, pos: [f32; 2], view: View, doc: &Document, snap: Snap) {
        if matches!(self.kind, ShapeKind::Pipe | ShapeKind::DripLip) {
            return;
        }
        if self.kind == ShapeKind::Revolve {
            if let Some(section) = self.sections.first() {
                if let Some(next) = self.axis.iter_mut().find(|point| point.is_none()) {
                    if let Some(mut point) =
                        view.on_plane(pos, section.outline()[0], section.normal)
                    {
                        point = point.map(|v| snap.apply(v));
                        // Rounding world coordinates may move an axis point off a tilted plane.
                        let offset = section.plane_distance(point);
                        for (value, normal) in point.iter_mut().zip(section.normal) {
                            *value -= offset * normal;
                        }
                        *next = Some(point);
                    }
                }
                return;
            }
        }
        let picked = closed_loops(&doc.visible_curves())
            .into_iter()
            .filter(|p| !self.sections.contains(p))
            .filter(|profile| {
                view.on_plane(pos, profile.outline()[0], profile.normal)
                    .is_some_and(|hit| profile.contains(hit))
            })
            .min_by(|a, b| a.area().total_cmp(&b.area()));
        if let Some(profile) = picked {
            self.take_section(profile);
        }
    }

    fn path(&self, doc: &Document) -> Option<Vec<Curve>> {
        let id = self.path?;
        if !doc.is_sketch_shown(id) || doc.is_sketch_locked(id) {
            return None;
        }
        let (_, members) = doc
            .sketches()
            .into_iter()
            .find(|(sketch, _)| *sketch == id)?;
        let mut path: Vec<_> = members.into_iter().map(|i| doc.curves()[i]).collect();
        if self.reverse {
            path = path.into_iter().rev().map(|c| c.reversed()).collect();
        }
        Some(path)
    }

    pub fn candidate(&self, doc: &Document) -> Option<Result<Body, String>> {
        let recipe = match self.kind {
            ShapeKind::Revolve => ProfileSolid::Revolve {
                profile: self.sections.first()?.clone(),
                axis_start: self.axis[0]?,
                axis_end: self.axis[1]?,
                degrees: self.angle,
            },
            ShapeKind::Loft if self.sections.len() >= 2 => ProfileSolid::Loft {
                sections: self.sections.clone(),
            },
            ShapeKind::Loft => return None,
            ShapeKind::Sweep => ProfileSolid::Sweep {
                profile: self.sections.first()?.clone(),
                path: self.path(doc)?,
            },
            ShapeKind::Pipe => {
                return Some(pipe_path(self.path(doc)?, self.diameter).and_then(|path| {
                    Body::round_sweep(path, self.diameter, self.wall).map_err(str::to_owned)
                }))
            }
            ShapeKind::DripLip => {
                return Some(drip_lip(
                    self.lip_origin,
                    self.lip_length,
                    self.lip_projection,
                    self.lip_drop,
                    self.lip_thickness,
                ))
            }
        };
        Some(Body::from_profile_solid(recipe).map_err(str::to_owned))
    }

    /// Show the section picker and exact controls. The caller commits the returned body.
    pub fn controls(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        kernel: &OcctKernel,
    ) -> (Option<Body>, Option<String>) {
        ui.strong(self.kind.label());
        ui.label(self.hint());
        let profiles = closed_loops(&doc.visible_curves());
        if !matches!(self.kind, ShapeKind::Pipe | ShapeKind::DripLip) && !profiles.is_empty() {
            self.section_index = self.section_index.min(profiles.len() - 1);
            egui::ComboBox::from_id_source("profile-solid-section")
                .selected_text(format!("Profile {}", self.section_index + 1))
                .show_ui(ui, |ui| {
                    for (i, profile) in profiles.iter().enumerate() {
                        let origin = profile.outline()[0];
                        ui.selectable_value(
                            &mut self.section_index,
                            i,
                            format!(
                                "{} · ({:.1}, {:.1}, {:.1})",
                                i + 1,
                                origin[0],
                                origin[1],
                                origin[2]
                            ),
                        );
                    }
                });
            if ui
                .button(if self.kind == ShapeKind::Loft {
                    "Add section"
                } else {
                    "Use profile"
                })
                .clicked()
            {
                self.take_section(profiles[self.section_index].clone());
            }
        }
        match self.kind {
            ShapeKind::Revolve => {
                if let Some(profile) = self.sections.first() {
                    if ui.button("Enter exact axis points").clicked() {
                        let origin = profile.outline()[0];
                        let tangent = cad_model::perpendicular(profile.normal);
                        self.axis = [
                            Some(origin),
                            Some(std::array::from_fn(|i| origin[i] + 10. * tangent[i])),
                        ];
                    }
                }
                for (i, point) in self.axis.iter_mut().enumerate() {
                    if let Some(point) = point {
                        ui.label(format!("Axis point {}", i + 1));
                        for (axis, value) in ["X", "Y", "Z"].into_iter().zip(point) {
                            ui.horizontal(|ui| {
                                ui.label(axis);
                                ui.add(egui::DragValue::new(value).speed(0.1).suffix(" mm"));
                            });
                        }
                    }
                }
                ui.horizontal(|ui| {
                    ui.label("Angle");
                    ui.add(egui::DragValue::new(&mut self.angle).speed(1.).suffix("°"));
                });
            }
            ShapeKind::Sweep | ShapeKind::Pipe => {
                let paths: Vec<_> = doc
                    .sketches()
                    .into_iter()
                    .filter(|(id, _)| doc.is_sketch_shown(*id) && !doc.is_sketch_locked(*id))
                    .filter(|(_, members)| {
                        let path: Vec<_> = members.iter().map(|&i| doc.curves()[i]).collect();
                        if self.kind == ShapeKind::Pipe {
                            let start = path.first().and_then(Curve::ends).map(|(a, _)| a);
                            let end = path.last().and_then(Curve::ends).map(|(_, b)| b);
                            start.zip(end).is_some_and(|(a, b)| {
                                DVec3::from_array(a).distance_squared(DVec3::from_array(b)) > 1e-12
                            })
                        } else {
                            sweep_start(&path).is_ok()
                        }
                    })
                    .map(|(id, _)| (id, doc.sketch_info(id).name))
                    .collect();
                if self.kind == ShapeKind::Pipe
                    && paths.len() == 1
                    && !paths.iter().any(|(id, _)| Some(*id) == self.path)
                {
                    self.path = Some(paths[0].0);
                }
                if paths.is_empty() {
                    ui.label("Finish an open sketch line or arc to use as a path.");
                } else {
                    let label = paths
                        .iter()
                        .find(|(id, _)| Some(*id) == self.path)
                        .map_or("Choose a path", |(_, name)| name.as_str());
                    egui::ComboBox::from_id_source("profile-solid-path")
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            for (id, name) in &paths {
                                ui.selectable_value(&mut self.path, Some(*id), name);
                            }
                        });
                    ui.checkbox(&mut self.reverse, "Reverse path");
                }
                if self.kind == ShapeKind::Pipe {
                    ui.weak("Straight sketch segments become rounded elbows where they fit.");
                    for (name, value) in [
                        ("Outside diameter", &mut self.diameter),
                        ("Wall (0 = solid)", &mut self.wall),
                    ] {
                        ui.label(name);
                        ui.add(egui::DragValue::new(value).speed(0.1).suffix(" mm"));
                    }
                }
            }
            ShapeKind::Loft => {
                ui.label(format!("{} sections", self.sections.len()));
                if !self.sections.is_empty() && ui.button("Remove last section").clicked() {
                    self.sections.pop();
                }
            }
            ShapeKind::DripLip => {
                for (name, value) in [
                    ("Length", &mut self.lip_length),
                    ("Projection", &mut self.lip_projection),
                    ("Downturn", &mut self.lip_drop),
                    ("Thickness", &mut self.lip_thickness),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(name);
                        ui.add(egui::DragValue::new(value).speed(0.1).suffix(" mm"));
                    });
                }
                for (axis, value) in ["X", "Y", "Z"].into_iter().zip(&mut self.lip_origin) {
                    ui.horizontal(|ui| {
                        ui.label(format!("Edge {axis}"));
                        ui.add(egui::DragValue::new(value).speed(0.1).suffix(" mm"));
                    });
                }
                ui.weak("Geometry preview only. Fit and water performance depend on your design and print.");
            }
        }
        let Some(result) = self.candidate(doc) else {
            return (None, None);
        };
        match result.and_then(|body| {
            let result = kernel.evaluate(&body);
            let solid = result.as_ref().as_ref().map_err(Clone::clone)?;
            Ok((body, solid.facts.volume))
        }) {
            Ok((body, volume)) => {
                ui.label(format!("Preview {volume:.3} mm³"));
                let button = ui.button("Apply");
                let apply = button.clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter));
                (apply.then_some(body), None)
            }
            Err(error) => {
                ui.colored_label(egui::Color32::LIGHT_RED, &error);
                (None, Some(error))
            }
        }
    }

    pub fn overlay(
        &self,
        doc: &Document,
        painter: &egui::Painter,
        screen: &impl Fn(Point) -> egui::Pos2,
    ) {
        let stroke = egui::Stroke::new(2., egui::Color32::from_rgb(255, 203, 100));
        for section in &self.sections {
            let mut points: Vec<_> = section.outline().into_iter().map(screen).collect();
            points.push(points[0]);
            painter.add(egui::Shape::line(points, stroke));
        }
        if let Some(mut path) = self.path(doc) {
            if self.kind == ShapeKind::Pipe {
                if let Ok(rounded) = pipe_path(path.clone(), self.diameter) {
                    path = rounded;
                }
            }
            for curve in path {
                painter.add(egui::Shape::line(
                    curve.samples().into_iter().map(screen).collect(),
                    stroke,
                ));
            }
        }
        for point in self.axis.into_iter().flatten() {
            painter.circle_filled(screen(point), 4., stroke.color);
        }
        if let [Some(a), Some(b)] = self.axis {
            painter.line_segment([screen(a), screen(b)], stroke);
        }
    }
}

/// Build a constant-thickness L section, extruded along Y from the chosen edge point.
pub(crate) fn drip_lip(origin: Point, length: f64, projection: f64, drop: f64, thickness: f64) -> Result<Body, String> {
    if !origin.into_iter().all(f64::is_finite)
        || !length.is_finite()
        || length <= 0.
        || !projection.is_finite()
        || projection <= 0.
        || !drop.is_finite()
        || drop <= 0.
        || !thickness.is_finite()
        || thickness <= 0.
        || thickness >= projection.min(drop)
    {
        return Err(
            "Use finite positive dimensions; thickness must be smaller than projection and downturn."
                .into(),
        );
    }
    let [x, y, z] = origin;
    let points = [
        [x, y, z],
        [x + projection, y, z],
        [x + projection, y, z - drop],
        [x + projection - thickness, y, z - drop],
        [x + projection - thickness, y, z - thickness],
        [x, y, z - thickness],
        [x, y, z],
    ];
    let curves = points
        .windows(2)
        .map(|p| Curve::Line { a: p[0], b: p[1] })
        .collect();
    let profile = Profile { curves, normal: [0., 1., 0.] };
    Body::extrude_profile(profile, length).map_err(str::to_owned)
}

/// Round an ordered polyline without changing its sketch. The centreline bend
/// radius is one outside diameter, larger than the pipe's outside radius.
fn pipe_path(path: Vec<Curve>, diameter: f64) -> Result<Vec<Curve>, String> {
    let original_error = match sweep_start(&path) {
        Ok(_) => return Ok(path),
        Err(e) => e,
    };
    if !diameter.is_finite() || diameter <= 0. {
        return Err("Enter a positive outside diameter.".into());
    }
    let lines: Vec<_> = path
        .iter()
        .map(|curve| match *curve {
            Curve::Line { a, b } => Some((DVec3::from_array(a), DVec3::from_array(b))),
            _ => None,
        })
        .collect::<Option<_>>()
        .ok_or(original_error)?;
    if lines.len() < 2 {
        return Err(original_error.into());
    }
    if (lines[0].0 - lines.last().unwrap().1).length_squared() <= 1e-12 {
        return Err("Pipe needs an open path. Leave its two ends apart.".into());
    }
    let mut bends = vec![None; lines.len() - 1];
    for (i, pair) in lines.windows(2).enumerate() {
        let [(a, corner), (next, b)] = pair else {
            unreachable!()
        };
        if (*corner - *next).length_squared() > 1e-12 {
            return Err(format!("The path has a gap after segment {}.", i + 1));
        }
        let Some(incoming) = (*corner - *a).try_normalize() else {
            return Err(format!("Segment {} has no usable length.", i + 1));
        };
        let Some(outgoing) = (*b - *next).try_normalize() else {
            return Err(format!("Segment {} has no usable length.", i + 2));
        };
        let cos = incoming.dot(outgoing).clamp(-1., 1.);
        if cos >= 1. - 1e-8 {
            continue;
        }
        if cos <= -1. + 1e-8 {
            return Err(format!("Corner {} doubles back. Change the turn.", i + 1));
        }
        let normal = incoming.cross(outgoing).normalize();
        let trim = diameter * ((1. - cos) / (1. + cos)).sqrt();
        let start = *corner - trim * incoming;
        let end = *corner + trim * outgoing;
        let centre = start + normal.cross(incoming) * diameter;
        bends[i] = Some((
            trim,
            Curve::Arc {
                centre: centre.to_array(),
                normal: normal.to_array(),
                start: start.to_array(),
                end: end.to_array(),
            },
        ));
    }

    let mut result = Vec::with_capacity(lines.len() + bends.len());
    for (i, &(a, b)) in lines.iter().enumerate() {
        let left = i.checked_sub(1).and_then(|j| bends[j]);
        let right = bends.get(i).copied().flatten();
        let trim = left.map_or(0., |(d, _)| d) + right.map_or(0., |(d, _)| d);
        if !trim.is_finite() || (b - a).length() <= trim + 1e-6 {
            let position = match (left, right) {
                (Some(_), Some(_)) => format!("between corners {} and {}", i, i + 1),
                (Some(_), None) => format!("after corner {i}"),
                (None, Some(_)) => format!("before corner {}", i + 1),
                (None, None) => format!("at segment {}", i + 1),
            };
            return Err(format!(
                "Not enough straight length {position}. Use a smaller pipe or move the corner."
            ));
        }
        let a = left
            .and_then(|(_, arc)| arc.ends())
            .map_or(a.to_array(), |(_, p)| p);
        let b = right
            .and_then(|(_, arc)| arc.ends())
            .map_or(b.to_array(), |(p, _)| p);
        result.push(Curve::Line { a, b });
        if let Some((_, arc)) = right {
            result.push(arc);
        }
    }
    sweep_start(&result).map_err(str::to_owned)?;
    Ok(result)
}

#[cfg(test)]
mod pipe_tests {
    use super::*;

    fn path(points: &[Point]) -> Vec<Curve> {
        points
            .windows(2)
            .map(|p| Curve::Line { a: p[0], b: p[1] })
            .collect()
    }

    #[test]
    fn benchbrick_corner_sketch_builds_a_hollow_pipe_in_both_engines() {
        let points = [[80., 80., 226.], [80., 160., 226.], [160., 160., 226.]];
        let mut doc = Document::default();
        let input = path(&points);
        assert!(sweep_start(&input).is_err());
        doc.sketch(input.clone()).unwrap();
        let mut tool = ShapeTool::new(ShapeKind::Pipe);
        tool.path = Some(doc.sketches()[0].0);
        tool.diameter = 13.3;
        tool.wall = 1.;
        let curves = pipe_path(input.clone(), tool.diameter).unwrap();
        assert_eq!(curves.len(), 3);
        assert!(matches!(curves[1], Curve::Arc { .. }));
        let body = tool.candidate(&doc).unwrap().unwrap();
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = OcctKernel::with_engine(engine);
            let solid = kernel.evaluate(&body);
            let facts = &solid.as_ref().as_ref().unwrap().facts;
            let radius = tool.diameter / 2.;
            let area = std::f64::consts::PI * (radius * radius - (radius - tool.wall).powi(2));
            let length = 160. - 2. * tool.diameter + std::f64::consts::FRAC_PI_2 * tool.diameter;
            assert!(
                (facts.volume - area * length).abs() < 0.02,
                "{:?} {}",
                engine,
                facts.volume
            );
            assert!(cad_plop::Plop::mesh(&kernel, &body).is_ok());
        }
        assert_eq!(
            doc.curves(),
            input.as_slice(),
            "the sketch remains unchanged"
        );
    }

    #[test]
    fn pipe_rejects_overlapping_bend_allowance_and_doubling_back() {
        let short = path(&[[0., 0., 0.], [20., 0., 0.], [20., 6., 0.], [40., 6., 0.]]);
        assert!(pipe_path(short, 4.)
            .unwrap_err()
            .contains("between corners 1 and 2"));
        let back = path(&[[0., 0., 0.], [20., 0., 0.], [10., 0., 0.]]);
        assert!(pipe_path(back, 4.)
            .unwrap_err()
            .contains("Corner 1 doubles back"));
    }

    #[test]
    fn pipe_preserves_a_straight_path_and_rejects_a_gap() {
        let straight = path(&[[0., 0., 0.], [20., 0., 0.]]);
        assert_eq!(pipe_path(straight.clone(), 4.).unwrap(), straight);
        let mut broken = straight;
        broken.push(Curve::Line {
            a: [22., 0., 0.],
            b: [30., 0., 0.],
        });
        assert!(pipe_path(broken, 4.)
            .unwrap_err()
            .contains("gap after segment 1"));
    }
}

#[cfg(test)]
mod face_normal_tests {
    use super::format_face_normal;

    #[test]
    fn formats_axis_aligned_face_normal() {
        assert_eq!(format_face_normal([0., 0., 1.]).as_deref(), Some("X +0.000 · Y +0.000 · Z +1.000"));
    }

    #[test]
    fn normalizes_and_formats_an_angled_face_normal() {
        assert_eq!(format_face_normal([1., 1., 0.]).as_deref(), Some("X +0.707 · Y +0.707 · Z +0.000"));
    }

    #[test]
    fn zero_length_normal_has_no_direction() {
        assert_eq!(format_face_normal([0., 0., 0.]), None);
    }
}
