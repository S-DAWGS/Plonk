use cad_model::{Body, Placement, StlTriangle, MAX_MESH_TRIANGLES};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const HEX_TRIANGLE: usize = 72;

/// Load a binary or text STL, interpreting its unitless coordinates as mm.
pub fn import_stl(path: &Path) -> Result<Body, String> {
    import_stl_with_budget(path, MAX_MESH_TRIANGLES)
}

/// A caller may set a smaller remaining scene budget before reading STL facets.
pub fn import_stl_with_budget(path: &Path, remaining: usize) -> Result<Body, String> {
    if remaining == 0 {
        return Err("Scene STL triangle limit reached.".into());
    }
    let candidate = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !candidate.is_file() || candidate.len() > MAX_BYTES {
        return Err("Choose a regular STL file no larger than 32 MB.".into());
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err("Choose a regular STL file no larger than 32 MB.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("This STL is larger than 32 MB.".into());
    }
    parse_with_budget(&bytes, remaining)
}

fn parse_with_budget(bytes: &[u8], remaining: usize) -> Result<Body, String> {
    let limit = remaining.min(MAX_MESH_TRIANGLES);
    let over_budget = || {
        if remaining < MAX_MESH_TRIANGLES {
            "This STL would exceed the scene triangle limit.".to_string()
        } else {
            "Simplify this STL to 200,000 triangles or fewer.".to_string()
        }
    };
    if let Some(count) = bytes
        .get(80..84)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
    {
        // Binary headers can start with "solid". Trust an exact length or
        // a short, known padding suffix, never infer a corrected facet count.
        if let Some(expected) = count.checked_mul(50).and_then(|n| n.checked_add(84)) {
            if bytes.get(expected..).is_some_and(|tail| {
                tail.is_empty()
                    || (count > 0
                        && tail.len() <= 512
                        && tail.iter().all(|b| *b == 0 || b.is_ascii_whitespace()))
            }) {
                if count > limit {
                    return Err(over_budget());
                }
                return Body::imported_mesh(crate::read_stl(&bytes[..expected])?)
                    .map_err(str::to_owned);
            }
        }
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "Invalid or truncated binary STL.")?;
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty());
    let keyword =
        |word: Option<&str>, expected: &str| word.is_some_and(|w| w.eq_ignore_ascii_case(expected));
    let first =
        |line: &str, expected: &str| keyword(line.split_ascii_whitespace().next(), expected);
    if !lines.next().is_some_and(|l| first(l, "solid")) {
        return Err("Invalid STL header.".into());
    }
    let mut tris: Vec<StlTriangle> = Vec::new();
    let bad = || "Invalid or incomplete text STL.".to_owned();
    while let Some(line) = lines.next() {
        let mut fields = line.split_ascii_whitespace();
        let kind = fields.next();
        if keyword(kind, "endsolid") {
            match lines.next() {
                None => return Body::imported_mesh(tris).map_err(str::to_owned),
                Some(next) if first(next, "solid") => continue,
                Some(_) => return Err(bad()),
            }
        }
        if !keyword(kind, "facet")
            || !keyword(fields.next(), "normal")
            || fields.count() != 3
            || !lines.next().is_some_and(|l| {
                let mut parts = l.split_ascii_whitespace();
                keyword(parts.next(), "outer")
                    && keyword(parts.next(), "loop")
                    && parts.next().is_none()
            })
        {
            return Err(bad());
        }
        if tris.len() == limit {
            return Err(over_budget());
        }
        let mut tri = [[0.; 3]; 3];
        for p in &mut tri {
            let mut v = lines.next().ok_or_else(bad)?.split_ascii_whitespace();
            if !keyword(v.next(), "vertex") {
                return Err(bad());
            }
            for x in p {
                *x = v.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
            }
            if v.next().is_some() {
                return Err(bad());
            }
        }
        if !keyword(lines.next(), "endloop") || !keyword(lines.next(), "endfacet") {
            return Err(bad());
        }
        tris.push(tri);
    }
    Err(bad())
}

