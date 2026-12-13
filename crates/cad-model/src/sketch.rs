//! Sketch curves: straight lines, full circles and circular arcs, stored in absolute
//! millimetre coordinates. Circles and arcs carry the unit normal of their plane;
//! arcs run counter-clockwise about that normal from `start` to `end`.
use super::Point;
use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    Line {
        a: Point,
        b: Point,
    },
    Circle {
        centre: Point,
        normal: Point,
        radius: f64,
    },
    Arc {
        centre: Point,
        normal: Point,
        start: Point,
        end: Point,
    },
    /// Cubic Bézier: from `a` to `b`, pulled towards the handles `c1` and `c2`.
    Bezier {
        a: Point,
        c1: Point,
        c2: Point,
        b: Point,
    },
}

pub(crate) fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub(crate) fn length(a: Point) -> f64 {
    dot(a, a).sqrt()
}

impl Curve {
    pub fn validate(&self) -> Result<(), &'static str> {
        let finite = |p: &Point| p.iter().all(|v| v.is_finite());
        let unit = |n: &Point| finite(n) && (length(*n) - 1.).abs() < 1e-9;
        match self {
            Self::Line { a, b } => {
                if !finite(a) || !finite(b) || length(sub(*b, *a)) < 1e-9 {
                    return Err("A line needs two distinct points");
                }
            }
            Self::Circle {
                centre,
                normal,
                radius,
            } => {
                if !finite(centre) || !unit(normal) || !radius.is_finite() || *radius <= 1e-9 {
                    return Err("A circle needs a centre, a plane and a positive radius");
                }
            }
            Self::Arc {
                centre,
                normal,
                start,
                end,
            } => {
                let r = length(sub(*start, *centre));
                let on_circle = (length(sub(*end, *centre)) - r).abs() < 1e-6 * r.max(1.);
                let in_plane = dot(sub(*start, *centre), *normal).abs() < 1e-6
                    && dot(sub(*end, *centre), *normal).abs() < 1e-6;
                if !finite(centre) || !finite(start) || !finite(end) || !unit(normal) || r <= 1e-9 {
                    return Err("An arc needs a centre, a plane and a positive radius");
                }
                if !on_circle || !in_plane || length(sub(*start, *end)) < 1e-9 {
                    return Err("An arc's ends must be distinct points on its circle");
                }
            }
            Self::Bezier { a, c1, c2, b } => {
                if ![a, c1, c2, b].iter().all(|p| finite(p)) || length(sub(*b, *a)) < 1e-9 {
                    return Err("A spline piece needs two distinct ends");
                }
            }
        }
        Ok(())
    }

    /// The point a fraction `t` (0 to 1) along the curve's parameter. A circle starts
    /// where its samples start.
    pub fn at(&self, t: f64) -> Point {
        match *self {
            Self::Line { a, b } => [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t),
            Self::Bezier { a, c1, c2, b } => {
                let s = 1. - t;
                [0, 1, 2].map(|i| {
                    s * s * s * a[i]
                        + 3. * s * s * t * c1[i]
                        + 3. * s * t * t * c2[i]
                        + t * t * t * b[i]
                })
            }
            Self::Circle {
                centre,
                normal,
                radius,
            } => {
                let u = perpendicular(normal);
                let v = cross(normal, u);
                let angle = TAU * t;
                [0, 1, 2].map(|i| centre[i] + radius * (angle.cos() * u[i] + angle.sin() * v[i]))
            }
            Self::Arc {
                centre,
                normal,
                start,
                ..
            } => {
                let angle = self.sweep().unwrap() * t;
                let u = sub(start, centre);
                let v = cross(normal, u);
                [0, 1, 2].map(|i| centre[i] + angle.cos() * u[i] + angle.sin() * v[i])
            }
        }
    }

    /// The part of the curve between parameters `t0` < `t1`, as the same kind of
    /// curve (a circle's part is an arc). `None` if it would be too short.
    pub fn piece(&self, t0: f64, t1: f64) -> Option<Self> {
        let piece = match *self {
            Self::Line { .. } => Self::Line {
                a: self.at(t0),
                b: self.at(t1),
            },
            Self::Arc { centre, normal, .. } | Self::Circle { centre, normal, .. } => Self::Arc {
                centre,
                normal,
                start: self.at(t0),
                end: self.at(t1),
            },
            Self::Bezier { .. } => {
                // Blossoming: the cubic restricted to [t0, t1] is again a cubic.
                let d = (t1 - t0) / 3.;
                let deriv = |t: f64| {
                    let h = 1e-6;
                    let (p, q) = (self.at((t - h).max(0.)), self.at((t + h).min(1.)));
                    let span = (t + h).min(1.) - (t - h).max(0.);
                    [0, 1, 2].map(|i| (q[i] - p[i]) / span)
                };
                let (a, b) = (self.at(t0), self.at(t1));
                let (da, db) = (deriv(t0), deriv(t1));
                Self::Bezier {
                    a,
                    c1: [0, 1, 2].map(|i| a[i] + da[i] * d),
                    c2: [0, 1, 2].map(|i| b[i] - db[i] * d),
                    b,
                }
            }
        };
        piece.validate().ok().map(|()| piece)
    }

    pub fn radius(&self) -> Option<f64> {
        match self {
            Self::Line { .. } | Self::Bezier { .. } => None,
            Self::Circle { radius, .. } => Some(*radius),
            Self::Arc { centre, start, .. } => Some(length(sub(*start, *centre))),
        }
    }

    /// Curve length in millimetres. Circular arcs use their exact sweep; the
    /// other supported curves use their straight or sampled path length.
    pub fn length(&self) -> f64 {
        match self {
            Self::Line { a, b } => length(sub(*b, *a)),
            Self::Circle { radius, .. } => TAU * radius,
            Self::Arc { .. } => self.radius().unwrap() * self.sweep().unwrap(),
            Self::Bezier { .. } => self.samples().windows(2)
                .map(|pair| length(sub(pair[1], pair[0])))
                .sum(),
        }
    }

    /// Counter-clockwise sweep of an arc in radians, in (0, 2π).
    pub fn sweep(&self) -> Option<f64> {
        let Self::Arc {
            centre,
            normal,
            start,
            end,
        } = self
        else {
            return None;
        };
        let (u, w) = (sub(*start, *centre), sub(*end, *centre));
        let angle = dot(cross(u, w), *normal).atan2(dot(u, w));
        Some(if angle <= 0. { angle + TAU } else { angle })
    }

    /// Points along the curve for drawing: two for a line, about every 6 degrees
    /// for circles and arcs. A circle's first point is repeated at the end.
    pub fn samples(&self) -> Vec<Point> {
        match *self {
            Self::Line { a, b } => vec![a, b],
            Self::Bezier { .. } => (0..=24).map(|k| self.at(f64::from(k) / 24.)).collect(),
            Self::Circle {
                centre,
                normal,
                radius,
            } => {
                let u = perpendicular(normal);
                let v = cross(normal, u);
                (0..=60)
                    .map(|k| {
                        let t = TAU * f64::from(k) / 60.;
                        [0, 1, 2].map(|i| centre[i] + radius * (t.cos() * u[i] + t.sin() * v[i]))
                    })
                    .collect()
            }
            Self::Arc {
                centre,
                normal,
                start,
                ..
            } => {
                let sweep = self.sweep().unwrap();
                let u = sub(start, centre);
                let v = cross(normal, u);
                let steps = ((sweep / TAU * 60.).ceil() as u32).max(2);
                (0..=steps)
                    .map(|k| {
                        let t = sweep * f64::from(k) / f64::from(steps);
                        [0, 1, 2].map(|i| centre[i] + t.cos() * u[i] + t.sin() * v[i])
                    })
                    .collect()
            }
        }
    }
}

