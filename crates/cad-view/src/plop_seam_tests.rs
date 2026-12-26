//! The viewport draws through Plop's engine interface. These tests hold the
//! new path to the old one on every example scene: the same bits, the same
//! errors, the same cache entries, and no stale geometry after edits.

use crate::camera::{self, Camera, Projection, View};
use crate::display_mesh::DisplayMeshes;
use cad_model::{Body, Document, Mesh, Motion, Surface, Tessellator};
use cad_occt::{OcctKernel, TriMesh};
use cad_plop::{Engine, Plop, Shown};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Every `.cadscene` under `examples/`, sorted.
pub(crate) fn example_scenes() -> Vec<PathBuf> {
    let mut scenes = Vec::new();
    let mut dirs = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "cadscene") {
                scenes.push(path);
            }
        }
    }
    scenes.sort();
    scenes
}

/// A fresh Open CASCADE kernel, for tests that only need to time or compare it.
pub(crate) fn kernel() -> cad_occt::OcctKernel {
    cad_occt::OcctKernel::default()
}

pub(crate) fn open(path: &Path) -> Document {
    let text = std::fs::read_to_string(path).unwrap();
    cad_io::decode(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn surface_bits(s: &Surface) -> (u8, u64) {
    match *s {
        Surface::Plane => (0, 0),
        Surface::Cylinder { radius } => (1, radius.to_bits()),
        Surface::Other => (2, 0),
    }
}

/// Exact equality, bit for bit: no tolerance.
fn same_mesh(a: &Mesh, b: &Mesh) -> Result<(), String> {
    let bits =
        |m: &Mesh| -> Vec<[u64; 3]> { m.vertices.iter().map(|p| p.map(f64::to_bits)).collect() };
    if bits(a) != bits(b) {
        return Err(format!(
            "vertices differ ({} vs {})",
            a.vertices.len(),
            b.vertices.len()
        ));
    }
    if a.triangles != b.triangles {
        return Err(format!(
            "triangles differ ({} vs {})",
            a.triangles.len(),
            b.triangles.len()
        ));
    }
    if a.triangle_faces != b.triangle_faces {
        return Err("triangle faces differ".into());
    }
    let faces = |m: &Mesh| m.faces.iter().map(surface_bits).collect::<Vec<_>>();
    if faces(a) != faces(b) {
        return Err("face surfaces differ".into());
    }
    Ok(())
}

fn same_trimesh(a: &TriMesh, b: &TriMesh) -> Result<(), String> {
    same_mesh(&a.mesh, &b.mesh)?;
    let counts = |t: &TriMesh| {
        (
            t.manifold,
            t.unmatched_edges,
            t.overused_edges,
            t.collapsed_edges,
        )
    };
    if counts(a) != counts(b) {
        return Err(format!(
            "edge checks differ: {:?} vs {:?}",
            counts(a),
            counts(b)
        ));
    }
    let planes = |t: &TriMesh| -> Vec<Option<[u64; 6]>> {
        t.planes
            .iter()
            .map(|p| {
                p.map(|p| {
                    [p.origin, p.normal]
                        .concat()
                        .try_into()
                        .map(|v: [f64; 6]| v.map(f64::to_bits))
                        .unwrap()
                })
            })
            .collect()
    };
    if planes(a) != planes(b) {
        return Err("face planes differ".into());
    }
    Ok(())
}

fn line_bits(lines: &[camera::Line]) -> Vec<[u32; 6]> {
    lines
        .iter()
        .map(|l| {
            [l.a, l.b]
                .concat()
                .try_into()
                .map(|v: [f32; 6]| v.map(f32::to_bits))
                .unwrap()
        })
        .collect()
}

fn segment_bits(segments: &[[[f32; 3]; 2]]) -> Vec<[u32; 6]> {
    segments
        .iter()
        .map(|s| {
            s.concat()
                .try_into()
                .map(|v: [f32; 6]| v.map(f32::to_bits))
                .unwrap()
        })
        .collect()
}

fn project(doc: &Document, kernel: &impl Tessellator) -> Projection {
    let view = View::new(doc.bodies(), &Camera::default(), 1.5);
    let mut meshes = DisplayMeshes::default();
    let selected: Vec<_> = doc.ids().collect();
    let mut projection = camera::project_scene_styled(
        doc.ids().zip(doc.bodies()),
        kernel,
        &mut meshes,
        |_| view,
        &selected,
        None,
        false,
    );
    projection.move_to_cpu(|_| true);
    projection
}

/// What face selection sees: the face under each point of a 41 x 41 grid.
fn picks(projection: &Projection) -> Vec<Option<(cad_model::BodyId, cad_model::FaceId)>> {
    let mut out = Vec::new();
    for i in 0..41 {
        for j in 0..41 {
            let at = [i as f32 / 20. - 1., j as f32 / 20. - 1.];
            out.push(camera::pick(projection, at));
        }
    }
    out
}

/// The old path (the kernel as a `Tessellator`) and the new one (the kernel
/// behind `Plop`) on separate fresh kernels, then on one shared kernel.
#[test]
fn every_example_scene_draws_the_same_through_plop() {
    let scenes = example_scenes();
    assert_eq!(scenes.len(), 31, "{scenes:?}");
    let (mut bodies, mut built, mut failed) = (0, 0, 0);
    for path in &scenes {
        let name = path.display();
        let doc = open(path);
        let (old, new, shared) = (
            OcctKernel::default(),
            OcctKernel::default(),
            OcctKernel::default(),
        );
        for body in doc.bodies() {
            bodies += 1;
            let before = old.shared_mesh(body);
            let after = Shown(&new).shared_mesh(body);
            same_mesh(&before, &after).unwrap_or_else(|e| panic!("{name}: {e}"));
            same_mesh(&old.tessellate(body), &Shown(&new).tessellate(body))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            match (old.evaluate(body).as_ref(), Plop::mesh(&new, body)) {
                (Ok(_), Ok(_)) => {
                    built += 1;
                    // Same cache entry: the viewport keeps its GPU copy.
                    assert!(
                        Rc::ptr_eq(&shared.shared_mesh(body), &Shown(&shared).shared_mesh(body)),
                        "{name}: new path missed the cache"
                    );
                }
                (Err(a), Err(b)) => {
                    failed += 1;
                    assert_eq!(a, &b, "{name}: different error");
                }
                (a, b) => panic!("{name}: old ok={} new ok={}", a.is_ok(), b.is_ok()),
            }
        }
        let (a, b) = (project(&doc, &old), project(&doc, &Shown(&new)));
        assert_eq!(
            line_bits(&a.model_edges),
            line_bits(&b.model_edges),
            "{name}: edges"
        );
        assert_eq!(
            segment_bits(&a.outline),
            segment_bits(&b.outline),
            "{name}: outline"
        );
        assert_eq!(picks(&a), picks(&b), "{name}: face picks");
    }
    println!(
        "plop seam: {} scenes, {bodies} bodies, {built} built, {failed} failed, all identical",
        scenes.len()
    );
}

/// Review fix: the C++ weld (Open CASCADE engine) and Plop's Rust weld give the
/// same meshes and the same edge checks on every example scene, and fail the
/// same way, including the analytic stand-in the viewport shows on failure.
#[test]
fn every_example_scene_meshes_the_same_with_either_engine() {
    let scenes = example_scenes();
    assert_eq!(scenes.len(), 31, "{scenes:?}");
    let (mut bodies, mut built, mut failed) = (0, 0, 0);
    for path in &scenes {
        let name = path.display();
        let doc = open(path);
        let occt = OcctKernel::with_engine(Engine::Occt);
        let plop = OcctKernel::with_engine(Engine::Plop);
        assert_eq!((occt.engine(), plop.engine()), (Engine::Occt, Engine::Plop));
        for body in doc.bodies() {
            bodies += 1;
            match (occt.evaluate(body).as_ref(), plop.evaluate(body).as_ref()) {
                (Ok(a), Ok(b)) => {
                    built += 1;
                    same_trimesh(&a.mesh, &b.mesh).unwrap_or_else(|e| panic!("{name}: {e}"));
                }
                (Err(a), Err(b)) => {
                    failed += 1;
                    assert_eq!(a, b, "{name}: different error");
                }
                (a, b) => panic!("{name}: occt ok={} plop ok={}", a.is_ok(), b.is_ok()),
            }
            same_mesh(
                &Shown(&occt).shared_mesh(body),
                &Shown(&plop).shared_mesh(body),
            )
            .unwrap_or_else(|e| panic!("{name}: shown mesh: {e}"));
        }
    }
    println!(
        "engines: {} scenes, {bodies} bodies, {built} built, {failed} failed, all identical",
        scenes.len()
    );
}

/// A body Open CASCADE cannot build: both paths and both engines give the same
/// error, and the viewport shows the same analytic stand-in.
#[test]
fn a_failed_body_fails_the_same_way_on_every_path() {
    let broken = broken_body();
    let reference = OcctKernel::default();
    let error = match reference.evaluate(&broken).as_ref() {
        Ok(_) => panic!("fixture body unexpectedly built"),
        Err(e) => e.clone(),
    };
    assert!(error.contains("does not touch"), "{error}");
    for engine in [Engine::Occt, Engine::Plop] {
        let kernel = OcctKernel::with_engine(engine);
        assert_eq!(
            Plop::mesh(&kernel, &broken).unwrap_err(),
            error,
            "{engine:?}"
        );
        same_mesh(
            &kernel.shared_mesh(&broken),
            &Shown(&kernel).shared_mesh(&broken),
        )
        .unwrap_or_else(|e| panic!("{engine:?}: {e}"));
        same_mesh(
            &Shown(&kernel).shared_mesh(&broken),
            &cad_model::BoxKernel.tessellate(&broken),
        )
        .unwrap_or_else(|e| panic!("{engine:?}: stand-in: {e}"));
    }
}

/// A block with a boss sketched away from it: the kernel rejects the result.
fn broken_body() -> Body {
    use cad_model::{Curve, Feature, Profile};
    let z = [0., 0., 1.];
    let far = Profile {
        curves: vec![Curve::Circle {
            centre: [50., 50., 8.],
            normal: z,
            radius: 2.,
        }],
        normal: z,
    };
    Body::extrude_rectangle([0.; 3], 20., 10., 8.)
        .unwrap()
        .with_feature(Feature::Extrude {
            profile: far,
            distance: 5.,
        })
        .unwrap()
}

/// Edits, Undo, Redo and opening another scene never draw an old shape.
#[test]
fn edits_undo_redo_and_another_scene_show_current_geometry() {
    let kernel = OcctKernel::default();
    let shown = Shown(&kernel);
    let fresh = |body: &Body| OcctKernel::default().shared_mesh(body);
    let scenes = example_scenes();
    let mut doc = open(
        &scenes
            .iter()
            .find(|p| p.ends_with("bracket.cadscene"))
            .unwrap()
            .clone(),
    );
    let id = doc.ids().next().unwrap();
    let original = shown.shared_mesh(&doc.bodies()[0]);

    let moved = doc.bodies()[0]
        .moved(&Motion::translation([7., 0., 0.]))
        .unwrap();
    doc.modify(id, moved).unwrap();
    let edited = shown.shared_mesh(&doc.bodies()[0]);
    same_mesh(&edited, &fresh(&doc.bodies()[0])).unwrap();
    assert!(
        same_mesh(&edited, &original).is_err(),
        "edit drew the old shape"
    );

    assert!(doc.undo());
    let undone = shown.shared_mesh(&doc.bodies()[0]);
    same_mesh(&undone, &fresh(&doc.bodies()[0])).unwrap();
    // Undo back to an earlier recipe reuses its cached mesh, by design.
    assert!(Rc::ptr_eq(&undone, &original));

    assert!(doc.redo());
    let redone = shown.shared_mesh(&doc.bodies()[0]);
    same_mesh(&redone, &fresh(&doc.bodies()[0])).unwrap();
    assert!(Rc::ptr_eq(&redone, &edited));

    // Opening another scene with the same kernel, as the app does.
    let other = open(
        &scenes
            .iter()
            .find(|p| p.ends_with("drilled-block.cadscene"))
            .unwrap()
            .clone(),
    );
    for body in other.bodies() {
        same_mesh(&shown.shared_mesh(body), &fresh(body)).unwrap();
    }
}

/// Lines in `cad-view` source (this file excluded) that name Open CASCADE
/// directly: `cad_occt` paths or `OcctKernel`. Step 1 of `docs/PLOP.md` moves
/// the UI onto `Plop`, so this number may only go down. When you move more
/// code, lower it; never raise it. (Raised once from 354 to 376 when branches
/// written before the seam were merged; later moved back down to 316, then 303, then 292, then 287, then 275, then 82.)
const DIRECT_OCCT_LINES: usize = 82;

fn count_direct_occt_lines(dir: &Path) -> usize {
    let mut total = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            total += count_direct_occt_lines(&path);
        } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("plop_seam_tests.rs") {
            total += std::fs::read_to_string(&path)
                .unwrap()
                .lines()
                .filter(|l| l.contains("cad_occt") || l.contains("OcctKernel"))
                .count();
        }
    }
    total
}

#[test]
fn direct_open_cascade_uses_in_cad_view_do_not_grow() {
    let found = count_direct_occt_lines(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    assert!(
        found <= DIRECT_OCCT_LINES,
        "cad-view names Open CASCADE directly on {found} lines, up from {DIRECT_OCCT_LINES}: go through cad_plop::Plop instead"
    );
    assert!(
        found >= DIRECT_OCCT_LINES,
        "cad-view now has {found} direct Open CASCADE lines; lower DIRECT_OCCT_LINES from {DIRECT_OCCT_LINES} to {found}"
    );
}
