//! Enclosure tools panel: screw bosses, lid holes, a lid lip, vents and cable
//! cut-outs, added to the selected body in one click (and one undo step each).
//!
//! The geometry lives in `cad_fit::enclosure`; this module picks the face, fills
//! in sensible sizes and applies the result.
#[path = "box_links.rs"]
mod box_links;

use cad_fit::enclosure::{
    self, Boss, Cutout, FacePlane, Fastening, Screw, SnapFit, PLA_STRAIN_LIMIT_PCT,
};
use cad_fit::Allowance;
use cad_model::{Body, BodyId, Document, FaceId, Feature, Tessellator};
use cad_occt::OcctKernel;
use egui::{Color32, RichText};
use glam::DVec3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Where {
    Centre,
    Corners,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Opening {
    UsbC,
    Round,
    Rectangle,
}

pub struct EnclosurePanel {
    pub open: bool,
    screw: Screw,
    fastening: Fastening,
    /// Post height; `None` means "up to the top of the body".
    height: Option<f64>,
    place: Where,
    /// Also drill clearance holes in this body (the lid).
    lid: Option<BodyId>,
    lip_width: f64,
    lip_depth: f64,
    vent_count: usize,
    vent_width: f64,
    vent_length: f64,
    snap: SnapFit,
    opening: Opening,
    round: f64,
    rectangle: [f64; 2],
    /// Where the opening sits, from the face's middle (mm along its u and v).
    offset: [f64; 2],
    /// How deep cuts go; `None` means the wall's thickness.
    depth: Option<f64>,
    message: Option<Result<String, String>>,
    board_links: box_links::Panel,
}

impl Default for EnclosurePanel {
    fn default() -> Self {
        Self {
            open: false,
            screw: Screw::M3,
            fastening: Fastening::HeatSetInsert,
            height: None,
            place: Where::Corners,
            lid: None,
            lip_width: 1.2,
            lip_depth: 2.,
            vent_count: 5,
            vent_width: 2.,
            vent_length: 12.,
            snap: SnapFit::default(),
            opening: Opening::UsbC,
            round: 6.,
            rectangle: [10., 5.],
            offset: [0., 0.],
            depth: None,
            message: None,
            board_links: box_links::Panel::default(),
        }
    }
}

/// The chosen flat face, ready to build on.
struct Target {
    body: BodyId,
    face: FacePlane,
    /// How far the body reaches out along the face's normal (for boss height).
    reach: f64,
    /// The body's wall thickness if it's a shelled box, else 2 mm.
    wall: f64,
}

impl EnclosurePanel {
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        selected_face: Option<(BodyId, FaceId)>,
        kernel: &OcctKernel,
        allowance: Allowance,
        material: &str,
    ) {
        ui.heading("Enclosure tools");
        let target = selected_face.and_then(|(body, face)| target(doc, kernel, body, face));
        let name = |id: BodyId| doc.body_info(id).name;
        match &target {
            Some(t) => {
                let size = [2. * t.face.half[0], 2. * t.face.half[1]];
                ui.label(format!(
                    "{} · flat face {:.1} × {:.1} mm",
                    name(t.body),
                    size[0],
                    size[1]
                ));
            }
            None => {
                ui.label(RichText::new("Pick a flat face (Face selection, key 3): the floor for bosses, a wall for vents and openings.").weak());
            }
        }
        // Changes are collected while the panel is drawn and applied at the end.
        let mut apply: Option<(BodyId, Result<Vec<Feature>, String>, String)> = None;
        let mut lid_holes: Option<(BodyId, Result<Vec<Feature>, String>)> = None;

        egui::CollapsingHeader::new("Screw bosses")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for screw in Screw::ALL {
                        ui.selectable_value(&mut self.screw, screw, screw.label());
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    for fastening in Fastening::ALL {
                        ui.selectable_value(&mut self.fastening, fastening, fastening.label());
                    }
                });
                let reach = target.as_ref().map_or(10., |t| t.reach);
                let mut height = self.height.unwrap_or(reach);
                ui.horizontal(|ui| {
                    ui.label("Height");
                    if ui
                        .add(
                            egui::DragValue::new(&mut height)
                                .speed(0.1)
                                .suffix(" mm")
                                .clamp_range(1.0..=200.0),
                        )
                        .changed()
                    {
                        self.height = Some(height);
                    }
                    if self.height.is_some() && ui.small_button("To the top").clicked() {
                        self.height = None;
                        height = reach;
                    }
                });
                let boss = Boss {
                    screw: self.screw,
                    fastening: self.fastening,
                    height,
                };
                let (hole, depth) = boss.hole(allowance);
                ui.label(
                    RichText::new(format!(
                        "Post Ø{:.1} · hole Ø{hole:.1}, {depth:.1} mm deep",
                        boss.outside(allowance)
                    ))
                    .weak(),
                );
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.place, Where::Corners, "4 corners");
                    ui.selectable_value(&mut self.place, Where::Centre, "Centre");
                });
                let others: Vec<BodyId> = doc
                    .ids()
                    .filter(|id| Some(*id) != target.as_ref().map(|t| t.body))
                    .collect();
                ui.horizontal(|ui| {
                    ui.label("Drill lid");
                    egui::ComboBox::from_id_source("enclosure lid holes")
                        .selected_text(self.lid.map_or("No".to_string(), name))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.lid, None, "No");
                            for id in &others {
                                ui.selectable_value(&mut self.lid, Some(*id), name(*id));
                            }
                        });
                });
                if let Some(t) = target.as_ref() {
                    if ui.button("Add bosses").clicked() {
                        let inset = boss.outside(allowance) / 2. + 1.;
                        let spots = match self.place {
                            Where::Corners => t.face.corners(inset),
                            Where::Centre => vec![[0., 0.]],
                        };
                        let count = spots.len();
                        apply = Some((
                            t.body,
                            enclosure::bosses(&t.face, &spots, &boss, allowance),
                            format!(
                                "Added {count} {} boss{}",
                                self.screw.label(),
                                if count == 1 { "" } else { "es" }
                            ),
                        ));
                        // Lid holes right above each post.
                        if let Some(lid) = self.lid.filter(|id| doc.index_of(*id).is_some()) {
                            let n = DVec3::from_array(t.face.normal);
                            let tops: Vec<_> = spots
                                .iter()
                                .map(|s| (DVec3::from_array(t.face.at(*s)) + n * height).to_array())
                                .collect();
                            let holes =
                                enclosure::lid_holes(&tops, t.face.normal, self.screw, allowance);
                            lid_holes = Some((lid, holes));
                        }
                    }
                }
            });

        egui::CollapsingHeader::new("Lid lip").show(ui, |ui| {
            ui.label(RichText::new(format!(
                "A rim under the lid that drops inside the box, {:.2} mm from the walls ({material}).",
                enclosure::lip_gap(allowance)
            )).weak());
            ui.horizontal(|ui| {
                ui.label("Width");
                ui.add(egui::DragValue::new(&mut self.lip_width).speed(0.05).suffix(" mm").clamp_range(0.6..=5.0));
                ui.label("Depth");
                ui.add(egui::DragValue::new(&mut self.lip_depth).speed(0.05).suffix(" mm").clamp_range(0.5..=10.0));
            });
            let lid = self.lid;
            let base = target.as_ref().map(|t| t.body);
            match (base, lid) {
                (Some(base), Some(lid)) if base != lid => {
                    if ui.button(format!("Add lip to {}", name(lid))).clicked() {
                        let bodies = (body(doc, base), body(doc, lid));
                        let feature = enclosure::lip(&bodies.0, &bodies.1, self.lip_width, self.lip_depth, allowance);
                        apply = Some((lid, feature.map(|f| vec![f]), "Added a lid lip".into()));
                    }
                }
                _ => {
                    ui.label(RichText::new("Pick a face on the box, and choose the lid under Drill lid.").weak());
                }
            }
        });

        let wall = target.as_ref().map_or(2., |t| t.wall);
        let depth = self.depth.unwrap_or(wall);
        egui::CollapsingHeader::new("Vents").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Slots");
                ui.add(egui::DragValue::new(&mut self.vent_count).clamp_range(1..=40));
                ui.label("Width");
                ui.add(
                    egui::DragValue::new(&mut self.vent_width)
                        .speed(0.05)
                        .suffix(" mm")
                        .clamp_range(0.5..=20.0),
                );
            });
            ui.horizontal(|ui| {
                ui.label("Length");
                ui.add(
                    egui::DragValue::new(&mut self.vent_length)
                        .speed(0.1)
                        .suffix(" mm")
                        .clamp_range(1.0..=200.0),
                );
            });
            if let Some(t) = target.as_ref() {
                if ui.button("Cut vents").clicked() {
                    let cut = enclosure::vents(
                        &t.face,
                        self.vent_count,
                        self.vent_width,
                        self.vent_length,
                        depth,
                    );
                    apply = Some((t.body, cut, format!("Cut {} vent slots", self.vent_count)));
                }
            }
        });

        egui::CollapsingHeader::new("Snap-fit clip").show(ui, |ui| {
            ui.label(RichText::new("A cantilever hook standing off the picked wall, to catch a lid.").weak());
            ui.horizontal(|ui| {
                for (label, value, low) in [
                    ("Length", &mut self.snap.length, 3.0),
                    ("Thick", &mut self.snap.thickness, 0.4),
                    ("Width", &mut self.snap.width, 1.0),
                    ("Hook", &mut self.snap.hook, 0.2),
                ] {
                    ui.label(label);
                    ui.add(egui::DragValue::new(value).speed(0.05).suffix(" mm").clamp_range(low..=50.0));
                }
            });
            let strain = self.snap.strain_percent();
            let text = format!("Bending strain at full deflection: {strain:.1}% (ε = 1.5·t·h / L²)");
            if self.snap.too_strained() {
                ui.colored_label(
                    Color32::from_rgb(255, 191, 0),
                    format!("{text}. Above {PLA_STRAIN_LIMIT_PCT:.0}% PLA may crack: make it longer or thinner, or the hook smaller."),
                );
            } else {
                ui.label(RichText::new(text).weak());
            }
            if let Some(t) = target.as_ref() {
                if ui.button("Add clip").clicked() {
                    apply = Some((t.body, enclosure::snap_fit(&t.face, self.offset, &self.snap), "Added a snap-fit clip".into()));
                }
            }
        });

        egui::CollapsingHeader::new("Cable openings").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.opening, Opening::UsbC, "USB-C");
                ui.selectable_value(&mut self.opening, Opening::Round, "Round");
                ui.selectable_value(&mut self.opening, Opening::Rectangle, "Rectangle");
            });
            let shape = match self.opening {
                Opening::UsbC => {
                    ui.label(
                        RichText::new(
                            "12.5 × 7 mm: room for the cable's plug, not just the socket.",
                        )
                        .weak(),
                    );
                    Cutout::UsbC
                }
                Opening::Round => {
                    ui.horizontal(|ui| {
                        ui.label("Ø");
                        ui.add(
                            egui::DragValue::new(&mut self.round)
                                .speed(0.1)
                                .suffix(" mm")
                                .clamp_range(0.5..=100.0),
                        );
                    });
                    Cutout::Round {
                        diameter: self.round,
                    }
                }
                Opening::Rectangle => {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut self.rectangle[0])
                                .speed(0.1)
                                .suffix(" mm")
                                .clamp_range(0.5..=200.0),
                        );
                        ui.label("×");
                        ui.add(
                            egui::DragValue::new(&mut self.rectangle[1])
                                .speed(0.1)
                                .suffix(" mm")
                                .clamp_range(0.5..=200.0),
                        );
                    });
                    Cutout::Rectangle {
                        width: self.rectangle[0],
                        height: self.rectangle[1],
                    }
                }
            };
            ui.horizontal(|ui| {
                ui.label("Offset");
                ui.add(
                    egui::DragValue::new(&mut self.offset[0])
                        .speed(0.1)
                        .suffix(" mm"),
                );
                ui.add(
                    egui::DragValue::new(&mut self.offset[1])
                        .speed(0.1)
                        .suffix(" mm"),
                );
            });
            if let Some(t) = target.as_ref() {
                if ui.button("Cut opening").clicked() {
                    let cut = enclosure::cutout(&t.face, self.offset, shape, depth);
                    apply = Some((t.body, cut.map(|f| vec![f]), "Cut a cable opening".into()));
                }
            }
        });

        let mut cut_depth = depth;
        ui.horizontal(|ui| {
            ui.label("Cut depth");
            if ui
                .add(
                    egui::DragValue::new(&mut cut_depth)
                        .speed(0.05)
                        .suffix(" mm")
                        .clamp_range(0.2..=50.0),
                )
                .changed()
            {
                self.depth = Some(cut_depth);
            }
            if self.depth.is_some()
                && ui
                    .small_button("Wall")
                    .on_hover_text("Back to the wall's thickness")
                    .clicked()
            {
                self.depth = None;
            }
        });

        if let Some((id, features, done)) = apply {
            let mut result = apply_features(doc, kernel, id, features, &done);
            if let (Ok(_), Some((lid, holes))) = (&result, lid_holes) {
                result = apply_features(doc, kernel, lid, holes, "the lid holes")
                    .map(|_| format!("{done}, and drilled the lid to match"));
            }
            self.message = Some(result);
        }
        if let Some(result) = self.board_links.ui(
            ui,
            doc,
            kernel,
            target.as_ref(),
            Boss {
                screw: self.screw,
                fastening: self.fastening,
                height: 0.,
            },
            allowance,
            self.depth,
        ) {
            self.message = Some(result);
        }
        match &self.message {
            Some(Ok(done)) => {
                ui.label(RichText::new(done).color(Color32::from_rgb(140, 220, 150)));
            }
            Some(Err(problem)) => {
                ui.colored_label(Color32::LIGHT_RED, problem);
            }
            None => {}
        }
    }
}

