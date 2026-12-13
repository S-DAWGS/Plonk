//! Shared by Finder drops and File → Import STL.
use crate::camera::Camera;
use cad_model::{Body, BodyId, Document, MAX_SCENE_MESH_TRIANGLES};
use std::path::{Path, PathBuf};

pub const MAX_FILES: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ObjUnits {
    #[default]
    Millimetres,
    Inches,
}

impl ObjUnits {
    pub fn to_mm(self) -> f64 {
        match self {
            Self::Millimetres => 1.,
            Self::Inches => 25.4,
        }
    }
}

pub fn load_obj(path: &Path, units: ObjUnits) -> Result<Body, String> {
    let mesh = crate::scan::mesh::Mesh::read(
        std::io::BufReader::new(std::fs::File::open(path).map_err(|e| e.to_string())?),
        "obj",
    )?;
    let scale = units.to_mm();
    let triangles = mesh.triangles.into_iter().map(|[a, b, c]| {
        [mesh.points[a], mesh.points[b], mesh.points[c]].map(|p| {
            std::array::from_fn(|i| (p[i] * scale) as f32)
        })
    });
    Body::imported_mesh(triangles).map_err(str::to_owned)
}

pub fn is_stl(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("stl"))
}

#[derive(Default)]
pub struct LoadedBatch {
    meshes: Vec<(Body, String)>,
    errors: Vec<String>,
}

impl LoadedBatch {
    pub fn failed(message: &str) -> Self {
        Self {
            meshes: Vec::new(),
            errors: vec![message.to_string()],
        }
    }
}

fn triangle_count(body: &Body) -> usize {
    match body {
        Body::ImportedMesh { facets, .. } => facets.triangles().len(),
        _ => 0,
    }
}

fn bounds_label(lo: [f64; 3], hi: [f64; 3]) -> String {
    let size = std::array::from_fn::<_, 3, _>(|i| (hi[i] - lo[i]).max(0.));
    let longest = size.into_iter().fold(0., f64::max);
    format!(
        "X {:.2} × Y {:.2} × Z {:.2} mm · longest {:.2} mm",
        size[0], size[1], size[2], longest
    )
}

pub fn remaining(doc: &Document) -> usize {
    MAX_SCENE_MESH_TRIANGLES.saturating_sub(doc.bodies().iter().map(triangle_count).sum())
}

pub fn load(paths: Vec<PathBuf>, mut room: usize) -> LoadedBatch {
    let mut batch = LoadedBatch::default();
    if paths.len() > MAX_FILES {
        batch
            .errors
            .push("Choose no more than 16 STL files at a time.".into());
        return batch;
    }
    for path in paths {
        let name: String = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(120)
            .collect();
        let name = if name.trim().is_empty() {
            "STL mesh".into()
        } else {
            name.trim().to_owned()
        };
        if !is_stl(&path) {
            batch.errors.push(format!("{name}: choose an STL file"));
            continue;
        }
        match cad_io::import_stl_with_budget(&path, room) {
            Ok(body) if triangle_count(&body) <= room => {
                room -= triangle_count(&body);
                batch.meshes.push((body, name));
            }
            Ok(_) => batch.errors.push(format!(
                "{name}: scene mesh limit reached (500,000 triangles)"
            )),
            Err(e) => batch.errors.push(format!("{name}: {e}")),
        }
    }
    batch
}

pub fn apply(batch: LoadedBatch, doc: &mut Document, camera: &mut Camera) -> (Vec<BodyId>, String) {
    let mut room = remaining(doc);
    let mut errors = batch.errors;
    let mut bodies = Vec::new();
    let mut names = Vec::new();
    let mut open_meshes = 0;
    for (body, name) in batch.meshes {
        let count = triangle_count(&body);
        if count > room {
            errors.push(format!(
                "{name}: the scene reached its STL limit while importing. Remove a mesh and try again"
            ));
            continue;
        }
        room -= count;
        if matches!(&body, Body::ImportedMesh { facets, .. } if !facets.printable()) {
            open_meshes += 1;
        }
        bodies.push(body);
        names.push(name);
    }
    if bodies.is_empty() {
        return (
            Vec::new(),
            format!(
                "Couldn't import STL. {}",
                errors.first().map_or("Choose an STL file.", String::as_str)
            ),
        );
    }
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for body in &bodies {
        let (l, h) = body.bounds();
        for i in 0..3 {
            lo[i] = lo[i].min(l[i]);
            hi[i] = hi[i].max(h[i]);
        }
    }
    camera.focus = Some((
        std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5),
        (0..3).map(|i| hi[i] - lo[i]).fold(1., f64::max) * 0.7,
    ));
    camera.pan = [0.; 2];
    camera.zoom = 1.;
    let ids = doc.add_all(bodies);
    let imported = if names.len() == 1 {
        names[0].clone()
    } else {
        format!("{} STL meshes", names.len())
    };
    for (&id, name) in ids.iter().zip(names) {
        let mut info = doc.body_info(id);
        info.name = name;
        doc.set_body_info(id, info);
    }
    let mut status = format!("Imported {imported} (mm)");
    status.push_str(&format!(" · {}", bounds_label(lo, hi)));
    let size = std::array::from_fn(|i| hi[i] - lo[i]);
    match cad_io::orientation_hint(size) {
        cad_io::OrientationHint::ZNotTallest => status.push_str(
            ". Orientation hint: Z is not the tallest axis; check whether the part arrived on its side.",
        ),
        cad_io::OrientationHint::Ambiguous => status.push_str(
            ". Orientation is unclear from the bounds; inspect the part before editing.",
        ),
        cad_io::OrientationHint::ZTallest => {}
    }
    if open_meshes > 0 {
        status.push_str(". Some mesh surfaces need repair before printing.");
    }
    if let Some(first) = errors.first() {
        status.push_str(&format!(". Skipped {}: {first}", errors.len()));
    }
    (ids, status)
}

