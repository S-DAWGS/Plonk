//! The gizmo: handles you drag in the viewport.
//! - Move: an arrow per axis, plus a square per plane that slides along two axes.
//! - Rotate: a ring per axis. Drag around it to turn, in 15° steps (Shift: free).
//! - Fillet and chamfer: a size handle on the edge. Drag it to grow or shrink the
//!   round, and the preview follows.
use super::*;

/// The largest fillet or chamfer size, up to `upper` mm, that the engine builds on
/// all `edges` of `base` together, found by bisection to 1e-7 mm. Each try is a
/// full build with the same checks as applying it. `None` when not even a tiny
/// size works.
pub(super) fn largest_round(
    plop: &dyn Plop,
    base: &Body,
    edges: &[[Point; 3]],
    bevel: bool,
    upper: f64,
) -> Option<f64> {
    let works = |size: f64| {
        base.drawn()
            .with_feature(Feature::Round {
                edges: edges.to_vec(),
                size,
                bevel,
            })
            .is_ok_and(|body| plop.check(&body).is_ok())
    };
    if !upper.is_finite() || upper <= 0. {
        return None;
    }
    if works(upper) {
        return Some(upper);
    }
    let (mut low, mut high) = (0., upper);
    while high - low > 1e-7 {
        let mid = 0.5 * (low + high);
        if works(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    (low > 0. && works(low)).then_some(low)
}

/// A handle of the gizmo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Grip {
    /// Move arrow along a world axis.
    Arrow(usize),
    /// Move square: slides in the plane across this axis.
    Square(usize),
    /// Turn ring about this axis.
    Ring(usize),
    /// Fillet radius or chamfer distance.
    Size,
}

/// A gizmo handle being dragged, with what it needs to turn cursor movement into
/// millimetres or degrees.
#[derive(Clone, Copy, Debug)]
pub(super) enum GripDrag {
    Arrow {
        axis: usize,
        anchor: [f32; 2],
        /// Clip-space cursor movement per millimetre along the axis.
        per_mm: [f32; 2],
        start: f64,
    },
    Square {
        axis: usize,
        /// Where the cursor met the square's plane when the drag began.
        from: Point,
        start: Point,
    },
    Ring {
        axis: usize,
        centre: Point,
        /// The cursor's angle around the ring at the last move, and how far it has
        /// gone round since the press (can pass 360°).
        last: f64,
        turned: f64,
        start: f64,
    },
    Size {
        anchor: [f32; 2],
        per_mm: [f32; 2],
        start: f64,
        /// The largest size Open CASCADE accepts on these edges, checked once at
        /// the press so the drag never goes past it.
        cap: Option<f64>,
    },
}

impl GripDrag {
    fn grip(self) -> Grip {
        match self {
            Self::Arrow { axis, .. } => Grip::Arrow(axis),
            Self::Square { axis, .. } => Grip::Square(axis),
            Self::Ring { axis, .. } => Grip::Ring(axis),
            Self::Size { .. } => Grip::Size,
        }
    }
}

/// The move squares sit between these fractions of the arrow length.
const SQUARE: (f64, f64) = (0.22, 0.4);
/// Ring drags snap to this many degrees.
const SNAP_DEGREES: f64 = 15.;
const LIT: Color32 = Color32::from_rgb(255, 214, 92);

fn unit(axis: usize) -> Point {
    let mut n = [0.; 3];
    n[axis] = 1.;
    n
}

/// The two axes spanning the plane across `axis`, in turning order (so a positive
/// angle goes from the first towards the second).
fn across(axis: usize) -> (usize, usize) {
    ((axis + 1) % 3, (axis + 2) % 3)
}

fn square_corners(centre: Point, length: f64, axis: usize) -> [Point; 4] {
    let (u, v) = across(axis);
    let (near, far) = (SQUARE.0 * length, SQUARE.1 * length);
    [(near, near), (far, near), (far, far), (near, far)].map(|(a, b)| {
        let mut p = centre;
        p[u] += a;
        p[v] += b;
        p
    })
}

fn ring_points(centre: Point, length: f64, axis: usize) -> Vec<Point> {
    let (u, v) = across(axis);
    (0..=64)
        .map(|k| {
            let t = k as f64 / 64. * std::f64::consts::TAU;
            let mut p = centre;
            p[u] += length * t.cos();
            p[v] += length * t.sin();
            p
        })
        .collect()
}

/// Angle of `p` around `centre` in the plane across `axis`, in degrees.
fn angle_in(axis: usize, centre: Point, p: Point) -> f64 {
    let (u, v) = across(axis);
    (p[v] - centre[v]).atan2(p[u] - centre[u]).to_degrees()
}

/// Screen distance from `c` to the segment `a`–`b`, only from fraction `from` on.
fn segment_distance(c: [f32; 2], a: [f32; 2], b: [f32; 2], from: f32) -> f32 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if len2 > 0. {
        (((c[0] - a[0]) * ab[0] + (c[1] - a[1]) * ab[1]) / len2).clamp(from, 1.)
    } else {
        0.
    };
    (c[0] - a[0] - ab[0] * t).hypot(c[1] - a[1] - ab[1] * t)
}

