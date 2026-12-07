//! Equal face offsets for solids whose original shape can be preserved exactly.

use crate::{Block, Body, Curve, Feature, Point, Profile};

const NO_DISTANCE: &str = "Enter a finite, nonzero offset.";
const COLLAPSED: &str = "That offset makes a dimension too small or too large.";
const UNSUPPORTED: &str = "Offset Solid works on boxes and cylinders, including pulled or offset sides. It cannot keep holes, fillets, or imported geometry yet.";
/// How far a step's point may sit from the face it names (mm).
const ON_FACE: f64 = 1e-6;

pub(crate) fn offset(body: &Body, d: f64) -> Result<Body, &'static str> {
    if !d.is_finite() || d == 0. {
        return Err(NO_DISTANCE);
    }
    let body = &folded(body)?;
    match body {
        Body::Box(_) => Body::new(
            body.origin().map(|x| x - d),
            body.size().map(|x| x + 2. * d),
        )
        .map_err(|_| COLLAPSED),
        Body::RectPrism { features, .. } if features.is_empty() => {
            let (base, height) = body.extrusion().unwrap();
            let dir = height.signum();
            let [x, y, z] = base;
            let [w, l, h] = body.size().map(|x| x + 2. * d);
            if h <= 0. {
                return Err(COLLAPSED);
            }
            Body::extrude_rectangle([x - d, y - d, z - dir * d], w, l, dir * h)
                .map_err(|_| COLLAPSED)
        }
        Body::Extruded {
            profile,
            distance,
            features,
            ..
        } if features.is_empty() => {
            let dir = distance.signum();
            let height = distance.abs() + 2. * d;
            if !height.is_finite() || height <= 0. {
                return Err(COLLAPSED);
            }
            let mut next = Profile {
                normal: profile.normal,
                curves: Vec::new(),
            };
            if let [Curve::Circle {
                centre,
                normal,
                radius,
            }] = profile.curves.as_slice()
            {
                if (dot(*normal, profile.normal).abs() - 1.).abs() > 1e-9 {
                    return Err(UNSUPPORTED);
                }
                let radius = radius + d;
                if !radius.is_finite() || radius <= 0. {
                    return Err(COLLAPSED);
                }
                next.curves.push(Curve::Circle {
                    centre: *centre,
                    normal: *normal,
                    radius,
                });
            } else {
                next.curves = rectangle(&profile.curves, profile.normal, d)?;
            }
            let shift = next.normal.map(|n| -n * dir * d);
            let next = next.map_points(|p| add(p, shift));
            Body::extrude_profile(next, dir * height).map_err(|_| COLLAPSED)
        }
        _ => Err(UNSUPPORTED),
    }
}

/// A body whose only steps pull, push or offset whole flat sides is the same
/// solid as its base shape with those sides moved. Fold them in so it offsets
/// like the box or cylinder it now is. Any other step can't be kept.
fn folded(body: &Body) -> Result<Body, &'static str> {
    if body.features().is_empty() {
        return Ok(body.clone());
    }
    let mut shape = match body {
        Body::RectPrism { block, reversed, .. } => Body::RectPrism {
            block: block.clone(),
            reversed: *reversed,
            features: Vec::new(),
        },
        Body::Extruded { block, profile, distance, .. } => Body::Extruded {
            block: block.clone(),
            profile: profile.clone(),
            distance: *distance,
            features: Vec::new(),
        },
        _ => return Err(UNSUPPORTED),
    };
    for step in body.features() {
        let (point, normal, distance) = match step {
            Feature::Push { point, normal, distance } => (*point, Some(*normal), *distance),
            Feature::OffsetFace { point, distance } => (*point, None, *distance),
            _ => return Err(UNSUPPORTED),
        };
        shape = moved_side(&shape, point, normal, distance)?;
    }
    Ok(shape)
}

/// One flat side of a plain shape: `outward` is its unit normal.
struct Side {
    outward: Point,
    /// Which side: for a box, axis * 2 + (1 if high); for an extrusion, 0 and 1
    /// for the start and end caps, then 2 to 5 for a rectangle's sides.
    index: usize,
}

