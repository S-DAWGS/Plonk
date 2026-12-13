//! A single A4 drill template at full scale.
use crate::dxf::{dot, face_projection};
use cad_model::{Curve, Point};
use std::{
    f64::consts::{PI, TAU},
    fmt::Write,
};

/// Write round hole centres and diameters in millimetres, from the lower-left
/// corner of the selected face's outside outline.
pub fn write_hole_coordinates_csv(loops: &[Vec<Curve>], normal: Point) -> Result<String, String> {
    let Some(outer) = loops.first() else {
        return Err("This face has no usable outline.".into());
    };
    let (project, _) = face_projection(loops, normal);
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    for curve in outer {
        match *curve {
            Curve::Circle { centre, radius, .. } => {
                let (x, y) = project(centre);
                min_x = min_x.min(x - radius);
                min_y = min_y.min(y - radius);
            }
            _ => for point in curve.samples() {
                let (x, y) = project(point);
                min_x = min_x.min(x);
                min_y = min_y.min(y);
            },
        }
    }
    if !min_x.is_finite() || !min_y.is_finite() {
        return Err("This face has no usable outline.".into());
    }
    let mut out = String::from("x_mm,y_mm,diameter_mm\n");
    for hole in loops.iter().skip(1) {
        if let Some((centre, radius)) = round_hole(hole) {
            let (x, y) = project(centre);
            let _ = writeln!(out, "{:.3},{:.3},{:.3}", x - min_x, y - min_y, 2. * radius);
        }
    }
    Ok(out)
}

/// Draw the face as seen from outside, with the outer loop first.
pub fn write_drill_template_svg(
    loops: &[Vec<Curve>],
    normal: Point,
    name: &str,
) -> Result<String, String> {
    let (project, [width, height]) = face_projection(loops, normal);
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return Err("This face has no usable outline.".into());
    }
    // Turn a wide face to fit without changing its scale.
    let rotate = width > 190. + 1e-8 && height <= 190. + 1e-8;
    let (sheet_width, sheet_height) = if rotate {
        (height, width)
    } else {
        (width, height)
    };
    // Keep 10 mm margins and leave room for the name and scale bar.
    if sheet_width > 190. + 1e-8 || sheet_height > 268. + 1e-8 {
        return Err(format!(
            "This face is {width:.1} × {height:.1} mm. The A4 drill template fits up to 190 × 268 mm at full scale."
        ));
    }
    let on_sheet = |p| {
        let (x, y) = project(p);
        let (x, y) = if rotate { (height - y, x) } else { (x, y) };
        (
            (210. - sheet_width) / 2. + x,
            (296. + sheet_height) / 2. - y,
        )
    };
    let mut out = String::from(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"210mm\" height=\"297mm\" viewBox=\"0 0 210 297\">\n\
         <rect width=\"210\" height=\"297\" fill=\"white\"/>\n\
         <g fill=\"none\" stroke=\"black\" stroke-width=\"0.2\">\n",
    );
    for curve in loops.iter().flatten() {
        match *curve {
            Curve::Line { a, b } => {
                let ((x1, y1), (x2, y2)) = (on_sheet(a), on_sheet(b));
                let _ = writeln!(out, "<path d=\"M {x1} {y1} L {x2} {y2}\"/>");
            }
            Curve::Circle { centre, radius, .. } => {
                let (x, y) = on_sheet(centre);
                let _ = writeln!(out, "<circle cx=\"{x}\" cy=\"{y}\" r=\"{radius}\"/>");
            }
            Curve::Arc {
                start,
                end,
                normal: arc_normal,
                ..
            } => {
                let ((x1, y1), (x2, y2)) = (on_sheet(start), on_sheet(end));
                let radius = curve.radius().unwrap();
                let large = u8::from(curve.sweep().unwrap() > PI);
                // SVG Y points down, so a face's counter-clockwise arcs use sweep 0.
                let sweep = u8::from(dot(arc_normal, normal) < 0.);
                let _ = writeln!(
                    out,
                    "<path d=\"M {x1} {y1} A {radius} {radius} 0 {large} {sweep} {x2} {y2}\"/>"
                );
            }
            Curve::Bezier { .. } => return Err("This face has an unsupported outline.".into()),
        }
    }
    out += "<path d=\"M 10 283.5 V 286.5 M 10 285 H 110 M 110 283.5 V 286.5\"/>\n</g>\n";
    let name = xml_text(name);
    let _ = writeln!(
        out,
        "<g font-family=\"sans-serif\" fill=\"black\">\n\
         <text x=\"10\" y=\"11.5\" font-size=\"3.4\">{name}</text>\n\
         <text x=\"114\" y=\"286\" font-size=\"3\">Print at 100% and check this is 100 mm</text>"
    );
    for (centre, radius) in loops.iter().skip(1).filter_map(|hole| round_hole(hole)) {
        let (x, y) = on_sheet(centre);
        let (left, right, top, bottom) = (x - 1.5, x + 1.5, y - 1.5, y + 1.5);
        let (label_x, anchor) = if x <= 175. {
            (x + 2.5, "start")
        } else {
            (x - 2.5, "end")
        };
        let diameter = 2. * radius;
        let size = format!("{diameter:.3}");
        let size = if diameter < 0.001 {
            diameter.to_string()
        } else {
            size.trim_end_matches('0').trim_end_matches('.').to_string()
        };
        let _ = writeln!(
            out,
            "<path class=\"hole-centre\" d=\"M {left} {y} H {right} M {x} {top} V {bottom}\" \
             fill=\"none\" stroke=\"black\" stroke-width=\"0.2\"/>\n\
             <text x=\"{label_x}\" y=\"{y}\" text-anchor=\"{anchor}\" font-size=\"2.8\">Ø{size} mm</text>"
        );
    }
    out += "</g>\n</svg>\n";
    Ok(out)
}

