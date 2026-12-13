//! Screw hole presets for 3D printing: pick a metric size and what the hole is
//! for, and the Hole tool's diameter is filled in.
use super::*;

/// What the hole is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Purpose {
    /// The screw passes straight through.
    Clearance,
    /// The screw cuts its own thread in the plastic.
    Tap,
    /// A brass heat-set insert melts into the hole.
    Insert,
}

impl Purpose {
    pub(crate) const ALL: [Purpose; 3] = [Purpose::Clearance, Purpose::Tap, Purpose::Insert];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Purpose::Clearance => "Clearance",
            Purpose::Tap => "Tap",
            Purpose::Insert => "Heat-set insert",
        }
    }
}

/// One metric screw size. All values are hole diameters in mm.
pub(crate) struct Screw {
    pub name: &'static str,
    /// Thread minor diameter (the smallest a tapped hole may be).
    #[cfg_attr(not(test), allow(dead_code))]
    pub minor: f64,
    pub clearance: f64,
    pub tap: f64,
    pub insert: f64,
}

/// The single table of common FDM values (0.4 mm nozzle, PLA/PETG). Printed
/// holes come out slightly small, so clearance is a loose fit, tap is a little
/// above the thread's minor size, and insert is the usual hole for a short
/// brass heat-set insert.
pub(crate) const SCREWS: [Screw; 5] = [
    Screw { name: "M2", minor: 1.57, clearance: 2.4, tap: 1.8, insert: 3.2 },
    Screw { name: "M2.5", minor: 2.01, clearance: 2.9, tap: 2.3, insert: 3.6 },
    Screw { name: "M3", minor: 2.46, clearance: 3.4, tap: 2.8, insert: 4.0 },
    Screw { name: "M4", minor: 3.24, clearance: 4.5, tap: 3.7, insert: 5.6 },
    Screw { name: "M5", minor: 4.13, clearance: 5.5, tap: 4.6, insert: 6.4 },
];

/// The hole diameter for screw `size` (an index into `SCREWS`) and `purpose`.
pub(crate) fn diameter(size: usize, purpose: Purpose) -> Option<f64> {
    let s = SCREWS.get(size)?;
    Some(match purpose {
        Purpose::Clearance => s.clearance,
        Purpose::Tap => s.tap,
        Purpose::Insert => s.insert,
    })
}

impl Modeling {
    /// Fill the Hole tool's diameter from a preset, as a plain hole.
    pub(super) fn apply_hole_preset(&mut self, size: usize, purpose: Purpose) {
        if let Some(d) = diameter(size, purpose) {
            self.insert = None;
            self.diameter = d;
        }
    }

    /// The preset picker: a size row and a purpose row.
    pub(super) fn hole_preset_ui(&mut self, ui: &mut egui::Ui) {
        ui.label("Screw preset");
        for purpose in Purpose::ALL {
            ui.horizontal_wrapped(|ui| {
                ui.label(purpose.name());
                for (k, s) in SCREWS.iter().enumerate() {
                    let d = diameter(k, purpose).unwrap_or(0.);
                    if ui
                        .selectable_label(false, s.name)
                        .on_hover_text(format!("{} {}: Ø{d} mm", s.name, purpose.name()))
                        .clicked()
                    {
                        self.apply_hole_preset(k, purpose);
                    }
                }
            });
        }
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)] // tests set one field after Default for readability
mod tests {
    use super::*;

    #[test]
    fn every_preset_sits_between_its_neighbours() {
        for (k, s) in SCREWS.iter().enumerate() {
            for p in Purpose::ALL {
                let d = diameter(k, p).unwrap();
                assert!(d > s.minor, "{} {} not above minor", s.name, p.name());
                if let (Some(next), true) = (SCREWS.get(k + 1), p != Purpose::Insert) {
                    assert!(d < next.clearance, "{} {} reaches next clearance", s.name, p.name());
                }
            }
            // Clearance is looser than tap, so the screw passes through.
            assert!(s.clearance > s.tap);
            if let Some(next) = SCREWS.get(k + 1) {
                assert!(s.insert < next.insert && s.minor < next.minor);
            }
        }
        assert_eq!(diameter(2, Purpose::Clearance), Some(3.4));
        assert_eq!(diameter(2, Purpose::Tap), Some(2.8));
        assert_eq!(diameter(2, Purpose::Insert), Some(4.0));
        assert_eq!(diameter(9, Purpose::Tap), None);
    }

    #[test]
    fn picking_a_preset_sets_the_tool_diameter() {
        let mut model = Modeling::default();
        model.insert = Some(0);
        model.apply_hole_preset(2, Purpose::Tap);
        assert_eq!(model.hole_size(), 2.8);
        model.apply_hole_preset(4, Purpose::Clearance);
        assert_eq!(model.hole_size(), 5.5);
        assert!(model.insert.is_none());
    }
}
