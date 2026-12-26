//! The Simulation overview: one table of every analysis, a status for each,
//! and the plain verdict line every simulation panel draws the same way.

use egui::Color32;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// Every analysis. To add one, add a variant and a row in `ROWS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Sim {
    Wind,
    Inlet,
    Tension,
    Buckling,
    Pipe,
    Heat,
    HeatField,
    Flex,
    Tipping,
    FitCheck,
    Motion,
    Circuit,
}

/// Where a row's button leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Where {
    /// A tab of the Simulation panel, with its tab label.
    Tab(&'static str),
    /// Lives in another workspace; the text says how to get there.
    Elsewhere(&'static str),
}

pub(crate) struct Row {
    pub sim: Sim,
    pub name: &'static str,
    pub tells: &'static str,
    pub needs: &'static str,
    pub place: Where,
    /// The answer depends on the bodies in the scene, so changing them makes it out of date.
    pub uses_scene: bool,
    /// Re-solves by itself when the scene changes (no Run button to press again).
    pub auto: bool,
}

pub(crate) const ROWS: [Row; 12] = [
    Row { sim: Sim::Wind, name: "Airflow", tells: "How air moves around your part.", needs: "a visible body", place: Where::Tab("Airflow"), uses_scene: true, auto: false },
    Row { sim: Sim::Inlet, name: "Inlet", tells: "Where incoming air or water first hits the part.", needs: "an inlet position", place: Where::Tab("Inlet"), uses_scene: true, auto: false },
    Row { sim: Sim::Pipe, name: "Pipe flow", tells: "Pressure drop and speed profile in a straight pipe.", needs: "a fluid, diameter and length", place: Where::Tab("Pipe"), uses_scene: false, auto: true },
    Row { sim: Sim::Tension, name: "Stress", tells: "Where a part bends or breaks under a load.", needs: "a clamped face, a loaded face and a material", place: Where::Tab("Stress"), uses_scene: true, auto: false },
    Row { sim: Sim::Buckling, name: "Buckling", tells: "The load at which a slender rod or post starts to bow.", needs: "a length, diameter, modulus and end condition", place: Where::Tab("Buckling"), uses_scene: false, auto: true },
    Row { sim: Sim::Heat, name: "Heat", tells: "How hot the box and the parts inside get.", needs: "a box, a material and watts on a part", place: Where::Tab("Heat"), uses_scene: true, auto: true },
    Row { sim: Sim::HeatField, name: "Heat field", tells: "Where the hot spots are inside the box.", needs: "an enclosure body and watts on a part", place: Where::Tab("Heat Field"), uses_scene: true, auto: false },
    Row { sim: Sim::Flex, name: "Flex", tells: "How fast a thin beam wobbles.", needs: "length, width, thickness and a material", place: Where::Tab("Flex"), uses_scene: false, auto: true },
    Row { sim: Sim::Tipping, name: "Tipping", tells: "How far a part can lean before it falls over.", needs: "one selected solid", place: Where::Tab("Tipping"), uses_scene: true, auto: true },
    Row { sim: Sim::FitCheck, name: "Fit check", tells: "Whether parts clear each other with the gaps you want.", needs: "two or more bodies", place: Where::Elsewhere("Menu: Fit Check"), uses_scene: true, auto: false },
    Row { sim: Sim::Motion, name: "Motion", tells: "How joints move and where they collide.", needs: "joints between bodies", place: Where::Elsewhere("Menu: Motion Studio"), uses_scene: true, auto: false },
    Row { sim: Sim::Circuit, name: "Circuit", tells: "Voltages and currents in a DC circuit.", needs: "a schematic with a power source", place: Where::Elsewhere("Electronics workspace: Run"), uses_scene: false, auto: false },
];

pub(crate) fn row(sim: Sim) -> &'static Row {
    ROWS.iter().find(|r| r.sim == sim).expect("every sim has a row")
}

