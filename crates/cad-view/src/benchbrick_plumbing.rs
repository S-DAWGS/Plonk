use std::time::{Duration, Instant};

const DOSE_ML: u32 = 300;
const MAX_SETUP_ML: u32 = 10_000;
const CHUNK_ML: u32 = 10;
const HOLD_TICKS: u32 = 6;
const TICK: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Vessel {
    Dev,
    Blix,
    Water,
    Tank,
    Waste,
}
impl Vessel {
    const ALL: [Self; 5] = [Self::Dev, Self::Blix, Self::Water, Self::Tank, Self::Waste];
    fn label(self) -> &'static str {
        match self {
            Self::Dev => "Developer loop",
            Self::Blix => "Blix loop",
            Self::Water => "Rinse bottle",
            Self::Tank => "Shared tank",
            Self::Waste => "Waste jug",
        }
    }
    fn id(self) -> usize {
        self as usize
    }
}
use Vessel::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Fill(Vessel),
    Hold,
    Return(Vessel),
    Rinse,
    Drain,
}
impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Fill(Dev) => "Fill from developer loop",
            Self::Fill(Blix) => "Fill from blix loop",
            Self::Fill(_) => "Fill",
            Self::Hold => "Agitate (time placeholder)",
            Self::Return(Dev) => "Return to developer bottle",
            Self::Return(Blix) => "Return to blix bottle",
            Self::Return(_) => "Return",
            Self::Rinse => "Rinse: clean water to tank",
            Self::Drain => "Drain to waste",
        }
    }

    fn path(self) -> Option<(Vessel, Vessel)> {
        match self {
            Self::Fill(v) => Some((v, Tank)),
            Self::Return(v) => Some((Tank, v)),
            Self::Rinse => Some((Water, Tank)),
            Self::Drain => Some((Tank, Waste)),
            Self::Hold => None,
        }
    }
}
use Action::*;
const CYCLE: [Action; 10] = [
    Fill(Dev),
    Hold,
    Return(Dev),
    Rinse,
    Drain,
    Fill(Blix),
    Hold,
    Return(Blix),
    Rinse,
    Drain,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Content {
    Empty,
    Developer,
    Blix,
    Rinse,
}
impl Content {
    fn loop_content(v: Vessel) -> Self {
        match v {
            Dev => Self::Developer,
            Blix => Self::Blix,
            _ => Self::Rinse,
        }
    }
}

/// Illustrative water-only scenario settings. Applied as a fresh simulation
/// so a run never changes its dose, capacity or hold-up halfway through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Setup {
    dose: u32,
    hold_up: u32,
    initial: [u32; 5],
    max: [u32; 5],
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            dose: DOSE_ML,
            hold_up: 5,
            initial: [400, 400, 900, 0, 0],
            max: [500, 500, 1000, 350, 1000],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VolumeNeed {
    label: &'static str,
    needed: u32,
    available: u32,
}

impl VolumeNeed {
    fn shortage(self) -> u32 { self.needed.saturating_sub(self.available) }
}

impl Setup {
    fn validate(self) -> Result<(), &'static str> {
        if !(1..=MAX_SETUP_ML).contains(&self.dose) {
            return Err("Enter a fill/rinse dose between 1 and 10,000 mL.");
        }
        if self.max.iter().any(|cap| !(1..=MAX_SETUP_ML).contains(cap)) {
            return Err("Every vessel capacity must be between 1 and 10,000 mL.");
        }
        if self.initial[Tank.id()] != 0 {
            return Err("A custom run must start with an empty shared tank.");
        }
        if self.initial.iter().zip(self.max).any(|(&ml, cap)| ml > cap) {
            return Err("A starting amount exceeds its vessel capacity.");
        }
        if self.hold_up > self.dose || self.hold_up > self.max[Tank.id()] {
            return Err("Tank hold-up cannot exceed the dose or tank capacity.");
        }
        // A dose larger than an available stock/capacity is a useful fault
        // scenario, and is diagnosed by the actual cycle, not rejected here.
        Ok(())
    }

    /// Idealized requirements of this exact two-rinse cycle, from its
    /// empty-tank start. Each stock return leaves hold-up; each rinse adds a
    /// dose and drains completely. No physical/tubing/measurement margin.
    fn minimums(self) -> Result<[VolumeNeed; 5], &'static str> {
        self.validate()?;
        let tank_peak = self.dose + self.hold_up;
        Ok([
            VolumeNeed { label: "Starting developer stock", needed: self.dose, available: self.initial[Dev.id()] },
            VolumeNeed { label: "Starting blix stock", needed: self.dose, available: self.initial[Blix.id()] },
            VolumeNeed { label: "Shared tank capacity", needed: tank_peak, available: self.max[Tank.id()] },
            VolumeNeed { label: "Starting rinse water", needed: 2 * self.dose, available: self.initial[Water.id()] },
            VolumeNeed { label: "Starting free waste space", needed: 2 * tank_peak, available: self.max[Waste.id()] - self.initial[Waste.id()] },
        ])
    }

    fn start(self) -> Result<Sim, &'static str> {
        self.validate()?;
        Ok(Sim {
            ml: self.initial,
            max: self.max,
            action: 0,
            moved: 0,
            content: Content::Empty,
            dose: self.dose,
            hold_up: self.hold_up,
            fault: None,
        })
    }
}

