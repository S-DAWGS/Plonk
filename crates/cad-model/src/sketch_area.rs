//! Area and perimeter of the closed shapes in a sketch. Circles and arcs use exact
//! formulas (circular segments), lines use the shoelace sum, and spline pieces are
//! measured along a fine polyline. A loop inside another counts as a hole.
use super::sketch::{closed_loops, cross, dot, length, sub};
use super::{Curve, Point, Profile};
use std::f64::consts::PI;

/// What a sketch's closed shapes add up to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SketchMeasure {
    /// Material area in mm², with holes taken out.
    pub area: f64,
    /// Length of every closed outline in mm, holes included.
    pub perimeter: f64,
    /// How many closed outlines there are.
    pub shapes: usize,
}

impl SketchMeasure {
    /// Volume in cm³ of a cut-out 1 mm thick.
    pub fn cm3_per_mm(&self) -> f64 {
        self.area / 1000.
    }
}

/// Points along a spline piece, enough that the polyline error is far below 1 µm.
fn spline_points(curve: &Curve) -> Vec<Point> {
    (0..=256).map(|k| curve.at(f64::from(k) / 256.)).collect()
}

/// Length of one curve in mm.
pub fn curve_length(curve: &Curve) -> f64 {
    match curve {
        Curve::Line { a, b } => length(sub(*b, *a)),
        Curve::Circle { radius, .. } => 2. * PI * radius,
        Curve::Arc { .. } => curve.radius().unwrap_or(0.) * curve.sweep().unwrap_or(0.),
        Curve::Bezier { .. } => spline_points(curve)
            .windows(2)
            .map(|w| length(sub(w[1], w[0])))
            .sum(),
    }
}

/// Perimeter of a closed profile in mm.
pub fn profile_perimeter(profile: &Profile) -> f64 {
    profile.curves.iter().map(curve_length).sum()
}

/// Exact enclosed area of a closed profile in mm², measured in its own plane.
pub fn profile_area(profile: &Profile) -> f64 {
    let n = profile.normal;
    if let [Curve::Circle { radius, .. }] = profile.curves[..] {
        return PI * radius * radius;
    }
    // Vertices of the chord polygon, plus each arc's circular segment on top.
    let mut vertices: Vec<Point> = Vec::new();
    let mut segments = 0.;
    for curve in &profile.curves {
        match curve {
            Curve::Line { a, .. } => vertices.push(*a),
            Curve::Arc { normal, start, .. } => {
                vertices.push(*start);
                let (r, theta) = (curve.radius().unwrap_or(0.), curve.sweep().unwrap_or(0.));
                let side = if dot(*normal, n) >= 0. { 1. } else { -1. };
                segments += side * 0.5 * r * r * (theta - theta.sin());
            }
            Curve::Bezier { .. } => {
                let pts = spline_points(curve);
                vertices.extend_from_slice(&pts[..pts.len() - 1]);
            }
            Curve::Circle { .. } => {}
        }
    }
    let mut twice = [0.; 3];
    for (i, p) in vertices.iter().enumerate() {
        let c = cross(*p, vertices[(i + 1) % vertices.len()]);
        for k in 0..3 {
            twice[k] += c[k];
        }
    }
    (0.5 * dot(twice, n) + segments).abs()
}

