//! Guided setup for the simulations: what is still missing before an analysis
//! can give a meaningful answer, and a one-click fix where a safe default
//! exists. The checks are plain functions on plain inputs, so each panel only
//! gathers its numbers and calls `show`.

use cad_sch::{sim, Schematic};

/// Room temperature for a new scene: a Singapore room without air-con.
/// The Heat and Heat Field panels start from it; it is a panel setting and is
/// not saved inside the scene file, so a scene never carries a value that was
/// not typed in.
pub const DEFAULT_AMBIENT_C: f64 = 30.;
/// Wall plastic used when the maker has not picked one (PLA, W/m·K).
pub const DEFAULT_WALL_W_MK: f64 = 0.13;
/// A modest starting heat load to try (a small board), in watts.
pub const DEFAULT_WATTS: f64 = 1.;
/// A gentle breeze to start an airflow run from, in m/s.
pub const DEFAULT_WIND_M_S: f64 = 1.;
/// A hand-press force to start a stress study from, in newtons.
pub const DEFAULT_FORCE_N: f64 = 10.;
/// A resistor value that suits a 5 V LED, for the circuit test.
pub const DEFAULT_RESISTOR: &str = "330";

/// A safe default a button can apply. Bodies are named by `BodyId::number()`.
#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    SetWatts(usize, f64),
    SetAmbient(f64),
    SetWallConductivity(f64),
    MakeBox(usize),
    SetWindSpeed(f64),
    SetForce(f64),
    SetPartValue(String, String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Missing {
    pub what: String,
    pub fix: Option<(&'static str, Fix)>,
    /// Without it the result would be meaningless, so Run stays greyed.
    pub essential: bool,
}

impl Missing {
    fn need(what: impl Into<String>) -> Self {
        Self { what: what.into(), fix: None, essential: true }
    }
    fn advise(what: impl Into<String>) -> Self {
        Self { what: what.into(), fix: None, essential: false }
    }
    fn with(mut self, label: &'static str, fix: Fix) -> Self {
        self.fix = Some((label, fix));
        self
    }
}

pub fn blocked(list: &[Missing]) -> bool {
    list.iter().any(|m| m.essential)
}

/// Draw the list under the tab bar and return the fix the user clicked.
pub fn show(ui: &mut egui::Ui, list: &[Missing]) -> Option<Fix> {
    if list.is_empty() {
        return None;
    }
    let mut picked = None;
    ui.colored_label(egui::Color32::GOLD, "Before this can run:");
    for item in list {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("• {}", item.what));
            if let Some((label, fix)) = &item.fix {
                if ui.small_button(*label).clicked() {
                    picked = Some(fix.clone());
                }
            }
        });
    }
    ui.add_space(4.);
    picked
}

/// One body in the heat estimate.
pub struct HeatBody {
    pub number: usize,
    pub name: String,
    pub is_box: bool,
    pub is_inside: bool,
    pub watts: f64,
}

pub struct HeatInput {
    pub bodies: Vec<HeatBody>,
    pub ambient_c: f64,
    pub limit_c: f64,
    /// Which body the app would pick as the box, when none is marked.
    pub likely_box: Option<usize>,
}

fn ambient_items(out: &mut Vec<Missing>, ambient_c: f64, limit_c: f64) {
    if !ambient_c.is_finite() || ambient_c < -20. || ambient_c >= limit_c {
        out.push(
            Missing::need(format!(
                "The room temperature ({ambient_c:.0} °C) doesn't make sense next to the {limit_c:.0} °C limit"
            ))
            .with("Use 30 °C (Singapore room)", Fix::SetAmbient(DEFAULT_AMBIENT_C)),
        );
    }
}

pub fn heat(input: &HeatInput) -> Vec<Missing> {
    let mut out = Vec::new();
    if input.bodies.is_empty() {
        out.push(Missing::need("Add the box and the parts inside it to the scene"));
        return out;
    }
    if !input.bodies.iter().any(|b| b.is_box) {
        let mut m = Missing::need("Mark one body as the Box (its walls)");
        if let Some(n) = input.likely_box {
            m = m.with("Use the biggest body", Fix::MakeBox(n));
        }
        out.push(m);
    }
    let inside: Vec<&HeatBody> = input.bodies.iter().filter(|b| b.is_inside).collect();
    if inside.is_empty() {
        out.push(Missing::need("Put at least one part Inside the box"));
    } else if let Some(first) = inside.iter().find(|b| b.watts <= 0.) {
        let label = if inside.iter().all(|b| b.watts <= 0.) {
            format!("Give {} some watts (nothing gives off heat yet)", first.name)
        } else {
            format!("{} has 0 W: it takes room but gives off no heat", first.name)
        };
        let m = if inside.iter().all(|b| b.watts <= 0.) {
            Missing::need(label)
        } else {
            Missing::advise(label)
        };
        out.push(m.with("Try 1 W", Fix::SetWatts(first.number, DEFAULT_WATTS)));
    }
    ambient_items(&mut out, input.ambient_c, input.limit_c);
    out
}

