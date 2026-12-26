#[path = "heat_field.rs"]
mod heat_field;

use crate::{
    camera::{Line, View},
    flow, stress, thermal, wind,
};
use cad_model::{BodyId, Document};
use cad_occt::OcctKernel;
use cad_sim::{elasticity::{rectangular_cantilever_frequency_hz, tipping_angle_deg}, pipe::{Drive, Fluid, Pipe, PipeResult}};
use cad_sim::elasticity::ColumnEndCondition;
use egui::{Color32, Pos2, Sense, Stroke, Vec2};

use crate::sim_export::{self, Exports, Sheet};
use crate::sim_hub::{self, Sim as Analysis, Verdict};

impl Analysis {
    fn trust(self) -> crate::sim_trust::Sim {
        use crate::sim_trust::Sim;
        match self {
            Self::Wind => Sim::Airflow,
            Self::Inlet => Sim::Inlet,
            Self::Tension => Sim::Stress,
            Self::Buckling => Sim::Buckling,
            Self::Pipe => Sim::Pipe,
            Self::Heat => Sim::Heat,
            Self::HeatField => Sim::HeatField,
            Self::Flex => Sim::Flex,
            Self::Tipping => Sim::Tipping,
            Self::FitCheck => Sim::Fit,
            Self::Motion => Sim::Motion,
            Self::Circuit => Sim::Circuit,
        }
    }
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

/// Last tipping result: angle (degrees), footprint low and high corner, centre of mass (mm).
type Tipping = (f64, [f64; 3], [f64; 3], [f64; 3]);

pub struct Panel {
    pub open: bool,
    pub inlet: flow::Preview,
    pub wind: wind::Panel,
    analysis: Analysis,
    hub: sim_hub::Hub,
    /// Scene signature worked out for one `Document::bodies_revision`.
    signature: sim_hub::SceneSignature,
    exports: Exports,
    scene_name: String,
    /// Last tipping result: angle (degrees), footprint low and high corner, centre of mass (mm).
    tipping: Option<Tipping>,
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
    bends_90: usize,
    flow_preview: Option<(Pipe, Result<PipeResult, &'static str>)>,
    beam_length_mm: f64,
    beam_width_mm: f64,
    beam_thickness_mm: f64,
    beam_young_mpa: f64,
    beam_density_kg_m3: f64,
    beam_tip_mass_g: f64,
    buckling_length_mm: f64,
    buckling_diameter_mm: f64,
    buckling_young_mpa: f64,
    buckling_ends: ColumnEndCondition,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            analysis: Analysis::Wind,
            hub: sim_hub::Hub::default(),
            signature: sim_hub::SceneSignature::default(),
            exports: Exports::default(),
            scene_name: String::new(),
            tipping: None,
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
            bends_90: 0,
            flow_preview: None,
            beam_length_mm: 100.,
            beam_width_mm: 10.,
            beam_thickness_mm: 2.,
            beam_young_mpa: 2000.,
            beam_density_kg_m3: 1240.,
            beam_tip_mass_g: 10.,
            buckling_length_mm: 100.0,
            buckling_diameter_mm: 5.0,
            buckling_young_mpa: 3000.0,
            buckling_ends: ColumnEndCondition::PinnedPinned,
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
            crate::units::section_header(ui, "Simulation");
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
        let signature = self.signature.of(doc);
        if let Some(sim) = self.hub.show(ui, signature) {
            self.analysis = sim;
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for (sim, label) in sim_hub::tabs() {
                ui.selectable_value(&mut self.analysis, sim, label);
            }
        });
        ui.separator();
        crate::sim_trust::assumes_line(ui, self.analysis.trust());
        ui.add_space(4.);
        if self.analysis != Analysis::Wind {
            self.wind.close_release();
        }
        if self.analysis != Analysis::HeatField {
            self.heat_field.hide();
        }
        let verdict = match self.analysis {
            Analysis::HeatField => {
                self.heat_field.show(ui, doc, kernel);
                self.heat_field.verdict()
            }
            Analysis::Tipping => tipping_panel(ui, doc, selected, kernel, &mut self.tipping),
            Analysis::Wind => {
                self.wind
                    .show(ui, doc, kernel, self.inlet.angles(), selected);
                self.wind.verdict()
            }
            Analysis::Inlet => {
                self.inlet.show(ui, doc, selected, kernel);
                self.inlet.verdict()
            }
            Analysis::Pipe => self.flow_controls(ui),
            Analysis::Flex => self.flex_controls(ui),
            Analysis::Buckling => self.buckling_controls(ui, doc, selected),
            Analysis::Tension => {
                self.stress.show(ui, doc, kernel);
                self.stress.verdict()
            }
            Analysis::Heat => {
                let material = &crate::print_profile::MATERIALS
                    [self.material.min(crate::print_profile::MATERIALS.len() - 1)];
                let speed = self.wind.recorded_speed();
                self.heat.show(ui, doc, kernel, material, speed);
                self.heat.verdict(material)
            }
            // These live in other workspaces and have no tab here.
            Analysis::FitCheck | Analysis::Motion | Analysis::Circuit => None,
        };
        if let Some(verdict) = &verdict {
            ui.separator();
            verdict.show(ui);
            self.hub.record(self.analysis, signature, verdict);
        }
        if let Some(sheet) = self.sheet(doc, verdict.as_ref()) {
            let scene = self.scene_name.clone();
            self.exports.menu(ui, &sheet, &scene);
        }
    }