/// Total area and perimeter of the closed shapes in `curves`, or `None` when there
/// are none. A loop inside an odd number of others is a hole and is subtracted.
pub fn measure_sketch(curves: &[Curve]) -> Option<SketchMeasure> {
    let loops: Vec<(Profile, f64)> = closed_loops(curves)
        .into_iter()
        .filter(|p| p.validate().is_ok())
        .map(|p| {
            let area = profile_area(&p);
            (p, area)
        })
        .filter(|(_, area)| area.is_finite() && *area > 1e-9)
        .collect();
    if loops.is_empty() {
        return None;
    }
    let mut area = 0.;
    let mut perimeter = 0.;
    for (i, (profile, own)) in loops.iter().enumerate() {
        let probe = profile.outline().first().copied()?;
        let depth = loops
            .iter()
            .enumerate()
            .filter(|(j, (other, other_area))| {
                *j != i
                    && *other_area > *own
                    && dot(other.normal, profile.normal).abs() > 1. - 1e-9
                    && other.plane_distance(probe).abs() < 1e-6
                    && other.contains(probe)
            })
            .count();
        area += if depth % 2 == 0 { *own } else { -*own };
        perimeter += profile_perimeter(profile);
    }
    Some(SketchMeasure {
        area: area.max(0.),
        perimeter,
        shapes: loops.len(),
    })
}

/// The readout lines for the Tool and Inspector panels.
pub fn readout(measure: &SketchMeasure) -> Vec<String> {
    let mut lines = Vec::new();
    if measure.shapes > 1 {
        lines.push(format!("{} closed shapes", measure.shapes));
    }
    lines.push(format!(
        "Area {} mm² · Perimeter {} mm",
        group(measure.area),
        group(measure.perimeter)
    ));
    lines.push(format!(
        "≈ {:.2} cm³ per mm of thickness",
        measure.cm3_per_mm()
    ));
    lines
}

