//! Round Hole controls: through-holes, checked flat-bottom pockets and
//! heat-set inserts, with the insert sizes and a live check of the plastic
//! around them.
use super::*;
use cad_fit::inserts::{self, Check, INSERTS};
use cad_model::Mesh;
use std::rc::{Rc, Weak};
use egui::RichText;

const RED: Color32 = Color32::from_rgb(240, 110, 100);
const GREEN: Color32 = Color32::from_rgb(120, 210, 140);

/// The exact immutable evaluated mesh, not the body ID alone: another edit
/// or engine may produce different walls under the same picked point.
pub(super) struct WallCheck {
    id: BodyId,
    key: [u64; 8],
    mesh: Weak<Mesh>,
    check: Check,
}

impl Modeling {
    pub(super) fn hole_kind_ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        kernel: &crate::engine_setting::Kernel,
        place: HolePlacement,
    ) {
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(self.insert.is_none() && !self.blind_hole, "Through-hole").clicked() {
                self.insert = None;
                self.blind_hole = false;
            }
            if ui.selectable_label(self.blind_hole, "Blind round hole").clicked() {
                self.insert = None;
                self.blind_hole = true;
            }
            if ui
                .selectable_label(self.insert.is_some(), "Heat-set insert")
                .on_hover_text("A hole sized for a brass insert you melt in with a soldering iron")
                .clicked()
                && self.insert.is_none()
            {
                self.blind_hole = false;
                self.insert = Some(inserts::DEFAULT);
                self.insert_hole = INSERTS[inserts::DEFAULT].hole + crate::calibration::current().insert_adjust;
            }
        });
        if self.blind_hole {
            round_fields(ui, &mut self.diameter);
            for (label, value) in [
                ("Pocket depth", &mut self.blind_depth),
                ("Material allowance (sides/back)", &mut self.blind_allowance),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.add(egui::DragValue::new(value)
                        .custom_parser(crate::params::parse)
                        .custom_formatter(|v, _| exact_mm(v))
                        .speed(0.05)
                        .suffix(" mm")
                        .clamp_range(0.001..=f64::MAX));
                });
            }
            ui.weak("Flat-bottom pocket. The model must have the requested material around and behind it. Verify physical fit separately.");
            return;
        }
        let Some(chosen) = self.insert else {
            self.hole_preset_ui(ui);
            round_fields(ui, &mut self.diameter);
            return;
        };
        ui.horizontal_wrapped(|ui| {
            for (k, insert) in INSERTS.iter().enumerate() {
                if ui.selectable_label(k == chosen, insert.name).clicked() {
                    self.insert = Some(k);
                    self.insert_hole = insert.hole + crate::calibration::current().insert_adjust;
                }
            }
        });
        let insert = INSERTS[self.insert.unwrap_or(chosen)];
        round_fields(ui, &mut self.insert_hole);
        ui.label(
            RichText::new(format!(
                "{} mm deep: the {} mm insert, {} mm for melted plastic, and a 45° lead-in",
                round(insert.depth()),
                round(insert.length),
                round(inserts::RELIEF)
            ))
            .weak(),
        );
        if let Some(check) = self.insert_wall(doc, kernel, place) {
            if !check.room.is_finite() || !check.wall.is_finite() {
                ui.colored_label(RED, "The hole's centre is off the part. Click on the face, or type its centre.");
            } else if check.wall < insert.min_wall() {
                ui.colored_label(
                    RED,
                    format!(
                        "Only {:.1} mm of plastic beside the insert. Aim for {:.1} mm or it can crack or bulge. Move it in from the edge, or add a boss.",
                        check.wall.max(0.),
                        insert.min_wall()
                    ),
                );
            } else {
                ui.colored_label(GREEN, format!("{:.1} mm of plastic around it ✓", check.wall.min(99.)));
            }
            if check.room.is_finite() && check.room < insert.depth() + 0.4 {
                ui.colored_label(
                    RED,
                    format!(
                        "The part is only {:.1} mm thick here, so the hole would come out the other side. Pick a shorter insert.",
                        check.room
                    ),
                );
            }
        } else {
            ui.weak("Wall estimate unavailable for this geometry.");
        }
        ui.label(
            RichText::new("Tip: print at least 3–4 walls so the plastic around inserts is solid.")
                .weak(),
        );
    }

    /// Reuse a check only for the same actual evaluated mesh, drill
    /// direction, centre and dimensions. Invalid geometry has no estimate.
    pub(super) fn insert_wall(&mut self, doc: &Document, kernel: &Kernel, place: HolePlacement) -> Option<Check> {
        let Some(insert) = self.insert.and_then(|i| INSERTS.get(i)) else {
            self.insert_check = None;
            return None;
        };
        let c = place.centre();
        let into = place.inward();
        if !c.iter().chain(&into).all(|v| v.is_finite())
            || !self.insert_hole.is_finite() || self.insert_hole <= 0.
            || !doc.is_body_shown(place.id) || doc.is_body_locked(place.id)
        {
            self.insert_check = None;
            return None;
        }
        let key = [
            c[0].to_bits(), c[1].to_bits(), c[2].to_bits(),
            into[0].to_bits(), into[1].to_bits(), into[2].to_bits(),
            self.insert_hole.to_bits(), insert.depth().to_bits(),
        ];
        let Some(body) = doc.index_of(place.id).and_then(|i| doc.bodies().get(i)) else {
            self.insert_check = None;
            return None;
        };
        let evaluated = kernel.evaluate(body);
        let Ok(actual) = evaluated.as_ref() else {
            self.insert_check = None;
            return None;
        };
        if !actual.facts.valid || actual.facts.solids == 0
            || !actual.facts.volume.is_finite() || actual.facts.volume <= 0.
        {
            self.insert_check = None;
            return None;
        }
        let mesh = &actual.mesh.mesh;
        let Some(triangles) = actual.mesh.checked_print_triangles() else {
            self.insert_check = None;
            return None;
        };
        if let Some(cached) = &self.insert_check {
            if cached.id == place.id && cached.key == key
                && Weak::ptr_eq(&cached.mesh, &Rc::downgrade(mesh))
            {
                return Some(cached.check);
            }
        }
        if triangles.is_empty() || !mesh.vertices.iter().flatten().all(|p| p.is_finite())
            || triangles.iter().flatten().any(|&i| i >= mesh.vertices.len()) {
            self.insert_check = None;
            return None;
        }
        let check = inserts::check_surface(&mesh.vertices, triangles, c, into, self.insert_hole, insert.depth());
        self.insert_check = Some(WallCheck { id: place.id, key, mesh: Rc::downgrade(mesh), check });
        Some(check)
    }

    /// True when the current planned insert hole has too little plastic.
    /// The overlay shares the same check as the UI, never a prior placement.
    pub(super) fn insert_too_thin(&mut self, doc: &Document, kernel: &Kernel) -> bool {
        let (Some(i), Tool::Hole(place)) = (self.insert, self.tool) else { return false; };
        self.insert_wall(doc, kernel, place).is_some_and(|check| {
            !check.room.is_finite()
                || !check.wall.is_finite()
                || check.wall < INSERTS[i].min_wall()
                || check.room < INSERTS[i].depth() + 0.4
        })
    }

    /// The hole's diameter as drawn and labelled.
    pub(super) fn hole_size(&self) -> f64 {
        if self.insert.is_some() {
            self.insert_hole
        } else {
            self.diameter
        }
    }

    /// What the undo step and status line call a finished hole.
    pub(super) fn hole_status(&self) -> Option<String> {
        if self.blind_hole {
            Some(format!("Blind round hole Ø{} × {} mm", exact_mm(self.diameter), exact_mm(self.blind_depth)))
        } else {
            self.insert.map(|i| format!("Heat-set insert hole for {}", INSERTS[i].name))
        }
    }
}

/// A round size as both Ø (across) and R (centre to edge): type in either.
pub(crate) fn round_fields(ui: &mut egui::Ui, diameter: &mut f64) {
    ui.horizontal(|ui| {
        ui.label("Ø");
        ui.add(
            egui::DragValue::new(diameter)
                .custom_parser(crate::params::parse)
                .speed(0.05)
                .custom_formatter(|v, _| exact_mm(v))
                .suffix(" mm")
                .clamp_range(0.001..=f64::MAX),
        )
        .on_hover_text("Diameter: the whole width across");
        let mut r = *diameter / 2.;
        ui.label("R");
        let changed = ui
            .add(
                egui::DragValue::new(&mut r)
                    .custom_parser(crate::params::parse)
                    .speed(0.025)
                    .custom_formatter(|v, _| exact_mm(v))
                    .suffix(" mm")
                    .clamp_range(0.0005..=f64::MAX),
            )
            .on_hover_text("Radius: from the centre to the edge, half of Ø")
            .changed();
        if changed {
            *diameter = 2. * r;
        }
    });
}

