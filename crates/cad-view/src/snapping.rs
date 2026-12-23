//! Snapping to existing geometry: edge end points, edge midpoints and the centres of
//! circular edges, plus alignment guides. All points come from the engine's edges.
use crate::{camera::View, modeling::Snap};
use cad_model::{Curve, Document, FaceId, Mesh, Point, Surface};
use cad_plop::{EdgeKind, Plop};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapKind {
    Endpoint,
    Midpoint,
    Centre,
    FaceCentre,
}

impl SnapKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Endpoint => "endpoint",
            Self::Midpoint => "midpoint",
            Self::Centre => "centre",
            Self::FaceCentre => "face centre",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub point: Point,
    pub kind: SnapKind,
}

/// Result of snapping one cursor position onto a plane.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapped {
    pub point: Point,
    /// Set when the cursor jumped onto a target point.
    pub kind: Option<SnapKind>,
    /// Dotted alignment guides, from the target to the snapped point.
    pub guides: Vec<(Point, Point)>,
}

/// Snap targets of every body, from the engine's edges.
pub fn targets(doc: &Document, kernel: &dyn Plop) -> Vec<Target> {
    targets_with_access(doc, kernel, false)
}

/// Direct construction picks use only visible, unlocked, evaluated geometry.
/// Ordinary measurement/sketch snapping retain their established behavior.
pub(crate) fn editable_targets(doc: &Document, kernel: &dyn Plop) -> Vec<Target> {
    targets_with_access(doc, kernel, true)
}

fn targets_with_access(doc: &Document, kernel: &dyn Plop, editable_only: bool) -> Vec<Target> {
    let mut out = Vec::new();
    // Hidden bodies and sketches offer no snap points.
    let shown: Vec<_> = doc
        .ids()
        .zip(doc.bodies())
        .filter(|(id, _)| doc.is_body_shown(*id) && (!editable_only || !doc.is_body_locked(*id)))
        .map(|(_, b)| b)
        .collect();
    for body in shown.iter().copied() {
        let Ok(edges) = kernel.edges(body) else {
            continue;
        };
        if editable_only && !kernel.facts(body).is_ok_and(|f| f.valid) { continue; }
        for edge in &edges {
            let points = &edge.points;
            let (first, last) = (points[0], points[points.len() - 1]);
            match edge.kind {
                EdgeKind::Line => {
                    out.push(Target {
                        point: first,
                        kind: SnapKind::Endpoint,
                    });
                    out.push(Target {
                        point: last,
                        kind: SnapKind::Endpoint,
                    });
                    out.push(Target {
                        point: [0, 1, 2].map(|i| 0.5 * (first[i] + last[i])),
                        kind: SnapKind::Midpoint,
                    });
                }
                EdgeKind::Circle => {
                    let n = points.len();
                    let closed = distance(first, last) < 1e-9;
                    let (a, b, c) = if closed {
                        (points[0], points[n / 3], points[2 * n / 3])
                    } else {
                        out.push(Target {
                            point: first,
                            kind: SnapKind::Endpoint,
                        });
                        out.push(Target {
                            point: last,
                            kind: SnapKind::Endpoint,
                        });
                        (first, points[n / 2], last)
                    };
                    if let Some(centre) = circumcentre(a, b, c) {
                        out.push(Target {
                            point: centre,
                            kind: SnapKind::Centre,
                        });
                    }
                }
                EdgeKind::Other => {
                    out.push(Target {
                        point: first,
                        kind: SnapKind::Endpoint,
                    });
                    out.push(Target {
                        point: last,
                        kind: SnapKind::Endpoint,
                    });
                }
            }
        }
    }
    // The middle of every flat face (centre of its bounding box).
    for body in shown.iter().copied() {
        let Ok(mesh) = kernel.mesh(body) else {
            continue;
        };
        if editable_only && !kernel.facts(body).is_ok_and(|f| f.valid) { continue; }
        for (face, surface) in mesh.faces.iter().enumerate() {
            if *surface == Surface::Plane {
                if let Some((low, high)) = face_bounds(&mesh, FaceId(face)) {
                    let point = [0, 1, 2].map(|i| 0.5 * (low[i] + high[i]));
                    out.push(Target {
                        point,
                        kind: SnapKind::FaceCentre,
                    });
                }
            }
        }
    }
    // Sketch curves snap like edges: line ends and midpoints, circle and arc centres.
    for (index, curve) in doc.curves().iter().enumerate() {
        let Some(id) = doc.curve_sketch(index) else { continue; };
        if !doc.is_sketch_shown(id) || (editable_only && doc.is_sketch_locked(id)) { continue; }
        match *curve {
            Curve::Line { a, b } => {
                out.push(Target {
                    point: a,
                    kind: SnapKind::Endpoint,
                });
                out.push(Target {
                    point: b,
                    kind: SnapKind::Endpoint,
                });
                out.push(Target {
                    point: [0, 1, 2].map(|i| 0.5 * (a[i] + b[i])),
                    kind: SnapKind::Midpoint,
                });
            }
            Curve::Circle { centre, .. } => out.push(Target {
                point: centre,
                kind: SnapKind::Centre,
            }),
            Curve::Bezier { a, b, .. } => {
                for point in [a, b] {
                    out.push(Target {
                        point,
                        kind: SnapKind::Endpoint,
                    });
                }
                out.push(Target {
                    point: curve.at(0.5),
                    kind: SnapKind::Midpoint,
                });
            }
            Curve::Arc {
                centre, start, end, ..
            } => {
                out.push(Target {
                    point: centre,
                    kind: SnapKind::Centre,
                });
                out.push(Target {
                    point: start,
                    kind: SnapKind::Endpoint,
                });
                out.push(Target {
                    point: end,
                    kind: SnapKind::Endpoint,
                });
            }
        }
    }
    // Two edges share each corner; keep one target per place and kind.
    let mut unique: Vec<Target> = Vec::new();
    for t in out {
        if !unique
            .iter()
            .any(|u| u.kind == t.kind && distance(u.point, t.point) < 1e-9)
        {
            unique.push(t);
        }
    }
    unique
}

