//! Motion Studio: give a part a hinge or a slider, play it between its limits,
//! and see how close it comes to the other parts and where it first collides.
//!
//! Playback never rebuilds a solid: the moving part is drawn posed on the GPU,
//! and the checks run on its mesh moved into place (see `cad_fit`).
use crate::camera::{Line, View};
use cad_fit::{check_against, sweep, Joint, Part, Pose, Report, Study, Sweep};
use cad_model::{Body, BodyId, Document, Mesh};
use crate::engine_setting::Kernel;
use egui::{Color32, RichText};
use glam::DVec3;
use std::{collections::HashMap, rc::{Rc, Weak}};

/// Steps in a range check. The first collision is then narrowed down further.
const SWEEP_STEPS: usize = 120;
const RED: [f32; 3] = [0.95, 0.27, 0.22];
const CYAN: [f32; 3] = [0.47, 0.90, 1.0];
const AMBER: [f32; 3] = [1.0, 0.76, 0.30];

#[derive(Default)]
pub struct MotionStudio {
    pub open: bool,
    /// The joint being edited and played (by the body it moves).
    chosen: Option<BodyId>,
    /// Where each joint is now (degrees or mm). Missing means 0: as modelled.
    positions: HashMap<BodyId, f64>,
    playing: bool,
    last_clock: Option<f64>,
    keep_going: bool,
    /// The range check for the chosen joint, and the inputs it was worked out for.
    sweep: Option<(SweepInputs, Sweep)>,
    /// The check at the current positions, for the readout and the viewport.
    now: Option<Report>,
    parts: PartCache,
    note: Option<String>,
}

/// Keep allocation identity without retaining an evicted mesh or relying on
/// integer pointer addresses that could be reused by another allocation.
#[derive(Clone)]
struct MeshIdentity(Weak<Mesh>);

impl MeshIdentity {
    fn of(mesh: &Rc<Mesh>) -> Self {
        Self(Rc::downgrade(mesh))
    }
}

impl PartialEq for MeshIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

/// What a range check depends on: rerun it when any of these change.
#[derive(Clone, PartialEq)]
struct SweepInputs {
    body: BodyId,
    moving_mesh: MeshIdentity,
    joint: Joint,
    /// Every other shown part: its mesh identity and where it's posed.
    others: Vec<(BodyId, MeshIdentity, [u64; 12])>,
}

/// Collision analysis works on the actual evaluated solid, never the
/// analytic fallback that exists only to keep a broken model visible.
fn checked_motion_mesh(doc: &Document, id: BodyId, kernel: &Kernel) -> Result<Rc<Mesh>, String> {
    let body = &doc.bodies()[doc.index_of(id).ok_or("A motion part no longer exists")?];
    let name = doc.body_info(id).name;
    let evaluated = kernel.evaluate(body);
    let solid = evaluated.as_ref().as_ref()
        .map_err(|error| format!("Motion check cannot evaluate {name}: {error}"))?;
    if !solid.facts.valid || solid.mesh.mesh.triangles.is_empty() {
        return Err(format!("Motion check cannot measure {name}: its actual geometry is invalid or empty."));
    }
    Ok(solid.mesh.mesh.clone())
}

struct CollisionMeshes {
    moving: Rc<Mesh>,
    others: Vec<(BodyId, Rc<Mesh>)>,
}

fn collision_meshes(doc: &Document, id: BodyId, kernel: &Kernel) -> Result<CollisionMeshes, String> {
    let moving = checked_motion_mesh(doc, id, kernel)?;
    let others = doc.ids().filter(|other| *other != id && doc.is_body_shown(*other))
        .map(|other| checked_motion_mesh(doc, other, kernel).map(|mesh| (other, mesh)))
        .collect::<Result<_, _>>()?;
    Ok(CollisionMeshes { moving, others })
}

impl MotionStudio {
    /// Forget positions and results (another scene was opened).
    pub fn reset(&mut self) {
        let open = self.open;
        *self = Self::default();
        self.open = open;
    }

    pub fn animating(&self) -> bool {
        self.open && self.playing
    }

    /// Where `id` is drawn: posed by its joint while the studio is open.
    pub fn model_view(&self, view: View, id: BodyId, study: &Study) -> View {
        if !self.open {
            return view;
        }
        match self.pose(study, id) {
            Some(pose) => view.posed(pose.rotation, pose.shift),
            None => view,
        }
    }

    fn value(&self, id: BodyId) -> f64 {
        self.positions.get(&id).copied().unwrap_or(0.)
    }