pub struct HeatFieldInput {
    pub solids: usize,
    pub enclosure: Option<usize>,
    /// Watts of every body other than the enclosure: (number, name, watts).
    pub sources: Vec<(usize, String, f64)>,
    pub ambient_c: f64,
    pub wall_w_mk: f64,
}

pub fn heat_field(input: &HeatFieldInput) -> Vec<Missing> {
    let mut out = Vec::new();
    if input.solids == 0 {
        out.push(Missing::need("Show at least one solid: the enclosure"));
        return out;
    }
    if input.enclosure.is_none() {
        out.push(Missing::need("Pick the Enclosure"));
    }
    match input.sources.iter().find(|s| s.2 > 0.) {
        Some(_) => {}
        None => {
            let mut m = Missing::need("Give a part some watts under Heat sources");
            if let Some((n, name, _)) = input.sources.first() {
                m = Missing::need(format!("Give {name} some watts under Heat sources"))
                    .with("Try 1 W", Fix::SetWatts(*n, DEFAULT_WATTS));
            }
            out.push(m);
        }
    }
    if input.wall_w_mk.is_nan() || input.wall_w_mk <= 0. {
        out.push(
            Missing::need("Set the wall material")
                .with("Use PLA", Fix::SetWallConductivity(DEFAULT_WALL_W_MK)),
        );
    }
    if !input.ambient_c.is_finite() || !(-40. ..=60.).contains(&input.ambient_c) {
        out.push(
            Missing::need(format!("The ambient ({:.0} °C) is outside what this can model", input.ambient_c))
                .with("Use 30 °C (Singapore room)", Fix::SetAmbient(DEFAULT_AMBIENT_C)),
        );
    }
    out
}

pub struct StressInput {
    pub has_body: bool,
    pub support: bool,
    pub load: bool,
    pub same_face: bool,
    pub force_n: f64,
}

pub fn stress(input: &StressInput) -> Vec<Missing> {
    let mut out = Vec::new();
    if !input.has_body {
        out.push(Missing::need("Pick the support face: that also chooses the solid"));
        return out;
    }
    if !input.support {
        out.push(Missing::need("Pick the support face (the part that is clamped)"));
    }
    if !input.load {
        out.push(Missing::need("Pick the load face (where the force pushes)"));
    }
    if input.support && input.load && input.same_face {
        out.push(Missing::need("Choose separate support and load faces"));
    }
    if input.load && !(input.force_n.is_finite() && input.force_n > 0.) {
        out.push(
            Missing::need("Give the force a size above 0 N")
                .with("Try 10 N", Fix::SetForce(DEFAULT_FORCE_N)),
        );
    }
    out
}

pub fn wind(visible_solids: usize, speed_m_s: f64) -> Vec<Missing> {
    let mut out = Vec::new();
    if visible_solids == 0 {
        out.push(Missing::need("Show at least one solid to put in the air"));
    }
    if !(speed_m_s.is_finite() && speed_m_s > 0.) {
        out.push(
            Missing::need("Give the air a speed above 0 m/s")
                .with("Try 1 m/s", Fix::SetWindSpeed(DEFAULT_WIND_M_S)),
        );
    }
    out
}

/// Tipping and the cantilever frequency need a selection and sensible sizes.
pub fn tipping(selected: bool, closed_solid: bool) -> Vec<Missing> {
    if !selected {
        vec![Missing::need("Select one solid to test")]
    } else if !closed_solid {
        vec![Missing::need("The solid must be closed (watertight) to find its balance point")]
    } else {
        Vec::new()
    }
}

pub fn cantilever(length_mm: f64, width_mm: f64, thickness_mm: f64, young_mpa: f64, density: f64) -> Vec<Missing> {
    let mut out = Vec::new();
    for (name, v) in [
        ("length", length_mm),
        ("width", width_mm),
        ("thickness", thickness_mm),
    ] {
        if !(v.is_finite() && v > 0.) {
            out.push(Missing::need(format!("Give the beam a {name} above 0 mm")));
        }
    }
    if !(young_mpa.is_finite() && young_mpa > 0.) {
        out.push(Missing::need("Set the material stiffness (Young's modulus)"));
    }
    if !(density.is_finite() && density > 0.) {
        out.push(Missing::need("Set the material density"));
    }
    out
}

