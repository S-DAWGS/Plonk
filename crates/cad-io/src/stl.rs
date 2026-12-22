//! Binary STL export and an independent re-read check of the written file.
use cad_model::{Body, Document, Mesh, Tessellator};
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    io::{self, Write},
};

/// Write every body's mesh as one binary STL, coordinates in millimetres.
/// Returns the number of triangles written.
pub fn write_stl(
    doc: &Document,
    kernel: &impl Tessellator,
    out: impl Write,
) -> io::Result<u32> {
    let meshes = stl_meshes(doc, kernel)?;
    write_meshes(&meshes, out)
}

fn stl_meshes(doc: &Document, kernel: &impl Tessellator) -> io::Result<Vec<Mesh>> {
    doc.ids().zip(doc.bodies()).map(|(id, body)| {
        let mut mesh = kernel.tessellate(body);
        // Reject bad references and coordinates before emitting any bytes,
        // even if the malformed triangle would otherwise be discarded.
        for &index in mesh.triangles.iter().flatten() {
            let Some(vertex) = mesh.vertices.get(index) else {
                return Err(io::Error::new(io::ErrorKind::InvalidData,
                    format!("STL body ‘{}’ has a triangle with a missing vertex.", doc.body_info(id).name)));
            };
            if vertex.iter().any(|&v| !(v as f32).is_finite()) {
                return Err(io::Error::new(io::ErrorKind::InvalidData,
                    format!("STL body ‘{}’ has a coordinate outside finite STL precision.", doc.body_info(id).name)));
            }
        }
        // The kernel can leave a repeated vertex at a curved seam.
        // This triangle has no area; discarding it adds no new surface.
        mesh.triangles.retain(|&[a, b, c]| a != b && b != c && c != a);
        Ok(mesh)
    }).collect()
}

fn write_meshes(meshes: &[Mesh], mut out: impl Write) -> io::Result<u32> {
    let count = meshes.iter().map(|m| m.triangles.len()).sum::<usize>();
    let count = u32::try_from(count).map_err(|_| io::Error::other("too many triangles for STL"))?;
    let mut header = [0u8; 80];
    let label = b"CAD Workbench binary STL, units: millimetres";
    header[..label.len()].copy_from_slice(label);
    out.write_all(&header)?;
    out.write_all(&count.to_le_bytes())?;
    for mesh in meshes {
        for tri in &mesh.triangles {
            let [a, b, c] = tri.map(|i| mesh.vertices[i]);
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let n = if length > 0. {
                n.map(|x| x / length)
            } else {
                [0.; 3]
            };
            for value in [n, a, b, c].iter().flatten() {
                out.write_all(&(*value as f32).to_le_bytes())?;
            }
            out.write_all(&[0, 0])?;
        }
    }
    Ok(count)
}

