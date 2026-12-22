use cad_model::{
    AnimationKey, AnimationPose, Body, BooleanOp, Curve, Cylinder, Document, Feature, ItemInfo,
    Layer, Profile, ProfileSolid, Tessellator,
};
use std::io::{self, Write};

mod csv;
pub use csv::csv_field;
mod parts_report;
pub use parts_report::{write_parts_report, PartRow, PLA_DENSITY_G_CM3};
mod drill_template;
mod excellon;
pub use excellon::{read_excellon, ExcellonHole, ExcellonImport};
mod dxf;
mod limits;
mod manifest;
pub use manifest::write_body_manifest;
pub use limits::{
    read_scene, read_scene_with, read_text_limited, Limits, MAX_BOOLEAN_DEPTH, MAX_SCENE_BYTES,
    MAX_STEP_BYTES,
};
mod dxf_read;
pub use dxf_read::{read_dxf, read_dxf_layer, read_dxf_layer_with_scale, read_dxf_with_scale, DxfImport, DxfUnitHint};
mod svg_read;
pub use svg_read::{read_svg, SvgImport};
mod profile_solid;
mod stl;
mod stl_import;
pub use stl_import::{import_stl, import_stl_with_budget, imported_mesh_bounds};
mod svg;
mod threemf;
pub use threemf::{write_3mf, ThreeMf};
pub use drill_template::write_drill_template_svg;
pub use drill_template::write_hole_coordinates_csv;
pub use dxf::{plane_axes, write_face_dxf, DxfSummary};
pub use svg::{write_profile_svg, SvgSummary};
mod workplane;
mod csv_points;
pub use csv_points::{read_xy_csv, MAX_XY_CSV_BYTES};
pub use stl::{
    check_stl, open_mesh_name, prepare_stl, prepare_stl_checked, read_stl, write_stl, StlCheck,
    StlPrepareError,
};

pub const DEMO: &str = include_str!("../../../examples/bracket.cadscene");

/// A conservative suggestion from mesh dimensions. This never changes geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrientationHint {
    ZTallest,
    ZNotTallest,
    Ambiguous,
}

/// Compare axis-aligned bounds, treating near-equal dimensions as ambiguous.
pub fn orientation_hint(size: [f64; 3]) -> OrientationHint {
    if size.iter().any(|v| !v.is_finite() || *v <= 0.) {
        return OrientationHint::Ambiguous;
    }
    let mut axes = size;
    axes.sort_by(f64::total_cmp);
    if axes[2] / axes[1] < 1.25 {
        OrientationHint::Ambiguous
    } else if size[2] == axes[2] {
        OrientationHint::ZTallest
    } else {
        OrientationHint::ZNotTallest
    }
}

#[cfg(test)]
mod orientation_hint_tests {
    use super::*;

    #[test]
    fn distinguishes_tall_flat_and_ambiguous_bounds() {
        assert_eq!(orientation_hint([10., 12., 30.]), OrientationHint::ZTallest);
        assert_eq!(orientation_hint([30., 12., 10.]), OrientationHint::ZNotTallest);
        assert_eq!(orientation_hint([10., 11., 12.]), OrientationHint::Ambiguous);
        assert_eq!(orientation_hint([0., 10., 30.]), OrientationHint::Ambiguous);
        assert_eq!(orientation_hint([f64::NAN, 10., 30.]), OrientationHint::Ambiguous);
    }
}

/// Write closed sketch contours as a 1:1 SVG drawing in millimetres.
pub fn write_sketch_svg(curves: &[Curve], label: &str) -> Result<String, String> {
    use std::fmt::Write as _;
    let profiles = cad_model::closed_loops(curves);
    if profiles.is_empty() {
        return Err("This sketch has no closed outline to export.".into());
    }
    let mut paths = Vec::new();
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for profile in profiles {
        let (u, v) = dxf::plane_axes(profile.normal);
        let points: Vec<[f64; 2]> = profile.curves.iter().flat_map(|curve| curve.samples())
            .map(|p| [p[0]*u[0]+p[1]*u[1]+p[2]*u[2], p[0]*v[0]+p[1]*v[1]+p[2]*v[2]])
            .collect();
        if points.is_empty() { continue; }
        for p in &points {
            min_x = min_x.min(p[0]); min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]); max_y = max_y.max(p[1]);
        }
        paths.push(points);
    }
    if paths.is_empty() || ![min_x,min_y,max_x,max_y].iter().all(|v| v.is_finite()) {
        return Err("This sketch has no exportable outline.".into());
    }
    let width = (max_x-min_x).max(0.001);
    let height = (max_y-min_y).max(0.001);
    let mut out = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width:.6}mm\" height=\"{height:.6}mm\" viewBox=\"0 0 {width:.6} {height:.6}\">\n<title>");
    for c in label.chars() { match c { '&' => out.push_str("&amp;"), '<' => out.push_str("&lt;"), '>' => out.push_str("&gt;"), '"' => out.push_str("&quot;"), '\'' => out.push_str("&apos;"), _ => out.push(c) } }
    out.push_str("</title>\n<g fill=\"none\" stroke=\"black\" stroke-width=\"0.1\">\n");
    for points in paths {
        out.push_str("<path d=\"");
        for (i,p) in points.iter().enumerate() {
            let x=p[0]-min_x; let y=max_y-p[1];
            let _ = write!(out, "{} {:.6} {:.6}", if i==0 {"M"} else {"L"}, x, y);
            if i+1 < points.len() { out.push(' '); }
        }
        out.push_str(" Z\"/>\n");
    }
    out.push_str("</g>\n</svg>\n");
    Ok(out)
}
const FACES: &str = "cadscene 14 mm";
/// Version 15 adds `study` lines: Motion Studio joints and Fit Check entries.
const STUDY: &str = "cadscene 15 mm";
const ANIMATION: &str = "cadscene 16 mm";
/// Version 17 adds `pcb |…` lines: the circuit board's KiCad file, verbatim.
const PCB: &str = "cadscene 17 mm";
/// Version 18 adds `thread` steps, and `param` lines: named sizes, what they
/// drive, and sketch constraints.
const V18: &str = "cadscene 18 mm";
const V19: &str = "cadscene 19 mm";
/// Version 20 adds `sch |…` lines: the schematic's `.cassch` file, verbatim.
const V20: &str = "cadscene 20 mm";
const V21: &str = "cadscene 21 mm";
const SHAPING: &str = "cadscene 13 mm";
const SWEEP: &str = "cadscene 12 mm";
const WORKPLANES: &str = "cadscene 11 mm";
const PROFILE_SOLIDS: &str = "cadscene 10 mm";
const COMBINED: &str = "cadscene 9 mm";
const OUTLINE: &str = "cadscene 8 mm";
const SOLIDS: &str = "cadscene 7 mm";
const CURVES: &str = "cadscene 6 mm";
const FEATURES: &str = "cadscene 5 mm";
const SKETCH: &str = "cadscene 4 mm";
const RELATIVE: &str = "cadscene 3 mm";
const EXTENDED: &str = "cadscene 2 mm";
const HEADER: &str = "cadscene 1 mm";

/// Read scene text within the default [`Limits`].
pub fn decode(text: &str) -> Result<Document, String> {
    decode_with(text, &Limits::DEFAULT)
}