struct Sim {
    ml: [u32; 5],
    max: [u32; 5],
    action: usize,
    moved: u32,
    content: Content,
    dose: u32,
    hold_up: u32,
    fault: Option<&'static str>,
}

impl Default for Sim {
    fn default() -> Self {
        Setup::default().start().expect("valid baseline amounts")
    }
}

impl Sim {
    fn current(&self) -> Option<Action> {
        CYCLE.get(self.action).copied()
    }
    fn next(&mut self) {
        self.action += 1;
        self.moved = 0;
    }
    fn tick(&mut self) {
        if self.fault.is_some() {
            return;
        }
        if let Some(action) = self.current() {
            if let Err(reason) = self.advance(action) {
                self.fault = Some(reason);
            }
        }
    }
    fn advance(&mut self, action: Action) -> Result<(), &'static str> {
        let tank = self.ml[Tank.id()];
        let amount = match action {
            Fill(v) => {
                let incoming = Content::loop_content(v);
                if tank > 0 && self.content != incoming {
                    return Err("Different liquid remains in the tank. This loop cannot fill.");
                }
                if self.moved == 0 && self.dose > self.max[Tank.id()].saturating_sub(tank) {
                    return Err("Planned dose won't fit in the tank.");
                }
                (self.dose - self.moved).min(CHUNK_ML)
            }
            Rinse => {
                if self.moved == 0 && self.dose > self.max[Tank.id()].saturating_sub(tank) {
                    return Err("Planned rinse won't fit in the tank.");
                }
                (self.dose - self.moved).min(CHUNK_ML)
            }
            Return(v) => {
                if tank > 0 && self.content != Content::loop_content(v) {
                    return Err("Tank contents cannot be returned to this stock bottle.");
                }
                tank.saturating_sub(self.hold_up).min(CHUNK_ML)
            }
            Drain => tank.min(CHUNK_ML),
            Hold => {
                self.moved += 1;
                if self.moved >= HOLD_TICKS {
                    self.next();
                }
                return Ok(());
            }
        };
        if amount == 0 {
            self.next();
            return Ok(());
        }
        if let Some((from, to)) = action.path() {
            if self.ml[from.id()] < amount {
                return Err("Source is empty or below the volume needed to pump.");
            }
            if amount > self.max[to.id()].saturating_sub(self.ml[to.id()]) {
                return Err("Destination would overflow. Transfer blocked.");
            }
            self.ml[from.id()] -= amount;
            self.ml[to.id()] += amount;
        }
        match action {
            Fill(v) => self.content = Content::loop_content(v),
            Rinse => self.content = Content::Rinse,
            Drain if self.ml[Tank.id()] == 0 => self.content = Content::Empty,
            _ => {}
        }
        self.moved += amount;
        let completed = match action {
            Fill(_) | Rinse => self.moved >= self.dose,
            Return(_) => self.ml[Tank.id()] <= self.hold_up,
            Drain => self.ml[Tank.id()] == 0,
            Hold => false,
        };
        if completed {
            self.next();
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Scenario {
    #[default]
    Baseline,
    SmallTank,
    LowStock,
    WrongResidue,
    Custom,
}

impl Scenario {
    const ALL: [Self; 5] = [
        Self::Baseline,
        Self::SmallTank,
        Self::LowStock,
        Self::WrongResidue,
        Self::Custom,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Baseline => "Baseline water run",
            Self::SmallTank => "Undersized tank",
            Self::LowStock => "Nearly empty stock",
            Self::WrongResidue => "Wrong liquid left in tank",
            Self::Custom => "Custom water run",
        }
    }

    fn initial(self, custom: Setup) -> Result<Sim, &'static str> {
        if self == Self::Custom { return custom.start(); }
        let mut sim = Sim::default();
        match self {
            Self::Baseline => {}
            Self::SmallTank => sim.max[Tank.id()] = 275,
            Self::LowStock => sim.ml[Dev.id()] = 5,
            Self::WrongResidue => {
                sim.ml[Tank.id()] = 5;
                sim.content = Content::Blix;
            }
            Self::Custom => unreachable!(),
        }
        Ok(sim)
    }
}

