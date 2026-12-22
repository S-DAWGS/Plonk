//! The Surface Texture window, and the live preview of textured bodies.

use crate::{camera::Projection, display_mesh::DisplayMesh};
use cad_model::{
    texture::{self, Direction, Faces, Pattern},
    Body, BodyId, Document, FaceId, Motion, Tessellator, Texture,
};
use std::{collections::HashMap, rc::Rc};

/// Above this the preview is skipped, so dragging a slider stays smooth. The
/// export still gets the texture.
const PREVIEW_TRIANGLES: usize = 600_000;
/// Above this, a slider being dragged shows its result when it is let go.
const LIVE_TRIANGLES: usize = 100_000;

struct Preview {
    base: Rc<cad_model::Mesh>,
    texture: Texture,
    result: Result<(Rc<DisplayMesh>, usize, usize), String>,
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    hide_preview: bool,
    /// Settings being dragged, not yet an undo step.
    draft: Option<(BodyId, Texture)>,
    previews: HashMap<BodyId, Preview>,
}

impl Panel {
    fn current(&self, doc: &Document, id: BodyId) -> Option<Texture> {
        match &self.draft {
            Some((body, texture)) if *body == id => Some(texture.clone()),
            _ => doc.texture(id).cloned(),
        }
    }

    /// Swap textured bodies' meshes into this frame's picture. `turn` is how
    /// the shown bodies are tilted from the model (3D Print).
    pub fn preview(
        &mut self,
        projection: &mut Projection,
        shown: &[(BodyId, Body)],
        doc: &Document,
        kernel: &impl Tessellator,
        turn: Option<&Motion>,
    ) {
        self.previews.retain(|&id, _| doc.index_of(id).is_some());
        if self.hide_preview {
            return;
        }
        for body in &mut projection.bodies {
            let id = body.id;
            let Some(texture) = self.current(doc, id) else {
                self.previews.remove(&id);
                continue;
            };
            let Some((_, recipe)) = shown.iter().find(|(shown, _)| *shown == id) else {
                continue;
            };
            let base = kernel.shared_mesh(recipe);
            let stale = self
                .previews
                .get(&id)
                .is_none_or(|p| !Rc::ptr_eq(&p.base, &base) || p.texture != texture);
            let dragging = matches!(&self.draft, Some((body, _)) if *body == id);
            let heavy = self.previews.get(&id).is_some_and(|p| {
                p.result.as_ref().is_ok_and(|(_, triangles, _)| *triangles > LIVE_TRIANGLES)
            });
            if stale && !(dragging && heavy) {
                let result = build(&base, &texture, turn);
                self.previews.insert(
                    id,
                    Preview {
                        base,
                        texture,
                        result,
                    },
                );
            }
            if let Ok((mesh, _, _)) = &self.previews[&id].result {
                body.mesh = mesh.clone();
            }
        }
    }

    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        doc: &mut Document,
        kernel: &impl Tessellator,
        selected: &[BodyId],
        face: Option<(BodyId, FaceId)>,
    ) -> Option<String> {
        if !self.open {
            self.commit(doc);
            return None;
        }
        let mut open = true;
        let mut message = None;
        let target = face.map(|(id, _)| id).or(match selected {
            [one] => Some(*one),
            _ => None,
        });
        egui::Window::new("Surface Texture")
            .open(&mut open)
            .default_pos(egui::pos2(16., 90.))
            .default_width(280.)
            .resizable(false)
            .show(ctx, |ui| {
                let Some(id) = target.filter(|&id| doc.index_of(id).is_some()) else {
                    ui.label("Select one body to give its surface a print texture.");
                    return;
                };
                if self.draft.as_ref().is_some_and(|(body, _)| *body != id) {
                    self.commit(doc);
                }
                ui.strong(doc.body_info(id).name);
                if doc.is_body_locked(id) {
                    ui.label("This body is locked. Unlock it to change its texture.");
                    return;
                }
                let Some(mut texture) = self.current(doc, id) else {
                    ui.label("Textures are added to the printed mesh. The solid stays as it is.");
                    if ui.button("Add texture").clicked() {
                        doc.change_texture(id, Some(Texture::default()));
                        message = Some("Texture added to the side walls".into());
                    }
                    return;
                };
                let before = texture.clone();
                settings(ui, &mut texture);
                let mesh = kernel.shared_mesh(&doc.bodies()[doc.index_of(id).expect("checked")]);
                faces(ui, &mesh, &mut texture, face.filter(|(b, _)| *b == id));
                ui.separator();
                let mut show = !self.hide_preview;
                ui.checkbox(&mut show, "Show texture on screen");
                self.hide_preview = !show;
                match self.previews.get(&id).map(|p| &p.result) {
                    Some(Ok((_, triangles, lost))) => {
                        ui.weak(format!("{triangles} triangles when printed"));
                        if *lost > 0 {
                            ui.colored_label(
                                ui.visuals().warn_fg_color,
                                format!("{lost} picked face(s) are gone. Pick them again."),
                            );
                        }
                    }
                    Some(Err(error)) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    None => {}
                }
                ui.weak("Goes into STL, 3MF and slicing. STEP stays smooth.");
                if ui
                    .button("Add test pieces")
                    .on_hover_text("Five small upright plates from shallow to deep, to print and compare")
                    .clicked()
                {
                    self.commit(doc);
                    message = Some(match test_pieces(doc, &texture) {
                        Ok(()) => "Added five test pieces beside the model. Export them to print.".into(),
                        Err(error) => format!("Couldn't add test pieces: {error}"),
                    });
                }
                let remove = ui.button("Remove texture").clicked();
                if remove {
                    self.draft = None;
                    doc.change_texture(id, None);
                    message = Some("Texture removed".into());
                } else if texture != before {
                    self.draft = Some((id, texture));
                }
            });
        // One undo step per change: wait until the slider is let go.
        if !ctx.input(|i| i.pointer.any_down()) {
            self.commit(doc);
        }
        self.open = open;
        message
    }

    fn commit(&mut self, doc: &mut Document) {
        if let Some((id, texture)) = self.draft.take() {
            if texture.validate().is_ok() {
                doc.change_texture(id, Some(texture));
            }
        }
    }
}

