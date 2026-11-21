use crate::camera::{Line, View};
use cad_model::{Body, BodyId, Document};
use cad_sim::{
    elasticity::{Support, Tension, TensionResult},
    pipe::{Drive, Fluid, Pipe, PipeResult},
};
use egui::{Color32, Pos2, Sense, Stroke, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Analysis {
    Tension,
    Pipe,
}

const REFERENCE_SIZE_MM: [f64; 3] = [100., 10., 2.];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Block {
    id: BodyId,
    origin: [f64; 3],
    size: [f64; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LoadCase {
    block: Option<Block>,
    settings: Tension,
}

struct StressPreview {
    coarse: TensionResult,
    fine: TensionResult,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DriveMode {
    Flow,
    Pressure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FluidChoice {
    Water,
    Air,
    Custom,
}

impl FluidChoice {
    fn label(self) -> &'static str {
        match self {
            Self::Water => "Water, approx. 20 °C",
            Self::Air => "Air, approx. 20 °C",
            Self::Custom => "Custom Newtonian fluid",
        }
    }

    fn preset(self) -> Option<Fluid> {
        let [density_kg_m3, viscosity_pa_s] = match self {
            Self::Water => [998., 0.001002],
            Self::Air => [1.204, 0.0000181],
            Self::Custom => return None,
        };
        Some(Fluid {
            density_kg_m3,
            viscosity_pa_s,
        })
    }
}

pub struct Panel {
    open: bool,
    analysis: Analysis,
    selection: bool,
    overlay: bool,
    tension: Tension,
    stress_preview: Option<(LoadCase, Result<StressPreview, &'static str>)>,
    fluid_choice: FluidChoice,
    fluid: Fluid,
    diameter_mm: f64,
    length_mm: f64,
    drive: DriveMode,
    flow_l_min: f64,
    pressure_pa: f64,
    rings: usize,
    flow_preview: Option<(Pipe, Result<PipeResult, &'static str>)>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            analysis: Analysis::Tension,
            selection: false,
            overlay: false,
            tension: Tension {
                size_mm: REFERENCE_SIZE_MM,
                force_n: 1000.,
                young_mpa: 200_000.,
                poisson: 0.3,
                support: Support::Symmetry,
                subdivisions: 2,
            },
            stress_preview: None,
            fluid_choice: FluidChoice::Water,
            fluid: FluidChoice::Water.preset().unwrap(),
            diameter_mm: 10.,
            length_mm: 1000.,
            drive: DriveMode::Flow,
            flow_l_min: 0.25,
            pressure_pa: 17.,
            rings: 32,
            flow_preview: None,
        }
    }
}

impl Panel {
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn show(&mut self, ctx: &egui::Context, doc: &Document, selected: Option<BodyId>) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Simulation preview")
            .open(&mut open)
            .default_pos([215., 120.])
            .default_width(365.)
            .vscroll(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.analysis, Analysis::Tension, "Tension · FEA");
                    ui.selectable_value(&mut self.analysis, Analysis::Pipe, "Pipe flow · CFD");
                });
                ui.separator();
                match self.analysis {
                    Analysis::Tension => self.stress_controls(ui, doc, selected),
                    Analysis::Pipe => self.flow_controls(ui),
                }
            });
        self.open = open;
    }

    fn load_case(&self, doc: &Document, selected: Option<BodyId>) -> Option<LoadCase> {
        let block = if self.selection {
            let id = selected?;
            let body = &doc.bodies()[doc.index_of(id)?];
            if !doc.is_body_shown(id)
                || !(matches!(body, Body::Box(_))
                    || (body.extrusion().is_some() && body.features().is_empty()))
            {
                return None;
            }
            Some(Block {
                id,
                origin: body.origin(),
                size: body.size(),
            })
        } else {
            None
        };
        Some(LoadCase {
            block,
            settings: Tension {
                size_mm: block.map_or(REFERENCE_SIZE_MM, |b| b.size),
                ..self.tension
            },
        })
    }

    fn stress_controls(&mut self, ui: &mut egui::Ui, doc: &Document, selected: Option<BodyId>) {
        ui.label("Small-strain, isotropic elastic tension along +X.");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.selection, false, "Reference bar");
            ui.selectable_value(&mut self.selection, true, "Selected block");
        });
        let size = self
            .load_case(doc, selected)
            .map(|case| case.settings.size_mm);
        if let Some([x, y, z]) = size {
            ui.label(format!("Size  {x} × {y} × {z} mm"));
        } else {
            ui.colored_label(
                Color32::LIGHT_RED,
                "Select a plain, axis-aligned block for this preview.",
            );
        }
        egui::Grid::new("simulation-tension-settings")
            .num_columns(2)
            .show(ui, |ui| {
                input(ui, "Tensile force", &mut self.tension.force_n, " N", 5.);
                input(
                    ui,
                    "Young’s modulus",
                    &mut self.tension.young_mpa,
                    " MPa",
                    100.,
                );
                input(ui, "Poisson ratio", &mut self.tension.poisson, "", 0.005);
                ui.label("Support at X−");
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.tension.support,
                        Support::Symmetry,
                        "Roller planes",
                    );
                    ui.selectable_value(&mut self.tension.support, Support::Clamp, "Clamp");
                });
                ui.end_row();
                ui.label("Coarse subdivisions");
                ui.add(egui::DragValue::new(&mut self.tension.subdivisions).clamp_range(1..=4));
                ui.end_row();
            });
        ui.weak(match self.tension.support {
            Support::Symmetry => "Roller planes restrain normal movement at X−, Y− and Z−.",
            Support::Clamp => {
                "Clamp fixes all movement at X−. Local peak stress can vary with mesh size."
            }
        });
        let case = self.load_case(doc, selected);
        if ui
            .add_enabled(case.is_some(), egui::Button::new("Run tension preview"))
            .clicked()
        {
            let case = case.unwrap();
            let value = case.settings.run().and_then(|coarse| {
                Tension {
                    subdivisions: 2 * case.settings.subdivisions,
                    ..case.settings
                }
                .run()
                .map(|fine| StressPreview { coarse, fine })
            });
            self.stress_preview = Some((case, value));
        }
        ui.add_enabled_ui(self.selection, |ui| {
            ui.checkbox(&mut self.overlay, "Show stress bands on selected block");
        });
        if let Some((computed, result)) = &self.stress_preview {
            if Some(*computed) != case {
                ui.weak("Inputs changed. Run the preview to update the results.");
                return;
            }
            match result {
                Ok(preview) => stress_results(ui, preview),
                Err(error) => {
                    ui.colored_label(Color32::LIGHT_RED, *error);
                }
            }
        }
    }

    fn flow_controls(&mut self, ui: &mut egui::Ui) {
        ui.label("Straight circular pipe · steady, fully developed laminar flow.");
        let previous = self.fluid_choice;
        egui::ComboBox::from_id_source("simulation-fluid")
            .selected_text(self.fluid_choice.label())
            .show_ui(ui, |ui| {
                for choice in [FluidChoice::Water, FluidChoice::Air, FluidChoice::Custom] {
                    ui.selectable_value(&mut self.fluid_choice, choice, choice.label());
                }
            });
        if previous != self.fluid_choice {
            if let Some(preset) = self.fluid_choice.preset() {
                self.fluid = preset;
            }
        }
        egui::Grid::new("simulation-pipe-settings")
            .num_columns(2)
            .show(ui, |ui| {
                input(ui, "Inside diameter", &mut self.diameter_mm, " mm", 0.1);
                input(ui, "Length", &mut self.length_mm, " mm", 5.);
                if self.fluid_choice == FluidChoice::Custom {
                    input(ui, "Density", &mut self.fluid.density_kg_m3, " kg/m³", 0.1);
                    input(
                        ui,
                        "Dynamic viscosity",
                        &mut self.fluid.viscosity_pa_s,
                        " Pa·s",
                        0.000001,
                    );
                } else {
                    ui.label("Density / viscosity");
                    ui.label(format!(
                        "{:.3} kg/m³ / {:.7} Pa·s",
                        self.fluid.density_kg_m3, self.fluid.viscosity_pa_s
                    ));
                    ui.end_row();
                }
                ui.label("Drive with");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.drive, DriveMode::Flow, "Flow rate");
                    ui.selectable_value(&mut self.drive, DriveMode::Pressure, "Pressure drop");
                });
                ui.end_row();
                match self.drive {
                    DriveMode::Flow => input(ui, "Flow rate", &mut self.flow_l_min, " L/min", 0.01),
                    DriveMode::Pressure => {
                        input(ui, "Pressure drop", &mut self.pressure_pa, " Pa", 0.1)
                    }
                }
                ui.label("Radial rings");
                ui.add(egui::DragValue::new(&mut self.rings).clamp_range(4..=256));
                ui.end_row();
            });
        ui.weak("Use the fluid properties at your operating temperature. Walls are no-slip.");
        let case = Pipe {
            diameter_m: self.diameter_mm * 0.001,
            length_m: self.length_mm * 0.001,
            fluid: self.fluid,
            drive: match self.drive {
                DriveMode::Flow => Drive::FlowRate(self.flow_l_min / 60_000.),
                DriveMode::Pressure => Drive::PressureDrop(self.pressure_pa),
            },
            rings: self.rings,
        };
        if ui.button("Run flow preview").clicked() {
            self.flow_preview = Some((case, case.run()));
        }
        if let Some((computed, result)) = &self.flow_preview {
            if *computed != case {
                ui.weak("Inputs changed. Run the preview to update the results.");
                return;
            }
            match result {
                Ok(preview) => flow_results(ui, preview),
                Err(error) => {
                    ui.colored_label(Color32::LIGHT_RED, *error);
                }
            }
        }
    }

    pub fn overlay_lines(&self, doc: &Document, selected: Option<BodyId>, view: View) -> Vec<Line> {
        if !self.open || !self.overlay || self.analysis != Analysis::Tension {
            return Vec::new();
        }
        let Some((case, Ok(result))) = &self.stress_preview else {
            return Vec::new();
        };
        if Some(*case) != self.load_case(doc, selected) {
            return Vec::new();
        }
        let Some(block) = case.block else {
            return Vec::new();
        };
        let [x, y, z] = block.origin;
        let [w, d, h] = block.size;
        let peak = peak(&result.fine);
        result
            .fine
            .bands
            .iter()
            .enumerate()
            .map(|(i, band)| {
                let at = x + (i as f64 + 0.5) * w / result.fine.bands.len() as f64;
                Line {
                    a: view.project([at, y, z + h]),
                    b: view.project([at, y + d, z + h]),
                    color: stress_colour(band.peak_von_mises_mpa / peak),
                    width: 4.,
                    bias: 0.001,
                }
            })
            .collect()
    }
}

