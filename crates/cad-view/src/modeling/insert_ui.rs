//! The Hole tool's choice between a plain through-hole and a hole for a
//! heat-set insert, with the insert sizes and a live check of the plastic
//! around it.
use super::*;
use cad_fit::inserts::{self, Check, INSERTS};
use cad_model::Tessellator;
use egui::RichText;

const RED: Color32 = Color32::from_rgb(240, 110, 100);
const GREEN: Color32 = Color32::from_rgb(120, 210, 140);

impl Modeling {
    pub(super) fn hole_kind_ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        kernel: &dyn cad_plop::Plop,
        place: HolePlacement,
    ) {
        ui.horizontal(|ui| {
            if ui.selectable_label(self.insert.is_none(), "Through-hole").clicked() {
                self.insert = None;
            }
            if ui
                .selectable_label(self.insert.is_some(), "Heat-set insert")
                .on_hover_text("A hole sized for a brass insert you melt in with a soldering iron")
                .clicked()
                && self.insert.is_none()
            {
                self.insert = Some(inserts::DEFAULT);
                self.insert_hole = INSERTS[inserts::DEFAULT].hole + crate::calibration::current().insert_adjust;
            }
        });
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
        }
        ui.label(
            RichText::new("Tip: print at least 3–4 walls so the plastic around inserts is solid.")
                .weak(),
        );
    }

    /// The wall check for an insert hole at `place`, cached until the hole
    /// moves or changes size.
    pub(super) fn insert_wall(&mut self, doc: &Document, kernel: &dyn cad_plop::Plop, place: HolePlacement) -> Option<Check> {
        let insert = INSERTS[self.insert?];
        let c = place.centre();
        let key = [
            c[0].to_bits(),
            c[1].to_bits(),
            c[2].to_bits(),
            self.insert_hole.to_bits(),
            insert.depth().to_bits(),
        ];
        if let Some((id, k, check)) = self.insert_check {
            if id == place.id && k == key {
                return Some(check);
            }
        }
        let body = &doc.bodies()[doc.index_of(place.id)?];
        let mesh = cad_plop::Shown(kernel).shared_mesh(body);
        let check = inserts::check(&mesh, c, place.inward(), self.insert_hole, insert.depth());
        self.insert_check = Some((place.id, key, check));
        Some(check)
    }

    /// True when the planned insert hole has too little plastic around it.
    pub(super) fn insert_too_thin(&self) -> bool {
        let (Some(i), Some((_, _, check))) = (self.insert, self.insert_check) else {
            return false;
        };
        matches!(self.tool, Tool::Hole(_))
            && (!check.room.is_finite()
                || check.wall < INSERTS[i].min_wall()
                || check.room < INSERTS[i].depth() + 0.4)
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
        self.insert
            .map(|i| format!("Heat-set insert hole for {}", INSERTS[i].name))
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

