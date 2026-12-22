#[path = "heat_field.rs"]
mod heat_field;

use crate::{
    camera::{Line, View},
    flow, stress, thermal, wind,
};
use cad_model::{BodyId, Document};
use cad_occt::OcctKernel;
use cad_sim::pipe::{Drive, Fluid, Pipe, PipeResult};
use egui::{Color32, Pos2, Sense, Stroke, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Analysis {
    Wind,
    Inlet,
    Tension,
    Pipe,
    Heat,
    HeatField,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DriveMode {
    Speed,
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
    pub open: bool,
    pub inlet: flow::Preview,
    pub wind: wind::Panel,
    analysis: Analysis,
    pub stress: stress::Panel,
    pub heat: thermal::Panel,
    /// The print material (index into `print_profile::MATERIALS`), set by the app.
    pub material: usize,
    heat_field: heat_field::Panel,
    fluid_choice: FluidChoice,
    fluid: Fluid,
    diameter_mm: f64,
    length_mm: f64,
    drive: DriveMode,
    flow_l_min: f64,
    speed_m_s: f64,
    pressure_pa: f64,
    rings: usize,
    flow_preview: Option<(Pipe, Result<PipeResult, &'static str>)>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            analysis: Analysis::Wind,
            wind: wind::Panel::default(),
            inlet: flow::Preview::default(),
            stress: stress::Panel::default(),
            heat: thermal::Panel::default(),
            material: 0,
            heat_field: heat_field::Panel::default(),
            fluid_choice: FluidChoice::Water,
            fluid: FluidChoice::Water.preset().unwrap(),
            diameter_mm: 10.,
            length_mm: 1000.,
            drive: DriveMode::Flow,
            flow_l_min: 0.25,
            speed_m_s: 0.053,
            pressure_pa: 17.,
            rings: 32,
            flow_preview: None,
        }
    }
}

impl Panel {
    /// Drop only analysis data tied to the replaced scene. In particular,
    /// dropping a Heat Field job requests cancellation. The active tab,
    /// material preference and independent pipe calculator are not body IDs.
    pub fn reset_scene(&mut self) {
        self.inlet = flow::Preview::default();
        self.wind = wind::Panel::default();
        self.stress = stress::Panel::default();
        self.heat = thermal::Panel::default();
        self.heat_field = heat_field::Panel::default();
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        if !self.open {
            self.wind.close_release();
            self.heat_field.hide();
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        selected: Option<BodyId>,
        kernel: &OcctKernel,
    ) {
        ui.horizontal(|ui| {
            ui.heading("Simulation");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.);
                if ui.small_button("Close").clicked() {
                    self.open = false;
                    self.inlet.cancel_pick();
                    self.wind.close_release();
                    self.heat_field.hide();
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.analysis, Analysis::Wind, "Airflow");
            ui.selectable_value(&mut self.analysis, Analysis::Inlet, "Inlet");
            ui.selectable_value(&mut self.analysis, Analysis::Pipe, "Pipe");
            ui.selectable_value(&mut self.analysis, Analysis::Tension, "Stress");
            ui.selectable_value(&mut self.analysis, Analysis::Heat, "Heat");
            ui.selectable_value(&mut self.analysis, Analysis::HeatField, "Heat Field");
        });
        ui.separator();
        ui.add_space(4.);
        if self.analysis != Analysis::Wind {
            self.wind.close_release();
        }
        if self.analysis != Analysis::HeatField {
            self.heat_field.hide();
        }
        match self.analysis {
            Analysis::HeatField => self.heat_field.show(ui, doc, kernel),
            Analysis::Wind => self
                .wind
                .show(ui, doc, kernel, self.inlet.angles(), selected),
            Analysis::Inlet => self.inlet.show(ui, doc, selected),
            Analysis::Pipe => self.flow_controls(ui),
            Analysis::Tension => self.stress.show(ui, doc, kernel),
            Analysis::Heat => {
                let material = &crate::print_profile::MATERIALS
                    [self.material.min(crate::print_profile::MATERIALS.len() - 1)];
                let speed = self.wind.recorded_speed();
                self.heat.show(ui, doc, kernel, material, speed);
            }
        }
    }

    pub fn timeline(&mut self, ctx: &egui::Context, viewport: egui::Rect) -> bool {
        self.open && self.analysis == Analysis::Wind && self.wind.timeline(ctx, viewport)
    }

    pub fn showing_inlet(&self) -> bool {
        self.open && self.analysis == Analysis::Inlet
    }

    pub fn moving_preview(&self) -> bool {
        self.open
            && self.analysis == Analysis::Wind
            && (self.wind.moving() || self.wind.rolling().is_some())
    }

    pub fn model_view(&self, view: View, id: BodyId) -> View {
        if self.open && self.analysis == Analysis::Wind {
            if self.wind.moving() {
                return view.following(-self.wind.offset());
            }
            if let Some((body, offset)) = self.wind.rolling() {
                if id == body {
                    return view.following(-offset);
                }
            }
        }
        view
    }

    pub fn wants_redraw(&self) -> bool {
        self.open
            && match self.analysis {
                Analysis::Wind => self.wind.redraw(),
                Analysis::Inlet => self.inlet.animated(),
                Analysis::Tension => self.stress.pending(),
                _ => false,
            }
    }

    pub fn fit(&self, view: View) -> View {
        match (self.open, self.analysis) {
            (true, Analysis::Wind) => self.wind.fit(view),
            (true, Analysis::Inlet) => self.inlet.fit(view),
            _ => view,
        }
    }

    /// Temperature labels on the parts while the Heat tab is open.
    pub fn heat_overlay(&self, ctx: &egui::Context, bounds: egui::Rect, view: View) {
        if self.open && self.analysis == Analysis::Heat {
            self.heat.draw_labels(ctx, bounds, view);
        }
    }

    pub fn showing_stress(&self) -> bool {
        self.open && self.analysis == Analysis::Tension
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
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.drive, DriveMode::Flow, "Flow rate");
            ui.selectable_value(&mut self.drive, DriveMode::Speed, "Mean speed");
            ui.selectable_value(&mut self.drive, DriveMode::Pressure, "Pressure drop");
        });
        egui::Grid::new("simulation-pipe-settings")
            .num_columns(2)
            .min_col_width(98.)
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
                    ui.add(egui::Label::new("Density").wrap(false));
                    ui.label(format!("{:.3} kg/m³", self.fluid.density_kg_m3));
                    ui.end_row();
                    ui.add(egui::Label::new("Viscosity").wrap(false));
                    ui.label(format!("{:.7} Pa·s", self.fluid.viscosity_pa_s));
                    ui.end_row();
                }
                match self.drive {
                    DriveMode::Flow => input(ui, "Flow rate", &mut self.flow_l_min, " L/min", 0.01),
                    DriveMode::Speed => input(ui, "Mean speed", &mut self.speed_m_s, " m/s", 0.001),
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
                DriveMode::Speed => Drive::FlowRate(
                    self.speed_m_s * std::f64::consts::PI * (self.diameter_mm * 0.0005).powi(2),
                ),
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

    pub fn overlay_lines(
        &mut self,
        doc: &Document,
        kernel: &OcctKernel,
        view: View,
        time: f64,
    ) -> Vec<Line> {
        if self.open && self.analysis == Analysis::Wind {
            return self.wind.lines(view);
        }
        if self.showing_inlet() {
            return self.inlet.lines(doc, kernel, view, time);
        }
        Vec::new()
    }
}