fn round_hole(curves: &[Curve]) -> Option<(Point, f64)> {
    match *curves.first()? {
        Curve::Circle { centre, radius, .. } if curves.len() == 1 => Some((centre, radius)),
        Curve::Arc { centre, normal, .. } => {
            // A circular hole can be split into several arcs in the solid.
            let radius = curves[0].radius()?;
            let mut sweep = 0.;
            for curve in curves {
                let Curve::Arc {
                    centre: other,
                    normal: axis,
                    ..
                } = *curve
                else {
                    return None;
                };
                if (0..3).any(|i| (centre[i] - other[i]).abs() > 1e-7)
                    || (radius - curve.radius()?).abs() > 1e-7
                {
                    return None;
                }
                sweep += dot(axis, normal).signum() * curve.sweep()?;
            }
            ((sweep - TAU).abs() < 1e-7).then_some((centre, radius))
        }
        _ => None,
    }
}

fn xml_text(text: &str) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        match ch {
            '&' => escaped += "&amp;",
            '<' => escaped += "&lt;",
            '>' => escaped += "&gt;",
            '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}' => {
                escaped.push(ch)
            }
            _ => escaped.push(' '),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: Point = [0., 0., 1.];

    fn rectangle(width: f64, height: f64) -> Vec<Curve> {
        let corners = [
            [0., 0., 0.],
            [width, 0., 0.],
            [width, height, 0.],
            [0., height, 0.],
        ];
        (0..4)
            .map(|i| Curve::Line {
                a: corners[i],
                b: corners[(i + 1) % 4],
            })
            .collect()
    }

    #[test]
    fn oversized_face_is_refused_without_scaling() {
        let circle = |radius| {
            vec![Curve::Circle {
                centre: [0.; 3],
                normal: UP,
                radius,
            }]
        };
        let error = write_drill_template_svg(&[circle(96.)], UP, "Disc").unwrap_err();
        assert!(error.contains("192.0 × 192.0 mm"));
        assert!(error.contains("190 × 268 mm"));
        assert!(write_drill_template_svg(&[circle(95.)], UP, "Disc").is_ok());
        assert!(write_drill_template_svg(&[rectangle(270., 30.)], UP, "Strip").is_err());
        assert!(write_drill_template_svg(&[], UP, "Empty").is_err());
    }

    #[test]
    fn wide_face_turns_to_fit_without_scaling() {
        let svg = write_drill_template_svg(&[rectangle(260., 100.)], UP, "Strip").unwrap();
        assert!(svg.contains("M 155 278 L 155 18"));
        assert!(svg.contains("M 155 18 L 55 18"));
    }

    #[test]
    fn hole_coordinates_are_face_local_and_include_diameter() {
        let outline = rectangle(30., 25.)
            .iter()
            .map(|c| c.map_points(|[x, y, z]| [x + 100., y + 40., z]))
            .collect();
        let hole = vec![Curve::Circle {
            centre: [110., 50., 0.],
            normal: UP,
            radius: 2.,
        }];
        let csv = write_hole_coordinates_csv(&[outline, hole], UP).unwrap();
        assert_eq!(csv, "x_mm,y_mm,diameter_mm\n10.000,10.000,4.000\n");
        assert_eq!(write_hole_coordinates_csv(&[rectangle(10., 10.)], UP).unwrap(), "x_mm,y_mm,diameter_mm\n");
        assert!(write_hole_coordinates_csv(&[], UP).is_err());
    }

    #[test]
    fn split_circular_hole_has_one_cross_and_polygonal_hole_has_none() {
        let centre = [10., 10., 0.];
        let (a, b) = ([12., 10., 0.], [8., 10., 0.]);
        let hole = vec![
            Curve::Arc {
                centre,
                normal: UP,
                start: a,
                end: b,
            },
            Curve::Arc {
                centre,
                normal: UP,
                start: b,
                end: a,
            },
        ];
        let polygon = rectangle(4., 3.)
            .iter()
            .map(|curve| curve.map_points(|[x, y, z]| [x + 20., y + 10., z]))
            .collect();
        let svg =
            write_drill_template_svg(&[rectangle(30., 25.), hole, polygon], UP, "<Test>").unwrap();
        assert_eq!(svg.matches(" A 2 2 0 0 0 ").count(), 2);
        assert_eq!(svg.matches("class=\"hole-centre\"").count(), 1);
        assert_eq!(svg.matches(">Ø4 mm</text>").count(), 1);
        assert!(svg.contains("&lt;Test&gt;"));
    }
}
