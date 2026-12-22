//! Pose animation uses the same cached meshes and per-body camera transforms as Motion Studio.
use crate::camera::View;
use cad_model::{AnimationKey, AnimationPose, BodyId, Document, Point, MAX_TIME_MS};
use egui::{Context, Ui};
use glam::{DMat3, DQuat, DVec3, EulerRot};

const DEFAULT_LENGTH_MS: u32 = 2_000;
const STEP_MS: u32 = 10;

#[derive(Default)]
pub struct Editor {
    pub open: bool,
    playhead: u32,
    extra_length: u32,
    playing: Option<(f64, u32)>,
    looping: bool,
    draft: Option<(BodyId, AnimationPose)>,
    message: Option<&'static str>,
    drag: Option<PoseDrag>,
}

#[derive(Clone, Copy)]
struct PoseDrag {
    id: BodyId,
    pose: AnimationPose,
    plane: Point,
    normal: Point,
    start: DVec3,
}

impl Editor {
    pub fn reset(&mut self) {
        *self = Self {
            open: self.open,
            ..Self::default()
        };
    }

    pub fn stop(&mut self) {
        self.playing = None;
        self.draft = None;
        self.drag = None;
    }

    pub fn animating(&self) -> bool {
        self.open && self.playing.is_some()
    }

    fn length(&self, doc: &Document) -> u32 {
        let last = doc
            .ids()
            .filter_map(|id| doc.animation().keys(id).last().map(|k| k.time_ms))
            .max()
            .unwrap_or(0);
        DEFAULT_LENGTH_MS.max(last).max(self.extra_length)
    }

    pub fn toggle_play(&mut self, doc: &Document, clock: f64) {
        if self.playing.is_some() {
            self.playing = None;
        } else if doc.ids().any(|id| !doc.animation().keys(id).is_empty()) {
            self.draft = None;
            if self.playhead >= self.length(doc) {
                self.playhead = 0;
            }
            self.playing = Some((clock, self.playhead));
        }
    }

    fn tick(&mut self, clock: f64, length: u32) {
        if let Some((start, head)) = self.playing {
            let at = head.saturating_add(((clock - start).max(0.) * 1000.) as u32);
            self.playhead = at.min(length);
            if at >= length {
                if self.looping {
                    self.playhead = at % length;
                } else {
                    self.playing = None;
                }
            }
        }
    }

    fn seek(&mut self, at: u32) {
        self.playhead = at;
        self.stop();
    }

    pub fn begin_drag(&mut self, doc: &Document, id: BodyId, view: View, clip: [f32; 2]) -> bool {
        if self.animating() {
            return false;
        }
        let Some(index) = doc.index_of(id) else {
            return false;
        };
        let pose = self.draft.filter(|(body, _)| *body == id).map_or_else(
            || sample(doc.animation().keys(id), self.playhead).into_pose(),
            |(_, pose)| pose,
        );
        let centre = DVec3::from_array(doc.bodies()[index].centre());
        let plane = (centre + DVec3::from_array(pose.offset)).to_array();
        let normal = view.ray([0.; 2]).1.to_array();
        let Some(start) = view.on_plane(clip, plane, normal) else {
            return false;
        };
        self.drag = Some(PoseDrag {
            id,
            pose,
            plane,
            normal,
            start: DVec3::from_array(start),
        });
        true
    }

    pub fn drag(&mut self, view: View, clip: [f32; 2]) -> bool {
        let Some(drag) = self.drag else {
            return false;
        };
        if let Some(point) = view.on_plane(clip, drag.plane, drag.normal) {
            let delta = DVec3::from_array(point) - drag.start;
            if delta.length_squared() > 1e-12 {
                self.draft = Some((
                    drag.id,
                    AnimationPose {
                        offset: (DVec3::from_array(drag.pose.offset) + delta).to_array(),
                        ..drag.pose
                    },
                ));
            } else if self.draft.is_some() {
                self.draft = Some((drag.id, drag.pose));
            }
        }
        true
    }

    pub fn end_drag(&mut self) -> bool {
        self.drag.take().is_some()
    }

