//! Open CASCADE adapter. OCCT handles never leave this crate: callers get
//! [`Solid`] values that own their shape, [`ShapeFacts`] read from the B-rep, and
//! plain [`cad_model::Mesh`] triangles.
//!
//! [`OcctKernel`] evaluates document bodies. A drilled box becomes an OCCT box minus
//! an OCCT cylinder. The result is cached by the body's exact parameters, so redraws,
//! picking, OBJ export and undo back to an earlier shape do not rerun the Boolean.
//! Boxes also retain an exact shape and expose the six faces of their compact mesh.
mod ffi;
#[cfg(test)]
mod weld_tests;

use cad_model::{
    Body, BooleanOp, BoxKernel, Curve, FaceId, Feature, Mesh, Point, Profile, ProfileSolid,
    Surface, Tessellator,
};
use cad_plop::{weld::Welded, Engine};
use cxx::UniquePtr;
use ffi::bridge;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

pub use bridge::{CylinderFace, ShapeFacts};

#[derive(Clone, Copy, Debug)]
pub struct ThreadSite {
    pub start: Point,
    pub axis: Point,
    pub radial: Point,
    pub radius: f64,
    pub length: f64,
    pub internal: bool,
}

/// An exact Open CASCADE shape. Dropping it releases the C++ handle.
pub struct Solid(
    UniquePtr<bridge::TopoDS_Shape>,
    /// What `facts` found, kept: the shape never changes, and the checks are slow on threads.
    std::cell::OnceCell<Result<ShapeFacts, String>>,
);

impl Solid {
    pub fn cuboid(origin: Point, size: Point) -> Result<Self, String> {
        check("box", &origin, &size)?;
        let ([x, y, z], [w, d, h]) = (origin, size);
        Self::wrap(bridge::make_box(x, y, z, w, d, h))
    }

    /// A cylinder along +Z whose base circle is centred at `base`.
    pub fn z_cylinder(base: Point, radius: f64, length: f64) -> Result<Self, String> {
        check("cylinder", &base, &[radius, length])?;
        let [x, y, z] = base;
        Self::wrap(bridge::make_cylinder(x, y, z, radius, length))
    }

    /// A cylinder whose base circle is centred at `base`, along unit `axis`.
    pub fn axis_cylinder(
        base: Point,
        axis: Point,
        radius: f64,
        length: f64,
    ) -> Result<Self, String> {
        check("cylinder", &[base, axis].concat(), &[radius, length])?;
        let ([x, y, z], [dx, dy, dz]) = (base, axis);
        Self::wrap(bridge::make_axis_cylinder(
            x, y, z, dx, dy, dz, radius, length,
        ))
    }

    /// Cylindrical frame and axial extent of the selected full cylindrical face.
    pub fn thread_site(&self, face: FaceId) -> Result<ThreadSite, String> {
        let v = bridge::thread_site(&self.0, face.0).map_err(|e| e.to_string())?;
        let &[x, y, z, dx, dy, dz, rx, ry, rz, radius, length, inside] = v.as_slice() else {
            return Err("The kernel returned an invalid thread site".into());
        };
        Ok(ThreadSite {
            start: [x, y, z],
            axis: [dx, dy, dz],
            radial: [rx, ry, rz],
            radius,
            length,
            internal: inside == 1.,
        })
    }

    pub fn threaded(&self, thread: cad_model::Thread) -> Result<Self, String> {
        thread.validate()?;
        Self::wrap(bridge::thread_solid(
            &self.0,
            &thread.numbers(),
            thread.internal,
            thread.left,
        ))
    }

    /// Round the straight edge running between `start` and `end`. The input is unchanged.
    pub fn fillet(&self, start: Point, end: Point, radius: f64) -> Result<Self, String> {
        check("fillet", &[start, end].concat(), &[radius])?;
        let ([x1, y1, z1], [x2, y2, z2]) = (start, end);
        Self::wrap(bridge::fillet_edge(&self.0, x1, y1, z1, x2, y2, z2, radius))
    }

    /// Bevel the straight edge between two points by `distance` on both faces.
    pub fn chamfer(&self, start: Point, end: Point, distance: f64) -> Result<Self, String> {
        check("chamfer", &[start, end].concat(), &[distance])?;
        let ([x1, y1, z1], [x2, y2, z2]) = (start, end);
        Self::wrap(bridge::chamfer_edge(
            &self.0, x1, y1, z1, x2, y2, z2, distance,
        ))
    }

    /// Hollow inward to `thickness`, opening the flat face through `point` that
    /// faces along `normal`.
    pub fn shell(&self, point: Point, normal: Point, thickness: f64) -> Result<Self, String> {
        check("shell", &[point, normal].concat(), &[thickness])?;
        let ([px, py, pz], [nx, ny, nz]) = (point, normal);
        Self::wrap(bridge::shell_solid(
            &self.0, px, py, pz, nx, ny, nz, thickness,
        ))
    }

    /// Sweep the flat face through `point` facing `normal` out (or in) by `distance`.
    pub fn push(&self, point: Point, normal: Point, distance: f64) -> Result<Self, String> {
        check("push", &[point, normal].concat(), &[distance.abs()])?;
        let ([px, py, pz], [nx, ny, nz]) = (point, normal);
        Self::wrap(bridge::push_face(&self.0, px, py, pz, nx, ny, nz, distance))
    }

    /// Remove the face nearest `point` and heal the solid.
    pub fn remove_face(&self, point: Point) -> Result<Self, String> {
        check("delete face", &point, &[1.])?;
        Self::wrap(bridge::remove_face(&self.0, point[0], point[1], point[2]))
    }

    /// Move the face nearest `point` by `distance` along its normal.
    pub fn offset_face(&self, point: Point, distance: f64) -> Result<Self, String> {
        check("offset face", &point, &[distance.abs()])?;
        Self::wrap(bridge::offset_face(
            &self.0, point[0], point[1], point[2], distance,
        ))
    }

    /// Fillet (or chamfer) several straight edges together.
    pub fn round(&self, edges: &[[Point; 3]], size: f64, bevel: bool) -> Result<Self, String> {
        let ends: Vec<f64> = edges.iter().flat_map(|e| e.concat()).collect();
        check("edges", &ends, &[size])?;
        Self::wrap(bridge::round_edges(&self.0, &ends, size, bevel))
    }

    /// Tilt the flat face through `point` (outward `normal`) by `degrees`, pivoting on
    /// the plane through `neutral` across `direction`.
    pub fn draft(
        &self,
        point: Point,
        normal: Point,
        direction: Point,
        neutral: Point,
        degrees: f64,
    ) -> Result<Self, String> {
        let v = [point, normal, direction, neutral].concat();
        check("draft", &v, &[degrees.abs()])?;
        Self::wrap(bridge::draft_face(&self.0, &v, degrees))
    }

    /// A copy placed by a matrix and shift.
    /// The matrix must describe a rotation or mirror.
    pub fn placed(&self, placement: &cad_model::Placement) -> Result<Self, String> {
        let rows = [0, 1, 2].map(|i| [placement[3 * i], placement[3 * i + 1], placement[3 * i + 2]]);
        let dot = |a: Point, b: Point| (0..3).map(|i| a[i] * b[i]).sum::<f64>();
        let rigid = (0..3).all(|i| {
            (0..3).all(|j| (dot(rows[i], rows[j]) - if i == j { 1. } else { 0. }).abs() <= 1e-6)
        });
        if !rigid || placement.iter().any(|v| !v.is_finite()) {
            return Err("The imported solid has an invalid placement.".into());
        }
        Self::wrap(bridge::transform(&self.0, placement))
    }

    /// The solid stored as STEP text in an imported body.
    pub fn from_step_text(text: &str) -> Result<Self, String> {
        Self::wrap(bridge::step_text_shape(text))
    }

    /// Every solid in a STEP file, as one shape, in millimetres.
    pub fn read_step(path: &std::path::Path) -> Result<Self, String> {
        Self::wrap(bridge::read_step(&path.to_string_lossy()))
    }

    /// Physical edges from the B-rep topology (cylinder seams excluded).
    pub fn edges(&self) -> Result<Vec<Edge>, String> {
        let edges = bridge::list_edges(&self.0).map_err(|e| e.to_string())?;
        Ok(edges
            .iter()
            .map(|edge| Edge {
                kind: match edge.kind {
                    bridge::EdgeType::Line => EdgeKind::Line,
                    bridge::EdgeType::Circle => EdgeKind::Circle,
                    _ => EdgeKind::Other,
                },
                points: edge
                    .points
                    .chunks_exact(3)
                    .map(|p| [p[0], p[1], p[2]])
                    .collect(),
            })
            .collect())
    }

    /// A closed sketch profile swept by `vector` (mm).
    pub fn profile_prism(profile: &Profile, vector: Point) -> Result<Self, String> {
        profile.validate().map_err(str::to_owned)?;
        let [dx, dy, dz] = vector;
        Self::wrap(bridge::make_profile_prism(
            &segments(&profile.curves),
            dx,
            dy,
            dz,
        ))
    }

    fn profile_solid(recipe: &ProfileSolid) -> Result<Self, String> {
        match recipe {
            ProfileSolid::Revolve {
                profile,
                axis_start,
                axis_end,
                degrees,
            } => Self::wrap(bridge::make_profile_revolve(
                &segments(&profile.curves),
                &[*axis_start, *axis_end].concat(),
                *degrees,
            )),
            ProfileSolid::Sweep { profile, path } => Self::wrap(bridge::make_profile_sweep(
                &segments(&profile.curves),
                &segments(path),
            )),
            ProfileSolid::Loft { sections } => {
                let outlines: Vec<_> = sections.iter().map(|p| segments(&p.curves)).collect();
                let lengths: Vec<_> = outlines.iter().map(Vec::len).collect();
                Self::wrap(bridge::make_profile_loft(&outlines.concat(), &lengths))
            }
        }
    }

    /// Boolean union. The inputs are left unchanged.
    pub fn fuse(&self, other: &Solid) -> Result<Self, String> {
        Self::wrap(bridge::fuse(&self.0, &other.0))
    }

    /// Boolean intersection. The inputs are left unchanged.
    pub fn common(&self, other: &Solid) -> Result<Self, String> {
        Self::wrap(bridge::common(&self.0, &other.0))
    }

    /// The same solid with faces on one surface merged, so no seams are left.
    pub fn unified(&self) -> Result<Self, String> {
        Self::wrap(bridge::unify(&self.0))
    }

    /// Boolean subtraction. The inputs are left unchanged.
    pub fn cut(&self, tool: &Solid) -> Result<Self, String> {
        Self::wrap(bridge::cut(&self.0, &tool.0))
    }

    pub fn facts(&self) -> Result<ShapeFacts, String> {
        self.1
            .get_or_init(|| bridge::inspect(&self.0).map_err(|e| e.to_string()))
            .clone()
    }

    /// Meshes with the default engine: Open CASCADE's own C++ weld.
    pub fn tessellate(&self, tolerance: Tolerance) -> Result<TriMesh, String> {
        self.tessellate_with(tolerance, Engine::default())
    }

    /// Open CASCADE makes the triangles for each face; `engine` picks the weld
    /// that joins their corners: the C++ one or Plop's Rust one.
    /// Open CASCADE's triangles before welding: nine numbers per triangle.
    pub fn corners(&self, tolerance: Tolerance) -> Result<Vec<f64>, String> {
        bridge::tessellate(&self.0, tolerance.linear, tolerance.angular)
            .map(|data| data.corners)
            .map_err(|e| e.to_string())
    }

    pub fn tessellate_with(&self, tolerance: Tolerance, engine: Engine) -> Result<TriMesh, String> {
        let data = bridge::tessellate(&self.0, tolerance.linear, tolerance.angular)
            .map_err(|e| e.to_string())?;
        mesh_from(data, engine)
    }