fn input(ui: &mut egui::Ui, label: &str, value: &mut f64, unit: &str, speed: f64) {
    ui.label(label);
    ui.add(
        egui::DragValue::new(value)
            .suffix(unit)
            .speed(speed)
            .max_decimals(10),
    );
    ui.end_row();
}

fn peak(result: &TensionResult) -> f64 {
    result
        .bands
        .iter()
        .map(|band| band.peak_von_mises_mpa)
        .fold(0., f64::max)
}

fn stress_colour(value: f64) -> [f32; 3] {
    let value = value.clamp(0., 1.) as f32;
    [0.2 + 0.8 * value, 0.56 - 0.26 * value, 0.85 - 0.66 * value]
}

fn stress_results(ui: &mut egui::Ui, result: &StressPreview) {
    ui.separator();
    ui.strong(format!(
        "Loaded face stretch  {:.6} mm",
        result.fine.end_mean_mm
    ));
    ui.label(format!(
        "Nominal stress {:.3} MPa  ·  support reaction {:.3} N",
        result.fine.nominal_mpa, result.fine.reaction_n
    ));
    let change = (result.fine.end_mean_mm / result.coarse.end_mean_mm - 1.).abs();
    ui.label(format!(
        "{} and {} tetrahedra  ·  stretch change {:.3}%",
        result.coarse.tetrahedra,
        result.fine.tetrahedra,
        change * 100.
    ));
    ui.weak(format!(
        "Relative force residual {:.1e} after {} iterations",
        result.fine.relative_residual, result.fine.iterations
    ));
    let max = peak(&result.fine);
    ui.label(format!(
        "Peak element von Mises by axial band · 0–{max:.3} MPa"
    ));
    let (response, painter) =
        ui.allocate_painter(Vec2::new(ui.available_width(), 24.), Sense::hover());
    let n = result.fine.bands.len() as f32;
    let step = response.rect.width() / n;
    for (i, band) in result.fine.bands.iter().enumerate() {
        let start = response.rect.left() + i as f32 * step;
        let [r, g, b] = stress_colour(band.peak_von_mises_mpa / max).map(|v| (255. * v) as u8);
        painter.rect_filled(
            egui::Rect::from_min_size(
                Pos2::new(start, response.rect.top()),
                Vec2::new(step, response.rect.height()),
            ),
            0.,
            Color32::from_rgb(r, g, b),
        );
    }
    ui.weak("X− support                                 X+ load");
}