/// Distinguish an invalid imported mesh from a combined-surface failure.
#[derive(Debug)]
pub enum StlPrepareError {
    ImportedMesh(String),
    BodySurface(String),
    BodyShell(String, &'static str),
    CombinedSurface,
    Serialization(String),
}

pub(crate) fn repair_stl_message(name: &str) -> String {
    format!(
        "STL mesh ‘{name}’ is not a closed, outward-facing solid. Repair it in a mesh editor and re-import it, or hide it to export the other bodies."
    )
}

impl fmt::Display for StlPrepareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ImportedMesh(name) => f.write_str(&repair_stl_message(name)),
            Self::BodySurface(name) => write!(f, "STL body ‘{name}’ is not a closed, oriented mesh with positive volume. Hide or repair it and try again."),
            Self::BodyShell(name, issue) => write!(f, "STL body ‘{name}’ {issue}. Hide or repair it and try again."),
            Self::CombinedSurface => f.write_str("STL requires a closed, oriented mesh with positive volume. Combine touching bodies with Union or export them separately."),
            Self::Serialization(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for StlPrepareError {}

/// Prepare an STL only if its serialized mesh is closed and consistently oriented.
/// Call this before opening or replacing a destination file.
pub fn prepare_stl(
    doc: &Document,
    kernel: &impl Tessellator,
) -> Result<(Vec<u8>, StlCheck), String> {
    prepare_stl_checked(doc, kernel).map_err(|error| error.to_string())
}

/// The name of the first imported mesh in `doc` that isn't a closed solid.
/// Check a set that still has its users' names before handing it on as bare bodies.
pub fn open_mesh_name(doc: &Document) -> Option<String> {
    doc.ids()
        .zip(doc.bodies())
        .find(|(_, body)| matches!(body, Body::ImportedMesh { facets, .. } if !facets.printable()))
        .map(|(id, _)| doc.body_info(id).name)
}

pub fn prepare_stl_checked(
    doc: &Document,
    kernel: &impl Tessellator,
) -> Result<(Vec<u8>, StlCheck), StlPrepareError> {
    if let Some(name) = open_mesh_name(doc) {
        return Err(StlPrepareError::ImportedMesh(name));
    }
    let meshes = stl_meshes(doc, kernel)
        .map_err(|error| StlPrepareError::Serialization(error.to_string()))?;
    let mut bytes = Vec::new();
    write_meshes(&meshes, &mut bytes)
        .map_err(|error| StlPrepareError::Serialization(error.to_string()))?;
    let triangles = read_stl(&bytes).map_err(StlPrepareError::Serialization)?;
    let mut offset = 0;
    let mut single = None;
    // Validate every body's exact serialized slice. A large positive volume
    // must not mask a missing or fully inward-wound body elsewhere. Keep
    // nested cavity shells together in their own body's signed volume.
    for (id, mesh) in doc.ids().zip(&meshes) {
        let count = mesh.triangles.len();
        let check = check_stl(&triangles[offset..offset + count]);
        if let Some(issue) = check.shell_issue {
            return Err(StlPrepareError::BodyShell(doc.body_info(id).name, issue));
        }
        if !check.printable() {
            return Err(StlPrepareError::BodySurface(doc.body_info(id).name));
        }
        single = Some(check);
        offset += count;
    }
    // Keep the combined-edge check: distinct valid bodies can still produce
    // a non-manifold STL when they share a touching boundary.
    let check = if meshes.len() == 1 { single.unwrap() } else { check_stl(&triangles) };
    if !check.printable() {
        return Err(StlPrepareError::CombinedSurface);
    }
    Ok((bytes, check))
}

/// Parse a binary STL into triangles.
pub fn read_stl(bytes: &[u8]) -> Result<Vec<[[f32; 3]; 3]>, String> {
    if bytes.len() < 84 {
        return Err("STL is shorter than its 84-byte header".into());
    }
    let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
    if bytes.len() != 84 + 50 * count {
        return Err(format!(
            "STL declares {count} triangles but has {} bytes",
            bytes.len()
        ));
    }
    let float = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    Ok((0..count)
        .map(|t| {
            let base = 84 + 50 * t + 12; // skip the stored normal
            [0, 1, 2].map(|v| [0, 1, 2].map(|axis| float(base + 12 * v + 4 * axis)))
        })
        .collect())
}

/// What a re-read STL contains, measured without the kernel.
#[derive(Clone, Debug, PartialEq)]
pub struct StlCheck {
    pub triangles: usize,
    pub low: [f32; 3],
    pub high: [f32; 3],
    /// Every edge (after welding identical vertices) is shared by exactly two triangles.
    pub closed: bool,
    /// Every shared edge is traversed once in each direction.
    pub oriented: bool,
    /// Signed volume in mm³; positive when the normals point outward.
    pub volume: f64,
    /// A problem within a closed, edge-oriented shell, beyond the edge check.
    /// Absence does not prove containment or detect all intersections.
    pub shell_issue: Option<&'static str>,
}

impl StlCheck {
    /// Passes our available topology and signed-volume checks, not an
    /// exhaustive geometric or manufacturability proof.
    pub fn printable(&self) -> bool {
        self.closed && self.oriented && self.volume.is_finite()
            && self.volume > 0. && self.shell_issue.is_none()
    }
}

fn root(parents: &mut [usize], mut n: usize) -> usize {
    while parents[n] != n {
        parents[n] = parents[parents[n]];
        n = parents[n];
    }
    n
}

struct Shell {
    origin: [f64; 3],
    min: [f64; 3],
    max: [f64; 3],
    volume: f64,
}

impl Shell {
    fn new(origin: [f64; 3]) -> Self {
        Self { origin, min: origin, max: origin, volume: 0. }
    }

    fn add(&mut self, points: [[f64; 3]; 3]) {
        for point in points {
            for k in 0..3 {
                self.min[k] = self.min[k].min(point[k]);
                self.max[k] = self.max[k].max(point[k]);
            }
        }
        self.volume += signed_volume(points, self.origin);
    }

    fn bounds_contain(&self, other: &Self) -> bool {
        (0..3).all(|k| self.min[k] <= other.min[k] && self.max[k] >= other.max[k])
    }
}

fn signed_volume(points: [[f64; 3]; 3], origin: [f64; 3]) -> f64 {
    let [a, b, c] = points.map(|p| std::array::from_fn::<_, 3, _>(|i| p[i] - origin[i]));
    (a[0] * (b[1] * c[2] - b[2] * c[1])
        + a[1] * (b[2] * c[0] - b[0] * c[2])
        + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.
}

pub fn check_stl(triangles: &[[[f32; 3]; 3]]) -> StlCheck {
    let mut ids: HashMap<[u32; 3], usize> = HashMap::new();
    let mut edges: HashMap<(usize, usize), (usize, i64, usize)> = HashMap::new();
    let mut parents: Vec<_> = (0..triangles.len()).collect();
    let (mut low, mut high) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    let mut volume = 0.;
    // The signed volume of a closed surface is translation invariant. Use a
    // nearby reference, as the imported mesh and 3MF checks do, to avoid
    // cancellation for a solid translated far from the world origin.
    let origin = triangles.first().map_or([0.; 3], |t| t[0]).map(f64::from);
    for (i, tri) in triangles.iter().enumerate() {
        let index = tri.map(|p| {
            for axis in 0..3 {
                low[axis] = low[axis].min(p[axis]);
                high[axis] = high[axis].max(p[axis]);
            }
            let next = ids.len();
            *ids.entry(p.map(|v| if v == 0. { 0 } else { v.to_bits() })).or_insert(next)
        });
        for k in 0..3 {
            let (a, b) = (index[k], index[(k + 1) % 3]);
            let edge = edges.entry((a.min(b), a.max(b))).or_insert((0, 0, i));
            if edge.0 == 1 {
                let first = root(&mut parents, edge.2);
                let second = root(&mut parents, i);
                parents[second] = first;
            }
            edge.0 += 1;
            edge.1 += if a < b { 1 } else { -1 };
        }
        volume += signed_volume(tri.map(|p| p.map(f64::from)), origin);
    }
    let (mut closed, mut oriented) = (!triangles.is_empty(), !triangles.is_empty());
    for (&(a, b), &(count, balance, _)) in &edges {
        closed &= a != b && count == 2;
        oriented &= count == 2 && balance == 0;
    }
    let mut shell_issue = None;
    if closed && oriented {
        // Edge-connected shells, not vertex-connected ones. Local volume for
        // each shell prevents cancellation between small distant components.
        let mut shells = BTreeMap::<usize, Shell>::new();
        for (i, tri) in triangles.iter().enumerate() {
            let points = tri.map(|p| p.map(f64::from));
            shells.entry(root(&mut parents, i)).or_insert_with(|| Shell::new(points[0])).add(points);
        }
        volume = shells.values().map(|s| s.volume).sum();
        if shells.values().any(|s| !s.volume.is_finite() || s.volume == 0.) {
            shell_issue = Some("contains a shell without finite nonzero volume");
        } else if shells.values().filter(|s| s.volume < 0.).any(|negative| {
            !shells.values().any(|positive| positive.volume > 0. && positive.bounds_contain(negative))
        }) {
            // Negative enclosed shells can be valid cavities. AABB containment
            // is deliberately conservative: it cannot prove actual enclosure.
            shell_issue = Some("contains an inward-facing shell outside any possible outer shell");
        }
    }
    StlCheck {
        triangles: triangles.len(),
        low,
        high,
        closed,
        oriented,
        volume,
        shell_issue,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::{Body, BoxKernel};

    #[test]
    fn collapsed_triangles_are_skipped_but_open_and_reversed_surfaces_fail() {
        #[derive(Clone, Copy)]
        enum Damage {
            Collapsed,
            Open,
            Reversed,
        }

        impl Tessellator for Damage {
            fn tessellate(&self, body: &Body) -> cad_model::Mesh {
                let mut mesh = BoxKernel.tessellate(body);
                mesh.triangles.push([0, 0, 1]);
                match self {
                    Self::Collapsed => {}
                    Self::Open => {
                        mesh.triangles.remove(0);
                    }
                    Self::Reversed => mesh.triangles[0].swap(1, 2),
                }
                mesh
            }
        }

        let doc = Document::from_bodies(vec![Body::new([1., 2., 3.], [2., 3., 4.]).unwrap()]);
        let (clean, _) = prepare_stl(&doc, &BoxKernel).unwrap();
        let (repaired, _) = prepare_stl(&doc, &Damage::Collapsed).unwrap();
        assert_eq!(repaired, clean);
        assert!(prepare_stl(&doc, &Damage::Open).is_err());
        assert!(prepare_stl(&doc, &Damage::Reversed).is_err());
    }

    #[test]
    fn combined_preflight_does_not_hide_an_empty_or_inward_body() {
        #[derive(Clone, Copy)]
        enum Damage { Empty, Inward, MissingVertex, Infinite }
        impl Tessellator for Damage {
            fn tessellate(&self, body: &Body) -> Mesh {
                let mut mesh = BoxKernel.tessellate(body);
                if body.origin()[0] > 10. {
                    match self {
                        Self::Empty => mesh.triangles.clear(),
                        Self::Inward => mesh.triangles.iter_mut().for_each(|t| t.swap(1, 2)),
                        Self::MissingVertex => mesh.triangles[0][0] = usize::MAX,
                        Self::Infinite => mesh.vertices[0][0] = f64::MAX,
                    }
                }
                mesh
            }
        }
        let mut doc = Document::from_bodies(vec![
            Body::new([0.; 3], [10.; 3]).unwrap(),
            Body::new([20., 0., 0.], [2.; 3]).unwrap(),
        ]);
        let id = doc.id_at(1).unwrap();
        let mut info = doc.body_info(id);
        info.name = "Small peg".into();
        doc.set_body_info(id, info);
        let (_, good) = prepare_stl(&doc, &BoxKernel).unwrap();
        assert_eq!(good.triangles, 24);
        assert!((good.volume - 1008.).abs() < 1e-9);
        for damage in [Damage::Empty, Damage::Inward] {
            // The old combined-only predicate incorrectly accepted both.
            let mut bytes = Vec::new();
            write_stl(&doc, &damage, &mut bytes).unwrap();
            let combined = check_stl(&read_stl(&bytes).unwrap());
            assert!(combined.closed && combined.oriented && combined.volume > 0.);
            let error = prepare_stl_checked(&doc, &damage).unwrap_err();
            match damage {
                Damage::Empty => assert!(matches!(error, StlPrepareError::BodySurface(name) if name == "Small peg")),
                Damage::Inward => assert!(matches!(error, StlPrepareError::BodyShell(name, _) if name == "Small peg")),
                _ => unreachable!(),
            }
        }
        for damage in [Damage::MissingVertex, Damage::Infinite] {
            let mut bytes = Vec::new();
            let error = write_stl(&doc, &damage, &mut bytes).unwrap_err();
            assert!(error.to_string().contains("Small peg"));
            assert!(bytes.is_empty());
            assert!(prepare_stl(&doc, &damage).unwrap_err().contains("Small peg"));
        }
        let touching = Document::from_bodies(vec![
            Body::new([0.; 3], [2.; 3]).unwrap(),
            Body::new([2., 0., 0.], [2.; 3]).unwrap(),
        ]);
        assert!(matches!(prepare_stl_checked(&touching, &BoxKernel), Err(StlPrepareError::CombinedSurface)));
    }

    #[test]
    fn disconnected_shells_cannot_hide_inside_a_positive_body_volume() {
        #[derive(Clone, Copy)]
        enum ExtraShell { Zero, Inward, Cavity, Outward }
        impl Tessellator for ExtraShell {
            fn tessellate(&self, body: &Body) -> Mesh {
                let mut mesh = BoxKernel.tessellate(body);
                let offset = mesh.vertices.len();
                if matches!(self, Self::Zero) {
                    mesh.vertices.extend([[20., 0., 0.], [21., 0., 0.], [22., 0., 0.], [23., 0., 0.]]);
                    mesh.triangles.extend([[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]].map(|t| t.map(|i| i + offset)));
                } else {
                    let at = if matches!(self, Self::Cavity) { [2.; 3] } else { [20., 0., 0.] };
                    let inner = BoxKernel.tessellate(&Body::new(at, [1.; 3]).unwrap());
                    mesh.vertices.extend(inner.vertices);
                    mesh.triangles.extend(inner.triangles.into_iter().map(|mut t| {
                        if !matches!(self, Self::Outward) { t.swap(1, 2); }
                        t.map(|i| i + offset)
                    }));
                }
                mesh
            }
        }
        let doc = Document::from_bodies(vec![Body::new([0.; 3], [10.; 3]).unwrap()]);
        for (extra, expected) in [
            (ExtraShell::Zero, "nonzero volume"),
            (ExtraShell::Inward, "inward-facing shell"),
        ] {
            let mut bytes = Vec::new();
            write_stl(&doc, &extra, &mut bytes).unwrap();
            let check = check_stl(&read_stl(&bytes).unwrap());
            assert!(check.closed && check.oriented && check.volume > 0.);
            assert!(!check.printable());
            assert!(check.shell_issue.unwrap().contains(expected));
            let error = prepare_stl(&doc, &extra).unwrap_err();
            assert!(error.contains("Body 1") && error.contains(expected), "{error}");
        }
        for (extra, volume) in [(ExtraShell::Cavity, 999.), (ExtraShell::Outward, 1001.)] {
            let (_, check) = prepare_stl(&doc, &extra).unwrap();
            assert!(check.printable() && check.shell_issue.is_none());
            assert!((check.volume - volume).abs() < 1e-9);
        }
    }

    #[test]
    fn a_body_with_a_valid_inward_cavity_keeps_its_subtracted_volume() {
        struct Cavity;
        impl Tessellator for Cavity {
            fn tessellate(&self, body: &Body) -> Mesh {
                let mut mesh = BoxKernel.tessellate(body);
                let inner = BoxKernel.tessellate(&Body::new([2.; 3], [2.; 3]).unwrap());
                let offset = mesh.vertices.len();
                mesh.vertices.extend(inner.vertices);
                mesh.triangles.extend(inner.triangles.iter().map(|t| [t[0] + offset, t[2] + offset, t[1] + offset]));
                mesh
            }
        }
        let doc = Document::from_bodies(vec![Body::new([0.; 3], [10.; 3]).unwrap()]);
        let (_, check) = prepare_stl(&doc, &Cavity).unwrap();
        assert!(check.closed && check.oriented);
        assert!((check.volume - 992.).abs() < 1e-9);
    }

    #[test]
    fn signed_zero_welds_and_translated_volume_uses_local_coordinates() {
        let doc = Document::from_bodies(vec![Body::new([0.; 3], [1.; 3]).unwrap()]);
        let mut bytes = Vec::new();
        write_stl(&doc, &BoxKernel, &mut bytes).unwrap();
        let mut triangles = read_stl(&bytes).unwrap();
        triangles[0][0][0] = -0.;
        let check = check_stl(&triangles);
        assert!(check.closed && check.oriented);
        assert!((check.volume - 1.).abs() < 1e-9);
        let p: [[f32; 3]; 4] = [
            [52502160., 7875806., 55725296.],
            [52502164., 7875766., 55725280.],
            [52502120., 7875840.5, 55725328.],
            [52502188., 7875790.5, 55725260.],
        ];
        let t = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]].map(|tri| tri.map(|i| p[i]));
        let check = check_stl(&t);
        assert!(check.closed && check.oriented);
        assert!((check.volume - 4052.).abs() < 1e-9, "{check:?}");
    }

    #[test]
    fn box_round_trips_through_binary_stl() {
        let doc = Document::from_bodies(vec![Body::new([1., 2., 3.], [2., 3., 4.]).unwrap()]);
        let mut bytes = Vec::new();
        assert_eq!(write_stl(&doc, &BoxKernel, &mut bytes).unwrap(), 12);
        assert_eq!(bytes.len(), 84 + 12 * 50);
        let check = check_stl(&read_stl(&bytes).unwrap());
        assert_eq!((check.low, check.high), ([1., 2., 3.], [3., 5., 7.]));
        assert!(check.closed && check.oriented);
        assert!((check.volume - 24.).abs() < 1e-9);
        // Dropping a triangle opens the surface; flipping one breaks orientation.
        let mut tris = read_stl(&bytes).unwrap();
        tris.pop();
        assert!(!check_stl(&tris).closed);
        let mut tris = read_stl(&bytes).unwrap();
        tris[0].swap(1, 2);
        let flipped = check_stl(&tris);
        assert!(flipped.closed && !flipped.oriented);
        assert!(read_stl(&bytes[..100]).is_err());
    }
}