    fn wrap(
        result: Result<UniquePtr<bridge::TopoDS_Shape>, cxx::Exception>,
    ) -> Result<Self, String> {
        match result {
            Ok(shape) if !shape.is_null() => Ok(Self(shape, std::cell::OnceCell::new())),
            Ok(_) => Err("Open CASCADE returned no shape".into()),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Export already omits repeated-index triangles. Certify the same indexed
/// surface for print analysis only when every omitted triangle had an exactly
/// repeated source corner (not one collapsed by quantization). Keep all raw
/// positions, faces and topology diagnostics unchanged.
fn export_equivalent_seams(corners: &[f64], welded: &Welded) -> Option<Rc<Vec<[usize; 3]>>> {
    if welded.manifold || welded.collapsed_edges == 0 || welded.unmatched_edges != 0
        || welded.dropped_triangles != 0 || welded.triangles.len() != welded.source.len()
        || welded.vertices.iter().flatten().any(|v| !v.is_finite()) { return None; }
    let mut used = vec![false; welded.vertices.len()];
    let mut kept = Vec::with_capacity(welded.triangles.len());
    let mut edges = HashMap::<(usize, usize), (u8, i8, usize)>::new();
    let mut parents = Vec::new();
    for (&[a,b,c], &source) in welded.triangles.iter().zip(&welded.source) {
        if [a,b,c].iter().any(|&i| i >= used.len()) { return None; }
        if a == b || b == c || c == a {
            let start = source.checked_mul(9)?;
            let raw = corners.get(start..start.checked_add(9)?)?;
            if !raw.iter().all(|p| p.is_finite()) || !(raw[..3] == raw[3..6] || raw[3..6] == raw[6..] || raw[6..] == raw[..3]) { return None; }
            continue;
        }
        for i in [a,b,c] { used[i] = true; }
        let id = kept.len();
        kept.push([a,b,c]); parents.push(id);
        for (u,v) in [(a,b),(b,c),(c,a)] {
            let edge = edges.entry((u.min(v), u.max(v))).or_insert((0,0,id));
            if edge.0 == 2 { return None; }
            if edge.0 == 1 { cad_model::mesh_shell::join(&mut parents, edge.2, id); }
            edge.0 += 1; edge.1 += if u < v {1} else {-1};
        }
    }
    if kept.is_empty() || used.iter().any(|&u| !u) || edges.values().any(|&(n,d,_)| n != 2 || d != 0) { return None; }
    let summary = cad_model::mesh_shell::summarize(&mut parents, kept.iter().map(|t| t.map(|i| welded.vertices[i])));
    (summary.issue.is_none() && summary.volume.is_finite() && summary.volume > 0.).then(|| Rc::new(kept))
}

/// Loose triangles from the bridge, welded by the chosen engine.
fn mesh_from(data: bridge::MeshData, engine: Engine) -> Result<TriMesh, String> {
    let triangles = data.corners.len() / 9;
    if !data.corners.len().is_multiple_of(9) || data.triangle_faces.len() != triangles {
        return Err(format!(
            "tessellate: {} face numbers for {} corner values; expected one face number per triangle",
            data.triangle_faces.len(),
            data.corners.len()
        ));
    }
    if let Some(&bad) = data
        .triangle_faces
        .iter()
        .find(|&&f| f as usize >= data.faces.len())
    {
        return Err(format!(
            "tessellate: face number {bad} is past the {} faces",
            data.faces.len()
        ));
    }
    let welded = weld_with(&data.corners, engine)?;
    let seam_surface = export_equivalent_seams(&data.corners, &welded);
    let planes = data
        .faces
        .iter()
        .map(|face| {
            (face.kind == bridge::SurfaceType::Plane).then_some(Plane {
                origin: [face.px, face.py, face.pz],
                normal: [face.nx, face.ny, face.nz],
            })
        })
        .collect();
    Ok(TriMesh {
        planes,
        mesh: Rc::new(Mesh {
            faces: data
                .faces
                .iter()
                .map(|face| match face.kind {
                    bridge::SurfaceType::Plane => Surface::Plane,
                    bridge::SurfaceType::Cylinder => Surface::Cylinder {
                        radius: face.radius,
                    },
                    _ => Surface::Other,
                })
                .collect(),
            triangle_faces: welded
                .source
                .iter()
                .map(|&t| FaceId(data.triangle_faces[t] as usize))
                .collect(),
            vertices: welded.vertices,
            triangles: welded.triangles,
        }),
        manifold: welded.manifold,
        unmatched_edges: welded.unmatched_edges,
        overused_edges: welded.overused_edges,
        collapsed_edges: welded.collapsed_edges,
        seam_surface,
    })
}

/// Welds loose triangles (nine numbers each: three corners of x, y, z) with
/// the chosen engine's weld.
pub fn weld_with(corners: &[f64], engine: Engine) -> Result<Welded, String> {
    Ok(match engine {
        Engine::Occt => occt_weld_flat(corners)?,
        Engine::Plop => {
            let loose: Vec<[Point; 3]> = corners
                .chunks_exact(9)
                .map(|c| [[c[0], c[1], c[2]], [c[3], c[4], c[5]], [c[6], c[7], c[8]]])
                .collect();
            cad_plop::weld::weld(&loose)
        }
    })
}

/// The C++ weld, for the Open CASCADE engine (the default): same 1e-8 mm
/// grid and edge check. Corners that are not finite numbers are undefined here;
/// Plop's weld drops their triangle.
fn occt_weld_flat(corners: &[f64]) -> Result<Welded, String> {
    let data = bridge::weld_corners(corners).map_err(|e| e.to_string())?;
    Ok(Welded {
        vertices: data
            .positions
            .chunks_exact(3)
            .map(|p| [p[0], p[1], p[2]])
            .collect(),
        triangles: data
            .triangles
            .chunks_exact(3)
            .map(|t| [t[0] as usize, t[1] as usize, t[2] as usize])
            .collect(),
        source: (0..corners.len() / 9).collect(),
        manifold: data.manifold,
        unmatched_edges: data.unmatched_edges as usize,
        overused_edges: data.overused_edges as usize,
        collapsed_edges: data.collapsed_edges as usize,
        dropped_triangles: 0,
    })
}

#[cfg(test)]
fn occt_weld(triangles: &[[Point; 3]]) -> Result<Welded, String> {
    let flat: Vec<f64> = triangles.iter().flatten().flatten().copied().collect();
    occt_weld_flat(&flat)
}

/// A profile as the bridge's segment list: 13 numbers per curve.
fn segments(curves: &[Curve]) -> Vec<f64> {
    let mut out = Vec::new();
    for curve in curves {
        let (kind, values): (f64, [Point; 4]) = match *curve {
            Curve::Line { a, b } => (0., [a, b, [0.; 3], [0.; 3]]),
            Curve::Arc { start, end, .. } => {
                // Any point strictly inside the arc fixes it; use the middle sample.
                let samples = curve.samples();
                (1., [start, samples[samples.len() / 2], end, [0.; 3]])
            }
            Curve::Circle {
                centre,
                normal,
                radius,
            } => (2., [centre, normal, [radius, 0., 0.], [0.; 3]]),
            Curve::Bezier { a, c1, c2, b } => (3., [a, c1, c2, b]),
        };
        out.push(kind);
        out.extend(values.iter().flatten());
    }
    out
}

/// Exact numbers of a profile and distance, for the evaluation cache key.
fn profile_numbers(profile: &Profile, distance: f64) -> Vec<f64> {
    let mut out = vec![
        profile.normal[0],
        profile.normal[1],
        profile.normal[2],
        distance,
    ];
    for curve in &profile.curves {
        match *curve {
            Curve::Line { a, b } => out.extend([[0.; 3], a, b].concat()),
            Curve::Bezier { a, c1, c2, b } => out.extend([[3., 0., 0.], a, c1, c2, b].concat()),
            Curve::Arc {
                centre,
                normal,
                start,
                end,
            } => out.extend([[1., 0., 0.], centre, normal, start, end].concat()),
            Curve::Circle {
                centre,
                normal,
                radius,
            } => out.extend([[2., 0., 0.], centre, normal, [radius, 0., 0.]].concat()),
        }
    }
    out
}

/// OCCT accepts a zero or NaN radius and returns an invalid shape without an
/// exception, so reject such input before it reaches the kernel.
fn check(what: &str, position: &[f64], lengths: &[f64]) -> Result<(), String> {
    if position.iter().all(|v| v.is_finite()) && lengths.iter().all(|v| v.is_finite() && *v > 0.0) {
        Ok(())
    } else {
        Err(format!(
            "{what} needs finite coordinates and positive dimensions"
        ))
    }
}

/// Mesh chord tolerances: maximum distance from the surface in millimetres and
/// maximum angle between neighbouring facets in radians.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tolerance {
    pub linear: f64,
    pub angular: f64,
}

impl Default for Tolerance {
    fn default() -> Self {
        Self {
            linear: 0.005,
            angular: 0.1,
        }
    }
}

/// Triangles welded at 1e-8 mm, plus the mesh's own edge check. A valid solid can
/// still give a non-manifold mesh, e.g. where a bore touches a wall along a line.
#[derive(Clone, Debug)]
pub struct TriMesh {
    /// Shared, so the viewport can hold on to it (and its GPU copy) without copying.
    pub mesh: Rc<Mesh>,
    /// For each face of `mesh.faces`: its plane if the face is planar.
    pub planes: Vec<Option<Plane>>,
    pub manifold: bool,
    pub unmatched_edges: usize,
    pub overused_edges: usize,
    pub collapsed_edges: usize,
    seam_surface: Option<Rc<Vec<[usize; 3]>>>,
}

impl TriMesh {
    /// The exact export-equivalent analysis surface; callers still require
    /// valid source solid facts. Raw display mesh and diagnostics are unchanged.
    pub fn checked_print_triangles(&self) -> Option<&[[usize; 3]]> {
        if self.manifold { Some(&self.mesh.triangles) }
        else { self.seam_surface.as_ref().map(|t| t.as_slice()) }
    }
}

/// A planar face: a point on it and its outward unit normal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub origin: Point,
    pub normal: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    Line,
    Circle,
    Other,
}

/// A topological edge. Lines carry their two end points; curves are sampled.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub kind: EdgeKind,
    pub points: Vec<Point>,
}

/// An evaluated body: for CAD solids, the Open CASCADE solid with its facts,
/// mesh and edges; for imported STL meshes, the mesh and facts only (no solid).
pub struct Evaluated {
    solid: Option<Solid>,
    pub facts: ShapeFacts,
    pub mesh: TriMesh,
    pub edges: Vec<Edge>,
}

impl Evaluated {
    pub fn solid(&self) -> Result<&Solid, String> {
        self.solid.as_ref().ok_or_else(|| "STL meshes have no editable CAD solid.".into())
    }

    /// Where the solid balances at uniform density, in world millimetres.
    pub fn balance_point(&self) -> Option<Point> {
        let point = self.facts.volume_centroid;
        (self.solid.is_some()
            && self.facts.volume.is_finite()
            && self.facts.volume > 0.
            && point.iter().all(|v| v.is_finite()))
        .then_some(point)
    }
}

#[derive(PartialEq, Eq, Hash)]
struct RecipeKey {
    origin: [u64; 3],
    size: [u64; 3],
    through: Option<[u64; 3]>,
    extrusion: Option<u64>,
    profile: Vec<u64>,
    features: Vec<u64>,
    /// For imported bodies: a hash of the STEP text and the placement.
    import: Vec<u64>,
}

/// Every number of a recipe, nested bodies included, as one flat list.
fn recipe_bits(body: &Body) -> Vec<u64> {
    let key = recipe(body);
    let mut out = Vec::new();
    for part in [
        key.origin.to_vec(),
        key.size.to_vec(),
        key.through.map(|t| t.to_vec()).unwrap_or_default(),
        key.extrusion.into_iter().collect(),
        key.profile,
        key.features,
        key.import,
    ] {
        out.push(part.len() as u64);
        out.extend(part);
    }
    out
}

/// Hash of an imported part's STEP text. The text can be megabytes and the cache is
/// asked about every body every frame, so each file is hashed once and remembered by
/// its shared pointer (a `Weak`, so a forgotten import frees its text).
fn step_hash(step: &std::sync::Arc<String>) -> u64 {
    use std::hash::{Hash, Hasher};
    use std::sync::{Arc, Weak};
    thread_local! {
        static KNOWN: RefCell<Vec<(Weak<String>, u64)>> = const { RefCell::new(Vec::new()) };
    }
    KNOWN.with_borrow_mut(|known| {
        if let Some((_, hash)) = known.iter().find(|(w, _)| w.as_ptr() == Arc::as_ptr(step)) {
            return *hash;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        step.hash(&mut hasher);
        let hash = hasher.finish();
        known.retain(|(w, _)| w.strong_count() > 0);
        known.push((Arc::downgrade(step), hash));
        hash
    })
}

fn recipe(body: &Body) -> RecipeKey {
    let through = match body {
        Body::DrilledBox { hole, .. } => {
            let [u, v] = hole.centre();
            Some([u, v, hole.radius()].map(f64::to_bits))
        }
        _ => None,
    };
    let import = match body {
        Body::Imported {
            step, placement, ..
        } => std::iter::once(step_hash(step))
            .chain(placement.iter().map(|v| v.to_bits()))
            .collect(),
        Body::ImportedMesh { facets, placement, .. } => std::iter::once(facets.fingerprint())
            .chain(placement.iter().map(|v| v.to_bits()))
            .chain(std::iter::once(u64::MAX))
            .collect(),
        _ => Vec::new(),
    };
    RecipeKey {
        import,
        origin: body.origin().map(f64::to_bits),
        size: body.size().map(f64::to_bits),
        through,
        extrusion: body.extrusion().map(|(_, h)| h.to_bits()),
        profile: match body.profile_solid() {
            Some(ProfileSolid::Revolve {
                profile,
                axis_start,
                axis_end,
                degrees,
            }) => [
                vec![-1.],
                axis_start.to_vec(),
                axis_end.to_vec(),
                profile_numbers(profile, *degrees),
            ]
            .concat(),
            Some(ProfileSolid::Sweep { profile, path }) => {
                let section = profile_numbers(profile, 0.);
                // Curve geometry is stored losslessly. The normal slot is unused for an open path.
                let spine = Profile {
                    curves: path.clone(),
                    normal: [0.; 3],
                };
                [
                    vec![-3., section.len() as f64],
                    section,
                    profile_numbers(&spine, 0.),
                ]
                .concat()
            }
            Some(ProfileSolid::Loft { sections }) => {
                let mut out = vec![-2.];
                for profile in sections {
                    let values = profile_numbers(profile, 0.);
                    out.push(values.len() as f64);
                    out.extend(values);
                }
                out
            }
            None => body
                .profile()
                .map(|(p, d)| profile_numbers(p, d))
                .unwrap_or_default(),
        }
        .into_iter()
        .map(f64::to_bits)
        .collect(),
        features: body
            .features()
            .iter()
            .flat_map(|feature| match feature {
                Feature::Thread(t) => [
                    vec![40., f64::from(t.internal), f64::from(t.left)],
                    t.numbers().to_vec(),
                ]
                .concat(),
                Feature::Hole {
                    centre,
                    direction,
                    diameter,
                } => [[0., 0., 0.], *centre, *direction, [*diameter, 0., 0.]].concat(),
                Feature::Fillet { start, end, radius } => {
                    [[1., 0., 0.], *start, *end, [*radius, 0., 0.]].concat()
                }
                Feature::Extrude { profile, distance } => {
                    [vec![2., 0., 0.], profile_numbers(profile, *distance)].concat()
                }
                Feature::Chamfer {
                    start,
                    end,
                    distance,
                } => [[4., 0., 0.], *start, *end, [*distance, 0., 0.]].concat(),
                Feature::Shell {
                    point,
                    normal,
                    thickness,
                } => [[5., 0., 0.], *point, *normal, [*thickness, 0., 0.]].concat(),
                Feature::Push {
                    point,
                    normal,
                    distance,
                } => [[6., 0., 0.], *point, *normal, [*distance, 0., 0.]].concat(),
                Feature::RemoveFace { point } => [[9., 0., 0.], *point].concat(),
                Feature::OffsetFace { point, distance } => [[10., *distance, 0.], *point].concat(),
                Feature::Round { edges, size, bevel } => {
                    let mut v = vec![7., f64::from(u8::from(*bevel)), *size];
                    v.extend(edges.iter().flat_map(|e| e.concat()));
                    v
                }
                Feature::Draft {
                    point,
                    normal,
                    direction,
                    neutral,
                    angle,
                } => [[8., *angle, 0.], *point, *normal, *direction, *neutral].concat(),
                Feature::Boolean { op, body } => {
                    let bits = recipe_bits(body);
                    [
                        vec![3., *op as u8 as f64, bits.len() as f64],
                        bits.into_iter().map(f64::from_bits).collect(),
                    ]
                    .concat()
                }
            })
            .map(f64::to_bits)
            .collect(),
    }
}

/// One edge of a face boundary, read exactly from the B-rep.
#[derive(Clone, Debug, PartialEq)]
pub enum BoundaryEdge {
    /// A line, arc or full circle, as a sketch curve (arcs run counter-clockwise
    /// about their normal from `start` to `end`).
    Exact(Curve),
    /// A curve that isn't a line or a circle (an ellipse, B-spline, ...): its
    /// geometry type and points along it in the boundary's direction.
    Unsupported {
        kind: &'static str,
        points: [Point; 3],
    },
}

/// A flat face's boundary: the outer loop first, then each hole, edges in order.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceBoundary {
    pub loops: Vec<Vec<BoundaryEdge>>,
}

impl FaceBoundary {
    /// The loops as exact curves, or `None` when any edge is unsupported.
    pub fn exact_loops(&self) -> Option<Vec<Vec<Curve>>> {
        self.loops
            .iter()
            .map(|edges| {
                edges
                    .iter()
                    .map(|e| match e {
                        BoundaryEdge::Exact(curve) => Some(*curve),
                        BoundaryEdge::Unsupported { .. } => None,
                    })
                    .collect()
            })
            .collect()
    }

    /// Every unsupported edge, with its loop.
    pub fn unsupported(&self) -> Vec<(usize, &'static str, [Point; 3])> {
        self.loops
            .iter()
            .enumerate()
            .flat_map(|(l, edges)| {
                edges.iter().filter_map(move |e| match e {
                    BoundaryEdge::Unsupported { kind, points } => Some((l, *kind, *points)),
                    BoundaryEdge::Exact(_) => None,
                })
            })
            .collect()
    }
}

/// Name of an OCCT GeomAbs_CurveType code.
fn curve_type_name(code: f64) -> &'static str {
    match code as i64 {
        0 => "line",
        1 => "circle",
        2 => "ellipse",
        3 => "hyperbola",
        4 => "parabola",
        5 => "Bézier curve",
        6 => "B-spline curve",
        7 => "offset curve",
        _ => "free-form curve",
    }
}