/// Read scene text, refusing it if it is longer, holds more STEP text or nests
/// Booleans deeper than `limits` allow.
pub fn decode_with(text: &str, limits: &Limits) -> Result<Document, String> {
    if text.len() as u64 > limits.scene_bytes {
        return Err(limits::too_big("This scene", text.len() as u64, limits.scene_bytes));
    }
    // STEP text across every imported body so far.
    let mut step_bytes = 0usize;
    let mut mesh_triangles = 0usize;
    let mut lines = text.split_terminator('\n');
    let header = lines.next();
    let crlf = header.is_some_and(|line| line.ends_with('\r'));
    let version = match header.map(|line| line.strip_suffix('\r').unwrap_or(line)) {
        Some(HEADER) => 1,
        Some(EXTENDED) => 2,
        Some(RELATIVE) => 3,
        Some(SKETCH) => 4,
        Some(FEATURES) => 5,
        Some(CURVES) => 6,
        Some(SOLIDS) => 7,
        Some(OUTLINE) => 8,
        Some(COMBINED) => 9,
        Some(PROFILE_SOLIDS) => 10,
        Some(WORKPLANES) => 11,
        Some(SWEEP) => 12,
        Some(SHAPING) => 13,
        Some(FACES) => 14,
        Some(STUDY) => 15,
        Some(ANIMATION) => 16,
        Some(PCB) => 17,
        Some(V18) => 18,
        Some(V19) => 19,
        Some(V20) => 20,
        Some(V21) => 21,
        _ => {
            return Err(format!(
                "expected {HEADER}, {EXTENDED}, {RELATIVE}, {SKETCH}, {FEATURES}, {CURVES}, {SOLIDS}, {OUTLINE}, {COMBINED}, {PROFILE_SOLIDS}, {WORKPLANES}, {SWEEP}, {SHAPING}, {FACES}, {STUDY}, {ANIMATION}, {PCB}, {V18}, {V19}, {V20} or {V21}"
            ));
        }
    };
    let mut workplanes = workplane::Workplanes::default();
    let mut bodies: Vec<Body> = Vec::new();
    // Sketches: optional outliner details and their curves.
    let mut sketches: Vec<(Option<ItemInfo>, Vec<Curve>)> = Vec::new();
    let mut layers: Vec<Layer> = Vec::new();
    let mut metas: Vec<(usize, ItemInfo)> = Vec::new();
    // A prism body or extrude feature collecting its `seg` lines.
    let mut pending: Option<Pending> = None;
    // Open `begin` blocks: the operation, its line, and the bodies read before it.
    let mut nested: Vec<(BooleanOp, usize, Vec<Body>)> = Vec::new();
    // An `import` line: its box, placement and line number, and STEP text so far.
    let mut importing: Option<([f64; 18], usize, String)> = None;
    let mut study: Vec<String> = Vec::new();
    let mut pcb: Vec<String> = Vec::new();
    let mut schematic: Vec<String> = Vec::new();
    let mut params: Vec<String> = Vec::new();
    let mut keyframes = Vec::new();
    let mut textures = Vec::new();
    let mut lines = lines.enumerate();
    while let Some((index, line)) = lines.next() {
        // Board lines keep their own spacing: they are a file inside the file.
        if version >= 17 {
            if let Some(rest) = line.trim_start().strip_prefix("pcb |") {
                // LF scenes can contain a board that uses CRLF.
                let rest = if crlf {
                    rest.strip_suffix('\r').unwrap_or(rest)
                } else {
                    rest
                };
                pcb.push(rest.to_string());
                continue;
            }
        }
        if version >= 20 {
            if let Some(rest) = line.trim_start().strip_prefix("sch |") {
                let rest = if crlf {
                    rest.strip_suffix('\r').unwrap_or(rest)
                } else {
                    rest
                };
                schematic.push(rest.to_string());
                continue;
            }
        }
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // STEP text lines all start with `|`, so these can't be mistaken for it.
        if version >= 21 {
            if let Some(rest) = line.strip_prefix("texture ") {
                textures.push((index + 2, rest));
                continue;
            }
        }
        if version >= 18 {
            if let Some(rest) = line.strip_prefix("param ") {
                params.push(rest.trim().to_string());
                continue;
            }
        }
        // Motion and fit setup: kept as text for the app to read.
        if version >= 15 {
            if let Some(rest) = line.strip_prefix("study ") {
                study.push(rest.trim().to_string());
                continue;
            }
        }
        if version >= 16 && nested.is_empty() {
            if let Some(rest) = line.strip_prefix("keyframe ") {
                keyframes.push((index + 2, rest));
                continue;
            }
        }
        let mut fields = line.split_whitespace();
        let at = || format!("line {}: expected box x y z width depth height", index + 2);
        let kind = fields.next();
        let lineno = index + 2;
        if let Some((_, _, text)) = importing.as_mut() {
            if let Some(rest) = line.strip_prefix('|') {
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                step_bytes = step_bytes.saturating_add(rest.len() + 1);
                if step_bytes > limits.step_bytes {
                    return Err(format!(
                        "line {lineno}: {}",
                        limits::too_big(
                            "The imported STEP text",
                            step_bytes as u64,
                            limits.step_bytes as u64
                        )
                    ));
                }
                text.push_str(rest);
                text.push('\n');
                continue;
            }
        }
        if let Some((v, start, text)) = importing.take() {
            bodies.push(imported_body(v, start, text)?);
        }
        if version >= 19 && kind == Some("mesh") {
            if !nested.is_empty() { return Err(format!("line {lineno}: STL meshes cannot be used in solid operations.")); }
            finish(&mut pending, &mut bodies)?;
            let (body, count) = stl_import::read_scene_mesh(line.strip_prefix("mesh").unwrap_or(""), cad_model::MAX_SCENE_MESH_TRIANGLES - mesh_triangles)
                .map_err(|e| format!("line {lineno}: {e}"))?;
            mesh_triangles += count;
            bodies.push(body);
            continue;
        }
        if version >= 9 && kind == Some("import") {
            finish(&mut pending, &mut bodies)?;
            let bad = || format!("line {lineno}: expected import and 18 numbers");
            let mut v = [0f64; 18];
            for value in &mut v {
                *value = fields
                    .next()
                    .ok_or_else(bad)?
                    .parse::<f64>()
                    .map_err(|_| bad())?;
            }
            if fields.next().is_some() {
                return Err(bad());
            }
            importing = Some((v, lineno, String::new()));
            continue;
        }
        if version >= 9 && kind == Some("round") {
            finish(&mut pending, &mut bodies)?;
            let bad = || {
                format!(
                    "line {lineno}: expected round fillet|chamfer size, then {} numbers per edge",
                    if version >= 13 { 9 } else { 6 }
                )
            };
            let bevel = match fields.next() {
                Some("fillet") => false,
                Some("chamfer") => true,
                _ => return Err(bad()),
            };
            let numbers = fields
                .map(|f| f.parse::<f64>().map_err(|_| bad()))
                .collect::<Result<Vec<_>, _>>()?;
            // Version 13 adds each edge's middle point; older files have straight
            // edges, whose middle is halfway.
            let per = if version >= 13 { 9 } else { 6 };
            if numbers.len() < per + 1 || (numbers.len() - 1) % per != 0 {
                return Err(bad());
            }
            let edges = numbers[1..]
                .chunks_exact(per)
                .map(|c| {
                    let (a, b) = ([c[0], c[1], c[2]], [c[3], c[4], c[5]]);
                    let mid = if per == 9 {
                        [c[6], c[7], c[8]]
                    } else {
                        [0, 1, 2].map(|i| 0.5 * (a[i] + b[i]))
                    };
                    [a, b, mid]
                })
                .collect();
            let body = bodies
                .last_mut()
                .ok_or_else(|| format!("line {lineno}: feature before any body"))?;
            *body = body
                .drawn()
                .with_feature(Feature::Round {
                    edges,
                    size: numbers[0],
                    bevel,
                })
                .map_err(|e| format!("line {lineno}: {e}"))?;
            continue;
        }
        if version >= 7 && kind == Some("seg") {
            let name = fields.next().unwrap_or("");
            let curve = parse_curve(name, &mut fields, lineno)?;
            pending
                .as_mut()
                .ok_or_else(|| {
                    format!("line {lineno}: seg needs a prism or extrude line before it")
                })?
                .curves
                .push(curve);
            continue;
        }
        finish(&mut pending, &mut bodies)?;
        if (version >= 10 && matches!(kind, Some("revolve" | "loft")))
            || (version >= 12 && kind == Some("sweep"))
        {
            bodies.push(profile_solid::decode(
                kind.unwrap(),
                fields,
                lineno,
                &mut lines,
            )?);
            continue;
        }
        if version >= 9 && kind == Some("begin") {
            // The body inside `begin op` ... `end` combines into the body before it.
            let op = fields
                .next()
                .and_then(BooleanOp::parse)
                .filter(|_| fields.next().is_none())
                .ok_or_else(|| format!("line {lineno}: expected begin union|subtract|intersect"))?;
            if bodies.is_empty() {
                return Err(format!("line {lineno}: begin before any body"));
            }
            if nested.len() >= limits.boolean_depth {
                return Err(format!(
                    "line {lineno}: Booleans nest more than {} deep",
                    limits.boolean_depth
                ));
            }
            nested.push((op, lineno, std::mem::take(&mut bodies)));
            continue;
        }
        if version >= 9 && kind == Some("end") {
            let (op, start, outer) = nested
                .pop()
                .ok_or_else(|| format!("line {lineno}: end without begin"))?;
            let inner = std::mem::replace(&mut bodies, outer);
            let [other] = <[Body; 1]>::try_from(inner)
                .map_err(|_| format!("line {start}: a begin block holds exactly one body"))?;
            let body = bodies.last_mut().expect("begin checked for a body");
            *body = body
                .drawn()
                .with_feature(Feature::Boolean {
                    op,
                    body: Box::new(other),
                })
                .map_err(|e| format!("line {start}: {e}"))?;
            continue;
        }
        if !nested.is_empty()
            && matches!(
                kind,
                Some(
                    "layer"
                        | "meta"
                        | "sketch"
                        | "line"
                        | "circle"
                        | "arc"
                        | "workplane"
                        | "active-workplane"
                )
            )
        {
            return Err(format!(
                "line {lineno}: only bodies and their features go inside begin ... end"
            ));
        }
        if version >= 11 && matches!(kind, Some("workplane" | "active-workplane")) {
            workplanes.line(kind.unwrap(), fields, lineno)?;
            continue;
        }
        if version >= 8 && kind == Some("layer") {
            let bad = || format!("line {lineno}: expected layer visible locked name");
            let flag = |v: Option<&str>| match v {
                Some("1") => Ok(true),
                Some("0") => Ok(false),
                _ => Err(bad()),
            };
            let (visible, locked) = (flag(fields.next())?, flag(fields.next())?);
            let name = fields.collect::<Vec<_>>().join(" ");
            layers.push(Layer {
                name,
                visible,
                locked,
            });
            continue;
        }
        if version >= 8 && matches!(kind, Some("meta" | "sketch")) {
            let name = kind.unwrap();
            let bad = || format!("line {lineno}: expected {name} layer visible name");
            let layer = fields
                .next()
                .ok_or_else(bad)?
                .parse::<usize>()
                .map_err(|_| bad())?;
            let visible = match fields.next() {
                Some("1") => true,
                Some("0") => false,
                _ => return Err(bad()),
            };
            let info = ItemInfo {
                name: fields.collect::<Vec<_>>().join(" "),
                visible,
                layer,
            };
            if name == "sketch" {
                sketches.push((Some(info), Vec::new()));
            } else {
                if bodies.is_empty() {
                    return Err(format!("line {lineno}: meta before any body"));
                }
                metas.push((bodies.len() - 1, info));
            }
            continue;
        }
        if version >= 7 && matches!(kind, Some("prism" | "extrude")) {
            let name = kind.unwrap();
            let bad = || format!("line {lineno}: expected {name} nx ny nz distance");
            let mut v = [0f64; 4];
            for value in &mut v {
                *value = fields
                    .next()
                    .ok_or_else(bad)?
                    .parse::<f64>()
                    .map_err(|_| bad())?;
            }
            if fields.next().is_some() {
                return Err(bad());
            }
            pending = Some(Pending {
                feature: name == "extrude",
                normal: [v[0], v[1], v[2]],
                distance: v[3],
                curves: Vec::new(),
                line: lineno,
            });
            continue;
        }
        if version >= 14 && matches!(kind, Some("removeface" | "offsetface")) {
            finish(&mut pending, &mut bodies)?;
            let name = kind.unwrap();
            let count = if name == "removeface" { 3 } else { 4 };
            let bad = || format!("line {lineno}: expected {name} and {count} numbers");
            let v = fields
                .map(|f| f.parse::<f64>().map_err(|_| bad()))
                .collect::<Result<Vec<_>, _>>()?;
            if v.len() != count {
                return Err(bad());
            }
            let point = [v[0], v[1], v[2]];
            let feature = if name == "removeface" {
                Feature::RemoveFace { point }
            } else {
                Feature::OffsetFace {
                    point,
                    distance: v[3],
                }
            };
            let body = bodies
                .last_mut()
                .ok_or_else(|| format!("line {lineno}: feature before any body"))?;
            *body = body
                .drawn()
                .with_feature(feature)
                .map_err(|e| format!("line {lineno}: {e}"))?;
            continue;
        }
        if version >= 13 && kind == Some("draft") {
            finish(&mut pending, &mut bodies)?;
            let bad = || format!("line {lineno}: expected draft and 13 numbers");
            let v = fields
                .map(|f| f.parse::<f64>().map_err(|_| bad()))
                .collect::<Result<Vec<_>, _>>()?;
            if v.len() != 13 {
                return Err(bad());
            }
            let p = |i: usize| [v[i], v[i + 1], v[i + 2]];
            let body = bodies
                .last_mut()
                .ok_or_else(|| format!("line {lineno}: feature before any body"))?;
            *body = body
                .drawn()
                .with_feature(Feature::Draft {
                    point: p(0),
                    normal: p(3),
                    direction: p(6),
                    neutral: p(9),
                    angle: v[12],
                })
                .map_err(|e| format!("line {lineno}: {e}"))?;
            continue;
        }
        if version >= 6 && matches!(kind, Some("line" | "circle" | "arc" | "bezier")) {
            let curve = parse_curve(kind.unwrap(), &mut fields, lineno)?;
            if sketches.is_empty() {
                sketches.push((None, Vec::new()));
            }
            sketches.last_mut().unwrap().1.push(curve);
            continue;
        }
        if (version >= 5 && matches!(kind, Some("hole" | "fillet")))
            || (version >= 9 && matches!(kind, Some("chamfer" | "shell" | "push")))
        {
            // A feature line applies to the body on the line before it.
            let bad = || {
                format!(
                    "line {}: expected {} and 7 numbers",
                    index + 2,
                    kind.unwrap()
                )
            };
            let mut v = [0f64; 7];
            for value in &mut v {
                *value = fields
                    .next()
                    .ok_or_else(bad)?
                    .parse::<f64>()
                    .map_err(|_| bad())?;
            }
            if fields.next().is_some() {
                return Err(bad());
            }
            let (a, b) = ([v[0], v[1], v[2]], [v[3], v[4], v[5]]);
            let feature = match kind {
                Some("hole") => Feature::Hole {
                    centre: a,
                    direction: b,
                    diameter: v[6],
                },
                Some("fillet") => Feature::Fillet {
                    start: a,
                    end: b,
                    radius: v[6],
                },
                Some("chamfer") => Feature::Chamfer {
                    start: a,
                    end: b,
                    distance: v[6],
                },
                Some("push") => Feature::Push {
                    point: a,
                    normal: b,
                    distance: v[6],
                },
                _ => Feature::Shell {
                    point: a,
                    normal: b,
                    thickness: v[6],
                },
            };
            let body = bodies
                .last_mut()
                .ok_or_else(|| format!("line {}: feature before any body", index + 2))?;
            *body = body
                .with_feature(feature)
                .map_err(|e| format!("line {}: {e}", index + 2))?;
            continue;
        }
        if kind == Some("thread") && version >= 18 {
            let bad = || {
                format!("line {lineno}: expected thread external|internal right|left startXYZ axisXYZ radialXYZ diameter pitch length clearance")
            };
            let internal = match fields.next() {
                Some("external") => false,
                Some("internal") => true,
                _ => return Err(bad()),
            };
            let left = match fields.next() {
                Some("right") => false,
                Some("left") => true,
                _ => return Err(bad()),
            };
            let mut v = [0.; 13];
            for n in &mut v {
                *n = fields.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
            }
            if fields.next().is_some() {
                return Err(bad());
            }
            let [x, y, z, dx, dy, dz, rx, ry, rz, diameter, pitch, length, clearance] = v;
            let body = bodies.last_mut().ok_or_else(bad)?;
            *body = body
                .with_feature(Feature::Thread(cad_model::Thread {
                    start: [x, y, z],
                    axis: [dx, dy, dz],
                    radial: [rx, ry, rz],
                    diameter,
                    pitch,
                    length,
                    clearance,
                    internal,
                    left,
                }))
                .map_err(|e| format!("line {lineno}: {e}"))?;
            continue;
        }
        let drilled = match kind {
            Some("extrude-rect") if version >= 4 => false,
            Some("box") => false,
            Some("drilled-box") if version >= 2 => true,
            _ => return Err(at()),
        };
        let mut values = [0.; 11];
        let count = match (drilled, version) {
            (false, _) => 6,
            (true, 3..=4) => 9,
            // Earlier versions 5–9 could save either representation in a layered
            // scene. The encoder writes the relative form for all versions since 3.
            (true, 5..) if fields.clone().count() == 9 => 9,
            _ => 11,
        };
        for value in &mut values[..count] {
            *value = fields.next().ok_or_else(at)?.parse().map_err(|_| at())?;
        }
        if fields.next().is_some() {
            return Err(at());
        }
        let [x, y, z, w, d, h, ..] = values;
        if kind == Some("extrude-rect") {
            bodies.push(
                Body::extrude_rectangle([x, y, z], w, d, h)
                    .map_err(|e| format!("line {}: {e}", index + 2))?,
            );
            continue;
        }
        let body = Body::new([x, y, z], [w, d, h]).and_then(|body| match &values[6..count] {
            [] => Ok(body),
            &[u, v, radius] => body.drill_through([u, v], radius),
            &[cx, cy, cz, radius, length] => {
                body.subtract(Cylinder::new([cx, cy, cz], radius, length)?)
            }
            _ => unreachable!("field count determined by scene version and body kind"),
        });
        bodies.push(body.map_err(|e| format!("line {}: {e}", index + 2))?);
    }
    if let Some((v, start, text)) = importing.take() {
        bodies.push(imported_body(v, start, text)?);
    }
    finish(&mut pending, &mut bodies)?;
    if let Some((_, line, _)) = nested.last() {
        return Err(format!("line {line}: begin without end"));
    }
    let mut doc = Document::from_bodies(bodies);
    for (info, curves) in sketches {
        if !curves.is_empty() {
            doc.load_sketch(curves, info);
        }
    }
    doc.set_layers(layers);
    workplanes.apply(&mut doc)?;
    for (index, info) in metas {
        let id = doc.id_at(index).expect("meta follows a body");
        doc.set_body_info(id, info);
    }
    // In the file a body is `#position`; in the document it's `#number`.
    let study = study
        .iter()
        .filter_map(|line| map_bodies(line, |p| doc.id_at(p).map(|id| id.number())))
        .collect();
    doc.set_study(study);
    let params = params
        .iter()
        .filter_map(|line| map_param_bodies(line, |p| doc.id_at(p).map(|id| id.number())))
        .collect();
    doc.set_params(params);
    doc.set_pcb(pcb);
    doc.set_schematic(schematic);
    for (lineno, line) in textures {
        let (body, settings) = line
            .split_once(' ')
            .ok_or_else(|| format!("line {lineno}: expected texture, body number and settings"))?;
        let id = body
            .parse()
            .ok()
            .and_then(|n| doc.id_at(n))
            .ok_or_else(|| format!("line {lineno}: texture for a body that isn't there"))?;
        let texture = cad_model::Texture::parse(settings).map_err(|e| format!("line {lineno}: {e}"))?;
        doc.set_texture(id, Some(texture));
    }
    for (line, record) in keyframes {
        let error = || format!("line {line}: expected keyframe BODY TIME_MS X Y Z RX RY RZ");
        let mut fields = record.split_whitespace();
        let body: usize = fields
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or_else(error)?;
        let time_ms = fields
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or_else(error)?;
        let mut numbers = [0.; 6];
        for number in &mut numbers {
            *number = fields
                .next()
                .and_then(|v| v.parse().ok())
                .ok_or_else(error)?;
        }
        if fields.next().is_some() {
            return Err(error());
        }
        let id = doc
            .id_at(body)
            .ok_or_else(|| format!("line {line}: keyframe body does not exist"))?;
        let [x, y, z, rx, ry, rz] = numbers;
        let key = AnimationKey {
            time_ms,
            pose: AnimationPose {
                offset: [x, y, z],
                angles: [rx, ry, rz],
            },
        };
        doc.animation_mut()
            .set(id, key)
            .map_err(|err| format!("line {line}: {err}"))?;
    }
    Ok(doc)
}