    /// The scene's file name, used in the default names of saved results.
    pub fn set_scene_name(&mut self, name: String) {
        self.scene_name = name;
    }

    /// A picture the "Save results…" menu asked for, to be drawn by the app.
    pub fn take_png_request(&mut self) -> Option<sim_export::PngRequest> {
        self.exports.take_png()
    }

    pub fn finish_png(&mut self, message: String) {
        self.exports.message = Some(message);
    }

    /// What the open tab can save, if it has a result. One line per tab.
    fn sheet(&self, doc: &Document, verdict: Option<&Verdict>) -> Option<Sheet> {
        match self.analysis {
            Analysis::Wind => self.wind.sheet(doc, verdict),
            Analysis::Inlet => self.inlet.sheet(verdict),
            Analysis::Tension => self.stress.sheet(verdict),
            Analysis::Heat => {
                let material = &crate::print_profile::MATERIALS
                    [self.material.min(crate::print_profile::MATERIALS.len() - 1)];
                self.heat.sheet(material, verdict)
            }
            Analysis::HeatField => self.heat_field.sheet(doc, verdict),
            Analysis::Pipe => match &self.flow_preview {
                Some((case, Ok(result))) if *case == self.pipe_case() => Some(pipe_sheet(case, result, verdict)),
                _ => None,
            },
            Analysis::Flex => flex_sheet(
                [self.beam_length_mm, self.beam_width_mm, self.beam_thickness_mm],
                [self.beam_young_mpa, self.beam_density_kg_m3, self.beam_tip_mass_g],
                verdict,
            ),
            Analysis::Buckling => buckling_sheet(
                self.buckling_length_mm,
                self.buckling_diameter_mm,
                self.buckling_young_mpa,
                self.buckling_ends,
                verdict,
            ),
            Analysis::Tipping => self.tipping.map(|(angle, low, high, com)| tipping_sheet(angle, low, high, com, verdict)),
            Analysis::FitCheck | Analysis::Motion | Analysis::Circuit => None,
        }
    }

