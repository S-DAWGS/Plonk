//! 3MF export: the newer 3D printing format. Unlike STL it says the units are
//! millimetres, keeps each part as its own named object, and is smaller.
//! A 3MF file is a ZIP holding a little XML; entries are stored uncompressed,
//! which every slicer reads.
use cad_model::{Document, Tessellator};
use std::collections::HashMap;
use std::fmt::Write as _;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// A ZIP of stored (uncompressed) files.
fn zip(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = data.len() as u32;
        let header = |signature: u32, central_entry: bool| {
            let mut h = Vec::new();
            h.extend_from_slice(&signature.to_le_bytes());
            if central_entry {
                h.extend_from_slice(&20u16.to_le_bytes()); // made by
            }
            h.extend_from_slice(&20u16.to_le_bytes()); // version needed
            h.extend_from_slice(&0u16.to_le_bytes()); // flags
            h.extend_from_slice(&0u16.to_le_bytes()); // stored
            h.extend_from_slice(&0u16.to_le_bytes()); // time
            h.extend_from_slice(&0x21u16.to_le_bytes()); // date: 1980-01-01
            h.extend_from_slice(&crc.to_le_bytes());
            h.extend_from_slice(&size.to_le_bytes());
            h.extend_from_slice(&size.to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes()); // extra
            if central_entry {
                h.extend_from_slice(&0u16.to_le_bytes()); // comment
                h.extend_from_slice(&0u16.to_le_bytes()); // disk
                h.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
                h.extend_from_slice(&0u32.to_le_bytes()); // external attributes
                h.extend_from_slice(&offset.to_le_bytes());
            }
            h.extend_from_slice(name.as_bytes());
            h
        };
        out.extend(header(0x0403_4b50, false));
        out.extend_from_slice(data);
        central.extend(header(0x0201_4b50, true));
    }
    let start = out.len() as u32;
    let length = central.len() as u32;
    out.extend(central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
 <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
 <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
</Types>
"#;

const RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>
"#;

/// What went into a 3MF file.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreeMf {
    pub bytes: Vec<u8>,
    pub objects: usize,
    pub triangles: usize,
}

/// Every shown body as its own named object, in mm.
pub fn write_3mf(doc: &Document, kernel: &impl Tessellator) -> Result<ThreeMf, String> {
    let mut objects = String::new();
    let mut items = String::new();
    let mut count = 0;
    let mut triangles = 0;
    for (id, body) in doc.ids().zip(doc.bodies()) {
        if !doc.is_body_shown(id) {
            continue;
        }
        if matches!(body, cad_model::Body::ImportedMesh { facets, .. } if !facets.printable()) {
            return Err(format!("Repair the STL mesh ‘{}’ before exporting for printing.", doc.body_info(id).name));
        }
        let mesh = kernel.tessellate(body);
        if mesh.triangles.is_empty() {
            continue;
        }
        // Weld the corners faces share, so the object is one closed skin.
        let mut index = HashMap::new();
        let mut vertices = Vec::new();
        let welded: Vec<usize> = mesh
            .vertices
            .iter()
            .map(|p| {
                let key = p.map(|v| (v * 1e5).round() as i64);
                *index.entry(key).or_insert_with(|| {
                    vertices.push(*p);
                    vertices.len() - 1
                })
            })
            .collect();
        count += 1;
        let name = escape(&doc.body_info(id).name);
        let _ = write!(objects, "  <object id=\"{count}\" type=\"model\" name=\"{name}\">\n   <mesh>\n    <vertices>\n");
        for p in &vertices {
            let _ = writeln!(objects, "     <vertex x=\"{:.5}\" y=\"{:.5}\" z=\"{:.5}\"/>", p[0], p[1], p[2]);
        }
        objects.push_str("    </vertices>\n    <triangles>\n");
        for tri in &mesh.triangles {
            let [a, b, c] = tri.map(|i| welded[i]);
            if a == b || b == c || a == c {
                continue;
            }
            triangles += 1;
            let _ = writeln!(objects, "     <triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>");
        }
        objects.push_str("    </triangles>\n   </mesh>\n  </object>\n");
        let _ = writeln!(items, "  <item objectid=\"{count}\"/>");
    }
    if count == 0 {
        return Err("Nothing to export: no shown bodies.".into());
    }
    let model = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n <metadata name=\"Application\">Plonk</metadata>\n <resources>\n{objects} </resources>\n <build>\n{items} </build>\n</model>\n"
    );
    let bytes = zip(&[
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes().to_vec()),
        ("_rels/.rels", RELS.as_bytes().to_vec()),
        ("3D/3dmodel.model", model.into_bytes()),
    ]);
    Ok(ThreeMf {
        bytes,
        objects: count,
        triangles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::{Body, BoxKernel};

    #[test]
    fn the_crc_matches_the_standard() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn each_body_is_a_named_closed_object() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [10., 10., 10.]).unwrap());
        doc.add(Body::new([20., 0., 0.], [5., 5., 5.]).unwrap());
        let file = write_3mf(&doc, &BoxKernel).unwrap();
        assert_eq!((file.objects, file.triangles), (2, 24));
        let text = String::from_utf8_lossy(&file.bytes);
        assert!(text.starts_with("PK"));
        assert!(text.contains("unit=\"millimeter\""));
        assert!(text.contains("name=\"Body 1\""), "{text}");
        // A welded cube: 8 corners each.
        assert_eq!(text.matches("<vertex ").count(), 16);
        // The archive's directory lists all three files.
        assert_eq!(text.matches("3D/3dmodel.model").count(), 3);
    }

    #[test]
    fn macos_can_unzip_it() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [10., 10., 10.]).unwrap());
        let file = write_3mf(&doc, &BoxKernel).unwrap();
        let dir = std::env::temp_dir().join(format!("cascade-3mf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cube.3mf");
        std::fs::write(&path, &file.bytes).unwrap();
        let out = std::process::Command::new("unzip").arg("-t").arg(&path).output();
        if let Ok(out) = out {
            let log = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && log.contains("No errors"), "{log}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