/// Independent ideal liquid-water heating arithmetic. Not a heater rating,
/// thermal loss model or control system.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WaterHeat {
    volume_ml: f64,
    start_c: f64,
    target_c: f64,
    delivered_w: f64,
}

impl Default for WaterHeat {
    fn default() -> Self {
        Self { volume_ml: 500., start_c: 27., target_c: 39., delivered_w: 9. }
    }
}

struct IdealHeat {
    joules: f64,
    seconds: f64,
}

impl WaterHeat {
    fn estimate(self) -> Result<IdealHeat, &'static str> {
        if ![self.volume_ml, self.start_c, self.target_c, self.delivered_w].iter().all(|v| v.is_finite()) {
            return Err("Enter finite water volume, temperatures and delivered power.");
        }
        if !(1. ..=f64::from(MAX_SETUP_ML)).contains(&self.volume_ml) {
            return Err("Enter a water volume from 1 to 10,000 mL.");
        }
        if !(0.1..=5000.).contains(&self.delivered_w) {
            return Err("Enter positive thermal power delivered to the water (0.1–5,000 W).");
        }
        if !(0. ..=90.).contains(&self.start_c) || !(0. ..=90.).contains(&self.target_c) {
            return Err("Use liquid-water temperatures from 0 to 90 °C in this estimate.");
        }
        if self.target_c < self.start_c {
            return Err("Target temperature must be at least the starting temperature.");
        }
        // Approximate liquid water density of 1 kg/L and specific heat
        // capacity of 4.186 kJ/(kg K), constant delivered thermal power.
        let joules = (self.volume_ml / 1000.) * 4186. * (self.target_c - self.start_c);
        Ok(IdealHeat { joules, seconds: joules / self.delivered_w })
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("Ideal water heat-up estimate", |ui| {
            ui.weak("Independent of the plumbing cycle. Liquid water only.");
            for (label, value, low, high, unit) in [
                ("Water volume", &mut self.volume_ml, 1., f64::from(MAX_SETUP_ML), " mL"),
                ("Starting temperature", &mut self.start_c, 0., 90., " °C"),
                ("Target temperature", &mut self.target_c, 0., 90., " °C"),
                ("Delivered thermal power", &mut self.delivered_w, 0.1, 5000., " W"),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.add(egui::DragValue::new(value).speed(0.1).fixed_decimals(1)
                        .clamp_range(low..=high).suffix(unit));
                });
            }
            ui.weak("Enter thermal watts delivered to the water, not an electrical nameplate rating.");
            match self.estimate() {
                Ok(ideal) => {
                    ui.label(format!("Ideal input energy: {:.3} kJ", ideal.joules / 1000.));
                    ui.strong(format!("Ideal lower-bound time: {:.2} min", ideal.seconds / 60.));
                }
                Err(error) => { ui.colored_label(ui.visuals().error_fg_color, error); }
            }
            ui.small("Assumes 1 kg/L and 4.186 kJ/kg·K, with no heat loss, container heating or phase change. Real heating can take longer. Does not predict another bottle's liquid temperature or control a heater.");
        });
    }
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    playing: bool,
    timer: Option<Instant>,
    sim: Sim,
    scenario: Scenario,
    /// Pending user values and the validated values used by the current run.
    custom: Setup,
    applied_custom: Setup,
    // Independent illustrative heat estimate, never read by the water cycle.
    heat: WaterHeat,
}

impl Panel {
    fn reset(&mut self) {
        self.sim = self.scenario.initial(self.applied_custom).expect("only validated amounts are applied");
        self.playing = false;
        self.timer = None;
    }

