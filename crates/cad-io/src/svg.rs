//! 1:1 SVG outlines for laser cutting and other vector tools.
use crate::dxf::{dot, face_projection};
use cad_model::{Curve, Point};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SvgSummary {
    pub width: f64,
    pub height: f64,
    pub paths: usize,
}

fn distance(a: Point, b: Point) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

/// Write closed profile loops in millimetres, with their lower-left bounds at (0, 0).
pub fn write_profile_svg(loops: &[Vec<Curve>], normal: Point) -> Result<(String, SvgSummary), String> {
    if loops.is_empty() || loops.iter().any(Vec::is_empty) {
        return Err("Select a sketch with at least one closed profile".into());
    }
    for curves in loops {
        if curves.len() == 1 && matches!(curves[0], Curve::Circle { .. }) { continue; }
        for pair in curves.windows(2) {
            let Some((_, end)) = pair[0].ends() else { return Err("The sketch contains an unsupported profile curve".into()); };
            let Some((start, _)) = pair[1].ends() else { return Err("The sketch contains an unsupported profile curve".into()); };
            if distance(end, start) > 1e-6 { return Err("The sketch profile is open or disconnected".into()); }
        }
        let (Some((start, _)), Some((_, end))) = (curves[0].ends(), curves.last().and_then(Curve::ends)) else {
            return Err("The sketch contains an unsupported profile curve".into());
        };
        if distance(start, end) > 1e-6 { return Err("The sketch profile is open".into()); }
    }
    let (to2, [width, height]) = face_projection(loops, normal);
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return Err("The sketch profile has invalid dimensions".into());
    }
    let y = |p: Point| { let (x, y) = to2(p); (x, height - y) };
    let mut out = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}mm\" height=\"{height}mm\" viewBox=\"0 0 {width} {height}\">\n");
    for loop_curves in loops {
        let first = &loop_curves[0];
        if let Curve::Circle { centre, radius, .. } = *first {
            let (cx, cy0) = y(centre);
            let cy = cy0 + radius;
            let _ = write!(out, "  <path d=\"M {} {} A {radius} {radius} 0 1 0 {} {} A {radius} {radius} 0 1 0 {} {} Z\" fill=\"none\" stroke=\"black\" stroke-width=\"0.1\"/>\n", cx+radius, cy, cx-radius, cy, cx+radius, cy);
            continue;
        }
        let start = match *first {
            Curve::Line { a, .. } | Curve::Bezier { a, .. } => a,
            Curve::Arc { start, .. } => start,
            Curve::Circle { .. } => unreachable!(),
        };
        let (x, yy) = y(start);
        let _ = write!(out, "  <path d=\"M {x} {yy}");
        for (index, curve) in loop_curves.iter().enumerate() {
            match *curve {
                Curve::Line { b, .. } => {
                    if index + 1 == loop_curves.len() && distance(b, start) <= 1e-6 { continue; }
                    let (x, yy) = y(b); let _ = write!(out, " L {x} {yy}");
                }
                Curve::Bezier { c1, c2, b, .. } => {
                    let (x1, y1) = y(c1); let (x2, y2) = y(c2); let (x, yy) = y(b);
                    let _ = write!(out, " C {x1} {y1} {x2} {y2} {x} {yy}");
                }
                Curve::Arc { centre, normal: arc_normal, start, end } => {
                    let radius = curve.radius().unwrap_or_else(|| (0..3).map(|i| (start[i]-centre[i]).powi(2)).sum::<f64>().sqrt());
                    let (x, yy) = y(end);
                    let large = if curve.sweep().is_some_and(|angle| angle > std::f64::consts::PI) { 1 } else { 0 };
                    let sweep = if dot(arc_normal, normal) >= 0. { 0 } else { 1 };
                    let _ = write!(out, " A {radius} {radius} 0 {large} {sweep} {x} {yy}");
                }
                Curve::Circle { .. } => unreachable!(),
            }
        }
        out.push_str(" Z\" fill=\"none\" stroke=\"black\" stroke-width=\"0.1\"/>\n");
    }
    out.push_str("</svg>\n");
    Ok((out, SvgSummary { width, height, paths: loops.len() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle() -> Vec<Curve> {
        let p = [[10., 20., 0.], [40., 20., 0.], [40., 25., 0.], [10., 25., 0.]];
        (0..4).map(|i| Curve::Line { a: p[i], b: p[(i+1)%4] }).collect()
    }

    #[test]
    fn rectangle_is_a_closed_one_to_one_svg_profile() {
        let (svg, summary) = write_profile_svg(&[rectangle()], [0., 0., 1.]).unwrap();
        assert_eq!(summary, SvgSummary { width: 30., height: 5., paths: 1 });
        assert!(svg.contains("width=\"30mm\" height=\"5mm\" viewBox=\"0 0 30 5\""));
        assert!(svg.contains("M 0 5 L 30 5 L 30 0 L 0 0 Z\""), "{svg}");
    }

    #[test]
    fn empty_or_open_profiles_are_rejected() {
        assert!(write_profile_svg(&[], [0., 0., 1.]).is_err());
        assert!(write_profile_svg(
            &[vec![Curve::Line {
                a: [0., 0., 0.],
                b: [1., 0., 0.],
            }]],
            [0., 0., 1.],
        )
        .is_err());
    }

    #[test]
    fn disconnected_curves_and_zero_area_profiles_are_rejected() {
        let disconnected = vec![
            Curve::Line { a: [0., 0., 0.], b: [1., 0., 0.] },
            Curve::Line { a: [2., 0., 0.], b: [2., 1., 0.] },
            Curve::Line { a: [2., 1., 0.], b: [0., 0., 0.] },
        ];
        assert!(write_profile_svg(&[disconnected], [0., 0., 1.]).is_err());
        let collapsed = vec![
            Curve::Line { a: [0., 0., 0.], b: [1., 0., 0.] },
            Curve::Line { a: [1., 0., 0.], b: [2., 0., 0.] },
            Curve::Line { a: [2., 0., 0.], b: [0., 0., 0.] },
        ];
        assert!(write_profile_svg(&[collapsed], [0., 0., 1.]).is_err());
    }
}
