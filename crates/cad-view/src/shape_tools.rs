use crate::{camera::View, modeling::Snap};
use cad_model::{
    closed_loops, sweep_start, Body, Curve, Document, Point, Profile, ProfileSolid, SketchId,
};
use cad_occt::OcctKernel;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Revolve,
    Loft,
    Sweep,
    Pipe,
}

impl ShapeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Revolve => "Revolve",
            Self::Loft => "Loft",
            Self::Sweep => "Sweep",
            Self::Pipe => "Pipe",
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
        if self.kind == ShapeKind::Pipe {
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
                return Some(
                    Body::round_sweep(self.path(doc)?, self.diameter, self.wall)
                        .map_err(str::to_owned),
                )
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
        if self.kind != ShapeKind::Pipe && !profiles.is_empty() {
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
                        sweep_start(&path).is_ok()
                    })
                    .map(|(id, _)| (id, doc.sketch_info(id).name))
                    .collect();
                if paths.is_empty() {
                    ui.label("Draw a line or arc to use as a path.");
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
        if let Some(path) = self.path(doc) {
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