    fn apply_custom(&mut self) -> Result<(), &'static str> {
        if self.playing || self.scenario != Scenario::Custom {
            return Err("Choose the custom water run and pause before applying amounts.");
        }
        let sim = self.custom.start()?;
        self.applied_custom = self.custom;
        self.sim = sim;
        self.timer = None;
        Ok(())
    }

    fn pending_custom(&self) -> bool {
        self.scenario == Scenario::Custom && self.custom != self.applied_custom
    }

    fn custom_controls(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled_ui(!self.playing, |ui| {
            ui.strong("Custom amounts (mL)");
            ui.horizontal(|ui| {
                ui.label("Fill/rinse dose");
                ui.add(egui::DragValue::new(&mut self.custom.dose).speed(1.).clamp_range(1..=MAX_SETUP_ML).suffix(" mL"));
            });
            ui.horizontal(|ui| {
                ui.label("Hold-up after stock return");
                ui.add(egui::DragValue::new(&mut self.custom.hold_up).speed(1.).clamp_range(0..=MAX_SETUP_ML).suffix(" mL"));
            });
            egui::Grid::new("benchbrick-custom-amounts").num_columns(3).show(ui, |ui| {
                ui.label("Vessel");
                ui.strong("Start");
                ui.strong("Capacity");
                ui.end_row();
                for vessel in Vessel::ALL {
                    ui.label(vessel.label());
                    let i = vessel.id();
                    if vessel == Tank {
                        ui.label("0 (empty)");
                    } else {
                        ui.add(egui::DragValue::new(&mut self.custom.initial[i]).speed(1.).clamp_range(0..=MAX_SETUP_ML));
                    }
                    ui.add(egui::DragValue::new(&mut self.custom.max[i]).speed(1.).clamp_range(1..=MAX_SETUP_ML));
                    ui.end_row();
                }
            });
        });
        let valid = self.custom.validate();
        if let Err(error) = valid { ui.colored_label(ui.visuals().error_fg_color, error); }
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!self.playing && valid.is_ok(), egui::Button::new("Apply amounts / reset run")).clicked() {
                let _ = self.apply_custom();
            }
            if ui.add_enabled(!self.playing && self.pending_custom(), egui::Button::new("Revert amounts")).clicked() {
                self.custom = self.applied_custom;
            }
        });
        if self.pending_custom() {
            ui.weak("Amounts not applied. Apply them to start a fresh water run, or revert to the active setup.");
        }
        if let Ok(needs) = self.custom.minimums() {
            let short = needs.iter().filter(|need| need.shortage() > 0).count();
            let title = if short == 0 { "Idealized volume minimums · met".to_owned() }
                else { format!("Idealized volume minimums · {short} short") };
            egui::CollapsingHeader::new(title).id_source("benchbrick-volume-minimums").show(ui, |ui| {
                ui.weak(if self.pending_custom() {
                    "For pending amounts (not the active run)."
                } else {
                    "For the active custom setup, from the start of the run."
                });
                for need in needs {
                    let mut text = format!("{}: {} mL needed · {} mL in setup", need.label, need.needed, need.available);
                    if need.shortage() > 0 {
                        text.push_str(&format!(" · short by {} mL", need.shortage()));
                        ui.colored_label(ui.visuals().error_fg_color, text);
                    } else {
                        ui.label(text);
                    }
                }
                ui.small("Empty tank, two rinses, complete drain. Idealized water-model volumes only; real tubing, pump behavior and physical margins are not included.");
            });
        }
    }

    pub fn next_tick(&self) -> Option<Instant> {
        (self.open && self.playing && self.sim.current().is_some() && self.sim.fault.is_none())
            .then(|| self.timer.map_or_else(Instant::now, |last| last + TICK))
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            self.playing = false;
            self.timer = None;
            return;
        }
        let now = Instant::now();
        if self.next_tick().is_some_and(|next| now >= next) {
            self.sim.tick();
            self.timer = Some(now);
        }
        if self.sim.current().is_none() || self.sim.fault.is_some() {
            self.playing = false;
        }
        let mut open = self.open;
        egui::Window::new("Benchbrick plumbing preview")
            .open(&mut open)
            .default_width(425.)
            .vscroll(true)
            .show(ctx, |ui| self.draw(ui));
        self.open = open;
        if !open {
            self.playing = false;
            self.timer = None;
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        ui.label("Water-only prototype • illustrative volumes and timing • no pump control");
        let previous = self.scenario;
        egui::ComboBox::from_label("Test scenario")
            .selected_text(self.scenario.label())
            .show_ui(ui, |ui| {
                for scenario in Scenario::ALL {
                    ui.selectable_value(&mut self.scenario, scenario, scenario.label());
                }
            });
        if previous != self.scenario {
            self.reset();
        }
        if self.scenario == Scenario::Custom {
            self.custom_controls(ui);
            ui.separator();
        }

        ui.horizontal(|ui| {
            let ready = self.sim.current().is_some() && self.sim.fault.is_none();
            let pending = self.pending_custom();
            let play = if self.playing { "Pause" } else { "Play" };
            if ui.add_enabled(ready && (!pending || self.playing), egui::Button::new(play)).clicked() {
                self.playing = !self.playing;
                self.timer = Some(Instant::now());
            }
            if ui
                .add_enabled(ready && !self.playing && !pending, egui::Button::new("Step"))
                .clicked()
            {
                self.sim.tick();
            }
            if ui.button("Reset").clicked() {
                self.reset();
            }
        });
        ui.separator();
        let text = self.sim.current().map_or("Cycle complete", Action::label);
        ui.heading(text);
        ui.small(format!("Active water-model dose: {} mL · hold-up: {} mL", self.sim.dose, self.sim.hold_up));
        if let Some(action) = self.sim.current() {
            ui.label(format!(
                "Stage {} of {}   ·   {} {}",
                self.sim.action + 1,
                CYCLE.len(),
                self.sim.moved,
                if action == Hold { "ticks" } else { "mL moved" }
            ));
        }
        egui::Grid::new("benchbrick-levels")
            .num_columns(2)
            .spacing([12., 6.])
            .show(ui, |ui| {
                for v in Vessel::ALL {
                    ui.label(v.label());
                    let ml = self.sim.ml[v.id()];
                    let max = self.sim.max[v.id()];
                    ui.add(
                        egui::ProgressBar::new(ml as f32 / max as f32)
                            .desired_width(180.)
                            .text(format!("{ml} / {max} mL")),
                    );
                    ui.end_row();
                }
            });
        ui.separator();
        let active = if self.sim.fault.is_none() {
            self.sim.current().and_then(Action::path)
        } else {
            None
        };
        let routes = [
            (Dev, Tank, true, "Developer ↔ Pump A ↔ Tank"),
            (Blix, Tank, true, "Blix ↔ Pump B ↔ Tank"),
            (Water, Tank, false, "Rinse → Pump C → Tank"),
            (Tank, Waste, false, "Tank → Waste drain"),
        ];
        for (a, b, reversible, label) in routes {
            let highlight = active == Some((a, b)) || (reversible && active == Some((b, a)));
            if highlight {
                let (from, to) = active.unwrap_or((a, b));
                ui.strong(format!("{label}   •   {} → {}", from.label(), to.label()));
            } else {
                ui.label(label);
            }
        }
        ui.small("After each stock return, rinse and drain to waste. Drain clearing is an assumption to verify with water.");
        if let Some(fault) = self.sim.fault {
            ui.colored_label(ui.visuals().error_fg_color, fault);
        }
        ui.separator();
        self.heat.ui(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn benchbrick_panel_has_independent_ideal_water_heat_estimate() {
        let ctx = egui::Context::default();
        let mut panel = Panel::default();
        let before = (panel.sim.ml, panel.sim.max, panel.sim.dose, panel.sim.hold_up, panel.sim.action);
        let frame = |panel: &mut Panel, events: Vec<egui::Event>| {
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.,900.))),
                events, ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| panel.draw(ui)); })
        };
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                _ => None,
            }
        }
        let present = |out: &egui::FullOutput, label| out.shapes.iter().any(|s| find(&s.shape, label).is_some());
        let out = frame(&mut panel, vec![]);
        let pos = out.shapes.iter().find_map(|s| find(&s.shape, "Ideal water heat-up estimate"))
            .expect("independent illustrative water heating estimate");
        let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
        frame(&mut panel, vec![egui::Event::PointerMoved(pos), press(true)]);
        frame(&mut panel, vec![press(false)]);
        let mut out = frame(&mut panel, vec![]);
        for _ in 0..20 { out = frame(&mut panel, vec![]); }
        assert!(present(&out, "Water volume"));
        assert!(present(&out, "Starting temperature"));
        assert!(present(&out, "Target temperature"));
        assert!(present(&out, "Delivered thermal power"));
        assert!(present(&out, "Ideal input energy: 25.116 kJ"));
        assert!(present(&out, "Ideal lower-bound time: 46.51 min"));
        panel.heat.target_c = 27.;
        let out = frame(&mut panel, vec![]);
        assert!(present(&out, "Ideal lower-bound time: 0.00 min"));
        panel.heat.target_c = 26.;
        let out = frame(&mut panel, vec![]);
        assert!(present(&out, "Target temperature must be at least the starting temperature."));
        assert!(!present(&out, "Ideal lower-bound time: 46.51 min"));
        assert_eq!((panel.sim.ml, panel.sim.max, panel.sim.dose, panel.sim.hold_up, panel.sim.action), before);
        assert!(!panel.playing);
    }

    #[test]
    fn benchbrick_ideal_water_heat_known_example_and_bounded_inputs() {
        let example = WaterHeat::default();
        let heat = example.estimate().unwrap();
        assert!((heat.joules - 25_116.).abs() < 1e-9);
        assert!((heat.seconds / 60. - 46.5111111111).abs() < 1e-9);
        let zero = WaterHeat { target_c: example.start_c, ..example }.estimate().unwrap();
        assert_eq!(zero.joules, 0.);
        assert_eq!(zero.seconds, 0.);
        let other = WaterHeat { volume_ml: 1000., start_c: 20., target_c: 30., delivered_w: 100. }.estimate().unwrap();
        assert!((other.seconds - 418.6).abs() < 1e-9);
        for invalid in [
            WaterHeat { volume_ml: 0., ..example },
            WaterHeat { volume_ml: 10_001., ..example },
            WaterHeat { delivered_w: 0., ..example },
            WaterHeat { delivered_w: 5001., ..example },
            WaterHeat { delivered_w: f64::INFINITY, ..example },
            WaterHeat { start_c: f64::NAN, ..example },
            WaterHeat { start_c: -1., ..example },
            WaterHeat { target_c: 91., ..example },
            WaterHeat { target_c: 26., ..example },
        ] {
            assert!(invalid.estimate().is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn benchbrick_custom_water_run_is_available_in_actual_panel() {
        let ctx = egui::Context::default();
        let mut panel = Panel::default();
        let frame = |panel: &mut Panel, events: Vec<egui::Event>| {
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 900.))),
                events, ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| panel.draw(ui)); })
        };
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                _ => None,
            }
        }
        let click = |panel: &mut Panel, label: &str| {
            let out = frame(panel, vec![]);
            let pos = out.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap_or_else(|| panic!("Missing {label}"));
            let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(panel, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(panel, vec![press(false)])
        };
        frame(&mut panel, vec![]);
        click(&mut panel, "Baseline water run");
        let popup = frame(&mut panel, vec![]);
        assert!(popup.shapes.iter().any(|s| find(&s.shape, "Custom water run").is_some()),
            "no custom bottle/tank amount scenario");
        click(&mut panel, "Custom water run");
        assert_eq!(panel.scenario, Scenario::Custom);
        panel.custom = custom_setup();
        let before = (panel.sim.ml, panel.sim.max, panel.sim.dose, panel.sim.hold_up, panel.sim.action);
        frame(&mut panel, vec![]);
        assert_eq!((panel.sim.ml, panel.sim.max, panel.sim.dose, panel.sim.hold_up, panel.sim.action), before);
        // Pending values are not silently used in a running demonstration.
        click(&mut panel, "Step");
        assert_eq!(panel.sim.moved, 0);
        click(&mut panel, "Apply amounts / reset run");
        assert_eq!(panel.sim.dose, 250);
        assert_eq!(panel.sim.hold_up, 7);
        assert_eq!(panel.sim.ml, panel.custom.initial);
        assert_eq!(panel.sim.max, panel.custom.max);
        assert!(!panel.pending_custom());
        click(&mut panel, "Step");
        assert_eq!(panel.sim.moved, 10);
        assert_eq!(panel.sim.ml[Tank.id()], 10);
        let before = panel.sim.ml;
        panel.custom.initial[Dev.id()] = 999; // invalid compared with 400 capacity.
        assert!(panel.pending_custom());
        click(&mut panel, "Apply amounts / reset run");
        assert_eq!(panel.sim.ml, before);
        assert_eq!(panel.sim.moved, 10);
        assert_eq!(panel.sim.dose, 250);
        click(&mut panel, "Revert amounts");
        assert!(!panel.pending_custom());
        assert_eq!(panel.sim.ml, before);
        click(&mut panel, "Reset");
        assert_eq!(panel.sim.ml, custom_setup().initial);
        assert_eq!(panel.sim.moved, 0);
        assert_eq!(panel.sim.dose, 250);
    }

    fn custom_setup() -> Setup {
        Setup {
            dose: 250,
            hold_up: 7,
            initial: [320, 320, 600, 0, 0],
            max: [400, 400, 700, 300, 600],
        }
    }

    #[test]
    fn benchbrick_custom_panel_shows_idealized_minimum_volumes_before_running() {
        let ctx = egui::Context::default();
        let mut panel = Panel { scenario: Scenario::Custom, custom: custom_setup(), ..Panel::default() };
        panel.apply_custom().unwrap();
        let frame = |panel: &mut Panel, events: Vec<egui::Event>| {
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.,900.))),
                events, ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| panel.draw(ui)); })
        };
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                _ => None,
            }
        }
        let present = |out: &egui::FullOutput, label| out.shapes.iter().any(|s| find(&s.shape, label).is_some());
        let out = frame(&mut panel, vec![]);
        let pos = out.shapes.iter().find_map(|s| find(&s.shape, "Idealized volume minimums · met"))
            .expect("custom water model has starting capacity guidance");
        let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
        frame(&mut panel, vec![egui::Event::PointerMoved(pos), press(true)]);
        frame(&mut panel, vec![press(false)]);
        let mut out = frame(&mut panel, vec![]);
        for _ in 0..20 { out = frame(&mut panel, vec![]); }
        assert!(present(&out, "Shared tank capacity: 257 mL needed · 300 mL in setup"));
        assert!(present(&out, "Starting free waste space: 514 mL needed · 600 mL in setup"));
        assert!(present(&out, "For the active custom setup, from the start of the run."));
        let before = panel.sim.ml;
        panel.custom.max[Tank.id()] = 250;
        let out = frame(&mut panel, vec![]);
        assert!(present(&out, "Idealized volume minimums · 1 short"));
        assert!(present(&out, "Shared tank capacity: 257 mL needed · 250 mL in setup · short by 7 mL"));
        assert!(present(&out, "For pending amounts (not the active run)."));
        assert_eq!(panel.sim.ml, before);
        assert_eq!(panel.sim.max[Tank.id()], 300);
    }

    #[test]
    fn benchbrick_idealized_minimums_match_actual_cycle_boundaries() {
        fn run(setup: Setup) -> Sim {
            let mut sim = setup.start().unwrap();
            let total: u32 = sim.ml.iter().sum();
            for _ in 0..1000 {
                sim.tick();
                assert_eq!(sim.ml.iter().sum::<u32>(), total);
                assert!(sim.ml.iter().zip(sim.max).all(|(&ml, cap)| ml <= cap));
                if sim.fault.is_some() || sim.current().is_none() { return sim; }
            }
            panic!("cycle did not finish");
        }
        // Exactly the idealized minimums, including a partly filled waste jug.
        let boundary = Setup {
            dose: 250, hold_up: 7,
            initial: [250,250,500,0,13],
            max: [250,250,500,257,527],
        };
        let needs = boundary.minimums().unwrap();
        assert_eq!(needs.map(|n| n.needed), [250,250,257,500,514]);
        assert_eq!(needs.map(|n| n.shortage()), [0; 5]);
        let done = run(boundary);
        assert_eq!(done.fault, None);
        assert_eq!(done.current(), None);
        assert_eq!(done.ml, [243,243,0,0,527]);
        for deficient in 0..5 {
            let mut setup = boundary;
            match deficient {
                0 => setup.initial[Dev.id()] -= 1,
                1 => setup.initial[Blix.id()] -= 1,
                2 => setup.max[Tank.id()] -= 1,
                3 => setup.initial[Water.id()] -= 1,
                4 => setup.max[Waste.id()] -= 1,
                _ => unreachable!(),
            }
            let needs = setup.minimums().unwrap();
            assert_eq!(needs[deficient].shortage(), 1);
            assert_eq!(needs.iter().filter(|n| n.shortage() > 0).count(), 1);
            assert!(run(setup).fault.is_some(), "1 mL deficit {deficient} must not claim idealized completion");
        }
    }

    #[test]
    fn benchbrick_custom_water_run_conserves_amounts_and_flags_real_shortages() {
        fn run(s: &mut Sim) {
            let total: u32 = s.ml.iter().sum();
            for _ in 0..1000 {
                s.tick();
                assert_eq!(s.ml.iter().sum::<u32>(), total);
                assert!(s.ml.iter().zip(s.max).all(|(&m, cap)| m <= cap));
                if s.fault.is_some() || s.current().is_none() { return; }
            }
            panic!("water-model cycle did not finish");
        }
        let mut s = custom_setup().start().unwrap();
        run(&mut s);
        assert_eq!(s.fault, None);
        assert_eq!(s.current(), None);
        assert_eq!(s.ml, [313,313,100,0,514]);
        assert_eq!(s.content, Content::Empty);
        // Smaller than the initial dose, enough for fill but not the rinse
        // after hold-up, low stock/rinse, and too-small waste: all are real
        // simulation faults, not rejected setup values or lost water.
        for (change, expected) in [
            (0, "Planned dose won't fit in the tank."),
            (1, "Planned rinse won't fit in the tank."),
            (2, "Source is empty or below the volume needed to pump."),
            (3, "Source is empty or below the volume needed to pump."),
            (4, "Destination would overflow. Transfer blocked."),
        ] {
            let mut setup = custom_setup();
            match change {
                0 => setup.max[Tank.id()] = 240,
                1 => setup.max[Tank.id()] = 250,
                2 => setup.initial[Dev.id()] = 5,
                3 => setup.initial[Water.id()] = 100,
                4 => setup.max[Waste.id()] = 500,
                _ => unreachable!(),
            }
            let mut s = setup.start().unwrap();
            run(&mut s);
            assert_eq!(s.fault, Some(expected));
        }
    }

    #[test]
    fn benchbrick_custom_setup_rejects_invalid_amounts_and_cannot_change_active_run() {
        let good = custom_setup();
        for invalid in [
            Setup { dose: 0, ..good },
            Setup { dose: MAX_SETUP_ML + 1, ..good },
            Setup { max: [0,400,700,300,600], ..good },
            Setup { initial: [401,320,600,0,0], ..good },
            Setup { initial: [320,320,600,1,0], ..good },
            Setup { hold_up: 251, ..good },
        ] {
            assert!(invalid.start().is_err());
            let mut p = Panel { open: true, scenario: Scenario::Custom, custom: invalid, ..Panel::default() };
            let before = (p.sim.ml, p.sim.dose, p.applied_custom);
            assert!(p.apply_custom().is_err());
            assert_eq!((p.sim.ml, p.sim.dose, p.applied_custom), before);
        }
        let mut p = Panel { open: true, scenario: Scenario::Custom, custom: good, ..Panel::default() };
        p.apply_custom().unwrap();
        p.sim.tick();
        let before = p.sim.ml;
        p.playing = true;
        p.custom.dose = 200;
        assert!(p.apply_custom().is_err());
        assert_eq!(p.sim.ml, before);
        assert_eq!(p.sim.dose, 250);
        assert_eq!(p.applied_custom.dose, 250);
        p.sim.tick();
        assert_eq!(p.sim.moved, 20);
        p.playing = false;
        p.apply_custom().unwrap();
        assert_eq!(p.sim.dose, 200);
        assert_eq!(p.sim.moved, 0);
        assert_eq!(p.sim.ml, good.initial);
    }

    #[test]
    fn benchbrick_cycle_keeps_separate_stock_and_conserves_water() {
        let mut s = Sim::default();
        let initial: u32 = s.ml.iter().sum();
        for _ in 0..400 {
            s.tick();
            assert_eq!(s.ml.iter().sum::<u32>(), initial);
            assert!(s.ml.iter().zip(&s.max).all(|(ml, cap)| ml <= cap));
        }
        assert_eq!(s.fault, None);
        assert_eq!(s.current(), None);
        assert_eq!(s.ml, [395, 395, 300, 0, 610]);
        assert_eq!(s.content, Content::Empty);
    }

    #[test]
    fn benchbrick_blocks_overflow_or_dry_source_without_moving_water() {
        for (stock, cap) in [(5, 350), (400, 290)] {
            let mut s = Sim::default();
            s.ml[Dev.id()] = stock;
            s.max[Tank.id()] = cap;
            let before = s.ml;
            s.tick();
            assert!(s.fault.is_some());
            assert_eq!(s.ml, before);
        }
    }

    #[test]
    fn benchbrick_scenarios_block_and_panel_stops_scheduling() {
        for scenario in [
            Scenario::SmallTank,
            Scenario::LowStock,
            Scenario::WrongResidue,
        ] {
            let now = Instant::now();
            let mut p = Panel {
                open: true,
                playing: true,
                timer: Some(now),
                sim: scenario.initial(Setup::default()).unwrap(),
                scenario,
                ..Panel::default()
            };
            assert_eq!(p.next_tick(), Some(now + TICK));
            let before = p.sim.ml;
            p.sim.tick();
            assert!(p.sim.fault.is_some());
            assert_eq!(p.sim.ml, before);
            assert_eq!(p.next_tick(), None);
            p.reset();
            assert_eq!(p.sim.fault, None);
            assert!(!p.playing);
            assert_eq!(p.next_tick(), None);
        }
    }

    #[test]
    fn benchbrick_blocks_incompatible_residue_or_wrong_stock_return() {
        for action in [Fill(Blix), Return(Blix)] {
            let mut s = Sim::default();
            s.ml[Tank.id()] = 5;
            s.content = Content::Developer;
            let before = s.ml;
            assert!(s.advance(action).is_err());
            assert_eq!(s.ml, before);
        }
    }
}