/// Five plates beside the model with the same texture at rising depths, named
/// by depth, as one undo step.
fn test_pieces(doc: &mut Document, texture: &Texture) -> Result<(), &'static str> {
    let right = doc
        .bodies()
        .iter()
        .map(|b| b.bounds().1[0])
        .fold(0., f64::max);
    // Wide and tall enough to show a few repeats.
    let side = (texture.size * 4.).clamp(15., 40.);
    let depths = [0.5, 0.75, 1., 1.35, 1.75].map(|f| (texture.depth * f * 100.).round() / 100.);
    let plates = depths
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let x = right + 10. + i as f64 * (side + 6.);
            Body::new([x, 0., 0.], [side, 4., side])
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (id, depth) in doc.add_all(plates).into_iter().zip(depths) {
        let mut info = doc.body_info(id);
        info.name = format!("Test {depth} mm");
        doc.set_body_info(id, info);
        let texture = Texture {
            depth: depth.clamp(0.02, 5.),
            faces: Faces::Sides,
            ..texture.clone()
        };
        // Set without a step of its own: undoing the plates takes it along.
        doc.set_texture(id, Some(texture));
    }
    Ok(())
}

fn build(
    base: &cad_model::Mesh,
    texture: &Texture,
    turn: Option<&Motion>,
) -> Result<(Rc<DisplayMesh>, usize, usize), String> {
    if texture::estimate(base, texture) > PREVIEW_TRIANGLES {
        return Err("Too fine to preview. Export still tries it; a larger spacing shows here.".into());
    }
    let mut mesh = base.clone();
    if let Some(turn) = turn {
        mesh.vertices.iter_mut().for_each(|p| *p = turn.unmoved(*p));
    }
    let up = turn.map_or([0., 0., 1.], |turn| {
        let (tip, foot) = (turn.unmoved([0., 0., 1.]), turn.unmoved([0.; 3]));
        std::array::from_fn(|i| tip[i] - foot[i])
    });
    let mut out = texture::apply_up(&mesh, texture, up)?;
    if let Some(turn) = turn {
        out.mesh.vertices.iter_mut().for_each(|p| *p = turn.point(*p));
    }
    let triangles = out.mesh.triangles.len();
    Ok((
        Rc::new(DisplayMesh::new(&out.mesh)),
        triangles,
        out.lost_faces,
    ))
}

