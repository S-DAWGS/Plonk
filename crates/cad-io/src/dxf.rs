//! Flat outlines as DXF (R12 ASCII, millimetres, 1:1), for laser cutting and
//! drawings: lines, arcs and circles written exactly, in the outline's own plane.
use cad_model::{Curve, Point};
use std::fmt::Write;

/// What was written, for the status line and tests.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DxfSummary {
    pub lines: usize,
    pub arcs: usize,
    pub circles: usize,
    pub holes: usize,
    /// Size of the outline in the drawing, mm.
    pub width: f64,
    pub height: f64,
}

/// A 2D frame on the plane with unit `normal`: X along the world axis lying most in
/// the plane, Y = normal × X, so the drawing is the face seen from outside.
pub fn plane_axes(normal: Point) -> (Point, Point) {
    let n = normal;
    let pick = if n[0].abs() < 0.9 {
        [1., 0., 0.]
    } else {
        [0., 1., 0.]
    };
    let along = pick[0] * n[0] + pick[1] * n[1] + pick[2] * n[2];
    let u = [0, 1, 2].map(|i| pick[i] - along * n[i]);
    let l = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
    let u = u.map(|v| v / l);
    let v = [
        n[1] * u[2] - n[2] * u[1],
        n[2] * u[0] - n[0] * u[2],
        n[0] * u[1] - n[1] * u[0],
    ];
    (u, v)
}

/// Drawing axes: X along the outline's longest straight edge (so a tilted or turned
/// part still lies square on the sheet), else along `plane_axes`; Y = normal × X.
fn drawing_axes(loops: &[Vec<Curve>], normal: Point) -> (Point, Point) {
    let longest = loops
        .first()
        .into_iter()
        .flatten()
        .filter_map(|c| match *c {
            Curve::Line { a, b } => Some([b[0] - a[0], b[1] - a[1], b[2] - a[2]]),
            _ => None,
        })
        .max_by(|a, b| dot(*a, *a).total_cmp(&dot(*b, *b)));
    let Some(d) = longest else {
        return plane_axes(normal);
    };
    let along = dot(d, normal);
    let u = [0, 1, 2].map(|i| d[i] - along * normal[i]);
    let l = dot(u, u).sqrt();
    // Point the edge along +X (or +Y for a vertical edge) for a steady result.
    let sign = if u[0].abs() > 1e-9 * l {
        u[0].signum()
    } else {
        u[1].signum()
    };
    let u = u.map(|x| sign * x / l);
    let n = normal;
    let v = [
        n[1] * u[2] - n[2] * u[1],
        n[2] * u[0] - n[0] * u[2],
        n[0] * u[1] - n[1] * u[0],
    ];
    (u, v)
}

/// Project into the face's drawing plane, with the lower-left corner at (0, 0).
pub(crate) fn face_projection(
    loops: &[Vec<Curve>],
    normal: Point,
) -> (impl Fn(Point) -> (f64, f64), [f64; 2]) {
    let (u, v) = drawing_axes(loops, normal);
    let flat = move |p: Point| (dot(p, u), dot(p, v));
    // Bounds from the outer loop (holes lie inside it).
    let (mut lo, mut hi) = (
        (f64::INFINITY, f64::INFINITY),
        (f64::NEG_INFINITY, f64::NEG_INFINITY),
    );
    for curve in loops.first().into_iter().flatten() {
        let mut points: Vec<Point> = curve.samples();
        if let Curve::Circle { centre, radius, .. } = *curve {
            points.clear();
            let (cx, cy) = flat(centre);
            lo = (lo.0.min(cx - radius), lo.1.min(cy - radius));
            hi = (hi.0.max(cx + radius), hi.1.max(cy + radius));
        }
        for p in points {
            let (x, y) = flat(p);
            lo = (lo.0.min(x), lo.1.min(y));
            hi = (hi.0.max(x), hi.1.max(y));
        }
    }
    // Arcs bulge past their sample points by a chord's sagitta at most; take the
    // arcs' exact extremes too, so the corner sits exactly at (0, 0).
    for curve in loops.first().into_iter().flatten() {
        if let Curve::Arc { centre, .. } = *curve {
            let (cx, cy) = flat(centre);
            let r = curve.radius().unwrap();
            let sweep = curve.sweep().unwrap();
            let (sx, sy) = flat(curve.at(0.));
            let a0 = (sy - cy).atan2(sx - cx);
            let ccw = dot(curve_normal(curve), normal) > 0.;
            for k in 0..4 {
                let angle = f64::from(k) * std::f64::consts::FRAC_PI_2;
                let from = if ccw { a0 } else { a0 - sweep };
                let rel = (angle - from).rem_euclid(std::f64::consts::TAU);
                if rel <= sweep {
                    let (x, y) = (cx + r * angle.cos(), cy + r * angle.sin());
                    lo = (lo.0.min(x), lo.1.min(y));
                    hi = (hi.0.max(x), hi.1.max(y));
                }
            }
        }
    }
    let to2 = move |p: Point| {
        let (x, y) = flat(p);
        (x - lo.0, y - lo.1)
    };
    (to2, [hi.0 - lo.0, hi.1 - lo.1])
}

