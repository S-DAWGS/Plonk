use cad_model::{Body, Cylinder, Document, Feature, Tessellator};
use std::io::{self, Write};

mod stl;
pub use stl::{check_stl, read_stl, write_stl, StlCheck};

pub const DEMO: &str = include_str!("../../../examples/bracket.cadscene");
const FEATURES: &str = "cadscene 5 mm";
const SKETCH: &str = "cadscene 4 mm";
const RELATIVE: &str = "cadscene 3 mm";
const EXTENDED: &str = "cadscene 2 mm";
const HEADER: &str = "cadscene 1 mm";

pub fn decode(text: &str) -> Result<Document, String> {
    let mut lines = text.lines();
    let version = match lines.next() {
        Some(HEADER) => 1,
        Some(EXTENDED) => 2,
        Some(RELATIVE) => 3,
        Some(SKETCH) => 4,
        Some(FEATURES) => 5,
        _ => {
            return Err(format!(
                "expected {HEADER}, {EXTENDED}, {RELATIVE}, {SKETCH} or {FEATURES}"
            ))
        }
    };
    let mut bodies: Vec<Body> = Vec::new();
    for (index, line) in lines.enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let at = || format!("line {}: expected box x y z width depth height", index + 2);
        let kind = fields.next();
        if version >= 5 && matches!(kind, Some("hole" | "fillet")) {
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
            let feature = if kind == Some("hole") {
                Feature::Hole {
                    centre: [v[0], v[1], v[2]],
                    direction: [v[3], v[4], v[5]],
                    diameter: v[6],
                }
            } else {
                Feature::Fillet {
                    start: [v[0], v[1], v[2]],
                    end: [v[3], v[4], v[5]],
                    radius: v[6],
                }
            };
            let body = bodies
                .last_mut()
                .ok_or_else(|| format!("line {}: feature before any body", index + 2))?;
            *body = body
                .with_feature(feature)
                .map_err(|e| format!("line {}: {e}", index + 2))?;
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
    Ok(Document::from_bodies(bodies))
}

pub fn encode(doc: &Document, mut out: impl Write) -> io::Result<()> {
    let header = if doc.bodies().iter().any(|b| !b.features().is_empty()) {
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
    for body in doc.bodies() {
        let [x, y, z] = body.origin();
        let [w, d, h] = body.size();
        if let Some(([sx, sy, sz], height)) = body.extrusion() {
            writeln!(out, "extrude-rect {sx} {sy} {sz} {w} {d} {height}")?;
            for feature in body.features() {
                match *feature {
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
                }
            }
        } else if let Body::DrilledBox { hole, .. } = body {
            let [u, v] = hole.centre();
            let radius = hole.radius();
            writeln!(out, "drilled-box {x} {y} {z} {w} {d} {h} {u} {v} {radius}")?;
        } else {
            writeln!(out, "box {x} {y} {z} {w} {d} {h}")?;
        }
    }
    Ok(())
}

pub fn write_obj(doc: &Document, kernel: &impl Tessellator, mut out: impl Write) -> io::Result<()> {
    writeln!(out, "# millimetres; Z up")?;
    let mut offset = 1;
    for (index, body) in doc.bodies().iter().enumerate() {
        writeln!(out, "o Body_{}", index + 1)?;
        let mesh = kernel.tessellate(body);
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
        assert!(decode("cadscene 6 mm").is_err());
        let features = format!("{FEATURES}\nbox 0 0 0 1 1 1\nhole 0.5 0.5 1 0 0 -1 0.2");
        assert!(decode(&features).unwrap_err().contains("extruded bodies"));
        assert!(decode(&format!("{FEATURES}\nhole 0 0 0 0 0 1 1")).is_err());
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
}
