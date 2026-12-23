//! Reading a 2D DXF drawing as sketch curves on the XY plane, in millimetres.
//! LINE, ARC, CIRCLE, LWPOLYLINE and the older POLYLINE (straight and bulged
//! segments) are read exactly; other entities (text, splines, ellipses, ...) are
//! counted and skipped. `$INSUNITS` scales inches, feet, cm and metres to mm.
use cad_model::{Curve, Point};

/// What came in from a DXF file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DxfImport {
    pub curves: Vec<Curve>,
    /// Layer names present on supported or skipped entities (missing names use `0`).
    pub layers: Vec<String>,
    /// Entity names that couldn't be read, with how many of each.
    pub skipped: Vec<(String, usize)>,
    /// Millimetres per drawing unit.
    pub scale: f64,
    /// The unit declared by `$INSUNITS`, when it is one we recognize.
    pub unit_hint: Option<DxfUnitHint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DxfUnitHint { Inches, Feet, Millimetres, Centimetres, Metres, Microinches, Mils, UsSurveyFeet }

impl DxfUnitHint {
    pub fn scale(self) -> f64 {
        match self { Self::Inches => 25.4, Self::Feet => 304.8, Self::Millimetres => 1., Self::Centimetres => 10., Self::Metres => 1000., Self::Microinches => 0.000_025_4, Self::Mils => 0.025_4, Self::UsSurveyFeet => 914.4 }
    }
    pub fn label(self) -> &'static str {
        match self { Self::Inches => "inches", Self::Feet => "feet", Self::Millimetres => "millimetres", Self::Centimetres => "centimetres", Self::Metres => "metres", Self::Microinches => "microinches", Self::Mils => "mils", Self::UsSurveyFeet => "US survey feet" }
    }
}

const UP: Point = [0., 0., 1.];

fn units_hint(code: i64) -> Option<DxfUnitHint> {
    match code {
        1 => Some(DxfUnitHint::Inches), 2 => Some(DxfUnitHint::Feet), 4 => Some(DxfUnitHint::Millimetres),
        5 => Some(DxfUnitHint::Centimetres), 6 => Some(DxfUnitHint::Metres), 8 => Some(DxfUnitHint::Microinches),
        9 => Some(DxfUnitHint::Mils), 10 => Some(DxfUnitHint::UsSurveyFeet), _ => None,
    }
}

/// One entity: its name and group codes in order.
struct Entity<'a> {
    kind: &'a str,
    codes: Vec<(i32, &'a str)>,
}

impl Entity<'_> {
    fn layer(&self) -> &str {
        self.codes.iter().find(|(code, _)| *code == 8).map_or("0", |(_, value)| *value)
    }
    fn number(&self, code: i32) -> Option<f64> {
        self.codes
            .iter()
            .find(|(c, _)| *c == code)
            .and_then(|(_, v)| v.parse().ok())
    }
    fn get(&self, code: i32, default: f64) -> f64 {
        self.number(code).unwrap_or(default)
    }
    /// Seen from below (extrusion direction −Z), x is mirrored.
    fn mirrored(&self) -> bool {
        self.get(230, 1.) < 0.
    }
}

fn pairs(text: &str) -> impl Iterator<Item = Result<(i32, &str), &'static str>> {
    let mut lines = text.lines().map(str::trim);
    std::iter::from_fn(move || {
        let code = lines.next()?;
        match lines.next() {
            Some(value) => Some(code.parse::<i32>().map(|code| (code, value)).map_err(|_| {
                "This doesn't look like a DXF text file (binary DXF isn't supported)"
            })),
            None if code.is_empty() => None,
            None => Some(Err("This doesn't look like a DXF text file")),
        }
    })
}