pub fn circuit(schematic: &Schematic) -> Vec<Missing> {
    let mut out = Vec::new();
    let parts: Vec<_> = schematic.symbols.iter().filter(|s| !cad_sch::rail(&s.part)).collect();
    if parts.is_empty() {
        out.push(Missing::need("Place some parts on the sheet"));
        return out;
    }
    if !parts.iter().any(|s| sim::setup_for(&s.part) == sim::Setup::Supply) {
        out.push(Missing::need("Add a power source (USB-C, barrel jack, battery or terminal block)"));
    }
    if !schematic.symbols.iter().any(|s| s.part == "GND") && !schematic.labels.values().any(|l| l == "GND") {
        out.push(Missing::need("Add a GND symbol or a GND label so the circuit has a 0 V reference"));
    }
    for s in &parts {
        let is_resistor = matches!(s.part.as_str(), "R_0805" | "R_0603" | "R_Axial");
        if is_resistor && !matches!(sim::parse_si(&s.value), Some(v) if v > 0.) {
            out.push(
                Missing::advise(format!("{} has no readable resistance (\"{}\"), so it is left out", s.reference, s.value))
                    .with("Set 330 Ω", Fix::SetPartValue(s.reference.clone(), DEFAULT_RESISTOR.into())),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(number: usize, is_box: bool, watts: f64) -> HeatBody {
        HeatBody { number, name: format!("B{number}"), is_box, is_inside: !is_box, watts }
    }

    #[test]
    fn heat_empty_scene_needs_a_box_and_parts() {
        let items = heat(&HeatInput { bodies: vec![], ambient_c: 30., limit_c: 60., likely_box: None });
        assert!(blocked(&items));
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn heat_missing_watts_offers_a_fix_and_complete_is_clean() {
        let mut input = HeatInput {
            bodies: vec![body(1, true, 0.), body(2, false, 0.)],
            ambient_c: 30.,
            limit_c: 60.,
            likely_box: Some(1),
        };
        let items = heat(&input);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].fix.as_ref().unwrap().1, Fix::SetWatts(2, DEFAULT_WATTS));
        assert!(blocked(&items));
        input.bodies[1].watts = 2.;
        assert!(heat(&input).is_empty());
        input.bodies[0].is_box = false;
        let items = heat(&input);
        assert_eq!(items[0].fix.as_ref().unwrap().1, Fix::MakeBox(1));
    }

    #[test]
    fn saved_ambient_is_kept_unless_nonsense() {
        let input = |ambient_c| HeatInput {
            bodies: vec![body(1, true, 0.), body(2, false, 2.)],
            ambient_c,
            limit_c: 60.,
            likely_box: None,
        };
        assert!(heat(&input(25.)).is_empty());
        assert!(heat(&input(18.)).is_empty());
        let bad = heat(&input(70.));
        assert_eq!(bad[0].fix.as_ref().unwrap().1, Fix::SetAmbient(30.));
        assert_eq!(DEFAULT_AMBIENT_C, 30.);
    }

    #[test]
    fn heat_field_checks() {
        let mut input = HeatFieldInput {
            solids: 0,
            enclosure: None,
            sources: vec![],
            ambient_c: 30.,
            wall_w_mk: 0.13,
        };
        assert!(blocked(&heat_field(&input)));
        input.solids = 2;
        input.enclosure = Some(1);
        input.sources = vec![(2, "Chip".into(), 0.)];
        let items = heat_field(&input);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].fix.as_ref().unwrap().1, Fix::SetWatts(2, 1.));
        input.sources[0].2 = 1.5;
        assert!(heat_field(&input).is_empty());
        input.wall_w_mk = 0.;
        assert_eq!(heat_field(&input)[0].fix.as_ref().unwrap().1, Fix::SetWallConductivity(0.13));
    }

    #[test]
    fn stress_wind_tipping_cantilever() {
        assert!(blocked(&stress(&StressInput { has_body: false, support: false, load: false, same_face: false, force_n: 10. })));
        let ok = StressInput { has_body: true, support: true, load: true, same_face: false, force_n: 10. };
        assert!(stress(&ok).is_empty());
        let zero = StressInput { force_n: 0., ..ok };
        assert_eq!(stress(&zero)[0].fix.as_ref().unwrap().1, Fix::SetForce(10.));
        assert!(blocked(&wind(0, 1.)));
        assert_eq!(wind(1, 0.)[0].fix.as_ref().unwrap().1, Fix::SetWindSpeed(1.));
        assert!(wind(1, 2.).is_empty());
        assert!(blocked(&tipping(false, false)));
        assert!(blocked(&tipping(true, false)));
        assert!(tipping(true, true).is_empty());
        assert_eq!(cantilever(0., 0., 0., 0., 0.).len(), 5);
        assert!(cantilever(100., 10., 2., 2000., 1240.).is_empty());
    }

    #[test]
    fn circuit_empty_and_example() {
        let empty = Schematic::default();
        assert!(blocked(&circuit(&empty)));
        let example = cad_sch::decode(include_str!("../../../examples/usb-led-board.cassch")).unwrap();
        assert!(circuit(&example).is_empty(), "{:?}", circuit(&example));
        let mut broken = example.clone();
        let r = broken.symbols.iter_mut().find(|s| s.part.starts_with("R_")).unwrap();
        r.value = "??".into();
        let reference = r.reference.clone();
        let items = circuit(&broken);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].fix.as_ref().unwrap().1,
            Fix::SetPartValue(reference, "330".into())
        );
        let mut no_supply = example.clone();
        no_supply.symbols.retain(|s| sim::setup_for(&s.part) != sim::Setup::Supply);
        assert!(blocked(&circuit(&no_supply)));
    }
}