/// Move the one flat side holding `point` by `distance` along its outward
/// normal (which must be `normal`, when given).
fn moved_side(shape: &Body, point: Point, normal: Option<Point>, distance: f64) -> Result<Body, &'static str> {
    if !distance.is_finite() || !point.iter().all(|x| x.is_finite()) {
        return Err(UNSUPPORTED);
    }
    let sides = sides_at(shape, point)?;
    let [side] = sides.as_slice() else {
        return Err(UNSUPPORTED);
    };
    if let Some(normal) = normal {
        let size = length(normal);
        if size.is_nan() || size <= 0. || dot(normal, side.outward) / size < 1. - 1e-9 {
            return Err(UNSUPPORTED);
        }
    }
    match shape {
        Body::RectPrism { block, reversed, .. } => {
            let (mut low, mut high) = (block.origin, add(block.origin, block.size));
            let axis = side.index / 2;
            if side.index % 2 == 1 {
                high[axis] += distance;
            } else {
                low[axis] -= distance;
            }
            let size = sub(high, low);
            if !size.iter().all(|s| s.is_finite() && *s > 0.) {
                return Err(COLLAPSED);
            }
            let Body::Box(block) = Body::new(low, size).map_err(|_| COLLAPSED)? else {
                unreachable!()
            };
            Ok(Body::RectPrism { block, reversed: *reversed, features: Vec::new() })
        }
        Body::Extruded { profile, distance: height, .. } => {
            let dir = height.signum();
            let (mut profile, mut height) = (profile.clone(), *height);
            match side.index {
                0 | 1 => {
                    height = dir * (height.abs() + distance);
                    if !height.is_finite() || height * dir <= 0. {
                        return Err(COLLAPSED);
                    }
                    if side.index == 0 {
                        let shift = side.outward.map(|x| x * distance);
                        profile = profile.map_points(|p| add(p, shift));
                    }
                }
                _ => {
                    let (mut low, u, v, mut width, mut depth) = frame(&profile.curves, profile.normal)?;
                    match side.index {
                        2 => {
                            low = add(low, u.map(|x| -x * distance));
                            width += distance;
                        }
                        3 => width += distance,
                        4 => {
                            low = add(low, v.map(|x| -x * distance));
                            depth += distance;
                        }
                        _ => depth += distance,
                    }
                    if !(width > 0. && depth > 0. && width.is_finite() && depth.is_finite()) {
                        return Err(COLLAPSED);
                    }
                    profile.curves = lines(low, u, v, width, depth);
                }
            }
            Body::extrude_profile(profile, height).map_err(|_| COLLAPSED)
        }
        _ => Err(UNSUPPORTED),
    }
}

/// Every flat side of a plain box or extrusion that holds `point`.
fn sides_at(shape: &Body, point: Point) -> Result<Vec<Side>, &'static str> {
    let mut found = Vec::new();
    match shape {
        Body::RectPrism { block: Block { origin, size }, .. } => {
            let high = add(*origin, *size);
            for axis in 0..3 {
                let inside = (0..3)
                    .filter(|&k| k != axis)
                    .all(|k| point[k] >= origin[k] - ON_FACE && point[k] <= high[k] + ON_FACE);
                for (end, plane) in [(0, origin[axis]), (1, high[axis])] {
                    if inside && (point[axis] - plane).abs() <= ON_FACE {
                        let mut outward = [0.; 3];
                        outward[axis] = if end == 1 { 1. } else { -1. };
                        found.push(Side { outward, index: axis * 2 + end });
                    }
                }
            }
        }
        Body::Extruded { profile, distance, .. } => {
            let dir = distance.signum();
            let n = profile.normal;
            let along = |anchor: Point| dot(sub(point, anchor), n);
            match profile.curves.as_slice() {
                [Curve::Circle { centre, radius, .. }] => {
                    let t = along(*centre);
                    let off_axis = sub(sub(point, *centre), n.map(|x| x * t));
                    if length(off_axis) <= radius + ON_FACE {
                        caps(&mut found, t, *distance, n, dir);
                    }
                }
                curves => {
                    let (low, u, v, width, depth) = frame(curves, n)?;
                    let t = along(low);
                    let (a, b) = (dot(sub(point, low), u), dot(sub(point, low), v));
                    let within = |x: f64, end: f64| x >= -ON_FACE && x <= end + ON_FACE;
                    if within(a, width) && within(b, depth) {
                        caps(&mut found, t, *distance, n, dir);
                    }
                    if within(t * dir, distance.abs()) {
                        for (index, at, end, other, other_end, outward) in [
                            (2, a, 0., b, depth, u.map(|x| -x)),
                            (3, a, width, b, depth, u),
                            (4, b, 0., a, width, v.map(|x| -x)),
                            (5, b, depth, a, width, v),
                        ] {
                            if (at - end).abs() <= ON_FACE && within(other, other_end) {
                                found.push(Side { outward, index });
                            }
                        }
                    }
                }
            }
        }
        _ => return Err(UNSUPPORTED),
    }
    Ok(found)
}