impl Evaluated {
    /// The flat face whose outward normal points along `direction`, the one furthest
    /// out that way when several do (the outside face of a plate, not a pocket floor).
    pub fn face_facing(&self, direction: Point) -> Option<usize> {
        let l = (direction[0].powi(2) + direction[1].powi(2) + direction[2].powi(2)).sqrt();
        let d = direction.map(|v| v / l);
        let dot = |a: Point, b: Point| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        self.mesh
            .planes
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.map(|p| (i, p)))
            .filter(|(_, p)| dot(p.normal, d) > 1. - 1e-6)
            .max_by(|a, b| dot(a.1.origin, d).total_cmp(&dot(b.1.origin, d)))
            .map(|(i, _)| i)
    }
}

impl Solid {
    /// The exact boundary of face `index` (as numbered in the mesh), outer loop first.
    pub fn face_boundary(&self, index: usize) -> Result<FaceBoundary, String> {
        let raw = bridge::face_loops(&self.0, index as u32).map_err(|e| e.to_string())?;
        Ok(FaceBoundary::from_records(&raw))
    }
}

/// One imported STEP solid as a body, refused unless its bounds are usable and
/// the STEP text Plonk will save for it reads back as a shape.
fn checked_step_body(text: String, lower: Point, upper: Point) -> Result<Body, String> {
    let size = [0, 1, 2].map(|i| upper[i] - lower[i]);
    if !lower.into_iter().all(f64::is_finite)
        || size.into_iter().any(|n| !n.is_finite() || n <= 0.)
    {
        return Err("an imported solid has invalid bounds".into());
    }
    Solid::from_step_text(&text)
        .map_err(|error| format!("an imported solid can't be read back from STEP: {error}"))?;
    Ok(Body::imported(text, lower, size))
}

/// A closed planar outline grown (`distance` > 0) or shrunk, corners rounded with
/// arcs, read exactly. Lines and arcs stay lines and arcs.
pub fn offset_outline(profile: &Profile, distance: f64) -> Result<FaceBoundary, String> {
    profile.validate().map_err(str::to_owned)?;
    let raw =
        bridge::offset_outline(&segments(&profile.curves), distance).map_err(|e| e.to_string())?;
    Ok(FaceBoundary::from_records(&raw))
}

impl FaceBoundary {
    /// Parse the bridge's 19-number edge records.
    fn from_records(raw: &[f64]) -> Self {
        let mut loops: Vec<Vec<BoundaryEdge>> = Vec::new();
        for r in raw.chunks_exact(19) {
            let p = |i: usize| [r[i], r[i + 1], r[i + 2]];
            let (start, middle, end, centre, axis, radius) =
                (p(3), p(6), p(9), p(12), p(15), r[18]);
            let edge = match r[1] as i64 {
                0 => BoundaryEdge::Exact(Curve::Line { a: start, b: end }),
                1 => {
                    let gap = (0..3).map(|i| (start[i] - end[i]).powi(2)).sum::<f64>();
                    if gap.sqrt() < 1e-9 {
                        BoundaryEdge::Exact(Curve::Circle {
                            centre,
                            normal: axis,
                            radius,
                        })
                    } else {
                        // Choose the normal so the arc runs counter-clockwise from
                        // start through the middle to the end.
                        let arc = |normal: Point| Curve::Arc {
                            centre,
                            normal,
                            start,
                            end,
                        };
                        let forward = arc(axis);
                        let on = |c: &Curve| {
                            let m = c.at(0.5);
                            let gap = (0..3).map(|i| (m[i] - middle[i]).powi(2)).sum::<f64>();
                            gap.sqrt() < 1e-6 * radius.max(1.)
                        };
                        if on(&forward) {
                            BoundaryEdge::Exact(forward)
                        } else {
                            BoundaryEdge::Exact(arc(axis.map(|v| -v)))
                        }
                    }
                }
                _ => BoundaryEdge::Unsupported {
                    kind: curve_type_name(r[2]),
                    points: [start, middle, end],
                },
            };
            let l = r[0] as usize;
            while loops.len() <= l {
                loops.push(Vec::new());
            }
            loops[l].push(edge);
        }
        FaceBoundary { loops }
    }
}

/// A finished shape, and the frame it was last asked for.
struct Cached {
    shape: Rc<Result<Evaluated, String>>,
    used: u64,
}

/// A rigid translation that preserves coordinates at the existing signed weld
/// grid's precision. Shared by the exact-kernel cache and prepared-mesh caches.
pub struct CheckedTranslation {
    motion: cad_model::Motion,
    shift: Point,
}

impl CheckedTranslation {
    fn error() -> String {
        "Translation cannot preserve geometry at these coordinates.".to_string()
    }

    pub fn new(shift: Point) -> Result<Self, String> {
        if shift.iter().any(|v| !v.is_finite()) {
            return Err(Self::error());
        }
        Ok(Self { motion: cad_model::Motion::translation(shift), shift })
    }

    /// A positive-size recipe must not become unrepresentable after moving it.
    pub fn body(&self, body: &Body) -> Result<Body, String> {
        let moved = body.moved(&self.motion).map_err(str::to_owned)?;
        for i in 0..3 {
            let origin = moved.origin()[i];
            let end = origin + moved.size()[i];
            if !origin.is_finite() || !end.is_finite() || (body.size()[i] > 0. && end <= origin) {
                return Err(Self::error());
            }
        }
        Ok(moved)
    }

    /// Check reconstruction of the source and the requested displacement,
    /// within the existing mesh weld precision and signed key domain.
    pub fn point(&self, point: Point) -> Result<Point, String> {
        const WELD_PRECISION_MM: f64 = 1e-8;
        const WELD_GRID_PER_MM: f64 = 1e8;
        let moved = self.motion.point(point);
        if (0..3).any(|i| {
            let grid = moved[i] * WELD_GRID_PER_MM;
            // Both welders index points on this signed i64 grid. The upper
            // f64 boundary rounds to 2^63 (exclusive); spacing at either
            // boundary exceeds one integer.
            !point[i].is_finite() || !moved[i].is_finite() || !grid.is_finite()
                || grid < i64::MIN as f64 || grid >= i64::MAX as f64
                || ((moved[i] - self.shift[i]) - point[i]).abs() > WELD_PRECISION_MM
                || ((moved[i] - point[i]) - self.shift[i]).abs() > WELD_PRECISION_MM
        }) {
            return Err(Self::error());
        }
        Ok(moved)
    }

    /// Reject any collapsed positive extent, in addition to point precision.
    pub fn bounds(&self, lower: Point, upper: Point) -> Result<(Point, Point), String> {
        let moved_lower = self.point(lower)?;
        let moved_upper = self.point(upper)?;
        if (0..3).any(|i| upper[i] > lower[i] && moved_upper[i] <= moved_lower[i]) {
            return Err(Self::error());
        }
        Ok((moved_lower, moved_upper))
    }
}

/// Evaluates body recipes with Open CASCADE and caches each distinct recipe.
#[derive(Default)]
pub struct OcctKernel {
    tolerance: Tolerance,
    /// Which weld runs: set when the kernel is made, never changed after, so
    /// cached meshes never mix the two.
    engine: Engine,
    cache: RefCell<HashMap<RecipeKey, Cached>>,
    /// Counts calls to [`OcctKernel::forget_unused`], one per drawn frame.
    frame: Cell<u64>,
    booleans: Cell<usize>,
    fillets: Cell<usize>,
}

impl OcctKernel {
    pub fn with_tolerance(tolerance: Tolerance) -> Self {
        Self {
            tolerance,
            ..Self::default()
        }
    }

    /// A kernel whose meshes are welded by `engine`. Plonk picks it once at start.
    pub fn with_engine(engine: Engine) -> Self {
        Self {
            engine,
            ..Self::default()
        }
    }

    pub fn engine(&self) -> Engine {
        self.engine
    }

    pub fn evaluate(&self, body: &Body) -> Rc<Result<Evaluated, String>> {
        let key = recipe(body);
        let now = self.frame.get();
        if let Some(hit) = self.cache.borrow_mut().get_mut(&key) {
            hit.used = now;
            return hit.shape.clone();
        }
        let shape = Rc::new(self.build(body));
        let cached = Cached {
            shape: shape.clone(),
            used: now,
        };
        self.cache.borrow_mut().insert(key, cached);
        shape
    }

    /// Move an evaluated solid without repeating its cuts, fillets or meshing.
    /// The returned recipe and its exact solid remain available for editing and export.
    pub fn translated(&self, body: &Body, shift: Point) -> Result<Body, String> {
        let translation = CheckedTranslation::new(shift)?;
        let moved = translation.body(body)?;
        let key = recipe(&moved);
        if self.cache.borrow().contains_key(&key) {
            return Ok(moved);
        }
        let source = self.evaluate(body);
        let source = source.as_ref().as_ref().map_err(Clone::clone)?;
        let mut facts = source.facts.clone();
        (facts.lower, facts.upper) = translation.bounds(facts.lower, facts.upper)?;
        for cylinder in &mut facts.cylinders {
            [cylinder.x, cylinder.y, cylinder.z] = translation.point([cylinder.x, cylinder.y, cylinder.z])?;
        }
        let mut mesh = source.mesh.clone();
        let mut points = (*mesh.mesh).clone();
        for point in &mut points.vertices {
            *point = translation.point(*point)?;
        }
        mesh.mesh = Rc::new(points);
        for plane in mesh.planes.iter_mut().flatten() {
            plane.origin = translation.point(plane.origin)?;
        }
        let mut edges = source.edges.clone();
        for edge in &mut edges {
            for point in &mut edge.points {
                *point = translation.point(*point)?;
            }
        }
        let solid = source.solid()?.placed(&translation.motion.placement())?;
        let shape = Evaluated { solid: Some(solid), facts, mesh, edges };
        self.cache.borrow_mut().insert(key, Cached {
            shape: Rc::new(Ok(shape)), used: self.frame.get(),
        });
        Ok(moved)
    }

    /// Call once per drawn frame. Dragging a face or a fillet size builds a new
    /// solid at every mouse position; without this they would pile up forever.
    /// Shapes on screen are asked for every frame, so they always stay; anything
    /// unused for 120 frames goes once more than 64 shapes are kept.
    pub fn forget_unused(&self) {
        const KEEP: usize = 64;
        const FRAMES: u64 = 120;
        let now = self.frame.get() + 1;
        self.frame.set(now);
        let mut cache = self.cache.borrow_mut();
        if cache.len() > KEEP {
            cache.retain(|_, c| now - c.used <= FRAMES);
        }
    }

    /// How many shapes are cached (for tests).
    pub fn cached_shapes(&self) -> usize {
        self.cache.borrow().len()
    }

    /// Read a STEP file as one imported body per solid, each with its bounding box.
    pub fn import_step(&self, path: &std::path::Path) -> Result<Vec<Body>, String> {
        let solids = bridge::step_solids(&path.to_string_lossy()).map_err(|e| e.to_string())?;
        solids
            .into_iter()
            .map(|solid| checked_step_body(solid.text, solid.lower, solid.upper))
            .collect()
    }