/// One decimal with thousands separators, like 1,250.0.
fn group(value: f64) -> String {
    let text = format!("{value:.1}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, "0"));
    let (sign, digits) = whole.strip_prefix('-').map_or(("", whole), |d| ("-", d));
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{sign}{out}.{fraction}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const Z: Point = [0., 0., 1.];

    fn line(a: Point, b: Point) -> Curve {
        Curve::Line { a, b }
    }
    fn rect(x: f64, y: f64, w: f64, h: f64) -> Vec<Curve> {
        vec![
            line([x, y, 0.], [x + w, y, 0.]),
            line([x + w, y, 0.], [x + w, y + h, 0.]),
            line([x + w, y + h, 0.], [x, y + h, 0.]),
            line([x, y + h, 0.], [x, y, 0.]),
        ]
    }
    fn circle(x: f64, y: f64, r: f64) -> Curve {
        Curve::Circle {
            centre: [x, y, 0.],
            normal: Z,
            radius: r,
        }
    }

    #[test]
    fn rectangle_10_by_20() {
        let m = measure_sketch(&rect(0., 0., 10., 20.)).unwrap();
        assert!((m.area - 200.).abs() < 1e-9 && (m.perimeter - 60.).abs() < 1e-9);
        assert_eq!(m.shapes, 1);
    }

    #[test]
    fn circle_radius_5() {
        let m = measure_sketch(&[circle(3., 4., 5.)]).unwrap();
        assert!((m.area - 78.539_816_339_7).abs() < 1e-6);
        assert!((m.perimeter - 31.415_926_535_9).abs() < 1e-6);
    }

    #[test]
    fn a_hole_is_subtracted_and_an_island_added_back() {
        let mut curves = rect(0., 0., 20., 20.);
        curves.push(circle(10., 10., 5.));
        let m = measure_sketch(&curves).unwrap();
        assert!((m.area - (400. - PI * 25.)).abs() < 1e-6);
        assert!((m.perimeter - (80. + 10. * PI)).abs() < 1e-6);
        assert_eq!(m.shapes, 2);
        // A small square standing in the hole is material again.
        curves.extend(rect(8., 8., 4., 4.));
        let m = measure_sketch(&curves).unwrap();
        assert!((m.area - (400. - PI * 25. + 16.)).abs() < 1e-6);
        assert_eq!(m.shapes, 3);
    }

    #[test]
    fn separate_shapes_add_up() {
        let mut curves = rect(0., 0., 10., 20.);
        curves.extend(rect(50., 0., 5., 5.));
        curves.push(circle(100., 0., 5.));
        let m = measure_sketch(&curves).unwrap();
        assert!((m.area - (200. + 25. + PI * 25.)).abs() < 1e-6);
        assert_eq!(m.shapes, 3);
    }

    #[test]
    fn a_slot_matches_the_analytic_value() {
        // 10 long between centres, 4 across: rectangle 10 x 4 plus a disc of r = 2.
        let arc = |cx: f64, start: Point, end: Point| Curve::Arc {
            centre: [cx, 2., 0.],
            normal: Z,
            start,
            end,
        };
        let curves = vec![
            line([0., 0., 0.], [10., 0., 0.]),
            arc(10., [10., 0., 0.], [10., 4., 0.]),
            line([10., 4., 0.], [0., 4., 0.]),
            arc(0., [0., 4., 0.], [0., 0., 0.]),
        ];
        let m = measure_sketch(&curves).unwrap();
        assert!((m.area - (40. + PI * 4.)).abs() < 1e-6, "{m:?}");
        assert!((m.perimeter - (20. + 4. * PI)).abs() < 1e-6);
    }

    #[test]
    fn a_rounded_rectangle_drawn_clockwise_with_a_flipped_arc() {
        // 10 x 10 with one corner cut by a concave quarter arc of radius 4.
        let curves = vec![
            line([0., 0., 0.], [10., 0., 0.]),
            line([10., 0., 0.], [10., 10., 0.]),
            line([10., 10., 0.], [4., 10., 0.]),
            // Concave: centre at the corner (0,10), running from (4,10) to (0,6).
            Curve::Arc {
                centre: [0., 10., 0.],
                normal: [0., 0., -1.],
                start: [4., 10., 0.],
                end: [0., 6., 0.],
            },
            line([0., 6., 0.], [0., 0., 0.]),
        ];
        let m = measure_sketch(&curves).unwrap();
        assert!((m.area - (100. - PI * 16. / 4.)).abs() < 1e-6, "{m:?}");
        assert!((m.perimeter - (10. + 10. + 6. + 6. + 2. * PI)).abs() < 1e-6);
    }

    #[test]
    fn open_sketches_have_no_readout() {
        let open = vec![
            line([0., 0., 0.], [10., 0., 0.]),
            line([10., 0., 0.], [10., 10., 0.]),
            line([10., 10., 0.], [0., 10., 0.]),
        ];
        assert!(measure_sketch(&open).is_none());
        assert!(measure_sketch(&[]).is_none());
    }

    #[test]
    fn degenerate_loops_do_not_panic() {
        // A line out and back, a bow-tie and a zero-size circle.
        let back = vec![line([0., 0., 0.], [5., 0., 0.]), line([5., 0., 0.], [0., 0., 0.])];
        let _ = measure_sketch(&back);
        let bow = vec![
            line([0., 0., 0.], [10., 10., 0.]),
            line([10., 10., 0.], [10., 0., 0.]),
            line([10., 0., 0.], [0., 10., 0.]),
            line([0., 10., 0.], [0., 0., 0.]),
        ];
        let _ = measure_sketch(&bow);
        let _ = measure_sketch(&[circle(0., 0., 0.), line([0.; 3], [0.; 3])]);
        let _ = measure_sketch(&[circle(f64::NAN, 0., 1.)]);
    }

    #[test]
    fn readout_text() {
        let m = measure_sketch(&rect(0., 0., 50., 25.)).unwrap();
        assert_eq!(
            readout(&m),
            vec![
                "Area 1,250.0 mm² · Perimeter 150.0 mm".to_string(),
                "≈ 1.25 cm³ per mm of thickness".to_string(),
            ]
        );
        let mut two = rect(0., 0., 10., 10.);
        two.push(circle(50., 0., 2.));
        two.extend(rect(80., 0., 3., 3.));
        assert_eq!(readout(&measure_sketch(&two).unwrap())[0], "3 closed shapes");
    }
}