/// The start cap (at the profile) and end cap of an extrusion, if `t` (the
/// point's height along the profile normal `n`) puts the point on one.
fn caps(found: &mut Vec<Side>, t: f64, distance: f64, n: Point, dir: f64) {
    if t.abs() <= ON_FACE {
        found.push(Side { outward: n.map(|x| -x * dir), index: 0 });
    }
    if (t - distance).abs() <= ON_FACE {
        found.push(Side { outward: n.map(|x| x * dir), index: 1 });
    }
}

fn add(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] + b[i])
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}

fn dot(a: Point, b: Point) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

fn length(v: Point) -> f64 {
    v[0].hypot(v[1]).hypot(v[2])
}

/// A rotated box is stored as a rectangular sketch extrusion. Confirm all four
/// directed edges form a rectangle before changing anything.
fn rectangle(curves: &[Curve], normal: Point, d: f64) -> Result<Vec<Curve>, &'static str> {
    let (p, u, v, width, depth) = frame(curves, normal)?;
    let (w, h) = (width + 2. * d, depth + 2. * d);
    if w <= 0. || h <= 0. || !w.is_finite() || !h.is_finite() {
        return Err(COLLAPSED);
    }
    let low = add(add(p, u.map(|x| -x * d)), v.map(|x| -x * d));
    Ok(lines(low, u, v, w, h))
}

/// A rectangle profile's first corner, its two unit side directions, and its
/// width and depth along them.
fn frame(curves: &[Curve], normal: Point) -> Result<(Point, Point, Point, f64, f64), &'static str> {
    let [Curve::Line { a: p, b: q }, Curve::Line { a, b: r }, Curve::Line { a: b, b: s }, Curve::Line { a: c, b: end }] =
        *curves
    else {
        return Err(UNSUPPORTED);
    };
    let near = |a, b| length(sub(a, b)) < 1e-7;
    let u = sub(q, p);
    let v = sub(s, p);
    let (width, depth) = (length(u), length(v));
    if !near(q, a)
        || !near(r, b)
        || !near(s, c)
        || !near(p, end)
        || width <= 0.
        || depth <= 0.
        || !near(add(q, v), r)
    {
        return Err(UNSUPPORTED);
    }
    let u = u.map(|x| x / width);
    let v = v.map(|x| x / depth);
    if dot(u, v).abs() > 1e-9 || dot(u, normal).abs() > 1e-9 || dot(v, normal).abs() > 1e-9 {
        return Err(UNSUPPORTED);
    }
    Ok((p, u, v, width, depth))
}