    fn pipe_case(&self) -> Pipe {
        Pipe {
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
            bends_90: self.bends_90,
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

    /// Euler estimate for a circular column using mm, MPa and N.
    pub fn euler_buckling_load_n(
        length_mm: f64,
        diameter_mm: f64,
        young_mpa: f64,
        ends: ColumnEndCondition,
    ) -> Option<f64> {
        cad_sim::elasticity::euler_buckling_load_n(length_mm, diameter_mm, young_mpa, ends)
    }

    fn buckling_controls(&mut self, ui: &mut egui::Ui, doc: &Document, selected: Option<BodyId>) -> Option<Verdict> {
        ui.heading("Euler buckling estimate");
        if let Some(id) = selected {
            ui.label(doc.body_info(id).name);
        } else {
            ui.weak("Select a rod or post to identify the part.");
        }
        ui.weak("Ideal straight circular column · elastic, concentric loading");
        egui::Grid::new("buckling-inputs").show(ui, |ui| {
            input(ui, "Length", &mut self.buckling_length_mm, " mm", 1.0);
            input(ui, "Diameter", &mut self.buckling_diameter_mm, " mm", 0.1);
            input(ui, "Young’s modulus", &mut self.buckling_young_mpa, " MPa", 100.0);
        });
        egui::ComboBox::from_label("End condition")
            .selected_text(match self.buckling_ends {
                ColumnEndCondition::PinnedPinned => "Pinned–pinned",
                ColumnEndCondition::FixedPinned => "Fixed–pinned",
                ColumnEndCondition::FixedFixed => "Fixed–fixed",
                ColumnEndCondition::FixedFree => "Fixed–free",
            })
            .show_ui(ui, |ui| {
                for (condition, label) in [
                    (ColumnEndCondition::PinnedPinned, "Pinned–pinned"),
                    (ColumnEndCondition::FixedPinned, "Fixed–pinned"),
                    (ColumnEndCondition::FixedFixed, "Fixed–fixed"),
                    (ColumnEndCondition::FixedFree, "Fixed–free"),
                ] {
                    ui.selectable_value(&mut self.buckling_ends, condition, label);
                }
            });
        let load = Self::euler_buckling_load_n(
            self.buckling_length_mm,
            self.buckling_diameter_mm,
            self.buckling_young_mpa,
            self.buckling_ends,
        )
        .filter(|load| load.is_finite());
        match load {
            Some(load) => ui.strong(format!("Estimated critical load  {:.3} N", load)),
            None => ui.colored_label(Color32::LIGHT_RED, "Enter positive finite dimensions and modulus."),
        };
        ui.weak("Euler theory ignores imperfections, creep, print anisotropy and material failure.");
        load.map(buckling_verdict)
    }

    fn flow_controls(&mut self, ui: &mut egui::Ui) -> Option<Verdict> {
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
                ui.label("90° bends");
                ui.add(egui::DragValue::new(&mut self.bends_90).clamp_range(0..=100));
                ui.end_row();
            });
        ui.weak("Use fluid properties at operating temperature. Each 90° bend adds an estimated K = 0.9 loss.");
        let case = self.pipe_case();
        if ui.button("Run flow preview").clicked() {
            self.flow_preview = Some((case, case.run()));
        }
        if let Some((computed, result)) = &self.flow_preview {
            if *computed != case {
                ui.weak("Inputs changed. Run the preview to update the results.");
                return None;
            }
            return match result {
                Ok(preview) => {
                    flow_results(ui, preview);
                    Some(sim_hub::pipe_verdict(preview.reynolds))
                }
                Err(error) => {
                    ui.colored_label(Color32::LIGHT_RED, *error);
                    Some(Verdict::new(sim_hub::Level::Bad, *error))
                }
            };
        }
        None
    }