pub(crate) fn input(ui: &mut egui::Ui, label: &str, value: &mut f64, unit: &str, speed: f64) {
    ui.add(egui::Label::new(label).wrap(false));
    ui.add(
        egui::DragValue::new(value)
            .suffix(unit)
            .max_decimals(if unit == " Pa·s" { 9 } else { 4 })
            .speed(speed)
            .max_decimals(10),
    );
    ui.end_row();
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
mod scene_reset_tests {
    use super::*;

    #[test]
    fn scene_replacement_resets_only_document_bound_simulation_state() {
        let mut simulation = Panel::default();
        simulation.open = true;
        simulation.analysis = Analysis::Pipe;
        simulation.material = 1;
        simulation.fluid_choice = FluidChoice::Air;
        simulation.fluid = FluidChoice::Air.preset().unwrap();
        simulation.diameter_mm = 8.;
        simulation.length_mm = 500.;
        simulation.drive = DriveMode::Pressure;
        simulation.pressure_pa = 350.;
        simulation.rings = 48;
        simulation.reset_scene();
        assert!(simulation.open);
        assert_eq!(simulation.analysis, Analysis::Pipe);
        assert_eq!(simulation.material, 1);
        assert_eq!(simulation.fluid_choice, FluidChoice::Air);
        assert_eq!(simulation.fluid.density_kg_m3, 1.204);
        assert_eq!(simulation.diameter_mm, 8.);
        assert_eq!(simulation.length_mm, 500.);
        assert_eq!(simulation.drive, DriveMode::Pressure);
        assert_eq!(simulation.pressure_pa, 350.);
        assert_eq!(simulation.rings, 48);
    }
}