fn body(doc: &Document, id: BodyId) -> Body {
    doc.bodies()[doc.index_of(id).expect("live body")].clone()
}

/// Add `features` to body `id` as one undo step, if the kernel can build it.
fn apply_features(
    doc: &mut Document,
    kernel: &OcctKernel,
    id: BodyId,
    features: Result<Vec<Feature>, String>,
    what: &str,
) -> Result<String, String> {
    let mut changed = body(doc, id);
    for feature in features? {
        changed = changed.with_feature(feature).map_err(str::to_owned)?;
    }
    kernel
        .evaluate(&changed)
        .as_ref()
        .as_ref()
        .map_err(|e| format!("Couldn't add {what}: {e}"))?;
    doc.modify(id, changed).map_err(str::to_owned)?;
    Ok(what.to_string())
}

/// The selected face as a [`Target`], if it's flat.
fn target(doc: &Document, kernel: &OcctKernel, body: BodyId, face: FaceId) -> Option<Target> {
    let shape = &doc.bodies()[doc.index_of(body)?];
    let evaluated = kernel.evaluate(shape);
    let solid = evaluated.as_ref().as_ref().ok()?;
    let plane = solid.mesh.planes.get(face.0).copied().flatten()?;
    let face = FacePlane::of(&solid.mesh.mesh, face, plane.normal)?;
    let n = DVec3::from_array(face.normal);
    let centre = DVec3::from_array(face.centre);
    let mesh = kernel.shared_mesh(shape);
    let reach = mesh
        .vertices
        .iter()
        .map(|p| (DVec3::from_array(*p) - centre).dot(n))
        .fold(0., f64::max);
    let wall = shape
        .features()
        .iter()
        .find_map(|f| match f {
            Feature::Shell { thickness, .. } => Some(*thickness),
            _ => None,
        })
        .unwrap_or(2.);
    Some(Target {
        body,
        face,
        reach,
        wall,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The demo base's inside floor, found the way a click would find it.
    fn floor(doc: &Document, kernel: &OcctKernel) -> (BodyId, FaceId) {
        let base = doc.id_at(0).unwrap();
        let evaluated = kernel.evaluate(&doc.bodies()[0]);
        let solid = evaluated.as_ref().as_ref().unwrap();
        let face = solid
            .mesh
            .planes
            .iter()
            .position(|p| {
                p.is_some_and(|p| {
                    p.normal[2] > 0.99 && (p.origin[2] - 1.).abs() < 1.01 && p.origin[2] < 3.
                })
            })
            .unwrap();
        (base, FaceId(face))
    }

    #[test]
    fn bosses_and_lid_holes_go_in_as_undoable_steps() {
        let kernel = OcctKernel::default();
        let (mut doc, _) = cad_fit::demo::switch_enclosure();
        let (base, face) = floor(&doc, &kernel);
        let t = target(&doc, &kernel, base, face).expect("the floor is flat");
        assert_eq!((t.wall, t.face.normal), (2., [0., 0., 1.]));
        // From the floor (z = 2) up to the rim (z = 25).
        assert!((t.reach - 23.).abs() < 1e-6, "{}", t.reach);

        let allowance = Allowance::default();
        let boss = Boss {
            screw: Screw::M3,
            fastening: Fastening::SelfTap,
            height: t.reach,
        };
        let spots = t.face.corners(boss.outside(allowance) / 2. + 1.);
        let before = doc.history_depth();
        apply_features(
            &mut doc,
            &kernel,
            base,
            enclosure::bosses(&t.face, &spots, &boss, allowance),
            "bosses",
        )
        .unwrap();
        let lid = doc.id_at(1).unwrap();
        let tops: Vec<_> = spots
            .iter()
            .map(|s| {
                let p = t.face.at(*s);
                [p[0], p[1], p[2] + t.reach]
            })
            .collect();
        apply_features(
            &mut doc,
            &kernel,
            lid,
            enclosure::lid_holes(&tops, t.face.normal, Screw::M3, allowance),
            "holes",
        )
        .unwrap();
        assert_eq!(doc.history_depth(), before + 2);
        assert_eq!(
            doc.bodies()[0].features().len(),
            cad_fit::demo::switch_enclosure().0.bodies()[0]
                .features()
                .len()
                + 8
        );

        // Something the kernel can't build leaves the body alone.
        let bad = apply_features(&mut doc, &kernel, base, Err("nope".into()), "x");
        assert!(bad.is_err());
        assert_eq!(doc.history_depth(), before + 2);
        doc.undo();
        doc.undo();
        assert_eq!(
            doc.bodies()[0],
            cad_fit::demo::switch_enclosure().0.bodies()[0]
        );
    }

    #[test]
    fn a_snap_clip_is_one_undo_step() {
        let kernel = OcctKernel::default();
        let (mut doc, _) = cad_fit::demo::switch_enclosure();
        let (base, face) = floor(&doc, &kernel);
        let t = target(&doc, &kernel, base, face).unwrap();
        let before = doc.history_depth();
        apply_features(
            &mut doc,
            &kernel,
            base,
            enclosure::snap_fit(&t.face, [0., 0.], &SnapFit::default()),
            "clip",
        )
        .unwrap();
        assert_eq!(doc.history_depth(), before + 1);
        doc.undo();
        assert_eq!(
            doc.bodies()[0],
            cad_fit::demo::switch_enclosure().0.bodies()[0]
        );
    }
}
