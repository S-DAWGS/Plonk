//! Equal face offsets for solids whose original shape can be preserved exactly.

use crate::{Body, Curve, Point, Profile};

const NO_DISTANCE: &str = "Enter a finite, nonzero offset.";
const COLLAPSED: &str = "That offset makes a dimension too small or too large.";
const UNSUPPORTED: &str = "Offset Solid works on plain boxes and straight circular extrusions. It cannot keep holes, fillets, or imported geometry yet.";

pub(crate) fn offset(body: &Body, d: f64) -> Result<Body, &'static str> {
    if !d.is_finite() || d == 0. {
        return Err(NO_DISTANCE);
    }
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
    let (w, h) = (width + 2. * d, depth + 2. * d);
    if w <= 0. || h <= 0. || !w.is_finite() || !h.is_finite() {
        return Err(COLLAPSED);
    }
    let low = add(add(p, u.map(|x| -x * d)), v.map(|x| -x * d));
    let along = u.map(|x| x * w);
    let across = v.map(|x| x * h);
    let corners = [
        low,
        add(low, along),
        add(add(low, along), across),
        add(low, across),
    ];
    Ok((0..4)
        .map(|i| Curve::Line {
            a: corners[i],
            b: corners[(i + 1) % 4],
        })
        .collect())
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
