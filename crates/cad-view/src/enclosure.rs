//! Enclosure tools panel: screw bosses, lid holes, a lid lip, vents, mounting
//! slots and cable cut-outs. Each click makes one undoable edit.
//!
//! The geometry lives in `cad_fit::enclosure`; this module picks the face, fills
//! in sensible sizes and applies the result.
#[path = "box_links.rs"]
mod box_links;
mod nut_pocket;

use cad_fit::enclosure::{
    self, Boss, Cutout, FacePlane, Fastening, Port, Screw, SlotDirection, SnapFit, PLA_STRAIN_LIMIT_PCT,
};
use cad_fit::Allowance;
use cad_model::{Body, BodyId, Document, FaceId, Feature, Tessellator};
use cad_occt::OcctKernel;
use cad_plop::Plop;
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
    slot_width: f64,
    slot_length: f64,
    slot_offset: [f64; 2],
    slot_direction: SlotDirection,
    snap: SnapFit,
    opening: Opening,
    port: Port,
    port_clearance: f64,
    port_rotated: bool,
    round: f64,
    rectangle: [f64; 2],
    connector: String,
    /// Where the opening sits, from the face's middle (mm along its u and v).
    offset: [f64; 2],
    /// How deep cuts go; `None` means the wall's thickness.
    depth: Option<f64>,
    message: Option<Result<String, String>>,
    board_links: box_links::Panel,
    nut_pocket: nut_pocket::Panel,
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
            slot_width: 4.,
            slot_length: 12.,
            slot_offset: [0., 0.],
            slot_direction: SlotDirection::Horizontal,
            snap: SnapFit::default(),
            opening: Opening::UsbC,
            port: Port::UsbC,
            port_clearance: 0.3,
            port_rotated: false,
            round: 6.,
            rectangle: [10., 5.],
            connector: "JST_PH_2".into(),
            offset: [0., 0.],
            depth: None,
            message: None,
            board_links: box_links::Panel::default(),
            nut_pocket: nut_pocket::Panel::default(),
        }
    }
}

/// Smallest per-side margin between centred rectangular sizes. Negative means
/// the footprint is too large on at least one axis.
fn opening_clearance(footprint: [f64; 2], opening: [f64; 2]) -> Option<f64> {
    if footprint.iter().chain(opening.iter()).any(|v| !v.is_finite() || *v <= 0.) {
        return None;
    }
    Some(((opening[0] - footprint[0]) / 2.).min((opening[1] - footprint[1]) / 2.))
}

#[cfg(test)]
mod connector_fit_tests {
    use super::opening_clearance;

    #[test]
    fn connector_fit_reports_exact_fit_clearance_and_interference() {
        assert_eq!(opening_clearance([7., 5.], [7., 5.]), Some(0.));
        assert_eq!(opening_clearance([7., 5.], [9., 7.]), Some(1.));
        assert_eq!(opening_clearance([7., 5.], [9., 4.]), Some(-0.5));
    }