impl Curve {
    /// The same curve with every point passed through `f` (normals unchanged).
    pub fn map_points(&self, f: impl Fn(Point) -> Point) -> Self {
        match *self {
            Self::Line { a, b } => Self::Line { a: f(a), b: f(b) },
            Self::Bezier { a, c1, c2, b } => Self::Bezier {
                a: f(a),
                c1: f(c1),
                c2: f(c2),
                b: f(b),
            },
            Self::Circle {
                centre,
                normal,
                radius,
            } => Self::Circle {
                centre: f(centre),
                normal,
                radius,
            },
            Self::Arc {
                centre,
                normal,
                start,
                end,
            } => Self::Arc {
                centre: f(centre),
                normal,
                start: f(start),
                end: f(end),
            },
        }
    }

    /// End points of a line or arc, in drawing order.
    pub fn ends(&self) -> Option<(Point, Point)> {
        match *self {
            Self::Line { a, b } | Self::Bezier { a, b, .. } => Some((a, b)),
            Self::Arc { start, end, .. } => Some((start, end)),
            Self::Circle { .. } => None,
        }
    }

    /// The same geometry traversed the other way. A reversed arc flips its normal so
    /// it still covers the same part of its circle.
    pub fn reversed(&self) -> Self {
        match *self {
            Self::Line { a, b } => Self::Line { a: b, b: a },
            Self::Bezier { a, c1, c2, b } => Self::Bezier {
                a: b,
                c1: c2,
                c2: c1,
                b: a,
            },
            Self::Arc {
                centre,
                normal,
                start,
                end,
            } => Self::Arc {
                centre,
                normal: normal.map(|v| 0. - v),
                start: end,
                end: start,
            },
            circle => circle,
        }
    }
}