/// Bounding box of one face's triangles.
pub fn face_bounds(mesh: &Mesh, face: FaceId) -> Option<(Point, Point)> {
    let mut bounds: Option<(Point, Point)> = None;
    for (tri, &owner) in mesh.triangles.iter().zip(&mesh.triangle_faces) {
        if owner != face {
            continue;
        }
        for &v in tri {
            let p = mesh.vertices[v];
            let (low, high) = bounds.get_or_insert((p, p));
            for i in 0..3 {
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
            }
        }
    }
    bounds
}

/// The targets lying on a plane.
pub fn on_plane_targets(targets: &[Target], origin: Point, normal: Point) -> Vec<Target> {
    targets
        .iter()
        .filter(|t| {
            let d: f64 = (0..3).map(|i| (t.point[i] - origin[i]) * normal[i]).sum();
            d.abs() < 1e-6
        })
        .copied()
        .collect()
}

/// The two in-plane world axes of a plane whose normal is mostly along one axis.
pub fn plane_axes(normal: Point) -> [usize; 2] {
    let along = (0..3)
        .max_by(|&a, &b| normal[a].abs().total_cmp(&normal[b].abs()))
        .unwrap();
    match along {
        0 => [1, 2],
        1 => [0, 2],
        _ => [0, 1],
    }
}