/// Tab labels in the order shown.
pub(crate) fn tabs() -> impl Iterator<Item = (Sim, &'static str)> {
    ROWS.iter().filter_map(|r| match r.place {
        Where::Tab(label) => Some((r.sim, label)),
        Where::Elsewhere(_) => None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    NotRun,
    UpToDate,
    OutOfDate,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::NotRun => "Not run",
            Self::UpToDate => "Up to date",
            Self::OutOfDate => "Out of date",
        }
    }
}

/// `last` is the scene signature when the sim last produced a result.
pub(crate) fn status(last: Option<u64>, now: u64) -> Status {
    match last {
        None => Status::NotRun,
        Some(then) if then == now => Status::UpToDate,
        Some(_) => Status::OutOfDate,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    Ok,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Verdict {
    pub level: Level,
    pub text: String,
}

impl Verdict {
    pub fn new(level: Level, text: impl Into<String>) -> Self {
        Self { level, text: text.into() }
    }

    /// The worse of two verdicts (the first wins a tie).
    pub fn worst(self, other: Option<Verdict>) -> Verdict {
        match other {
            Some(o) if o.level > self.level => o,
            _ => self,
        }
    }

    pub fn colour(&self) -> Color32 {
        match self.level {
            Level::Ok => Color32::from_rgb(120, 200, 130),
            Level::Warn => Color32::from_rgb(240, 190, 80),
            Level::Bad => Color32::from_rgb(240, 90, 80),
        }
    }

    /// The same small coloured line in every simulation panel.
    pub fn show(&self, ui: &mut egui::Ui) {
        ui.add_space(2.);
        ui.colored_label(self.colour(), egui::RichText::new(&self.text).strong());
    }
}

/// Hottest part against the limit the maker set; warns within 5 °C.
pub(crate) fn heat_verdict(part: &str, hottest_c: f64, limit_c: f64) -> Verdict {
    if hottest_c >= limit_c {
        Verdict::new(Level::Bad, format!("Too hot: {part} {hottest_c:.0} °C, over the {limit_c:.0} °C limit"))
    } else if hottest_c >= limit_c - 5. {
        Verdict::new(Level::Warn, format!("Close: {part} {hottest_c:.0} °C, within 5 °C of the {limit_c:.0} °C limit"))
    } else {
        Verdict::new(Level::Ok, format!("OK: hottest {hottest_c:.0} °C, under {limit_c:.0} °C limit"))
    }
}

/// Wall plastic against where it softens; warns within 10 °C.
pub(crate) fn softening_verdict(material: &str, touching_c: f64, softens_c: f64) -> Option<Verdict> {
    if touching_c >= softens_c {
        Some(Verdict::new(Level::Bad, format!("Too hot: {material} softens at {softens_c:.0} °C, inside reaches {touching_c:.0} °C")))
    } else if touching_c >= softens_c - 10. {
        Some(Verdict::new(Level::Warn, format!("Close: inside {touching_c:.0} °C, within 10 °C of where {material} softens ({softens_c:.0} °C)")))
    } else {
        None
    }
}

/// Print safety factor: under 1 breaks, 1 to 2 is marginal, 2 or more is comfortable.
pub(crate) fn stress_verdict(safety_factor: f64, split_utilization: f64) -> Verdict {
    if split_utilization >= 1. {
        Verdict::new(Level::Bad, format!("Layers split: {split_utilization:.2}x the bond limit (needs under 1)"))
    } else if safety_factor < 1. {
        Verdict::new(Level::Bad, format!("Likely to break: safety factor {safety_factor:.2}x (needs 1 or more)"))
    } else if safety_factor < 2. {
        Verdict::new(Level::Warn, format!("Marginal: safety factor {safety_factor:.2}x (2 or more is comfortable)"))
    } else {
        Verdict::new(Level::Ok, format!("OK: safety factor {safety_factor:.2}x (2 or more is comfortable)"))
    }
}

/// Heat field has no limit field of its own, so the text states the 60 °C used.
pub(crate) fn heat_field_verdict(hottest_c: f64, converged: bool) -> Verdict {
    const LIMIT_C: f64 = 60.;
    if hottest_c >= LIMIT_C {
        Verdict::new(Level::Bad, format!("Too hot: hottest point {hottest_c:.0} °C, over 60 °C (PLA starts to sag)"))
    } else if !converged {
        Verdict::new(Level::Warn, format!("Not settled yet: hottest point {hottest_c:.0} °C and still changing"))
    } else {
        Verdict::new(Level::Ok, format!("OK: hottest point {hottest_c:.0} °C, under 60 °C"))
    }
}

/// Laminar pipe model is valid under Reynolds 2300; 2300 to 4000 is a grey zone.
pub(crate) fn pipe_verdict(reynolds: f64) -> Verdict {
    if reynolds >= 4000. {
        Verdict::new(Level::Bad, format!("Turbulent (Re {reynolds:.0}): this laminar result is not valid above Re 2300"))
    } else if reynolds >= 2300. {
        Verdict::new(Level::Warn, format!("Transitional (Re {reynolds:.0}): laminar result is only valid under Re 2300"))
    } else {
        Verdict::new(Level::Ok, format!("OK: laminar flow (Re {reynolds:.0}), valid under Re 2300"))
    }
}

/// Below 10 Hz a beam visibly wobbles.
pub(crate) fn flex_verdict(frequency_hz: f64) -> Verdict {
    if frequency_hz < 10. {
        Verdict::new(Level::Warn, format!("Floppy: {frequency_hz:.1} Hz, under 10 Hz expect a visible wobble"))
    } else {
        Verdict::new(Level::Ok, format!("OK: {frequency_hz:.1} Hz, stiff enough (over 10 Hz)"))
    }
}

/// Tipping angle: under 15 degrees tips easily, under 30 is touchy.
pub(crate) fn tipping_verdict(angle_deg: f64) -> Verdict {
    if angle_deg < 15. {
        Verdict::new(Level::Bad, format!("Tips easily: falls over at {angle_deg:.0}° (aim for 30° or more)"))
    } else if angle_deg < 30. {
        Verdict::new(Level::Warn, format!("Touchy: tips at {angle_deg:.0}° (aim for 30° or more)"))
    } else {
        Verdict::new(Level::Ok, format!("OK: tips at {angle_deg:.0}°, over 30°"))
    }
}

/// A fingerprint of the scene; changes whenever a body changes.
pub(crate) fn scene_signature(bodies: &impl std::fmt::Debug) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{bodies:?}").hash(&mut hasher);
    hasher.finish()
}

/// The scene signature of a document, worked out again only when its bodies
/// change (the Debug text is large, so hashing it every frame is slow).
#[derive(Default)]
pub(crate) struct SceneSignature {
    cached: Option<(u64, u64)>,
}

impl SceneSignature {
    pub fn of(&mut self, doc: &cad_model::Document) -> u64 {
        let revision = doc.bodies_revision();
        match self.cached {
            Some((seen, signature)) if seen == revision => signature,
            _ => {
                let signature = scene_signature(&doc.bodies());
                self.cached = Some((revision, signature));
                signature
            }
        }
    }
}

/// What the overview remembers about each sim.
#[derive(Default)]
pub(crate) struct Hub {
    runs: HashMap<Sim, (u64, String)>,
}

impl Hub {
    /// Call each frame a sim shows a result. Manual sims keep their old stamp
    /// until their result changes, since the panel cannot tell a stale result.
    pub fn record(&mut self, sim: Sim, signature: u64, verdict: &Verdict) {
        let signature = if row(sim).uses_scene { signature } else { 0 };
        let keep = !row(sim).auto
            && self.runs.get(&sim).is_some_and(|(_, text)| *text == verdict.text);
        if !keep {
            self.runs.insert(sim, (signature, verdict.text.clone()));
        }
    }

    pub fn status(&self, sim: Sim, signature: u64) -> Status {
        let now = if row(sim).uses_scene { signature } else { 0 };
        status(self.runs.get(&sim).map(|(s, _)| *s), now)
    }

    pub fn verdict_text(&self, sim: Sim) -> Option<&str> {
        self.runs.get(&sim).map(|(_, t)| t.as_str())
    }

    /// The overview table. Returns the tab to jump to, if a button was pressed.
    pub fn show(&self, ui: &mut egui::Ui, signature: u64) -> Option<Sim> {
        let mut jump = None;
        egui::CollapsingHeader::new("Simulations")
            .default_open(true)
            .show(ui, |ui| {
                for r in &ROWS {
                    let status = self.status(r.sim, signature);
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(r.name);
                        ui.weak(status.label());
                        match r.place {
                            Where::Tab(_) => {
                                let label = if status == Status::NotRun { "Run" } else { "Open" };
                                if ui.small_button(label).clicked() {
                                    jump = Some(r.sim);
                                }
                            }
                            Where::Elsewhere(hint) => {
                                ui.weak(hint);
                            }
                        }
                    });
                    ui.weak(format!("{} Needs {}.", r.tells, r.needs));
                    if let Some(text) = self.verdict_text(r.sim) {
                        ui.weak(text);
                    }
                    ui.add_space(2.);
                }
            });
        jump
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_has_every_sim_once() {
        let all = [
            Sim::Wind, Sim::Inlet, Sim::Tension, Sim::Buckling, Sim::Pipe, Sim::Heat, Sim::HeatField,
            Sim::Flex, Sim::Tipping, Sim::FitCheck, Sim::Motion, Sim::Circuit,
        ];
        // Exhaustive match: adding a variant without listing it above fails to compile.
        for s in all {
            match s {
                Sim::Wind | Sim::Inlet | Sim::Tension | Sim::Buckling | Sim::Pipe | Sim::Heat | Sim::HeatField
                | Sim::Flex | Sim::Tipping | Sim::FitCheck | Sim::Motion | Sim::Circuit => {}
            }
            assert_eq!(ROWS.iter().filter(|r| r.sim == s).count(), 1, "{s:?}");
        }
        assert_eq!(ROWS.len(), all.len());
        for r in &ROWS {
            assert!(!r.name.is_empty() && !r.tells.is_empty() && !r.needs.is_empty());
        }
    }

    #[test]
    fn tab_bar_comes_from_the_table() {
        let tabs: Vec<_> = tabs().map(|(s, _)| s).collect();
        for s in [Sim::Wind, Sim::Inlet, Sim::Tension, Sim::Pipe, Sim::Heat, Sim::HeatField, Sim::Flex, Sim::Tipping] {
            assert!(tabs.contains(&s), "{s:?}");
        }
        assert!(!tabs.contains(&Sim::Circuit));
    }

    #[test]
    fn status_follows_the_scene() {
        assert_eq!(status(None, 5), Status::NotRun);
        assert_eq!(status(Some(5), 5), Status::UpToDate);
        assert_eq!(status(Some(5), 6), Status::OutOfDate);
        let mut hub = Hub::default();
        let v = Verdict::new(Level::Ok, "x");
        assert_eq!(hub.status(Sim::Heat, 1), Status::NotRun);
        hub.record(Sim::Heat, 1, &v);
        assert_eq!(hub.status(Sim::Heat, 1), Status::UpToDate);
        assert_eq!(hub.status(Sim::Heat, 2), Status::OutOfDate);
        // A sim that ignores the scene never goes out of date.
        hub.record(Sim::Pipe, 1, &v);
        assert_eq!(hub.status(Sim::Pipe, 99), Status::UpToDate);
    }

    #[test]
    fn manual_sim_keeps_its_stamp_until_the_result_changes() {
        let mut hub = Hub::default();
        let v = Verdict::new(Level::Ok, "x");
        hub.record(Sim::Tension, 1, &v);
        hub.record(Sim::Tension, 2, &v);
        assert_eq!(hub.status(Sim::Tension, 2), Status::OutOfDate);
        hub.record(Sim::Tension, 2, &Verdict::new(Level::Ok, "y"));
        assert_eq!(hub.status(Sim::Tension, 2), Status::UpToDate);
    }

    #[test]
    fn cached_signature_matches_the_fresh_one_through_edits_and_undo() {
        let body = cad_model::Body::new([0.; 3], [2.; 3]).unwrap();
        let mut doc = cad_model::Document::from_bodies(vec![body.clone()]);
        let mut cache = SceneSignature::default();
        let fresh = |d: &cad_model::Document| scene_signature(&d.bodies());
        let first = cache.of(&doc);
        assert_eq!(first, fresh(&doc));
        assert_eq!(cache.of(&doc), first);
        doc.add(cad_model::Body::new([5., 0., 0.], [3.; 3]).unwrap());
        let added = cache.of(&doc);
        assert_eq!(added, fresh(&doc));
        assert_ne!(added, first);
        assert!(doc.undo());
        assert_eq!(cache.of(&doc), first);
        assert!(doc.redo());
        assert_eq!(cache.of(&doc), added);
        // A different document with the same revision count never reuses the old answer.
        let other = cad_model::Document::from_bodies(vec![cad_model::Body::new([0.; 3], [9.; 3]).unwrap()]);
        assert_eq!(cache.of(&other), fresh(&other));
    }

    #[test]
    fn scene_signature_changes_with_the_scene() {
        assert_ne!(scene_signature(&vec![1, 2]), scene_signature(&vec![1, 3]));
        assert_eq!(scene_signature(&vec![1, 2]), scene_signature(&vec![1, 2]));
    }

    #[test]
    fn heat_levels_at_the_boundaries() {
        assert_eq!(heat_verdict("chip", 54.9, 60.).level, Level::Ok);
        assert_eq!(heat_verdict("chip", 55., 60.).level, Level::Warn);
        assert_eq!(heat_verdict("chip", 59.9, 60.).level, Level::Warn);
        assert_eq!(heat_verdict("chip", 60., 60.).level, Level::Bad);
        assert!(heat_verdict("regulator", 78., 70.).text.starts_with("Too hot: regulator 78 °C"));
        assert_eq!(heat_verdict("chip", 52., 70.).text, "OK: hottest 52 °C, under 70 °C limit");
        assert_eq!(softening_verdict("PLA", 49.9, 60.), None);
        assert_eq!(softening_verdict("PLA", 50., 60.).unwrap().level, Level::Warn);
        assert_eq!(softening_verdict("PLA", 60., 60.).unwrap().level, Level::Bad);
    }

    #[test]
    fn stress_levels_at_the_boundaries() {
        assert_eq!(stress_verdict(0.99, 0.).level, Level::Bad);
        assert_eq!(stress_verdict(1., 0.).level, Level::Warn);
        assert_eq!(stress_verdict(1.99, 0.).level, Level::Warn);
        assert_eq!(stress_verdict(2., 0.).level, Level::Ok);
        assert_eq!(stress_verdict(5., 1.).level, Level::Bad);
        assert_eq!(stress_verdict(5., 0.99).level, Level::Ok);
    }

    #[test]
    fn other_verdict_boundaries() {
        assert_eq!(pipe_verdict(2299.).level, Level::Ok);
        assert_eq!(pipe_verdict(2300.).level, Level::Warn);
        assert_eq!(pipe_verdict(4000.).level, Level::Bad);
        assert_eq!(flex_verdict(9.9).level, Level::Warn);
        assert_eq!(flex_verdict(10.).level, Level::Ok);
        assert_eq!(tipping_verdict(14.9).level, Level::Bad);
        assert_eq!(tipping_verdict(15.).level, Level::Warn);
        assert_eq!(tipping_verdict(30.).level, Level::Ok);
        assert_eq!(heat_field_verdict(60., true).level, Level::Bad);
        assert_eq!(heat_field_verdict(40., false).level, Level::Warn);
        assert_eq!(heat_field_verdict(40., true).level, Level::Ok);
    }

    #[test]
    fn worst_picks_the_more_serious() {
        let ok = Verdict::new(Level::Ok, "a");
        let bad = Verdict::new(Level::Bad, "b");
        assert_eq!(ok.clone().worst(Some(bad.clone())), bad);
        assert_eq!(bad.clone().worst(Some(ok)), bad);
        assert_eq!(bad.clone().worst(None), bad);
    }
}
