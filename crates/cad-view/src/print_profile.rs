//! Print profiles for direct slicing. The printer is fixed: Plonk has verified
//! the Creality Ender-3 (0.4 mm nozzle) with CuraEngine 5.13 and 5.14. A profile picks a
//! material and a quality. Each material also says how much gap a fit needs,
//! and Fit Check judges its verdicts by that.
//!
//! For any other printer or preset, use Open in Cura.
use cad_fit::Allowance;

pub struct Material {
    pub name: &'static str,
    pub nozzle_c: u32,
    pub bed_c: u32,
    /// Typical gaps for parts printed in this material on this printer.
    pub allowance: Allowance,
    pub note: &'static str,
    /// Heat through the printed plastic (W/m·K), for the heat estimate.
    pub conductivity_w_mk: f64,
    pub density_kg_m3: f64,
    pub heat_capacity_j_kgk: f64,
    /// Roughly where the plastic starts to sag under light load (heat
    /// deflection temperature, °C).
    pub softens_c: f64,
}

pub struct Quality {
    pub name: &'static str,
    pub layer_mm: f64,
}

pub const MATERIALS: [Material; 2] = [
    Material {
        name: "PLA",
        nozzle_c: 205,
        bed_c: 60,
        allowance: Allowance {
            tight_below: 0.10,
            loose_above: 0.40,
        },
        note: "Stiff and accurate.",
        conductivity_w_mk: 0.13,
        density_kg_m3: 1240.,
        heat_capacity_j_kgk: 1800.,
        softens_c: 55.,
    },
    Material {
        name: "PETG",
        nozzle_c: 235,
        bed_c: 80,
        allowance: Allowance {
            tight_below: 0.15,
            loose_above: 0.50,
        },
        note: "Tougher, but it swells a little: fits need more room.",
        conductivity_w_mk: 0.20,
        density_kg_m3: 1270.,
        heat_capacity_j_kgk: 1200.,
        softens_c: 70.,
    },
];

pub const QUALITIES: [Quality; 3] = [
    Quality {
        name: "Fine",
        layer_mm: 0.12,
    },
    Quality {
        name: "Standard",
        layer_mm: 0.2,
    },
    Quality {
        name: "Draft",
        layer_mm: 0.28,
    },
];

/// Reminder for a warm room; this is guidance only and never changes the Cura target.
pub fn ambient_bed_note(ambient_c: f32) -> Option<&'static str> {
    if ambient_c.is_finite() && ambient_c >= 30.0 {
        Some("Warm room: watch first-layer adhesion; adjust the bed in Cura only if needed.")
    } else {
        None
    }
}