pub(crate) fn read_scene_mesh(line: &str, remaining: usize) -> Result<(Body, usize), String> {
    let (placement, data) = line.split_once('|').ok_or("Missing STL geometry.")?;
    let mut fields = placement.split_ascii_whitespace();
    let mut pos: Placement = [0.; 12];
    for p in &mut pos {
        *p = fields
            .next()
            .ok_or("Missing STL placement.")?
            .parse()
            .map_err(|_| "Invalid STL placement.")?;
    }
    let n = data.len() / HEX_TRIANGLE;
    if fields.next().is_some()
        || data.len() % HEX_TRIANGLE != 0
        || n > MAX_MESH_TRIANGLES
        || n > remaining
    {
        return Err("Invalid STL geometry or scene mesh limit exceeded.".into());
    }
    let mut tris = Vec::with_capacity(n);
    for tri in data.as_bytes().chunks_exact(HEX_TRIANGLE) {
        let mut p = [[0.; 3]; 3];
        for (num, x) in tri.chunks_exact(8).zip(p.iter_mut().flatten()) {
            let text = std::str::from_utf8(num).map_err(|_| "Invalid STL coordinate.")?;
            *x = f32::from_bits(
                u32::from_str_radix(text, 16).map_err(|_| "Invalid STL coordinate.")?,
            );
        }
        tris.push(p);
    }
    let Body::ImportedMesh { facets, .. } = Body::imported_mesh(tris)? else {
        unreachable!()
    };
    Ok((Body::placed_mesh(facets, pos)?, n))
}

pub(crate) fn write_scene_mesh(
    out: &mut impl Write,
    facets: &cad_model::Facets,
    placement: &Placement,
) -> io::Result<()> {
    write!(out, "mesh")?;
    for value in placement {
        write!(out, " {value}")?;
    }
    write!(out, " |")?;
    for &triangle in facets.triangles() {
        for value in triangle.into_iter().flat_map(|i| facets.points()[i]) {
            write!(out, "{:08x}", (value as f32).to_bits())?;
        }
    }
    writeln!(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(bytes: &[u8]) -> Result<Body, String> {
        parse_with_budget(bytes, MAX_MESH_TRIANGLES)
    }
    #[test]
    fn measured_stl_scale_round_trips_and_preserves_printable_geometry() {
        use cad_model::{BoxKernel, Document, Tessellator};
        let mesh = BoxKernel.tessellate(&Body::new([5., -3., 0.], [10., 20., 30.]).unwrap());
        let body = Body::imported_mesh(mesh.triangles.iter().map(|tri| tri.map(|i| mesh.vertices[i].map(|x| x as f32)))).unwrap();
        let mut doc = Document::from_bodies(vec![body]);
        let id = doc.id_at(0).unwrap();
        doc.scale_mesh_to_size(id, 0, 13.7).unwrap();
        let mut bytes = Vec::new();
        crate::encode(&doc, &mut bytes).unwrap();
        let reopened = crate::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(doc.bodies(), reopened.bodies(), "local f32 facets and placement survive reopen");
        let scaled = &reopened.bodies()[0];
        assert!((scaled.size()[0] - 13.7).abs() < 1e-5);
        let Body::ImportedMesh { facets, .. } = scaled else { panic!("expected mesh") };
        assert!(facets.printable());
        assert!((facets.volume - 6000. * 1.37_f64.powi(3)).abs() < 0.01);
    }

    #[test]
    fn binary_header_starting_with_solid_and_text_both_import() {
        let mut binary = vec![0; 84];
        binary[..5].copy_from_slice(b"solid");
        binary[80] = 1;
        binary.extend([0; 12]);
        for n in [0f32, 0., 0., 2., 0., 0., 0., 3., 0.] {
            binary.extend(n.to_le_bytes());
        }
        binary.extend([0, 0]);
        let text = b"solid part\n facet normal 0 0 1\n outer loop\n vertex 0 0 0\n vertex 2 0 0\n vertex 0 3 0\n endloop\n endfacet\n endsolid part";
        let body = parse(&binary).unwrap();
        assert_eq!(body, parse(text).unwrap());
        let mut padded = binary.clone();
        padded.extend([0, 0, b' ', b'\n']);
        assert_eq!(body, parse(&padded).unwrap());
        let uppercase = std::str::from_utf8(text).unwrap().to_ascii_uppercase();
        let two_blocks = format!("{uppercase}\n{uppercase}");
        assert!(parse(two_blocks.as_bytes()).is_ok());
        assert!(parse_with_budget(two_blocks.as_bytes(), 1).is_err());
        assert!(parse(format!("{uppercase}\nnot-a-solid").as_bytes()).is_err());
        let mut wrong_count = binary.clone();
        wrong_count[80] = 2;
        assert!(parse(&wrong_count).is_err());
        assert_eq!(body.size(), [2., 3., 0.]);
        assert!(parse(&binary[..100]).is_err());
        assert!(parse(&text[..text.len() - 13]).is_err());
        let mut bytes = Vec::new();
        crate::encode(
            &cad_model::Document::from_bodies(vec![body.clone()]),
            &mut bytes,
        )
        .unwrap();
        let saved = String::from_utf8(bytes).unwrap();
        assert_eq!(crate::decode(&saved).unwrap().bodies(), &[body]);
        assert!(crate::decode(&saved.replace(" |", " |!")).is_err());
    }
}