    fn pose(&self, study: &Study, id: BodyId) -> Option<Pose> {
        let value = self.value(id);
        (value != 0.)
            .then(|| study.joint(id).map(|j| j.pose(value)))
            .flatten()
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        study: &mut Study,
        selected: Option<BodyId>,
        kernel: &crate::engine_setting::Kernel,
    ) {
        crate::units::section_header(ui, "Motion Studio");
        ui.heading("Motion Studio");
        crate::sim_trust::assumes_line(ui, crate::sim_trust::Sim::Motion);
        let name = |id: BodyId| doc.body_info(id).name;
        // A deleted part can return with Undo. Keep its saved joint intact,
        // but never run a sweep or playback against a missing body.
        if self.chosen.is_some_and(|id| doc.index_of(id).is_none()) {
            self.chosen = None;
            self.playing = false;
            self.last_clock = None;
            self.sweep = None;
            self.now = None;
        }

        // Joints in the scene; click one to work on it.
        for (id, joint) in study.joints.clone() {
            if doc.index_of(id).is_none() {
                ui.weak(format!("{} · part deleted (Undo to restore)", name(id)));
                continue;
            }
            ui.horizontal(|ui| {
                let kind = match joint {
                    Joint::Hinge { .. } => "hinge",
                    Joint::Slider { .. } => "slider",
                };
                let (from, to) = joint.limits();
                let label = format!(
                    "{} · {kind} {from}{u} → {to}{u}",
                    name(id),
                    u = joint.unit()
                );
                if ui
                    .selectable_label(self.chosen == Some(id), label)
                    .clicked()
                {
                    self.chosen = Some(id);
                    self.playing = false;
                }
                if ui
                    .small_button("Remove")
                    .on_hover_text("Remove this joint")
                    .clicked()
                {
                    study.joints.retain(|(other, _)| *other != id);
                    self.positions.remove(&id);
                }
            });
        }
        if self.chosen.is_some_and(|id| study.joint(id).is_none()) {
            self.chosen = None;
        }

        // Adding a joint to the selected body.
        match selected.filter(|id| doc.index_of(*id).is_some() && study.joint(*id).is_none()) {
            Some(id) => {
                let body = &doc.bodies()[doc.index_of(id).expect("selected body exists")];
                ui.horizontal(|ui| {
                    ui.label(format!("{}:", name(id)));
                    if ui
                        .button("Add hinge")
                        .on_hover_text("Turns about its back bottom edge, 0° to 90°")
                        .clicked()
                    {
                        study.joints.push((id, default_hinge(body)));
                        self.chosen = Some(id);
                    }
                    if ui
                        .button("Add slider")
                        .on_hover_text("Slides along X, 0 to 10 mm")
                        .clicked()
                    {
                        study.joints.push((
                            id,
                            Joint::Slider {
                                direction: [1., 0., 0.],
                                from: 0.,
                                to: 10.,
                            },
                        ));
                        self.chosen = Some(id);
                    }
                });
            }
            None if study.joints.is_empty() => {
                ui.label(RichText::new("Select a part, then add a hinge or a slider.").weak());
            }
            None => {}
        }

        let Some(id) = self.chosen else {
            self.now = None;
            return;
        };
        let Some(index) = study.joints.iter().position(|(j, _)| *j == id) else {
            return;
        };
        ui.separator();
        let changed = edit_joint(ui, &mut study.joints[index].1);
        let joint = study.joints[index].1;
        if let Err(problem) = joint.validate() {
            ui.colored_label(Color32::LIGHT_RED, problem);
            return;
        }
        if changed {
            self.playing = false;
        }

        // Refuse uncheckable geometry before playback or displaying a
        // result. Keep the user's joint and current position so repairing the
        // part can resume the check without losing the setup.
        let meshes = match collision_meshes(doc, id, kernel) {
            Ok(meshes) => meshes,
            Err(problem) => {
                self.sweep = None;
                self.now = None;
                self.playing = false;
                self.last_clock = None;
                self.note = None;
                ui.colored_label(Color32::LIGHT_RED, problem);
                return;
            }
        };
        // Use the same evaluated meshes for the range and current checks.
        // Weak mesh identities and the pose/BVH cache still avoid rebuilding
        // an unchanged report or the obstacles' collision geometry.
        let inputs = self.inputs(study, id, &meshes);
        let others = self.other_parts(doc, study, &meshes.others);
        if self.sweep.as_ref().is_none_or(|(old, _)| *old != inputs) {
            let result = sweep(id, &meshes.moving, &joint, &others, SWEEP_STEPS);
            self.sweep = Some((inputs, result));
        }
        let first_collision = self
            .sweep
            .as_ref()
            .and_then(|(_, s)| s.first_collision.as_ref().map(|c| c.value));

        // Playback.
        self.advance(ui, &joint, id, first_collision);
        let (from, to) = joint.limits();
        let mut value = joint.clamp(self.value(id));
        ui.horizontal(|ui| {
            let play = if self.playing { "Pause" } else { "▶ Play" };
            if ui.button(play).clicked() {
                if !self.playing && (value - to).abs() < 1e-9 {
                    value = from;
                }
                self.playing = !self.playing;
                self.last_clock = None;
                self.note = None;
            }
            if ui.button("⟲").on_hover_text("Back to the start").clicked() {
                value = from;
                self.playing = false;
            }
            ui.checkbox(&mut self.keep_going, "Pass through collisions");
        });
        let range = from.min(to)..=from.max(to);
        let unit = joint.unit();
        if ui
            .add(
                egui::Slider::new(&mut value, range)
                    .suffix(unit)
                    .fixed_decimals(1),
            )
            .changed()
        {
            self.playing = false;
        }
        self.positions.insert(id, joint.clamp(value));
        if let Some(note) = &self.note {
            ui.label(RichText::new(note).color(Color32::from_rgb(255, 196, 92)));
        }

        // Readout at the current position.
        let moving = self.parts.get(id, &meshes.moving, self.pose(study, id));
        let now = check_against(&moving, &others);
        ui.separator();
        ui.label(RichText::new(format!("At {:.1}{unit}", self.value(id))).strong());
        if let Some(hit) = now.collisions.first() {
            let [x, y, z] = hit.location;
            ui.colored_label(
                Color32::from_rgb(255, 110, 96),
                format!(
                    "Collides with {} at ({x:.1}, {y:.1}, {z:.1})",
                    name(hit.parts[1])
                ),
            );
        } else if let Some(gap) = now.clearance {
            ui.label(format!(
                "Clearance {:.3} mm to {}",
                gap.mm,
                name(gap.parts[1])
            ));
        } else {
            ui.label(RichText::new("No other parts to check against").weak());
        }
        self.now = Some(now);

        // Over the whole range.
        if let Some((_, result)) = &self.sweep {
            ui.label(RichText::new(format!("Whole range, {from}{unit} → {to}{unit}")).strong());
            let mut go_to = None;
            // Right before a collision the gap always closes to nothing, so the
            // tightest gap only says something when the part moves freely.
            if let Some((at, gap)) = result.tightest.filter(|_| result.first_collision.is_none()) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Tightest {} at {at:.1}{unit}", crate::units::mm(gap.mm)));
                    if ui.small_button("Go").clicked() {
                        go_to = Some(at);
                    }
                });
            }
            match &result.first_collision {
                Some(first) => {
                    ui.horizontal_wrapped(|ui| {
                        let with = first
                            .collisions
                            .first()
                            .map_or_else(String::new, |c| name(c.parts[1]));
                        ui.colored_label(
                            Color32::from_rgb(255, 110, 96),
                            format!("First collision at {:.2}{unit} with {with}", first.value),
                        );
                        if ui.small_button("Go").clicked() {
                            go_to = Some(first.value);
                        }
                    });
                }
                None => {
                    ui.label("No collisions over the whole range");
                }
            }
            if let Some(at) = go_to {
                self.positions.insert(id, at);
                self.playing = false;
            }
        }
    }

    /// Move the playhead while playing; stop at the end, or at the first
    /// collision unless asked to keep going.
    fn advance(&mut self, ui: &egui::Ui, joint: &Joint, id: BodyId, collision: Option<f64>) {
        let clock = ui.input(|i| i.time);
        if !self.playing {
            self.last_clock = None;
            return;
        }
        let dt = self.last_clock.map_or(0., |last| clock - last);
        self.last_clock = Some(clock);
        let speed = match joint {
            Joint::Hinge { .. } => 45.,
            Joint::Slider { .. } => 10.,
        };
        let (from, to) = joint.limits();
        let direction = (to - from).signum();
        let before = joint.clamp(self.value(id));
        let mut after = joint.clamp(before + direction * speed * dt);
        if let Some(stop) = collision.filter(|_| !self.keep_going) {
            // Starting exactly at the boundary (for example after Go or a
            // previous stop) must not let Play cross it without opt-in. A
            // playhead already beyond the boundary can still move away.
            if (before - stop) * direction <= 0. && (after - stop) * direction >= 0. {
                after = stop;
                self.playing = false;
                self.note = Some("Stopped at the first collision".into());
            }
        }
        if (after - to).abs() < 1e-9 {
            self.playing = false;
        }
        self.positions.insert(id, after);
        ui.ctx().request_repaint();
    }

    fn inputs(&self, study: &Study, id: BodyId, meshes: &CollisionMeshes) -> SweepInputs {
        let others = meshes.others.iter()
            .map(|(other, mesh)| (*other, MeshIdentity::of(mesh), pose_bits(self.pose(study, *other))))
            .collect();
        SweepInputs {
            body: id,
            moving_mesh: MeshIdentity::of(&meshes.moving),
            joint: *study.joint(id).expect("chosen joint exists"),
            others,
        }
    }

    /// Every other shown part, where it is now.
    fn other_parts(&mut self, doc: &Document, study: &Study, meshes: &[(BodyId, Rc<Mesh>)]) -> Vec<Part> {
        let mut parts = Vec::new();
        for (other, mesh) in meshes {
            let pose = self.pose(study, *other);
            parts.push(self.parts.get(*other, mesh, pose));
        }
        self.parts.keep(doc);
        parts
    }

    /// Hinge axis or slide direction, the current gap, and any collisions.
    pub fn overlay_lines(&self, view: View, doc: &Document, study: &Study) -> Vec<Line> {
        let mut lines = Vec::new();
        if !self.open {
            return lines;
        }
        let Some(id) = self.chosen else { return lines };
        let (Some(joint), Some(index)) = (study.joint(id), doc.index_of(id)) else {
            return lines;
        };
        let (low, high) = doc.bodies()[index].bounds();
        let size = DVec3::from_array(high)
            .distance(DVec3::from_array(low))
            .max(10.);
        let line = |a: DVec3, b: DVec3, color: [f32; 3], width: f32| Line {
            a: on_top(view.project(a.to_array())),
            b: on_top(view.project(b.to_array())),
            color,
            width,
            bias: 0.,
        };
        match *joint {
            Joint::Hinge { pivot, axis, .. } => {
                let (p, a) = (
                    DVec3::from_array(pivot),
                    DVec3::from_array(axis).normalize_or_zero(),
                );
                lines.push(line(p - a * 0.15 * size, p + a * 1.15 * size, AMBER, 1.6));
            }
            Joint::Slider {
                direction,
                from,
                to,
            } => {
                let centre = (DVec3::from_array(low) + DVec3::from_array(high)) / 2.;
                let d = DVec3::from_array(direction).normalize_or_zero();
                lines.push(line(centre + d * from, centre + d * to, AMBER, 1.6));
            }
        }
        if let Some(report) = &self.now {
            if report.collisions.is_empty() {
                if let Some(gap) = report.clearance {
                    let [a, b] = gap.points.map(DVec3::from_array);
                    lines.push(line(a, b, CYAN, 2.));
                }
            }
            for hit in &report.collisions {
                lines.extend(cross(view, hit.location, RED));
            }
        }
        lines
    }
}