/// The first layer stays 0.2 mm whatever the quality, so it sticks to the bed.
const FIRST_LAYER_MM: f64 = 0.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Supports {
    Off,
    Smart,
    Everywhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialNoteMaterial {
    Pla,
    Petg,
    Abs,
}

impl MaterialNoteMaterial {
    const ALL: [Self; 3] = [Self::Pla, Self::Petg, Self::Abs];

    fn label(self) -> &'static str {
        match self {
            Self::Pla => "PLA",
            Self::Petg => "PETG",
            Self::Abs => "ABS",
        }
    }

    fn parse(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|material| material.label() == label)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialNote {
    pub material: MaterialNoteMaterial,
    pub nozzle_c: u32,
    pub bed_c: u32,
}

impl Default for MaterialNote {
    fn default() -> Self {
        Self { material: MaterialNoteMaterial::Pla, nozzle_c: 205, bed_c: 60 }
    }
}

impl Supports {
    pub const ALL: [Self; 3] = [Self::Off, Self::Smart, Self::Everywhere];
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Smart => "Smart",
            Self::Everywhere => "Everywhere",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrintProfile {
    pub material: usize,
    pub quality: usize,
    pub supports: Supports,
    pub material_note: Option<MaterialNote>,
    pub(super) gap_z: f64,
    pub(super) gap_xy: f64,
}

impl Default for PrintProfile {
    /// PLA at standard quality: the preset verified first.
    fn default() -> Self {
        Self {
            material: 0,
            quality: 1,
            supports: Supports::Off,
            material_note: None,
            gap_z: 0.2,
            gap_xy: 0.7,
        }
    }
}

impl PrintProfile {
    pub fn material(&self) -> &'static Material {
        &MATERIALS[self.material.min(MATERIALS.len() - 1)]
    }

    pub fn quality(&self) -> &'static Quality {
        &QUALITIES[self.quality.min(QUALITIES.len() - 1)]
    }

    pub fn allowance(&self) -> Allowance {
        crate::calibration::adjust(self.material().allowance)
    }

    /// One line for the panel, e.g. "PLA 205 / 60 °C · 0.20 mm layers · 20% infill".
    pub fn summary(&self) -> String {
        let (m, q) = (self.material(), self.quality());
        format!(
            "0.4 mm nozzle · {} {} / {} °C · {:.2} mm layers · 20% infill",
            m.name, m.nozzle_c, m.bed_c, q.layer_mm
        )
    }

    /// CuraEngine `-s` settings: for the machine, then for the extruder.
    pub fn settings(&self) -> (Vec<String>, Vec<String>) {
        let (m, q) = (self.material(), self.quality());
        let mut machine = vec![
            format!("layer_height={}", q.layer_mm),
            format!("layer_height_0={FIRST_LAYER_MM}"),
            format!("infill_sparse_thickness={}", q.layer_mm),
            format!("material_bed_temperature={}", m.bed_c),
            format!("material_bed_temperature_layer_0={}", m.bed_c),
        ];
        machine.push(format!("support_enable={}", self.supports != Supports::Off));
        if self.supports != Supports::Off {
            let smart = self.supports == Supports::Smart;
            machine.extend([
                format!(
                    "support_structure={}",
                    if smart { "tree" } else { "normal" }
                ),
                format!(
                    "support_type={}",
                    if smart { "buildplate" } else { "everywhere" }
                ),
                "support_angle=50".into(),
                // The standalone engine needs these Cura defaults resolved.
                "min_wall_line_width=0.34".into(),
                "support_z_seam_away_from_model=true".into(),
                format!("support_z_distance={}", self.gap_z),
                format!("support_top_distance={}", self.gap_z),
                format!("support_bottom_distance={}", self.gap_z),
                format!("support_xy_distance={}", self.gap_xy),
            ]);
            if smart {
                machine.extend(
                    [
                        "support_tree_angle=40",
                        "support_tree_angle_slow=25",
                        "support_tree_branch_diameter=2",
                        "support_tree_tip_diameter=0.8",
                    ]
                    .map(String::from),
                );
            }
        }
        let extruder = vec![
            format!("material_print_temperature={}", m.nozzle_c),
            format!("material_print_temperature_layer_0={}", m.nozzle_c),
        ];
        (machine, extruder)
    }

    /// As text for the settings file: `material=PETG` and `quality=Fine` lines.
    pub fn to_text(self) -> String {
        let mut text = format!(
            "material={}\nquality={}\nsupports={}\ngap_z={}\ngap_xy={}\n",
            self.material().name,
            self.quality().name,
            self.supports.label(),
            self.gap_z,
            self.gap_xy
        );
        if let Some(note) = self.material_note {
            text.push_str(&format!(
                "note_material={}\nnote_nozzle_c={}\nnote_bed_c={}\n",
                note.material.label(), note.nozzle_c, note.bed_c
            ));
        }
        text
    }

    /// Read the settings file; anything missing or unknown keeps its default.
    pub fn from_text(text: &str) -> Self {
        let mut profile = Self::default();
        let (mut note_material, mut note_nozzle_c, mut note_bed_c) = (None, None, None);
        for line in text.lines() {
            match line.split_once('=') {
                Some(("material", name)) => {
                    if let Some(i) = MATERIALS.iter().position(|m| m.name == name.trim()) {
                        profile.material = i;
                    }
                }
                Some(("quality", name)) => {
                    if let Some(i) = QUALITIES.iter().position(|q| q.name == name.trim()) {
                        profile.quality = i;
                    }
                }
                Some(("supports", name)) => {
                    if let Some(mode) = Supports::ALL.into_iter().find(|m| m.label() == name.trim())
                    {
                        profile.supports = mode;
                    }
                }
                Some((key @ ("gap_z" | "gap_xy"), value)) => {
                    if let Some(mm) = value
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|v| (0.0..=3.0).contains(v))
                    {
                        if key == "gap_z" {
                            profile.gap_z = mm;
                        } else {
                            profile.gap_xy = mm;
                        }
                    }
                }
                Some(("note_material", value)) => note_material = MaterialNoteMaterial::parse(value.trim()),
                Some(("note_nozzle_c", value)) => note_nozzle_c = value.trim().parse::<u32>().ok().filter(|v| (100..=350).contains(v)),
                Some(("note_bed_c", value)) => note_bed_c = value.trim().parse::<u32>().ok().filter(|v| *v <= 150),
                _ => {}
            }
        }
        if let (Some(material), Some(nozzle_c), Some(bed_c)) = (note_material, note_nozzle_c, note_bed_c) {
            profile.material_note = Some(MaterialNote { material, nozzle_c, bed_c });
        }
        profile
    }

    /// The profile chosen last time (in the app's support folder), or the default.
    pub fn load() -> Self {
        std::fs::read_to_string(settings_file())
            .map_or_else(|_| Self::default(), |t| Self::from_text(&t))
    }

    /// Remember this profile for next time. A failure only costs the memory.
    pub fn save(&self) {
        let file = settings_file();
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = std::fs::write(file, self.to_text());
    }

    /// Material and quality choices. Returns true when either changed.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        let before = *self;
        ui.horizontal(|ui| {
            ui.label("Material");
            for (index, material) in MATERIALS.iter().enumerate() {
                ui.selectable_value(&mut self.material, index, material.name);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Quality");
            for (index, quality) in QUALITIES.iter().enumerate() {
                ui.selectable_value(&mut self.quality, index, quality.name)
                    .on_hover_text(format!("{} mm layers", quality.layer_mm));
            }
        });
        ui.label(egui::RichText::new(self.material().note).weak());
        let mut remember_note = self.material_note.is_some();
        if ui.checkbox(&mut remember_note, "Remember material used").changed() {
            self.material_note = if remember_note {
                let preset = self.material();
                Some(MaterialNote {
                    material: MaterialNoteMaterial::parse(preset.name)
                        .unwrap_or(MaterialNoteMaterial::Pla),
                    nozzle_c: preset.nozzle_c,
                    bed_c: preset.bed_c,
                })
            } else {
                None
            };
        }
        if let Some(note) = &mut self.material_note {
            ui.horizontal(|ui| {
                egui::ComboBox::from_label("Used")
                    .selected_text(note.material.label())
                    .show_ui(ui, |ui| {
                        for material in MaterialNoteMaterial::ALL {
                            ui.selectable_value(&mut note.material, material, material.label());
                        }
                    });
                ui.add(egui::DragValue::new(&mut note.nozzle_c).clamp_range(100..=350).suffix(" °C nozzle"));
                ui.add(egui::DragValue::new(&mut note.bed_c).clamp_range(0..=150).suffix(" °C bed"));
            });
        }
        ui.horizontal(|ui| {
            ui.label("Supports");
            for mode in Supports::ALL {
                ui.selectable_value(&mut self.supports, mode, mode.label());
            }
        });
        if self.supports != Supports::Off {
            ui.weak(if self.supports == Supports::Smart {
                "Branches grow from the build plate."
            } else {
                "Supports can start on the model or the build plate."
            });
            ui.label("Break-away gap");
            ui.horizontal(|ui| {
                for (label, gap) in [
                    ("Above/below", &mut self.gap_z),
                    ("Sideways", &mut self.gap_xy),
                ] {
                    ui.label(label);
                    ui.add(
                        egui::DragValue::new(gap)
                            .speed(0.05)
                            .clamp_range(0.0..=3.0)
                            .suffix(" mm"),
                    );
                }
            });
            ui.weak(
                "More space makes supports easier to remove. Too much can leave a rough underside.",
            );
        }
        *self != before
    }
}