/// An imported body from its `import` numbers (box, then placement) and STEP text.
fn imported_body(v: [f64; 18], line: usize, text: String) -> Result<Body, String> {
    if text.trim().is_empty() {
        return Err(format!("line {line}: import needs | STEP lines after it"));
    }
    if v.iter().any(|n| !n.is_finite())
        || v[3..6].iter().any(|n| *n <= 0.)
        || (0..3).any(|i| !(v[i] + v[i + 3]).is_finite())
    {
        return Err(format!(
            "line {line}: import needs finite bounds and placement, and a positive size"
        ));
    }
    let Body::Imported { block, step, .. } =
        Body::imported(text, [v[0], v[1], v[2]], [v[3], v[4], v[5]])
    else {
        unreachable!()
    };
    let mut placement = [0.; 12];
    placement.copy_from_slice(&v[6..]);
    Ok(Body::Imported {
        block,
        step,
        placement,
        features: Vec::new(),
    })
}

/// A `prism` or `extrude` line whose profile `seg` lines are still being read.
struct Pending {
    feature: bool,
    normal: [f64; 3],
    distance: f64,
    curves: Vec<Curve>,
    line: usize,
}

/// Turn a finished `prism` into a body, or an `extrude` into a feature of the body
/// before it.
fn finish(pending: &mut Option<Pending>, bodies: &mut Vec<Body>) -> Result<(), String> {
    let Some(p) = pending.take() else {
        return Ok(());
    };
    let line = p.line;
    let profile = Profile {
        curves: p.curves,
        normal: p.normal,
    };
    if p.feature {
        let body = bodies
            .last_mut()
            .ok_or_else(|| format!("line {line}: extrude before any body"))?;
        *body = body
            .with_feature(Feature::Extrude {
                profile,
                distance: p.distance,
            })
            .map_err(|e| format!("line {line}: {e}"))?;
    } else {
        bodies.push(
            Body::extrude_profile(profile, p.distance).map_err(|e| format!("line {line}: {e}"))?,
        );
    }
    Ok(())
}