    pub fn timeline(&mut self, ctx: &Context, doc: &Document) {
        let clock = ctx.input(|input| input.time);
        let length = self.length(doc);
        self.tick(clock, length);
        self.playhead = self.playhead.min(length);
        let has_keys = doc.ids().any(|id| !doc.animation().keys(id).is_empty());
        egui::TopBottomPanel::bottom("animation-timeline")
            .show_separator_line(false)
            .frame(crate::theme::toolbar_frame(ctx))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .button("Start")
                        .on_hover_text("Go to 0 seconds")
                        .clicked()
                    {
                        self.seek(0);
                    }
                    let label = if self.animating() { "Pause" } else { "Play" };
                    if ui
                        .add_enabled(has_keys, egui::Button::new(label))
                        .on_hover_text("Space to play or pause")
                        .clicked()
                    {
                        self.toggle_play(doc, clock);
                    }
                    ui.checkbox(&mut self.looping, "Loop");
                    ui.spacing_mut().slider_width = (ui.available_width() - 145.).max(90.);
                    let mut seconds = f64::from(self.playhead) / 1000.;
                    if ui
                        .add(
                            egui::Slider::new(&mut seconds, 0.0..=f64::from(length) / 1000.)
                                .step_by(f64::from(STEP_MS) / 1000.)
                                .fixed_decimals(2)
                                .suffix(" s"),
                        )
                        .changed()
                    {
                        self.seek(((seconds * 1000.).round() as u32).min(length));
                    }
                    if ui
                        .add_enabled(length < MAX_TIME_MS, egui::Button::new("+1 s"))
                        .on_hover_text("Extend the timeline by one second")
                        .clicked()
                    {
                        self.extra_length = (length + 1000).min(MAX_TIME_MS);
                    }
                });
            });
    }

    pub fn ui(&mut self, ui: &mut Ui, doc: &mut Document, selected: Option<BodyId>) {
        crate::units::section_header(ui, "Animate");
        if crate::gridhaus::is_gridhaus(doc) {
            ui.label("GRIDHAUS open cycle · 1 s out, 1 s back");
            if ui.button("Play open cycle").clicked() {
                self.seek(0);
                self.toggle_play(doc, ui.input(|i| i.time));
            }
        }
        let Some(id) = selected else {
            ui.label("Pick a body to animate.");
            return;
        };
        ui.strong(doc.body_info(id).name);
        if self.draft.is_some_and(|(body, _)| body != id) {
            self.draft = None;
        }
        let keys = doc.animation().keys(id);
        if keys.is_empty() {
            ui.label("Try Lift or Spin. For a custom pose, scrub the timeline, drag the body, then save.");
            ui.horizontal(|ui| {
                if ui.button("Lift").clicked() {
                    let body = &doc.bodies()[doc.index_of(id).unwrap()];
                    let height = body.size().into_iter().fold(0., f64::max) * 0.75;
                    self.preset(doc, id, &[(0, 0., 0.), (DEFAULT_LENGTH_MS, height, 0.)]);
                }
                if ui.button("Spin").clicked() {
                    self.preset(
                        doc,
                        id,
                        &[
                            (0, 0., 0.),
                            (500, 0., 90.),
                            (1000, 0., 180.),
                            (1500, 0., 270.),
                            (2000, 0., 360.),
                        ],
                    );
                }
            });
        } else {
            let key_times: Vec<_> = keys.iter().map(|key| key.time_ms).collect();
            ui.horizontal(|ui| {
                ui.label(format!("{} keyframes", key_times.len()));
                let prev = key_times.iter().rev().find(|&&time| time < self.playhead);
                let next = key_times.iter().find(|&&time| time > self.playhead);
                if let Some(&time) = prev {
                    if ui
                        .small_button("◀")
                        .on_hover_text("Previous keyframe")
                        .clicked()
                    {
                        self.seek(time);
                    }
                }
                if let Some(&time) = next {
                    if ui
                        .small_button("▶")
                        .on_hover_text("Next keyframe")
                        .clicked()
                    {
                        self.seek(time);
                    }
                }
            });
        }

        let track = doc.animation().keys(id);
        let at_key = track
            .binary_search_by_key(&self.playhead, |key| key.time_ms)
            .ok();
        let mut pose = self.draft.map_or_else(
            || {
                at_key.map_or_else(
                    || sample(track, self.playhead).into_pose(),
                    |i| track[i].pose,
                )
            },
            |(_, pose)| pose,
        );
        ui.add_enabled_ui(!self.animating(), |ui| {
            let edited = vector_fields(ui, "Move", " mm", &mut pose.offset)
                | vector_fields(ui, "Rotate", "°", &mut pose.angles);
            if edited {
                self.draft = Some((id, pose));
            }
            ui.horizontal_wrapped(|ui| {
                let label = if at_key.is_some() && self.draft.is_some() {
                    "Update pose"
                } else {
                    "Save pose"
                };
                if ui.button(label).clicked() {
                    if self.playhead > 0 && doc.animation().keys(id).is_empty() {
                        save(doc, id, 0, AnimationPose::default());
                    }
                    save(doc, id, self.playhead, pose);
                    self.draft = None;
                    self.message = Some("Pose saved");
                }
                if at_key.is_some() && ui.small_button("Remove keyframe").clicked() {
                    doc.animation_mut().remove(id, self.playhead);
                    self.draft = None;
                    self.message = Some("Keyframe removed");
                }
                if self.draft.is_some() && ui.small_button("Revert pose").clicked() {
                    self.draft = None;
                }
            });
        });
        if let Some(message) = self.message {
            ui.weak(message);
        }
    }

    // Presets seed an empty track and start playback from the beginning.
    fn preset(&mut self, doc: &mut Document, id: BodyId, keys: &[(u32, f64, f64)]) {
        for &(time, z, spin) in keys {
            save(
                doc,
                id,
                time,
                AnimationPose {
                    offset: [0., 0., z],
                    angles: [0., 0., spin],
                },
            );
        }
        self.seek(0);
        self.message = Some("Preset added. Press Play.");
    }

    pub fn model_view(&self, view: View, doc: &Document, id: BodyId) -> View {
        if !self.open {
            return view;
        }
        let keys = doc.animation().keys(id);
        let draft = self.draft.filter(|(body, _)| *body == id);
        if keys.is_empty() && draft.is_none() {
            return view;
        }
        let pose = draft.map_or_else(|| sample(keys, self.playhead), |(_, pose)| pose.into());
        let Some(index) = doc.index_of(id) else {
            return view;
        };
        let pivot = DVec3::from_array(doc.bodies()[index].centre());
        let shift = pivot + pose.offset - pose.rotation * pivot;
        view.posed(DMat3::from_quat(pose.rotation), shift)
    }
}