pub fn drop_hint(ctx: &egui::Context, canvas: egui::Rect, supported: bool) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("file-drop"),
    ));
    let visuals = &ctx.style().visuals;
    let accent = visuals.selection.stroke.color;
    let canvas = canvas.shrink(4.);
    painter.rect_stroke(canvas, 7., (2., accent));
    let label = if supported {
        "Drop STL to import · millimetres"
    } else {
        "Drop an STL file to import"
    };
    let galley = painter.layout_no_wrap(
        label.into(),
        egui::FontId::proportional(16.),
        visuals.text_color(),
    );
    let card = egui::Rect::from_center_size(canvas.center(), galley.size() + egui::vec2(32., 24.));
    painter.rect(card, 8., visuals.window_fill(), (1., accent));
    painter.galley(
        card.center() - galley.size() * 0.5,
        galley,
        visuals.text_color(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obj_unit_conversion_and_default_are_explicit() {
        assert_eq!(ObjUnits::default(), ObjUnits::Millimetres);
        assert_eq!(ObjUnits::Millimetres.to_mm(), 1.);
        assert_eq!(ObjUnits::Inches.to_mm(), 25.4);
        let path = std::env::temp_dir().join(format!("plonk-unit-{}.obj", std::process::id()));
        std::fs::write(&path, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let mm = load_obj(&path, ObjUnits::default()).unwrap();
        let inches = load_obj(&path, ObjUnits::Inches).unwrap();
        std::fs::remove_file(path).unwrap();
        for (actual, expected) in inches.bounds().1.into_iter().zip([25.4, 25.4, 0.]) {
            assert!((actual - expected).abs() < 1e-5);
        }
        assert_eq!(mm.bounds().1, [1., 1., 0.]);
    }
    #[test]
    fn bounds_label_reports_each_axis_and_longest_dimension() {
        assert_eq!(bounds_label([-2., 1., 0.], [4., 5., 2.]), "X 6.00 × Y 4.00 × Z 2.00 mm · longest 6.00 mm");
        assert_eq!(bounds_label([0.; 3], [0.; 3]), "X 0.00 × Y 0.00 × Z 0.00 mm · longest 0.00 mm");
    }

    #[test]
    fn imports_into_current_scene_with_one_undo_and_round_trips_for_print() {
        let path = std::env::temp_dir().join(format!("plonk-drop-{}.STL", std::process::id()));
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [10., 12., 15.]).unwrap()]);
        let kernel = cad_occt::OcctKernel::default();
        let (bytes, _) = cad_io::prepare_stl(&doc, &kernel).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let batch = load(
            vec![path.clone(), path.with_extension("ufp"), path.clone()],
            remaining(&doc),
        );
        let (ids, status) = apply(batch, &mut doc, &mut Camera::default());
        std::fs::remove_file(path).unwrap();
        assert_eq!(ids.len(), 2, "{status}");
        assert_eq!(doc.bodies().len(), 3);
        assert!(doc.undo());
        assert_eq!(doc.bodies().len(), 1);
        assert!(doc.redo());
        let mut scene = Vec::new();
        cad_io::encode(&doc, &mut scene).unwrap();
        let saved = cad_io::decode(std::str::from_utf8(&scene).unwrap()).unwrap();
        let just_mesh = Document::from_bodies(vec![saved.bodies()[1]
            .moved(&cad_model::Motion::mirror(0, 0.))
            .unwrap()]);
        let evaluated = kernel.evaluate(&just_mesh.bodies()[0]);
        assert!(evaluated.as_ref().as_ref().unwrap().solid().is_err());
        let (_, verified) = cad_io::prepare_stl(&just_mesh, &kernel).unwrap();
        assert_eq!(verified.volume, 1800.);
        assert_eq!(cad_io::write_3mf(&just_mesh, &kernel).unwrap().objects, 1);
    }
}
