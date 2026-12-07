//! Shared by Finder drops and File → Import STL.
use crate::camera::Camera;
use cad_model::{Body, BodyId, Document, MAX_SCENE_MESH_TRIANGLES};
use std::path::{Path, PathBuf};

pub const MAX_FILES: usize = 16;

pub fn is_stl(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("stl"))
}

pub fn import(
    paths: Vec<PathBuf>,
    doc: &mut Document,
    camera: &mut Camera,
) -> (Vec<BodyId>, String) {
    if paths.len() > MAX_FILES {
        return (
            Vec::new(),
            "Import no more than 16 STL files at a time.".into(),
        );
    }
    let count = |body: &Body| match body {
        Body::ImportedMesh { facets, .. } => facets.triangles().len(),
        _ => 0,
    };
    let mut remaining =
        MAX_SCENE_MESH_TRIANGLES.saturating_sub(doc.bodies().iter().map(count).sum());
    let mut errors = Vec::new();
    let mut bodies = Vec::new();
    let mut names = Vec::new();
    let mut open_meshes = 0;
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
            errors.push(format!("{name}: choose an STL file"));
            continue;
        }
        match cad_io::import_stl(&path) {
            Ok(body) if count(&body) <= remaining => {
                remaining -= count(&body);
                if matches!(&body, Body::ImportedMesh { facets, .. } if !facets.printable()) {
                    open_meshes += 1;
                }
                bodies.push(body);
                names.push(name);
            }
            Ok(_) => errors.push(format!(
                "{name}: scene mesh limit reached (500,000 triangles)"
            )),
            Err(e) => errors.push(format!("{name}: {e}")),
        }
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
    fn imports_into_current_scene_with_one_undo_and_round_trips_for_print() {
        let path = std::env::temp_dir().join(format!("plonk-drop-{}.STL", std::process::id()));
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [10., 12., 15.]).unwrap()]);
        let kernel = cad_occt::OcctKernel::default();
        let (bytes, _) = cad_io::prepare_stl(&doc, &kernel).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let (ids, status) = import(
            vec![path.clone(), path.with_extension("ufp"), path.clone()],
            &mut doc,
            &mut Camera::default(),
        );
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