/// Read one `line`, `circle` or `arc` curve's numbers.
fn parse_curve<'a>(
    name: &str,
    fields: &mut impl Iterator<Item = &'a str>,
    lineno: usize,
) -> Result<Curve, String> {
    let count = match name {
        "line" => 6,
        "circle" => 7,
        "arc" | "bezier" => 12,
        _ => {
            return Err(format!(
                "line {lineno}: expected line, circle, arc or bezier"
            ))
        }
    };
    let bad = || format!("line {lineno}: expected {name} and {count} numbers");
    let mut v = Vec::with_capacity(count);
    for _ in 0..count {
        v.push(
            fields
                .next()
                .ok_or_else(bad)?
                .parse::<f64>()
                .map_err(|_| bad())?,
        );
    }
    if fields.next().is_some() {
        return Err(bad());
    }
    let p = |i: usize| [v[i], v[i + 1], v[i + 2]];
    let curve = match name {
        "line" => Curve::Line { a: p(0), b: p(3) },
        "circle" => Curve::Circle {
            centre: p(0),
            normal: p(3),
            radius: v[6],
        },
        "bezier" => Curve::Bezier {
            a: p(0),
            c1: p(3),
            c2: p(6),
            b: p(9),
        },
        _ => Curve::Arc {
            centre: p(0),
            normal: p(3),
            start: p(6),
            end: p(9),
        },
    };
    curve
        .validate()
        .map_err(|e| format!("line {lineno}: {e}"))?;
    Ok(curve)
}

/// One curve as text: `line ...`, `circle ...` or `arc ...`.
fn curve_text(curve: &Curve) -> String {
    let join = |ps: &[[f64; 3]]| {
        ps.iter()
            .flat_map(|p| p.iter())
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(" ")
    };
    match *curve {
        Curve::Line { a, b } => format!("line {}", join(&[a, b])),
        Curve::Circle {
            centre,
            normal,
            radius,
        } => format!("circle {} {radius}", join(&[centre, normal])),
        Curve::Arc {
            centre,
            normal,
            start,
            end,
        } => format!("arc {}", join(&[centre, normal, start, end])),
        Curve::Bezier { a, c1, c2, b } => format!("bezier {}", join(&[a, c1, c2, b])),
    }
}

fn write_profile(
    out: &mut impl Write,
    head: &str,
    profile: &Profile,
    distance: f64,
) -> io::Result<()> {
    let [nx, ny, nz] = profile.normal;
    writeln!(out, "{head} {nx} {ny} {nz} {distance}")?;
    for curve in &profile.curves {
        writeln!(out, "seg {}", curve_text(curve))?;
    }
    Ok(())
}

fn write_features(out: &mut impl Write, features: &[Feature]) -> io::Result<()> {
    for feature in features {
        match feature {
            Feature::Thread(t) => {
                write!(
                    out,
                    "thread {} {}",
                    if t.internal { "internal" } else { "external" },
                    if t.left { "left" } else { "right" }
                )?;
                for value in t.numbers() {
                    write!(out, " {value}")?;
                }
                writeln!(out)?;
            }
            Feature::Hole {
                centre: [x, y, z],
                direction: [dx, dy, dz],
                diameter,
            } => writeln!(out, "hole {x} {y} {z} {dx} {dy} {dz} {diameter}")?,
            Feature::Fillet {
                start: [x1, y1, z1],
                end: [x2, y2, z2],
                radius,
            } => writeln!(out, "fillet {x1} {y1} {z1} {x2} {y2} {z2} {radius}")?,
            Feature::Extrude { profile, distance } => {
                write_profile(out, "extrude", profile, *distance)?
            }
            Feature::Chamfer {
                start: [x1, y1, z1],
                end: [x2, y2, z2],
                distance,
            } => writeln!(out, "chamfer {x1} {y1} {z1} {x2} {y2} {z2} {distance}")?,
            Feature::Shell {
                point: [x, y, z],
                normal: [nx, ny, nz],
                thickness,
            } => writeln!(out, "shell {x} {y} {z} {nx} {ny} {nz} {thickness}")?,
            Feature::Push {
                point: [x, y, z],
                normal: [nx, ny, nz],
                distance,
            } => writeln!(out, "push {x} {y} {z} {nx} {ny} {nz} {distance}")?,
            Feature::Round { edges, size, bevel } => {
                let kind = if *bevel { "chamfer" } else { "fillet" };
                write!(out, "round {kind} {size}")?;
                for edge in edges {
                    for v in edge.concat() {
                        write!(out, " {v}")?;
                    }
                }
                writeln!(out)?;
            }
            Feature::RemoveFace { point: [x, y, z] } => writeln!(out, "removeface {x} {y} {z}")?,
            Feature::OffsetFace {
                point: [x, y, z],
                distance,
            } => writeln!(out, "offsetface {x} {y} {z} {distance}")?,
            Feature::Draft {
                point,
                normal,
                direction,
                neutral,
                angle,
            } => {
                write!(out, "draft")?;
                for v in [*point, *normal, *direction, *neutral].concat() {
                    write!(out, " {v}")?;
                }
                writeln!(out, " {angle}")?;
            }
            Feature::Boolean { op, body } => {
                writeln!(out, "begin {}", op.keyword())?;
                write_body(out, body)?;
                writeln!(out, "end")?;
            }
        }
    }
    Ok(())
}

/// One body and its features; bodies combined into it are written inside.
fn write_body(out: &mut impl Write, body: &Body) -> io::Result<()> {
    let [x, y, z] = body.origin();
    let [w, d, h] = body.size();
    if let Some(recipe) = body.profile_solid() {
        profile_solid::write(out, recipe)?;
        write_features(out, body.features())?;
    } else if let Some((profile, distance)) = body.profile() {
        write_profile(out, "prism", profile, distance)?;
        write_features(out, body.features())?;
    } else if let Some(([sx, sy, sz], height)) = body.extrusion() {
        writeln!(out, "extrude-rect {sx} {sy} {sz} {w} {d} {height}")?;
        write_features(out, body.features())?;
    } else if let Body::DrilledBox { hole, .. } = body {
        let [u, v] = hole.centre();
        let radius = hole.radius();
        writeln!(out, "drilled-box {x} {y} {z} {w} {d} {h} {u} {v} {radius}")?;
    } else if let Body::ImportedMesh { facets, placement, .. } = body {
        stl_import::write_scene_mesh(out, facets, placement)?;
    } else if let Body::Imported {
        step, placement, ..
    } = body
    {
        write!(out, "import {x} {y} {z} {w} {d} {h}")?;
        for value in placement {
            write!(out, " {value}")?;
        }
        writeln!(out)?;
        for line in step.lines() {
            writeln!(out, "| {line}")?;
        }
        write_features(out, body.features())?;
    } else {
        writeln!(out, "box {x} {y} {z} {w} {d} {h}")?;
    }
    Ok(())
}