/// Snap the cursor onto the plane through `origin` with `normal`. In order:
/// a nearby target point, alignment with a target along each in-plane axis, then the
/// grid step. With snapping off (or Shift held) the raw point is returned.
#[allow(clippy::too_many_arguments)]
pub fn on_plane(
    pos: [f32; 2],
    view: View,
    origin: Point,
    normal: Point,
    targets: &[Target],
    viewport: [f32; 2],
    threshold_px: f32,
    snap: Snap,
) -> Option<Snapped> {
    let raw = view.on_plane(pos, origin, normal)?;
    let onto = |p: Point| {
        let d: f64 = (0..3).map(|i| (p[i] - origin[i]) * normal[i]).sum();
        [0, 1, 2].map(|i| p[i] - normal[i] * d)
    };
    if !snap.active() {
        return Some(Snapped {
            point: raw,
            kind: None,
            guides: Vec::new(),
        });
    }
    // Only points lying on this plane count. A point elsewhere, such as the midpoint
    // of a hidden edge behind the face, would otherwise pull the cursor across it.
    let on_this_plane = on_plane_targets(targets, origin, normal);
    let targets = &on_this_plane[..];
    let px = |p: Point| {
        let q = view.project(p);
        [q[0] * viewport[0] * 0.5, q[1] * viewport[1] * 0.5]
    };
    let cursor = [pos[0] * viewport[0] * 0.5, pos[1] * viewport[1] * 0.5];
    // 1. Jump onto the nearest target within reach on screen.
    let nearest = targets
        .iter()
        .map(|t| {
            let s = px(t.point);
            (t, (s[0] - cursor[0]).hypot(s[1] - cursor[1]))
        })
        .filter(|(_, d)| *d <= threshold_px)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((target, _)) = nearest {
        return Some(Snapped {
            point: onto(target.point),
            kind: Some(target.kind),
            guides: Vec::new(),
        });
    }
    // 2. Align each in-plane axis with a target, 3. otherwise use the grid step.
    let axes = plane_axes(normal);
    let mut point = raw;
    let mut guides = Vec::new();
    for axis in axes {
        let mut unit = [0.; 3];
        unit[axis] = 1.;
        let (a, b) = (px(raw), px([0, 1, 2].map(|i| raw[i] + unit[i])));
        let px_per_mm = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-6);
        let reach = f64::from(threshold_px / px_per_mm);
        // Closest along the axis; among equals, the target nearest the cursor point.
        let aligned = targets
            .iter()
            .map(|t| (t, (t.point[axis] - raw[axis]).abs(), distance(t.point, raw)))
            .filter(|(_, d, _)| *d <= reach)
            .min_by(|a, b| (a.1 + 1e-9 * a.2).total_cmp(&(b.1 + 1e-9 * b.2)))
            .map(|(t, d, _)| (t, d));
        match aligned {
            Some((t, _)) => {
                point[axis] = t.point[axis];
                guides.push(t.point);
            }
            None => point[axis] = snap.apply(raw[axis]),
        }
    }
    // Keep the point on the plane after moving its in-plane coordinates.
    let c = 3 - axes[0] - axes[1];
    if normal[c].abs() > 1e-12 {
        point[c] = origin[c]
            - (normal[axes[0]] * (point[axes[0]] - origin[axes[0]])
                + normal[axes[1]] * (point[axes[1]] - origin[axes[1]]))
                / normal[c];
    }
    let guides = guides.into_iter().map(|t| (t, point)).collect();
    Some(Snapped {
        point,
        kind: None,
        guides,
    })
}

fn distance(a: Point, b: Point) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

