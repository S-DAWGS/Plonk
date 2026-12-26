//! The engine interface: what Plonk's UI asks of a geometry engine.
//!
//! Open CASCADE is the first engine behind it (`cad_occt::OcctKernel`). The
//! viewport draws through [`Shown`], so it no longer names the engine that made
//! a mesh.

use cad_model::{Body, BoxKernel, Mesh, Tessellator};
use std::rc::Rc;

/// Which engine does the jobs Plop has taken over. Fixed for the life of a
/// kernel: the app makes a new kernel to switch. Imported STL meshes never go
/// through Open CASCADE with either choice: Plonk's own Rust code handles them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Engine {
    /// Open CASCADE for CAD solids, its C++ weld included. The default.
    #[default]
    Occt,
    /// Open CASCADE for CAD solids, with Plop's Rust jobs (today: the weld).
    /// Experimental.
    Plop,
}

/// One round face of a body: a point on its axis, the axis direction and the
/// radius, in world millimetres.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CylinderFace {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub dx: f64,
    pub dy: f64,
    pub dz: f64,
    pub radius: f64,
}

/// What an engine measured on one built body: whether it is a sound solid,
/// how many faces and edges of each kind it has, its volume, balance point and
/// bounding box (all in world millimetres and cubic millimetres).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// The engine found the shape well formed.
    pub valid: bool,
    pub solids: u32,
    pub shells: u32,
    pub closed_shells: u32,
    pub faces: u32,
    pub planar_faces: u32,
    pub cylindrical_faces: u32,
    pub other_faces: u32,
    /// Edges counted once each, excluding cylinder seams.
    pub line_edges: u32,
    pub circle_edges: u32,
    pub other_edges: u32,
    pub seam_edges: u32,
    pub volume: f64,
    /// Volume centroid for a single solid with positive volume.
    pub volume_centroid: [f64; 3],
    /// Corner of the bounding box with the smallest coordinates.
    pub lower: [f64; 3],
    /// Corner of the bounding box with the largest coordinates.
    pub upper: [f64; 3],
    pub cylinders: Vec<CylinderFace>,
    /// The body's mesh is closed and every edge is shared by exactly two
    /// triangles, so it can be treated as a watertight surface.
    pub manifold: bool,
    /// The engine's own name and version for the solid, e.g. "7.8.1", or
    /// "STL" for an imported mesh. Shown in the Inspector.
    pub version: String,
}

/// What kind of curve an edge follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    Line,
    Circle,
    Other,
}

/// One topological edge of a built body, in world millimetres. A line carries
/// its two end points; a circle or other curve is a polyline sampled along it.
/// A closed circle ends where it starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub kind: EdgeKind,
    pub points: Vec<[f64; 3]>,
}

impl Edge {
    /// Length in millimetres along the points (for a curve, of the sampled
    /// polyline, so a little under the true arc length).
    pub fn length(&self) -> f64 {
        self.points
            .windows(2)
            .map(|w| (0..3).map(|i| (w[1][i] - w[0][i]).powi(2)).sum::<f64>().sqrt())
            .sum()
    }
}

/// What the UI asks of an engine: one body's mesh, whether it builds, and its
/// measured facts.
pub trait Plop {
    /// The body's triangles. An engine that caches hands out the same `Rc` for
    /// the same recipe, so the viewport can keep its GPU copy. The error is the
    /// engine's own message.
    fn mesh(&self, body: &Body) -> Result<Rc<Mesh>, String>;

    /// Whether the body builds: `Ok` when the engine can make it, otherwise the
    /// engine's own message. Callers use it to test an edit before keeping it.
    /// An engine that caches makes this cheap for a body it has already built.
    fn check(&self, body: &Body) -> Result<(), String> {
        self.mesh(body).map(|_| ())
    }

    /// What the engine measured on the body (validity, face and edge counts,
    /// volume, centroid, bounds), or the engine's own message when it cannot
    /// build it. An engine that caches answers from the same build as `mesh`.
    fn facts(&self, body: &Body) -> Result<Facts, String>;

    /// The body's edges in the engine's own order (the order picks and the
    /// Inspector use as edge numbers), or the engine's own message when it
    /// cannot build it. An imported mesh has none. An engine that caches
    /// answers from the same build as `mesh`.
    fn edges(&self, body: &Body) -> Result<Vec<Edge>, String>;
}

/// An engine as a [`Tessellator`], for code that draws meshes. When the engine
/// fails, the body's analytic mesh is shown and the error is logged, as the
/// viewport has always done; the error itself stays available from
/// [`Plop::mesh`].
pub struct Shown<'a, P: ?Sized>(pub &'a P);