fn save(doc: &mut Document, id: BodyId, time_ms: u32, pose: AnimationPose) {
    // Time and coordinates come from bounded timeline controls.
    doc.animation_mut()
        .set(id, AnimationKey { time_ms, pose })
        .expect("valid pose editor keyframe");
}

fn vector_fields(ui: &mut Ui, name: &str, unit: &str, values: &mut Point) -> bool {
    let mut edited = false;
    ui.label(name);
    ui.horizontal_wrapped(|ui| {
        for (axis, value) in ["X ", "Y ", "Z "].into_iter().zip(values) {
            let original = *value;
            edited |= ui
                .add(
                    egui::DragValue::new(value)
                        .prefix(axis)
                        .suffix(unit)
                        .speed(0.25)
                        .clamp_range(-1e8..=1e8)
                        .max_decimals(2),
                )
                .changed();
            if !value.is_finite() {
                *value = original;
            }
        }
    });
    edited
}

struct Sample {
    offset: DVec3,
    rotation: DQuat,
}

impl From<AnimationPose> for Sample {
    fn from(pose: AnimationPose) -> Self {
        let [x, y, z] = pose.angles.map(|value| value.rem_euclid(360.).to_radians());
        Self {
            offset: DVec3::from_array(pose.offset),
            rotation: DQuat::from_euler(EulerRot::XYZ, x, y, z),
        }
    }
}

impl Sample {
    fn into_pose(self) -> AnimationPose {
        let (x, y, z) = self.rotation.to_euler(EulerRot::XYZ);
        AnimationPose {
            offset: self.offset.to_array(),
            angles: [x, y, z].map(f64::to_degrees),
        }
    }
}

fn sample(keys: &[AnimationKey], time_ms: u32) -> Sample {
    if keys.is_empty() {
        return AnimationPose::default().into();
    }
    let index = keys.partition_point(|key| key.time_ms < time_ms);
    if index == 0 || index == keys.len() {
        return keys[index.min(keys.len() - 1)].pose.into();
    }
    let [a, b] = [keys[index - 1], keys[index]];
    let alpha = f64::from(time_ms - a.time_ms) / f64::from(b.time_ms - a.time_ms);
    let a = Sample::from(a.pose);
    let b = Sample::from(b.pose);
    Sample {
        offset: a.offset.lerp(b.offset, alpha),
        rotation: a.rotation.slerp(b.rotation, alpha),
    }
}