    fn flex_controls(&mut self, ui: &mut egui::Ui) -> Option<Verdict> {
        ui.label("Rectangular cantilever · first bending mode estimate.");
        crate::sim_setup::show(
            ui,
            &crate::sim_setup::cantilever(
                self.beam_length_mm,
                self.beam_width_mm,
                self.beam_thickness_mm,
                self.beam_young_mpa,
                self.beam_density_kg_m3,
            ),
        );
        egui::Grid::new("simulation-cantilever-settings")
            .num_columns(2)
            .min_col_width(98.)
            .show(ui, |ui| {
                input(ui, "Length", &mut self.beam_length_mm, " mm", 1.);
                input(ui, "Width", &mut self.beam_width_mm, " mm", 0.5);
                input(ui, "Thickness", &mut self.beam_thickness_mm, " mm", 0.2);
                input(ui, "Young’s modulus", &mut self.beam_young_mpa, " MPa", 10.);
                input(ui, "Material density", &mut self.beam_density_kg_m3, " kg/m³", 1.);
                input(ui, "Tip mass", &mut self.beam_tip_mass_g, " g", 0.1);
            });
        let verdict = match rectangular_cantilever_frequency_hz(
            self.beam_length_mm,
            self.beam_width_mm,
            self.beam_thickness_mm,
            self.beam_young_mpa,
            self.beam_density_kg_m3,
            self.beam_tip_mass_g,
        ) {
            Ok(frequency) => {
                ui.strong(format!("Estimated first bending frequency  {frequency:.2} Hz"));
                Some(sim_hub::flex_verdict(frequency))
            }
            Err(error) => {
                ui.colored_label(Color32::LIGHT_RED, error);
                None
            }
        };
        ui.weak("Uniform beam, small deflection, ideal clamp; printed anisotropy and joint compliance are not included.");
        verdict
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

fn tipping_panel(
    ui: &mut egui::Ui,
    doc: &Document,
    selected: Option<BodyId>,
    kernel: &dyn cad_plop::Plop,
    last: &mut Option<Tipping>,
) -> Option<Verdict> {
    *last = None;
    ui.weak("Gravity-only estimate · uniform-density CAD body, level rectangular XY footprint.");
    ui.label("Ignores desk friction, cable pulls, attached mass and flexibility.");
    crate::sim_setup::show(ui, &crate::sim_setup::tipping(selected.is_some(), true));
    let Some(id) = selected else {
        ui.label("Select one solid to estimate its first tipping angle.");
        return None;
    };
    let Some(body) = doc.index_of(id).and_then(|index| doc.bodies().get(index)) else {
        ui.label("Selected body is unavailable.");
        return None;
    };
    let (Ok(facts), Ok(mesh)) = (kernel.facts(body), kernel.mesh(body)) else {
        ui.label("Could not evaluate the selected solid.");
        return None;
    };
    let Some(com) = crate::inspector::balance_point(&facts) else {
        ui.label("A closed CAD solid is required for its uniform-density centre of mass.");
        return None;
    };
    let vertices = &mesh.vertices;
    let mut lower = [f64::INFINITY; 3];
    let mut upper = [f64::NEG_INFINITY; 3];
    for point in vertices {
        for axis in 0..3 {
            lower[axis] = lower[axis].min(point[axis]);
            upper[axis] = upper[axis].max(point[axis]);
        }
    }
    match tipping_angle_deg(lower, upper, com) {
        Some(angle) => {
            *last = Some((angle, lower, upper, com));
            ui.strong(format!("Estimated first tipping angle: {}", crate::units::deg(angle)));
            Some(sim_hub::tipping_verdict(angle))
        }
        None => {
            ui.label("Could not calculate an angle for this footprint and centre of mass.");
            None
        }
    }
}

fn buckling_verdict(load_n: f64) -> Verdict {
    Verdict::new(sim_hub::Level::Ok, format!("OK: Euler estimate buckles at about {load_n:.1} N (an upper bound)"))
}

fn pipe_sheet(case: &Pipe, result: &PipeResult, verdict: Option<&Verdict>) -> Sheet {
    let sheet = Sheet::new("Pipe flow")
        .input("Inside diameter", case.diameter_m * 1000., 3, "mm")
        .input("Length", case.length_m * 1000., 1, "mm")
        .input("Fluid density", case.fluid.density_kg_m3, 3, "kg/m³")
        .input("Fluid viscosity", case.fluid.viscosity_pa_s, 7, "Pa·s")
        .input("Radial rings", case.rings as f64, 0, "")
        .input("90° bends", case.bends_90 as f64, 0, "");
    let sheet = match case.drive {
        Drive::FlowRate(flow) => sheet.input("Flow rate", flow_m3_s_to_l_min(flow), 5, "L/min"),
        Drive::PressureDrop(pa) => sheet.input("Pressure drop", pa, 3, "Pa"),
    };
    let rings = result.radial_velocity_m_s.len().max(1) as f64;
    let rows = result
        .radial_velocity_m_s
        .iter()
        .enumerate()
        .map(|(i, v)| vec![i.to_string(), sim_export::num((i as f64 + 0.5) / rings, 4), sim_export::num(*v, 6)])
        .collect();
    sheet
        .result("Pressure drop", result.pressure_drop_pa, 5, "Pa")
        .result("Pressure drop", pressure_pa_to_kpa(result.pressure_drop_pa), 5, "kPa")
        .result("Flow rate", flow_m3_s_to_l_min(result.flow_m3_s), 5, "L/min")
        .result("Reynolds number", result.reynolds, 1, "")
        .result("Mean velocity", result.mean_velocity_m_s, 5, "m/s")
        .result("Difference from Hagen–Poiseuille", 100. * result.analytical_relative_error, 4, "%")
        .verdict(verdict)
        .points("Axial speed from centre to wall", &["Ring", "Radius (fraction of wall)", "Speed (m/s)"], rows)
}

fn flex_sheet(beam: [f64; 3], material: [f64; 3], verdict: Option<&Verdict>) -> Option<Sheet> {
    let [length, width, thickness] = beam;
    let [young, density, tip] = material;
    let frequency = rectangular_cantilever_frequency_hz(length, width, thickness, young, density, tip).ok()?;
    Some(
        Sheet::new("Flex")
            .input("Length", length, 2, "mm")
            .input("Width", width, 2, "mm")
            .input("Thickness", thickness, 2, "mm")
            .input("Young’s modulus", young, 0, "MPa")
            .input("Material density", density, 0, "kg/m³")
            .input("Tip mass", tip, 2, "g")
            .result("First bending frequency", frequency, 2, "Hz")
            .verdict(verdict),
    )
}

fn buckling_sheet(
    length_mm: f64,
    diameter_mm: f64,
    young_mpa: f64,
    ends: ColumnEndCondition,
    verdict: Option<&Verdict>,
) -> Option<Sheet> {
    let load = Panel::euler_buckling_load_n(length_mm, diameter_mm, young_mpa, ends).filter(|l| l.is_finite())?;
    let ends = match ends {
        ColumnEndCondition::PinnedPinned => "Pinned–pinned",
        ColumnEndCondition::FixedPinned => "Fixed–pinned",
        ColumnEndCondition::FixedFixed => "Fixed–fixed",
        ColumnEndCondition::FixedFree => "Fixed–free",
    };
    Some(
        Sheet::new("Buckling")
            .input("Length", length_mm, 2, "mm")
            .input("Diameter", diameter_mm, 2, "mm")
            .input("Young’s modulus", young_mpa, 0, "MPa")
            .input_text("End condition", ends)
            .result("Critical load", load, 3, "N")
            .verdict(verdict),
    )
}

fn tipping_sheet(angle: f64, low: [f64; 3], high: [f64; 3], com: [f64; 3], verdict: Option<&Verdict>) -> Sheet {
    Sheet::new("Tipping")
        .input("Footprint width (X)", high[0] - low[0], 2, "mm")
        .input("Footprint depth (Y)", high[1] - low[1], 2, "mm")
        .input("Height", high[2] - low[2], 2, "mm")
        .result("First tipping angle", angle, 1, "°")
        .verdict(verdict)
        .points(
            "Centre of mass (uniform density)",
            &["Axis", "Position (mm)"],
            ["X", "Y", "Z"].iter().zip(com).map(|(a, v)| vec![(*a).to_string(), sim_export::num(v, 3)]).collect(),
        )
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
    ui.strong(format!(
        "Pressure drop  {:.5} Pa  ({:.5} kPa)",
        result.pressure_drop_pa,
        pressure_pa_to_kpa(result.pressure_drop_pa)
    ));
    ui.label(format!(
        "Flow {:.5} L/min  ({:.8} m³/s)  ·  Reynolds {:.1}",
        flow_m3_s_to_l_min(result.flow_m3_s),
        result.flow_m3_s,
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

fn flow_m3_s_to_l_min(flow_m3_s: f64) -> f64 {
    flow_m3_s * 60_000.
}

fn pressure_pa_to_kpa(pressure_pa: f64) -> f64 {
    pressure_pa / 1_000.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulations_in_this_file_save_header_units_and_verdict() {
        let v = Verdict::new(sim_hub::Level::Ok, "OK: test");
        let pipe = Pipe {
            diameter_m: 0.01,
            length_m: 1.,
            fluid: Fluid { density_kg_m3: 998., viscosity_pa_s: 0.001002 },
            drive: Drive::FlowRate(0.25 / 60_000.),
            rings: 8,
            bends_90: 0,
        };
        let result = pipe.run().unwrap();
        let sheets = [
            pipe_sheet(&pipe, &result, Some(&v)),
            flex_sheet([100., 10., 2.], [2000., 1240., 10.], Some(&v)).unwrap(),
            buckling_sheet(100., 5., 3000., ColumnEndCondition::PinnedPinned, Some(&v)).unwrap(),
            tipping_sheet(33.4, [0.; 3], [40., 30., 20.], [20., 15., 8.], Some(&v)),
        ];
        for sheet in sheets {
            let csv = sheet.to_csv("Box");
            assert!(csv.contains("Section,Name,Value,Unit\r\n"), "{csv}");
            assert!(csv.contains("Verdict,OK: test"), "{csv}");
            assert!(csv.lines().any(|l: &str| l.starts_with("Result,") && (l.ends_with(",N") || l.ends_with(",Hz") || l.ends_with(",°") || l.ends_with(",Pa"))), "{csv}");
        }
        assert!(flex_sheet([0., 10., 2.], [2000., 1240., 10.], None).is_none());
    }

    #[test]
    fn converts_flow_to_litres_per_minute() {
        assert_eq!(flow_m3_s_to_l_min(0.001), 60.);
        assert_eq!(flow_m3_s_to_l_min(0.), 0.);
        assert_eq!(flow_m3_s_to_l_min(-0.001), -60.);
    }

    #[test]
    fn converts_pressure_to_kilopascals() {
        assert_eq!(pressure_pa_to_kpa(1_000.), 1.);
        assert_eq!(pressure_pa_to_kpa(17.), 0.017);
        assert_eq!(pressure_pa_to_kpa(0.), 0.);
        assert_eq!(pressure_pa_to_kpa(-1_000.), -1.);
    }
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
