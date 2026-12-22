//! Interactive template motion uses the same pose sampling as the animation timeline.
use crate::{animation, camera::View};
use cad_model::{AnimationKey, AnimationPose, Body, BodyId, Document, Point};
use glam::{DMat3, DQuat, DVec3, EulerRot};
use std::{collections::HashMap, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Motion {
    Slide {
        axis: Point,
        distance: f64,
    },
    Hinge {
        axis: Point,
        pivot: Point,
        degrees: f64,
    },
}

fn vector(words: &[&str]) -> Option<Point> {
    let [x, y, z] = words else { return None };
    let v = [x.parse().ok()?, y.parse().ok()?, z.parse().ok()?];
    let length = DVec3::from_array(v).length();
    (length.is_finite() && length > 1e-9).then(|| (DVec3::from_array(v) / length).to_array())
}

fn number(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn parse(line: &str) -> Option<(usize, Motion)> {
    let words: Vec<_> = line.split_whitespace().collect();
    let ["motion", id, rest @ ..] = words.as_slice() else {
        return None;
    };
    let id = id.strip_prefix('#')?.parse().ok()?;
    let motion = match rest {
        ["slide", x, y, z, distance] => Motion::Slide {
            axis: vector(&[x, y, z])?,
            distance: number(distance)?,
        },
        ["hinge", x, y, z, px, py, pz, degrees] => Motion::Hinge {
            axis: vector(&[x, y, z])?,
            pivot: [number(px)?, number(py)?, number(pz)?],
            degrees: number(degrees)?,
        },
        _ => return None,
    };
    Some((id, motion))
}

fn grid_drawers(doc: &Document) -> Vec<BodyId> {
    if !crate::gridhaus::is_gridhaus(doc) {
        return Vec::new();
    }
    // Use the same unambiguous slots as template resizing. A prefix-like
    // name and an unrelated animation track must not make a user body move.
    crate::gridhaus::template_ids(doc).unwrap_or_default().into_iter()
        .skip(1)
        .filter(|id| doc.animation().keys(*id).len() >= 9)
        .collect()
}

fn marked_ids(doc: &Document) -> Vec<BodyId> {
    let drawers = grid_drawers(doc);
    let explicit: Vec<_> = doc.params().iter().filter_map(|line| parse(line).map(|(id, _)| id)).collect();
    doc.ids().filter(|id| drawers.contains(id) || explicit.contains(&id.number())).collect()
}

fn keys(motion: Motion, centre: Point) -> Vec<AnimationKey> {
    (0..=60)
        .map(|frame| {
            let time_ms = frame * 1000 / 60;
            let t = f64::from(time_ms) / 1000.;
            let eased = t * t * (3. - 2. * t);
            let pose = match motion {
                Motion::Slide { axis, distance } => AnimationPose {
                    offset: axis.map(|v| v * distance * eased),
                    angles: [0.; 3],
                },
                Motion::Hinge {
                    axis,
                    pivot,
                    degrees,
                } => {
                    let rotation = DQuat::from_axis_angle(
                        DVec3::from_array(axis),
                        (degrees * eased).to_radians(),
                    );
                    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
                    let relative = DVec3::from_array(pivot) - DVec3::from_array(centre);
                    AnimationPose {
                        offset: (relative - rotation * relative).to_array(),
                        angles: [x, y, z].map(f64::to_degrees),
                    }
                }
            };
            AnimationKey { time_ms, pose }
        })
        .collect()
}

fn track(doc: &Document, id: BodyId, body: &Body) -> Option<(Vec<AnimationKey>, f64)> {
    if let Some((_, motion)) = doc
        .params()
        .iter()
        .filter_map(|line| parse(line))
        .find(|(n, _)| *n == id.number())
    {
        return Some((keys(motion, body.centre()), 0.));
    }
    if grid_drawers(doc).contains(&id) {
        // GRIDHAUS already saves its eased slide keys relative to the saved position.
        let keys: Vec<_> = doc
            .animation()
            .keys(id)
            .iter()
            .copied()
            .take_while(|key| key.time_ms <= 1000)
            .collect();
        // The saved solid is already at its selected opening. Find the point
        // on the sampled track whose translation relative to that solid is zero.
        let initial = zero_translation_time(&keys).unwrap_or(0.);
        return Some((keys, initial));
    }
    None
}

fn zero_translation_time(keys: &[AnimationKey]) -> Option<f64> {
    if let Some(key) = keys.iter().find(|key| key.pose.offset[1].abs() < 1e-9) {
        return Some(f64::from(key.time_ms) / 1000.);
    }
    keys.windows(2).find_map(|pair| {
        let [a, b] = pair else { return None };
        let (y0, y1) = (a.pose.offset[1], b.pose.offset[1]);
        if y0 * y1 >= 0. {
            return None;
        }
        let fraction = -y0 / (y1 - y0);
        Some((f64::from(a.time_ms) + fraction * f64::from(b.time_ms - a.time_ms)) / 1000.)
    })
}

struct Transition {
    body: Body,
    keys: Vec<AnimationKey>,
    from: f64,
    to: f64,
    started: Instant,
}

impl Transition {
    fn progress(&self, now: Instant) -> f64 {
        let distance = (now - self.started).as_secs_f64();
        if self.to > self.from {
            (self.from + distance).min(self.to)
        } else {
            (self.from - distance).max(self.to)
        }
    }
}

#[derive(Default)]
pub struct Player {
    active: HashMap<BodyId, Transition>,
}

impl Player {
    pub fn reset(&mut self) {
        self.active.clear();
    }

    pub fn toggle(&mut self, doc: &Document, id: BodyId, now: Instant) -> bool {
        let Some(index) = doc.index_of(id) else {
            return false;
        };
        let body = &doc.bodies()[index];
        let Some((keys, initial)) = track(doc, id, body) else {
            return false;
        };
        let (from, to) = match self.active.get(&id).filter(|t| t.body == *body) {
            Some(t) => (t.progress(now), if t.to == 1. { 0. } else { 1. }),
            None => (initial, if initial >= 0.5 { 0. } else { 1. }),
        };
        self.active.insert(
            id,
            Transition {
                body: body.clone(),
                keys,
                from,
                to,
                started: now,
            },
        );
        true
    }

    pub fn animating(&self, now: Instant) -> bool {
        self.active
            .values()
            .any(|t| (t.progress(now) - t.to).abs() > 1e-9)
    }

    pub fn view(&self, view: View, doc: &Document, id: BodyId, now: Instant) -> View {
        let Some(t) = self.active.get(&id) else {
            return view;
        };
        let Some(index) = doc.index_of(id) else {
            return view;
        };
        if doc.bodies()[index] != t.body {
            return view;
        }
        let pose = animation::pose_at(&t.keys, (t.progress(now) * 1000.).round() as u32);
        let [x, y, z] = pose.angles.map(f64::to_radians);
        let rotation = DQuat::from_euler(EulerRot::XYZ, x, y, z);
        let pivot = DVec3::from_array(t.body.centre());
        let shift = pivot + DVec3::from_array(pose.offset) - rotation * pivot;
        view.posed(DMat3::from_quat(rotation), shift)
    }

    pub fn ui(&mut self, ctx: &egui::Context, doc: &Document, at: egui::Pos2, now: Instant) {
        // Resolve the live canonical set once per frame rather than scanning
        // every body again for each candidate. Also stop displaying a prior
        // preview if its slot became missing or ambiguous.
        let ids = marked_ids(doc);
        self.active.retain(|id, _| ids.contains(id));
        if ids.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::new("template-motion"))
            .fixed_pos(at)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Open all").clicked() {
                            for &id in &ids {
                                self.set_open(doc, id, true, now);
                            }
                        }
                        if ui.button("Close all").clicked() {
                            for &id in &ids {
                                self.set_open(doc, id, false, now);
                            }
                        }
                    });
                });
            });
    }

    fn set_open(&mut self, doc: &Document, id: BodyId, open: bool, now: Instant) {
        let Some(index) = doc.index_of(id) else {
            return;
        };
        let body = &doc.bodies()[index];
        let Some((keys, initial)) = track(doc, id, body) else {
            return;
        };
        let from = self
            .active
            .get(&id)
            .filter(|t| t.body == *body)
            .map_or(initial, |t| t.progress(now));
        self.active.insert(
            id,
            Transition {
                body: body.clone(),
                keys,
                from,
                to: if open { 1. } else { 0. },
                started: now,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn slide_and_hinge_keep_their_axes() {
        assert!(parse("motion #1 slide 0 0 0 10").is_none());
        assert!(parse("motion #1 hinge 0 0 1 0 0 0 NaN").is_none());
        let (_, slide) = parse("motion #1 slide 0 -2 0 100").unwrap();
        let track = keys(slide, [0.; 3]);
        assert_eq!(animation::pose_at(&track, 1000).offset, [0., -100., 0.]);
        let (_, hinge) = parse("motion #1 hinge 0 0 1 0 0 0 90").unwrap();
        let track = keys(hinge, [10., 0., 0.]);
        let pose = animation::pose_at(&track, 1000);
        let [x, y, z] = pose.angles.map(f64::to_radians);
        let r = DQuat::from_euler(EulerRot::XYZ, x, y, z);
        let c = DVec3::new(10., 0., 0.);
        let transformed_hinge = c + DVec3::from_array(pose.offset) + r * -c;
        assert!(transformed_hinge.length() < 1e-9);
    }

    #[test]
    #[ignore]
    fn measure_motion_preview_cpu() {
        use crate::camera::Camera;
        use std::hint::black_box;
        let doc = crate::gridhaus::template();
        let view = View::new(doc.bodies(), &Camera::default(), 1.6);
        let id = doc.id_at(1).unwrap();
        let mut player = Player::default();
        let start = Instant::now();
        assert!(player.toggle(&doc, id, start));
        let timer = Instant::now();
        for _ in 0..1000 {
            for frame in 0..60 {
                let now = start + Duration::from_millis(frame * 1000 / 60);
                for body in doc.ids() {
                    black_box(player.view(view, &doc, body, now));
                }
            }
        }
        let per_frame = timer.elapsed().as_secs_f64() * 1000. / 60_000.;
        eprintln!("CPU pose transforms for {} bodies: {per_frame:.4} ms/frame", doc.ids().count());
    }

    #[test]
    fn saved_drawer_position_starts_without_a_jump() {
        let doc = crate::gridhaus::template();
        let id = doc.id_at(1).unwrap();
        let mut keys: Vec<_> = doc
            .animation()
            .keys(id)
            .iter()
            .copied()
            .take_while(|key| key.time_ms <= 1000)
            .collect();
        for key in &mut keys {
            key.pose.offset[1] += 0.37 * 134.;
        }
        let time = zero_translation_time(&keys).unwrap();
        let pose = animation::pose_at(&keys, (time * 1000.).round() as u32);
        assert!(pose.offset[1].abs() < 0.15, "offset {}", pose.offset[1]);
    }

    #[test]
    fn open_and_close_all_only_move_actual_gridhaus_drawers() {
        fn find(output: &egui::FullOutput, needle: &str) -> Option<egui::Pos2> {
            fn in_shape(shape: &egui::Shape, needle: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(text) if text.galley.job.text == needle =>
                        Some(text.pos + text.galley.size() / 2.),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| in_shape(s, needle)),
                    _ => None,
                }
            }
            output.shapes.iter().find_map(|s| in_shape(&s.shape, needle))
        }
        let mut doc = crate::gridhaus::template();
        let drawer = doc.id_at(1).unwrap();
        let prototype = doc.add_all(vec![Body::new([160., 0., 0.], [10.; 3]).unwrap()])[0];
        let mut info = doc.body_info(prototype);
        info.name = "GRIDHAUS drawer prototype".into();
        doc.set_body_info(prototype, info);
        for frame in 0..=8 {
            doc.animation_mut().set(prototype, AnimationKey {
                time_ms: frame * 125,
                pose: AnimationPose { offset: [0., -(frame as f64) * 10., 0.], angles: [0.; 3] },
            }).unwrap();
        }
        let animation = doc.animation().clone();
        let before = doc.bodies().to_vec();
        let depth = doc.history_depth();
        let ctx = egui::Context::default();
        let start = Instant::now();
        let mut player = Player::default();
        let frame = |player: &mut Player, doc: &Document, time: f64, events| {
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))),
                time: Some(time), events, ..Default::default()
            }, |ctx| {
                player.ui(ctx, doc, egui::pos2(20., 20.), start + Duration::from_secs_f64(time));
            })
        };
        let press = |pos, pressed| egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
        };
        frame(&mut player, &doc, 0., vec![]);
        let output = frame(&mut player, &doc, 0.5, vec![]);
        let open = find(&output, "Open all").expect("visible Open all button");
        frame(&mut player, &doc, 0.52, vec![egui::Event::PointerMoved(open), press(open, true)]);
        frame(&mut player, &doc, 0.54, vec![press(open, false)]);
        assert_eq!(player.active.get(&drawer).unwrap().to, 1.);
        assert!(!player.active.contains_key(&prototype), "unrelated prototype must not be an Open all target");
        let output = frame(&mut player, &doc, 2., vec![]);
        let close = find(&output, "Close all").expect("visible Close all button");
        frame(&mut player, &doc, 2.02, vec![egui::Event::PointerMoved(close), press(close, true)]);
        frame(&mut player, &doc, 2.04, vec![press(close, false)]);
        assert_eq!(player.active.get(&drawer).unwrap().to, 0.);
        assert!(!player.active.contains_key(&prototype));
        assert!(!player.toggle(&doc, prototype, start + Duration::from_secs(4)));
        assert_eq!(doc.animation(), &animation);
        assert_eq!(doc.bodies(), before);
        assert_eq!(doc.history_depth(), depth);

        // A duplicate canonical name is ambiguous. Retain the deliberate
        // explicit motion marker path even if canonical discovery is refused.
        let mut info = doc.body_info(prototype);
        info.name = "GRIDHAUS drawer 1".into();
        doc.set_body_info(prototype, info);
        frame(&mut player, &doc, 4.5, vec![]);
        assert!(player.active.is_empty(), "ambiguous slots also stop an existing preview");
        assert!(marked_ids(&doc).is_empty());
        assert!(!player.toggle(&doc, drawer, start + Duration::from_secs(5)));
        let mut lines = doc.params().to_vec();
        lines.push(format!("motion #{} slide 1 0 0 20", prototype.number()));
        doc.set_params(lines);
        assert_eq!(marked_ids(&doc), vec![prototype]);
        assert!(player.toggle(&doc, prototype, start + Duration::from_secs(5)));
        assert!(!player.toggle(&doc, drawer, start + Duration::from_secs(5)));
        // Missing canonical slot also refuses implicit preview, even with
        // valid independent user animation keys and explicit markers.
        for id in [drawer, prototype] {
            let mut info = doc.body_info(id);
            info.name = format!("Custom part {}", id.number());
            doc.set_body_info(id, info);
        }
        assert_eq!(marked_ids(&doc), vec![prototype]);
        assert!(!player.toggle(&doc, drawer, start + Duration::from_secs(6)));
        assert_eq!(doc.animation(), &animation);
        assert_eq!(doc.history_depth(), depth);
    }

    #[test]
    fn toggling_reverses_without_changing_geometry() {
        let body = Body::new([0.; 3], [10.; 3]).unwrap();
        let mut doc = Document::from_bodies(vec![body.clone()]);
        doc.set_params(vec!["motion #0 slide 0 -1 0 50".into()]);
        let id = doc.id_at(0).unwrap();
        let mut player = Player::default();
        let now = Instant::now();
        assert!(player.toggle(&doc, id, now));
        let halfway = now + Duration::from_millis(500);
        assert!(player.toggle(&doc, id, halfway));
        assert!(!player.animating(halfway + Duration::from_millis(500)));
        assert_eq!(doc.bodies(), &[body]);
    }
}

