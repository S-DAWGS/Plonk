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

/// What the UI asks of an engine. Read-only so far: one body's mesh.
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
    fn open_cascade_is_the_default_engine() {
        assert_eq!(Engine::default(), Engine::Occt);
    }
}