/// Centre of the circle through three points, if they are not collinear.
fn circumcentre(a: Point, b: Point, c: Point) -> Option<Point> {
    let sub = |p: Point, q: Point| [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
    let cross = |u: Point, v: Point| {
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    };
    let dot = |u: Point, v: Point| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    let (ab, ac) = (sub(b, a), sub(c, a));
    let n = cross(ab, ac);
    let nn = dot(n, n);
    if nn < 1e-18 {
        return None;
    }
    let t1 = cross(n, ab);
    let t2 = cross(ac, n);
    let (s1, s2) = (dot(ac, ac) / (2. * nn), dot(ab, ab) / (2. * nn));
    Some([0, 1, 2].map(|i| a[i] + t1[i] * s1 + t2[i] * s2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_steps_round_positive_and_negative_coordinates() {
        for (step, expected) in [(0.5, 2.5), (1., 3.), (2., 2.), (5., 5.)] {
            let snap = Snap { step, ..Snap::default() };
            assert_eq!(snap.apply(2.6), expected, "positive at {step} mm");
            assert_eq!(snap.apply(-2.6), -expected, "negative at {step} mm");
        }
    }

    #[test]
    fn disabled_grid_keeps_the_raw_coordinate() {
        let snap = Snap { on: false, step: 2., ..Snap::default() };
        assert!(!snap.active());
        assert_eq!(snap.apply(2.6), 2.6);
        assert_eq!(snap.apply(-2.6), -2.6);
    }
    use crate::camera::Camera;
    use cad_model::{Body, Feature};

    const VIEWPORT: [f32; 2] = [1500., 1000.];

    fn block() -> Document {
        let body = Body::extrude_rectangle([0.; 3], 20., 10., 8.)
            .unwrap()
            .with_feature(Feature::Hole {
                centre: [10., 5., 8.],
                direction: [0., 0., -1.],
                diameter: 4.,
            })
            .unwrap();
        Document::from_bodies(vec![body])
    }

    fn cursor(view: View, p: Point) -> [f32; 2] {
        let [x, y, _] = view.project(p);
        [x, y]
    }

    #[test]
    fn targets_include_corners_midpoints_and_hole_centres() {
        let kernel = crate::test_engine::kernel();
        let all = targets(&block(), &kernel);
        let has = |p: Point, k: SnapKind| {
            all.iter()
                .any(|t| t.kind == k && distance(t.point, p) < 1e-6)
        };
        assert!(has([20., 10., 8.], SnapKind::Endpoint));
        assert!(has([10., 0., 8.], SnapKind::Midpoint));
        assert!(has([10., 5., 8.], SnapKind::Centre));
        assert!(has([10., 5., 0.], SnapKind::Centre));
        // Face centres: top, bottom and the middle of the +X side.
        assert!(has([10., 5., 8.], SnapKind::FaceCentre));
        assert!(has([10., 5., 0.], SnapKind::FaceCentre));
        assert!(has([20., 5., 4.], SnapKind::FaceCentre));
        assert_eq!(
            all.iter()
                .filter(|t| t.kind == SnapKind::FaceCentre)
                .count(),
            6
        );
        // Eight distinct corners, not sixteen.
        assert_eq!(
            all.iter().filter(|t| t.kind == SnapKind::Endpoint).count(),
            8
        );
    }

    #[test]
    fn near_a_corner_the_point_jumps_onto_it() {
        let kernel = crate::test_engine::kernel();
        let doc = block();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let all = targets(&doc, &kernel);
        let near = cursor(view, [20.3, 10.2, 0.]);
        let s = on_plane(
            near,
            view,
            [0.; 3],
            [0., 0., 1.],
            &all,
            VIEWPORT,
            12.,
            Snap::default(),
        )
        .unwrap();
        assert_eq!(s.kind, Some(SnapKind::Endpoint));
        assert_eq!(s.point, [20., 10., 0.]);
        // Shift (snap off) keeps the raw position.
        let free = Snap {
            shift: true,
            ..Snap::default()
        };
        let s = on_plane(near, view, [0.; 3], [0., 0., 1.], &all, VIEWPORT, 12., free).unwrap();
        assert!(s.kind.is_none() && (s.point[0] - 20.3).abs() < 1e-3);
    }

    #[test]
    fn aligning_with_two_midpoints_centres_a_hole_on_the_top_face() {
        let kernel = crate::test_engine::kernel();
        let doc =
            Document::from_bodies(vec![Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap()]);
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let all = targets(&doc, &kernel);
        // Off the grid (0.5 mm step would give 9.5) but within reach of X 10 and Y 5.
        let snap = Snap {
            step: 0.5,
            ..Snap::default()
        };
        let s = on_plane(
            cursor(view, [9.7, 5.2, 8.]),
            view,
            [0., 0., 8.],
            [0., 0., 1.],
            &all,
            VIEWPORT,
            12.,
            snap,
        )
        .unwrap();
        // Close to the middle of the face, the point jumps onto its centre.
        assert_eq!(s.point, [10., 5., 8.]);
        assert_eq!(s.kind, Some(SnapKind::FaceCentre));
        // Further out, X still lines up with the middle; Y takes the 0.5 mm grid.
        let s = on_plane(
            cursor(view, [9.7, 7.7, 8.]),
            view,
            [0., 0., 8.],
            [0., 0., 1.],
            &all,
            VIEWPORT,
            12.,
            snap,
        )
        .unwrap();
        assert_eq!(s.point, [10., 7.5, 8.]);
        assert_eq!(s.guides.len(), 1);
        // Far from everything, the grid step applies.
        let s = on_plane(
            cursor(view, [3.3, 2.6, 8.]),
            view,
            [0., 0., 8.],
            [0., 0., 1.],
            &all,
            VIEWPORT,
            12.,
            snap,
        )
        .unwrap();
        assert_eq!(s.point, [3.5, 2.5, 8.]);
        assert!(s.guides.is_empty());
    }

    #[test]
    fn hidden_points_off_the_plane_are_ignored() {
        // Over the top face, right next to where the hidden back vertical edge's
        // midpoint (0, 10, 4) appears on screen: no jump, no alignment with it.
        let kernel = crate::test_engine::kernel();
        let doc = block();
        let view = View::new(doc.bodies(), &Camera::default(), 832. / 624.);
        let all = targets(&doc, &kernel);
        let near = view.project([0., 10., 4.]);
        let pos = [near[0] + 0.007, near[1] - 0.009];
        let s = on_plane(
            pos,
            view,
            [0., 0., 8.],
            [0., 0., 1.],
            &all,
            [1664., 1248.],
            20.,
            Snap::default(),
        )
        .unwrap();
        assert!(s.kind.is_none(), "{s:?}");
        assert!(s.point != [0., 10., 8.], "{s:?}");
    }
}