/// A closed planar outline: lines and arcs joined end to end, or one circle.
/// `normal` is a unit normal of its plane.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub curves: Vec<Curve>,
    pub normal: Point,
}

impl Profile {
    /// Total outline perimeter in millimetres.
    pub fn perimeter(&self) -> f64 {
        self.curves.iter().map(Curve::length).sum()
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.curves.is_empty() {
            return Err("A profile needs at least one curve");
        }
        for curve in &self.curves {
            curve.validate()?;
        }
        if (length(self.normal) - 1.).abs() > 1e-9 {
            return Err("A profile needs a unit normal");
        }
        Ok(())
    }

    /// Outline points in order; the first point is not repeated at the end.
    pub fn outline(&self) -> Vec<Point> {
        let mut points: Vec<Point> = Vec::new();
        for curve in &self.curves {
            for p in curve.samples() {
                if points.last().is_none_or(|q| length(sub(*q, p)) > 1e-9) {
                    points.push(p);
                }
            }
        }
        if points.len() > 1 && length(sub(points[0], *points.last().unwrap())) < 1e-9 {
            points.pop();
        }
        points
    }

    /// In-plane axes of the profile (the two world axes least aligned with its normal).
    fn axes(&self) -> [usize; 2] {
        let n = self.normal;
        let along = (0..3)
            .max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs()))
            .unwrap();
        match along {
            0 => [1, 2],
            1 => [0, 2],
            _ => [0, 1],
        }
    }

    /// Enclosed area of the outline, projected onto its in-plane axes.
    pub fn area(&self) -> f64 {
        if let [Curve::Circle { radius, .. }] = self.curves.as_slice() {
            return std::f64::consts::PI * radius * radius;
        }
        let [a, b] = self.axes();
        let pts = self.outline();
        if pts.is_empty() {
            return 0.;
        }
        let mut twice = 0.;
        for (i, p) in pts.iter().enumerate() {
            let q = pts[(i + 1) % pts.len()];
            twice += p[a] * q[b] - q[a] * p[b];
        }
        (0.5 * twice).abs()
    }

    /// Length of the closed outline in millimetres. Lines, circles and arcs use
    /// their exact lengths; cubic curves use the same drawing samples as previews.
    pub fn perimeter(&self) -> f64 {
        self.curves
            .iter()
            .map(|curve| match *curve {
                Curve::Line { a, b } => length(sub(b, a)),
                Curve::Circle { radius, .. } => TAU * radius,
                Curve::Arc { .. } => curve.radius().unwrap_or(0.) * curve.sweep().unwrap_or(0.),
                Curve::Bezier { .. } => curve
                    .samples()
                    .windows(2)
                    .map(|pair| length(sub(pair[1], pair[0])))
                    .sum(),
            })
            .sum()
    }

    /// Whether `point` (on the profile's plane) lies inside the outline.
    pub fn contains(&self, point: Point) -> bool {
        let [a, b] = self.axes();
        let pts = self.outline();
        let mut inside = false;
        for (i, p) in pts.iter().enumerate() {
            let q = pts[(i + 1) % pts.len()];
            if (p[b] > point[b]) != (q[b] > point[b]) {
                let x = p[a] + (point[b] - p[b]) * (q[a] - p[a]) / (q[b] - p[b]);
                if point[a] < x {
                    inside = !inside;
                }
            }
        }
        inside
    }

    /// Distance of `point` from the profile's plane.
    pub fn plane_distance(&self, point: Point) -> f64 {
        dot(sub(point, self.outline()[0]), self.normal)
    }

    /// The profile with every point passed through `f`.
    pub fn map_points(&self, f: impl Fn(Point) -> Point) -> Self {
        Self {
            curves: self.curves.iter().map(|c| c.map_points(&f)).collect(),
            normal: self.normal,
        }
    }
}