    /// Write every given body to one STEP file in millimetres, for other CAD apps.
    pub fn write_step<'a>(
        &self,
        bodies: impl IntoIterator<Item = &'a Body>,
        path: &std::path::Path,
    ) -> Result<usize, String> {
        let mut compound = bridge::new_compound();
        let mut count = 0;
        for body in bodies {
            let evaluated = self.evaluate(body);
            let evaluated = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
            bridge::compound_add(compound.pin_mut(), &evaluated.solid()?.0)
                .map_err(|e| e.to_string())?;
            count += 1;
        }
        if count == 0 {
            return Err("Nothing to export: no visible bodies".into());
        }
        bridge::write_step(&compound, &path.to_string_lossy()).map_err(|e| e.to_string())?;
        Ok(count)
    }

    /// Number of Boolean operations run so far. Cache hits do not count.
    pub fn booleans(&self) -> usize {
        self.booleans.get()
    }

    /// Number of fillet operations run so far, including radius searches.
    pub fn fillets(&self) -> usize {
        self.fillets.get()
    }

    /// Mesh chord tolerances used for display, OBJ and STL.
    pub fn tolerance(&self) -> Tolerance {
        self.tolerance
    }

    /// After a fillet fails, find roughly the largest radius below `failed` that
    /// works on the same edge of `base`, to within 1%. `None` if none was found.
    pub fn largest_fillet(
        &self,
        base: &Body,
        start: Point,
        end: Point,
        failed: f64,
    ) -> Option<f64> {
        let evaluated = self.evaluate(base);
        let solid = evaluated.as_ref().as_ref().ok()?.solid().ok()?;
        let works = |radius: f64| {
            self.fillets.set(self.fillets.get() + 1);
            solid
                .fillet(start, end, radius)
                .and_then(|s| s.facts())
                .is_ok_and(|f| f.valid && f.solids == 1)
        };
        let (mut low, mut high) = (0., failed);
        for _ in 0..16 {
            let mid = 0.5 * (low + high);
            if works(mid) {
                low = mid;
            } else {
                high = mid;
            }
            if high - low <= 0.01 * high {
                break;
            }
        }
        (low > 0.).then_some(low)
    }

    /// The largest fillet (or, with `bevel`, chamfer) size that the kernel builds on
    /// all `edges` of `base` together, found by bisection to 1e-7 mm below `upper`.
    /// Each try is a full evaluation with the same checks as applying it. `None`
    /// when not even a tiny size works.
    pub fn largest_round(
        &self,
        base: &Body,
        edges: &[[Point; 3]],
        bevel: bool,
        upper: f64,
    ) -> Option<f64> {
        let works = |size: f64| {
            base.drawn()
                .with_feature(Feature::Round {
                    edges: edges.to_vec(),
                    size,
                    bevel,
                })
                .is_ok_and(|body| self.evaluate(&body).is_ok())
        };
        if !upper.is_finite() || upper <= 0. {
            return None;
        }
        if works(upper) {
            return Some(upper);
        }
        let (mut low, mut high) = (0., upper);
        while high - low > 1e-7 {
            let mid = 0.5 * (low + high);
            if works(mid) {
                low = mid;
            } else {
                high = mid;
            }
        }
        (low > 0. && works(low)).then_some(low)
    }

    /// After a fillet or chamfer of `failed` mm fails, a size below it that the kernel
    /// builds on all `edges` of `base` together: at most 8 tries, to 0.1 mm. `None`
    /// when no size of 0.1 mm or more works.
    pub fn suggest_round(
        &self,
        base: &Body,
        edges: &[[Point; 3]],
        bevel: bool,
        failed: f64,
    ) -> Option<f64> {
        search_largest(failed, 0.1, 8, |size| {
            base.drawn()
                .with_feature(Feature::Round {
                    edges: edges.to_vec(),
                    size,
                    bevel,
                })
                .is_ok_and(|body| self.evaluate(&body).is_ok())
        })
    }

    /// Width (mm) of the narrowest flat face left beside the given straight edges of
    /// `base` after `rounded` was made from it: for each flat face of `base` that an
    /// edge lies on, the extent across the edge of the same plane's faces in
    /// `rounded`, measured from its triangles; 0 when the face is gone. `None` when
    /// the edges lie on no flat face or a body can't be built.
    pub fn flat_strip(&self, base: &Body, rounded: &Body, edges: &[[Point; 3]]) -> Option<f64> {
        let before = self.evaluate(base);
        let before = before.as_ref().as_ref().ok()?;
        let after = self.evaluate(rounded);
        let after = after.as_ref().as_ref().ok()?;
        let dot = |a: Point, b: Point| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let sub = |a: Point, b: Point| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let mut narrowest: Option<f64> = None;
        for &[a, b, _] in edges {
            let along = sub(b, a);
            let length = dot(along, along).sqrt();
            if length < 1e-9 {
                continue;
            }
            for plane in before.mesh.planes.iter().flatten() {
                let on = |p: Point| dot(plane.normal, sub(p, plane.origin)).abs() < 1e-6;
                if !on(a) || !on(b) {
                    continue;
                }
                let n = plane.normal;
                let across = [
                    n[1] * along[2] - n[2] * along[1],
                    n[2] * along[0] - n[0] * along[2],
                    n[0] * along[1] - n[1] * along[0],
                ]
                .map(|v| v / length);
                let mesh = &after.mesh.mesh;
                let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
                for (face, other) in after.mesh.planes.iter().enumerate() {
                    let Some(other) = other else { continue };
                    let same = dot(other.normal, n) > 1. - 1e-9
                        && dot(n, sub(other.origin, plane.origin)).abs() < 1e-6;
                    if !same {
                        continue;
                    }
                    for (t, f) in mesh.triangles.iter().zip(&mesh.triangle_faces) {
                        if f.0 == face {
                            for &i in t {
                                let w = dot(mesh.vertices[i], across);
                                lo = lo.min(w);
                                hi = hi.max(w);
                            }
                        }
                    }
                }
                let width = if lo.is_finite() { hi - lo } else { 0. };
                narrowest = Some(narrowest.map_or(width, |w: f64| w.min(width)));
            }
        }
        narrowest
    }

    fn build(&self, body: &Body) -> Result<Evaluated, String> {
        if let Body::ImportedMesh { facets, placement, .. } = body {
            let motion = cad_model::Motion::from_placement(*placement);
            let reflected = motion.reflects();
            let vertices = facets.points().iter().map(|&p| motion.point(p)).collect();
            let triangles: Vec<_> = facets.triangles().iter().map(|&[a, b, c]| {
                if reflected { [a, c, b] } else { [a, b, c] }
            }).collect();
            let count = triangles.len();
            let (lower, upper) = body.bounds();
            let closed = facets.unmatched_edges == 0 && facets.overused_edges == 0;
            return Ok(Evaluated {
                solid: None,
                facts: ShapeFacts {
                    version: "STL".into(), valid: facets.printable(),
                    solids: 0, shells: 0, closed_shells: 0,
                    faces: 1, planar_faces: 0, cylindrical_faces: 0, other_faces: 1,
                    line_edges: 0, circle_edges: 0, other_edges: 0, seam_edges: 0,
                    volume: if closed && facets.oriented { facets.volume } else { 0. },
                    volume_centroid: [0.; 3],
                    lower, upper, cylinders: Vec::new(),
                },
                mesh: TriMesh {
                    mesh: Rc::new(Mesh { faces: vec![Surface::Other], triangle_faces: vec![FaceId(0); count], vertices, triangles }),
                    planes: vec![None], manifold: closed && facets.oriented,
                    unmatched_edges: facets.unmatched_edges, overused_edges: facets.overused_edges, collapsed_edges: 0, seam_surface: None,
                },
                edges: Vec::new(),
            });
        }
        // Reuse the cached solid of everything before the last feature, so each
        // committed or previewed step runs exactly one new OCCT operation.
        let solid = if let (Some(feature), Some(prefix)) =
            (body.features().last(), body.without_last_feature())
        {
            let earlier = self.evaluate(&prefix);
            let earlier = earlier.as_ref().as_ref().map_err(Clone::clone)?;
            self.apply(earlier.solid()?, earlier.facts.volume, body, feature)?
        } else {
            let stock = if let Body::Imported {
                step, placement, ..
            } = body
            {
                let solid = Solid::from_step_text(step)?;
                if *placement == cad_model::IDENTITY_PLACEMENT {
                    solid
                } else {
                    solid.placed(placement)?
                }
            } else if let Some(recipe) = body.profile_solid() {
                Solid::profile_solid(recipe)?
            } else if let Some((profile, distance)) = body.profile() {
                Solid::profile_prism(profile, profile.normal.map(|v| v * distance))?
            } else if let Some(([x, y, z], height)) = body.extrusion() {
                let [width, depth, _] = body.size();
                Solid::wrap(bridge::extrude_rectangle(x, y, z, width, depth, height))?
            } else {
                Solid::cuboid(body.origin(), body.size())?
            };
            if let Some(cutter) = body.cutter() {
                let (base, radius, length) = cutter.parameters();
                let tool = Solid::z_cylinder(base, radius, length)?;
                self.booleans.set(self.booleans.get() + 1);
                stock.cut(&tool)?
            } else {
                stock
            }
        };
        let facts = solid.facts()?;
        if !facts.valid || facts.solids != 1 {
            return Err(format!(
                "evaluation gave {} solid(s), valid={}; expected one valid solid",
                facts.solids, facts.valid
            ));
        }
        let mesh = solid.tessellate_with(self.tolerance, self.engine)?;
        let edges = solid.edges()?;
        Ok(Evaluated {
            solid: Some(solid),
            facts,
            mesh,
            edges,
        })
    }
}

impl OcctKernel {
    fn apply(
        &self,
        solid: &Solid,
        volume: f64,
        body: &Body,
        feature: &Feature,
    ) -> Result<Solid, String> {
        let step = body.features().len();
        match feature.clone() {
            Feature::Extrude { profile, distance } => {
                let tool = Solid::profile_prism(&profile, profile.normal.map(|v| v * distance))
                    .map_err(|e| format!("Extrude (step {step}) failed: {e}"))?;
                self.booleans.set(self.booleans.get() + 1);
                let (result, grows) = if distance > 0. {
                    (solid.fuse(&tool), true)
                } else {
                    (solid.cut(&tool), false)
                };
                let result = result.map_err(|e| format!("Extrude (step {step}) failed: {e}"))?;
                let after = result.facts()?;
                // A boss away from the body fuses into a second, separate solid.
                if after.solids != 1
                    || (grows && after.volume <= volume + 1e-9)
                    || (!grows && after.volume >= volume - 1e-9)
                {
                    return Err(format!(
                        "Extrude (step {step}) does not touch the body. Sketch on one of its faces."
                    ));
                }
                Ok(result)
            }
            Feature::Thread(thread) => {
                self.booleans.set(self.booleans.get() + 1);
                let result = solid.threaded(thread)?;
                if result.facts()?.volume >= solid.facts()?.volume - 1e-8 {
                    return Err(format!("Thread (step {step}) did not cut the body"));
                }
                Ok(result)
            }
            Feature::Hole {
                centre,
                direction,
                diameter,
            } => {
                let (low, high) = body.bounds();
                // Longer than any line through the body, so every hole is through-all.
                let reach = (0..3)
                    .map(|i| (high[i] - low[i]).powi(2))
                    .sum::<f64>()
                    .sqrt()
                    + 1.;
                let base = [0, 1, 2].map(|i| centre[i] - direction[i] * reach);
                let tool = Solid::axis_cylinder(base, direction, diameter / 2., 2. * reach)?;
                self.booleans.set(self.booleans.get() + 1);
                let cut = solid
                    .cut(&tool)
                    .map_err(|e| format!("Hole (step {step}) failed: {e}"))?;
                if cut.facts()?.volume >= volume - 1e-9 {
                    return Err(format!(
                        "Hole (step {step}) misses the body. Place its centre on a face of the part."
                    ));
                }
                Ok(cut)
            }
            Feature::Chamfer {
                start,
                end,
                distance,
            } => {
                self.fillets.set(self.fillets.get() + 1);
                let bevelled = solid
                    .chamfer(start, end, distance)
                    .map_err(|e| format!("Chamfer {distance} mm (step {step}) failed: {e}"))?;
                let facts = bevelled.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "Chamfer {distance} mm (step {step}) gave an invalid solid. Try a smaller distance."
                    ));
                }
                Ok(bevelled)
            }
            Feature::Shell {
                point,
                normal,
                thickness,
            } => {
                let hollow = solid
                    .shell(point, normal, thickness)
                    .map_err(|e| format!("Shell {thickness} mm (step {step}) failed: {e}"))?;
                let facts = hollow.facts()?;
                if !facts.valid || facts.solids != 1 || facts.volume >= volume - 1e-9 {
                    return Err(format!(
                        "Shell {thickness} mm (step {step}) didn't work. Walls may be too thick for this body."
                    ));
                }
                Ok(hollow)
            }
            Feature::Push {
                point,
                normal,
                distance,
            } => {
                self.booleans.set(self.booleans.get() + 1);
                let pushed = solid
                    .push(point, normal, distance)
                    .map_err(|e| format!("Push {distance} mm (step {step}) failed: {e}"))?;
                let facts = pushed.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "Pushing {distance} mm (step {step}) would split or empty the body. Try a smaller distance."
                    ));
                }
                Ok(pushed)
            }
            Feature::Draft {
                point,
                normal,
                direction,
                neutral,
                angle,
            } => {
                let drafted = solid
                    .draft(point, normal, direction, neutral, angle)
                    .map_err(|e| format!("Draft {angle}° (step {step}) failed: {e}"))?;
                let facts = drafted.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "Draft {angle}° (step {step}) gave an invalid solid. Try a smaller angle or another face."
                    ));
                }
                Ok(drafted)
            }
            Feature::RemoveFace { point } => {
                let healed = solid
                    .remove_face(point)
                    .map_err(|e| format!("Delete face (step {step}) failed: {e}"))?;
                let facts = healed.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "Delete face (step {step}) left an invalid solid; the faces around it can't close the gap."
                    ));
                }
                Ok(healed)
            }
            Feature::OffsetFace { point, distance } => {
                let moved = solid
                    .offset_face(point, distance)
                    .map_err(|e| format!("Offset face {distance} mm (step {step}) failed: {e}"))?;
                let facts = moved.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "Offset face {distance} mm (step {step}) gave an invalid solid. Try a smaller distance."
                    ));
                }
                Ok(moved)
            }
            Feature::Round { edges, size, bevel } => {
                self.fillets.set(self.fillets.get() + 1);
                let what = if bevel { "Chamfer" } else { "Fillet" };
                let rounded = solid.round(&edges, size, bevel).map_err(|e| {
                    format!(
                        "{what} {size} mm on {} edges (step {step}) failed: {e}",
                        edges.len()
                    )
                })?;
                let facts = rounded.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "{what} {size} mm (step {step}) gave an invalid solid. Try a smaller size."
                    ));
                }
                Ok(rounded)
            }
            Feature::Boolean { op, body: other } => {
                let built = self.evaluate(&other);
                let built = built
                    .as_ref()
                    .as_ref()
                    .map_err(|e| format!("The other body can't be built: {e}"))?;
                self.booleans.set(self.booleans.get() + 1);
                let result = match op {
                    BooleanOp::Union => solid.fuse(built.solid()?),
                    BooleanOp::Subtract => solid.cut(built.solid()?),
                    BooleanOp::Intersect => solid.common(built.solid()?),
                }
                .and_then(|s| s.unified())
                .map_err(|e| format!("{} (step {step}) failed: {e}", op.label()))?;
                let after = result.facts()?;
                let problem = match op {
                    BooleanOp::Union if after.solids != 1 => {
                        Some("The bodies don't touch, so they can't be joined. Move one into the other first.")
                    }
                    BooleanOp::Subtract if after.solids == 0 || after.volume <= 1e-9 => {
                        Some("Nothing would be left: the second body covers the first.")
                    }
                    BooleanOp::Subtract if after.volume >= volume - 1e-9 => {
                        Some("The bodies don't overlap, so nothing is cut away.")
                    }
                    BooleanOp::Intersect if after.solids == 0 || after.volume <= 1e-9 => {
                        Some("The bodies don't overlap, so nothing would be left.")
                    }
                    _ if after.solids != 1 => {
                        Some("The result splits into separate pieces, which one body can't hold.")
                    }
                    _ => None,
                };
                if let Some(problem) = problem {
                    return Err(problem.to_string());
                }
                Ok(result)
            }
            Feature::Fillet { start, end, radius } => {
                self.fillets.set(self.fillets.get() + 1);
                let rounded = solid
                    .fillet(start, end, radius)
                    .map_err(|e| format!("Fillet {radius} mm (step {step}) failed: {e}"))?;
                let facts = rounded.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "Fillet {radius} mm (step {step}) gave an invalid solid. Try a smaller radius."
                    ));
                }
                Ok(rounded)
            }
        }
    }
}

impl Tessellator for OcctKernel {
    /// Bodies use the cached OCCT mesh. If OCCT fails, the analytic mesh is
    /// shown instead and the error stays available through [`OcctKernel::evaluate`].
    fn tessellate(&self, body: &Body) -> Mesh {
        match self.evaluate(body).as_ref() {
            Ok(evaluated) => (*evaluated.mesh.mesh).clone(),
            Err(error) => {
                eprintln!("Open CASCADE evaluation failed, showing analytic mesh: {error}");
                BoxKernel.tessellate(body)
            }
        }
    }

    /// The cached mesh itself: no copy, and the same pointer every frame.
    fn shared_mesh(&self, body: &Body) -> Rc<Mesh> {
        match self.evaluate(body).as_ref() {
            Ok(evaluated) => evaluated.mesh.mesh.clone(),
            Err(_) => Rc::new(self.tessellate(body)),
        }
    }
}

impl cad_plop::Plop for OcctKernel {
    /// The cached mesh, or the cached error, unchanged.
    fn mesh(&self, body: &Body) -> Result<Rc<Mesh>, String> {
        match self.evaluate(body).as_ref() {
            Ok(evaluated) => Ok(evaluated.mesh.mesh.clone()),
            Err(error) => Err(error.clone()),
        }
    }

    /// The cached build's facts, copied field for field, or the cached error.
    fn facts(&self, body: &Body) -> Result<cad_plop::Facts, String> {
        match self.evaluate(body).as_ref() {
            Ok(evaluated) => {
                let f = &evaluated.facts;
                Ok(cad_plop::Facts {
                    valid: f.valid,
                    solids: f.solids,
                    shells: f.shells,
                    closed_shells: f.closed_shells,
                    faces: f.faces,
                    planar_faces: f.planar_faces,
                    cylindrical_faces: f.cylindrical_faces,
                    other_faces: f.other_faces,
                    line_edges: f.line_edges,
                    circle_edges: f.circle_edges,
                    other_edges: f.other_edges,
                    seam_edges: f.seam_edges,
                    volume: f.volume,
                    volume_centroid: f.volume_centroid,
                    lower: f.lower,
                    upper: f.upper,
                    cylinders: f
                        .cylinders
                        .iter()
                        .map(|c| cad_plop::CylinderFace {
                            x: c.x,
                            y: c.y,
                            z: c.z,
                            dx: c.dx,
                            dy: c.dy,
                            dz: c.dz,
                            radius: c.radius,
                        })
                        .collect(),
                    manifold: evaluated.mesh.manifold,
                    version: f.version.clone(),
                })
            }
            Err(error) => Err(error.clone()),
        }
    }