fn default_hinge(body: &Body) -> Joint {
    let (low, high) = body.bounds();
    Joint::Hinge {
        pivot: [low[0], high[1], low[2]],
        axis: [-1., 0., 0.],
        from: 0.,
        to: 90.,
    }
}

/// The joint's fields. Returns true when anything changed.
fn edit_joint(ui: &mut egui::Ui, joint: &mut Joint) -> bool {
    let mut changed = false;
    let number = |ui: &mut egui::Ui, value: &mut f64, unit: &str, speed: f64| {
        ui.add(
            egui::DragValue::new(value)
                .speed(speed)
                .suffix(unit)
                .max_decimals(3),
        )
        .changed()
    };
    let mut direction_row = |ui: &mut egui::Ui, label: &str, v: &mut [f64; 3]| {
        ui.horizontal(|ui| {
            ui.label(label);
            let current = (0..3)
                .max_by(|&a, &b| v[a].abs().total_cmp(&v[b].abs()))
                .unwrap_or(0);
            for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                if ui.selectable_label(current == axis, name).clicked() && current != axis {
                    *v = [0.; 3];
                    v[axis] = 1.;
                    changed = true;
                }
            }
            if ui.small_button("Flip").clicked() {
                *v = v.map(|x| -x);
                changed = true;
            }
        });
    };
    match joint {
        Joint::Hinge { pivot, axis, .. } => {
            direction_row(ui, "Axis", axis);
            ui.horizontal(|ui| {
                ui.label("Pivot");
                for p in pivot.iter_mut() {
                    changed |= number(ui, p, "", 0.1);
                }
            });
        }
        Joint::Slider { direction, .. } => direction_row(ui, "Along", direction),
    }
    let unit = joint.unit();
    let (mut from, mut to) = joint.limits();
    ui.horizontal(|ui| {
        ui.label("From");
        changed |= number(ui, &mut from, unit, 0.5);
        ui.label("to");
        changed |= number(ui, &mut to, unit, 0.5);
    });
    joint.set_limits(from, to);
    changed
}

