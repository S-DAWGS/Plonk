use crate::engine_setting::Kernel;
use cad_plop::Plop;
use crate::{camera::View, modeling::Snap};
use cad_model::{
    closed_loops, sweep_start, Body, BooleanOp, Curve, Document, Feature, Point, Profile, ProfileSolid, SketchId,
};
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
    /// Optional radius of bends added to sharp polyline corners. None
    /// preserves the automatic radius of one outside diameter.
    bend_radius: Option<f64>,
    direct_pipe: bool,
    direct_points: [Option<Point>; 2],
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
            bend_radius: None,
            direct_pipe: false,
            direct_points: [None; 2],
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
            ShapeKind::Pipe if self.direct_pipe && self.direct_points[0].is_none() => "Pipe · Pick the start point",
            ShapeKind::Pipe if self.direct_pipe && self.direct_points[1].is_none() => "Pipe · Pick the end point",
            ShapeKind::Pipe if self.direct_pipe => "Pipe · Set the diameter and apply",
            ShapeKind::Pipe => "Pipe · Click an open sketch path and set the outside diameter",
            ShapeKind::DripLip => "Drip lip · Set the edge location and profile dimensions",
        }
    }

    pub(crate) fn direct_pipe_active(&self) -> bool {
        self.kind == ShapeKind::Pipe && self.direct_pipe
    }

    /// Direct points are fixed world coordinates picked by the actual
    /// visible-point resolver; no sketch or source body is created/edited.
    pub(crate) fn select_direct_pipe_point(&mut self, point: Point) -> Result<(), String> {
        if !self.direct_pipe_active() || !point.iter().all(|v| v.is_finite()) {
            return Err("Pick a usable point for the direct pipe.".into());
        }
        match self.direct_points {
            [None, _] => self.direct_points = [Some(point), None],
            [Some(first), None] => {
                if DVec3::from_array(first).distance_squared(DVec3::from_array(point)) < 1e-18 {
                    return Err("Choose a different end point.".into());
                }
                self.direct_points[1] = Some(point);
            }
            [Some(_), Some(_)] => return Err("Both pipe points are set. Apply or clear points.".into()),
        }
        Ok(())
    }

    fn active_bend_radius(&self) -> Option<f64> {
        if self.direct_pipe_active() { None } else { self.bend_radius }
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

    /// Use the sketch containing the curve clicked in the viewport. The
    /// dropdown below uses the same open-path eligibility check.
    pub(crate) fn select_pipe_path(&mut self, doc: &Document, index: usize) -> Result<(), String> {
        let id = doc.curve_sketch(index).ok_or("Choose a sketch path.")?;
        let path = self.sketch_path(doc, id).ok_or("Choose a visible, unlocked sketch path.")?;
        if self.kind != ShapeKind::Pipe || !open_pipe_path(&path) {
            return Err("Pipe needs one continuous open sketch. Choose an open line or chain.".into());
        }
        self.path = Some(id);
        Ok(())
    }

    fn sketch_path(&self, doc: &Document, id: SketchId) -> Option<Vec<Curve>> {
        if !doc.is_sketch_shown(id) || doc.is_sketch_locked(id) {
            return None;
        }
        let (_, members) = doc
            .sketches()
            .into_iter()
            .find(|(sketch, _)| *sketch == id)?;
        Some(members.into_iter().map(|i| doc.curves()[i]).collect())
    }

    fn path(&self, doc: &Document) -> Option<Vec<Curve>> {
        if self.direct_pipe_active() {
            let [Some(a), Some(b)] = self.direct_points else { return None; };
            return Some(vec![Curve::Line { a, b }]);
        }
        let mut path = self.sketch_path(doc, self.path?)?;
        if self.kind == ShapeKind::Pipe && !open_pipe_path(&path) {
            return None;
        }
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
                return Some(pipe_path(self.path(doc)?, self.diameter, self.active_bend_radius()).and_then(|path| {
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

    /// Direct preview and Apply both require the actual closed mesh;
    /// ordinary sketch tools retain their existing kernel checks.
    pub(crate) fn checked_candidate(&self, doc: &Document, kernel: &Kernel) -> Option<Result<Body, String>> {
        self.candidate(doc).map(|result| result.and_then(|body| {
            if self.direct_pipe_active() {
                let evaluated = kernel.evaluate(&body);
                let actual = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
                if !actual.facts.valid || !actual.mesh.manifold || !actual.facts.volume.is_finite() || actual.facts.volume <= 0. {
                    return Err("Direct pipe could not form a valid closed solid.".into());
                }
            }
            Ok(body)
        }))
    }

    /// Show the section picker and exact controls. The caller commits the returned body.
    pub fn controls(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        kernel: &crate::engine_setting::Kernel,
    ) -> (Option<Body>, Option<String>) {
        ui.strong(self.kind.label());
        ui.label(self.hint());
        let profiles = if matches!(self.kind, ShapeKind::Pipe | ShapeKind::DripLip) { Vec::new() } else { closed_loops(&doc.visible_curves()) };
        if !profiles.is_empty() {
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
                if self.kind == ShapeKind::Pipe
                    && ui.checkbox(&mut self.direct_pipe, "Direct straight pipe (two points)").changed()
                {
                    self.direct_points = [None; 2];
                }
                if self.direct_pipe_active() {
                    ui.weak("Pick visible snap points, flat faces or the Z=0 ground. Creates a separate straight solid without a sketch.");
                    for (label, point) in ["Start", "End"].into_iter().zip(self.direct_points) {
                        if let Some([x, y, z]) = point {
                            ui.label(format!("{label}: {x:.3}, {y:.3}, {z:.3} mm"));
                        }
                    }
                    if let [Some(a), Some(b)] = self.direct_points {
                        ui.label(format!("Point spacing: {:.3} mm", DVec3::from_array(a).distance(DVec3::from_array(b))));
                    }
                    if self.direct_points[0].is_some() && ui.small_button("Clear pipe points").clicked() {
                        self.direct_points = [None; 2];
                    }
                } else {
                    let paths: Vec<_> = doc
                        .sketches()
                        .into_iter()
                        .filter(|(id, _)| doc.is_sketch_shown(*id) && !doc.is_sketch_locked(*id))
                        .filter(|(_, members)| {
                            let path: Vec<_> = members.iter().map(|&i| doc.curves()[i]).collect();
                            if self.kind == ShapeKind::Pipe {
                                open_pipe_path(&path)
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
                        ui.label("Finish one continuous open sketch line or arc to use as a path.");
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
                }
                if self.kind == ShapeKind::Pipe {
                    if !self.direct_pipe_active() {
                        ui.weak("Straight sketch segments become rounded elbows where they fit.");
                    }
                    for (name, value) in [
                        ("Outside diameter", &mut self.diameter),
                        ("Wall (0 = solid)", &mut self.wall),
                    ] {
                        ui.label(name);
                        ui.add(egui::DragValue::new(value).speed(0.1).suffix(" mm"));
                    }
                    if !self.direct_pipe_active() {
                        let mut custom = self.bend_radius.is_some();
                        if ui.checkbox(&mut custom, "Custom elbow radius").changed() {
                            self.bend_radius = custom.then_some(self.diameter);
                        }
                        if let Some(radius) = &mut self.bend_radius {
                            ui.label("Centreline bend radius");
                            ui.add(egui::DragValue::new(radius).speed(0.1).fixed_decimals(2).suffix(" mm"));
                            ui.weak("Must be larger than half the outside diameter. Existing smooth sketch arcs are kept.");
                        } else {
                            ui.weak(format!("Automatic centreline bend radius: {:.2} mm (one outside diameter).", self.diameter));
                        }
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
        let Some(result) = self.checked_candidate(doc, kernel) else {
            return (None, None);
        };
        match result.and_then(|body| {
            let facts = kernel.facts(&body)?;
            let closed = facts.valid && facts.manifold
                && facts.volume.is_finite() && facts.volume > 0.;
            Ok((body, facts.volume, closed))
        }) {
            Ok((body, volume, closed)) => {
                if self.kind == ShapeKind::Pipe {
                    if let Some(lines) = closed.then(|| pipe_sizing(&body, self.diameter, self.wall, volume)).flatten() {
                        ui.separator();
                        ui.strong("Pipe sizing");
                        draw_pipe_sizing(ui, &lines);
                    } else {
                        ui.weak("Sizing unavailable without a valid closed solid.");
                    }
                } else {
                    ui.label(format!("Preview {volume:.3} mm³"));
                }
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
        direct_hover: Option<(Point, Option<crate::snapping::SnapKind>)>,
    ) {
        let stroke = egui::Stroke::new(2., egui::Color32::from_rgb(255, 203, 100));
        if self.direct_pipe_active() {
            for point in self.direct_points.into_iter().flatten() {
                painter.circle_filled(screen(point), 4., stroke.color);
            }
            if let Some((point, kind)) = direct_hover {
                let at = screen(point);
                painter.circle_stroke(at, 6., stroke);
                if let Some(kind) = kind {
                    painter.text(at + egui::vec2(9., -9.), egui::Align2::LEFT_BOTTOM,
                        kind.label(), egui::FontId::proportional(11.), stroke.color);
                }
                if let [Some(start), None] = self.direct_points {
                    painter.line_segment([screen(start), at], stroke);
                }
            }
        }
        for section in &self.sections {
            let mut points: Vec<_> = section.outline().into_iter().map(screen).collect();
            points.push(points[0]);
            painter.add(egui::Shape::line(points, stroke));
        }
        if let Some(mut path) = self.path(doc) {
            if self.kind == ShapeKind::Pipe {
                if let Ok(rounded) = pipe_path(path.clone(), self.diameter, self.active_bend_radius()) {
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

/// Use the actual rounded sweep recipe, not its original sharp sketch or the
/// tessellation. Exact spline length is deliberately not inferred from drawing samples.
fn exact_pipe_length(path: &[Curve]) -> Option<f64> {
    path.iter().try_fold(0., |sum, curve| {
        let length = match curve {
            Curve::Line { a, b } => DVec3::from_array(*a).distance(DVec3::from_array(*b)),
            Curve::Arc { .. } => curve.radius()? * curve.sweep()?,
            Curve::Circle { .. } | Curve::Bezier { .. } => return None,
        };
        let total = sum + length;
        (length.is_finite() && length > 0. && total.is_finite()).then_some(total)
    }).filter(|length| *length > 0.)
}

/// Called only for a checked round sweep candidate, before any later edits.
fn pipe_sizing(body: &Body, diameter: f64, wall: f64, volume: f64) -> Option<Vec<String>> {
    let ProfileSolid::Sweep { path, .. } = body.profile_solid()? else { return None; };
    let length = exact_pipe_length(path).map_or_else(
        || "Centreline length: exact length unavailable for this path".to_owned(),
        |length| format!("Centreline length: {length:.3} mm"),
    );
    Some(vec![
        length,
        format!("Outside diameter: {diameter:.3} mm"),
        if wall > 0. {
            format!("Inside diameter: {:.3} mm", diameter - 2. * wall)
        } else {
            "Inside diameter: none (solid)".into()
        },
        if wall > 0. { format!("Wall: {wall:.3} mm") } else { "Wall: solid mode".into() },
        format!("Solid volume: {volume:.3} mm³"),
        "Modelled route only; add connector and cut allowance separately.".into(),
    ])
}

/// Recognize the actual round sweep section, not its bounding box. A round
/// section must be centred exactly at the route start and perpendicular to
/// its tangent. Allow only numerical angular roundoff after rigid motion.
fn round_route(body: &Body) -> Option<(&[Curve], f64)> {
    let ProfileSolid::Sweep { profile, path } = body.profile_solid()? else { return None; };
    let [Curve::Circle { centre, normal, radius }] = profile.curves.as_slice() else { return None; };
    let (start, tangent) = sweep_start(path).ok()?;
    let tangent = DVec3::from_array(tangent);
    let normal = DVec3::from_array(*normal);
    let profile_normal = DVec3::from_array(profile.normal);
    if *centre != start || !radius.is_finite() || *radius <= 0.
        || !normal.is_finite() || !profile_normal.is_finite() || !tangent.is_finite()
        || (normal.length() - 1.).abs() > 1e-9 || (profile_normal.length() - 1.).abs() > 1e-9
        || normal.dot(tangent).abs() < 1. - 1e-9
        || profile_normal.dot(tangent).abs() < 1. - 1e-9
    {
        return None;
    }
    Some((path, *radius))
}

/// Only report a committed, identifiable round route: a plain sweep or the
/// exact smaller concentric sweep subtracted by the Pipe tool. Later features
/// or ambiguous Boolean recipes are deliberately not interpreted as pipes.
pub(crate) fn committed_pipe_sizing(body: &Body, solid: &crate::engine_setting::Evaluated) -> Option<Vec<String>> {
    if !solid.facts.valid || solid.facts.solids != 1 || !solid.mesh.manifold
        || !solid.facts.volume.is_finite() || solid.facts.volume <= 0.
    {
        return None;
    }
    let (path, radius) = round_route(body)?;
    let wall = match body.features() {
        [] => 0.,
        [Feature::Boolean { op: BooleanOp::Subtract, body: inner }] if inner.features().is_empty() => {
            let (inner_path, inner_radius) = round_route(inner)?;
            if inner_path != path || inner_radius >= radius { return None; }
            radius - inner_radius
        }
        _ => return None,
    };
    let diameter = radius * 2.;
    if !diameter.is_finite() || !wall.is_finite() { return None; }
    pipe_sizing(body, diameter, wall, solid.facts.volume)
}

pub(crate) fn draw_pipe_sizing(ui: &mut egui::Ui, lines: &[String]) {
    if let Some((note, fields)) = lines.split_last() {
        for line in fields { ui.label(line); }
        ui.weak(note);
        if ui.small_button("Copy pipe sizing").clicked() {
            ui.output_mut(|out| out.copied_text = lines.join("\n"));
        }
    }
}

/// One continuous open chain (sharp corners are allowed; Pipe rounds them).
fn open_pipe_path(path: &[Curve]) -> bool {
    let Some((start, mut end)) = path.first().and_then(Curve::ends) else { return false };
    for curve in &path[1..] {
        let Some((a, b)) = curve.ends() else { return false };
        if DVec3::from_array(a).distance_squared(DVec3::from_array(end)) > 1e-12 {
            return false;
        }
        end = b;
    }
    DVec3::from_array(start).distance_squared(DVec3::from_array(end)) > 1e-12
}

/// Round an ordered polyline without changing its sketch. Automatic bends
/// use one outside diameter; an explicit centreline radius may be smaller
/// but must exceed the outside radius. Already smooth paths stay unchanged.
fn pipe_path(path: Vec<Curve>, diameter: f64, custom_radius: Option<f64>) -> Result<Vec<Curve>, String> {
    if let Some(radius) = custom_radius {
        if !diameter.is_finite() || diameter <= 0. {
            return Err("Enter a positive outside diameter.".into());
        }
        if !radius.is_finite() || radius <= diameter / 2. {
            return Err("Use a finite centreline bend radius larger than half the outside diameter.".into());
        }
    }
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
    let radius = custom_radius.unwrap_or(diameter);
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
        let trim = radius * ((1. - cos) / (1. + cos)).sqrt();
        let start = *corner - trim * incoming;
        let end = *corner + trim * outgoing;
        let centre = start + normal.cross(incoming) * radius;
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
                "Not enough straight length {position}. Use a smaller bend radius or pipe, or move the corner."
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
    fn pipe_sizing_report_is_checked_and_copies_actual_rounded_path() {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let ctx = egui::Context::default();
            let kernel = Kernel::with_engine(engine);
            let mut doc = Document::default();
            let original = path(&[[0., 0., 0.], [7., 0., 0.], [7., 7., 0.]]);
            doc.sketch(original.clone()).unwrap();
            let mut tool = ShapeTool::new(ShapeKind::Pipe);
            tool.path = Some(doc.sketches()[0].0);
            tool.diameter = 8.;
            tool.wall = 1.;
            let frame = |tool: &mut ShapeTool, events: Vec<egui::Event>| {
                let mut result = (None, None);
                let output = ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 900.))),
                    events, ..Default::default()
                }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| { result = tool.controls(ui, &doc, &kernel); });
                });
                assert!(result.0.is_none(), "copy must not apply pipe");
                (output, result.1)
            };
            let label = "Copy pipe sizing";
            let (invalid, error) = frame(&mut tool, vec![]);
            assert!(error.is_some());
            assert!(invalid.shapes.iter().all(|s| find(&s.shape, label).is_none()));
            assert!(invalid.platform_output.copied_text.is_empty());
            tool.bend_radius = Some(5.);
            let (valid, error) = frame(&mut tool, vec![]);
            assert!(error.is_none());
            assert!(valid.platform_output.copied_text.is_empty());
            assert!(valid.shapes.iter().any(|s| find(&s.shape, "Centreline length: 11.854 mm").is_some()),
                "{engine:?}: missing exact length of rounded path");
            let pos = valid.shapes.iter().find_map(|s| find(&s.shape, label)).expect("copy sizing");
            let press = |pressed| egui::Event::PointerButton {pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE};
            frame(&mut tool, vec![egui::Event::PointerMoved(pos), press(true)]);
            let copied = frame(&mut tool, vec![press(false)]).0.platform_output.copied_text;
            let body = tool.candidate(&doc).unwrap().unwrap();
            let actual = kernel.evaluate(&body);
            let volume = actual.as_ref().as_ref().unwrap().facts.volume;
            assert!(copied.contains("Centreline length: 11.854 mm"));
            assert!(copied.contains("Outside diameter: 8.000 mm"));
            assert!(copied.contains("Inside diameter: 6.000 mm"));
            assert!(copied.contains("Wall: 1.000 mm"));
            assert!(copied.contains(&format!("Solid volume: {volume:.3} mm³")));
            assert!(copied.contains("cut allowance"));
            assert!(doc.bodies().is_empty());
            assert_eq!(doc.curves(), original);
        }
    }

    #[test]
    fn pipe_sizing_handles_direction_splines_and_direct_points() {
        let quarter = Curve::Arc {
            centre: [0., 0., 0.], normal: [0., 0., -1.],
            start: [10., 0., 0.], end: [0., -10., 0.],
        };
        let major = Curve::Arc {
            centre: [0., 0., 0.], normal: [0., 0., 1.],
            start: [10., 0., 0.], end: [0., -10., 0.],
        };
        let spline = Curve::Bezier {
            a: [0., 0., 0.], c1: [10., 0., 0.], c2: [20., 5., 0.], b: [30., 5., 0.],
        };
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            for (route, expected) in [
                (vec![quarter], Some(5. * std::f64::consts::PI)),
                (vec![quarter.reversed()], Some(5. * std::f64::consts::PI)),
                (vec![major], Some(15. * std::f64::consts::PI)),
                (vec![major.reversed()], Some(15. * std::f64::consts::PI)),
                (vec![spline], None),
            ] {
                let body = Body::round_sweep(route, 2., 0.25).unwrap();
                let evaluated = kernel.evaluate(&body);
                let evaluated = evaluated.as_ref().as_ref().unwrap();
                assert!(evaluated.facts.valid && evaluated.mesh.manifold);
                let report = pipe_sizing(&body, 2., 0.25, evaluated.facts.volume).unwrap();
                if let Some(length) = expected {
                    assert_eq!(report[0], format!("Centreline length: {length:.3} mm"));
                    let area = std::f64::consts::PI * (1. - 0.75_f64.powi(2));
                    assert!((evaluated.facts.volume - area * length).abs() < 0.02);
                } else {
                    assert_eq!(report[0], "Centreline length: exact length unavailable for this path");
                }
            }
            let doc = Document::default();
            let mut direct = ShapeTool::new(ShapeKind::Pipe);
            direct.direct_pipe = true;
            direct.diameter = 8.;
            direct.wall = 0.;
            direct.select_direct_pipe_point([5., 5., 10.]).unwrap();
            assert!(direct.select_direct_pipe_point([5., 5., 10.]).is_err());
            assert!(direct.checked_candidate(&doc, &kernel).is_none());
            direct.select_direct_pipe_point([35., 5., 15.]).unwrap();
            let body = direct.checked_candidate(&doc, &kernel).unwrap().unwrap();
            let evaluated = kernel.evaluate(&body);
            let report = pipe_sizing(&body, 8., 0., evaluated.as_ref().as_ref().unwrap().facts.volume).unwrap();
            assert_eq!(report[0], "Centreline length: 30.414 mm");
            assert_eq!(report[2], "Inside diameter: none (solid)");
            assert_eq!(report[3], "Wall: solid mode");
        }
    }

    #[test]
    fn direct_pipe_draws_picked_start_and_pending_line_without_a_body() {
        let doc = Document::default();
        let mut tool = ShapeTool::new(ShapeKind::Pipe);
        tool.direct_pipe = true;
        tool.select_direct_pipe_point([10., 20., 0.]).unwrap();
        assert!(tool.candidate(&doc).is_none());
        let ctx = egui::Context::default();
        let out = ctx.run(Default::default(), |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            tool.overlay(&doc, &painter, &|p| egui::pos2(p[0] as f32, p[1] as f32),
                Some(([50., 20., 0.], Some(crate::snapping::SnapKind::Endpoint))));
        });
        let a = egui::pos2(10., 20.);
        let b = egui::pos2(50., 20.);
        fn contains(shape: &egui::Shape, predicate: &impl Fn(&egui::Shape) -> bool) -> bool {
            predicate(shape) || matches!(shape, egui::Shape::Vec(shapes) if shapes.iter().any(|s| contains(s, predicate)))
        }
        assert!(out.shapes.iter().any(|s| contains(&s.shape, &|shape| matches!(shape, egui::Shape::Circle(c) if c.center == a && c.radius == 4.))));
        assert!(out.shapes.iter().any(|s| contains(&s.shape, &|shape| matches!(shape, egui::Shape::LineSegment { points, .. } if *points == [a, b]))));
        assert!(doc.bodies().is_empty() && doc.curves().is_empty());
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
        let curves = pipe_path(input.clone(), tool.diameter, None).unwrap();
        assert_eq!(curves.len(), 3);
        assert!(matches!(curves[1], Curve::Arc { .. }));
        let body = tool.candidate(&doc).unwrap().unwrap();
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = crate::engine_setting::make_kernel(engine);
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
    fn imported_clockwise_dxf_elbow_makes_a_pipe_and_preserves_scene_geometry() {
        let text = concat!(
            "0\nSECTION\n2\nENTITIES\n0\nLWPOLYLINE\n90\n4\n70\n0\n",
            "10\n-5\n20\n0\n",
            "10\n0\n20\n0\n42\n-0.41421356237309503\n",
            "10\n5\n20\n-5\n",
            "10\n5\n20\n-10\n",
            "0\nENDSEC\n0\nEOF\n",
        );
        let imported = cad_io::read_dxf(text).unwrap();
        let mut doc = Document::default();
        doc.sketch(imported.curves.clone()).unwrap();
        let mut tool = ShapeTool::new(ShapeKind::Pipe);
        tool.select_pipe_path(&doc, 0).unwrap();
        tool.diameter = 2.;
        tool.wall = 0.25;
        let body = tool.candidate(&doc).unwrap().unwrap();
        doc.add(body);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(reopened.curves(), imported.curves);
        assert_eq!(reopened.bodies(), doc.bodies());
        let area = std::f64::consts::PI * (1_f64.powi(2) - 0.75_f64.powi(2));
        let length = 10. + 5. * std::f64::consts::FRAC_PI_2;
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let solid = kernel.evaluate(&reopened.bodies()[0]);
            let facts = &solid.as_ref().as_ref().unwrap().facts;
            assert!(facts.valid && facts.solids == 1);
            assert!((facts.volume - area * length).abs() < 0.02, "{engine:?}: {}", facts.volume);
            assert!(cad_plop::Plop::mesh(&kernel, &reopened.bodies()[0]).is_ok());
        }
    }

    #[test]
    fn custom_bend_radius_retains_smooth_paths_and_rejects_impossible_bends() {
        let tight = path(&[[0., 0., 0.], [7., 0., 0.], [7., 7., 0.]]);
        assert!(pipe_path(tight.clone(), 8., None).is_err());
        let rounded = pipe_path(tight.clone(), 8., Some(5.)).unwrap();
        let Curve::Arc { centre, start, end, .. } = rounded[1] else { panic!("expected elbow"); };
        assert!((DVec3::from_array(centre).distance(DVec3::from_array(start)) - 5.).abs() < 1e-9);
        assert!((DVec3::from_array(centre).distance(DVec3::from_array(end)) - 5.).abs() < 1e-9);
        assert_eq!(pipe_path(rounded.clone(), 8., Some(6.)).unwrap(), rounded, "existing smooth arcs stay as designed");
        for invalid in [0., 4., f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(pipe_path(tight.clone(), 8., Some(invalid)).unwrap_err().contains("larger than half"));
        }
        assert!(pipe_path(tight.clone(), 8., Some(8.)).unwrap_err().contains("Not enough straight length"));
        let overlap = path(&[[0., 0., 0.], [20., 0., 0.], [20., 6., 0.], [40., 6., 0.]]);
        assert!(pipe_path(overlap, 4., Some(3.)).unwrap_err().contains("between corners 1 and 2"));
        let long = path(&[[0., 0., 0.], [30., 0., 0.], [30., 30., 0.]]);
        assert_eq!(pipe_path(long.clone(), 8., None).unwrap(), pipe_path(long, 8., Some(8.)).unwrap());
    }

    #[test]
    fn pipe_rejects_overlapping_bend_allowance_and_doubling_back() {
        let short = path(&[[0., 0., 0.], [20., 0., 0.], [20., 6., 0.], [40., 6., 0.]]);
        assert!(pipe_path(short, 4., None)
            .unwrap_err()
            .contains("between corners 1 and 2"));
        let back = path(&[[0., 0., 0.], [20., 0., 0.], [10., 0., 0.]]);
        assert!(pipe_path(back, 4., None)
            .unwrap_err()
            .contains("Corner 1 doubles back"));
    }

    #[test]
    fn pipe_preserves_a_straight_path_and_rejects_a_gap() {
        let straight = path(&[[0., 0., 0.], [20., 0., 0.]]);
        assert_eq!(pipe_path(straight.clone(), 4., None).unwrap(), straight);
        let mut broken = straight;
        broken.push(Curve::Line {
            a: [22., 0., 0.],
            b: [30., 0., 0.],
        });
        assert!(pipe_path(broken, 4., None)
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