/// Every closed outline in a set of sketch curves: each circle, and each chain of
/// lines and arcs whose ends meet back at its start. Open chains are skipped. The
/// normal points along the plane's dominant positive axis.
pub fn closed_loops(curves: &[Curve]) -> Vec<Profile> {
    let close = |p: Point, q: Point| length(sub(p, q)) < 1e-6;
    let mut loops = Vec::new();
    let mut used = vec![false; curves.len()];
    for (i, curve) in curves.iter().enumerate() {
        if let Curve::Circle { normal, .. } = *curve {
            used[i] = true;
            loops.push(Profile {
                curves: vec![*curve],
                normal: canonical(normal),
            });
        }
    }
    for i in 0..curves.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let (start, mut end) = curves[i].ends().unwrap();
        let mut chain = vec![curves[i]];
        let mut closed = false;
        loop {
            if chain.len() >= 2 && close(start, end) {
                closed = true;
                break;
            }
            let next = (0..curves.len()).find_map(|j| {
                let (a, b) = curves[j].ends()?;
                if used[j] {
                    None
                } else if close(a, end) {
                    Some((j, curves[j]))
                } else if close(b, end) {
                    Some((j, curves[j].reversed()))
                } else {
                    None
                }
            });
            let Some((j, curve)) = next else { break };
            used[j] = true;
            end = curve.ends().unwrap().1;
            chain.push(curve);
        }
        if !closed {
            continue;
        }
        let profile = Profile {
            curves: chain,
            normal: [0., 0., 1.],
        };
        if let Some(normal) = plane_normal(&profile.outline()) {
            let profile = Profile {
                normal: canonical(normal),
                ..profile
            };
            if profile
                .outline()
                .iter()
                .all(|p| profile.plane_distance(*p).abs() < 1e-6)
            {
                loops.push(profile);
            }
        }
    }
    loops
}

/// Sum the perimeters of all closed outlines in a sketch curve set.
pub fn closed_loop_perimeter(curves: &[Curve]) -> f64 {
    closed_loops(curves).iter().map(Profile::perimeter).sum()
}

/// Smooth cubic pieces through `points` (Catmull-Rom tangents). With `closed`, the
/// last point joins back to the first.
pub fn spline_through(points: &[Point], closed: bool) -> Vec<Curve> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    let tangent = |i: usize| -> Point {
        let (prev, next) = if closed {
            (points[(i + n - 1) % n], points[(i + 1) % n])
        } else {
            (points[i.saturating_sub(1)], points[(i + 1).min(n - 1)])
        };
        let span = if closed || (i > 0 && i + 1 < n) {
            2.
        } else {
            1.
        };
        [0, 1, 2].map(|k| (next[k] - prev[k]) / span)
    };
    let segments = if closed { n } else { n - 1 };
    (0..segments)
        .map(|i| {
            let j = (i + 1) % n;
            let (a, b) = (points[i], points[j]);
            let (ta, tb) = (tangent(i), tangent(j));
            Curve::Bezier {
                a,
                c1: [0, 1, 2].map(|k| a[k] + ta[k] / 3.),
                c2: [0, 1, 2].map(|k| b[k] - tb[k] / 3.),
                b,
            }
        })
        .filter(|c| c.validate().is_ok())
        .collect()
}