/// Inside a convex quad on screen (either winding). Edge-on quads never are.
fn inside_quad(c: [f32; 2], quad: &[[f32; 2]; 4]) -> bool {
    let cross = |a: [f32; 2], b: [f32; 2], p: [f32; 2]| {
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    let area: f32 = (0..4)
        .map(|i| cross(quad[0], quad[i], quad[(i + 1) % 4]))
        .sum();
    if area.abs() < 40. {
        return false;
    }
    (0..4).all(|i| cross(quad[i], quad[(i + 1) % 4], c) * area.signum() >= 0.)
}

impl Modeling {
    /// The fillet size handle: the edge's middle, the handle, and the way into the
    /// body (dragging that way grows the round).
    pub(super) fn size_handle(&self, doc: &Document) -> Option<(Point, Point, Point)> {
        let Tool::Fillet { edge, .. } = self.tool else {
            return None;
        };
        let body = &doc.bodies()[doc.index_of(edge.id)?];
        let mid = glam::DVec3::from_array(edge.mid);
        let mut inward = glam::DVec3::from_array(body.centre()) - mid;
        // Straight across the edge, not along it.
        let along = glam::DVec3::from_array(edge.end) - glam::DVec3::from_array(edge.start);
        if let Some(along) = along.try_normalize() {
            inward -= along * inward.dot(along);
        }
        let inward = inward.try_normalize()?;
        // Far enough out to grab even when the round is tiny.
        let handle = mid + inward * (1.5 * self.size()).max(5.);
        Some((edge.mid, handle.to_array(), inward.to_array()))
    }

    /// The gizmo handle under the cursor, if any.
    pub(super) fn grip_at(
        &self,
        pos: [f32; 2],
        view: View,
        doc: &Document,
        viewport: [f32; 2],
        threshold_px: f32,
    ) -> Option<Grip> {
        let px = |p: Point| {
            let [x, y, _] = view.project(p);
            [x * viewport[0] * 0.5, y * viewport[1] * 0.5]
        };
        let cursor = [pos[0] * viewport[0] * 0.5, pos[1] * viewport[1] * 0.5];
        let reach = threshold_px.max(8.);
        match self.tool {
            Tool::Fillet { .. } => {
                let (_, handle, _) = self.size_handle(doc)?;
                let h = px(handle);
                ((h[0] - cursor[0]).hypot(h[1] - cursor[1]) <= reach + 4.).then_some(Grip::Size)
            }
            Tool::Move { .. } => {
                let (centre, length) = self.arrows(doc)?;
                if let Some(axis) = (0..3).find(|&axis| {
                    inside_quad(cursor, &square_corners(centre, length, axis).map(px))
                }) {
                    return Some(Grip::Square(axis));
                }
                let a = px(centre);
                (0..3)
                    .filter_map(|axis| {
                        let mut tip = centre;
                        tip[axis] += length;
                        let b = px(tip);
                        if (b[0] - a[0]).hypot(b[1] - a[1]) < 4. {
                            return None;
                        }
                        let d = segment_distance(cursor, a, b, 0.15);
                        (d <= reach).then_some((axis, d))
                    })
                    .min_by(|x, y| x.1.total_cmp(&y.1))
                    .map(|(axis, _)| Grip::Arrow(axis))
            }
            Tool::Rotate { .. } => {
                let (centre, length) = self.arrows(doc)?;
                (0..3)
                    .filter_map(|axis| {
                        let ring: Vec<_> = ring_points(centre, length, axis)
                            .into_iter()
                            .map(px)
                            .collect();
                        let d = ring
                            .windows(2)
                            .map(|w| segment_distance(cursor, w[0], w[1], 0.))
                            .fold(f32::INFINITY, f32::min);
                        (d <= reach).then_some((axis, d))
                    })
                    .min_by(|x, y| x.1.total_cmp(&y.1))
                    .map(|(axis, _)| Grip::Ring(axis))
            }
            _ => None,
        }
    }

    /// Start dragging the handle under the cursor. True when the press was used.
    pub(super) fn begin_grip(
        &mut self,
        pos: [f32; 2],
        view: View,
        doc: &Document,
        kernel: &dyn Plop,
    ) -> bool {
        let Some(grip) = self.grip_hover else {
            return false;
        };
        // Clip-space movement per millimetre from `at` along `direction`.
        let per_mm = |at: Point, direction: Point| {
            let ahead = [0, 1, 2].map(|i| at[i] + direction[i]);
            let (a, b) = (view.project(at), view.project(ahead));
            let d = [b[0] - a[0], b[1] - a[1]];
            (d[0].hypot(d[1]) > 1e-4).then_some(d)
        };
        let drag = match (grip, self.tool) {
            (Grip::Arrow(axis), Tool::Move { offset, .. }) => {
                let Some((centre, _)) = self.arrows(doc) else {
                    return false;
                };
                let Some(per_mm) = per_mm(centre, unit(axis)) else {
                    self.error = Some("That arrow points straight at you. Orbit a little.".into());
                    return true;
                };
                GripDrag::Arrow {
                    axis,
                    anchor: pos,
                    per_mm,
                    start: offset[axis],
                }
            }
            (Grip::Square(axis), Tool::Move { offset, .. }) => {
                let Some((centre, _)) = self.arrows(doc) else {
                    return false;
                };
                let Some(from) = view.on_plane(pos, centre, unit(axis)) else {
                    return false;
                };
                GripDrag::Square {
                    axis,
                    from,
                    start: offset,
                }
            }
            (
                Grip::Ring(axis),
                Tool::Rotate {
                    id,
                    axis: current,
                    angle,
                },
            ) => {
                let Some((centre, _)) = self.arrows(doc) else {
                    return false;
                };
                let Some(from) = view.on_plane(pos, centre, unit(axis)) else {
                    self.error = Some("That ring is edge-on. Orbit a little.".into());
                    return true;
                };
                // Switching rings starts a fresh turn about the new axis.
                let start = if axis == current { angle } else { 0. };
                self.tool = Tool::Rotate {
                    id,
                    axis,
                    angle: start,
                };
                GripDrag::Ring {
                    axis,
                    centre,
                    last: angle_in(axis, centre, from),
                    turned: 0.,
                    start,
                }
            }
            (Grip::Size, Tool::Fillet { .. }) => {
                let Some((_, handle, inward)) = self.size_handle(doc) else {
                    return false;
                };
                let Some(towards) = per_mm(handle, inward) else {
                    self.error = Some("The handle points straight at you. Orbit a little.".into());
                    return true;
                };
                GripDrag::Size {
                    anchor: pos,
                    per_mm: self.unforeshortened(view, handle, towards),
                    start: self.size(),
                    cap: self.largest_size(doc, kernel),
                }
            }
            _ => return false,
        };
        self.grip_drag = Some(drag);
        self.status = None;
        true
    }

    /// Follow the cursor with the handle being dragged. True while dragging one.
    pub(super) fn drag_grip(&mut self, pos: [f32; 2], view: View) -> bool {
        let snap = self.snap;
        let Some(drag) = &mut self.grip_drag else {
            return false;
        };
        let along = |anchor: [f32; 2], p: [f32; 2]| {
            let d = [pos[0] - anchor[0], pos[1] - anchor[1]];
            f64::from((d[0] * p[0] + d[1] * p[1]) / (p[0] * p[0] + p[1] * p[1]))
        };
        let mut size = None;
        match (drag, &mut self.tool) {
            (
                GripDrag::Arrow {
                    axis,
                    anchor,
                    per_mm,
                    start,
                },
                Tool::Move { offset, .. },
            ) => offset[*axis] = *start + snap.apply(along(*anchor, *per_mm)),
            (GripDrag::Square { axis, from, start }, Tool::Move { offset, .. }) => {
                if let Some(p) = view.on_plane(pos, *from, unit(*axis)) {
                    let (u, v) = across(*axis);
                    for i in [u, v] {
                        offset[i] = start[i] + snap.apply(p[i] - from[i]);
                    }
                }
            }
            (
                GripDrag::Ring {
                    axis,
                    centre,
                    last,
                    turned,
                    start,
                },
                Tool::Rotate { angle, .. },
            ) => {
                if let Some(p) = view.on_plane(pos, *centre, unit(*axis)) {
                    let now = angle_in(*axis, *centre, p);
                    // The short way round since the last move, so 179° → -179° is 2°.
                    *turned += (now - *last + 180.).rem_euclid(360.) - 180.;
                    *last = now;
                    let step = if snap.active() { SNAP_DEGREES } else { 0.1 };
                    *angle = *start + (*turned / step).round() * step;
                }
            }
            (
                GripDrag::Size {
                    anchor,
                    per_mm,
                    start,
                    cap,
                },
                Tool::Fillet { .. },
            ) => {
                // Rounds are small: snap no coarser than half a millimetre.
                let fine = Snap {
                    step: snap.step.min(0.5),
                    ..snap
                };
                let wanted = fine.apply(*start + along(*anchor, *per_mm)).max(0.1);
                size = Some(cap.map_or(wanted, |cap| wanted.min(cap)));
            }
            _ => {}
        }
        if let Some(size) = size {
            *self.size_mut() = size;
            self.max_applied = None;
        }
        true
    }

    /// A drag direction on screen (`towards`, clip space per mm) rescaled so one
    /// millimetre is as long as it would be lying flat to the screen. Directions
    /// pointing into the screen look short, and would otherwise make the handle
    /// jump many millimetres per pixel.
    fn unforeshortened(&self, view: View, at: Point, towards: [f32; 2]) -> [f32; 2] {
        let (viewport, _) = self.reach;
        let half = [viewport[0].max(1.) * 0.5, viewport[1].max(1.) * 0.5];
        let a = view.project(at);
        // Longest on-screen millimetre of the three world axes: close to the true
        // screen scale at this depth.
        let scale = (0..3)
            .map(|axis| {
                let b = view.project([0, 1, 2].map(|i| at[i] + unit(axis)[i]));
                ((b[0] - a[0]) * half[0]).hypot((b[1] - a[1]) * half[1])
            })
            .fold(0., f32::max);
        let d = [towards[0] * half[0], towards[1] * half[1]];
        let length = d[0].hypot(d[1]);
        [
            d[0] / length * scale / half[0],
            d[1] / length * scale / half[1],
        ]
    }

    /// The largest fillet or chamfer size the kernel accepts on the chosen edges.
    fn largest_size(&self, doc: &Document, kernel: &dyn Plop) -> Option<f64> {
        let (id, edges) = self.fillet_edges()?;
        let body = &doc.bodies()[doc.index_of(id)?];
        let (low, high) = body.bounds();
        let upper = (0..3).map(|i| high[i] - low[i]).fold(0., f64::max);
        largest_round(kernel, body, &edges, self.chamfer, upper)
    }

    /// The handle to draw lit: the one held, else the one under the cursor.
    fn lit_grip(&self) -> Option<Grip> {
        self.grip_drag.map(GripDrag::grip).or(self.grip_hover)
    }

    /// Draw the gizmo for the active tool.
    pub(super) fn gizmo_overlay(
        &self,
        painter: &egui::Painter,
        screen: &dyn Fn(Point) -> Pos2,
        doc: &Document,
    ) {
        let lit = self.lit_grip();
        if let Some((mid, handle, _)) = self.size_handle(doc) {
            let colour = if lit == Some(Grip::Size) {
                LIT
            } else {
                Color32::from_rgb(255, 120, 40)
            };
            let (a, b) = (screen(mid), screen(handle));
            painter.line_segment([a, b], Stroke::new(1.5, colour));
            painter.circle(b, 6., colour, Stroke::new(1.5, Color32::WHITE));
            return;
        }
        let Some((centre, length)) = self.arrows(doc) else {
            return;
        };
        let at = screen(centre);
        match self.tool {
            Tool::Move { .. } => {
                for (axis, &plain) in AXIS_COLOURS.iter().enumerate() {
                    let quad = square_corners(centre, length, axis).map(screen);
                    let on = lit == Some(Grip::Square(axis));
                    let colour = if on { LIT } else { plain };
                    painter.add(egui::Shape::convex_polygon(
                        quad.to_vec(),
                        colour.gamma_multiply(if on { 0.55 } else { 0.25 }),
                        Stroke::new(1.5, colour),
                    ));
                }
                for axis in 0..3 {
                    let mut tip = centre;
                    tip[axis] += length;
                    let end = screen(tip);
                    if (end - at).length() < 4. {
                        continue;
                    }
                    let on = lit == Some(Grip::Arrow(axis));
                    let colour = if on { LIT } else { AXIS_COLOURS[axis] };
                    let dir = (end - at).normalized();
                    let side = egui::vec2(-dir.y, dir.x) * 6.;
                    painter.line_segment(
                        [at, end - dir * 10.],
                        Stroke::new(if on { 4. } else { 2.5 }, colour),
                    );
                    painter.add(egui::Shape::convex_polygon(
                        vec![end, end - dir * 14. + side, end - dir * 14. - side],
                        colour,
                        Stroke::NONE,
                    ));
                    painter.text(
                        end + dir * 10.,
                        egui::Align2::CENTER_CENTER,
                        AXES[axis],
                        egui::FontId::proportional(12.),
                        colour,
                    );
                }
                painter.circle_filled(at, 4., Color32::from_gray(230));
            }
            Tool::Rotate { axis: chosen, .. } => {
                for axis in 0..3 {
                    let points: Vec<Pos2> = ring_points(centre, length, axis)
                        .into_iter()
                        .map(screen)
                        .collect();
                    let on = lit == Some(Grip::Ring(axis));
                    let colour = if on { LIT } else { AXIS_COLOURS[axis] };
                    let width = match (on, axis == chosen) {
                        (true, _) => 4.,
                        (false, true) => 2.5,
                        (false, false) => 1.5,
                    };
                    let faded = if on || axis == chosen {
                        colour
                    } else {
                        colour.gamma_multiply(0.6)
                    };
                    painter.add(egui::Shape::line(points.clone(), Stroke::new(width, faded)));
                    if axis == chosen {
                        // Arrowhead at a quarter turn, pointing the positive way.
                        let (a, b) = (points[14], points[16]);
                        if (b - a).length() > 1. {
                            let dir = (b - a).normalized();
                            let side = egui::vec2(-dir.y, dir.x) * 6.;
                            painter.add(egui::Shape::convex_polygon(
                                vec![b + dir * 6., b - dir * 8. + side, b - dir * 8. - side],
                                colour,
                                Stroke::NONE,
                            ));
                        }
                        let mut tip = centre;
                        tip[axis] += length;
                        painter.line_segment([at, screen(tip)], Stroke::new(1.5, colour));
                        painter.text(
                            screen(tip),
                            egui::Align2::LEFT_BOTTOM,
                            format!("  {}", AXES[axis]),
                            egui::FontId::proportional(12.),
                            colour,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_angles_turn_the_right_hand_way() {
        // About Z, X turns towards Y; about X, Y towards Z; about Y, Z towards X.
        let c = [0.; 3];
        assert!((angle_in(2, c, [0., 1., 0.]) - 90.).abs() < 1e-9);
        assert!((angle_in(0, c, [0., 0., 1.]) - 90.).abs() < 1e-9);
        assert!((angle_in(1, c, [1., 0., 0.]) - 90.).abs() < 1e-9);
    }

    #[test]
    fn quads_contain_their_middle_but_not_outside_points() {
        let quad = [[0., 0.], [10., 0.], [10., 10.], [0., 10.]];
        assert!(inside_quad([5., 5.], &quad));
        let mut backwards = quad;
        backwards.reverse();
        assert!(inside_quad([5., 5.], &backwards));
        assert!(!inside_quad([15., 5.], &quad));
        // Edge-on: no area, never inside.
        assert!(!inside_quad(
            [5., 0.],
            &[[0., 0.], [10., 0.], [10., 0.], [0., 0.]]
        ));
    }

    use crate::camera::{project_bodies, Camera};

    /// An engine that builds a round only up to 3 mm, like a kernel that fails on big ones.
    struct Limit3;
    impl Plop for Limit3 {
        fn mesh(&self, body: &Body) -> Result<std::rc::Rc<cad_model::Mesh>, String> {
            for feature in body.features() {
                if let Feature::Round { size, .. } = feature {
                    if *size > 3. {
                        return Err("too big".into());
                    }
                }
            }
            Ok(std::rc::Rc::new(cad_model::Tessellator::tessellate(&cad_model::BoxKernel, body)))
        }
        fn facts(&self, _: &Body) -> Result<cad_plop::Facts, String> {
            Err("unused".into())
        }
        fn edges(&self, _: &Body) -> Result<Vec<cad_plop::Edge>, String> {
            Ok(vec![])
        }
    }

    #[test]
    fn largest_round_asks_the_engine_and_finds_its_limit() {
        let block = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap();
        let edge = [[0., 0., 8.], [20., 0., 8.], [10., 0., 8.]];
        let found = largest_round(&Limit3, &block, &[edge], false, 8.).unwrap();
        assert!((found - 3.).abs() < 1e-6, "{found}");
        // When the cap already works it is returned as is.
        assert_eq!(largest_round(&Limit3, &block, &[edge], false, 2.), Some(2.));
        // A bad cap gives nothing.
        assert_eq!(largest_round(&Limit3, &block, &[edge], false, 0.), None);
    }

    const VIEWPORT: [f32; 2] = [1500., 1000.];

    fn at(view: View, p: Point) -> [f32; 2] {
        let [x, y, _] = view.project(p);
        [x, y]
    }

    fn block() -> (Document, OcctKernel, View, Projection, BodyId) {
        let kernel = crate::test_engine::kernel();
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap());
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = project_bodies(doc.ids().zip(doc.bodies()), &kernel, view, None);
        let id = doc.id_at(0).unwrap();
        (doc, kernel, view, shown, id)
    }

    fn shifted(p: Point, by: Point) -> Point {
        [0, 1, 2].map(|i| p[i] + by[i])
    }

    #[test]
    fn dragging_a_square_moves_along_two_axes() {
        let (mut doc, kernel, view, shown, id) = block();
        let mut model = Modeling::default();
        model.move_body(Some(id));
        let (centre, length) = model.arrows(&doc).unwrap();
        let middle = 0.5 * (SQUARE.0 + SQUARE.1) * length;
        let grab = shifted(centre, [middle, middle, 0.]);
        model.hover(at(view, grab), view, &shown, &doc, &kernel, VIEWPORT, 10.);
        assert_eq!(model.grip_hover, Some(Grip::Square(2)));
        assert!(model.grabs());
        model.press(at(view, grab), view, &shown, &mut doc, &kernel);
        model.motion(at(view, shifted(grab, [5., 3., 0.])), view);
        assert!(model.dragging());
        assert_eq!(model.readout(&doc).as_deref(), Some("Move (5, 3, 0) mm"));
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert_eq!(doc.bodies()[0].centre(), [15., 8., 4.]);
        assert!(!model.dragging());
    }

    #[test]
    fn dragging_a_ring_turns_in_snapped_steps() {
        let (mut doc, kernel, view, shown, id) = block();
        let mut model = Modeling::default();
        model.rotate_body(Some(id));
        let (centre, length) = model.arrows(&doc).unwrap();
        let on_ring = |degrees: f64| {
            let t = degrees.to_radians();
            shifted(centre, [length * t.cos(), length * t.sin(), 0.])
        };
        model.hover(
            at(view, on_ring(45.)),
            view,
            &shown,
            &doc,
            &kernel,
            VIEWPORT,
            10.,
        );
        assert_eq!(model.grip_hover, Some(Grip::Ring(2)));
        model.press(at(view, on_ring(45.)), view, &shown, &mut doc, &kernel);
        // Round past the half-way wrap at 180° to 220°: 175° turned, snapped to 180°.
        for degrees in [90., 160., 200., 220.] {
            model.motion(at(view, on_ring(degrees)), view);
        }
        let Tool::Rotate { axis, angle, .. } = model.tool else {
            panic!("still rotating");
        };
        assert_eq!((axis, angle), (2, 180.));
        // Shift turns freely.
        model.snap.shift = true;
        model.motion(at(view, on_ring(212.)), view);
        let Tool::Rotate { angle, .. } = model.tool else {
            panic!("still rotating");
        };
        assert!((angle - 167.).abs() < 0.2, "{angle}");
    }

    #[test]
    fn the_fillet_handle_sets_the_size_and_enter_applies_it() {
        let (mut doc, kernel, view, shown, id) = block();
        let mut model = Modeling::default();
        model.fillet();
        // A vertical edge: at x = 20, y = 0.
        let solid = kernel.evaluate(&doc.bodies()[0]);
        let edges = &solid.as_ref().as_ref().unwrap().edges;
        let index = edges
            .iter()
            .position(|e| {
                e.points
                    .iter()
                    .all(|p| (p[0] - 20.).abs() < 1e-6 && p[1].abs() < 1e-6)
            })
            .unwrap();
        model.use_selected_edges(
            &doc,
            &kernel,
            &[crate::selection::EdgeHit { body: id, index }],
        );
        let (_, handle, _) = model.size_handle(&doc).unwrap();
        model.hover(at(view, handle), view, &shown, &doc, &kernel, VIEWPORT, 10.);
        assert_eq!(model.grip_hover, Some(Grip::Size));
        model.press(at(view, handle), view, &shown, &mut doc, &kernel);
        let Some(GripDrag::Size { anchor, per_mm, .. }) = model.grip_drag else {
            panic!("dragging the size handle");
        };
        model.motion(
            [anchor[0] + 2. * per_mm[0], anchor[1] + 2. * per_mm[1]],
            view,
        );
        assert_eq!(model.radius, 3.);
        // Far past what fits: held at the largest round the kernel accepts.
        model.motion(
            [anchor[0] + 50. * per_mm[0], anchor[1] + 50. * per_mm[1]],
            view,
        );
        assert!(model.radius < 10. && model.radius > 3., "{}", model.radius);
        // Letting go keeps the tool open with the new size; nothing is applied yet.
        model.commit(&mut doc, &kernel);
        assert!(matches!(model.tool, Tool::Fillet { .. }));
        assert_eq!(doc.history_depth(), 1);
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert_eq!(doc.history_depth(), 2);
    }

    #[test]
    fn a_box_of_edges_becomes_one_fillet() {
        let (doc, kernel, view, shown, _) = block();
        let hits =
            crate::selection::edges_in_box([-1., -1.], [1., 1.], view, &shown, &doc, &kernel);
        // A block shows 9 of its 12 edges from a corner; the 3 behind are left out.
        assert_eq!(hits.len(), 9, "{hits:?}");
        let mut model = Modeling::default();
        model.fillet();
        model.use_selected_edges(&doc, &kernel, &hits);
        assert!(matches!(model.tool, Tool::Fillet { .. }));
        assert_eq!(model.more_edges.len(), 8);
    }
}