    /// The cached build's edges, converted one for one, or the cached error.
    fn edges(&self, body: &Body) -> Result<Vec<cad_plop::Edge>, String> {
        match self.evaluate(body).as_ref() {
            Ok(evaluated) => Ok(evaluated
                .edges
                .iter()
                .map(|e| cad_plop::Edge {
                    kind: match e.kind {
                        EdgeKind::Line => cad_plop::EdgeKind::Line,
                        EdgeKind::Circle => cad_plop::EdgeKind::Circle,
                        EdgeKind::Other => cad_plop::EdgeKind::Other,
                    },
                    points: e.points.clone(),
                })
                .collect()),
            Err(error) => Err(error.clone()),
        }
    }
}

/// Binary search for the largest size below `failed` that `works`, assuming small
/// sizes work and large ones fail. At most `tries` calls to `works`; the answer is a
/// size that was tried and worked, rounded down to a multiple of `step`. `None` when
/// nothing of at least `step` was found.
pub fn search_largest(
    failed: f64,
    step: f64,
    tries: usize,
    mut works: impl FnMut(f64) -> bool,
) -> Option<f64> {
    if !failed.is_finite() || failed <= step {
        return None;
    }
    let (mut low, mut high) = (0., failed);
    for _ in 0..tries {
        if high - low <= step {
            break;
        }
        let mid = 0.5 * (low + high);
        if works(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    let rounded = (low / step + 1e-9).floor() * step;
    (rounded >= step - 1e-9).then(|| (rounded / step).round() * step)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Cylinder;

    #[test]
    fn exact_seam_analysis_does_not_accept_weld_loss_open_or_inward_surfaces() {
        let (o,x,y,z) = ([0.;3],[1.,0.,0.],[0.,1.,0.],[0.,0.,1.]);
        let tetra = [[o,y,x],[o,x,z],[o,z,y],[x,y,z]];
        for engine in [Engine::Occt, Engine::Plop] {
            let check = |triangles: Vec<[Point;3]>| {
                let raw: Vec<_> = triangles.into_iter().flatten().flatten().collect();
                let welded = weld_with(&raw, engine).unwrap();
                let result = export_equivalent_seams(&raw, &welded);
                (welded, result)
            };
            let (raw, verified) = check(tetra.into_iter().chain([[o,x,o]]).collect());
            assert!(!raw.manifold && raw.collapsed_edges > 0);
            assert_eq!(verified.unwrap().as_slice(), &raw.triangles[..4]);
            for extra in [[o,x,[0.,1e-10,0.]], [o,o,[2.,2.,2.]]] {
                assert!(check(tetra.into_iter().chain([extra]).collect()).1.is_none());
            }
            assert!(check(tetra[..3].iter().copied().chain([[o,x,o]]).collect()).1.is_none());
            assert!(check(tetra.into_iter().map(|t| [t[0],t[2],t[1]]).chain([[o,x,o]]).collect()).1.is_none());
            let inward = tetra.into_iter().map(|t| [t[0],t[2],t[1]].map(|p| p.map(|v| 3. + v*0.5)));
            assert!(check(tetra.into_iter().chain(inward).chain([[o,x,o]]).collect()).1.is_none());
        }
    }
    use std::f64::consts::PI;

    const EXPECTED: f64 = 1600.0 - 32.0 * PI;

    fn drilled(x: f64, y: f64) -> Body {
        Body::new([0.; 3], [20., 10., 8.])
            .unwrap()
            .subtract(Cylinder::new([x, y, -1.], 2., 10.).unwrap())
            .unwrap()
    }

    fn assert_balance_point(kernel: &OcctKernel, body: &Body, expected: Point) {
        let evaluated = kernel.evaluate(body);
        let actual = evaluated.as_ref().as_ref().unwrap().balance_point().unwrap();
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
        }
    }

    #[test]
    fn block_balances_at_its_centre() {
        let block = Body::new([-3., 7., 2.], [20., 10., 8.]).unwrap();
        assert_balance_point(&OcctKernel::default(), &block, [7., 12., 6.]);
    }

    #[test]
    fn off_centre_through_hole_shifts_balance_away_from_the_hole() {
        let hole_volume = 32. * PI;
        let expected = [
            10. + 4. * hole_volume / EXPECTED,
            5. + hole_volume / EXPECTED,
            4.,
        ];
        assert_balance_point(&OcctKernel::default(), &drilled(6., 4.), expected);
    }

    #[test]
    fn translating_a_body_translates_its_balance_point() {
        let kernel = OcctKernel::default();
        let body = drilled(6., 4.);
        let evaluated = kernel.evaluate(&body);
        let [x, y, z] = evaluated.as_ref().as_ref().unwrap().balance_point().unwrap();
        let moved = body
            .moved(&cad_model::Motion::translation([30., -5., 2.]))
            .unwrap();
        assert_balance_point(&kernel, &moved, [x + 30., y - 5., z + 2.]);
    }

    fn signed_volume(mesh: &Mesh) -> f64 {
        mesh.triangles
            .iter()
            .map(|&[i, j, k]| {
                let [a, b, c] = [i, j, k].map(|n| mesh.vertices[n]);
                (a[0] * (b[1] * c[2] - b[2] * c[1])
                    + a[1] * (b[2] * c[0] - b[0] * c[2])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]))
                    / 6.
            })
            .sum()
    }

    /// Height (mm) of the flat front face (y = 0, facing -Y) left on a body, measured
    /// from its triangles; 0 when the face is gone.
    fn front_strip(e: &Evaluated) -> f64 {
        let mesh = &e.mesh.mesh;
        let mut height: f64 = 0.;
        for (face, plane) in e.mesh.planes.iter().enumerate() {
            let Some(plane) = plane else { continue };
            if plane.normal[1] > -1. + 1e-9 || plane.origin[1].abs() > 1e-6 {
                continue;
            }
            let zs: Vec<f64> = mesh
                .triangles
                .iter()
                .zip(&mesh.triangle_faces)
                .filter(|(_, f)| f.0 == face)
                .flat_map(|(t, _)| t.map(|i| mesh.vertices[i][2]))
                .collect();
            let (lo, hi) = zs
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), z| {
                    (l.min(*z), h.max(*z))
                });
            height = height.max(hi - lo);
        }
        height
    }

    #[test]
    fn search_finds_the_edge_of_a_fake_limit() {
        let mut calls = 0;
        let r = search_largest(20., 0.1, 8, |x| {
            calls += 1;
            x <= 2.47
        })
        .unwrap();
        assert!(calls <= 8, "{calls}");
        assert!(r <= 2.47 && 2.47 - r < 0.2, "{r}");
        assert_eq!(search_largest(20., 0.1, 8, |_| false), None);
        assert_eq!(search_largest(0.05, 0.1, 8, |_| true), None);
        assert!(search_largest(20., 0.1, 8, |_| true).unwrap() < 20.);
    }

    #[test]
    fn oversize_cube_fillet_gets_a_working_suggestion() {
        let kernel = OcctKernel::default();
        let cube = Body::extrude_rectangle([0.; 3], 10., 10., 10.).unwrap();
        let edge = [[0., 0., 10.], [10., 0., 10.], [5., 0., 10.]];
        for bevel in [false, true] {
            let too_big = cube
                .with_feature(Feature::Round { edges: vec![edge], size: 20., bevel })
                .unwrap();
            assert!(kernel.evaluate(&too_big).is_err());
            let before = kernel.fillets();
            let r = kernel.suggest_round(&cube, &[edge], bevel, 20.).unwrap();
            assert!(r > 0. && r < 10., "{r}");
            let ok = cube
                .with_feature(Feature::Round { edges: vec![edge], size: r, bevel })
                .unwrap();
            assert!(kernel.evaluate(&ok).is_ok());
            let _ = before;
        }
    }

    #[test]
    fn largest_verified_rounds_meet_flush_to_a_micron() {
        let kernel = OcctKernel::default();
        let block = Body::extrude_rectangle([0.; 3], 30., 20., 10.).unwrap();
        let top = [[0., 0., 10.], [30., 0., 10.], [15., 0., 10.]];
        let bottom = [[0., 0., 0.], [30., 0., 0.], [15., 0., 0.]];
        for bevel in [false, true] {
            // 5 mm on both rims would meet exactly; the kernel refuses that.
            let exact = block
                .with_feature(Feature::Round {
                    edges: vec![top, bottom],
                    size: 5.,
                    bevel,
                })
                .unwrap();
            assert!(kernel.evaluate(&exact).is_err());
            let max = kernel
                .largest_round(&block, &[top, bottom], bevel, 5.)
                .unwrap();
            assert!(max < 5. && 5. - max < 1e-4, "{max}");
            let rounded = block
                .with_feature(Feature::Round {
                    edges: vec![top, bottom],
                    size: max,
                    bevel,
                })
                .unwrap();
            let strip = kernel.flat_strip(&block, &rounded, &[top, bottom]).unwrap();
            // The front face is what's left between the rims: 10 - 2·max.
            assert!(
                (strip - (10. - 2. * max)).abs() < 1e-9 && strip < 2e-4,
                "{strip}"
            );
            println!(
                "bevel {bevel}: requested 5 mm, largest verified {max:.9} mm, strip {strip:.9} mm"
            );
            let old = kernel.flat_strip(&block, &block, &[top, bottom]).unwrap();
            assert!((old - 10.).abs() < 1e-9);
        }
    }

    /// SVG close-up of the body's cross-section at x = 15 where the front rims meet:
    /// height z 4.85..5.15 mm (1000 px/mm), depth y -0.02..0.06 mm (stretched,
    /// 5000 px/mm). The flat front face (normal -Y) is red, the fillets blue.
    fn section_svg(e: &Evaluated, title: &str) -> String {
        let mesh = &e.mesh.mesh;
        let x0 = 15.;
        let (y0, y1, z0, z1) = (-0.02, 0.06, 4.85, 5.15);
        let (left, top, w, h) = (90., 50., 400., 300.);
        let to = |y: f64, z: f64| {
            (
                left + (y - y0) / (y1 - y0) * w,
                top + (z1 - z) / (z1 - z0) * h,
            )
        };
        let mut out = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='560' height='420' font-family='sans-serif'>\n<rect width='100%' height='100%' fill='white'/>\n<defs><clipPath id='c'><rect x='{left}' y='{top}' width='{w}' height='{h}'/></clipPath></defs>\n"
        );
        for k in 0..=8 {
            let y = y0 + f64::from(k) * 0.01;
            let (sx, _) = to(y, z0);
            out += &format!(
                "<line x1='{sx}' y1='{top}' x2='{sx}' y2='{}' stroke='#ddd'/>\n",
                top + h
            );
            out += &format!(
                "<text x='{sx}' y='{}' font-size='10' text-anchor='middle'>{y:.2}</text>\n",
                top + h + 14.
            );
        }
        for k in 0..=6 {
            let z = z0 + f64::from(k) * 0.05;
            let (_, sz) = to(y0, z);
            out += &format!(
                "<line x1='{left}' y1='{sz}' x2='{}' y2='{sz}' stroke='#ddd'/>\n",
                left + w
            );
            out += &format!(
                "<text x='{}' y='{}' font-size='10' text-anchor='end'>{z:.2}</text>\n",
                left - 6.,
                sz + 3.
            );
        }
        out += "<g clip-path='url(#c)'>\n";
        for (t, face) in mesh.triangles.iter().zip(&mesh.triangle_faces) {
            let flat_front = e.mesh.planes[face.0]
                .is_some_and(|p| p.normal[1] < -1. + 1e-9 && p.origin[1].abs() < 1e-6);
            let p = t.map(|i| mesh.vertices[i]);
            let mut hits = Vec::new();
            for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
                if (a[0] - x0) * (b[0] - x0) < 0. {
                    let f = (x0 - a[0]) / (b[0] - a[0]);
                    hits.push((a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f));
                }
            }
            if let [(ya, za), (yb, zb)] = hits[..] {
                let ((sx1, sy1), (sx2, sy2)) = (to(ya, za), to(yb, zb));
                let (colour, width) = if flat_front {
                    ("#dc2626", 5)
                } else {
                    ("#1d4ed8", 2)
                };
                out += &format!(
                    "<line x1='{sx1:.2}' y1='{sy1:.2}' x2='{sx2:.2}' y2='{sy2:.2}' stroke='{colour}' stroke-width='{width}'/>\n"
                );
            }
        }
        out += "</g>\n";
        out += &format!(
            "<rect x='{left}' y='{top}' width='{w}' height='{h}' fill='none' stroke='#999'/>\n"
        );
        out += &format!("<text x='{left}' y='28' font-size='14'>{title}</text>\n");
        out += &format!("<text x='{}' y='{}' font-size='11' text-anchor='middle'>depth y (mm, stretched 5×)</text>\n", left + w / 2., top + h + 32.);
        out += &format!("<text x='16' y='{}' font-size='11' transform='rotate(-90 16 {})' text-anchor='middle'>height z (mm)</text>\n", top + h / 2., top + h / 2.);
        out += &format!("<text x='{left}' y='{}' font-size='11' fill='#555'>Section of the Open CASCADE solid at x = 15 mm. Red: flat front face. Blue: fillets.</text>\n</svg>\n", top + h + 52.);
        out
    }

    #[test]
    #[ignore = "writes close-ups: CLOSEUP_DIR=... cargo test -- --ignored closeups"]
    fn closeups() {
        let dir = std::env::var("CLOSEUP_DIR").unwrap();
        let kernel = OcctKernel::default();
        let block = Body::extrude_rectangle([0.; 3], 30., 20., 10.).unwrap();
        let top = [[0., 0., 10.], [30., 0., 10.], [15., 0., 10.]];
        let bottom = [[0., 0., 0.], [30., 0., 0.], [15., 0., 0.]];
        let max = kernel
            .largest_round(&block, &[top, bottom], false, 5.)
            .unwrap();
        for (name, size) in [("before-4.95", 4.95), ("after-max", max)] {
            let body = block
                .with_feature(Feature::Round {
                    edges: vec![top, bottom],
                    size,
                    bevel: false,
                })
                .unwrap();
            let e = kernel.evaluate(&body);
            let e = e.as_ref().as_ref().unwrap();
            let strip = kernel.flat_strip(&block, &body, &[top, bottom]).unwrap();
            let title = format!("Fillet {size:.9} mm on both rims: flat strip {strip:.9} mm");
            println!("{name}: {title}");
            std::fs::write(format!("{dir}/{name}.svg"), section_svg(e, &title)).unwrap();
        }
    }

    #[test]
    #[ignore = "investigation: run with --ignored --nocapture"]
    fn investigate_flush_rims() {
        let kernel = OcctKernel::default();
        let block = Body::extrude_rectangle([0.; 3], 30., 20., 10.).unwrap();
        let top = [[0., 0., 10.], [30., 0., 10.], [15., 0., 10.]];
        let bottom = [[0., 0., 0.], [30., 0., 0.], [15., 0., 0.]];
        let report = |label: &str, body: Result<Body, &str>| {
            let body = body.unwrap();
            match kernel.evaluate(&body).as_ref() {
                Ok(e) => println!(
                    "{label:<40} ok   strip {:>10.6} mm  faces {:>2}  volume {:.4}",
                    front_strip(e),
                    e.facts.faces,
                    e.facts.volume
                ),
                Err(err) => println!("{label:<40} FAIL {err}"),
            }
        };
        // The old hint: largest radius for the bottom rim after a 5 mm top fillet.
        let topped = block
            .with_feature(Feature::Fillet {
                start: top[0],
                end: top[1],
                radius: 5.,
            })
            .unwrap();
        let hint = kernel
            .largest_fillet(&topped, bottom[0], bottom[1], 5.)
            .unwrap();
        println!(
            "old hint: searched {hint:.6} mm, shown {} mm, strip left {:.4} mm",
            (hint * 100.).floor() / 100.,
            10. - 5. - (hint * 100.).floor() / 100.
        );
        for bevel in [false, true] {
            let kind = if bevel { "chamfer" } else { "fillet" };
            for size in [5.0, 4.99999, 4.9999, 4.999, 4.99, 4.95, 4.9] {
                let one = |edges: Vec<[Point; 3]>| Feature::Round { edges, size, bevel };
                let seq = block
                    .with_feature(one(vec![top]))
                    .and_then(|b| b.with_feature(one(vec![bottom])));
                report(&format!("{kind} {size} top then bottom"), seq);
                let both = block.with_feature(one(vec![top, bottom]));
                report(&format!("{kind} {size} both together"), both);
            }
        }
    }

    #[test]
    fn dragged_shapes_are_forgotten_but_shown_ones_stay() {
        let kernel = OcctKernel::default();
        let shown = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap();
        // A drag: 100 in-between heights, one per frame, the shown body every frame.
        for k in 0..100 {
            let dragged =
                Body::extrude_rectangle([40., 0., 0.], 20., 10., 1. + f64::from(k)).unwrap();
            kernel.evaluate(&shown);
            kernel.evaluate(&dragged);
            kernel.forget_unused();
        }
        assert_eq!(kernel.cached_shapes(), 101);
        for _ in 0..121 {
            kernel.evaluate(&shown);
            kernel.forget_unused();
        }
        // Old drag steps go until 64 shapes are left (recent ones stay for undo).
        assert_eq!(kernel.cached_shapes(), 64);
        for _ in 0..500 {
            kernel.evaluate(&shown);
            kernel.forget_unused();
        }
        assert_eq!(kernel.cached_shapes(), 64);
        assert!(kernel.evaluate(&shown).is_ok());
    }

    #[test]
    fn outlines_offset_with_round_corners() {
        use cad_model::{closed_loops, Curve};
        let corners = [[0., 0., 0.], [20., 0., 0.], [20., 10., 0.], [0., 10., 0.]];
        let lines: Vec<Curve> = (0..4)
            .map(|i| Curve::Line {
                a: corners[i],
                b: corners[(i + 1) % 4],
            })
            .collect();
        let rect = closed_loops(&lines).remove(0);
        let area = |b: &FaceBoundary| {
            let loops = b.exact_loops().unwrap();
            assert_eq!(loops.len(), 1);
            closed_loops(&loops[0])[0].area()
        };
        // Out by 2: 24 x 14 with four quarter-circle corners of radius 2.
        let grown = offset_outline(&rect, 2.).unwrap();
        let expected = 200. + 2. * 2. * (20. + 10.) + std::f64::consts::PI * 4.;
        assert!((area(&grown) - expected).abs() < 0.2, "{}", area(&grown));
        let arcs = grown.exact_loops().unwrap()[0]
            .iter()
            .filter(|c| matches!(c, Curve::Arc { .. }))
            .count();
        assert_eq!(arcs, 4);
        // In by 2: a sharp 16 x 6 rectangle.
        let shrunk = offset_outline(&rect, -2.).unwrap();
        assert!((area(&shrunk) - 96.).abs() < 1e-6, "{}", area(&shrunk));
        // In by more than half the width: nothing left.
        assert!(offset_outline(&rect, -6.).is_err());
        // A circle grows to a bigger circle.
        let circle = closed_loops(&[Curve::Circle {
            centre: [0.; 3],
            normal: [0., 0., 1.],
            radius: 5.,
        }])
        .remove(0);
        let big = offset_outline(&circle, 1.5).unwrap().exact_loops().unwrap();
        assert!(
            matches!(big[0][..], [Curve::Circle { radius, .. }] if (radius - 6.5).abs() < 1e-9)
        );
    }

    #[test]
    fn delete_and_offset_faces() {
        let kernel = OcctKernel::default();
        let volume = |body: &Body| {
            kernel
                .evaluate(body)
                .as_ref()
                .as_ref()
                .map(|e| (e.facts.volume, e.facts.faces))
                .map_err(Clone::clone)
        };
        let block = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap();
        // A 2 mm fillet on one vertical edge, then delete the fillet's face: back to a block.
        let rounded = block
            .with_feature(Feature::Fillet {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                radius: 2.,
            })
            .unwrap();
        let on_fillet = {
            let c = 2. - 2. * std::f64::consts::FRAC_1_SQRT_2;
            [20. - c, c, 4.]
        };
        let healed = rounded
            .with_feature(Feature::RemoveFace { point: on_fillet })
            .unwrap();
        let (v, faces) = volume(&healed).unwrap();
        assert!((v - 1600.).abs() < 1e-6 && faces == 6, "{v} {faces}");
        // A through-hole's wall deleted: the hole closes up.
        let drilled = block
            .with_feature(Feature::Hole {
                centre: [10., 5., 8.],
                direction: [0., 0., -1.],
                diameter: 4.,
            })
            .unwrap();
        let filled = drilled
            .with_feature(Feature::RemoveFace {
                point: [12., 5., 4.],
            })
            .unwrap();
        assert!((volume(&filled).unwrap().0 - 1600.).abs() < 1e-6);
        // Offset the top face up 3 mm: the sides stretch, 20 × 10 × 11.
        let taller = block
            .with_feature(Feature::OffsetFace {
                point: [10., 5., 8.],
                distance: 3.,
            })
            .unwrap();
        assert!((volume(&taller).unwrap().0 - 2200.).abs() < 1e-6);
        // On a drafted side the neighbours follow the slope, unlike a straight push.
        let drafted = block
            .with_feature(Feature::Draft {
                point: [10., 0., 4.],
                normal: [0., -1., 0.],
                direction: [0., 0., 1.],
                neutral: [0.; 3],
                angle: 10.,
            })
            .unwrap();
        let grown = drafted
            .with_feature(Feature::OffsetFace {
                point: [10., 5., 8.],
                distance: 2.,
            })
            .unwrap();
        let (before, after) = (volume(&drafted).unwrap().0, volume(&grown).unwrap().0);
        // The new 2 mm slab narrows with the drafted front face as it rises.
        let t = 10f64.to_radians().tan();
        let slab = 20. * 2. * (10. - 8. * t - t);
        assert!(
            (after - before - slab).abs() < 1e-6,
            "{} vs {slab}",
            after - before
        );
    }

    #[test]
    fn curved_fillets_splines_and_draft() {
        use cad_model::{spline_through, Curve, Profile};
        let kernel = OcctKernel::default();
        let volume = |body: &Body| {
            kernel
                .evaluate(body)
                .as_ref()
                .as_ref()
                .map(|e| e.facts.volume)
                .map_err(Clone::clone)
        };
        // A 10 mm tall disc of radius 5; round its top circular edge with r = 1.
        let disc = Body::extrude_profile(
            Profile {
                curves: vec![Curve::Circle {
                    centre: [0.; 3],
                    normal: [0., 0., 1.],
                    radius: 5.,
                }],
                normal: [0., 0., 1.],
            },
            10.,
        )
        .unwrap();
        let built = kernel.evaluate(&disc);
        let top = built
            .as_ref()
            .as_ref()
            .unwrap()
            .edges
            .iter()
            .find(|e| e.kind == EdgeKind::Circle && e.points[0][2] > 9.)
            .unwrap();
        let mid = top.points[top.points.len() / 2];
        let ends = [top.points[0], top.points[top.points.len() - 1], mid];
        let rounded = disc
            .with_feature(Feature::Round {
                edges: vec![ends],
                size: 1.,
                bevel: false,
            })
            .unwrap();
        // Pappus: corner area r²(1 - π/4) swept round at radius R - r(10 - 3π)/(12 - 3π).
        let pi = std::f64::consts::PI;
        let removed = 2. * pi * (5. - (10. - 3. * pi) / (12. - 3. * pi)) * (1. - pi / 4.);
        let v = volume(&rounded).unwrap();
        assert!((v - (250. * pi - removed)).abs() < 1e-4, "{v}");
        // A closed smooth spline through four points extrudes into a valid solid.
        let curves = spline_through(
            &[[0., 0., 0.], [10., 0., 0.], [10., 8., 0.], [0., 8., 0.]],
            true,
        );
        assert_eq!(curves.len(), 4);
        let blob = Body::extrude_profile(
            Profile {
                curves,
                normal: [0., 0., 1.],
            },
            3.,
        )
        .unwrap();
        let e = kernel.evaluate(&blob);
        let facts = &e.as_ref().as_ref().unwrap().facts;
        assert!(
            facts.valid && facts.volume > 3. * 60. && facts.volume < 3. * 130.,
            "{facts:?}"
        );
        // Draft the front face 5° about its bottom edge: a wedge of h²·tan5°/2 · width.
        let block = Body::extrude_rectangle([0.; 3], 20., 10., 10.).unwrap();
        let drafted = block
            .with_feature(Feature::Draft {
                point: [10., 0., 5.],
                normal: [0., -1., 0.],
                direction: [0., 0., 1.],
                neutral: [0., 0., 0.],
                angle: 5.,
            })
            .unwrap();
        let change = volume(&drafted).unwrap() - 2000.;
        let wedge = 0.5 * 100. * 5f64.to_radians().tan() * 20.;
        assert!((change.abs() - wedge).abs() < 1e-3, "{change} vs {wedge}");
    }

    #[test]
    fn push_faces_round_edges_mirror_and_import() {
        use cad_model::{Curve, Motion, Profile};
        let kernel = OcctKernel::default();
        let volume = |body: &Body| {
            kernel
                .evaluate(body)
                .as_ref()
                .as_ref()
                .map(|e| e.facts.volume)
                .map_err(Clone::clone)
        };
        let block = Body::extrude_rectangle([0.; 3], 30., 20., 12.).unwrap();
        let push = |body: &Body, point, normal, distance| {
            body.with_feature(Feature::Push {
                point,
                normal,
                distance,
            })
            .unwrap()
        };
        // Pull the top up 5 mm, then push the front face in 2 mm.
        let taller = push(&block, [15., 10., 12.], [0., 0., 1.], 5.);
        assert!((volume(&taller).unwrap() - 30. * 20. * 17.).abs() < 1e-6);
        let thinner = push(&taller, [15., 0., 6.], [0., -1., 0.], -2.);
        assert!((volume(&thinner).unwrap() - 30. * 18. * 17.).abs() < 1e-6);
        // Works on a hollowed body too: pull the cup's floor down 3 mm.
        let cup = block
            .with_feature(Feature::Shell {
                point: [15., 10., 12.],
                normal: [0., 0., 1.],
                thickness: 2.,
            })
            .unwrap();
        let deeper = push(&cup, [15., 10., 0.], [0., 0., -1.], 3.);
        let v = volume(&deeper).unwrap() - volume(&cup).unwrap();
        assert!((v - 30. * 20. * 3.).abs() < 1e-6, "{v}");
        // All four vertical edges rounded with r = 2 in one step.
        let corners = [[0., 0.], [30., 0.], [30., 20.], [0., 20.]];
        let edges: Vec<[Point; 3]> = corners
            .iter()
            .map(|&[x, y]| [[x, y, 0.], [x, y, 12.], [x, y, 6.]])
            .collect();
        let rounded = block
            .with_feature(Feature::Round {
                edges: edges.clone(),
                size: 2.,
                bevel: false,
            })
            .unwrap();
        let expected = 7200. - 4. * (4. - std::f64::consts::PI) * 12.;
        assert!((volume(&rounded).unwrap() - expected).abs() < 1e-6);
        let bevelled = block
            .with_feature(Feature::Round {
                edges,
                size: 2.,
                bevel: true,
            })
            .unwrap();
        assert!((volume(&bevelled).unwrap() - (7200. - 4. * 2. * 12.)).abs() < 1e-6);
        // A D-shaped profile (line and arc) mirrored across X = 0 keeps its volume
        // and lands on the other side.
        let d = Profile {
            curves: vec![
                Curve::Line {
                    a: [10., -5., 0.],
                    b: [10., 5., 0.],
                },
                Curve::Arc {
                    centre: [10., 0., 0.],
                    normal: [0., 0., 1.],
                    start: [10., 5., 0.],
                    end: [10., -5., 0.],
                },
            ],
            normal: [0., 0., 1.],
        };
        let part = Body::extrude_profile(d, 4.).unwrap();
        let mirrored = part.moved(&Motion::mirror(0, 0.)).unwrap();
        let (v1, v2) = (volume(&part).unwrap(), volume(&mirrored).unwrap());
        assert!((v1 - v2).abs() < 1e-6 && (v1 - 50. * std::f64::consts::PI).abs() < 1e-6);
        let (low, high) = mirrored.bounds();
        assert!(
            (low[0] + 10.).abs() < 1e-9 && (high[0] + 5.).abs() < 1e-9,
            "{low:?} {high:?}"
        );
        // Import: write two parts to STEP and read them back as two bodies.
        let dir = std::env::temp_dir().join(format!("cad-occt-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two.step");
        kernel.write_step([&cup, &part], &path).unwrap();
        let imported = kernel.import_step(&path).unwrap();
        assert_eq!(imported.len(), 2);
        let mut volumes: Vec<f64> = imported.iter().map(|b| volume(b).unwrap()).collect();
        volumes.sort_by(f64::total_cmp);
        let mut wanted = [volume(&part).unwrap(), volume(&cup).unwrap()];
        wanted.sort_by(f64::total_cmp);
        assert!((volumes[0] - wanted[0]).abs() < 1e-3 && (volumes[1] - wanted[1]).abs() < 1e-3);
        // An imported body moves, turns and takes holes like any other.
        let body = &imported[0];
        let moved = body
            .moved(&Motion::translation([100., 0., 0.]))
            .unwrap()
            .moved(&Motion::rotation(2, 90., [100., 0., 0.]))
            .unwrap();
        assert!((volume(&moved).unwrap() - volume(body).unwrap()).abs() < 1e-6);
        assert!(moved.bounds().0[0] > 50.);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn step_placements_reject_scale_and_invalid_numbers() {
        let solid = Solid::cuboid([0.; 3], [5.; 3]).unwrap();
        for placement in [
            [f64::NAN; 12],
            [2., 0., 0., 0., 2., 0., 0., 0., 2., 0., 0., 0.],
            [1., 1., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.],
            [0.; 12],
            [1., 0., 0., 0., 1., 0., 0., 0., 1., f64::INFINITY, 0., 0.],
        ] {
            assert!(solid.placed(&placement).is_err(), "{placement:?}");
        }
        for motion in [
            cad_model::Motion::rotation(2, 30., [1., 2., 3.]),
            cad_model::Motion::mirror(0, 4.),
        ] {
            assert!(solid.placed(&motion.placement()).is_ok());
        }
    }

    #[test]
    fn step_import_refuses_text_that_cannot_be_read_back() {
        let (lower, upper) = ([0.; 3], [1.; 3]);
        for text in ["not STEP", "ISO-10303-21;\nHEADER;\n"] {
            let error = checked_step_body(text.into(), lower, upper).unwrap_err();
            assert!(error.contains("can't be read back"), "{error}");
        }
        assert!(checked_step_body("not STEP".into(), lower, lower)
            .unwrap_err()
            .contains("invalid bounds"));
    }

    #[test]
    fn imported_cylinder_bounds_do_not_depend_on_display_tessellation() {
        let folder = std::env::temp_dir().join(format!(
            "cad-occt-curved-import-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("curved.step");
        let solid = Solid::z_cylinder([3.1, -1.7, 4.2], 9.73, 2.4).unwrap();
        let turned = solid
            .placed(&cad_model::Motion::rotation(2, 17., [3.1, -1.7, 4.2]).placement())
            .unwrap();
        bridge::write_step(&turned.0, &path.to_string_lossy()).unwrap();
        let coarse = OcctKernel::with_tolerance(Tolerance { linear: 1., angular: 1. });
        let coarse_import = coarse.import_step(&path).unwrap();
        let fine_import = OcctKernel::default().import_step(&path).unwrap();
        assert_eq!(coarse_import.len(), 1);
        assert_eq!(fine_import.len(), 1);
        let (low, high) = coarse_import[0].bounds();
        assert_eq!((low, high), fine_import[0].bounds());
        let expected = ([3.1 - 9.73, -1.7 - 9.73, 4.2], [3.1 + 9.73, -1.7 + 9.73, 6.6]);
        for i in 0..3 {
            assert!((low[i] - expected.0[i]).abs() < 1e-7, "{low:?}");
            assert!((high[i] - expected.1[i]).abs() < 1e-7, "{high:?}");
        }
        let exported_shape = coarse.evaluate(&coarse_import[0]);
        let volume = exported_shape.as_ref().as_ref().unwrap().facts.volume;
        assert!((volume - std::f64::consts::PI * 9.73_f64.powi(2) * 2.4).abs() < 1e-6);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn chamfer_shell_and_step_round_trip() {
        let kernel = OcctKernel::default();
        let block = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap();
        let volume = |body: &Body| {
            kernel
                .evaluate(body)
                .as_ref()
                .as_ref()
                .map(|e| e.facts.volume)
                .map_err(Clone::clone)
        };
        // A 2 mm chamfer on a vertical 8 mm edge removes a 2 x 2 / 2 triangle prism.
        let bevelled = block
            .with_feature(Feature::Chamfer {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                distance: 2.,
            })
            .unwrap();
        let v = volume(&bevelled).unwrap();
        assert!((v - (1600. - 16.)).abs() < 1e-6, "{v}");
        let too_big = block
            .with_feature(Feature::Chamfer {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                distance: 30.,
            })
            .unwrap();
        assert!(volume(&too_big).is_err());
        // Hollow from the top with 1 mm walls: the cavity is 18 x 8 x 7.
        let cup = block
            .with_feature(Feature::Shell {
                point: [10., 5., 8.],
                normal: [0., 0., 1.],
                thickness: 1.,
            })
            .unwrap();
        let v = volume(&cup).unwrap();
        assert!((v - (1600. - 18. * 8. * 7.)).abs() < 1e-6, "{v}");
        let solid_walls = block
            .with_feature(Feature::Shell {
                point: [10., 5., 8.],
                normal: [0., 0., 1.],
                thickness: 6.,
            })
            .unwrap();
        assert!(volume(&solid_walls).is_err());
        // STEP: write two bodies, read them back with the same total volume.
        let dir = std::env::temp_dir().join(format!("cad-occt-step-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("parts.step");
        let count = kernel.write_step([&cup, &bevelled], &path).unwrap();
        assert_eq!(count, 2);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("ISO-10303-21;"), "{}", &text[..40]);
        let back = Solid::read_step(&path).unwrap().facts().unwrap();
        let expected = volume(&cup).unwrap() + volume(&bevelled).unwrap();
        assert_eq!(back.solids, 2);
        assert!((back.volume - expected).abs() < 1e-3, "{back:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bodies_join_cut_and_intersect() {
        let kernel = OcctKernel::default();
        let a = Body::new([0.; 3], [20., 10., 8.]).unwrap().drawn();
        let b = Body::new([15., 2., 0.], [10., 6., 4.]).unwrap();
        let combine = |op, other: &Body| {
            a.with_feature(Feature::Boolean {
                op,
                body: Box::new(other.clone()),
            })
            .unwrap()
        };
        let volume = |body: &Body| {
            kernel
                .evaluate(body)
                .as_ref()
                .as_ref()
                .map(|e| e.facts.volume)
                .map_err(Clone::clone)
        };
        // 1600 + 240 with 120 in common.
        for (op, expected) in [
            (BooleanOp::Union, 1720.),
            (BooleanOp::Subtract, 1480.),
            (BooleanOp::Intersect, 120.),
        ] {
            let v = volume(&combine(op, &b)).unwrap();
            assert!((v - expected).abs() < 1e-6, "{op:?}: {v}");
        }
        let apart = Body::new([30., 0., 0.], [5., 5., 5.]).unwrap();
        for op in BooleanOp::ALL {
            let error = volume(&combine(op, &apart)).unwrap_err();
            assert!(error.contains("don't"), "{op:?}: {error}");
        }
        // A hole drilled after the union reaches through the joined part too.
        let joined = combine(BooleanOp::Union, &b)
            .with_feature(Feature::Hole {
                centre: [22., 5., 4.],
                direction: [0., 0., -1.],
                diameter: 2.,
            })
            .unwrap();
        let v = volume(&joined).unwrap();
        assert!(
            (v - (1720. - std::f64::consts::PI * 4.)).abs() < 1e-6,
            "{v}"
        );
        // Faces that met in one plane are merged: the block keeps its 6 faces, the
        // part sticking out of its side adds 4, and the shared bottom stays one face.
        let union = kernel.evaluate(&combine(BooleanOp::Union, &b));
        let facts = &union.as_ref().as_ref().unwrap().facts;
        assert_eq!(facts.faces, 10, "{facts:?}");
        // Moving the combined body moves both parts.
        let moved = joined
            .moved(&cad_model::Motion::rotation(2, 90., joined.centre()))
            .unwrap();
        assert!((volume(&moved).unwrap() - v).abs() < 1e-6);
    }

    #[test]
    fn cached_translation_must_not_claim_valid_geometry_when_world_extent_collapses() {
        let body = Body::new([0.; 3], [1.; 3]).unwrap();
        let offset = [1e16, 0., 0.];
        let recipe = body.moved(&cad_model::Motion::translation(offset)).unwrap();
        assert!(Body::new(recipe.origin(), recipe.size()).is_err(), "saved box cannot be reconstructed with a collapsed x extent");
        for engine in [Engine::Occt, Engine::Plop] {
            let warm = OcctKernel::with_engine(engine);
            let cold = OcctKernel::with_engine(engine);
            assert!(warm.evaluate(&body).as_ref().as_ref().unwrap().facts.valid);
            let rebuilt = cold.evaluate(&recipe);
            assert!(rebuilt.is_err(), "{engine:?} cold evaluator must reject collapsed box");
            let cached = warm.cached_shapes();
            assert!(warm.translated(&body, offset).is_err(), "{engine:?} invalid rigid cache placement");
            assert_eq!(warm.cached_shapes(), cached, "no translated result inserted");
            assert!(warm.translated(&body, [f64::INFINITY, 0., 0.]).is_err());
            assert_eq!(warm.cached_shapes(), cached);
            // A normal practical translation retains the source topology,
            // actual volume and ordinary reconstructed bounds.
            let shift = [10_000.125, -250.125, 1.125];
            let moved = warm.translated(&body, shift).unwrap();
            let placed = warm.evaluate(&moved);
            let placed = placed.as_ref().as_ref().unwrap();
            let original = warm.evaluate(&body);
            let original = original.as_ref().as_ref().unwrap();
            let rebuilt = cold.evaluate(&moved);
            let rebuilt = rebuilt.as_ref().as_ref().unwrap();
            assert!(placed.facts.valid && rebuilt.facts.valid);
            assert!((placed.facts.volume - rebuilt.facts.volume).abs() < 1e-6);
            assert_eq!(placed.mesh.mesh.triangles, original.mesh.mesh.triangles);
            for (old, new) in original.mesh.mesh.vertices.iter().zip(&placed.mesh.mesh.vertices) {
                assert_eq!(*new, std::array::from_fn(|i| old[i] + shift[i]));
            }
            // A broad solid still has representable overall extent at x=1e16,
            // but small curved features' mesh coordinates may be lost.
            let drilled = Body::new([0.; 3], [100., 100., 10.]).unwrap().drill_through([0.5, 0.5], 2.).unwrap();
            assert!(warm.evaluate(&drilled).as_ref().as_ref().unwrap().facts.valid);
            let cached = warm.cached_shapes();
            assert!(warm.translated(&drilled, offset).is_err());
            assert_eq!(warm.cached_shapes(), cached, "no distorted curved mesh result inserted");
        }
    }

    #[test]
    fn cached_translation_agrees_with_cold_meshing_at_weld_key_limit() {
        let body = Body::new([0.; 3], [1.; 3]).unwrap();
        // The 1mm extent is still representable in f64, but multiplying
        // world positions by the weld grid scale exceeds i64.
        for engine in [Engine::Occt, Engine::Plop] {
            let warm = OcctKernel::with_engine(engine);
            let cold = OcctKernel::with_engine(engine);
            assert!(warm.evaluate(&body).as_ref().as_ref().unwrap().facts.valid);
            for x in [1e12, -1e12] {
                let offset = [x, 0., 0.];
                let recipe = body.moved(&cad_model::Motion::translation(offset)).unwrap();
                assert!(Body::new(recipe.origin(), recipe.size()).is_ok());
                let rebuilt = cold.evaluate(&recipe);
                let rebuilt = rebuilt.as_ref().as_ref().unwrap();
                // The existing cold evaluator still has an out-of-range weld
                // limitation; do not let cached placement hide its result.
                assert!(rebuilt.facts.valid && !rebuilt.mesh.manifold);
                assert!(rebuilt.mesh.collapsed_edges > 0);
                let cached = warm.cached_shapes();
                assert!(warm.translated(&body, offset).is_err());
                assert_eq!(warm.cached_shapes(), cached);
                let fallback = warm.evaluate(&recipe);
                let fallback = fallback.as_ref().as_ref().unwrap();
                assert_eq!(fallback.mesh.manifold, rebuilt.mesh.manifold);
                assert_eq!(fallback.mesh.collapsed_edges, rebuilt.mesh.collapsed_edges);
                assert_eq!(fallback.mesh.mesh.vertices.len(), rebuilt.mesh.mesh.vertices.len());
            }
            // This large but in-domain integer translation does not impose an
            // arbitrary cap on otherwise representable, weldable coordinates.
            let offset = [1e9, 0., 0.];
            let recipe = warm.translated(&body, offset).unwrap();
            let placed = warm.evaluate(&recipe);
            let placed = placed.as_ref().as_ref().unwrap();
            let rebuilt = cold.evaluate(&recipe);
            let rebuilt = rebuilt.as_ref().as_ref().unwrap();
            assert!(placed.mesh.manifold && rebuilt.mesh.manifold);
            assert_eq!(placed.mesh.mesh.vertices.len(), rebuilt.mesh.mesh.vertices.len());
            assert_eq!(placed.mesh.mesh.triangles.len(), rebuilt.mesh.mesh.triangles.len());
        }
    }

    #[test]
    fn moved_and_turned_bodies_keep_their_volume() {
        use cad_model::{Feature, Motion};
        let kernel = OcctKernel::default();
        let volume = |body: &Body| {
            let e = kernel.evaluate(body);
            let f = &e.as_ref().as_ref().unwrap().facts;
            assert!(f.valid && f.solids == 1, "{f:?}");
            f.volume
        };
        let part = Body::extrude_rectangle([0.; 3], 20., 10., 8.)
            .unwrap()
            .with_feature(Feature::Hole {
                centre: [10., 5., 8.],
                direction: [0., 0., -1.],
                diameter: 4.,
            })
            .unwrap()
            .with_feature(Feature::Fillet {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                radius: 1.,
            })
            .unwrap();
        let expected = volume(&part);
        let motions = [
            Motion::translation([30., -5., 2.]),
            Motion::rotation(0, 90., part.centre()),
            Motion::rotation(1, -90., part.centre()),
            Motion::rotation(2, 30., part.centre()),
        ];
        for body in [part.clone(), drilled(6., 4.)] {
            let before = volume(&body);
            for m in &motions {
                let moved = body.moved(m).unwrap();
                let after = volume(&moved);
                assert!((after - before).abs() < 1e-6, "{m:?}: {before} -> {after}");
            }
        }
        // Turned twice by a quarter about Z it lies the same way, half a turn round.
        let half = part
            .moved(&Motion::rotation(2, 90., part.centre()))
            .unwrap();
        let half = half
            .moved(&Motion::rotation(2, 90., half.centre()))
            .unwrap();
        assert!((volume(&half) - expected).abs() < 1e-6);
        assert_eq!((half.origin(), half.size()), (part.origin(), part.size()));
    }

    fn assert_drilled(x: f64, y: f64) {
        let kernel = OcctKernel::default();
        let evaluated = kernel.evaluate(&drilled(x, y));
        let evaluated = evaluated.as_ref().as_ref().unwrap();
        let f = &evaluated.facts;
        println!("({x}, {y}): {f:?}");
        assert!(f.valid);
        assert_eq!((f.solids, f.shells, f.closed_shells), (1, 1, 1));
        assert_eq!(
            (f.faces, f.planar_faces, f.cylindrical_faces, f.other_faces),
            (7, 6, 1, 0)
        );
        assert_eq!(
            (f.line_edges, f.circle_edges, f.other_edges, f.seam_edges),
            (12, 2, 0, 1)
        );
        assert!((f.volume - EXPECTED).abs() <= 1e-6, "volume {}", f.volume);
        let c = f.cylinders[0];
        assert!((c.radius - 2.).abs() <= 1e-12);
        assert!(
            (c.x - x).abs() <= 1e-12 && (c.y - y).abs() <= 1e-12,
            "axis at {c:?}"
        );
        assert!((c.dz.abs() - 1.).abs() <= 1e-12);
        let mesh = &evaluated.mesh;
        assert!(mesh.manifold, "{mesh:?}");
        // Chords cut inside the bore circle, so the mesh holds slightly more material.
        let error = signed_volume(&mesh.mesh) - f.volume;
        assert!((0.0..0.05).contains(&error), "mesh volume error {error}");
    }

    #[test]
    fn centred_through_hole_matches_closed_form() {
        assert_drilled(10., 5.);
    }

    #[test]
    fn offset_through_hole_keeps_its_axis() {
        assert_drilled(6., 4.);
    }

    #[test]
    fn tangent_cut_is_valid_but_its_mesh_is_not_manifold() {
        let stock = Solid::cuboid([0.; 3], [20., 10., 8.]).unwrap();
        for (x, manifold) in [(2.0, false), (2.01, true)] {
            let tool = Solid::z_cylinder([x, 5., -1.], 2., 10.).unwrap();
            let cut = stock.cut(&tool).unwrap();
            let facts = cut.facts().unwrap();
            let mesh = cut.tessellate(Tolerance::default()).unwrap();
            println!(
                "x={x}: valid={} volume={} manifold={} overused={} unmatched={}",
                facts.valid, facts.volume, mesh.manifold, mesh.overused_edges, mesh.unmatched_edges
            );
            assert!(facts.valid && facts.solids == 1, "x={x}");
            assert!((facts.volume - EXPECTED).abs() <= 1e-6, "x={x}");
            assert_eq!(mesh.manifold, manifold, "x={x}");
            if !manifold {
                // The touching line carries four triangles; nothing is open or flipped.
                assert!(mesh.overused_edges > 0);
                assert_eq!((mesh.unmatched_edges, mesh.collapsed_edges), (0, 0));
            }
        }
        assert!((stock.facts().unwrap().volume - 1600.).abs() <= 1e-9);
    }

    #[test]
    fn failed_construction_returns_an_error_and_keeps_the_stock() {
        let stock = Solid::cuboid([0.; 3], [20., 10., 8.]).unwrap();
        // Rejected in Rust: OCCT would return an invalid shape without an exception.
        for radius in [0., f64::NAN] {
            let error = Solid::z_cylinder([10., 5., -1.], radius, 10.)
                .err()
                .unwrap();
            assert!(error.contains("positive"), "{error}");
        }
        // Raised by OCCT itself and returned as an error, not a crash.
        let error = bridge::make_cylinder(10., 5., -1., -1., 10.).err().unwrap();
        assert!(
            error.what().contains("Standard_ConstructionError"),
            "{}",
            error.what()
        );
        let tool = Solid::z_cylinder([10., 5., -1.], 2., 10.).unwrap();
        let facts = stock.cut(&tool).unwrap().facts().unwrap();
        assert!((facts.volume - EXPECTED).abs() <= 1e-6);
    }

    #[test]
    fn cache_runs_one_boolean_per_recipe() {
        let kernel = OcctKernel::default();
        let original = drilled(10., 5.);
        for _ in 0..5 {
            kernel.tessellate(&original);
            kernel.evaluate(&original);
        }
        assert_eq!(kernel.booleans(), 1);
        let taller = original.resized([20., 10., 9.]).unwrap();
        kernel.tessellate(&taller);
        kernel.tessellate(&original);
        assert_eq!(kernel.booleans(), 2);
        let plain = Body::new([0.; 3], [1.; 3]).unwrap();
        assert_eq!(
            kernel
                .evaluate(&plain)
                .as_ref()
                .as_ref()
                .unwrap()
                .facts
                .planar_faces,
            6
        );
        assert_eq!(kernel.tessellate(&plain).vertices.len(), 8);
        assert_eq!(kernel.booleans(), 2);
    }

    fn prism() -> Body {
        Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap()
    }

    fn volume(kernel: &OcctKernel, body: &Body) -> f64 {
        let evaluated = kernel.evaluate(body);
        let e = evaluated.as_ref().as_ref().unwrap();
        assert!(e.facts.valid && e.facts.solids == 1);
        e.facts.volume
    }

    const TOP_HOLE: Feature = Feature::Hole {
        centre: [10., 5., 8.],
        direction: [0., 0., -1.],
        diameter: 4.,
    };
    const CORNER_FILLET: Feature = Feature::Fillet {
        start: [20., 0., 0.],
        end: [20., 0., 8.],
        radius: 1.,
    };

    #[test]
    fn hole_then_fillet_on_an_extruded_block() {
        let kernel = OcctKernel::default();
        let block = prism();
        let drilled = block.with_feature(TOP_HOLE).unwrap();
        let rounded = drilled.with_feature(CORNER_FILLET).unwrap();
        let expected = [
            1600.,
            1600. - 32. * PI,
            1600. - 32. * PI - 8. * (1. - PI / 4.),
        ];
        for (body, want) in [&block, &drilled, &rounded].into_iter().zip(expected) {
            let got = volume(&kernel, body);
            println!(
                "features={} volume={got:.12} error={:e}",
                body.features().len(),
                got - want
            );
            assert!((got - want).abs() <= 1e-6, "{got} vs {want}");
        }
        let e = kernel.evaluate(&rounded);
        let e = e.as_ref().as_ref().unwrap();
        // The fillet adds one cylindrical face to the bore; its mesh stays closed.
        assert_eq!(e.facts.cylindrical_faces, 2);
        assert!(e.mesh.manifold);
        // 12 straight edges, minus the rounded one, plus the two fillet tangent lines.
        assert_eq!(
            e.edges
                .iter()
                .filter(|edge| edge.kind == EdgeKind::Line)
                .count(),
            13
        );
        // The prism alone has twelve straight edges and no curves.
        let plain = kernel.evaluate(&block);
        let plain = plain.as_ref().as_ref().unwrap();
        assert_eq!(plain.edges.len(), 12);
        assert!(plain.edges.iter().all(|edge| edge.kind == EdgeKind::Line));
        // Each step reuses the cached solid before it: one cut, one fillet in total.
        assert_eq!((kernel.booleans(), kernel.fillets()), (1, 1));
    }

    #[test]
    fn side_face_hole_drills_along_x() {
        let kernel = OcctKernel::default();
        let side = prism()
            .with_feature(Feature::Hole {
                centre: [20., 5., 4.],
                direction: [-1., 0., 0.],
                diameter: 4.,
            })
            .unwrap();
        let got = volume(&kernel, &side);
        assert!((got - (1600. - 80. * PI)).abs() <= 1e-6, "{got}");
        let e = kernel.evaluate(&side);
        let c = e.as_ref().as_ref().unwrap().facts.cylinders[0];
        assert!(
            (c.dx.abs() - 1.).abs() < 1e-12 && (c.y - 5.).abs() < 1e-12 && (c.z - 4.).abs() < 1e-12
        );
    }

    #[test]
    fn plane_normals_point_outward() {
        let kernel = OcctKernel::default();
        let e = kernel.evaluate(&prism());
        let planes: Vec<_> = e
            .as_ref()
            .as_ref()
            .unwrap()
            .mesh
            .planes
            .iter()
            .flatten()
            .copied()
            .collect();
        assert_eq!(planes.len(), 6);
        for plane in planes {
            // Centre of the block lies behind every face.
            let to_centre = [
                10. - plane.origin[0],
                5. - plane.origin[1],
                4. - plane.origin[2],
            ];
            let dot: f64 = (0..3).map(|i| to_centre[i] * plane.normal[i]).sum();
            assert!(dot < 0., "{plane:?}");
        }
    }

    #[test]
    fn impossible_fillet_reports_a_working_radius_and_keeps_the_body() {
        let kernel = OcctKernel::default();
        let drilled = prism().with_feature(TOP_HOLE).unwrap();
        let too_big = drilled
            .with_feature(Feature::Fillet {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                radius: 11.,
            })
            .unwrap();
        let error = kernel
            .evaluate(&too_big)
            .as_ref()
            .as_ref()
            .err()
            .unwrap()
            .clone();
        println!("{error}");
        assert!(error.contains("Fillet 11 mm"), "{error}");
        let largest = kernel
            .largest_fillet(&drilled, [20., 0., 0.], [20., 0., 8.], 11.)
            .unwrap();
        println!("largest working radius {largest}");
        assert!(largest > 1. && largest < 11.);
        let fits = drilled
            .with_feature(Feature::Fillet {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                radius: largest,
            })
            .unwrap();
        assert!(kernel.evaluate(&fits).is_ok());
        assert!((volume(&kernel, &drilled) - (1600. - 32. * PI)).abs() <= 1e-6);
    }

    #[test]
    fn misplaced_hole_and_vanished_edge_are_errors() {
        let kernel = OcctKernel::default();
        let miss = prism()
            .with_feature(Feature::Hole {
                centre: [50., 50., 8.],
                direction: [0., 0., -1.],
                diameter: 4.,
            })
            .unwrap();
        let error = kernel
            .evaluate(&miss)
            .as_ref()
            .as_ref()
            .err()
            .unwrap()
            .clone();
        assert!(error.contains("misses"), "{error}");
        let ghost = prism()
            .with_feature(Feature::Fillet {
                start: [0., 0., 0.],
                end: [20., 10., 8.],
                radius: 1.,
            })
            .unwrap();
        let error = kernel
            .evaluate(&ghost)
            .as_ref()
            .as_ref()
            .err()
            .unwrap()
            .clone();
        assert!(error.contains("no longer exists"), "{error}");
    }

    fn square_profile(z: f64) -> Profile {
        let corners = [[0., 0., z], [20., 0., z], [20., 10., z], [0., 10., z]];
        Profile {
            curves: (0..4)
                .map(|i| Curve::Line {
                    a: corners[i],
                    b: corners[(i + 1) % 4],
                })
                .collect(),
            normal: [0., 0., 1.],
        }
    }

    #[test]
    fn sketch_profiles_extrude_join_and_cut() {
        let kernel = OcctKernel::default();
        // A drawn square extruded 8 mm matches the rectangle block.
        let block = Body::extrude_profile(square_profile(0.), 8.).unwrap();
        assert!((volume(&kernel, &block) - 1600.).abs() <= 1e-6);
        // Reversed direction gives the same volume below the ground.
        let down = Body::extrude_profile(square_profile(0.), -8.).unwrap();
        assert!((volume(&kernel, &down) - 1600.).abs() <= 1e-6);
        assert_eq!(down.origin(), [0., 0., -8.]);
        let circle = |r: f64| Profile {
            curves: vec![Curve::Circle {
                centre: [10., 5., 8.],
                normal: [0., 0., 1.],
                radius: r,
            }],
            normal: [0., 0., 1.],
        };
        // Pocket 3 mm deep, through-cut 8 mm, and a 5 mm boss on top.
        for (distance, want) in [
            (-3., 1600. - 12. * PI),
            (-8., 1600. - 32. * PI),
            (5., 1600. + 20. * PI),
        ] {
            let body = block
                .with_feature(Feature::Extrude {
                    profile: circle(2.),
                    distance,
                })
                .unwrap();
            let got = volume(&kernel, &body);
            println!("extrude {distance} mm: {got:.9}");
            assert!((got - want).abs() <= 1e-6, "{distance}: {got} vs {want}");
        }
        // A slot (lines + arcs) extruded into a new body.
        let z = [0., 0., 1.];
        let slot = Profile {
            curves: vec![
                Curve::Line {
                    a: [30., 0., 0.],
                    b: [40., 0., 0.],
                },
                Curve::Arc {
                    centre: [40., 2., 0.],
                    normal: z,
                    start: [40., 0., 0.],
                    end: [40., 4., 0.],
                },
                Curve::Line {
                    a: [40., 4., 0.],
                    b: [30., 4., 0.],
                },
                Curve::Arc {
                    centre: [30., 2., 0.],
                    normal: z,
                    start: [30., 4., 0.],
                    end: [30., 0., 0.],
                },
            ],
            normal: z,
        };
        let body = Body::extrude_profile(slot, 3.).unwrap();
        assert!((volume(&kernel, &body) - 3. * (40. + 4. * PI)).abs() <= 1e-6);
        // A boss sketched away from the body is an error, and the body stays usable.
        let far = Profile {
            curves: vec![Curve::Circle {
                centre: [50., 50., 8.],
                normal: z,
                radius: 2.,
            }],
            normal: z,
        };
        let stray = block
            .with_feature(Feature::Extrude {
                profile: far,
                distance: 5.,
            })
            .unwrap();
        let error = kernel
            .evaluate(&stray)
            .as_ref()
            .as_ref()
            .err()
            .unwrap()
            .clone();
        assert!(error.contains("does not touch"), "{error}");
        assert!((volume(&kernel, &block) - 1600.).abs() <= 1e-6);
    }
}

#[cfg(test)]
mod profile_solid_tests {
    use super::*;
    use cad_model::Motion;
    use std::f64::consts::PI;

    #[test]
    fn sweep_preserves_rectangular_section_and_rejects_a_sharp_path() {
        let corners = [[0., -2., -1.], [0., 2., -1.], [0., 2., 1.], [0., -2., 1.]];
        let profile = Profile {
            curves: (0..4)
                .map(|i| Curve::Line {
                    a: corners[i],
                    b: corners[(i + 1) % 4],
                })
                .collect(),
            normal: [1., 0., 0.],
        };
        let straight = Curve::Line {
            a: [0., 0., 0.],
            b: [10., 0., 0.],
        };
        let body = Body::from_profile_solid(ProfileSolid::Sweep {
            profile: profile.clone(),
            path: vec![straight],
        })
        .unwrap();
        let kernel = OcctKernel::default();
        let evaluated = kernel.evaluate(&body);
        let result = evaluated.as_ref().as_ref().unwrap();
        assert!((result.facts.volume - 80.).abs() < 1e-6);
        assert!(result.mesh.manifold);
        assert!(Body::from_profile_solid(ProfileSolid::Sweep {
            profile,
            path: vec![
                straight,
                Curve::Line {
                    a: [10., 0., 0.],
                    b: [10., 3., 0.]
                }
            ],
        })
        .is_err());
    }

    #[test]
    fn partial_revolve_and_rigid_motion_preserve_volume() {
        let outline = [[2., 0., 0.], [4., 0., 0.], [4., 5., 0.], [2., 5., 0.]];
        let profile = Profile {
            curves: (0..4)
                .map(|i| Curve::Line {
                    a: outline[i],
                    b: outline[(i + 1) % 4],
                })
                .collect(),
            normal: [0., 0., 1.],
        };
        let kernel = OcctKernel::default();
        for degrees in [90., -90., 360.] {
            let body = Body::from_profile_solid(ProfileSolid::Revolve {
                profile: profile.clone(),
                axis_start: [0.; 3],
                axis_end: [0., 5., 0.],
                degrees,
            })
            .unwrap();
            if degrees == 360. {
                let evaluated = kernel.evaluate(&body);
                let facts = &evaluated.as_ref().as_ref().unwrap().facts;
                for (axis, dimension) in [8., 5., 8.].into_iter().enumerate() {
                    assert!((facts.upper[axis] - facts.lower[axis] - dimension).abs() < 1e-7);
                }
            }
            let moved = body
                .moved(&Motion::rotation(2, 33., body.centre()))
                .unwrap();
            for body in [body, moved] {
                let result = kernel.evaluate(&body);
                let solid = result.as_ref().as_ref().unwrap();
                let expected = 60. * PI * degrees.abs() / 360.;
                assert!((solid.facts.volume - expected).abs() < 1e-6);
                assert!(solid.mesh.manifold);
            }
        }
        assert!(Body::from_profile_solid(ProfileSolid::Revolve {
            profile,
            axis_start: [3., 0., 0.],
            axis_end: [3., 5., 0.],
            degrees: 360.,
        })
        .is_err());
    }
}

#[cfg(test)]
mod thread_tests {
    use super::*;
    #[test]
    fn metric_range_endpoints_produce_closed_solids() {
        let presets = cad_model::Thread::METRIC_COARSE;
        for (diameter, pitch) in [presets[0], presets[presets.len() - 1]] {
            let thread = cad_model::Thread {
                start: [0.; 3],
                axis: [0., 0., 1.],
                radial: [1., 0., 0.],
                diameter,
                pitch,
                length: pitch * 2.,
                clearance: 0.2,
                internal: false,
                left: false,
            };
            let stock = Solid::z_cylinder(thread.start, diameter / 2., thread.length).unwrap();
            let bolt = stock.threaded(thread).unwrap();
            let blank =
                Solid::z_cylinder(thread.start, diameter / 2. + pitch, thread.length).unwrap();
            let nut = blank
                .threaded(cad_model::Thread {
                    internal: true,
                    ..thread
                })
                .unwrap();
            for item in [&bolt, &nut] {
                let facts = item.facts().unwrap();
                assert!(facts.valid && facts.solids == 1 && facts.closed_shells == 1);
                assert!(item.tessellate(Tolerance::default()).unwrap().manifold);
            }
            assert!(bolt.common(&nut).unwrap().facts().unwrap().volume < 1e-6);
        }
    }
}