/// Unit normal of the plane holding these curves, if they span one.
pub fn curves_normal(curves: &[Curve]) -> Option<Point> {
    for curve in curves {
        if let Curve::Circle { normal, .. } | Curve::Arc { normal, .. } = curve {
            return Some(*normal);
        }
    }
    let points: Vec<Point> = curves.iter().flat_map(|c| c.samples()).collect();
    plane_normal(&points)
}

/// Newell's normal of a closed polygon, if it has any area.
fn plane_normal(points: &[Point]) -> Option<Point> {
    let mut n = [0.; 3];
    for (i, p) in points.iter().enumerate() {
        let q = points[(i + 1) % points.len()];
        n[0] += (p[1] - q[1]) * (p[2] + q[2]);
        n[1] += (p[2] - q[2]) * (p[0] + q[0]);
        n[2] += (p[0] - q[0]) * (p[1] + q[1]);
    }
    let l = length(n);
    (l > 1e-12).then(|| n.map(|v| v / l))
}

/// Flip a normal so its largest component is positive.
fn canonical(n: Point) -> Point {
    let along = (0..3)
        .max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs()))
        .unwrap();
    if n[along] < 0. {
        n.map(|v| 0. - v)
    } else {
        n
    }
}

/// Any unit vector perpendicular to the unit vector `n`.
pub fn perpendicular(n: Point) -> Point {
    let helper = if n[0].abs() < 0.9 {
        [1., 0., 0.]
    } else {
        [0., 1., 0.]
    };
    let p = cross(n, helper);
    let l = length(p);
    p.map(|x| x / l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn closed_loops_from_lines_arcs_and_circles() {
        let z = [0., 0., 1.];
        let line = |a: Point, b: Point| Curve::Line { a, b };
        let curves = vec![
            // A square drawn with one side reversed.
            line([0., 0., 0.], [10., 0., 0.]),
            line([10., 0., 0.], [10., 10., 0.]),
            line([0., 10., 0.], [10., 10., 0.]),
            line([0., 10., 0.], [0., 0., 0.]),
            // An open polyline.
            line([20., 0., 0.], [25., 0., 0.]),
            line([25., 0., 0.], [25., 5., 0.]),
            // A circle on a face.
            Curve::Circle {
                centre: [5., 5., 8.],
                normal: z,
                radius: 2.,
            },
            // A slot: two lines and two half circles.
            line([30., 0., 0.], [40., 0., 0.]),
            Curve::Arc {
                centre: [40., 2., 0.],
                normal: z,
                start: [40., 0., 0.],
                end: [40., 4., 0.],
            },
            line([40., 4., 0.], [30., 4., 0.]),
            Curve::Arc {
                centre: [30., 2., 0.],
                normal: z,
                start: [30., 4., 0.],
                end: [30., 0., 0.],
            },
        ];
        let loops = closed_loops(&curves);
        assert_eq!(loops.len(), 3);
        let areas: Vec<f64> = loops.iter().map(Profile::area).collect();
        assert!((areas[0] - PI * 4.).abs() < 0.05, "{areas:?}");
        assert!((areas[1] - 100.).abs() < 1e-9);
        assert!((areas[2] - (40. + PI * 4.)).abs() < 0.05);
        assert!((loops[0].perimeter() - TAU * 2.).abs() < 1e-12);
        assert!((loops[1].perimeter() - 40.).abs() < 1e-12);
        assert!((loops[2].perimeter() - (20. + TAU * 2.)).abs() < 1e-12);
        assert!(loops.iter().all(|l| l.normal == z));
        assert!(loops[1].contains([5., 5., 0.]) && !loops[1].contains([15., 5., 0.]));
        assert!(loops[2].contains([30.5, 2., 0.]) && !loops[2].contains([28.5, 0.5, 0.]));
    }

    #[test]
    fn rectangle_and_circle_have_expected_area_and_perimeter() {
        let rect = closed_loops(&[
            Curve::Line {
                a: [0., 0., 0.],
                b: [12., 0., 0.],
            },
            Curve::Line {
                a: [12., 0., 0.],
                b: [12., 5., 0.],
            },
            Curve::Line {
                a: [12., 5., 0.],
                b: [0., 5., 0.],
            },
            Curve::Line {
                a: [0., 5., 0.],
                b: [0., 0., 0.],
            },
        ]);
        assert_eq!(rect.len(), 1);
        assert!((rect[0].area() - 60.).abs() < 1e-9);
        assert!((rect[0].perimeter() - 34.).abs() < 1e-9);

        let circle = closed_loops(&[Curve::Circle {
            centre: [0.; 3],
            normal: [0., 0., 1.],
            radius: 3.,
        }]);
        assert_eq!(circle.len(), 1);
        assert!((circle[0].area() - PI * 9.).abs() < 1e-12);
        assert!((circle[0].perimeter() - TAU * 3.).abs() < 1e-12);
    }

    #[test]
    fn a_reversed_arc_keeps_its_shape() {
        let arc = Curve::Arc {
            centre: [0.; 3],
            normal: [0., 0., 1.],
            start: [2., 0., 0.],
            end: [0., 2., 0.],
        };
        let back = arc.reversed();
        assert!((back.sweep().unwrap() - arc.sweep().unwrap()).abs() < 1e-12);
        assert_eq!(back.ends(), Some(([0., 2., 0.], [2., 0., 0.])));
    }

    #[test]
    fn validation_and_measurements() {
        let z = [0., 0., 1.];
        assert!(Curve::Line {
            a: [0.; 3],
            b: [0.; 3]
        }
        .validate()
        .is_err());
        assert!(Curve::Circle {
            centre: [0.; 3],
            normal: z,
            radius: 0.
        }
        .validate()
        .is_err());
        let quarter = Curve::Arc {
            centre: [0.; 3],
            normal: z,
            start: [2., 0., 0.],
            end: [0., 2., 0.],
        };
        assert!(quarter.validate().is_ok());
        assert!((quarter.sweep().unwrap() - PI / 2.).abs() < 1e-12);
        assert_eq!(quarter.radius(), Some(2.));
        // Clockwise order gives the long way round.
        let long = Curve::Arc {
            centre: [0.; 3],
            normal: z,
            start: [0., 2., 0.],
            end: [2., 0., 0.],
        };
        assert!((long.sweep().unwrap() - 1.5 * PI).abs() < 1e-12);
        let samples = quarter.samples();
        assert_eq!(samples.first(), Some(&[2., 0., 0.]));
        let last = samples.last().unwrap();
        assert!(length(sub(*last, [0., 2., 0.])) < 1e-12);
        assert!(samples.iter().all(|p| (length(*p) - 2.).abs() < 1e-12));
        let off = Curve::Arc {
            centre: [0.; 3],
            normal: z,
            start: [2., 0., 0.],
            end: [0., 3., 0.],
        };
        assert!(off.validate().is_err());
    }

    #[test]
    fn closed_outline_perimeters_cover_lines_circles_arcs_and_open_chains() {
        let z = [0., 0., 1.];
        let square = [
            Curve::Line { a: [0., 0., 0.], b: [3., 0., 0.] },
            Curve::Line { a: [3., 0., 0.], b: [3., 3., 0.] },
            Curve::Line { a: [3., 3., 0.], b: [0., 3., 0.] },
            Curve::Line { a: [0., 3., 0.], b: [0., 0., 0.] },
        ];
        assert!((closed_loop_perimeter(&square) - 12.).abs() < 1e-12);

        let circle = [Curve::Circle { centre: [0.; 3], normal: z, radius: 2. }];
        assert!((closed_loop_perimeter(&circle) - 2. * TAU).abs() < 1e-12);

        let mixed = [
            Curve::Arc { centre: [0.; 3], normal: z, start: [2., 0., 0.], end: [-2., 0., 0.] },
            Curve::Line { a: [-2., 0., 0.], b: [2., 0., 0.] },
        ];
        assert!((closed_loop_perimeter(&mixed) - (2. * PI + 4.)).abs() < 1e-12);
        let open = [Curve::Line { a: [0.; 3], b: [1., 0., 0.] }];
        assert_eq!(closed_loop_perimeter(&open), 0.);
        assert_eq!(closed_loop_perimeter(&[]), 0.);
    }
}