/// DXF text of `loops` (the outer loop first, then holes) lying in the plane with
/// unit `normal`. The drawing's lower-left corner is at (0, 0).
pub fn write_face_dxf(loops: &[Vec<Curve>], normal: Point) -> (String, DxfSummary) {
    let (to2, [width, height]) = face_projection(loops, normal);
    let mut summary = DxfSummary {
        holes: loops.len().saturating_sub(1),
        width,
        height,
        ..DxfSummary::default()
    };
    let mut body = String::new();
    for (index, curves) in loops.iter().enumerate() {
        let layer = if index == 0 { "OUTLINE" } else { "HOLES" };
        for curve in curves {
            match *curve {
                Curve::Line { a, b } => {
                    let ((x1, y1), (x2, y2)) = (to2(a), to2(b));
                    entity(
                        &mut body,
                        "LINE",
                        layer,
                        &[(10, x1), (20, y1), (30, 0.), (11, x2), (21, y2), (31, 0.)],
                    );
                    summary.lines += 1;
                }
                Curve::Circle { centre, radius, .. } => {
                    let (x, y) = to2(centre);
                    entity(
                        &mut body,
                        "CIRCLE",
                        layer,
                        &[(10, x), (20, y), (30, 0.), (40, radius)],
                    );
                    summary.circles += 1;
                }
                Curve::Arc {
                    centre, start, end, ..
                } => {
                    let (cx, cy) = to2(centre);
                    let angle = |p: Point| {
                        let (x, y) = to2(p);
                        (y - cy).atan2(x - cx).to_degrees().rem_euclid(360.)
                    };
                    // DXF arcs run counter-clockwise; one turning the other way seen
                    // from outside the face is written from its end to its start.
                    let (a0, a1) = if dot(curve_normal(curve), normal) > 0. {
                        (angle(start), angle(end))
                    } else {
                        (angle(end), angle(start))
                    };
                    let r = curve.radius().unwrap();
                    entity(
                        &mut body,
                        "ARC",
                        layer,
                        &[(10, cx), (20, cy), (30, 0.), (40, r), (50, a0), (51, a1)],
                    );
                    summary.arcs += 1;
                }
                Curve::Bezier { .. } => unreachable!("faces give lines, arcs and circles only"),
            }
        }
    }
    let mut out = String::new();
    out += "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1009\n9\n$INSUNITS\n70\n4\n9\n$MEASUREMENT\n70\n1\n0\nENDSEC\n";
    out += "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLAYER\n70\n2\n";
    for (name, colour) in [("OUTLINE", 7), ("HOLES", 1)] {
        let _ = write!(
            out,
            "0\nLAYER\n2\n{name}\n70\n0\n62\n{colour}\n6\nCONTINUOUS\n"
        );
    }
    out += "0\nENDTAB\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n";
    out += &body;
    out += "0\nENDSEC\n0\nEOF\n";
    (out, summary)
}

pub(crate) fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn curve_normal(curve: &Curve) -> Point {
    match *curve {
        Curve::Arc { normal, .. } | Curve::Circle { normal, .. } => normal,
        _ => [0., 0., 1.],
    }
}

fn entity(out: &mut String, kind: &str, layer: &str, values: &[(u16, f64)]) {
    let _ = write!(out, "0\n{kind}\n8\n{layer}\n");
    for (code, value) in values {
        // Shortest text that reads back as the same number, with -0 as 0.
        let _ = write!(out, "{code}\n{}\n", value + 0.);
    }
}