/// Points (x, y, bulge) to lines and arcs; `closed` joins the last back to the first.
fn polyline(vertices: &[(f64, f64, f64)], closed: bool, scale: f64, mirror: bool) -> Vec<Curve> {
    let at = |x: f64, y: f64| [if mirror { -x } else { x } * scale, y * scale, 0.];
    let mut curves = Vec::new();
    let count = if closed {
        vertices.len()
    } else {
        vertices.len().saturating_sub(1)
    };
    for i in 0..count {
        let (x1, y1, bulge) = vertices[i];
        let (x2, y2, _) = vertices[(i + 1) % vertices.len()];
        let (a, b) = (at(x1, y1), at(x2, y2));
        let chord = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        if chord < 1e-9 {
            continue;
        }
        // Mirroring flips the turning direction too.
        let bulge = if mirror { -bulge } else { bulge };
        if bulge.abs() < 1e-12 {
            curves.push(Curve::Line { a, b });
            continue;
        }
        // Bulge = tan(angle / 4), positive turning counter-clockwise from a to b.
        let mid = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
        let left = [-(b[1] - a[1]) / chord, (b[0] - a[0]) / chord];
        let h = chord / 2. * (1. - bulge * bulge) / (2. * bulge);
        let centre = [mid[0] + left[0] * h, mid[1] + left[1] * h, 0.];
        // Keep vertex order for a sweepable chain. A clockwise bulge is
        // counter-clockwise about -Z; swapping endpoints would draw the same
        // arc but disconnect the ordered sketch from its neighbours.
        curves.push(Curve::Arc {
            centre,
            normal: if bulge > 0. { UP } else { [0., 0., -1.] },
            start: a,
            end: b,
        });
    }
    curves
}

/// Read the drawing's entities (outside blocks) as curves on the XY plane.
pub fn read_dxf(text: &str) -> Result<DxfImport, String> {
    read_dxf_with_scale(text, None)
}

/// Read a DXF, optionally using a caller-confirmed millimetres-per-unit scale.
pub fn read_dxf_with_scale(text: &str, scale_override: Option<f64>) -> Result<DxfImport, String> {
    read_dxf_for_layer(text, scale_override, None)
}

/// Read only entities on `layer`; absent DXF layer names belong to layer `0`.
pub fn read_dxf_layer(text: &str, layer: &str) -> Result<DxfImport, String> {
    read_dxf_layer_with_scale(text, layer, None)
}

/// Read only entities on `layer`, optionally using a caller-confirmed millimetres-per-unit scale.
pub fn read_dxf_layer_with_scale(text: &str, layer: &str, scale_override: Option<f64>) -> Result<DxfImport, String> {
    read_dxf_for_layer(text, scale_override, Some(layer))
}