/// `line` with every `#n` body reference passed through `map`; `None` if any
/// body can't be mapped.
fn map_bodies(line: &str, map: impl Fn(usize) -> Option<usize>) -> Option<String> {
    let words: Option<Vec<String>> = line
        .split_whitespace()
        .map(
            |word| match word.strip_prefix('#').map(str::parse::<usize>) {
                Some(Ok(n)) => map(n).map(|m| format!("#{m}")),
                _ => Some(word.to_string()),
            },
        )
        .collect();
    words.map(|w| w.join(" "))
}

/// [`map_bodies`] for a `param` line. Text after the first `|` (a template's
/// title, a slider's label and help) is kept exactly as written: only the
/// words before it can name bodies.
fn map_param_bodies(line: &str, map: impl Fn(usize) -> Option<usize>) -> Option<String> {
    match line.split_once('|') {
        Some((words, text)) => {
            let words = map_bodies(words, map)?;
            Some(if words.is_empty() { format!("|{text}") } else { format!("{words} |{text}") })
        }
        None => map_bodies(line, map),
    }
}

pub fn encode(doc: &Document, mut out: impl Write) -> io::Result<()> {
    doc.check_mesh_budget(0)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let mut text = Vec::new();
    encode_lines(doc, &mut text)?;
    // Splines, edges with middle points and drafts need version 13; it reads every
    // older line too, so the whole file takes the newer header.
    let body = String::from_utf8_lossy(&text);
    let (first, rest) = body.split_once('\n').unwrap_or((&body, ""));
    let shaping = rest.lines().any(|line| {
        let word = line.split_whitespace().next().unwrap_or("");
        let second = line.split_whitespace().nth(1).unwrap_or("");
        matches!(word, "bezier" | "round" | "draft")
            || (matches!(word, "seg" | "path") && second == "bezier")
    });
    let faces = rest.lines().any(|line| {
        matches!(
            line.split_whitespace().next(),
            Some("removeface" | "offsetface")
        )
    });
    let header = if doc.has_textures() {
        V21
    } else if !doc.schematic().is_empty() {
        V20
    } else if doc.bodies().iter().any(Body::is_mesh) {
        V19
    } else if !doc.params().is_empty() || rest.lines().any(|line| line.starts_with("thread ")) {
        V18
    } else if !doc.pcb().is_empty() {
        PCB
    } else if doc.ids().any(|id| !doc.animation().keys(id).is_empty()) {
        ANIMATION
    } else if !doc.study().is_empty() {
        STUDY
    } else if faces {
        FACES
    } else if shaping {
        SHAPING
    } else {
        first
    };
    writeln!(out, "{header}")?;
    out.write_all(rest.as_bytes())
}

fn encode_lines(doc: &Document, mut out: impl Write) -> io::Result<()> {
    let solids = doc.bodies().iter().any(|b| {
        b.profile().is_some()
            || b.features()
                .iter()
                .any(|f| matches!(f, Feature::Extrude { .. }))
    });
    // Version 8 keeps layers, names, visibility and how curves group into sketches.
    let outline = !doc.curves().is_empty() || !doc.outline_is_default();
    let combined = doc.bodies().iter().any(|b| {
        matches!(b, Body::Imported { .. })
            || b.features().iter().any(|f| {
                matches!(
                    f,
                    Feature::Boolean { .. }
                        | Feature::Chamfer { .. }
                        | Feature::Shell { .. }
                        | Feature::Push { .. }
                        | Feature::Round { .. }
                )
            })
    });
    let header = if doc
        .bodies()
        .iter()
        .any(profile_solid::requires_sweep_version)
    {
        SWEEP
    } else if !doc.workplanes().is_empty() {
        WORKPLANES
    } else if doc.bodies().iter().any(profile_solid::requires_version) {
        PROFILE_SOLIDS
    } else if combined {
        COMBINED
    } else if outline {
        OUTLINE
    } else if solids {
        SOLIDS
    } else if !doc.curves().is_empty() {
        CURVES
    } else if doc.bodies().iter().any(|b| !b.features().is_empty()) {
        FEATURES
    } else if doc.bodies().iter().any(|b| b.extrusion().is_some()) {
        SKETCH
    } else if doc
        .bodies()
        .iter()
        .any(|body| matches!(body, Body::DrilledBox { .. }))
    {
        RELATIVE
    } else {
        HEADER
    };
    writeln!(out, "{header}")?;
    workplane::write(doc, &mut out)?;
    let flag = |b: bool| if b { 1 } else { 0 };
    if outline {
        for layer in doc.layers() {
            writeln!(
                out,
                "layer {} {} {}",
                flag(layer.visible),
                flag(layer.locked),
                layer.name
            )?;
        }
    }
    for (id, body) in doc.ids().zip(doc.bodies()) {
        write_body(&mut out, body)?;
        if outline {
            let info = doc.body_info(id);
            writeln!(
                out,
                "meta {} {} {}",
                info.layer,
                flag(info.visible),
                info.name
            )?;
        }
    }
    for (index, id) in doc.ids().enumerate() {
        if let Some(texture) = doc.texture(id) {
            writeln!(out, "texture {index} {}", texture.encode())?;
        }
    }
    if outline {
        for (id, members) in doc.sketches() {
            let info = doc.sketch_info(id);
            writeln!(
                out,
                "sketch {} {} {}",
                info.layer,
                flag(info.visible),
                info.name
            )?;
            for index in members {
                writeln!(out, "{}", curve_text(&doc.curves()[index]))?;
            }
        }
    }
    // Bodies by position in the file; lines about deleted bodies are left out.
    for line in doc.pcb() {
        writeln!(out, "pcb |{line}")?;
    }
    for line in doc.schematic() {
        writeln!(out, "sch |{line}")?;
    }
    for line in doc.params() {
        let by_position = map_param_bodies(line, |n| {
            doc.body_numbered(n).and_then(|id| doc.index_of(id))
        });
        if let Some(line) = by_position {
            writeln!(out, "param {line}")?;
        }
    }
    for line in doc.study() {
        let by_position = map_bodies(line, |n| {
            doc.body_numbered(n).and_then(|id| doc.index_of(id))
        });
        if let Some(line) = by_position {
            writeln!(out, "study {line}")?;
        }
    }
    for (index, id) in doc.ids().enumerate() {
        for key in doc.animation().keys(id) {
            let [x, y, z] = key.pose.offset;
            let [rx, ry, rz] = key.pose.angles;
            writeln!(
                out,
                "keyframe {index} {} {x} {y} {z} {rx} {ry} {rz}",
                key.time_ms
            )?;
        }
    }
    Ok(())
}