fn settings(ui: &mut egui::Ui, texture: &mut Texture) {
    let mut pattern = texture.pattern;
    egui::ComboBox::from_label("Pattern")
        .selected_text(pattern.label())
        .show_ui(ui, |ui| {
            for p in Pattern::ALL {
                ui.selectable_value(&mut pattern, p, p.label());
            }
        });
    if pattern != texture.pattern {
        let preset = Texture::preset(pattern);
        texture.pattern = pattern;
        (texture.depth, texture.size, texture.margin) = (preset.depth, preset.size, preset.margin);
    }
    ui.add(
        egui::Slider::new(&mut texture.depth, 0.05..=2.0)
            .text("Depth")
            .suffix(" mm"),
    );
    let spacing = if pattern == Pattern::Fuzzy {
        "Point spacing"
    } else {
        "Repeat size"
    };
    ui.add(
        egui::Slider::new(&mut texture.size, 0.3..=15.0)
            .logarithmic(true)
            .text(spacing)
            .suffix(" mm"),
    );
    ui.add(
        egui::Slider::new(&mut texture.margin, 0.0..=5.0)
            .text("Smooth edge")
            .suffix(" mm"),
    )
    .on_hover_text("A flat band kept along the border of the texture, so edges and fits stay crisp");
    egui::ComboBox::from_label("Direction")
        .selected_text(texture.direction.label())
        .show_ui(ui, |ui| {
            for d in Direction::ALL {
                ui.selectable_value(&mut texture.direction, d, d.label());
            }
        });
    if matches!(pattern, Pattern::Fuzzy | Pattern::Leather) {
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut texture.seed));
            ui.label("Random layout");
        });
    } else {
        ui.add(
            egui::Slider::new(&mut texture.angle, 0.0..=90.0)
                .text("Angle")
                .suffix("°"),
        );
    }
}

fn faces(
    ui: &mut egui::Ui,
    mesh: &cad_model::Mesh,
    texture: &mut Texture,
    face: Option<(BodyId, FaceId)>,
) {
    let mut choice = texture.faces.clone();
    egui::ComboBox::from_label("Where")
        .selected_text(choice.label())
        .show_ui(ui, |ui| {
            for f in [Faces::Sides, Faces::Outside, Faces::NotBottom, Faces::All, Faces::Top] {
                let label = f.label();
                ui.selectable_value(&mut choice, f, label);
            }
            if ui
                .selectable_label(matches!(choice, Faces::Picked(_)), "Picked faces")
                .clicked()
                && !matches!(choice, Faces::Picked(_))
            {
                choice = Faces::Picked(Vec::new());
            }
        });
    texture.faces = choice;
    let Faces::Picked(marks) = &mut texture.faces else {
        return;
    };
    ui.weak("Press 3 for Face mode, click a face, then add it.");
    let picked = face.and_then(|(_, face)| mark_of(mesh, face));
    ui.horizontal(|ui| {
        let add = ui.add_enabled(picked.is_some(), egui::Button::new("Add this face"));
        if add.clicked() {
            if let Some(mark) = picked {
                if !marks.contains(&mark) {
                    marks.push(mark);
                }
            }
        }
        if ui
            .add_enabled(!marks.is_empty(), egui::Button::new("Clear"))
            .clicked()
        {
            marks.clear();
        }
    });
    ui.label(format!("{} face(s) picked", marks.len()));
}