/// A projected point lifted in front of everything, so markers inside a part
/// still show.
fn on_top([x, y, _]: [f32; 3]) -> [f32; 3] {
    [x, y, 0.0005]
}

/// A small X on screen at a world point.
fn cross(view: View, at: [f64; 3], color: [f32; 3]) -> [Line; 2] {
    let [x, y, _] = view.project(at);
    let r = 0.022;
    let line = |a: [f32; 2], b: [f32; 2]| Line {
        a: [a[0], a[1], 0.0005],
        b: [b[0], b[1], 0.0005],
        color,
        width: 2.4,
        bias: 0.,
    };
    [
        line([x - r, y - r], [x + r, y + r]),
        line([x - r, y + r], [x + r, y - r]),
    ]
}

fn pose_bits(pose: Option<Pose>) -> [u64; 12] {
    pose.unwrap_or(Pose::IDENTITY).placement().map(f64::to_bits)
}

/// Parts by body, rebuilt only when the mesh or the pose changes.
#[derive(Default)]
struct PartCache {
    kept: HashMap<BodyId, (MeshIdentity, [u64; 12], Part)>,
}

impl PartCache {
    fn get(&mut self, id: BodyId, mesh: &Rc<Mesh>, pose: Option<Pose>) -> Part {
        let key = (MeshIdentity::of(mesh), pose_bits(pose));
        match self.kept.get(&id) {
            Some((m, p, part)) if *m == key.0 && *p == key.1 => part.clone(),
            _ => {
                let part = Part::posed(id, mesh, &pose.unwrap_or(Pose::IDENTITY));
                self.kept.insert(id, (key.0, key.1, part.clone()));
                part
            }
        }
    }

