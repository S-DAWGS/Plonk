//! Triangle-level geometry: closest points and whether two triangles cut through
//! each other. The formulas follow Ericson, *Real-Time Collision Detection*.
use glam::DVec3;

pub type Triangle = [DVec3; 3];

/// Points closer than this to a plane count as on it (mm). Parts that only touch,
/// like a lid resting on a rim, are not a collision.
const ON_PLANE: f64 = 1e-7;

/// The point of triangle `abc` nearest to `p` (Ericson 5.1.5).
pub fn closest_on_triangle(p: DVec3, [a, b, c]: Triangle) -> DVec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0. && d2 <= 0. {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0. && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0. && d1 >= 0. && d3 <= 0. {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0. && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0. && d2 >= 0. && d6 <= 0. {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0. && d4 - d3 >= 0. && d5 - d6 >= 0. {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1. / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// The closest points of segments `p1 q1` and `p2 q2` (Ericson 5.1.9).
pub fn closest_on_segments(p1: DVec3, q1: DVec3, p2: DVec3, q2: DVec3) -> (DVec3, DVec3) {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.length_squared(), d2.length_squared(), d2.dot(r));
    const TINY: f64 = 1e-18;
    let (s, t) = if a <= TINY && e <= TINY {
        (0., 0.)
    } else if a <= TINY {
        (0., (f / e).clamp(0., 1.))
    } else {
        let c = d1.dot(r);
        if e <= TINY {
            ((-c / a).clamp(0., 1.), 0.)
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s = if denom > TINY {
                ((b * f - c * e) / denom).clamp(0., 1.)
            } else {
                0.
            };
            let mut t = (b * s + f) / e;
            if t < 0. {
                t = 0.;
                s = (-c / a).clamp(0., 1.);
            } else if t > 1. {
                t = 1.;
                s = ((b - c) / a).clamp(0., 1.);
            }
            (s, t)
        }
    };
    (p1 + d1 * s, p2 + d2 * t)
}

/// The closest pair of points between two triangles that don't cut through each
/// other: the nearest of each corner against the other triangle and each pair of
/// edges.
pub fn closest_between(a: &Triangle, b: &Triangle) -> (DVec3, DVec3) {
    let mut best = (a[0], b[0]);
    let mut gap = f64::INFINITY;
    let mut consider = |p: DVec3, q: DVec3| {
        let d = p.distance_squared(q);
        if d < gap {
            gap = d;
            best = (p, q);
        }
    };
    for &p in a {
        consider(p, closest_on_triangle(p, *b));
    }
    for &q in b {
        consider(closest_on_triangle(q, *a), q);
    }
    for i in 0..3 {
        for j in 0..3 {
            let (p, q) = closest_on_segments(a[i], a[(i + 1) % 3], b[j], b[(j + 1) % 3]);
            consider(p, q);
        }
    }
    best
}

/// Where two triangles cut through each other: the middle of the segment they
/// share. `None` when they are apart or only touch (at a point, along an edge, or
/// lying flat on each other).
pub fn crossing(a: &Triangle, b: &Triangle) -> Option<DVec3> {
    let normal_a = (a[1] - a[0]).cross(a[2] - a[0]).try_normalize()?;
    let normal_b = (b[1] - b[0]).cross(b[2] - b[0]).try_normalize()?;
    // Each triangle must have corners strictly on both sides of the other's plane.
    let side_b = b.map(|p| normal_a.dot(p - a[0]));
    let side_a = a.map(|p| normal_b.dot(p - b[0]));
    let one_sided =
        |d: [f64; 3]| d.iter().all(|&v| v >= -ON_PLANE) || d.iter().all(|&v| v <= ON_PLANE);
    if one_sided(side_a) || one_sided(side_b) {
        return None;
    }
    // Both cuts lie on the line where the two planes meet; they must overlap on it.
    let line = normal_a.cross(normal_b);
    if line.length_squared() < 1e-18 {
        return None;
    }
    let (a0, a1) = cut(a, side_a, line)?;
    let (b0, b1) = cut(b, side_b, line)?;
    let along = |p: DVec3| line.dot(p);
    let (from, to) = (along(a0).max(along(b0)), along(a1).min(along(b1)));
    if to - from <= ON_PLANE * line.length() {
        return None;
    }
    // Middle of the shared part, measured along triangle `a`'s cut.
    let span = along(a1) - along(a0);
    let t = if span.abs() < 1e-18 {
        0.5
    } else {
        (0.5 * (from + to) - along(a0)) / span
    };
    Some(a0 + (a1 - a0) * t)
}

/// The segment where `triangle` crosses a plane, given each corner's signed
/// distance to it, as its two ends ordered along `line`.
fn cut(triangle: &Triangle, side: [f64; 3], line: DVec3) -> Option<(DVec3, DVec3)> {
    let mut points: Vec<DVec3> = Vec::with_capacity(3);
    for i in 0..3 {
        let j = (i + 1) % 3;
        let (di, dj) = (side[i], side[j]);
        if di.abs() <= ON_PLANE {
            points.push(triangle[i]);
        }
        if (di > ON_PLANE && dj < -ON_PLANE) || (di < -ON_PLANE && dj > ON_PLANE) {
            points.push(triangle[i] + (triangle[j] - triangle[i]) * (di / (di - dj)));
        }
    }
    let first = *points
        .iter()
        .min_by(|p, q| line.dot(**p).total_cmp(&line.dot(**q)))?;
    let last = *points
        .iter()
        .max_by(|p, q| line.dot(**p).total_cmp(&line.dot(**q)))?;
    Some((first, last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tri(points: [[f64; 3]; 3]) -> Triangle {
        points.map(DVec3::from_array)
    }

    #[test]
    fn closest_points_between_parallel_triangles() {
        let a = tri([[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]);
        let b = tri([[0., 0., 2.], [1., 0., 2.], [0., 1., 2.]]);
        let (p, q) = closest_between(&a, &b);
        assert!((p.distance(q) - 2.).abs() < 1e-12);
        assert!(crossing(&a, &b).is_none());
    }

    #[test]
    fn crossing_triangles_meet_in_the_middle_but_touching_ones_do_not() {
        let flat = tri([[-1., -1., 0.], [3., -1., 0.], [-1., 3., 0.]]);
        let upright = tri([[0., 0.5, -1.], [1., 0.5, -1.], [0.5, 0.5, 1.]]);
        let hit = crossing(&flat, &upright).unwrap();
        assert!(hit.z.abs() < 1e-12 && (hit.y - 0.5).abs() < 1e-12);
        // Standing on the plane (one edge on it) only touches.
        let standing = tri([[0., 0.5, 0.], [1., 0.5, 0.], [0.5, 0.5, 1.]]);
        assert!(crossing(&flat, &standing).is_none());
        // Lying flat on it only touches too.
        let lying = tri([[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]);
        assert!(crossing(&flat, &lying).is_none());
        // Crossing the plane but off to the side of the triangle: no.
        let beside = tri([[10., 0.5, -1.], [11., 0.5, -1.], [10.5, 0.5, 1.]]);
        assert!(crossing(&flat, &beside).is_none());
    }
}