impl<P: Plop + ?Sized> Tessellator for Shown<'_, P> {
    fn tessellate(&self, body: &Body) -> Mesh {
        match self.0.mesh(body) {
            Ok(mesh) => (*mesh).clone(),
            Err(error) => {
                eprintln!("Open CASCADE evaluation failed, showing analytic mesh: {error}");
                BoxKernel.tessellate(body)
            }
        }
    }

    fn shared_mesh(&self, body: &Body) -> Rc<Mesh> {
        match self.0.mesh(body) {
            Ok(mesh) => mesh,
            Err(_) => Rc::new(self.tessellate(body)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::{Body, BoxKernel, Mesh, Tessellator};
    use std::cell::Cell;
    use std::rc::Rc;

    /// An engine that hands out one cached mesh, or always fails.
    struct Fake {
        mesh: Option<Rc<Mesh>>,
        calls: Cell<usize>,
    }

    impl Plop for Fake {
        fn mesh(&self, _: &Body) -> Result<Rc<Mesh>, String> {
            self.calls.set(self.calls.get() + 1);
            self.mesh.clone().ok_or_else(|| "no shape".to_string())
        }

        fn facts(&self, _: &Body) -> Result<Facts, String> {
            self.mesh
                .as_ref()
                .map(|_| Facts { valid: true, volume: 5., ..Facts::default() })
                .ok_or_else(|| "no shape".to_string())
        }

        fn edges(&self, _: &Body) -> Result<Vec<Edge>, String> {
            self.mesh
                .as_ref()
                .map(|_| {
                    vec![
                        Edge { kind: EdgeKind::Line, points: vec![[0.; 3], [3., 4., 0.]] },
                        Edge { kind: EdgeKind::Other, points: vec![[0.; 3], [1., 0., 0.], [1., 2., 0.]] },
                    ]
                })
                .ok_or_else(|| "no shape".to_string())
        }
    }

    fn block() -> Body {
        Body::new([0.; 3], [20., 10., 8.]).unwrap()
    }

    #[test]
    fn shown_passes_the_engines_shared_mesh_through() {
        let cached = Rc::new(BoxKernel.tessellate(&Body::new([1.; 3], [2., 3., 4.]).unwrap()));
        let engine = Fake {
            mesh: Some(cached.clone()),
            calls: Cell::new(0),
        };
        assert!(Rc::ptr_eq(&Shown(&engine).shared_mesh(&block()), &cached));
        assert_eq!(
            Shown(&engine).tessellate(&block()).vertices,
            cached.vertices
        );
        assert_eq!(engine.calls.get(), 2);
    }

    #[test]
    fn shown_draws_the_analytic_mesh_when_the_engine_fails() {
        let engine = Fake {
            mesh: None,
            calls: Cell::new(0),
        };
        let want = BoxKernel.tessellate(&block());
        let got = Shown(&engine).shared_mesh(&block());
        assert_eq!(got.vertices, want.vertices);
        assert_eq!(got.triangles, want.triangles);
        assert_eq!(got.triangle_faces, want.triangle_faces);
        assert_eq!(got.faces, want.faces);
    }

    #[test]
    fn facts_come_from_the_engine_or_its_error() {
        let ok = Fake { mesh: Some(Rc::new(BoxKernel.tessellate(&block()))), calls: Cell::new(0) };
        assert_eq!(ok.facts(&block()).unwrap().volume, 5.);
        let bad = Fake { mesh: None, calls: Cell::new(0) };
        assert_eq!(bad.facts(&block()).unwrap_err(), "no shape");
    }

    #[test]
    fn facts_carry_the_manifold_flag_and_version_text() {
        let facts = Facts { manifold: true, version: "9.9".into(), ..Facts::default() };
        assert!(facts.manifold);
        assert_eq!(facts.version, "9.9");
        let blank = Facts::default();
        assert!(!blank.manifold && blank.version.is_empty());
    }

    #[test]
    fn edges_come_from_the_engine_or_its_error() {
        let ok = Fake { mesh: Some(Rc::new(BoxKernel.tessellate(&block()))), calls: Cell::new(0) };
        let edges = ok.edges(&block()).unwrap();
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].kind, EdgeKind::Line);
        assert_eq!(edges[0].length(), 5.);
        assert_eq!(edges[1].length(), 3.);
        let bad = Fake { mesh: None, calls: Cell::new(0) };
        assert_eq!(bad.edges(&block()).unwrap_err(), "no shape");
    }

    #[test]
    fn open_cascade_is_the_default_engine() {
        assert_eq!(Engine::default(), Engine::Occt);
    }
}