    fn keep(&mut self, doc: &Document) {
        self.kept.retain(|id, _| doc.index_of(*id).is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Tessellator;

    const EXAMPLE: &str = "../../examples/switch-enclosure.cadscene";

    fn demo_scene() -> String {
        let (mut doc, study) = cad_fit::demo::switch_enclosure();
        let names = ["Base", "Lid", "Switch knob"];
        for (id, name) in doc.ids().collect::<Vec<_>>().into_iter().zip(names) {
            let mut info = doc.body_info(id);
            info.name = name.into();
            doc.set_body_info(id, info);
        }
        let lines = study.encode();
        doc.set_study(lines);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    /// `cargo test -p cad-view write_switch_enclosure_example -- --ignored`
    #[test]
    #[ignore = "writes examples/switch-enclosure.cadscene"]
    fn write_switch_enclosure_example() {
        std::fs::write(EXAMPLE, demo_scene()).unwrap();
    }

    fn draw_studio(studio: &mut MotionStudio, doc: &Document, study: &mut Study, kernel: &Kernel) {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 900.))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| studio.ui(ui, doc, study, studio.chosen, kernel));
        });
    }

    #[test]
    fn deleted_joint_part_preserves_study_until_undo() {
        let kernel = Kernel::default();
        let mut doc = Document::from_bodies(vec![
            Body::new([0.; 3], [2.; 3]).unwrap(),
            Body::new([12., -5., -5.], [2., 12., 12.]).unwrap(),
        ]);
        let id = doc.id_at(0).unwrap();
        let joint = Joint::Slider { direction: [1., 0., 0.], from: 0., to: 20. };
        let mut study = Study::default();
        study.joints.push((id, joint));
        let original = study.encode();
        doc.set_study(original.clone());
        let mut studio = MotionStudio { open: true, chosen: Some(id), ..MotionStudio::default() };
        draw_studio(&mut studio, &doc, &mut study, &kernel);
        assert!(studio.sweep.is_some());
        studio.playing = true;
        assert!(doc.delete(id));
        draw_studio(&mut studio, &doc, &mut study, &kernel);
        doc.change_study(study.encode());
        assert_eq!(doc.study(), original, "render must not silently delete a joint");
        assert_eq!(doc.history_depth(), 1, "only the body delete is an edit");
        assert!(studio.chosen.is_none());
        assert!(!studio.animating());
        assert!(studio.sweep.is_none());
        assert!(studio.now.is_none());
        assert!(doc.undo());
        study = Study::decode(doc.study(), |n| doc.body_numbered(n)).unwrap();
        studio.chosen = Some(id);
        draw_studio(&mut studio, &doc, &mut study, &kernel);
        assert_eq!(study.joints, vec![(id, joint)]);
        assert!(studio.sweep.is_some());
        assert_eq!(doc.history_depth(), 0);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(Study::decode(reopened.study(), |n| reopened.body_numbered(n)).unwrap().joints, study.joints);
        assert!(doc.redo());
        study = Study::decode(doc.study(), |n| doc.body_numbered(n)).unwrap();
        draw_studio(&mut studio, &doc, &mut study, &kernel);
        assert!(study.joints.is_empty());
        assert_eq!(study.encode(), original);
        assert!(studio.chosen.is_none());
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
    fn motion_reports_refuse_invalid_real_geometry_instead_of_display_fallback() {
        use cad_model::{Curve, Feature, Profile};
        fn frame(studio: &mut MotionStudio, doc: &Document, study: &mut Study, kernel: &Kernel) -> egui::FullOutput {
            let ctx = egui::Context::default();
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 900.))),
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| studio.ui(ui, doc, study, studio.chosen, kernel));
            })
        }
        fn contains(output: &egui::FullOutput, needle: &str) -> bool {
            fn shape_contains(shape: &egui::Shape, needle: &str) -> bool {
                match shape {
                    egui::Shape::Text(text) => text.galley.job.text.contains(needle),
                    egui::Shape::Vec(shapes) => shapes.iter().any(|s| shape_contains(s, needle)),
                    _ => false,
                }
            }
            output.shapes.iter().any(|s| shape_contains(&s.shape, needle))
        }
        let invalid = |body: &Body| {
            let normal = [0., 0., 1.];
            body.clone().drawn().with_feature(Feature::Extrude { profile: Profile {
                normal, curves: vec![Curve::Circle { centre: [100., 100., 20.], normal, radius: 2. }],
            }, distance: 5. }).unwrap()
        };
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let moving = Body::new([0.; 3], [2.; 3]).unwrap();
            let wall = Body::new([12., -5., -5.], [2., 12., 12.]).unwrap();
            let mut doc = Document::from_bodies(vec![moving.clone(), wall.clone()]);
            let id = doc.id_at(0).unwrap();
            let obstacle = doc.id_at(1).unwrap();
            for (body, name) in [(id, "Sliding piece"), (obstacle, "Obstacle piece")] {
                let mut info = doc.body_info(body);
                info.name = name.into();
                doc.set_body_info(body, info);
            }
            let mut study = Study::default();
            let joint = Joint::Slider { direction: [1., 0., 0.], from: 0., to: 20. };
            study.joints.push((id, joint));
            let mut studio = MotionStudio { open: true, chosen: Some(id), ..MotionStudio::default() };
            studio.positions.insert(id, 1.);
            frame(&mut studio, &doc, &mut study, &kernel);
            assert!((studio.sweep.as_ref().unwrap().1.first_collision.as_ref().unwrap().value - 10.).abs() < 1e-3);
            assert!((studio.now.as_ref().unwrap().clearance.as_ref().unwrap().mm - 9.).abs() < 1e-3);

            let invalid_wall = invalid(&wall);
            assert!(kernel.evaluate(&invalid_wall).is_err());
            doc.modify(obstacle, invalid_wall).unwrap();
            let depth = doc.history_depth();
            studio.playing = true;
            studio.keep_going = true;
            let output = frame(&mut studio, &doc, &mut study, &kernel);
            assert!(studio.sweep.is_none(), "{engine:?}: invalid obstacle reported a collision range from display fallback");
            assert!(studio.now.is_none());
            assert!(contains(&output, "Obstacle piece"));
            assert!(!contains(&output, "Whole range,"));
            assert!(!contains(&output, "Clearance "));
            assert!(!studio.playing);
            assert_eq!(studio.value(id), 1.);
            assert_eq!(doc.history_depth(), depth);
            assert_eq!(study.joints, vec![(id, joint)]);

            // Hidden bodies are not collision obstacles in this workspace.
            let mut info = doc.body_info(obstacle);
            info.visible = false;
            doc.set_body_info(obstacle, info.clone());
            frame(&mut studio, &doc, &mut study, &kernel);
            assert!(studio.sweep.as_ref().unwrap().1.first_collision.is_none());
            assert!(studio.now.as_ref().unwrap().clearance.is_none());

            // A failed moving part cannot yield a range either.
            let invalid_moving = invalid(&moving);
            assert!(kernel.evaluate(&invalid_moving).is_err());
            doc.modify(id, invalid_moving).unwrap();
            let depth = doc.history_depth();
            let output = frame(&mut studio, &doc, &mut study, &kernel);
            assert!(studio.sweep.is_none() && studio.now.is_none());
            assert!(contains(&output, "Sliding piece"));
            assert!(!contains(&output, "No collisions over the whole range"));
            assert_eq!(studio.value(id), 1.);
            assert_eq!(doc.history_depth(), depth);

            doc.modify(id, Body::new([0.; 3], [5., 2., 2.]).unwrap()).unwrap();
            doc.modify(obstacle, wall).unwrap();
            info.visible = true;
            doc.set_body_info(obstacle, info);
            let depth = doc.history_depth();
            frame(&mut studio, &doc, &mut study, &kernel);
            assert!((studio.sweep.as_ref().unwrap().1.first_collision.as_ref().unwrap().value - 7.).abs() < 1e-3);
            assert!((studio.now.as_ref().unwrap().clearance.as_ref().unwrap().mm - 6.).abs() < 1e-3);
            let samples = studio.sweep.as_ref().unwrap().1.samples.as_ptr();
            frame(&mut studio, &doc, &mut study, &kernel);
            assert_eq!(studio.sweep.as_ref().unwrap().1.samples.as_ptr(), samples);
            assert_eq!(study.joints, vec![(id, joint)]);
            assert_eq!(doc.history_depth(), depth);
        }
    }

    #[test]
    fn range_sweep_reacts_to_editing_the_moving_body_without_changing_its_id() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut doc = Document::from_bodies(vec![
                Body::new([0.; 3], [2.; 3]).unwrap(),
                Body::new([12., -5., -5.], [2., 12., 12.]).unwrap(),
            ]);
            let id = doc.id_at(0).unwrap();
            let mut study = Study::default();
            study.joints.push((id, Joint::Slider { direction: [1., 0., 0.], from: 0., to: 20. }));
            let mut studio = MotionStudio { open: true, chosen: Some(id), ..MotionStudio::default() };
            draw_studio(&mut studio, &doc, &mut study, &kernel);
            let first = studio.sweep.as_ref().unwrap().1.first_collision.as_ref().unwrap().value;
            assert!((first - 10.).abs() < 1e-3, "{engine:?} initial first collision: {first}");
            let before = studio.sweep.as_ref().unwrap().0.clone();
            let samples = studio.sweep.as_ref().unwrap().1.samples.as_ptr();
            draw_studio(&mut studio, &doc, &mut study, &kernel);
            assert!(studio.sweep.as_ref().unwrap().0 == before);
            assert_eq!(studio.sweep.as_ref().unwrap().1.samples.as_ptr(), samples);
            doc.modify(id, Body::new([0.; 3], [5., 2., 2.]).unwrap()).unwrap();
            assert_eq!(doc.id_at(0), Some(id));
            draw_studio(&mut studio, &doc, &mut study, &kernel);
            let second = studio.sweep.as_ref().unwrap().1.first_collision.as_ref().unwrap().value;
            assert!((second - 7.).abs() < 1e-3, "{engine:?} resized moving body first collision: {second}");
            assert!(studio.sweep.as_ref().unwrap().0 != before);
            // Posing the other wall also changes the sweep. A hidden wall
            // leaves no collision candidates until shown again.
            let wall = doc.id_at(1).unwrap();
            study.joints.push((wall, Joint::Slider { direction: [1., 0., 0.], from: 0., to: 5. }));
            studio.positions.insert(wall, 3.);
            draw_studio(&mut studio, &doc, &mut study, &kernel);
            let posed = studio.sweep.as_ref().unwrap().1.first_collision.as_ref().unwrap().value;
            assert!((posed - 10.).abs() < 1e-3, "{engine:?} posed wall: {posed}");
            let mut info = doc.body_info(wall);
            info.visible = false;
            doc.set_body_info(wall, info.clone());
            draw_studio(&mut studio, &doc, &mut study, &kernel);
            assert!(studio.sweep.as_ref().unwrap().1.first_collision.is_none());
            info.visible = true;
            doc.set_body_info(wall, info);
            draw_studio(&mut studio, &doc, &mut study, &kernel);
            assert!((studio.sweep.as_ref().unwrap().1.first_collision.as_ref().unwrap().value - 10.).abs() < 1e-3);
        }
    }

    fn studio_frame(ctx: &egui::Context, studio: &mut MotionStudio, doc: &Document, study: &mut Study,
        kernel: &Kernel, time: f64, events: Vec<egui::Event>) -> egui::FullOutput {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 900.))),
            time: Some(time), events, ..Default::default()
        };
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| studio.ui(ui, doc, study, studio.chosen, kernel));
        })
    }

    fn button_position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text == label => Some(text.pos + text.galley.size() / 2.),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        output.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap_or_else(|| panic!("No button {label}"))
    }

    fn click_studio_button(ctx: &egui::Context, studio: &mut MotionStudio, doc: &Document,
        study: &mut Study, kernel: &Kernel, time: &mut f64, label: &str) {
        let frame = studio_frame(ctx, studio, doc, study, kernel, *time, vec![]);
        let pos = button_position(&frame, label);
        let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
        *time += 0.01;
        studio_frame(ctx, studio, doc, study, kernel, *time, vec![egui::Event::PointerMoved(pos), press(true)]);
        *time += 0.01;
        studio_frame(ctx, studio, doc, study, kernel, *time, vec![press(false)]);
        *time += 0.01;
    }

    #[test]
    fn playing_from_go_to_first_collision_stops_at_the_boundary_in_both_directions() {
        let kernel = Kernel::default();
        for (from, to, expected) in [(0., 20., 10.), (20., 0., 14.)] {
            let doc = Document::from_bodies(vec![
                Body::new([0.; 3], [2.; 3]).unwrap(),
                Body::new([12., -5., -5.], [2., 12., 12.]).unwrap(),
            ]);
            let id = doc.id_at(0).unwrap();
            let mut study = Study::default();
            study.joints.push((id, Joint::Slider { direction: [1., 0., 0.], from, to }));
            let mut studio = MotionStudio { open: true, chosen: Some(id), ..MotionStudio::default() };
            studio.positions.insert(id, from);
            let ctx = egui::Context::default();
            let mut time = 0.;
            studio_frame(&ctx, &mut studio, &doc, &mut study, &kernel, time, vec![]);
            time += 0.02;
            let stop = studio.sweep.as_ref().unwrap().1.first_collision.as_ref().unwrap().value;
            assert!((stop - expected).abs() < 1e-3, "first collision {stop} for {from} to {to}");
            click_studio_button(&ctx, &mut studio, &doc, &mut study, &kernel, &mut time, "Go");
            assert_eq!(studio.value(id), stop);
            assert!(!studio.playing);
            click_studio_button(&ctx, &mut studio, &doc, &mut study, &kernel, &mut time, "▶ Play");
            assert!(studio.playing);
            for _ in 0..2 {
                time += 0.1;
                studio_frame(&ctx, &mut studio, &doc, &mut study, &kernel, time, vec![]);
            }
            assert_eq!(studio.value(id), stop, "resuming without pass-through crossed collision, {from} to {to}");
            assert!(!studio.playing);
            assert_eq!(studio.note.as_deref(), Some("Stopped at the first collision"));
            let direction = (to - from).signum();
            // Regular playback approaching the boundary must still stop.
            studio.positions.insert(id, stop - direction * 0.5);
            studio.playing = true;
            studio.last_clock = Some(time);
            time += 0.1;
            studio_frame(&ctx, &mut studio, &doc, &mut study, &kernel, time, vec![]);
            assert_eq!(studio.value(id), stop);
            assert!(!studio.playing);
            // Explicitly opt in using the real checkbox, then Play past it.
            time += 0.02;
            click_studio_button(&ctx, &mut studio, &doc, &mut study, &kernel, &mut time, "Pass through collisions");
            assert!(studio.keep_going);
            click_studio_button(&ctx, &mut studio, &doc, &mut study, &kernel, &mut time, "▶ Play");
            for _ in 0..2 {
                time += 0.1;
                studio_frame(&ctx, &mut studio, &doc, &mut study, &kernel, time, vec![]);
            }
            assert!((studio.value(id) - stop) * direction > 0.5);
            assert!(studio.playing);
            // After manual scrubbing to the clear side beyond the obstacle,
            // playback can continue away even with pass-through disabled.
            studio.playing = false;
            studio.keep_going = false;
            let clear = stop + direction * 6.;
            studio.positions.insert(id, clear);
            time += 0.02;
            click_studio_button(&ctx, &mut studio, &doc, &mut study, &kernel, &mut time, "▶ Play");
            for _ in 0..2 {
                time += 0.1;
                studio_frame(&ctx, &mut studio, &doc, &mut study, &kernel, time, vec![]);
            }
            assert!((studio.value(id) - clear) * direction > 0.5);
            assert!(studio.playing);
        }
    }

    #[test]
    fn cached_mesh_identity_does_not_keep_evicted_geometry_or_alias_new_allocations() {
        let kernel = Kernel::default();
        let mesh = Rc::new((*kernel.shared_mesh(&Body::new([0.; 3], [2.; 3]).unwrap())).clone());
        let a = MeshIdentity::of(&mesh);
        let b = MeshIdentity::of(&mesh);
        assert!(a == b);
        let fresh = Rc::new((*mesh).clone());
        drop(mesh);
        assert!(a.0.upgrade().is_none());
        assert!(a != MeshIdentity::of(&fresh));
    }

    #[test]
    fn the_example_file_is_the_demo_and_its_lid_catches_the_boss() {
        let text = std::fs::read_to_string(EXAMPLE).expect("run write_switch_enclosure_example");
        assert_eq!(
            text,
            demo_scene(),
            "examples/switch-enclosure.cadscene is out of date"
        );
        let doc = cad_io::decode(&text).unwrap();
        let study = Study::decode(doc.study(), |n| doc.body_numbered(n)).unwrap();
        assert_eq!((study.joints.len(), study.fits.len()), (2, 1));
        assert_eq!(doc.body_info(study.joints[0].0).name, "Lid");

        // What the panel works out for the lid, through the same calls.
        let kernel = crate::test_engine::kernel();
        let mut studio = MotionStudio {
            open: true,
            chosen: Some(study.joints[0].0),
            ..MotionStudio::default()
        };
        let lid = study.joints[0].0;
        let meshes = collision_meshes(&doc, lid, &kernel).unwrap();
        let others = studio.other_parts(&doc, &study, &meshes.others);
        let body = &doc.bodies()[doc.index_of(lid).unwrap()];
        let result = sweep(
            lid,
            &cad_plop::Shown(&kernel).shared_mesh(body),
            &study.joints[0].1,
            &others,
            SWEEP_STEPS,
        );
        let first = result.first_collision.unwrap();
        assert!((first.value - 11.66).abs() < 0.05, "{}", first.value);
        assert_eq!(doc.body_info(first.collisions[0].parts[1]).name, "Base");

        // Posed at 45° the lid is drawn (and picked) swung open.
        studio.positions.insert(lid, 45.);
        let view = View::new(doc.bodies(), &crate::camera::Camera::default(), 1.5);
        let posed = studio.model_view(view, lid, &study);
        assert_ne!(
            posed.project([30., 0., 27.3]),
            view.project([30., 0., 27.3])
        );
        assert_eq!(
            studio
                .model_view(view, doc.id_at(0).unwrap(), &study)
                .project([1., 2., 3.]),
            view.project([1., 2., 3.])
        );
    }
}