/// Sample the same eased pose track used by the timeline.
pub fn pose_at(keys: &[AnimationKey], time_ms: u32) -> AnimationPose {
    sample(keys, time_ms).into_pose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Body;

    #[test]
    #[ignore]
    fn measure_gridhaus_times() {
        use std::time::Instant;
        let mut opens = Vec::new();
        let mut changes = Vec::new();
        let mut frames = Vec::new();
        for _ in 0..3 {
            let kernel = crate::engine_setting::Kernel::default();
            let start = Instant::now();
            let mut doc = cad_io::decode(include_str!("../../../templates/gridhaus-drawer.cadscene")).unwrap();
            for body in doc.bodies() {
                kernel.evaluate(body).as_ref().as_ref().unwrap();
            }
            opens.push(start.elapsed().as_secs_f64() * 1000.);
            let mut params = crate::params::Params::read(&doc);
            params.set_ui("open", 0.5);
            let start = Instant::now();
            params.commit(&mut doc, &kernel, "Measure open amount").unwrap();
            changes.push(start.elapsed().as_secs_f64() * 1000.);
            let mut editor = Editor { open: true, ..Default::default() };
            let view = View::new(doc.bodies(), &Default::default(), 1.);
            for frame in 0..60 {
                let start = Instant::now();
                editor.seek(frame * 33);
                for (id, body) in doc.ids().zip(doc.bodies()) {
                    std::hint::black_box(editor.model_view(view, &doc, id));
                    std::hint::black_box(kernel.evaluate(body));
                }
                frames.push(start.elapsed().as_secs_f64() * 1000.);
            }
        }
        let median = |mut v: Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len()/2]
        };
        eprintln!("open_ms={:.3} open_slider_ms={:.3} animation_cpu_frame_ms={:.3}",
            median(opens), median(changes), median(frames));
    }

    #[test]
    fn halfway_pose_uses_shortest_rotation_and_holds_endpoints() {
        let keys = [
            AnimationKey {
                time_ms: 0,
                pose: AnimationPose {
                    angles: [0., 0., 350.],
                    ..Default::default()
                },
            },
            AnimationKey {
                time_ms: 1000,
                pose: AnimationPose {
                    offset: [10., 0., 0.],
                    angles: [0., 0., 10.],
                },
            },
        ];
        let mid = sample(&keys, 500);
        assert_eq!(mid.offset, DVec3::new(5., 0., 0.));
        assert!((mid.rotation * DVec3::X - DVec3::X).length() < 1e-12);
        assert_eq!(sample(&keys, 2000).offset, DVec3::new(10., 0., 0.));
    }

    #[test]
    fn preview_reuses_the_drilled_mesh_during_playback() {
        let doc = cad_io::decode(include_str!("../../../examples/drilled-block.cadscene")).unwrap();
        let mut doc = doc;
        let id = doc.id_at(0).unwrap();
        let mut editor = Editor {
            open: true,
            ..Default::default()
        };
        editor.preset(&mut doc, id, &[(0, 0., 0.), (2000, 12., 90.)]);
        let kernel = crate::test_engine::kernel();
        let mut display = crate::display_mesh::DisplayMeshes::default();
        let view = View::new(doc.bodies(), &Default::default(), 1.);
        editor.toggle_play(&doc, 0.);
        for frame in 0..60 {
            editor.tick(f64::from(frame) / 30., 2000);
            let projection = crate::camera::project_scene_styled(
                doc.ids().zip(doc.bodies()),
                &kernel,
                &mut display,
                |id| editor.model_view(view, &doc, id),
                &[],
                None,
                false,
            );
            assert!(projection.triangle_count() > 12);
            display.end_frame();
        }
        assert_eq!(kernel.booleans(), 1);
    }

    #[test]
    fn playback_only_updates_pose_and_leaves_body_and_saved_keys_intact() {
        let body = Body::new([0.; 3], [12.; 3]).unwrap();
        let mut doc = Document::from_bodies(vec![body.clone()]);
        let id = doc.id_at(0).unwrap();
        let mut editor = Editor {
            open: true,
            ..Default::default()
        };
        editor.preset(&mut doc, id, &[(0, 0., 0.), (2000, 18., 0.)]);
        let saved = doc.animation().clone();
        let view = View::new(doc.bodies(), &Default::default(), 1.);
        editor.toggle_play(&doc, 4.);
        editor.tick(5., editor.length(&doc));
        assert_eq!(editor.playhead, 1000);
        assert_eq!(
            editor.model_view(view, &doc, id).project([0.; 3]),
            view.project([0., 0., 9.])
        );
        assert_eq!(doc.bodies(), &[body]);
        assert_eq!(doc.animation(), &saved);
        editor.tick(6., editor.length(&doc));
        assert!(!editor.animating());
        assert_eq!(editor.playhead, 2000);
    }
}