fn flow_results(ui: &mut egui::Ui, result: &PipeResult) {
    ui.separator();
    ui.strong(format!("Pressure drop  {:.5} Pa", result.pressure_drop_pa));
    ui.label(format!(
        "Flow {:.5} L/min  ·  Reynolds {:.1}",
        60_000. * result.flow_m3_s,
        result.reynolds
    ));
    ui.label(format!("Mean velocity {:.5} m/s", result.mean_velocity_m_s));
    ui.weak(format!(
        "Difference from Hagen–Poiseuille {:.4}%",
        100. * result.analytical_relative_error
    ));
    ui.label("Axial speed from centre to wall");
    let (response, painter) =
        ui.allocate_painter(Vec2::new(ui.available_width(), 76.), Sense::hover());
    let rect = response.rect.shrink(3.);
    let peak = 2. * result.mean_velocity_m_s;
    let points: Vec<_> = result
        .radial_velocity_m_s
        .iter()
        .enumerate()
        .map(|(i, &velocity)| {
            let radius = (i as f32 + 0.5) / result.radial_velocity_m_s.len() as f32;
            Pos2::new(
                rect.left() + rect.width() * radius,
                rect.bottom() - rect.height() * (velocity / peak) as f32,
            )
        })
        .chain([rect.right_bottom()])
        .collect();
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1., Color32::GRAY),
    );
    painter.add(egui::Shape::line(
        points,
        Stroke::new(2., Color32::LIGHT_BLUE),
    ));
    ui.weak("r = 0 centre                                      r = R wall");
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Feature;

    #[test]
    fn preview_requires_a_plain_block_when_selection_mode_is_on() {
        let plain = Body::extrude_rectangle([3., 0., 0.], 20., 15., 8.).unwrap();
        let drilled = plain
            .with_feature(Feature::Hole {
                centre: [10., 7., 8.],
                direction: [0., 0., -1.],
                diameter: 4.,
            })
            .unwrap();
        let doc = Document::from_bodies(vec![plain, drilled]);
        let panel = Panel {
            selection: true,
            ..Panel::default()
        };
        assert_eq!(
            panel
                .load_case(&doc, doc.id_at(0))
                .unwrap()
                .settings
                .size_mm,
            [20., 15., 8.]
        );
        assert!(panel.load_case(&doc, doc.id_at(1)).is_none());
        assert!(panel.load_case(&doc, None).is_none());
    }
}
