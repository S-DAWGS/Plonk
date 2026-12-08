//! The two welds, C++ (Open CASCADE engine) and Rust (Plop engine), on hand-made
//! triangles, including broken meshes the example scenes may never hit.

use super::*;
use cad_plop::weld::{weld, Welded};

fn same(a: &Welded, b: &Welded) {
    let bits =
        |w: &Welded| -> Vec<[u64; 3]> { w.vertices.iter().map(|p| p.map(f64::to_bits)).collect() };
    assert_eq!(bits(a), bits(b));
    assert_eq!(a.triangles, b.triangles);
    assert_eq!(a.source, b.source);
    assert_eq!(
        (
            a.manifold,
            a.unmatched_edges,
            a.overused_edges,
            a.collapsed_edges,
            a.dropped_triangles
        ),
        (
            b.manifold,
            b.unmatched_edges,
            b.overused_edges,
            b.collapsed_edges,
            b.dropped_triangles
        )
    );
}

fn both(triangles: &[[Point; 3]]) -> Welded {
    let rust = weld(triangles);
    let cpp = occt_weld(triangles).unwrap();
    same(&cpp, &rust);
    rust
}

const A: Point = [0., 0., 0.];
const B: Point = [1., 0., 0.];
const C: Point = [0., 1., 0.];
const D: Point = [0., 0., 1.];

#[test]
fn closed_tetrahedron() {
    let w = both(&[[A, C, B], [A, B, D], [B, C, D], [C, A, D]]);
    assert!(w.manifold);
    assert_eq!(w.vertices.len(), 4);
}

#[test]
fn open_and_overused_and_collapsed_edges() {
    // Two triangles sharing one edge: four open edges.
    assert_eq!(both(&[[A, B, C], [B, A, D]]).unmatched_edges, 4);
    // Three triangles on edge A-B: overused.
    assert_eq!(both(&[[A, B, C], [B, A, D], [A, B, D]]).overused_edges, 1);
    // The same triangle twice: each edge twice one way, never back. Open, not overused.
    let twice = both(&[[A, B, C], [A, B, C]]);
    assert_eq!((twice.unmatched_edges, twice.overused_edges), (3, 0));
    // Two corners on the same grid point.
    assert!(both(&[[A, A, B]]).collapsed_edges > 0);
    // Empty input is not manifold.
    assert!(!both(&[]).manifold);
}

#[test]
fn rounding_to_the_grid_matches() {
    // Corners closer than 1e-8 mm join; halves round away from zero, both signs.
    let near = [1e-9, 0., 0.];
    let halves = [
        [0.5e-8, -0.5e-8, -1.5e-8],
        [2.5e-8, -2.5e-8, 1.5e-8],
        [-0.49e-8, 0.51e-8, 3e-8],
    ];
    let w = both(&[[A, near, B], halves, [halves[2], halves[0], C]]);
    assert!(!w.manifold);
}

/// Review fix 7: the bridge must give one face number per triangle.
#[test]
fn a_missing_face_number_is_an_error() {
    for engine in [Engine::Occt, Engine::Plop] {
        let data = bridge::MeshData {
            faces: Vec::new(),
            triangle_faces: Vec::new(),
            corners: vec![0., 0., 0., 1., 0., 0., 0., 1., 0.],
        };
        let error = mesh_from(data, engine).unwrap_err();
        assert!(error.contains("face number"), "{engine:?}: {error}");
    }
}

#[test]
fn either_engine_meshes_a_drilled_block_the_same() {
    let body = Body::new([0.; 3], [20., 10., 8.])
        .unwrap()
        .subtract(cad_model::Cylinder::new([5., 5., -1.], 2., 10.).unwrap())
        .unwrap();
    let occt = OcctKernel::with_engine(Engine::Occt);
    let plop = OcctKernel::with_engine(Engine::Plop);
    let a = occt.evaluate(&body);
    let b = plop.evaluate(&body);
    let (a, b) = (
        &a.as_ref().as_ref().unwrap().mesh,
        &b.as_ref().as_ref().unwrap().mesh,
    );
    let bits =
        |m: &Mesh| -> Vec<[u64; 3]> { m.vertices.iter().map(|p| p.map(f64::to_bits)).collect() };
    assert_eq!(bits(&a.mesh), bits(&b.mesh));
    assert_eq!(a.mesh.triangles, b.mesh.triangles);
    assert_eq!(a.mesh.triangle_faces, b.mesh.triangle_faces);
    assert!(a.manifold && b.manifold);
    // The Plop trait gives the kernel's own cached mesh.
    assert!(Rc::ptr_eq(
        &cad_plop::Plop::mesh(&plop, &body).unwrap(),
        &b.mesh
    ));
}
