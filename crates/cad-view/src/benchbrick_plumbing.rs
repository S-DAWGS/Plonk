use std::time::{Duration, Instant};

const DOSE_ML: u32 = 300;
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

struct Sim {
    ml: [u32; 5],
    max: [u32; 5],
    action: usize,
    moved: u32,
    content: Content,
    hold_up: u32,
    fault: Option<&'static str>,
}

impl Default for Sim {
    fn default() -> Self {
        Self {
            ml: [400, 400, 900, 0, 0],
            max: [500, 500, 1000, 350, 1000],
            action: 0,
            moved: 0,
            content: Content::Empty,
            hold_up: 5,
            fault: None,
        }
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
                if self.moved == 0 && DOSE_ML > self.max[Tank.id()].saturating_sub(tank) {
                    return Err("Planned dose won't fit in the tank.");
                }
                (DOSE_ML - self.moved).min(CHUNK_ML)
            }
            Rinse => {
                if self.moved == 0 && DOSE_ML > self.max[Tank.id()].saturating_sub(tank) {
                    return Err("Planned rinse won't fit in the tank.");
                }
                (DOSE_ML - self.moved).min(CHUNK_ML)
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
            Fill(_) | Rinse => self.moved >= DOSE_ML,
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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Scenario {
    #[default]
    Baseline,
    SmallTank,
    LowStock,
    WrongResidue,
}

impl Scenario {
    const ALL: [Self; 4] = [
        Self::Baseline,
        Self::SmallTank,
        Self::LowStock,
        Self::WrongResidue,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Baseline => "Baseline water run",
            Self::SmallTank => "Undersized tank",
            Self::LowStock => "Nearly empty stock",
            Self::WrongResidue => "Wrong liquid left in tank",
        }
    }

    fn initial(self) -> Sim {
        let mut sim = Sim::default();
        match self {
            Self::Baseline => {}
            Self::SmallTank => sim.max[Tank.id()] = 275,
            Self::LowStock => sim.ml[Dev.id()] = 5,
            Self::WrongResidue => {
                sim.ml[Tank.id()] = 5;
                sim.content = Content::Blix;
            }
        }
        sim
    }
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    playing: bool,
    timer: Option<Instant>,
    sim: Sim,
    scenario: Scenario,
}

impl Panel {
    fn reset(&mut self) {
        self.sim = self.scenario.initial();
        self.playing = false;
        self.timer = None;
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

        ui.horizontal(|ui| {
            let ready = self.sim.current().is_some() && self.sim.fault.is_none();
            let play = if self.playing { "Pause" } else { "Play" };
            if ui.add_enabled(ready, egui::Button::new(play)).clicked() {
                self.playing = !self.playing;
                self.timer = Some(Instant::now());
            }
            if ui
                .add_enabled(ready && !self.playing, egui::Button::new("Step"))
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                sim: scenario.initial(),
                scenario,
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