fn settings_file() -> std::path::PathBuf {
    crate::recovery::application_data().join("print-profile.txt")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_room_note_starts_at_thirty_degrees_and_does_not_change_bed_setting() {
        let profile = PrintProfile::default();
        assert_eq!(ambient_bed_note(29.9), None);
        assert!(ambient_bed_note(30.0).is_some());
        assert!(ambient_bed_note(35.0).is_some());
        assert_eq!(ambient_bed_note(f32::NAN), None);
        assert_eq!(ambient_bed_note(f32::INFINITY), None);
        assert!(profile.settings().0.contains(&"material_bed_temperature=60".into()));
        let petg = PrintProfile { material: 1, ..profile };
        assert!(petg.settings().0.contains(&"material_bed_temperature=80".into()));
    }

    #[test]
    fn the_choice_is_remembered_as_text() {
        let petg_draft = PrintProfile {
            material: 1,
            quality: 2,
            supports: Supports::Smart,
            material_note: Some(MaterialNote {
                material: MaterialNoteMaterial::Abs,
                nozzle_c: 245,
                bed_c: 100,
            }),
            gap_z: 0.32,
            gap_xy: 0.55,
        };

        assert_eq!(PrintProfile::from_text(&petg_draft.to_text()), petg_draft);
        // Unknown or missing names fall back to the defaults.
        assert_eq!(
            PrintProfile::from_text("material=Nylon\n"),
            PrintProfile::default()
        );
    }

    #[test]
    fn material_note_defaults_and_old_profiles_are_optional() {
        assert_eq!(PrintProfile::default().material_note, None);
        let old = PrintProfile::from_text("material=PETG\nquality=Fine\nsupports=Off\n");
        assert_eq!(old.material, 1);
        assert_eq!(old.material_note, None);
        assert!(!old.to_text().contains("note_material="));
    }

    #[test]
    fn incomplete_or_out_of_range_material_notes_are_ignored() {
        for text in [
            "note_material=ABS\nnote_nozzle_c=240\n",
            "note_material=PLA\nnote_nozzle_c=99\nnote_bed_c=60\n",
            "note_material=PETG\nnote_nozzle_c=240\nnote_bed_c=151\n",
            "note_material=NYLON\nnote_nozzle_c=240\nnote_bed_c=80\n",
        ] {
            assert_eq!(PrintProfile::from_text(text).material_note, None, "{text}");
        }
    }

    #[test]
    fn modes_and_breakaway_gaps_reach_the_engine() {
        for (name, structure, placement) in [
            ("Smart", "tree", "buildplate"),
            ("Everywhere", "normal", "everywhere"),
        ] {
            let profile =
                PrintProfile::from_text(&format!("supports={name}\ngap_z=0.4\ngap_xy=1.2"));
            let (machine, _) = profile.settings();
            for setting in [
                format!("support_structure={structure}"),
                format!("support_type={placement}"),
                "support_enable=true".into(),
                "support_xy_distance=1.2".into(),
                "support_top_distance=0.4".into(),
                "support_bottom_distance=0.4".into(),
            ] {
                assert!(machine.contains(&setting), "{setting}");
            }
        }
        let old = PrintProfile::from_text("quality=Fine\ngap_z=NaN\ngap_xy=-1");
        assert_eq!(
            (old.supports, old.gap_z, old.gap_xy),
            (Supports::Off, 0.2, 0.7)
        );
        assert!(old.settings().0.contains(&"support_enable=false".into()));
    }

    #[test]
    fn settings_follow_the_material_and_quality() {
        let petg_fine = PrintProfile {
            material: 1,
            quality: 0,
            ..Default::default()
        };
        let (machine, extruder) = petg_fine.settings();
        assert!(machine.contains(&"layer_height=0.12".to_string()));
        assert!(machine.contains(&"layer_height_0=0.2".to_string()));
        assert!(machine.contains(&"material_bed_temperature=80".to_string()));
        assert!(extruder.contains(&"material_print_temperature=235".to_string()));
        assert_eq!(petg_fine.allowance().tight_below, 0.15);
        assert_eq!(
            PrintProfile::default().summary(),
            "0.4 mm nozzle · PLA 205 / 60 °C · 0.20 mm layers · 20% infill"
        );
    }
}