/// The four sides of a rectangle from its first corner, in profile order.
fn lines(low: Point, u: Point, v: Point, w: f64, h: f64) -> Vec<Curve> {
    let along = u.map(|x| x * w);
    let across = v.map(|x| x * h);
    let corners = [
        low,
        add(low, along),
        add(add(low, along), across),
        add(low, across),
    ];
    (0..4)
        .map(|i| Curve::Line {
            a: corners[i],
            b: corners[(i + 1) % 4],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Motion;

    #[test]
    fn offsets_rectangular_sides_without_scaling_or_moving_the_centre() {
        let body = Body::new([3., 4., 5.], [12., 8., 6.]).unwrap();
        let grown = body.offset_solid(1.).unwrap();
        assert_eq!(grown.bounds(), ([2., 3., 4.], [16., 13., 12.]));
        assert_eq!(grown.offset_solid(-1.).unwrap(), body);
        assert!(body.offset_solid(-3.).is_err());
        assert!(body.offset_solid(0.).is_err());
        assert!(body.offset_solid(f64::NAN).is_err());
        let down = Body::extrude_rectangle([3., 4., 5.], 12., 8., -6.).unwrap();
        assert_eq!(
            down.offset_solid(1.).unwrap().extrusion(),
            Some(([2., 3., 6.], -8.))
        );
        let turned = body.moved(&Motion::rotation(1, 23., [3., 4., 5.])).unwrap();
        let changed = turned.offset_solid(1.).unwrap();
        let (profile, height) = changed.profile().unwrap();
        assert!((height.abs() - 8.).abs() < 1e-9);
        let widths: Vec<_> = profile
            .curves
            .iter()
            .map(|curve| {
                let (a, b) = curve.ends().unwrap();
                length(sub(a, b))
            })
            .collect();
        assert!((widths[0] - 14.).abs() < 1e-9);
        assert!((widths[1] - 10.).abs() < 1e-9);
    }

    fn block(base: Point, w: f64, l: f64, h: f64) -> Body {
        Body::extrude_rectangle(base, w, l, h).unwrap()
    }

    fn pushed(body: Body, point: Point, normal: Point, distance: f64) -> Body {
        body.with_feature(crate::Feature::Push { point, normal, distance }).unwrap()
    }

    #[test]
    fn offset_after_pulling_a_side_matches_a_resized_box() {
        let pulled = pushed(block([0.; 3], 10., 20., 8.), [5., 10., 8.], [0., 0., 1.], 5.);
        assert_eq!(pulled.offset_solid(1.).unwrap(), block([-1.; 3], 12., 22., 15.));
        assert_eq!(pulled.offset_solid(-1.).unwrap(), block([1.; 3], 8., 18., 11.));
    }

    #[test]
    fn offset_after_pulling_in_and_on_several_sides() {
        let mut body = block([0.; 3], 10., 20., 8.);
        body = pushed(body, [5., 10., 8.], [0., 0., 1.], -3.);
        body = pushed(body, [0., 10., 2.], [-1., 0., 0.], 2.);
        body = pushed(body, [5., 10., 5.], [0., 0., 1.], 1.);
        body = pushed(body, [3., 0., 2.], [0., -1., 0.], -4.);
        let expected = block([-2.5, 3.5, -0.5], 13., 17., 7.);
        assert_eq!(body.offset_solid(0.5).unwrap(), expected);
        // A box drawn downwards keeps its direction.
        let down = pushed(block([0., 0., 8.], 10., 20., -8.), [5., 10., 0.], [0., 0., -1.], 2.);
        assert_eq!(down.offset_solid(1.).unwrap(), block([-1., -1., 9.], 12., 22., -12.));
    }

    #[test]
    fn offset_after_offset_face_on_a_whole_side() {
        let body = block([0.; 3], 10., 20., 8.)
            .with_feature(crate::Feature::OffsetFace { point: [10., 10., 4.], distance: 4. })
            .unwrap();
        assert_eq!(body.offset_solid(1.).unwrap(), block([-1.; 3], 16., 22., 10.));
    }

    /// Lengths of a rotated box's four profile sides, and its signed height.
    fn sides(body: &Body) -> (Vec<f64>, f64) {
        let (profile, height) = body.profile().unwrap();
        let widths = profile
            .curves
            .iter()
            .map(|curve| {
                let (a, b) = curve.ends().unwrap();
                length(sub(a, b))
            })
            .collect();
        (widths, height)
    }

    #[test]
    fn offset_after_pulling_a_rotated_box() {
        let turn = Motion::rotation(2, 30., [0.; 3]);
        let turned = block([0.; 3], 10., 20., 8.).moved(&turn).unwrap();
        let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        let u = [c, s, 0.];
        let v = [-s, c, 0.];
        // The far side along the turned X, and the top.
        let side = add(u.map(|x| x * 10.), add(v.map(|x| x * 10.), [0., 0., 4.]));
        let mut body = pushed(turned.clone(), side, u, 3.);
        body = pushed(body, add(u.map(|x| x * 5.), add(v.map(|x| x * 10.), [0., 0., 8.])), [0., 0., 1.], 2.);
        let grown = body.offset_solid(1.).unwrap();
        let (widths, height) = sides(&grown);
        for (got, want) in widths.iter().zip([15., 22., 15., 22.]) {
            assert!((got - want).abs() < 1e-9, "{widths:?}");
        }
        assert!((height.abs() - 12.).abs() < 1e-9, "{height}");
        // Same shape as offsetting a box that was drawn that size and turned.
        let drawn = block([0.; 3], 13., 20., 10.).moved(&turn).unwrap().offset_solid(1.).unwrap();
        assert!(near_bounds(grown.bounds(), drawn.bounds()), "{:?} {:?}", grown.bounds(), drawn.bounds());
    }

    fn near_bounds(a: (Point, Point), b: (Point, Point)) -> bool {
        (0..3).all(|i| (a.0[i] - b.0[i]).abs() < 1e-9 && (a.1[i] - b.1[i]).abs() < 1e-9)
    }

    #[test]
    fn offset_after_pulling_either_end_of_a_cylinder() {
        let circle = |x: f64| Profile {
            curves: vec![Curve::Circle { centre: [x, 4., 2.], normal: [1., 0., 0.], radius: 3. }],
            normal: [1., 0., 0.],
        };
        // Drawn from x = 8 towards x = 2.
        let body = Body::extrude_profile(circle(8.), -6.).unwrap();
        let far = pushed(body.clone(), [2., 4., 2.], [-1., 0., 0.], 2.);
        let near = pushed(body, [8., 4., 2.], [1., 0., 0.], 1.);
        let expected = |profile, distance| Body::extrude_profile(profile, distance).unwrap().offset_solid(1.).unwrap();
        assert_eq!(far.offset_solid(1.).unwrap(), expected(circle(8.), -8.));
        assert_eq!(near.offset_solid(1.).unwrap(), expected(circle(9.), -7.));
    }

    #[test]
    fn pulls_that_collapse_or_are_not_whole_sides_are_refused() {
        let base = || block([0.; 3], 10., 20., 8.);
        let message = |body: Body| body.offset_solid(1.).unwrap_err();
        // Pulled in through the far side.
        assert_eq!(message(pushed(base(), [5., 10., 8.], [0., 0., 1.], -8.)), COLLAPSED);
        // On the top's plane but outside the top.
        assert_eq!(message(pushed(base(), [50., 50., 8.], [0., 0., 1.], 2.)), UNSUPPORTED);
        // A normal that isn't the side's.
        assert_eq!(message(pushed(base(), [5., 10., 8.], [0., 0.6, 0.8], 2.)), UNSUPPORTED);
        // A point on an edge belongs to two sides.
        let edge = base()
            .with_feature(crate::Feature::OffsetFace { point: [10., 20., 4.], distance: 1. })
            .unwrap();
        assert_eq!(message(edge), UNSUPPORTED);
        // A hole still can't be kept, pulled or not.
        let drilled = base()
            .with_feature(crate::Feature::Hole { centre: [5., 10., 8.], direction: [0., 0., -1.], diameter: 3. })
            .unwrap();
        let drilled = pushed(drilled, [0., 10., 4.], [-1., 0., 0.], 2.);
        assert!(message(drilled).contains("holes"));
        // Nothing is folded unless every step can be.
        let pulled_then_drilled = pushed(base(), [0., 10., 4.], [-1., 0., 0.], 2.)
            .with_feature(crate::Feature::Hole { centre: [5., 10., 8.], direction: [0., 0., -1.], diameter: 3. })
            .unwrap();
        assert_eq!(message(pulled_then_drilled), UNSUPPORTED);
    }

    #[test]
    fn offset_cylinder_changes_radius_and_both_end_caps() {
        let profile = Profile {
            curves: vec![Curve::Circle {
                centre: [8., 4., 2.],
                normal: [1., 0., 0.],
                radius: 3.,
            }],
            normal: [1., 0., 0.],
        };
        let body = Body::extrude_profile(profile, -6.).unwrap();
        let grown = body.offset_solid(1.25).unwrap();
        let (profile, h) = grown.profile().unwrap();
        assert_eq!(h, -8.5);
        assert_eq!(
            profile.curves,
            [Curve::Circle {
                centre: [9.25, 4., 2.],
                normal: [1., 0., 0.],
                radius: 4.25,
            }]
        );
        assert_eq!(grown.offset_solid(-1.25).unwrap(), body);
        assert!(body.offset_solid(-3.).is_err());
    }
}