/// A mark in the middle of one of the face's largest triangles.
fn mark_of(mesh: &cad_model::Mesh, face: FaceId) -> Option<texture::FaceMark> {
    let area = |t: &[usize; 3]| {
        let [a, b, c] = t.map(|i| mesh.vertices[i]);
        let u: [f64; 3] = std::array::from_fn(|i| b[i] - a[i]);
        let v: [f64; 3] = std::array::from_fn(|i| c[i] - a[i]);
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    };
    let size = |n: [f64; 3]| n.iter().map(|x| x * x).sum::<f64>();
    let triangle = mesh
        .triangles
        .iter()
        .zip(&mesh.triangle_faces)
        .filter(|(_, f)| **f == face)
        .map(|(t, _)| t)
        .max_by(|a, b| size(area(a)).total_cmp(&size(area(b))))?;
    let middle = std::array::from_fn(|i| triangle.iter().map(|&v| mesh.vertices[v][i]).sum::<f64>() / 3.);
    Some(texture::mark_at(mesh, middle, area(triangle)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::BoxKernel;

    #[test]
    fn marking_a_face_picks_that_face_again() {
        let mesh = BoxKernel.tessellate(&Body::new([0.; 3], [10., 20., 30.]).unwrap());
        for face in 0..6 {
            let mark = mark_of(&mesh, FaceId(face)).unwrap();
            let (on, lost) = texture::chosen(&mesh, &Faces::Picked(vec![mark]));
            assert_eq!(lost, 0);
            for (triangle, on) in on.iter().enumerate() {
                assert_eq!(*on, mesh.triangle_faces[triangle] == FaceId(face));
            }
        }
    }

    #[test]
    fn a_knurled_knob_with_a_hole_exports_as_a_closed_solid() {
        let kernel = crate::test_engine::kernel();
        let profile = cad_model::Profile {
            curves: vec![cad_model::Curve::Circle {
                centre: [0.; 3],
                normal: [0., 0., 1.],
                radius: 10.,
            }],
            normal: [0., 0., 1.],
        };
        let knob = Body::extrude_profile(profile, 12.)
            .unwrap()
        .with_feature(cad_model::Feature::Hole {
            centre: [0., 0., 12.],
            direction: [0., 0., -1.],
            diameter: 6.,
        })
        .unwrap();
        for pattern in Pattern::ALL {
            let mut doc = Document::from_bodies(vec![knob.clone()]);
            let id = doc.id_at(0).unwrap();
            doc.set_texture(id, Some(Texture::preset(pattern)));
            let (_, check) = cad_io::prepare_stl(&doc, &kernel)
                .unwrap_or_else(|error| panic!("{pattern:?}: {error}"));
            assert!(check.closed && check.oriented, "{pattern:?}");
        }
    }

    #[test]
    fn test_pieces_step_up_in_depth_and_undo_together() {
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [10.; 3]).unwrap()]);
        test_pieces(&mut doc, &Texture::default()).unwrap();
        assert_eq!(doc.bodies().len(), 6);
        let depths: Vec<f64> = doc.ids().skip(1).map(|id| doc.texture(id).unwrap().depth).collect();
        assert!(depths.windows(2).all(|d| d[0] < d[1]), "{depths:?}");
        assert!(doc.bodies()[1].bounds().0[0] >= 20.);
        assert!(doc.undo());
        assert_eq!(doc.bodies().len(), 1);
    }

    #[test]
    fn the_preview_is_skipped_when_too_fine() {
        let mesh = BoxKernel.tessellate(&Body::new([0.; 3], [200.; 3]).unwrap());
        let fine = Texture {
            size: 0.3,
            faces: Faces::All,
            ..Texture::default()
        };
        assert!(build(&mesh, &fine, None).is_err());
        assert!(build(&mesh, &Texture::default(), None).is_err());
        let small = BoxKernel.tessellate(&Body::new([0.; 3], [10.; 3]).unwrap());
        assert!(build(&small, &Texture::default(), None).unwrap().1 > 12);
    }
}