#[cfg(test)]
fn hinged_door() -> Document {
    use cad_model::{BooleanOp, Feature};
    let frame = Body::extrude_rectangle([0., 0., 0.], 120., 12., 80.)
        .unwrap()
        .with_feature(Feature::Boolean {
            op: BooleanOp::Subtract,
            body: Box::new(Body::extrude_rectangle([6., -1., 6.], 108., 14., 68.).unwrap()),
        })
        .unwrap();
    let door = Body::extrude_rectangle([6.3, 0., 6.3], 107.4, 6., 67.4).unwrap();
    let mut doc = Document::from_bodies(vec![frame, door]);
    let ids: Vec<_> = doc.ids().collect();
    for (id, name) in ids.into_iter().zip(["Door frame", "Hinged door"]) {
        let mut info = doc.body_info(id);
        info.name = name.into();
        doc.set_body_info(id, info);
    }
    doc.set_params(vec![
        "template | Hinged door | Click the door or use Open all to preview its swing.".into(),
        "motion #1 hinge 0 0 1 6.3 0 40 -100".into(),
    ]);
    doc
}

#[cfg(test)]
#[test]
#[ignore]
fn write_hinged_door() {
    let mut bytes = Vec::new();
    cad_io::encode(&hinged_door(), &mut bytes).unwrap();
    std::fs::write(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../templates/hinged-door.cadscene"
        ),
        bytes,
    )
    .unwrap();
}

#[cfg(test)]
#[test]
fn hinged_door_round_trips_and_evaluates() {
    let mut bytes = Vec::new();
    cad_io::encode(&hinged_door(), &mut bytes).unwrap();
    let doc = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
    let kernel = cad_occt::OcctKernel::default();
    for body in doc.bodies() {
        assert!(
            kernel
                .evaluate(body)
                .as_ref()
                .as_ref()
                .unwrap()
                .facts
                .volume
                > 0.
        );
    }
    let ids: Vec<_> = doc.ids().collect();
    let mut player = Player::default();
    assert!(!player.toggle(&doc, ids[0], Instant::now()));
    assert!(player.toggle(&doc, ids[1], Instant::now()));
}