    #[test]
    fn connector_fit_rejects_invalid_dimensions() {
        assert_eq!(opening_clearance([0., 5.], [9., 7.]), None);
        assert_eq!(opening_clearance([7., 5.], [f64::NAN, 7.]), None);
        assert_eq!(opening_clearance([7., 5.], [f64::INFINITY, 7.]), None);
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
        crate::units::section_header(ui, "Enclosure Tools");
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
        let mut add_bosses = None;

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
                        add_bosses = Some((t, spots, boss));
                    }
                }
            });

        crate::calm::advanced(ui, "enc-lip", |ui| {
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

        crate::calm::advanced(ui, "enc-slot", |ui| {
            egui::CollapsingHeader::new("Mounting slot").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Width");
                    ui.add(
                        egui::DragValue::new(&mut self.slot_width)
                            .speed(0.05)
                            .suffix(" mm")
                            .clamp_range(0.5..=200.0),
                    );
                    ui.label("Overall length");
                    ui.add(
                        egui::DragValue::new(&mut self.slot_length)
                            .speed(0.1)
                            .suffix(" mm")
                            .clamp_range(0.5..=200.0),
                    );
                });
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.slot_direction,
                        SlotDirection::Horizontal,
                        "Horizontal",
                    );
                    ui.selectable_value(
                        &mut self.slot_direction,
                        SlotDirection::Vertical,
                        "Vertical",
                    );
                });
                ui.label("Offset from face centre");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut self.slot_offset[0])
                            .speed(0.1)
                            .prefix("Horizontal ")
                            .suffix(" mm"),
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.slot_offset[1])
                            .speed(0.1)
                            .prefix("Vertical ")
                            .suffix(" mm"),
                    );
                });
                if let Some(t) = target.as_ref() {
                    if ui.button("Cut mounting slot").clicked() {
                        let cut = enclosure::mounting_slot(
                            &t.face,
                            self.slot_offset,
                            self.slot_width,
                            self.slot_length,
                            self.slot_direction,
                            depth,
                        );
                        apply = Some((t.body, cut.map(|f| vec![f]), "Cut a mounting slot".into()));
                    }
                }
            });
        });
        crate::calm::advanced(ui, "enc-snap", |ui| {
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

        egui::CollapsingHeader::new("Connector fit").show(ui, |ui| {
            ui.label(RichText::new("Compare a library connector's board courtyard with the rectangular opening.").weak());
            egui::ComboBox::from_id_source("enclosure_connector")
                .selected_text(cad_pcb::library::PARTS.iter().find(|p| p.id == self.connector).map_or("Choose connector", |p| p.title))
                .show_ui(ui, |ui| {
                    for part in cad_pcb::library::PARTS.iter().filter(|p| p.category == cad_pcb::library::Category::Connectors) {
                        ui.selectable_value(&mut self.connector, part.id.to_string(), part.title);
                    }
                });
            if let Some(fp) = cad_pcb::library::part(&self.connector, "J1", [0., 0.], 0.) {
                if let Some((lo, hi)) = fp.bounds() {
                    let footprint = [hi[0] - lo[0], hi[1] - lo[1]];
                    if let Some(clearance) = opening_clearance(footprint, self.rectangle) {
                        if clearance >= 0. {
                            ui.label(format!("Footprint {:.2} × {:.2} mm · opening {:.2} × {:.2} mm · {:.2} mm clearance per side", footprint[0], footprint[1], self.rectangle[0], self.rectangle[1], clearance));
                        } else {
                            ui.colored_label(Color32::LIGHT_RED, format!("Interference: footprint {:.2} × {:.2} mm exceeds opening {:.2} × {:.2} mm by up to {:.2} mm per side", footprint[0], footprint[1], self.rectangle[0], self.rectangle[1], -clearance));
                        }
                    } else {
                        ui.colored_label(Color32::LIGHT_RED, "Enter positive dimensions for both sizes.");
                    }
                } else {
                    ui.label("This connector has no footprint bounds.");
                }
            }
        });

        egui::CollapsingHeader::new("Port cutout").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for port in Port::ALL {
                    ui.selectable_value(&mut self.port, port, port.label());
                }
            });
            ui.horizontal(|ui| {
                ui.label("Clearance");
                ui.add(
                    egui::DragValue::new(&mut self.port_clearance)
                        .speed(0.02)
                        .suffix(" mm")
                        .clamp_range(0.0..=2.0),
                );
                ui.checkbox(&mut self.port_rotated, "Rotate 90°");
            });
            let (w, h, _) = enclosure::port_outline(self.port, self.port_clearance, self.port_rotated);
            ui.label(RichText::new(format!("Opening {w:.2} × {h:.2} mm, at the offset below.")).weak());
            ui.horizontal(|ui| {
                ui.label("Offset");
                ui.add(egui::DragValue::new(&mut self.offset[0]).speed(0.1).suffix(" mm"));
                ui.add(egui::DragValue::new(&mut self.offset[1]).speed(0.1).suffix(" mm"));
            });
            if let Some(t) = target.as_ref() {
                if ui.button("Cut port").clicked() {
                    let cut = enclosure::port_cutout(
                        &t.face,
                        self.offset,
                        self.port,
                        self.port_clearance,
                        self.port_rotated,
                        depth,
                    );
                    apply = Some((
                        t.body,
                        cut.map(|f| vec![f]),
                        format!("Cut a {} port", self.port.label()),
                    ));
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

        if let Some((t, spots, boss)) = add_bosses {
            self.message = Some(apply_bosses(doc, kernel, t, &spots, &boss, allowance, self.lid));
        } else if let Some((id, features, done)) = apply {
            self.message = Some(apply_features(doc, kernel, id, features, &done));
        }
        if let Some(result) = self.nut_pocket.ui(ui, doc, target.as_ref(), kernel, allowance) {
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

fn apply_bosses(
    doc: &mut Document,
    kernel: &OcctKernel,
    target: &Target,
    spots: &[[f64; 2]],
    boss: &Boss,
    allowance: Allowance,
    lid: Option<BodyId>,
) -> Result<String, String> {
    if lid == Some(target.body) {
        return Err("Choose a different body for the lid".into());
    }
    let features = enclosure::bosses(&target.face, spots, boss, allowance)?;
    let base = build_with_features(doc, kernel, target.body, features, "the bosses")?;
    let mut changes = vec![(target.body, base)];
    let mut done = format!(
        "Added {} {} boss{}",
        spots.len(),
        boss.screw.label(),
        if spots.len() == 1 { "" } else { "es" }
    );
    if let Some(lid) = lid {
        let n = DVec3::from_array(target.face.normal);
        let tops: Vec<_> = spots
            .iter()
            .map(|s| (DVec3::from_array(target.face.at(*s)) + n * boss.height).to_array())
            .collect();
        let holes = enclosure::lid_holes(&tops, target.face.normal, boss.screw, allowance)?;
        let drilled = build_with_features(doc, kernel, lid, holes, "the lid holes")?;
        changes.push((lid, drilled));
        done.push_str(", and drilled the lid to match");
    }
    doc.modify_all(changes).map_err(str::to_owned)?;
    Ok(done)
}

/// Add `features` to body `id` as one undo step, if the kernel can build it.
fn apply_features(
    doc: &mut Document,
    kernel: &dyn Plop,
    id: BodyId,
    features: Result<Vec<Feature>, String>,
    what: &str,
) -> Result<String, String> {
    let changed = build_with_features(doc, kernel, id, features?, what)?;
    doc.modify(id, changed).map_err(str::to_owned)?;
    Ok(what.to_string())
}

fn build_with_features(
    doc: &Document,
    kernel: &dyn Plop,
    id: BodyId,
    features: Vec<Feature>,
    what: &str,
) -> Result<Body, String> {
    let index = doc
        .index_of(id)
        .ok_or_else(|| format!("Couldn't add {what}: the body no longer exists"))?;
    let mut changed = doc.bodies()[index].clone();
    for feature in features {
        changed = changed.with_feature(feature).map_err(str::to_owned)?;
    }
    kernel
        .check(&changed)
        .map_err(|e| format!("Couldn't add {what}: {e}"))?;
    Ok(changed)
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
    fn floor(doc: &Document, kernel: &crate::test_engine::TestKernel) -> (BodyId, FaceId) {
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

    fn screw_boss(height: f64) -> Boss {
        Boss {
            screw: Screw::M3,
            fastening: Fastening::SelfTap,
            height,
        }
    }

    #[test]
    fn bosses_and_lid_holes_undo_together() {
        let kernel = crate::test_engine::kernel();
        let (mut doc, _) = cad_fit::demo::switch_enclosure();
        let (base, face) = floor(&doc, &kernel);
        let t = target(&doc, &kernel, base, face).expect("the floor is flat");
        assert_eq!((t.wall, t.face.normal), (2., [0., 0., 1.]));
        // From the floor (z = 2) up to the rim (z = 25).
        assert!((t.reach - 23.).abs() < 1e-6, "{}", t.reach);

        let allowance = Allowance::default();
        let boss = screw_boss(t.reach);
        let spots = t.face.corners(boss.outside(allowance) / 2. + 1.);
        let lid = doc.id_at(1).unwrap();
        let before = doc.bodies().to_vec();
        let history = doc.history_depth();

        apply_bosses(&mut doc, &kernel, &t, &spots, &boss, allowance, Some(lid)).unwrap();

        assert_eq!(doc.history_depth(), history + 1);
        assert_eq!(
            doc.bodies()[0].features().len(),
            before[0].features().len() + 8
        );
        assert_eq!(
            doc.bodies()[1].features().len(),
            before[1].features().len() + 4
        );
        assert!(doc.undo());
        assert_eq!(doc.bodies(), before);
        assert_eq!(doc.history_depth(), history);
    }

    #[test]
    fn failed_lid_cut_leaves_both_bodies_unchanged() {
        let kernel = crate::test_engine::kernel();
        let (mut doc, _) = cad_fit::demo::switch_enclosure();
        let (base, face) = floor(&doc, &kernel);
        let t = target(&doc, &kernel, base, face).unwrap();
        let lid = doc.id_at(1).unwrap();
        // Move the lid sideways so the drill can't reach it.
        let far_lid = Body::extrude_rectangle([100., 0., 25.], 60., 40., 2.).unwrap();
        doc.modify(lid, far_lid).unwrap();
        let before = doc.bodies().to_vec();
        let history = doc.history_depth();

        let error = apply_bosses(
            &mut doc,
            &kernel,
            &t,
            &[[0., 0.]],
            &screw_boss(t.reach),
            Allowance::default(),
            Some(lid),
        )
        .unwrap_err();

        assert!(error.starts_with("Couldn't add the lid holes:"), "{error}");
        assert_eq!(doc.bodies(), before);
        assert_eq!(doc.history_depth(), history);
    }

    #[test]
    fn mounting_slot_undo_restores_the_body() {
        let kernel = crate::test_engine::kernel();
        let (mut doc, _) = cad_fit::demo::switch_enclosure();
        let (base, face) = floor(&doc, &kernel);
        let t = target(&doc, &kernel, base, face).unwrap();
        let before = doc.bodies().to_vec();
        let history = doc.history_depth();
        let cut = enclosure::mounting_slot(
            &t.face,
            [5., -3.],
            4.,
            12.,
            SlotDirection::Horizontal,
            t.wall,
        );

        apply_features(
            &mut doc,
            &kernel,
            base,
            cut.map(|f| vec![f]),
            "Cut a mounting slot",
        )
        .unwrap();

        assert_eq!(doc.history_depth(), history + 1);
        assert_eq!(
            doc.bodies()[0].features().len(),
            before[0].features().len() + 1
        );
        assert!(doc.undo());
        assert_eq!(doc.bodies(), before);
        assert_eq!(doc.history_depth(), history);
    }

    #[test]
    fn a_snap_clip_is_one_undo_step() {
        let kernel = crate::test_engine::kernel();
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