fn read_dxf_for_layer(text: &str, scale_override: Option<f64>, selected_layer: Option<&str>) -> Result<DxfImport, String> {
    let mut groups = pairs(text).peekable();
    let mut unit_hint = None;
    let mut section = "";
    let mut entities: Vec<Entity<'_>> = Vec::new();
    while let Some(pair) = groups.next() {
        let (code, value) = pair?;
        if code == 0 && value == "SECTION" {
            section = groups.next().transpose()?.map_or("", |(_, value)| value);
            continue;
        }
        if code == 0 && value == "ENDSEC" {
            section = "";
            continue;
        }
        if section == "HEADER" && code == 9 && value == "$INSUNITS" {
            if let Some(Ok((_, units))) = groups.peek() {
                if let Ok(units) = units.parse::<i64>() {
                    unit_hint = units_hint(units);
                }
            }
        }
        if section == "ENTITIES" && code == 0 {
            entities.push(Entity {
                kind: value,
                codes: Vec::new(),
            });
        } else if section == "ENTITIES" {
            if let Some(entity) = entities.last_mut() {
                entity.codes.push((code, value));
            }
        }
    }

    let scale = scale_override.unwrap_or_else(|| unit_hint.map_or(1., DxfUnitHint::scale));
    if !scale.is_finite() || scale <= 0. { return Err("DXF scale must be a positive finite number".into()); }

    let mut layers: Vec<String> = entities.iter().filter(|e| !matches!(e.kind, "VERTEX" | "SEQEND"))
        .map(|e| e.layer().to_string()).collect();
    layers.sort();
    layers.dedup();
    let mut curves = Vec::new();
    let mut skipped: Vec<(String, usize)> = Vec::new();
    let mut skip = |kind: &str| match skipped.iter_mut().find(|(k, _)| k == kind) {
        Some((_, n)) => *n += 1,
        None => skipped.push((kind.to_string(), 1)),
    };
    let mut index = 0;
    while index < entities.len() {
        let e = &entities[index];
        index += 1;
        let include = selected_layer.is_none_or(|layer| e.layer() == layer);
        if !include {
            if e.kind == "POLYLINE" {
                while index < entities.len() && entities[index].kind == "VERTEX" { index += 1; }
                if entities.get(index).is_some_and(|s| s.kind == "SEQEND") { index += 1; }
            }
            continue;
        }
        let m = if e.mirrored() { -1. } else { 1. };
        let xy = |x: f64, y: f64| [m * x * scale, y * scale, 0.];
        match e.kind {
            "LINE" => {
                let a = xy(e.get(10, 0.), e.get(20, 0.));
                let b = xy(e.get(11, 0.), e.get(21, 0.));
                let curve = Curve::Line { a, b };
                if curve.validate().is_ok() {
                    curves.push(curve);
                }
            }
            "CIRCLE" => {
                let curve = Curve::Circle {
                    centre: xy(e.get(10, 0.), e.get(20, 0.)),
                    normal: UP,
                    radius: e.get(40, 0.) * scale,
                };
                if curve.validate().is_ok() {
                    curves.push(curve);
                } else {
                    skip("CIRCLE");
                }
            }
            "ARC" => {
                let (cx, cy, r) = (e.get(10, 0.), e.get(20, 0.), e.get(40, 0.));
                let (mut a0, mut a1) = (e.get(50, 0.), e.get(51, 360.));
                if m < 0. {
                    (a0, a1) = (180. - a1, 180. - a0);
                }
                let centre = xy(cx, cy);
                let point = |deg: f64| {
                    let t = deg.to_radians();
                    [
                        centre[0] + r * scale * t.cos(),
                        centre[1] + r * scale * t.sin(),
                        0.,
                    ]
                };
                let sweep = (a1 - a0).rem_euclid(360.);
                let curve = if sweep < 1e-9 {
                    Curve::Circle {
                        centre,
                        normal: UP,
                        radius: r * scale,
                    }
                } else {
                    Curve::Arc {
                        centre,
                        normal: UP,
                        start: point(a0),
                        end: point(a1),
                    }
                };
                if curve.validate().is_ok() {
                    curves.push(curve);
                } else {
                    skip("ARC");
                }
            }
            "LWPOLYLINE" => {
                let closed = e.get(70, 0.) as i64 & 1 == 1;
                let mut vertices: Vec<(f64, f64, f64)> = Vec::new();
                let mut x = None;
                for (code, value) in &e.codes {
                    let v: f64 = value.parse().unwrap_or(0.);
                    match code {
                        10 => x = Some(v),
                        20 => {
                            if let Some(x) = x.take() {
                                vertices.push((x, v, 0.));
                            }
                        }
                        42 => {
                            if let Some(last) = vertices.last_mut() {
                                last.2 = v;
                            }
                        }
                        _ => {}
                    }
                }
                curves.extend(polyline(&vertices, closed, scale, m < 0.));
            }
            "POLYLINE" => {
                let flags = e.get(70, 0.) as i64;
                let mirror = m < 0.;
                let mut vertices = Vec::new();
                while index < entities.len() && entities[index].kind == "VERTEX" {
                    let v = &entities[index];
                    vertices.push((v.get(10, 0.), v.get(20, 0.), v.get(42, 0.)));
                    index += 1;
                }
                if entities.get(index).is_some_and(|s| s.kind == "SEQEND") {
                    index += 1;
                }
                // 3D polylines and meshes (flags 8, 16, 64) aren't flat outlines.
                if flags & (8 | 16 | 64) != 0 {
                    skip("POLYLINE");
                } else {
                    curves.extend(polyline(&vertices, flags & 1 == 1, scale, mirror));
                }
            }
            other => skip(other),
        }
    }
    if curves.is_empty() {
        return Err(if skipped.is_empty() {
            "The DXF has no lines, arcs, circles or polylines".into()
        } else {
            format!(
                "Nothing to import: only {}",
                skipped
                    .iter()
                    .map(|(k, n)| format!("{n} {k}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        });
    }
    Ok(DxfImport {
        curves,
        layers,
        skipped,
        scale,
        unit_hint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::closed_loops;

    fn area(curves: &[Curve]) -> Vec<f64> {
        let mut areas: Vec<f64> = closed_loops(curves).iter().map(|p| p.area()).collect();
        areas.sort_by(|a, b| b.total_cmp(a));
        areas
    }

    #[test]
    fn our_own_face_dxf_reads_back_as_closed_loops() {
        let text = include_str!("../../../docs/face-dxf/mounting-plate-rounded-top.dxf");
        let read = read_dxf(text).unwrap();
        assert_eq!(read.scale, 1.);
        assert!(read.skipped.is_empty());
        assert_eq!(read.curves.len(), 12);
        let loops = area(&read.curves);
        // An outline and four holes, all closed.
        assert_eq!(loops.len(), 5);
        // Writing it back gives the same entities.
        let profile = &closed_loops(&read.curves)[0];
        let (_, summary) = crate::write_face_dxf(std::slice::from_ref(&profile.curves), UP);
        assert_eq!(
            summary.lines + summary.arcs + summary.circles,
            profile.curves.len()
        );
    }

    #[test]
    fn polylines_bulges_and_inches() {
        // A 2 x 1 inch slot: two straight sides and two half-circle ends (bulge 1).
        let text = "0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n1\n0\nENDSEC\n\
                    0\nSECTION\n2\nENTITIES\n\
                    0\nLWPOLYLINE\n8\n0\n90\n4\n70\n1\n\
                    10\n0\n20\n0\n10\n2\n20\n0\n42\n1\n10\n2\n20\n1\n10\n0\n20\n1\n42\n1\n\
                    0\nTEXT\n1\nhello\n\
                    0\nENDSEC\n0\nEOF\n";
        let read = read_dxf(text).unwrap();
        assert_eq!(read.scale, 25.4);
        assert_eq!(read.unit_hint, Some(DxfUnitHint::Inches));
        assert_eq!(read.skipped, vec![("TEXT".to_string(), 1)]);
        assert_eq!(read.curves.len(), 4);
        let inch: f64 = 25.4;
        let expected = 2. * inch * inch + std::f64::consts::PI * (0.5 * inch).powi(2);
        let got = area(&read.curves)[0];
        assert!((got - expected).abs() / expected < 1e-3, "{got} {expected}");
        assert!(read.curves.iter().all(|c| c.validate().is_ok()));
    }

    #[test]
    fn recognizes_millimetre_header_and_explicit_scale_wins() {
        let text = "0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nCIRCLE\n10\n0\n20\n0\n40\n2\n0\nENDSEC\n0\nEOF\n";
        let mm = read_dxf(text).unwrap();
        assert_eq!(mm.unit_hint, Some(DxfUnitHint::Millimetres));
        assert_eq!(mm.scale, 1.);
        let overridden = read_dxf_with_scale(text, Some(25.4)).unwrap();
        assert_eq!(overridden.unit_hint, Some(DxfUnitHint::Millimetres));
        assert_eq!(overridden.scale, 25.4);
        let Curve::Circle { radius, .. } = overridden.curves[0] else { panic!() };
        assert_eq!(radius, 50.8);
    }

    #[test]
    fn rejects_invalid_scale_override_and_unknown_unit_is_unhinted() {
        let text = "0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n0\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nCIRCLE\n40\n1\n0\nENDSEC\n0\nEOF\n";
        assert_eq!(read_dxf(text).unwrap().unit_hint, None);
        assert!(read_dxf_with_scale(text, Some(0.)).unwrap_err().contains("positive"));
    }

    #[test]
    fn clockwise_bulges_preserve_open_tangent_paths_and_mirrored_direction() {
        let bulge = -(std::f64::consts::PI / 8.).tan();
        let points = [(-5., 0., 0.), (0., 0., bulge), (5., -5., 0.), (5., -10., 0.)];
        for old in [false, true] {
            for mirror in [false, true] {
                let normal = if mirror { -1 } else { 1 };
                let mut text = "0\nSECTION\n2\nENTITIES\n".to_owned();
                text.push_str(&format!("0\n{}\n70\n0\n230\n{normal}\n", if old { "POLYLINE" } else { "LWPOLYLINE" }));
                if !old {
                    text.push_str("90\n4\n");
                }
                for (x, y, b) in points {
                    if old {
                        text.push_str("0\nVERTEX\n");
                    }
                    text.push_str(&format!("10\n{x}\n20\n{y}\n42\n{b}\n"));
                }
                if old {
                    text.push_str("0\nSEQEND\n");
                }
                text.push_str("0\nENDSEC\n0\nEOF\n");
                let got = read_dxf(&text).unwrap();
                assert!(got.skipped.is_empty());
                assert_eq!(got.curves.len(), 3);
                for adjacent in got.curves.windows(2) {
                    assert_eq!(adjacent[0].ends().unwrap().1, adjacent[1].ends().unwrap().0);
                }
                let sign = if mirror { -1. } else { 1. };
                let (start, tangent) = cad_model::sweep_start(&got.curves).unwrap();
                assert_eq!(start, [-5. * sign, 0., 0.]);
                assert_eq!(tangent, [sign, 0., 0.]);
                assert_eq!(got.curves[1].ends(), Some(([0., 0., 0.], [5. * sign, -5., 0.])));
                assert!((got.curves[1].sweep().unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
                let midpoint = got.curves[1].at(0.5);
                assert!((midpoint[0] - sign * 5. / 2_f64.sqrt()).abs() < 1e-9);
                assert!((midpoint[1] - (5. / 2_f64.sqrt() - 5.)).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn clockwise_closed_slots_still_close_with_correct_area() {
        let vertices = [(0., 0., 0.), (2., 0., -1.), (2., -1., 0.), (0., -1., -1.)];
        for mirror in [false, true] {
            let curves = polyline(&vertices, true, 1., mirror);
            assert_eq!(curves.len(), 4);
            for (a, b) in curves.iter().zip(curves.iter().cycle().skip(1)) {
                assert_eq!(a.ends().unwrap().1, b.ends().unwrap().0);
            }
            let loops = area(&curves);
            assert_eq!(loops.len(), 1);
            let expected = 2. + std::f64::consts::PI / 4.;
            assert!((loops[0] - expected).abs() / expected < 1e-3, "{loops:?}");
        }
    }

    #[test]
    fn old_style_polyline_and_arc() {
        let text = "0\nSECTION\n2\nENTITIES\n\
                    0\nPOLYLINE\n66\n1\n70\n1\n\
                    0\nVERTEX\n10\n0\n20\n0\n0\nVERTEX\n10\n10\n20\n0\n0\nVERTEX\n10\n10\n20\n10\n\
                    0\nSEQEND\n\
                    0\nARC\n10\n0\n20\n0\n40\n5\n50\n0\n51\n90\n\
                    0\nENDSEC\n0\nEOF\n";
        let read = read_dxf(text).unwrap();
        assert_eq!(read.curves.len(), 4);
        assert!((area(&read.curves)[0] - 50.).abs() < 1e-9);
        let Curve::Arc { start, end, .. } = read.curves[3] else {
            panic!("{:?}", read.curves[3])
        };
        assert!((start[0] - 5.).abs() < 1e-9 && (end[1] - 5.).abs() < 1e-9);
    }

    #[test]
    fn junk_is_a_readable_error() {
        assert!(read_dxf("hello\nworld\n").is_err());
        assert!(read_dxf("0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n")
            .unwrap_err()
            .contains("no lines"));
    }

    #[test]
    fn selecting_a_layer_keeps_its_entity_geometry() {
        let text = "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nCUT\n10\n1\n20\n2\n11\n4\n21\n6\n0\nCIRCLE\n8\nNOTES\n10\n20\n20\n30\n40\n5\n0\nENDSEC\n0\nEOF\n";
        let all = read_dxf(text).unwrap();
        assert_eq!(all.layers, vec!["CUT", "NOTES"]);
        let selected = read_dxf_layer(text, "CUT").unwrap();
        assert_eq!(selected.curves.len(), 1);
        assert_eq!(selected.curves[0], Curve::Line { a: [1., 2., 0.], b: [4., 6., 0.] });
    }

    #[test]
    fn missing_entity_layer_name_uses_layer_zero() {
        let text = "0\nSECTION\n2\nENTITIES\n0\nLINE\n10\n0\n20\n0\n11\n3\n21\n4\n0\nENDSEC\n0\nEOF\n";
        let read = read_dxf(text).unwrap();
        assert_eq!(read.layers, vec!["0"]);
        let selected = read_dxf_layer(text, "0").unwrap();
        assert_eq!(selected.curves, read.curves);
    }
}