pub fn write_obj(doc: &Document, kernel: &impl Tessellator, mut out: impl Write) -> io::Result<()> {
    writeln!(out, "# millimetres; Z up")?;
    let mut offset = 1;
    for (index, (id, body)) in doc.ids().zip(doc.bodies()).enumerate() {
        writeln!(out, "o Body_{}", index + 1)?;
        let mesh = doc
            .print_mesh(id, kernel.tessellate(body))
            .map_err(io::Error::other)?;
        for [x, y, z] in &mesh.vertices {
            writeln!(out, "v {x} {y} {z}")?;
        }
        for [a, b, c] in mesh.triangles {
            writeln!(out, "f {} {} {}", a + offset, b + offset, c + offset)?;
        }
        offset += mesh.vertices.len();
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sketch_svg_is_closed_scaled_in_mm_and_escapes_label() {
        let mut doc = Document::default();
        let curves = vec![
            Curve::Line { a: [0.,0.,0.], b: [12.,0.,0.] },
            Curve::Line { a: [12.,0.,0.], b: [12.,5.,0.] },
            Curve::Line { a: [12.,5.,0.], b: [0.,5.,0.] },
            Curve::Line { a: [0.,5.,0.], b: [0.,0.,0.] },
        ];
        doc.load_sketch(curves.clone(), None);
        let svg = write_sketch_svg(&curves, "A <B & C>").unwrap();
        assert!(svg.contains("width=\"12.000000mm\" height=\"5.000000mm\""));
        assert!(svg.contains("viewBox=\"0 0 12.000000 5.000000\""));
        assert!(svg.contains("A &lt;B &amp; C&gt;"));
        assert_eq!(svg.matches("<path ").count(), 1);
        assert!(svg.contains(" Z\"/>"));
        let open = vec![Curve::Line { a: [0.,0.,0.], b: [1.,0.,0.] }];
        assert!(write_sketch_svg(&open, "Open").unwrap_err().contains("no closed outline"));
    }
    #[test]
    fn scene_round_trip_and_index_offset() {
        let mut doc = decode(DEMO).unwrap();
        assert!(!doc.undo());
        let mut data = vec![];
        encode(&doc, &mut data).unwrap();
        assert_eq!(
            decode(std::str::from_utf8(&data).unwrap())
                .unwrap()
                .bodies(),
            doc.bodies()
        );
        data.clear();
        write_obj(&doc, &cad_model::BoxKernel, &mut data).unwrap();
        let obj = std::str::from_utf8(&data).unwrap();
        let second = obj.split_once("o Body_2\n").unwrap().1;
        assert!(second.contains("f 9 11 10\n"));
    }
    #[test]
    fn migrate_v2_offset_feature_and_reopen_after_resize() {
        let mut doc = decode(include_str!("../../../examples/drilled-offset.cadscene")).unwrap();
        let migrated = include_str!("../../../examples/drilled-offset-v3.cadscene");
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        assert_eq!(std::str::from_utf8(&bytes).unwrap(), migrated);
        assert_eq!(decode(migrated).unwrap().bodies(), doc.bodies());
        doc.resize(doc.id_at(0).unwrap(), [40., 20., 12.]).unwrap();
        bytes.clear();
        encode(&doc, &mut bytes).unwrap();
        let reopened = decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(
            reopened.bodies()[0].cutter().unwrap().parameters(),
            ([12., 8., 0.], 2., 12.)
        );
    }

    #[test]
    fn layered_legacy_drill_round_trips_after_normalization() {
        for version in [8, 9, 10, 11, 12] {
            let input = format!(
                "cadscene {version} mm\nlayer 1 0 Parts\ndrilled-box 0 0 0 20 10 8 6 4 -1 2 10\nmeta 0 1 Drilled block\n"
            );
            let doc = decode(&input).unwrap();
            let mut bytes = Vec::new();
            encode(&doc, &mut bytes).unwrap();
            let encoded = std::str::from_utf8(&bytes).unwrap();
            assert!(encoded.contains("drilled-box 0 0 0 20 10 8 0.3 0.4 2"));
            let reopened = decode(encoded).unwrap();
            assert_eq!(reopened.bodies(), doc.bodies());
            assert_eq!(
                reopened.body_info(reopened.id_at(0).unwrap()).name,
                "Drilled block"
            );
        }
    }

    #[test]
    fn malformed_scene_reports_line() {
        for line in [
            "box 1 2",
            "sphere 0 0 0 1 1 1",
            "box 0 0 0 1 1 NaN",
            "box 0 0 0 1 1 1 extra",
        ] {
            assert!(decode(&format!("{HEADER}\n{line}"))
                .unwrap_err()
                .contains("line 2"));
        }
        assert!(decode("cadscene 22 mm").is_err());
        let features = format!("{FEATURES}\nbox 0 0 0 1 1 1\nhole 0.5 0.5 1 0 0 -1 0.2");
        assert!(decode(&features).unwrap_err().contains("drawn bodies"));
        assert!(decode(&format!("{FEATURES}\nhole 0 0 0 0 0 1 1")).is_err());
    }

    #[test]
    fn prisms_and_extrude_features_round_trip_in_version_7() {
        let text = "cadscene 7 mm\nprism 0 0 1 8\nseg line 0 0 0 20 0 0\nseg line 20 0 0 20 10 0\nseg line 20 10 0 0 10 0\nseg line 0 10 0 0 0 0\nextrude 0 0 1 -3\nseg circle 10 5 8 0 0 1 2\nhole 4 5 8 0 0 -1 2\ncircle 30 0 0 0 0 1 1\n";
        let doc = decode(text).unwrap();
        let body = &doc.bodies()[0];
        let (profile, distance) = body.profile().unwrap();
        assert_eq!((profile.curves.len(), distance), (4, 8.));
        assert_eq!((body.origin(), body.size()), ([0.; 3], [20., 10., 8.]));
        assert_eq!(body.features().len(), 2);
        assert_eq!(doc.curves().len(), 1);
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        assert_reopens(&doc, &bytes);
        assert!(decode("cadscene 7 mm\nseg line 0 0 0 1 0 0").is_err());
        assert!(decode("cadscene 7 mm\nprism 0 0 1 8").is_err());
    }

    #[test]
    fn combined_bodies_round_trip_in_version_9() {
        let text = "cadscene 9 mm\nextrude-rect 0 0 0 20 10 8\nchamfer 20 0 0 20 0 8 1\nshell 10 5 8 0 0 1 1\nbegin subtract\nbox 15 2 0 10 6 4\nend\nhole 5 5 8 0 0 -1 2\nbox 40 0 0 5 5 5\nbegin union\nbox 42 0 0 5 5 5\nend\n";
        let doc = decode(text).unwrap();
        assert_eq!(doc.bodies().len(), 2);
        let features = doc.bodies()[0].features();
        assert!(matches!(features[0], Feature::Chamfer { .. }));
        assert!(matches!(features[1], Feature::Shell { .. }));
        assert!(matches!(
            features[2],
            Feature::Boolean {
                op: BooleanOp::Subtract,
                ..
            }
        ));
        assert!(matches!(features[3], Feature::Hole { .. }));
        assert!(decode("cadscene 8 mm\nextrude-rect 0 0 0 1 1 1\nshell 0 0 1 0 0 1 1").is_err());
        // A plain box takes a combined body by becoming a drawn one.
        assert!(doc.bodies()[1].extrusion().is_some());
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        let written = String::from_utf8(bytes).unwrap();
        assert!(written.starts_with("cadscene 9 mm\n"), "{written}");
        assert_eq!(decode(&written).unwrap().bodies(), doc.bodies());
        for bad in [
            "cadscene 9 mm\nbegin union\nbox 0 0 0 1 1 1\nend",
            "cadscene 9 mm\nbox 0 0 0 1 1 1\nbegin union\nbox 0 0 0 1 1 1",
            "cadscene 9 mm\nbox 0 0 0 1 1 1\nend",
            "cadscene 9 mm\nbox 0 0 0 1 1 1\nbegin union\nend",
            "cadscene 9 mm\nbox 0 0 0 1 1 1\nbegin melt\nbox 0 0 0 1 1 1\nend",
        ] {
            assert!(decode(bad).is_err(), "{bad}");
        }
    }

    /// The tilted mounting-plate fixture: the flat plate turned 30° about X, then
    /// 20° about Z, then lifted 15 mm. Run with FIXTURE_DIR to rewrite the file.
    #[test]
    fn tilted_mounting_plate_fixture() {
        use cad_model::Motion;
        let flat = include_str!("../../../examples/fixtures/mounting-plate.cadscene");
        let plate = decode(flat).unwrap().bodies()[0].clone();
        let tilted = plate
            .moved(&Motion::rotation(0, 30., [0.; 3]))
            .and_then(|b| b.moved(&Motion::rotation(2, 20., [0.; 3])))
            .and_then(|b| b.moved(&Motion::translation([0., 0., 15.])))
            .unwrap();
        let mut bytes = Vec::new();
        encode(&Document::from_bodies(vec![tilted]), &mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        if let Ok(dir) = std::env::var("FIXTURE_DIR") {
            std::fs::write(format!("{dir}/mounting-plate-tilted.cadscene"), &text).unwrap();
        }
        let stored = include_str!("../../../examples/fixtures/mounting-plate-tilted.cadscene");
        assert_eq!(
            decode(stored).unwrap().bodies(),
            decode(&text).unwrap().bodies()
        );
    }

    #[test]
    fn params_round_trip_with_their_bodies() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [5., 5., 5.]).unwrap());
        doc.add(Body::new([9.; 3], [5., 5., 5.]).unwrap());
        let second = doc.ids().nth(1).unwrap();
        let first = doc.ids().next().unwrap();
        doc.delete(first);
        let line = format!("link wall #{} step 0", second.number());
        doc.set_params(vec!["value wall 2.5".into(), line.clone()]);
        let mut text = Vec::new();
        encode(&doc, &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.starts_with("cadscene 18 mm"), "{text}");
        assert!(text.contains("param link wall #0 step 0"), "{text}");
        let loaded = decode(&text).unwrap();
        let id = loaded.ids().next().unwrap();
        assert_eq!(loaded.params()[1], format!("link wall #{} step 0", id.number()));
        assert_eq!(loaded.params()[0], "value wall 2.5");
    }

    #[test]
    fn template_and_slider_text_is_kept_exactly() {
        let lines = vec![
            "template | Mounting plate | Four holes, fits \\#8 screws  (two spaces)".to_owned(),
            "value width 80".to_owned(),
            "ui width 4 20 0.5 cm 8 | Width | How wide | not a new field \\#3".to_owned(),
            "constraint horizontal 3".to_owned(),
        ];
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [5., 5., 5.]).unwrap());
        doc.set_params(lines.clone());
        let mut text = Vec::new();
        encode(&doc, &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.contains("param template | Mounting plate | Four holes"), "{text}");
        let loaded = decode(&text).unwrap();
        assert_eq!(loaded.params(), lines.as_slice());
        let mut again = Vec::new();
        encode(&loaded, &mut again).unwrap();
        assert_eq!(String::from_utf8(again).unwrap(), text);
    }

    #[test]
    fn a_scene_without_template_lines_saves_byte_for_byte() {
        for stored in [
            include_str!("../../../examples/bracket.cadscene"),
            include_str!("../../../examples/mounting-block.cadscene"),
            include_str!("../../../examples/switch-enclosure.cadscene"),
        ] {
            let doc = decode(stored).unwrap();
            let mut first = Vec::new();
            encode(&doc, &mut first).unwrap();
            let mut second = Vec::new();
            encode(&decode(std::str::from_utf8(&first).unwrap()).unwrap(), &mut second).unwrap();
            assert_eq!(first, second);
            assert_eq!(decode(std::str::from_utf8(&first).unwrap()).unwrap().params(), doc.params());
        }
    }

    #[test]
    fn animation_round_trip_preserves_keys_and_study() {
        let text = "cadscene 16 mm\nbox 1 2 3 10 10 10\nstudy slider 0 1 0 0 0 7.5\nkeyframe 0 2000 1 2 3 0 0 90\nkeyframe 0 0 0 0 0 0 0 0\n";
        let doc = decode(text).unwrap();
        let id = doc.id_at(0).unwrap();
        assert_eq!(doc.animation().keys(id)[0].time_ms, 0);
        let mut saved = Vec::new();
        encode(&doc, &mut saved).unwrap();
        let saved = String::from_utf8(saved).unwrap();
        assert!(saved.starts_with("cadscene 16 mm\n"));
        let loaded = decode(&saved).unwrap();
        assert_eq!(loaded.animation(), doc.animation());
        assert_eq!(loaded.study(), doc.study());
        assert!(decode(&text.replace("2000 1 2 3", "2000 1 NaN 3")).is_err());
        assert!(decode(&text.replace("keyframe 0 2000", "keyframe 1 2000")).is_err());
    }

    #[test]
    fn a_circuit_board_rides_along_in_version_17() {
        let mut doc = decode("cadscene 15 mm\nbox 0 0 0 10 10 10\n").unwrap();
        let board = vec![
            "(kicad_pcb".to_string(),
            "\t(net 1 \"GND\")  \r".to_string(),
            ")".to_string(),
        ];
        doc.set_pcb(board.clone());
        let mut text = Vec::new();
        encode(&doc, &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.starts_with("cadscene 17 mm\n"), "{text}");
        assert!(text.contains("\npcb |\t(net 1 \"GND\")  \r\n"), "{text}");
        let back = decode(&text).unwrap();
        // Tabs, trailing spaces and CRLF survive inside an LF scene.
        assert_eq!(back.pcb(), board);
        assert_eq!(back.bodies().len(), 1);
    }

    #[test]
    fn textures_ride_along_in_version_21() {
        let mut doc = decode("cadscene\n").unwrap_or_default();
        doc.add(Body::new([0.; 3], [10.; 3]).unwrap());
        doc.add(Body::new([20., 0., 0.], [10.; 3]).unwrap());
        let id = doc.id_at(1).unwrap();
        let texture = cad_model::Texture::preset(cad_model::texture::Pattern::Knurl);
        doc.change_texture(id, Some(texture.clone()));
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with(V21), "{text}");
        let back = decode(&text).unwrap();
        assert_eq!(back.texture(back.id_at(1).unwrap()), Some(&texture));
        assert_eq!(back.texture(back.id_at(0).unwrap()), None);
        assert!(doc.undo());
        assert_eq!(doc.texture(id), None);
        assert!(doc.redo());
        assert_eq!(doc.texture(id), Some(&texture));
        assert!(decode("cadscene 21 mm\nbox 0 0 0 1 1 1\ntexture 4 fuzzy\n").is_err());
    }

    #[test]
    fn an_imported_solid_keeps_its_texture_and_parameters() {
        let step = std::sync::Arc::new("ISO-10303-21;\nEND-ISO-10303-21;\n".to_string());
        let body = Body::imported((*step).clone(), [0.; 3], [5.; 3]);
        let mut doc = Document::from_bodies(vec![body]);
        let id = doc.id_at(0).unwrap();
        doc.set_texture(id, Some(cad_model::Texture::default()));
        doc.set_params(vec!["wall 2".into()]);
        doc.set_pcb(vec!["(kicad_pcb)".into()]);
        doc.set_schematic(vec!["cassch 1".into()]);
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        let back = decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(back.params(), ["wall 2".to_string()]);
        assert_eq!(back.pcb(), doc.pcb());
        assert_eq!(back.schematic(), doc.schematic());
        assert!(back.texture(back.id_at(0).unwrap()).is_some());
    }

    #[test]
    fn a_schematic_rides_along_in_version_20() {
        let mut doc = decode("cadscene 17 mm\nbox 0 0 0 10 10 10\n").unwrap();
        doc.set_pcb(vec!["(kicad_pcb".to_string(), ")".to_string()]);
        let schematic = vec![
            "cassch 1".to_string(),
            "symbol R_0805 R1 0 0  10k ".to_string(),
            "wire 0 0 10 0".to_string(),
        ];
        doc.set_schematic(schematic.clone());
        let mut text = Vec::new();
        encode(&doc, &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.starts_with("cadscene 20 mm\n"), "{text}");
        assert!(text.contains("\nsch |symbol R_0805 R1 0 0  10k \n"), "{text}");
        let back = decode(&text).unwrap();
        // Spacing survives, and the board and body are still there.
        assert_eq!(back.schematic(), schematic);
        assert_eq!(back.pcb(), doc.pcb());
        assert_eq!(back.bodies().len(), 1);
        // Without a schematic the scene keeps its older header.
        doc.set_schematic(Vec::new());
        let mut text = Vec::new();
        encode(&doc, &mut text).unwrap();
        assert!(String::from_utf8(text).unwrap().starts_with("cadscene 17 mm\n"));
    }

    #[test]
    fn oversized_mesh_scene_is_rejected_before_writing_any_bytes() {
        let facet = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
        let mesh = Body::imported_mesh(std::iter::repeat_n(facet, cad_model::MAX_MESH_TRIANGLES))
            .unwrap();
        let mut doc = Document::from_bodies(vec![mesh; 3]);
        let id = doc.id_at(2).unwrap();
        let mut info = doc.body_info(id);
        info.visible = false;
        doc.set_body_info(id, info);

        let mut bytes = Vec::from(b"unchanged".as_slice());
        let error = encode(&doc, &mut bytes).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("500,000 STL triangles"));
        assert_eq!(bytes, b"unchanged");
    }

    #[test]
    fn study_lines_round_trip_in_version_15() {
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [2.; 3]).unwrap()]);
        doc.set_study(vec![
            "slider #0 1 0 0 0 7.5".into(),
            "fit #0 0 0 2 #0 2 0 0 - - - Top".into(),
        ]);
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("cadscene 15 mm\n"), "{text}");
        assert!(text.contains("\nstudy slider #0 1 0 0 0 7.5\n"));
        assert_eq!(decode(&text).unwrap().study(), doc.study());
        // Study edits undo; lines about a deleted body stay out of the file.
        let mut two = Document::from_bodies(vec![Body::new([0.; 3], [2.; 3]).unwrap(); 2]);
        let second = two.id_at(1).unwrap().number();
        two.change_study(vec![format!("slider #{second} 1 0 0 0 5")]);
        assert_eq!(two.study().len(), 1);
        let first = two.id_at(0).unwrap();
        two.delete(first);
        let mut bytes = Vec::new();
        encode(&two, &mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\nstudy slider #0 1 0 0 0 5\n"), "{text}");
        two.undo();
        two.undo();
        assert!(two.study().is_empty());
        // Without a study the file keeps its older header.
        let mut plain = Vec::new();
        encode(
            &Document::from_bodies(vec![Body::new([0.; 3], [2.; 3]).unwrap()]),
            &mut plain,
        )
        .unwrap();
        assert!(!String::from_utf8(plain).unwrap().contains("15 mm"));
    }

    #[test]
    fn deleted_and_offset_faces_round_trip_in_version_14() {
        let text =
            "cadscene 14 mm\nextrude-rect 0 0 0 20 10 8\nremoveface 12 5 4\noffsetface 10 5 8 3\n";
        let doc = decode(text).unwrap();
        assert_eq!(
            doc.bodies()[0].features(),
            &[
                Feature::RemoveFace {
                    point: [12., 5., 4.]
                },
                Feature::OffsetFace {
                    point: [10., 5., 8.],
                    distance: 3.
                }
            ]
        );
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        let written = String::from_utf8(bytes).unwrap();
        assert!(written.starts_with("cadscene 14 mm\n"), "{written}");
        assert_eq!(decode(&written).unwrap().bodies(), doc.bodies());
        assert!(decode("cadscene 13 mm\nextrude-rect 0 0 0 1 1 1\nremoveface 0 0 1").is_err());
    }

    #[test]
    fn splines_curved_rounds_and_drafts_round_trip_in_version_13() {
        let text = "cadscene 9 mm\nextrude-rect 0 0 0 20 10 10\nround fillet 1 0 0 0 0 0 10\nbezier 0 20 0 3 23 0 6 23 0 9 20 0\n";
        let mut doc = decode(text).unwrap();
        // An old straight-edge round gains its middle point.
        let Feature::Round { edges, .. } = &doc.bodies()[0].features()[0] else {
            panic!()
        };
        assert_eq!(edges[0][2], [0., 0., 5.]);
        let drafted = doc.bodies()[0]
            .with_feature(Feature::Draft {
                point: [10., 0., 5.],
                normal: [0., -1., 0.],
                direction: [0., 0., 1.],
                neutral: [0.; 3],
                angle: 5.,
            })
            .unwrap();
        let id = doc.ids().next().unwrap();
        doc.modify(id, drafted).unwrap();
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        let written = String::from_utf8(bytes).unwrap();
        assert!(written.starts_with("cadscene 13 mm\n"), "{written}");
        let again = decode(&written).unwrap();
        assert_eq!(again.bodies(), doc.bodies());
        assert_eq!(again.curves(), doc.curves());
        assert!(matches!(again.curves()[0], Curve::Bezier { .. }));
    }

    #[test]
    fn push_round_and_imported_bodies_round_trip() {
        let text = "cadscene 9 mm\nextrude-rect 0 0 0 30 20 12\npush 15 10 12 0 0 1 5\nround fillet 2 0 0 0 0 0 12 30 0 0 30 0 12\nimport 0 0 0 1 1 1 1 0 0 0 1 0 0 0 1 5 0 0\n| ISO-10303-21;\n| DATA;\n| END-ISO-10303-21;\nhole 0.5 0.5 1 0 0 -1 0.2\n";
        let doc = decode(text).unwrap();
        assert_eq!(doc.bodies().len(), 2);
        assert!(
            matches!(doc.bodies()[0].features()[1], Feature::Round { ref edges, .. } if edges.len() == 2)
        );
        let Body::Imported {
            step,
            placement,
            features,
            ..
        } = &doc.bodies()[1]
        else {
            panic!("{:?}", doc.bodies()[1]);
        };
        assert_eq!(step.as_str(), "ISO-10303-21;\nDATA;\nEND-ISO-10303-21;\n");
        assert_eq!(placement[9], 5.);
        assert_eq!(features.len(), 1);
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        let written = String::from_utf8(bytes).unwrap();
        assert_eq!(
            decode(&written).unwrap().bodies(),
            doc.bodies(),
            "{written}"
        );
        assert!(decode("cadscene 9 mm\nimport 0 0 0 1 1 1 1 0 0 0 1 0 0 0 1 0 0 0\n").is_err());
        assert!(
            decode("cadscene 9 mm\nextrude-rect 0 0 0 1 1 1\nround melt 1 0 0 0 0 0 1").is_err()
        );
    }

    #[test]
    fn imported_scene_rejects_invalid_bounds_and_non_finite_placement() {
        assert!(decode("cadscene 9 mm\nimport 0 0").is_err());
        assert!(decode("cadscene 9 mm\nimport garbage").is_err());
        for (bounds, shift) in [
            ("NaN 0 0 1 1 1", "0"),
            ("0 0 0 inf 1 1", "0"),
            ("0 0 0 0 1 1", "0"),
            ("0 0 0 -1 1 1", "0"),
            ("1e308 0 0 1e308 1 1", "0"),
            ("0 0 0 1 1 1", "inf"),
        ] {
            let scene = format!(
                "cadscene 9 mm\nimport {bounds} 1 0 0 0 1 0 0 0 1 {shift} 0 0\n| STEP\n"
            );
            assert!(decode(&scene).unwrap_err().starts_with("line 2:"));
        }
    }

    /// Files with sketches are written as version 8; reading one back gives the same
    /// bodies and curves.
    fn assert_reopens(doc: &Document, bytes: &[u8]) {
        let text = std::str::from_utf8(bytes).unwrap();
        assert!(text.starts_with("cadscene 8 mm\n"), "{text}");
        let again = decode(text).unwrap();
        assert_eq!(again.bodies(), doc.bodies());
        assert_eq!(again.curves(), doc.curves());
    }

    #[test]
    fn layers_names_and_visibility_round_trip_in_version_8() {
        let mut doc =
            decode("cadscene 6 mm\nbox 0 0 0 1 1 1\nbox 2 0 0 1 1 1\nline 0 0 0 1 0 0\n").unwrap();
        doc.sketch(vec![Curve::Circle {
            centre: [5.; 3],
            normal: [0., 0., 1.],
            radius: 1.,
        }])
        .unwrap();
        let layer = doc.add_layer("Mounting brackets");
        let b = doc.id_at(1).unwrap();
        doc.set_body_info(
            b,
            ItemInfo {
                name: "Left bracket".into(),
                visible: false,
                layer,
            },
        );
        doc.layer_mut(layer).unwrap().locked = true;
        let (circle, _) = doc.sketches()[1].clone();
        let mut info = doc.sketch_info(circle);
        info.name = "Bolt circle".into();
        doc.set_sketch_info(circle, info);
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        println!("{text}");
        let again = decode(&text).unwrap();
        assert_eq!(again.layers(), doc.layers());
        assert_eq!(again.body_info(again.id_at(1).unwrap()), doc.body_info(b));
        assert!(!again.is_body_shown(again.id_at(1).unwrap()));
        assert!(again.is_body_locked(again.id_at(1).unwrap()));
        let names: Vec<String> = again
            .sketches()
            .iter()
            .map(|(id, _)| again.sketch_info(*id).name)
            .collect();
        assert_eq!(names, ["Sketch 1", "Bolt circle"]);
        assert_eq!(again.curves(), doc.curves());
        // A plain bracket still saves in the original version 1 format.
        let mut bytes = Vec::new();
        encode(&decode(DEMO).unwrap(), &mut bytes).unwrap();
        assert!(std::str::from_utf8(&bytes)
            .unwrap()
            .starts_with("cadscene 1 mm\n"));
    }

    #[test]
    fn sketch_curves_round_trip_in_version_6() {
        let text = "cadscene 6 mm\nextrude-rect 0 0 0 20 10 8\nline 0 0 0 20 0 0\ncircle 10 5 8 0 0 1 2.5\narc 0 0 0 0 0 1 3 0 0 0 3 0\n";
        let mut doc = decode(text).unwrap();
        assert_eq!(doc.curves().len(), 3);
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        assert_reopens(&doc, &bytes);
        // Undo history starts empty after a load; sketches undo as one step.
        assert!(!doc.undo());
        doc.sketch(vec![cad_model::Curve::Line {
            a: [0.; 3],
            b: [1., 0., 0.],
        }])
        .unwrap();
        assert_eq!(doc.curves().len(), 4);
        assert!(doc.undo());
        assert_eq!(doc.curves().len(), 3);
        assert!(decode("cadscene 6 mm\narc 0 0 0 0 0 1 3 0 0 0 4 0").is_err());
    }

    #[test]
    fn features_round_trip_in_version_5() {
        let text = "cadscene 5 mm\nextrude-rect 0 0 0 20 10 8\nhole 10 5 8 0 0 -1 4\nfillet 20 0 0 20 0 8 1\n";
        let doc = decode(text).unwrap();
        assert_eq!(doc.bodies()[0].features().len(), 2);
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        assert_eq!(std::str::from_utf8(&bytes).unwrap(), text);
    }

    fn example_scenes(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                example_scenes(&path, found);
            } else if path.extension().is_some_and(|e| e == "cadscene") {
                found.push(path);
            }
        }
    }

    #[test]
    fn every_scene_version_shipped_in_examples_still_opens_and_round_trips() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        example_scenes(&root.join("examples"), &mut files);
        example_scenes(&root.join("render-fixtures"), &mut files);
        let mut versions = std::collections::BTreeSet::new();
        for path in &files {
            let text = std::fs::read_to_string(path).unwrap();
            let version: u32 = text.lines().next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
            versions.insert(version);
            let doc = decode(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let mut bytes = Vec::new();
            encode(&doc, &mut bytes).unwrap();
            let again = decode(std::str::from_utf8(&bytes).unwrap())
                .unwrap_or_else(|e| panic!("{} re-read: {e}", path.display()));
            assert_eq!(doc.bodies(), again.bodies(), "{}", path.display());
        }
        for old in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18] {
            assert!(versions.contains(&old), "no example scene of version {old}: {versions:?}");
        }
    }

    #[test]
    fn truncated_or_damaged_scenes_never_panic() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        example_scenes(&root.join("examples"), &mut files);
        for path in files {
            let text = std::fs::read_to_string(&path).unwrap();
            // Cut at every line, and in the middle of the last line kept.
            let mut end = 0;
            for line in text.split_inclusive('\n') {
                end += line.len();
                let _ = decode(&text[..end]);
                let mid = (0..=end - line.len() / 2).rev().find(|&i| text.is_char_boundary(i)).unwrap();
                let _ = decode(&text[..mid]);
            }
            // A damaged number on every line.
            for (n, line) in text.lines().enumerate().skip(1) {
                let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
                lines[n] = format!("{} nan -", line);
                let _ = decode(&lines.join("\n"));
            }
        }
        for bad in ["", "\n", "cadscene", "cadscene x mm", "cadscene 99 mm\nbox 1 2 3 4 5 6\n", "cadscene 1 mm\nbox a b c d e f\n"] {
            let _ = decode(bad);
        }
        assert!(decode("").is_err());
        assert!(decode("cadscene x mm").is_err());
        assert!(decode("cadscene 99 mm\n").is_err());
        assert!(decode("cadscene 1 mm\nbox a b c d e f\n").is_err());
    }
}
