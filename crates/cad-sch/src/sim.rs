//! Circuit test: our own DC solver for schematics (no SPICE).
//!
//! It turns each part into a simple electrical model (a resistor, a diode
//! curve, a fixed voltage, a regulator, a switch), finds the steady voltage on
//! every net with modified nodal analysis (MNA: Kirchhoff's current law at each
//! net, plus one equation per voltage source), then checks every part against
//! the ratings in the parts library.
//!
//! DC only: capacitors are open, nothing changes over time.
use crate::{rail, Rule, Schematic};
use cad_pcb::library::{self, Ratings};
use std::collections::{BTreeMap, BTreeSet};

/// How a part is doing. Ordered from fine to broken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Good,
    Note,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// The part it's about, or "" for the whole circuit.
    pub reference: String,
    pub level: Level,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PartResult {
    pub reference: String,
    pub level: Level,
    /// A short readout: "12.1 mA · 29 mW".
    pub summary: String,
    pub amps: f64,
    pub watts: f64,
}

/// First-order RC response to a voltage step, settling to within 1%.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RcStepResponse {
    pub time_constant_seconds: f64,
    pub settling_seconds: f64,
}

/// Estimate a first-order RC filter's response to a voltage step.
/// The 1% settling estimate is `ln(100) × τ` (about 4.605 time constants).
pub fn rc_step_response(
    resistance_ohms: f64,
    capacitance_farads: f64,
) -> Result<RcStepResponse, &'static str> {
    if !resistance_ohms.is_finite() || resistance_ohms <= 0. {
        return Err("Resistance must be a finite value greater than zero.");
    }
    if !capacitance_farads.is_finite() || capacitance_farads <= 0. {
        return Err("Capacitance must be a finite value greater than zero.");
    }
    let time_constant_seconds = resistance_ohms * capacitance_farads;
    let settling_seconds = time_constant_seconds * 100f64.ln();
    if !time_constant_seconds.is_finite() || !settling_seconds.is_finite() {
        return Err("These values are too large to calculate.");
    }
    Ok(RcStepResponse {
        time_constant_seconds,
        settling_seconds,
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// At least one modeled source exists; this doesn't mean every part is powered.
    pub has_supply: bool,
    /// Volts on each net, from GND.
    pub volts: BTreeMap<String, f64>,
    pin_volts: BTreeMap<(String, String), f64>,
    pub parts: Vec<PartResult>,
    /// Worst first.
    pub findings: Vec<Finding>,
}

/// Estimated current on a named net, using the simulated current of each
/// connected part. A missing rating is kept visible instead of guessed.
#[derive(Clone, Debug, PartialEq)]
pub struct NetLoad {
    pub net: String,
    pub amps: f64,
    pub unrated_parts: Vec<String>,
    pub supply_rating_amps: Option<f64>,
}

/// Group simulated part currents by schematic net and compare them with any
/// supply current rating carried by a supply part on that net.
pub fn net_loads(schematic: &Schematic, report: &Report) -> Vec<NetLoad> {
    let mut loads: BTreeMap<String, NetLoad> = BTreeMap::new();
    let mut counted = BTreeSet::new();
    for row in schematic.wiring_table() {
        let Some(symbol) = schematic.symbols.iter().find(|s| s.reference == row.part || format!("{} (off board)", s.reference) == row.part) else { continue };
        let entry = loads.entry(row.net.clone()).or_insert_with(|| NetLoad {
            net: row.net.clone(),
            amps: 0.,
            unrated_parts: Vec::new(),
            supply_rating_amps: None,
        });
        let is_supply = matches!(symbol.part.as_str(), "USB_C_Power" | "BarrelJack" | "JST_PH_2" | "TerminalBlock_2" | "LRS-200-12");
        if is_supply {
            entry.supply_rating_amps = library::info_for(&symbol.part).and_then(|i| i.ratings.amps);
        } else if counted.insert((row.net.clone(), symbol.reference.clone())) {
            let Some(part) = report.part(&symbol.reference) else { continue };
            entry.amps += part.amps.max(0.);
            if library::info_for(&symbol.part).and_then(|i| i.ratings.amps).is_none()
                && !entry.unrated_parts.contains(&symbol.reference)
            {
                entry.unrated_parts.push(symbol.reference.clone());
            }
        }
    }
    loads.into_values().collect()
}

impl Report {
    pub fn worst(&self) -> Level {
        self.findings
            .iter()
            .map(|f| f.level)
            .max()
            .unwrap_or(Level::Good)
    }

    pub fn part(&self, reference: &str) -> Option<&PartResult> {
        self.parts.iter().find(|p| p.reference == reference)
    }

    /// Volts on a (part reference, pin number), when its voltage is known.
    pub fn pin_voltage(&self, pin: &(String, String)) -> Option<f64> {
        self.pin_volts.get(pin).copied()
    }
}

type Node = usize;

#[derive(Clone, Debug)]
enum Kind {
    Resistor {
        a: Node,
        b: Node,
        ohms: f64,
    },
    /// Current flows from `a` (anode) to `k` (cathode). `vf` is the forward
    /// voltage at `iref` amps.
    Diode {
        a: Node,
        k: Node,
        vf: f64,
        n: f64,
        iref: f64,
        /// The resistance of the chip itself, which limits current once the
        /// diode is fully on.
        rs: f64,
    },
    Source {
        p: Node,
        m: Node,
        volts: f64,
    },
    Regulator {
        input: Node,
        output: Node,
        ground: Node,
        volts: f64,
        dropout: f64,
        /// Buck-boost: holds its output from any input above 1.8 V.
        boost: bool,
    },
    Switch {
        a: Node,
        b: Node,
        closed: bool,
    },
    /// An N-channel MOSFET used as a switch.
    Mosfet {
        g: Node,
        d: Node,
        s: Node,
        threshold: f64,
        on_ohms: f64,
    },
}

#[derive(Clone, Debug)]
struct Element {
    /// The symbol it belongs to, or None for wiring the test adds itself.
    owner: Option<usize>,
    kind: Kind,
}

#[derive(Default)]
struct Circuit {
    names: Vec<String>,
    index: BTreeMap<String, Node>,
    elements: Vec<Element>,
    notes: Vec<Finding>,
}

impl Circuit {
    fn node(&mut self, name: &str) -> Node {
        if let Some(&n) = self.index.get(name) {
            return n;
        }
        self.names.push(name.into());
        self.index.insert(name.into(), self.names.len() - 1);
        self.names.len() - 1
    }

    /// An unwired pin needs a private solver node, never a connection to a
    /// public net with the same spelling. Keep the familiar diagnostic name
    /// when free; otherwise use a deterministic unused internal suffix.
    fn private_node(&mut self, base: &str, reserved: &BTreeSet<&str>) -> Node {
        if !self.index.contains_key(base) && !reserved.contains(base) {
            return self.node(base);
        }
        for n in 2.. {
            let name = format!("{base}#{n}");
            if !self.index.contains_key(&name) && !reserved.contains(name.as_str()) {
                return self.node(&name);
            }
        }
        unreachable!("finite schematic has a free private node name")
    }

    fn add(&mut self, owner: Option<usize>, kind: Kind) {
        self.elements.push(Element { owner, kind });
    }

    fn note(&mut self, reference: &str, level: Level, text: String) {
        self.notes.push(Finding {
            reference: reference.into(),
            level,
            text,
        });
    }
}

const STRAP: f64 = 0.01;
const OPEN: f64 = 1e-9;
const VT: f64 = 0.025852;
const THETA_SOT223: f64 = 90.;
const THETA_TO220: f64 = 50.;

/// Test `schematic` with the buttons in `pressed` held down.
pub fn test(schematic: &Schematic, pressed: &BTreeSet<String>) -> Result<Report, String> {
    if let Some(issue) = schematic
        .erc()
        .into_iter()
        .find(|i| matches!(i.rule, Rule::ShortedOutputs | Rule::ConflictingNetNames))
    {
        return Err(match issue.rule {
            Rule::ShortedOutputs => format!(
                "{}. Two supplies wired straight together fight each other, so the test can't run.",
                issue.detail
            ),
            _ => format!("{} Resolve conflicting net names before testing.", issue.detail),
        });
    }
    let (circuit, ground, pins) = build(schematic, pressed)?;
    let solution = solve(&circuit, ground)?;
    let mut report = report(schematic, &circuit, ground, &solution, &pins);
    report.findings.extend(decoupling_findings(schematic));
    report.findings.sort_by(|a, b| b.level.cmp(&a.level));
    Ok(report)
}

/// Remind users when a chip's labelled supply and ground lack a local bypass
/// capacitor. Net labels make this independent of wire routing and placement.
fn decoupling_findings(schematic: &Schematic) -> Vec<Finding> {
    let mut pin_nets = BTreeMap::new();
    for (net, members) in schematic.netlist().nets {
        for pin in members {
            pin_nets.insert(pin, net.clone());
        }
    }
    let is_ground = |name: &str| matches!(name.to_ascii_uppercase().as_str(), "GND" | "GROUND" | "VSS");
    let is_supply = |name: &str| {
        let name = name.to_ascii_uppercase();
        !is_ground(&name)
            && (name == "VCC" || name == "VDD" || name == "VIN" || name == "VBUS" || name == "3V3" || name == "V+" || name == "+V"
                || name.ends_with('V') || name.starts_with("VCC") || name.starts_with("VDD"))
    };
    let capacitors: Vec<_> = schematic.symbols.iter().filter(|s| matches!(s.part.as_str(), "C_0805" | "C_0603")).collect();
    schematic.symbols.iter().filter_map(|chip| {
        let info = library::info_for(&chip.part)?;
        if info.category != library::Category::Chips { return None; }
        let pins: Vec<_> = chip.pins().into_iter().filter_map(|pin| {
            let net = pin_nets.get(&(chip.reference.clone(), pin.number.clone()))?;
            Some((pin.name, net.as_str()))
        }).collect();
        let grounds: BTreeSet<_> = pins.iter().filter(|(name, _)| is_ground(name)).map(|(_, net)| *net).collect();
        let supply = pins.iter().find(|(name, _)| is_supply(name))?;
        if grounds.is_empty() { return None; }
        let has_cap = capacitors.iter().any(|cap| {
            let a = pin_nets.get(&(cap.reference.clone(), "1".into()));
            let b = pin_nets.get(&(cap.reference.clone(), "2".into()));
            matches!((a, b), (Some(a), Some(b)) if (a == supply.1 && grounds.contains(b.as_str())) || (b == supply.1 && grounds.contains(a.as_str())))
        });
        (!has_cap).then(|| Finding {
            reference: chip.reference.clone(),
            level: Level::Note,
            text: format!("{}: add a decoupling capacitor between {} and ground nearby (typically 100 nF).", chip.reference, supply.1),
        })
    }).collect()
}

/// Which net each pin is on: (reference, pin number) → node.
type Pins = BTreeMap<(String, String), Node>;

fn build(s: &Schematic, pressed: &BTreeSet<String>) -> Result<(Circuit, Node, Pins), String> {
    let mut c = Circuit::default();
    let mut pins = Pins::new();
    for (name, members) in s.netlist().nets {
        let n = c.node(&name);
        for pin in members {
            pins.insert(pin, n);
        }
    }
    // Even a label without any current terminals belongs to the sheet,
    // not to an internal solver node created for an unwired pin.
    let reserved: BTreeSet<_> = s.labels.values().map(String::as_str).collect();
    let mut pin = |c: &mut Circuit, reference: &str, number: &str| -> Node {
        let key = (reference.to_owned(), number.to_owned());
        if let Some(&n) = pins.get(&key) {
            return n;
        }
        let n = c.private_node(&format!("N${reference}.{number}"), &reserved);
        pins.insert(key, n);
        n
    };
    for (i, sym) in s.symbols.iter().enumerate() {
        if rail(&sym.part) {
            continue;
        }
        let r = sym.reference.as_str();
        let value = sym.value.as_str();
        let me = Some(i);
        // Explicit coverage notes, without inventing any additional device
        // behavior or repeating a warning per pin.
        let part = sym.part.as_str();
        if matches!(part, "RPi_Pico" | "XIAO_ESP32C3" | "ESP32_DevKitC" | "Fuse_Inline" | "XL4015_Buck") {
            c.note(r, Level::Note, format!("{r}: {}", model_scope(part)));
        } else if !simulated(part) && !sym.pins().is_empty() {
            c.note(r, Level::Note, format!("{r} ({value}) isn't simulated yet, so the test leaves it out."));
        }
        match part {
            "R_0805" | "R_0603" | "R_Axial" => match parse_si(value) {
                Some(ohms) if ohms > 0. => {
                    let (a, b) = (pin(&mut c, r, "1"), pin(&mut c, r, "2"));
                    c.add(me, Kind::Resistor { a, b, ohms });
                }
                _ => c.note(
                    r,
                    Level::Warn,
                    format!(
                        "{r}: can't read a resistance from \"{value}\", so it's left out. Type a value like 330 or 4.7k."
                    ),
                ),
            },
            "LED_0805" | "LED_0603" | "LED_5mm" => {
                let (vf, known) = led_vf(value);
                if !known {
                    c.note(
                        r,
                        Level::Note,
                        format!("{r}: colour not given, so it's tested as a red LED (2.0 V). Type the colour in its value, like \"LED blue\"."),
                    );
                }
                let (a, k) = (pin(&mut c, r, "2"), pin(&mut c, r, "1"));
                c.add(
                    me,
                    Kind::Diode {
                        a,
                        k,
                        vf,
                        n: 2.,
                        iref: 0.02,
                        rs: 10.,
                    },
                );
            }
            "D_SOD-123" | "D_SMA" => {
                let (vf, n) = if sym.part == "D_SMA" {
                    (0.32, 1.3)
                } else {
                    (0.72, 1.9)
                };
                let (a, k) = (pin(&mut c, r, "2"), pin(&mut c, r, "1"));
                c.add(
                    me,
                    Kind::Diode {
                        a,
                        k,
                        vf,
                        n,
                        iref: 0.01,
                        rs: if sym.part == "D_SMA" { 0.1 } else { 2. },
                    },
                );
            }
            "2N7002" => {
                let (g, s, d) = (pin(&mut c, r, "1"), pin(&mut c, r, "2"), pin(&mut c, r, "3"));
                c.add(
                    me,
                    Kind::Mosfet {
                        g,
                        d,
                        s,
                        threshold: 2.1,
                        on_ohms: 3.,
                    },
                );
            }
            "AMS1117" | "TO-220" => {
                let ams = sym.part == "AMS1117";
                let (input, ground, output) = if ams {
                    (pin(&mut c, r, "3"), pin(&mut c, r, "1"), pin(&mut c, r, "2"))
                } else {
                    (pin(&mut c, r, "1"), pin(&mut c, r, "2"), pin(&mut c, r, "3"))
                };
                let volts = regulator_volts(value).unwrap_or(if ams { 3.3 } else { 5. });
                c.add(
                    me,
                    Kind::Regulator {
                        input,
                        output,
                        ground,
                        volts,
                        dropout: if ams { 1.1 } else { 2. },
                        boost: false,
                    },
                );
            }
            "RPi_Pico" => {
                let gnd = pin(&mut c, r, "38");
                for other in ["3", "8", "13", "18", "23", "28", "33"] {
                    let a = pin(&mut c, r, other);
                    c.add(None, Kind::Resistor { a, b: gnd, ohms: STRAP });
                }
                let (vbus, vsys, out) = (pin(&mut c, r, "40"), pin(&mut c, r, "39"), pin(&mut c, r, "36"));
                c.add(
                    me,
                    Kind::Regulator {
                        input: vsys,
                        output: out,
                        ground: gnd,
                        volts: 3.3,
                        dropout: 0.,
                        boost: true,
                    },
                );
                c.add(
                    me,
                    Kind::Diode {
                        a: vbus,
                        k: vsys,
                        vf: 0.32,
                        n: 1.3,
                        iref: 0.01,
                        rs: 0.1,
                    },
                );
                // About 25 mA for the chip itself.
                c.add(me, Kind::Resistor { a: out, b: gnd, ohms: 3.3 / 0.025 });
            }
            "XIAO_ESP32C3" => {
                let (five, gnd, out) = (pin(&mut c, r, "14"), pin(&mut c, r, "13"), pin(&mut c, r, "12"));
                c.add(
                    me,
                    Kind::Regulator {
                        input: five,
                        output: out,
                        ground: gnd,
                        volts: 3.3,
                        dropout: 0.25,
                        boost: false,
                    },
                );
                // About 80 mA with Wi-Fi on.
                c.add(me, Kind::Resistor { a: out, b: gnd, ohms: 3.3 / 0.08 });
            }
            "ESP32_DevKitC" => {
                // The DevKitC's own AMS1117 makes 3V3 from the 5V pin.
                let (five, gnd, out) = (pin(&mut c, r, "19"), pin(&mut c, r, "20"), pin(&mut c, r, "1"));
                for other in ["14", "26"] {
                    let a = pin(&mut c, r, other);
                    c.add(None, Kind::Resistor { a, b: gnd, ohms: STRAP });
                }
                c.add(
                    me,
                    Kind::Regulator {
                        input: five,
                        output: out,
                        ground: gnd,
                        volts: 3.3,
                        dropout: 1.1,
                        boost: false,
                    },
                );
                // About 150 mA with Wi-Fi on.
                c.add(me, Kind::Resistor { a: out, b: gnd, ohms: 3.3 / 0.15 });
            }
            "LRS-200-12" => {
                let volts = parse_volts(value).unwrap_or(12.);
                let (p, m) = (pin(&mut c, r, "7"), pin(&mut c, r, "4"));
                c.add(me, Kind::Source { p, m, volts });
                // The other +V and −V terminals are joined inside.
                for (other, to) in [("8", p), ("9", p), ("5", m), ("6", m)] {
                    let a = pin(&mut c, r, other);
                    c.add(None, Kind::Resistor { a, b: to, ohms: STRAP });
                }
            }
            "XL4015_Buck" => {
                // Tested like a regulator. A real buck draws less from its input
                // than it gives out, so the supply's current here is on the safe side.
                let (input, gnd, out) = (pin(&mut c, r, "1"), pin(&mut c, r, "2"), pin(&mut c, r, "3"));
                let out_minus = pin(&mut c, r, "4");
                c.add(None, Kind::Resistor { a: out_minus, b: gnd, ohms: STRAP });
                c.add(
                    me,
                    Kind::Regulator {
                        input,
                        output: out,
                        ground: gnd,
                        volts: regulator_volts(value).unwrap_or(5.),
                        dropout: 1.5,
                        boost: false,
                    },
                );
            }
            "Fuse_Inline" => {
                let (a, b) = (pin(&mut c, r, "1"), pin(&mut c, r, "2"));
                c.add(None, Kind::Resistor { a, b, ohms: STRAP });
            }
            "USB_C_Power" => {
                let (p, m) = (pin(&mut c, r, "A9"), pin(&mut c, r, "A12"));
                c.add(me, Kind::Source { p, m, volts: 5. });
                // The cable feeds both VBUS and both GND pins.
                let b9 = pin(&mut c, r, "B9");
                c.add(None, Kind::Resistor { a: b9, b: p, ohms: STRAP });
                let b12 = pin(&mut c, r, "B12");
                c.add(None, Kind::Resistor { a: b12, b: m, ohms: STRAP });
            }
            "BarrelJack" => {
                let volts = parse_volts(value).unwrap_or_else(|| {
                    c.note(
                        r,
                        Level::Note,
                        format!("{r}: tested as a 12 V adapter. Type the voltage in its value, like \"9V\", to change it."),
                    );
                    12.
                });
                let (p, m) = (pin(&mut c, r, "1"), pin(&mut c, r, "2"));
                c.add(me, Kind::Source { p, m, volts });
                let switch = pin(&mut c, r, "3");
                c.add(None, Kind::Resistor { a: switch, b: m, ohms: STRAP });
            }
            "JST_PH_2" | "TerminalBlock_2" => {
                if let Some(volts) = parse_volts(value) {
                    let (p, m) = (pin(&mut c, r, "1"), pin(&mut c, r, "2"));
                    c.add(me, Kind::Source { p, m, volts });
                } else {
                    c.note(r, Level::Note, format!("{r}: {}", model_scope(part)));
                }
            }
            "Button_6mm" => {
                let [p1, p2, p3, p4] = ["1", "2", "3", "4"].map(|n| pin(&mut c, r, n));
                c.add(None, Kind::Resistor { a: p1, b: p2, ohms: STRAP });
                c.add(None, Kind::Resistor { a: p3, b: p4, ohms: STRAP });
                c.add(
                    me,
                    Kind::Switch {
                        a: p1,
                        b: p3,
                        closed: pressed.contains(r),
                    },
                );
            }
            _ => {}
        }
    }
    // Nets named like a voltage ("5V", "3V3", "VCC") are powered from outside,
    // unless a part on the board already drives them.
    let driven: BTreeSet<Node> = c
        .elements
        .iter()
        .filter_map(|e| match e.kind {
            Kind::Source { p, .. } => Some(p),
            Kind::Regulator { output, .. } => Some(output),
            _ => None,
        })
        .collect();
    let named: Vec<(String, f64)> = c
        .index
        .iter()
        .filter(|(_, n)| !driven.contains(n))
        .filter_map(|(name, _)| net_volts(name).map(|v| (name.clone(), v)))
        .collect();
    if !named.is_empty() {
        let gnd = c.node("GND");
        for (name, volts) in named {
            let p = c.index[&name];
            c.add(None, Kind::Source { p, m: gnd, volts });
        }
    }
    let ground = c.index.get("GND").copied().unwrap_or_else(|| {
        c.elements
            .iter()
            .find_map(|e| match e.kind {
                Kind::Source { m, .. } => Some(m),
                _ => None,
            })
            .unwrap_or(0)
    });
    if c.names.is_empty() {
        c.node("GND");
    }
    for e in &c.elements {
        if let Kind::Source { p, m, .. } = e.kind {
            if p == m {
                let who = e
                    .owner
                    .map_or_else(|| c.names[p].clone(), |i| s.symbols[i].reference.clone());
                return Err(format!(
                    "Short circuit: {who}'s + and − are on the same net ({}).",
                    c.names[p]
                ));
            }
        }
    }
    Ok((c, ground, pins))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    On,
    Dropout,
    Off,
}

struct Solution {
    v: Vec<f64>,
    /// Through each element: a→b, out of + for a source, out of the output
    /// for a regulator.
    i: Vec<f64>,
    /// Heat in each element (W).
    p: Vec<f64>,
    modes: Vec<Mode>,
}

/// Current through a diode at `v` volts, and its slope: the usual exponential
/// curve up to `vf`, then a straight line through the chip's own resistance.
fn diode(v: f64, vf: f64, n: f64, iref: f64, rs: f64) -> (f64, f64) {
    let nvt = n * VT;
    let is = iref * (-vf / nvt).exp();
    if v > vf {
        (iref + (v - vf) / rs + 1e-12 * v, 1. / rs + 1e-12)
    } else {
        let e = (v / nvt).exp();
        (is * (e - 1.) + 1e-12 * v, is / nvt * e + 1e-12)
    }
}

fn solve(c: &Circuit, ground: Node) -> Result<Solution, String> {
    let nodes = c.names.len();
    let col = |n: Node| -> Option<usize> {
        match n.cmp(&ground) {
            std::cmp::Ordering::Less => Some(n),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(n - 1),
        }
    };
    let mut branch = vec![usize::MAX; c.elements.len()];
    let mut size = nodes.saturating_sub(1);
    for (e, el) in c.elements.iter().enumerate() {
        if matches!(el.kind, Kind::Source { .. } | Kind::Regulator { .. }) {
            branch[e] = size;
            size += 1;
        }
    }
    let mut vd: Vec<f64> = c
        .elements
        .iter()
        .map(|e| match e.kind {
            Kind::Diode { vf, .. } => vf * 0.9,
            _ => 0.,
        })
        .collect();
    let mut modes = vec![Mode::On; c.elements.len()];
    let mut on = vec![false; c.elements.len()];
    let mut x = vec![0.; size];
    let volt = |x: &[f64], n: Node| col(n).map_or(0., |i| x[i]);
    let mut settled = false;
    for _ in 0..500 {
        let mut a = vec![vec![0.; size]; size];
        let mut b = vec![0.; size];
        let put = |a: &mut Vec<Vec<f64>>, r: Option<usize>, k: Option<usize>, v: f64| {
            if let (Some(r), Some(k)) = (r, k) {
                a[r][k] += v;
            }
        };
        let conduct = |a: &mut Vec<Vec<f64>>, p: Node, q: Node, g: f64| {
            let (p, q) = (col(p), col(q));
            put(a, p, p, g);
            put(a, q, q, g);
            put(a, p, q, -g);
            put(a, q, p, -g);
        };
        let inject = |b: &mut Vec<f64>, n: Node, amps: f64| {
            if let Some(i) = col(n) {
                b[i] += amps;
            }
        };
        for n in 0..nodes {
            if let Some(i) = col(n) {
                a[i][i] += OPEN;
            }
        }
        for (e, el) in c.elements.iter().enumerate() {
            match el.kind {
                Kind::Resistor { a: p, b: q, ohms } => conduct(&mut a, p, q, 1. / ohms),
                Kind::Switch { a: p, b: q, closed } => {
                    conduct(&mut a, p, q, if closed { 1. / 0.02 } else { OPEN })
                }
                Kind::Mosfet { d, s, on_ohms, .. } => {
                    conduct(&mut a, d, s, if on[e] { 1. / on_ohms } else { OPEN })
                }
                Kind::Diode {
                    a: an,
                    k,
                    vf,
                    n,
                    iref,
                    rs,
                } => {
                    let (i, g) = diode(vd[e], vf, n, iref, rs);
                    conduct(&mut a, an, k, g);
                    let ieq = i - g * vd[e];
                    inject(&mut b, an, -ieq);
                    inject(&mut b, k, ieq);
                }
                Kind::Source { p, m, volts } => {
                    let r = Some(branch[e]);
                    put(&mut a, col(p), r, -1.);
                    put(&mut a, col(m), r, 1.);
                    put(&mut a, r, col(p), 1.);
                    put(&mut a, r, col(m), -1.);
                    b[branch[e]] = volts;
                }
                Kind::Regulator {
                    input,
                    output,
                    ground: g,
                    volts,
                    dropout,
                    ..
                } => {
                    let r = Some(branch[e]);
                    put(&mut a, col(output), r, -1.);
                    put(&mut a, col(input), r, 1.);
                    match modes[e] {
                        Mode::On => {
                            put(&mut a, r, col(output), 1.);
                            put(&mut a, r, col(g), -1.);
                            b[branch[e]] = volts;
                        }
                        Mode::Dropout => {
                            put(&mut a, r, col(output), 1.);
                            put(&mut a, r, col(input), -1.);
                            b[branch[e]] = -dropout;
                        }
                        Mode::Off => put(&mut a, r, r, 1.),
                    }
                    if modes[e] != Mode::Off {
                        // The regulator's own few milliamps.
                        inject(&mut b, input, -0.005);
                        inject(&mut b, g, 0.005);
                    }
                }
            }
        }
        x = gauss(a, b).ok_or(
            "The test can't settle this circuit. A supply may be shorted, or two supplies are wired together.",
        )?;
        let mut done = true;
        for (e, el) in c.elements.iter().enumerate() {
            match el.kind {
                Kind::Diode { a: an, k, .. } => {
                    let raw = volt(&x, an) - volt(&x, k);
                    if (raw - vd[e]).abs() > 1e-7 {
                        done = false;
                    }
                    vd[e] += (raw - vd[e]).clamp(-2., 0.2);
                }
                Kind::Mosfet { g, s, threshold, .. } => {
                    let want = volt(&x, g) - volt(&x, s) > threshold;
                    if want != on[e] {
                        on[e] = want;
                        done = false;
                    }
                }
                Kind::Regulator {
                    input,
                    ground: g,
                    volts,
                    dropout,
                    boost,
                    ..
                } => {
                    let vin = volt(&x, input) - volt(&x, g);
                    let want = if boost {
                        if vin < 1.8 {
                            Mode::Off
                        } else {
                            Mode::On
                        }
                    } else if vin < 1. {
                        Mode::Off
                    } else if vin < volts + dropout {
                        Mode::Dropout
                    } else {
                        Mode::On
                    };
                    if want != modes[e] {
                        modes[e] = want;
                        done = false;
                    }
                }
                _ => {}
            }
        }
        if done {
            settled = true;
            break;
        }
    }
    if !settled {
        return Err("The test went round in circles and couldn't settle on an answer. Try simplifying the circuit.".into());
    }
    let v: Vec<f64> = (0..nodes).map(|n| volt(&x, n)).collect();
    let mut i = vec![0.; c.elements.len()];
    let mut p = vec![0.; c.elements.len()];
    for (e, el) in c.elements.iter().enumerate() {
        (i[e], p[e]) = match el.kind {
            Kind::Resistor { a, b, ohms } => {
                let dv = v[a] - v[b];
                (dv / ohms, dv * dv / ohms)
            }
            Kind::Switch { a, b, closed } => {
                let dv = v[a] - v[b];
                let g = if closed { 1. / 0.02 } else { 0. };
                (dv * g, dv * dv * g)
            }
            Kind::Mosfet { d, s, on_ohms, .. } => {
                let dv = v[d] - v[s];
                let g = if on[e] { 1. / on_ohms } else { 0. };
                (dv * g, dv * dv * g)
            }
            Kind::Diode { a, k, vf, n, iref, rs } => {
                let dv = v[a] - v[k];
                let amps = diode(dv, vf, n, iref, rs).0;
                (amps, amps * dv)
            }
            Kind::Source { .. } => (x[branch[e]], 0.),
            Kind::Regulator {
                input,
                output,
                ground: g,
                ..
            } => {
                let j = x[branch[e]];
                let own = if modes[e] == Mode::Off { 0. } else { 0.005 };
                (j, (v[input] - v[output]) * j + (v[input] - v[g]) * own)
            }
        };
    }
    Ok(Solution { v, i, p, modes })
}

/// Solve `a·x = b` by Gaussian elimination with partial pivoting.
fn gauss(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for k in 0..n {
        let pivot = (k..n).max_by(|&i, &j| a[i][k].abs().total_cmp(&a[j][k].abs()))?;
        if a[pivot][k].abs() < 1e-15 {
            return None;
        }
        a.swap(k, pivot);
        b.swap(k, pivot);
        for r in k + 1..n {
            let f = a[r][k] / a[k][k];
            if f != 0. {
                let pivot_row = a[k].clone();
                for (arc, pc) in a[r][k..n].iter_mut().zip(&pivot_row[k..n]) {
                    *arc -= f * pc;
                }
                b[r] -= f * b[k];
            }
        }
    }
    let mut x = vec![0.; n];
    for k in (0..n).rev() {
        let sum: f64 = (k + 1..n).map(|c| a[k][c] * x[c]).sum();
        x[k] = (b[k] - sum) / a[k][k];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

fn report(s: &Schematic, c: &Circuit, ground: Node, sol: &Solution, pins: &Pins) -> Report {
    let mut findings = c.notes.clone();
    let v = |n: Node| sol.v[n] - sol.v[ground];
    let held = anchored(c, ground, sol);
    let at = |reference: &str, number: &str| {
        pins.get(&(reference.to_owned(), number.to_owned()))
            .map_or(0., |&n| v(n))
    };
    // Floating: only `owner`'s own pin is on the net, and no supply drives it.
    let floating = |n: Node, owner: usize| {
        pins.values().filter(|&&m| m == n).count() <= 1
            && !c.elements.iter().any(|e| {
                e.owner != Some(owner)
                    && match e.kind {
                        Kind::Resistor { a, b, .. } | Kind::Switch { a, b, .. } => a == n || b == n,
                        Kind::Diode { a, k, .. } => a == n || k == n,
                        Kind::Source { p, m, .. } => p == n || m == n,
                        Kind::Regulator { input, output, ground, .. } => {
                            [input, output, ground].contains(&n)
                        }
                        Kind::Mosfet { g, d, s, .. } => [g, d, s].contains(&n),
                    }
            })
    };
    let mut parts = Vec::new();
    let mut powered = false;
    for (k, e) in c.elements.iter().enumerate() {
        if let Kind::Source { p, .. } = e.kind {
            powered = true;
            if e.owner.is_none() && sol.i[k].abs() > 10. {
                findings.push(Finding {
                    reference: String::new(),
                    level: Level::Bad,
                    text: format!(
                        "Short circuit on {}: {} would flow. Look for a wire or closed button straight across the supply.",
                        c.names[p],
                        amps_text(sol.i[k].abs())
                    ),
                });
            }
        }
    }
    if !powered {
        findings.push(Finding {
            reference: String::new(),
            level: Level::Note,
            text: "Nothing powers this circuit. Add USB-C, a barrel jack, a battery (type 3.7V in a JST's value) or a VCC or 3V3 rail.".into(),
        });
    }
    for (index, sym) in s.symbols.iter().enumerate() {
        let mine: Vec<usize> = (0..c.elements.len())
            .filter(|&e| c.elements[e].owner == Some(index))
            .collect();
        let Some(&main) = mine.first() else {
            continue;
        };
        let r = sym.reference.as_str();
        let ratings = library::info_for(&sym.part)
            .map(|i| i.ratings)
            .unwrap_or_default();
        let amps = sol.i[main];
        let watts: f64 = mine.iter().map(|&e| sol.p[e]).sum();
        let mut level = Level::Good;
        let mut say = |lvl: Level, text: String| {
            level = level.max(lvl);
            findings.push(Finding {
                reference: r.into(),
                level: lvl,
                text,
            });
        };
        let summary = match c.elements[main].kind {
            Kind::Resistor { a, b, .. } => {
                let dv = (v(a) - v(b)).abs();
                limit_watts(&mut say, r, watts, ratings, "Use a bigger size (1206 or through-hole) or a larger value.");
                if let Some(max) = ratings.volts.filter(|&m| dv > m) {
                    say(Level::Bad, format!("{r} has {} across it; it's rated {}.", volts_text(dv), volts_text(max)));
                }
                format!("{} · {}", amps_text(amps.abs()), watts_text(watts))
            }
            Kind::Diode { a, k, vf, .. } => {
                let dv = v(a) - v(k);
                let led = sym.part.starts_with("LED");
                if led && dv < -0.1 {
                    say(Level::Warn, format!("{r} is reversed: its anode is below its cathode, so it stays off. Flip the LED or swap its wires."));
                }
                if let Some(max) = ratings.volts.filter(|&m| -dv > m) {
                    say(Level::Bad, format!("{r} is backwards with {} on it; it only takes {} that way. Flip it.", volts_text(-dv), volts_text(max)));
                }
                if let Some(max) = ratings.amps {
                    if amps > max {
                        say(Level::Bad, format!(
                            "{r}: {}, but it's rated {}. It'll burn out.{}",
                            amps_text(amps),
                            amps_text(max),
                            if led { " Add or raise the resistor in series with it (the Part tester works out the value)." } else { "" }
                        ));
                    } else if amps > 0.8 * max {
                        say(Level::Warn, format!("{r}: {} is close to its {} limit.", amps_text(amps), amps_text(max)));
                    }
                }
                limit_watts(&mut say, r, watts, Ratings { amps: None, ..ratings }, "");
                if led {
                    if amps < 1e-4 && !(held[a] && held[k]) {
                        say(Level::Note, format!("{r} stays dark: nothing is driving it."));
                    } else if amps < 1e-4 {
                        say(Level::Note, format!(
                            "{r} stays dark: {} across it, and it needs about {} to light.",
                            volts_text(dv.max(0.)),
                            volts_text(vf - 0.2)
                        ));
                    } else if amps < 1e-3 {
                        say(Level::Note, format!("{r} is lit but very dim ({}).", amps_text(amps)));
                    }
                }
                if amps.abs() < 1e-6 {
                    "off".into()
                } else {
                    format!("{} · {}", amps_text(amps), volts_text(dv))
                }
            }
            Kind::Mosfet { g, d, s: src, .. } => {
                let vgs = v(g) - v(src);
                let vds = (v(d) - v(src)).abs();
                let on = amps.abs() > 0. || vgs > 2.1;
                if floating(g, index) {
                    say(Level::Warn, format!("{r}'s gate isn't connected to anything, so it'll switch on and off by itself. Add a 10k resistor from the gate to GND."));
                } else if vgs > 2.1 && vgs < 4. {
                    say(Level::Note, format!("{r}'s gate gets {}; a 2N7002 only switches fully on near 4.5 V. Fine for small loads like LEDs.", volts_text(vgs)));
                }
                if let Some(max) = ratings.amps.filter(|&m| amps.abs() > m) {
                    say(Level::Bad, format!("{r} carries {}; it's rated {}. Use a bigger MOSFET (like an AO3400).", amps_text(amps.abs()), amps_text(max)));
                }
                if let Some(max) = ratings.volts.filter(|&m| vds > m) {
                    say(Level::Bad, format!("{r} has {} across it; it's rated {}.", volts_text(vds), volts_text(max)));
                }
                limit_watts(&mut say, r, watts, Ratings { amps: None, volts: None, ..ratings }, "");
                if on {
                    format!("on · {}", amps_text(amps.abs()))
                } else {
                    "off".into()
                }
            }
            Kind::Regulator { input, output, ground: g, volts, dropout, .. } => {
                let vin = v(input) - v(g);
                let vout = v(output) - v(g);
                let chip = matches!(sym.part.as_str(), "RPi_Pico" | "XIAO_ESP32C3" | "ESP32_DevKitC");
                if let Some(max) = ratings.volts.filter(|&m| vin > m) {
                    say(Level::Bad, format!(
                        "{r} gets {} in, but takes at most {}. It'll be damaged.",
                        volts_text(vin),
                        volts_text(max)
                    ));
                }
                match sol.modes[main] {
                    Mode::Off => say(Level::Note, format!("{r} has no power coming in.")),
                    Mode::Dropout => say(Level::Warn, format!(
                        "{r} needs at least {} in to make {}, but gets {}. Its output sags to {}.",
                        volts_text(volts + dropout),
                        volts_text(volts),
                        volts_text(vin),
                        volts_text(vout)
                    )),
                    Mode::On => {}
                }
                if !chip {
                    if let Some(max) = ratings.amps.filter(|&m| amps > m) {
                        say(Level::Bad, format!("{r} is asked for {}; it gives at most {}.", amps_text(amps), amps_text(max)));
                    }
                    let theta = if sym.part == "TO-220" { THETA_TO220 } else { THETA_SOT223 };
                    let rise = watts * theta;
                    if let Some(max) = ratings.watts {
                        if watts > max {
                            say(Level::Bad, format!(
                                "{r} turns {} into heat, about {:.0} °C above room. Too hot: use a lower input voltage, a heatsink, or a switching regulator.",
                                watts_text(watts),
                                rise
                            ));
                        } else if watts > 0.6 * max {
                            say(Level::Warn, format!(
                                "{r} runs warm: {} of heat, about {:.0} °C above room. Give it plenty of copper.",
                                watts_text(watts),
                                rise
                            ));
                        }
                    }
                }
                if sol.modes[main] == Mode::Off {
                    "unpowered".into()
                } else if chip {
                    let pin = if sym.part == "RPi_Pico" { "VSYS" } else { "5V" };
                    format!("power model · {} on {pin}", volts_text(vin))
                } else {
                    format!("{} → {} · {}", volts_text(vin), volts_text(vout), amps_text(amps))
                }
            }
            Kind::Source { volts, .. } => {
                let out = amps;
                if out.abs() > 10. {
                    say(Level::Bad, format!(
                        "Short circuit: {} would pour out of {r}. Look for a wire or closed button straight across + and −.",
                        amps_text(out.abs())
                    ));
                } else if let Some(max) = ratings.amps.filter(|&m| out > m) {
                    say(Level::Bad, format!("{r} is asked for {}; it's rated {}.", amps_text(out), amps_text(max)));
                } else if sym.part == "USB_C_Power" && out > 0.9 {
                    say(Level::Warn, format!(
                        "{r} draws {}. A phone charger can give that, but a laptop USB port stops at 0.9 A.",
                        amps_text(out)
                    ));
                }
                if out < -1e-3 {
                    say(Level::Warn, format!("Current flows back into {r} ({}). Another supply is pushing against it.", amps_text(-out)));
                }
                if sym.part == "USB_C_Power" {
                    let gnd = pins.get(&(r.to_owned(), "A12".to_owned())).copied();
                    let missing: Vec<&str> = [("A5", "CC1"), ("B5", "CC2")]
                        .into_iter()
                        .filter(|(number, _)| {
                            let cc = pins.get(&(r.to_owned(), (*number).to_owned())).copied();
                            !c.elements.iter().any(|e| match e.kind {
                                Kind::Resistor { a, b, ohms } => {
                                    (4000. ..=6500.).contains(&ohms)
                                        && cc.is_some()
                                        && ((Some(a) == cc && (Some(b) == gnd || b == ground))
                                            || (Some(b) == cc && (Some(a) == gnd || a == ground)))
                                }
                                _ => false,
                            })
                        })
                        .map(|(_, name)| name)
                        .collect();
                    if !missing.is_empty() {
                        say(Level::Warn, format!(
                            "{r}: {} need{} a 5.1k resistor to GND, or USB-C chargers won't turn the power on. (USB-A-to-C cables work without.)",
                            missing.join(" and "),
                            if missing.len() == 1 { "s" } else { "" }
                        ));
                    }
                }
                format!("{} · {}", volts_text(volts), amps_text(out.max(0.)))
            }
            Kind::Switch { closed, .. } => {
                if let Some(max) = ratings.amps.filter(|&m| amps.abs() > m) {
                    say(Level::Bad, format!(
                        "{r} switches {}; small buttons take about {}. Let it switch a MOSFET instead.",
                        amps_text(amps.abs()),
                        amps_text(max)
                    ));
                }
                if closed {
                    format!("pressed · {}", amps_text(amps.abs()))
                } else {
                    format!("open · {} across", volts_text((at(r, "1") - at(r, "3")).abs()))
                }
            }
        };
        parts.push(PartResult {
            reference: r.into(),
            level,
            summary,
            amps,
            watts,
        });
    }
    // Capacitors aren't in the circuit at DC, but their voltage still matters.
    for sym in &s.symbols {
        if !sym.part.starts_with("C_") {
            continue;
        }
        let r = sym.reference.as_str();
        let dv = (at(r, "1") - at(r, "2")).abs();
        let rated = parse_volts(&sym.value).or_else(|| {
            library::info_for(&sym.part).and_then(|i| i.ratings.volts)
        });
        let mut level = Level::Good;
        if let Some(max) = rated {
            if dv > max {
                level = Level::Bad;
                findings.push(Finding {
                    reference: r.into(),
                    level,
                    text: format!("{r} has {} on it, but it's rated {}. It can crack or short.", volts_text(dv), volts_text(max)),
                });
            } else if dv > 0.8 * max {
                level = Level::Warn;
                findings.push(Finding {
                    reference: r.into(),
                    level,
                    text: format!("{r}: {} is near its {} rating. Ceramic capacitors lose most of their value there; pick a higher voltage.", volts_text(dv), volts_text(max)),
                });
            }
        }
        parts.push(PartResult {
            reference: r.into(),
            level,
            summary: volts_text(dv),
            amps: 0.,
            watts: 0.,
        });
    }
    findings.extend(servo_check(s));
    findings.sort_by(|a, b| b.level.cmp(&a.level));
    let volts = c
        .names
        .iter()
        .enumerate()
        .filter(|&(n, _)| held[n])
        .map(|(n, name)| (name.clone(), v(n)))
        .collect();
    Report {
        has_supply: powered,
        volts,
        pin_volts: pins
            .iter()
            .filter(|&(_, &n)| held[n])
            .map(|(pin, &n)| (pin.clone(), v(n)))
            .collect(),
        parts,
        findings,
    }
}

/// Nets with a real path to ground or a supply. The rest float: their
/// voltage is whatever the solver's tiny leak resistors make it, so it means
/// nothing.
fn anchored(c: &Circuit, ground: Node, sol: &Solution) -> Vec<bool> {
    let mut links: Vec<(Node, Node)> = Vec::new();
    for (e, el) in c.elements.iter().enumerate() {
        match el.kind {
            Kind::Resistor { a, b, .. } => links.push((a, b)),
            Kind::Switch { a, b, closed: true } => links.push((a, b)),
            Kind::Mosfet { d, s, .. } if sol.i[e].abs() > 1e-9 => links.push((d, s)),
            Kind::Diode { a, k, .. } if sol.i[e].abs() > 1e-6 => links.push((a, k)),
            Kind::Source { p, m, .. } => links.push((p, m)),
            Kind::Regulator { input, output, ground: g, .. } if sol.modes[e] != Mode::Off => {
                links.push((input, g));
                links.push((output, g));
            }
            _ => {}
        }
    }
    let mut held = vec![false; c.names.len()];
    let mut stack = vec![ground];
    held[ground] = true;
    // A supply's own terminals are held even when nothing else touches them.
    for el in &c.elements {
        if let Kind::Source { p, m, .. } = el.kind {
            for n in [p, m] {
                if !held[n] {
                    held[n] = true;
                    stack.push(n);
                }
            }
        }
    }
    while let Some(n) = stack.pop() {
        for &(a, b) in &links {
            for (from, to) in [(a, b), (b, a)] {
                if from == n && !held[to] {
                    held[to] = true;
                    stack.push(to);
                }
            }
        }
    }
    held
}

fn limit_watts(say: &mut impl FnMut(Level, String), r: &str, watts: f64, ratings: Ratings, fix: &str) {
    if let Some(max) = ratings.watts {
        if watts > max {
            say(
                Level::Bad,
                format!("{r} turns {} into heat; it's rated {}. It'll scorch. {fix}", watts_text(watts), watts_text(max))
                    .trim_end()
                    .into(),
            );
        } else if watts > 0.8 * max {
            say(
                Level::Warn,
                format!("{r} runs hot: {} of its {} rating.", watts_text(watts), watts_text(max)),
            );
        }
    }
}

/// One part on its own, wired up the usual way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bench {
    /// Supply voltage (V).
    pub supply: f64,
    /// A resistor in series (Ω), 0 for none. For a MOSFET, its load.
    pub series_ohms: f64,
    /// What the output feeds, for regulators and connectors (A).
    pub load_amps: f64,
    /// Gate voltage for a MOSFET (V).
    pub gate: f64,
    /// Button held down.
    pub pressed: bool,
}

impl Default for Bench {
    fn default() -> Self {
        Self {
            supply: 5.,
            series_ohms: 220.,
            load_amps: 0.1,
            gate: 3.3,
            pressed: true,
        }
    }
}

/// How the bench wires a part: what the settings mean for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setup {
    /// Supply, series resistor, part, ground.
    Series,
    /// The part straight across the supply.
    Across,
    /// Supply in, load on the output.
    Regulator,
    /// Supply through a load into the drain; gate voltage on the gate.
    Switch,
    /// The part *is* the supply, feeding a load.
    Supply,
    /// Nothing to test on its own.
    None,
}

/// Whether the circuit test models `part` (others are left out with a note).
pub fn simulated(part: &str) -> bool {
    matches!(
        part,
        "R_0805"
            | "R_0603"
            | "R_Axial"
            | "C_0805"
            | "C_0603"
            | "LED_0805"
            | "LED_0603"
            | "LED_5mm"
            | "D_SOD-123"
            | "D_SMA"
            | "2N7002"
            | "AMS1117"
            | "TO-220"
            | "RPi_Pico"
            | "XIAO_ESP32C3"
            | "ESP32_DevKitC"
            | "USB_C_Power"
            | "BarrelJack"
            | "JST_PH_2"
            | "TerminalBlock_2"
            | "Button_6mm"
            | "LRS-200-12"
            | "XL4015_Buck"
            | "Fuse_Inline"
    )
}

/// Plain-language coverage of the existing circuit test, not a new model
/// or a guarantee of electrical correctness.
pub fn model_scope(part: &str) -> &'static str {
    match part {
        "RPi_Pico" | "XIAO_ESP32C3" | "ESP32_DevKitC" =>
            "Power model only: estimated load; GPIO and firmware aren't modeled.",
        "Fuse_Inline" =>
            "Continuity only: a closed link; fuse rating and tripping aren't checked.",
        "XL4015_Buck" =>
            "Approximate DC regulator; efficiency, ripple and startup aren't modeled.",
        "JST_PH_2" | "TerminalBlock_2" =>
            "Supply model only when the value specifies voltage; otherwise the connector is left out.",
        "C_0805" | "C_0603" =>
            "DC voltage rating only; capacitance and transients aren't modeled.",
        "MountingHole_M3" => "Mechanical part; no electrical model needed.",
        _ if simulated(part) => "Simplified DC model, not a complete device test.",
        _ => "This part isn't simulated.",
    }
}

pub fn setup_for(part: &str) -> Setup {
    match part {
        "LED_0805" | "LED_0603" | "LED_5mm" | "D_SOD-123" | "D_SMA" | "Button_6mm" => {
            Setup::Series
        }
        "R_0805" | "R_0603" | "R_Axial" | "C_0805" | "C_0603" => Setup::Across,
        "AMS1117" | "TO-220" | "RPi_Pico" | "XIAO_ESP32C3" | "ESP32_DevKitC" | "XL4015_Buck" => {
            Setup::Regulator
        }
        "2N7002" => Setup::Switch,
        "USB_C_Power" | "BarrelJack" | "JST_PH_2" | "TerminalBlock_2" | "LRS-200-12" => Setup::Supply,
        _ => Setup::None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BenchReport {
    pub result: PartResult,
    pub findings: Vec<Finding>,
    /// Helpful numbers: "For 10 mA use 330 Ω".
    pub tips: Vec<String>,
}

/// Test one part, `part` with value `value`, on its own.
pub fn bench(part: &str, value: &str, b: Bench) -> Result<BenchReport, String> {
    let supply = b.supply.clamp(0.1, 60.);
    let plus = format!("+{}V", trim_num(supply));
    let mut s = Schematic::default();
    let dut = s.place(part, [0, 0])?;
    s.symbols[0].value = value.into();
    let tie = |s: &mut Schematic, reference: &str, number: &str, net: &str| {
        let sym = s.symbols.iter().find(|x| x.reference == reference).unwrap();
        let pin = sym.pins().into_iter().find(|p| p.number == number).unwrap();
        let at = sym.pin_at(&pin);
        s.labels.insert(at, net.into());
    };
    let add = |s: &mut Schematic, part: &str, value: String, x: i32| -> Result<String, String> {
        let r = s.place(part, [x, 0])?;
        s.symbols.last_mut().unwrap().value = value;
        Ok(r)
    };
    let mut pressed = BTreeSet::new();
    let mut tips = Vec::new();
    let resistor = |s: &mut Schematic, ohms: f64, x: i32, from: &str, to: &str| -> Result<(), String> {
        let r = add(s, "R_0805", trim_num(ohms), x)?;
        tie(s, &r, "1", from);
        tie(s, &r, "2", to);
        Ok(())
    };
    match setup_for(part) {
        Setup::Series => {
            let feed = if b.series_ohms > 0. {
                resistor(&mut s, b.series_ohms, 30, &plus, "MID")?;
                "MID"
            } else {
                plus.as_str()
            };
            if part == "Button_6mm" {
                tie(&mut s, &dut, "1", feed);
                tie(&mut s, &dut, "3", "GND");
                if b.pressed {
                    pressed.insert(dut.clone());
                }
            } else {
                tie(&mut s, &dut, "2", feed);
                tie(&mut s, &dut, "1", "GND");
            }
            if part.starts_with("LED") {
                let (vf, _) = led_vf(value);
                for (ma, why) in [(5.0_f64, "soft glow"), (10., "nice and bright"), (20., "full brightness")] {
                    let amps = ma / 1000.;
                    let drop = vf - 2. * VT * (0.02 / amps).ln();
                    if supply > drop + 0.05 {
                        let ohms = e12_up((supply - drop) / amps);
                        tips.push(format!(
                            "For about {ma:.0} mA ({why}), use {} Ω.",
                            trim_num(ohms)
                        ));
                    }
                }
                if tips.is_empty() {
                    tips.push(format!(
                        "{} isn't enough to light this LED; it needs about {}.",
                        volts_text(supply),
                        volts_text(vf)
                    ));
                }
            }
        }
        Setup::Across => {
            tie(&mut s, &dut, "1", &plus);
            tie(&mut s, &dut, "2", "GND");
            if part.starts_with("R_") {
                if let Some(max) = library::info_for(part).and_then(|i| i.ratings.watts) {
                    tips.push(format!(
                        "At {}, the smallest safe value is {} Ω.",
                        volts_text(supply),
                        trim_num(e12_up(supply * supply / max))
                    ));
                }
            }
        }
        Setup::Regulator => {
            let (input, gnd, output) = match part {
                "AMS1117" => ("3", "1", "2"),
                "TO-220" => ("1", "2", "3"),
                "RPi_Pico" => ("40", "38", "36"),
                "ESP32_DevKitC" => ("19", "20", "1"),
                "XL4015_Buck" => ("1", "2", "3"),
                _ => ("14", "13", "12"),
            };
            tie(&mut s, &dut, input, &plus);
            tie(&mut s, &dut, gnd, "GND");
            tie(&mut s, &dut, output, "OUT");
            if part == "XL4015_Buck" {
                tie(&mut s, &dut, "4", "GND");
            }
            let vout = regulator_volts(value)
                .unwrap_or(if matches!(part, "TO-220" | "XL4015_Buck") { 5. } else { 3.3 });
            if b.load_amps > 0. {
                resistor(&mut s, vout / b.load_amps, 30, "OUT", "GND")?;
            }
            if matches!(part, "AMS1117" | "TO-220") {
                let max = library::info_for(part).and_then(|i| i.ratings.watts).unwrap_or(1.);
                let most = max / (supply - vout).max(0.01);
                tips.push(format!(
                    "From {}, it can give about {} before it gets too hot.",
                    volts_text(supply),
                    amps_text(most.min(library::info_for(part).and_then(|i| i.ratings.amps).unwrap_or(1.)))
                ));
            }
        }
        Setup::Switch => {
            let gate = format!("+{}V", trim_num(b.gate.max(0.)));
            tie(&mut s, &dut, "1", if b.gate > 0. { &gate } else { "GND" });
            tie(&mut s, &dut, "2", "GND");
            let load = if b.series_ohms > 0. { b.series_ohms } else { 100. };
            resistor(&mut s, load, 30, &plus, "DRAIN")?;
            tie(&mut s, &dut, "3", "DRAIN");
        }
        Setup::Supply => {
            let (p, m) = match part {
                "USB_C_Power" => ("A9", "A12"),
                "LRS-200-12" => ("7", "4"),
                _ => ("1", "2"),
            };
            if matches!(part, "JST_PH_2" | "TerminalBlock_2" | "BarrelJack" | "LRS-200-12") {
                s.symbols[0].value = format!("{}V", trim_num(supply));
            }
            let volts = if part == "USB_C_Power" { 5. } else { supply };
            tie(&mut s, &dut, p, "VOUT");
            tie(&mut s, &dut, m, "GND");
            if b.load_amps > 0. {
                resistor(&mut s, volts / b.load_amps, 30, "VOUT", "GND")?;
            }
        }
        Setup::None => {
            return Err("This part has nothing to test on its own. Test it in a schematic instead.".into())
        }
    }
    let report = test(&s, &pressed)?;
    let result = report
        .part(&dut)
        .cloned()
        .ok_or("The test didn't reach this part.")?;
    let findings = report
        .findings
        .into_iter()
        .filter(|f| f.reference == dut && !f.text.contains("5.1k"))
        .collect();
    Ok(BenchReport {
        result,
        findings,
        tips,
    })
}

/// The voltage an LED drops at 20 mA, from its colour; `false` if guessed.
fn led_vf(value: &str) -> (f64, bool) {
    let v = value.to_lowercase();
    let has = |s: &str| v.contains(s);
    if has("blue") || has("white") || has("uv") || has("pink") || has("purple") || has("violet") {
        (3.1, true)
    } else if has("green") {
        (2.9, true)
    } else if has("yellow") {
        (2.1, true)
    } else if has("orange") || has("amber") {
        (2.05, true)
    } else if has("ir") && !has("red") {
        (1.3, true)
    } else {
        (2.0, has("red"))
    }
}

/// The voltage a net's name promises: "5V", "+3V3", "12V", "VCC" (5 V).
fn net_volts(name: &str) -> Option<f64> {
    match name.to_uppercase().as_str() {
        "VCC" | "VDD" => Some(5.),
        "GND" | "VBUS" | "VSYS" => None,
        _ => parse_volts(name),
    }
}

/// The first voltage written in `text`: "3.7V", "12 V" is not read, "3V3".
pub fn parse_volts(text: &str) -> Option<f64> {
    text.split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == '/')
        .find_map(|token| {
            let t = token.trim_start_matches('+').to_lowercase();
            let (whole, frac) = t.split_once('v')?;
            let whole: f64 = whole.parse().ok()?;
            let v = if frac.is_empty() {
                whole
            } else {
                let digits: String = frac.chars().take_while(char::is_ascii_digit).collect();
                if digits.len() != frac.len() {
                    return None;
                }
                format!("{}.{digits}", whole as i64).parse().ok()?
            };
            (v > 0. && v <= 1000.).then_some(v)
        })
}

/// (running amps, stall amps) for a servo, from the model typed in its value.
pub fn servo_amps(value: &str) -> (f64, f64) {
    let v = value.to_lowercase();
    if v.contains("mg996") {
        (0.9, 2.5)
    } else if v.contains("sg90") {
        (0.25, 0.65)
    } else {
        (0.3, 0.8)
    }
}

/// A current written in a value: "2A", "500mA", "1.5 A". Zero means "unset".
pub fn parse_max_amps(value: &str) -> Option<f64> {
    let tokens: Vec<&str> = value.split([',', ';', '/']).collect();
    tokens.iter().flat_map(|t| t.split_whitespace()).find_map(|t| {
        if let Some(n) = t.strip_suffix("mA") {
            n.parse::<f64>().ok().map(|v| v / 1e3)
        } else {
            t.strip_suffix('A')?.parse::<f64>().ok()
        }
    })
}

/// The smallest current limit among the supplies and regulators: a number in
/// a part's value ("2A") wins over the library rating. `None` when nothing
/// has a usable rating.
fn supply_limit(s: &Schematic) -> Option<f64> {
    s.symbols
        .iter()
        .filter(|y| {
            matches!(
                y.part.as_str(),
                "USB_C_Power" | "BarrelJack" | "JST_PH_2" | "TerminalBlock_2" | "LRS-200-12"
                    | "TO-220" | "AMS1117"
            )
        })
        .filter_map(|y| {
            parse_max_amps(&y.value).or_else(|| library::info_for(&y.part).and_then(|i| i.ratings.amps))
        })
        .filter(|&a| a > 0.)
        .reduce(f64::min)
}

/// Servo brown-out check: running current, then every servo stalling at once.
/// No servos, no line.
fn servo_check(s: &Schematic) -> Option<Finding> {
    let servos: Vec<(f64, f64)> = s
        .symbols
        .iter()
        .filter(|y| y.part == "Servo_MG90S")
        .map(|y| servo_amps(&y.value))
        .collect();
    if servos.is_empty() {
        return None;
    }
    let run: f64 = servos.iter().map(|x| x.0).sum();
    let stall: f64 = servos.iter().map(|x| x.1).sum();
    let note = |level, text| Some(Finding { reference: String::new(), level, text });
    let Some(max) = supply_limit(s) else {
        return note(
            Level::Note,
            format!(
                "Servos can pull {} when they stall. Set the supply's max current (type it in its value, like 2A) so the test can check it.",
                amps_text(stall)
            ),
        );
    };
    let (run_t, stall_t, max_t) = (trim_num(run), trim_num(stall), trim_num(max));
    if run > max {
        return note(
            Level::Bad,
            format!("Servos need {run_t} A even when running, but the supply gives only {max_t} A. Add a bigger supply."),
        );
    }
    if stall > max {
        return note(
            Level::Warn,
            format!(
                "OK at running ({run_t} A of {max_t} A). Stall peak {stall_t} A is more than the {max_t} A supply — add a bigger supply or a 470 µF capacitor near the servos."
            ),
        );
    }
    note(
        Level::Good,
        format!("OK at running ({run_t} A of {max_t} A) and at stall peak ({stall_t} A of {max_t} A)."),
    )
}

/// A regulator's output from its name: "7805" → 5, "AMS1117-3.3" → 3.3.
fn regulator_volts(value: &str) -> Option<f64> {
    if let Some(v) = parse_volts(value) {
        return Some(v);
    }
    if let Some((_, tail)) = value.rsplit_once('-') {
        let num: String = tail
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if let Some(v) = num.parse::<f64>().ok().filter(|v| (0.8..=24.).contains(v)) {
            return Some(v);
        }
    }
    let at = value.find("78")?;
    let digits: String = value[at + 2..].chars().take(2).collect();
    digits
        .parse::<f64>()
        .ok()
        .filter(|v| digits.len() == 2 && (1. ..=24.).contains(v))
}

/// A value with an SI letter: "330", "4.7k", "4k7", "1M", "100n", "1R5".
pub fn parse_si(text: &str) -> Option<f64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[start..];
    let mut chars = rest.char_indices().peekable();
    let mut number = String::new();
    while let Some(&(_, c)) = chars.peek() {
        if c.is_ascii_digit() || c == '.' {
            number.push(c);
            chars.next();
        } else {
            break;
        }
    }
    let scale = match chars.peek().map(|&(_, c)| c) {
        Some('R' | 'r' | 'Ω') => Some(1.),
        Some('k' | 'K') => Some(1e3),
        Some('M') => Some(1e6),
        Some('G') => Some(1e9),
        Some('m') => Some(1e-3),
        Some('u' | 'µ') => Some(1e-6),
        Some('n') => Some(1e-9),
        Some('p') => Some(1e-12),
        _ => None,
    };
    if let Some(scale) = scale {
        chars.next();
        // "4k7": digits after the letter are the decimals.
        let decimals: String = chars
            .by_ref()
            .map(|(_, c)| c)
            .take_while(char::is_ascii_digit)
            .collect();
        let whole = if decimals.is_empty() || number.contains('.') {
            number
        } else {
            format!("{number}.{decimals}")
        };
        return Some(whole.parse::<f64>().ok()? * scale);
    }
    number.parse().ok()
}

/// The next standard (E12) resistor value at or above `ohms`.
pub fn e12_up(ohms: f64) -> f64 {
    const E12: [f64; 12] = [1.0, 1.2, 1.5, 1.8, 2.2, 2.7, 3.3, 3.9, 4.7, 5.6, 6.8, 8.2];
    if ohms <= 1. {
        return 1.;
    }
    let decade = 10f64.powf(ohms.log10().floor());
    E12.iter()
        .map(|m| m * decade)
        .chain([10. * decade])
        .find(|&v| v >= ohms * 0.999)
        .unwrap()
}

fn trim_num(v: f64) -> String {
    let v = (v * 1000.).round() / 1000.;
    if v >= 1e6 && (v / 1e6).fract() == 0. {
        format!("{}M", v / 1e6)
    } else if v >= 1e3 && ((v / 1e3) * 10.).fract() == 0. {
        format!("{}k", v / 1e3)
    } else {
        format!("{v}")
    }
}

pub fn amps_text(a: f64) -> String {
    if a >= 1. {
        format!("{a:.2} A")
    } else if a >= 0.01 {
        format!("{:.1} mA", a * 1e3)
    } else if a >= 1e-4 {
        format!("{:.2} mA", a * 1e3)
    } else if a >= 1e-6 {
        format!("{:.0} µA", a * 1e6)
    } else {
        "0 mA".into()
    }
}

/// Total current the supplies and batteries put out, in amps, from a test.
pub fn supply_amps(schematic: &Schematic, report: &Report) -> f64 {
    schematic
        .symbols
        .iter()
        .filter(|s| {
            matches!(
                s.part.as_str(),
                "USB_C_Power" | "BarrelJack" | "JST_PH_2" | "TerminalBlock_2" | "LRS-200-12"
            )
        })
        .filter_map(|s| report.part(&s.reference))
        .map(|p| p.amps.max(0.))
        .sum()
}

/// Battery terminal voltage under load, using V = I × R for the internal drop.
/// The result is not clamped: a negative value signals that the assumed load
/// exceeds what this idealized battery model can support.
pub fn voltage_after_sag(nominal_volts: f64, supply_amps: f64, internal_ohms: f64) -> f64 {
    nominal_volts - supply_amps.max(0.) * internal_ohms.max(0.)
}

/// Estimate voltage lost in a copper lead pair. `length_m` is the one-way
/// cable length and `area_mm2` is conductor cross-section per lead.
pub fn copper_lead_drop(amps: f64, length_m: f64, area_mm2: f64) -> Option<(f64, f64)> {
    if !amps.is_finite() || amps <= 0. || !length_m.is_finite() || length_m <= 0.
        || !area_mm2.is_finite() || area_mm2 <= 0.
    {
        return None;
    }
    let resistance_ohms = 2. * 0.01724 * length_m / area_mm2;
    Some((resistance_ohms, amps * resistance_ohms))
}

/// How long a battery lasts: "About 18 h (110 mA average)". Only 80% of the
/// rated capacity is counted as usable. `duty_percent` is the share of the
/// time the circuit is on (0–100).
pub fn battery_life(supply_amps: f64, capacity_mah: f64, duty_percent: f64) -> String {
    let average_ma = supply_amps.max(0.) * 1e3 * (duty_percent / 100.).clamp(0., 1.);
    if average_ma < 1e-3 {
        return "Runs indefinitely (no current drawn)".into();
    }
    if capacity_mah <= 0. {
        return "Enter a battery capacity above 0 mAh".into();
    }
    let hours = capacity_mah * 0.8 / average_ma;
    let average = if average_ma >= 10. {
        format!("{average_ma:.0} mA")
    } else {
        format!("{average_ma:.2} mA")
    };
    if hours > 48. {
        format!("About {:.1} days ({average} average)", hours / 24.)
    } else {
        format!("About {hours:.0} h ({average} average)")
    }
}

pub fn watts_text(w: f64) -> String {
    if w >= 1. {
        format!("{w:.2} W")
    } else {
        format!("{:.0} mW", w * 1e3)
    }
}

pub fn volts_text(v: f64) -> String {
    format!("{v:.2} V")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(s: &Schematic, reference: &str, number: &str) -> crate::Point {
        let symbol = s.symbols.iter().find(|s| s.reference == reference).unwrap();
        symbol.pin_at(&symbol.pins().into_iter().find(|p| p.number == number).unwrap())
    }

    fn label(s: &mut Schematic, reference: &str, number: &str, net: &str) {
        let at = pin(s, reference, number);
        s.labels.insert(at, net.into());
    }

    #[test]
    fn net_loads_group_parts_keep_missing_ratings_and_flag_supply_overload() {
        let mut s = Schematic::default();
        s.place("USB_C_Power", [0, 0]).unwrap();
        s.place("C_0805", [40, 0]).unwrap();
        label(&mut s, "J1", "A9", "5V");
        label(&mut s, "C1", "1", "5V");
        label(&mut s, "C1", "2", "GND");
        let mut report = Report::default();
        report.parts.push(PartResult { reference: "C1".into(), level: Level::Good, summary: "2 A".into(), amps: 2., watts: 10. });
        let loads = net_loads(&s, &report);
        let five = loads.iter().find(|l| l.net == "5V").unwrap();
        assert_eq!(five.amps, 2.);
        assert_eq!(five.supply_rating_amps, Some(3.));
        assert!(five.unrated_parts.contains(&"C1".to_string()));
        report.parts[0].amps = 4.;
        let overloaded = net_loads(&s, &report);
        let five = overloaded.iter().find(|l| l.net == "5V").unwrap();
        assert!(five.amps > five.supply_rating_amps.unwrap());
        assert_eq!(overloaded.iter().find(|l| l.net == "GND").unwrap().amps, 4.);
    }

    #[test]
    fn circuit_test_reminds_about_missing_chip_decoupling_and_accepts_supply_to_ground_cap() {
        let mut s = Schematic::default();
        s.place("XIAO_ESP32C3", [0, 0]).unwrap();
        label(&mut s, "U1", "12", "3V3");
        label(&mut s, "U1", "13", "GND");
        let missing = decoupling_findings(&s);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].reference, "U1");
        assert!(missing[0].text.contains("decoupling capacitor"));
        let report = test(&s, &BTreeSet::new()).unwrap();
        assert!(report.findings.iter().any(|f| f.reference == "U1" && f.text.contains("decoupling capacitor")));

        s.place("C_0805", [40, 0]).unwrap();
        label(&mut s, "C1", "1", "3V3");
        label(&mut s, "C1", "2", "GND");
        assert!(decoupling_findings(&s).is_empty());
    }

    #[test]
    fn unrelated_capacitors_and_non_chip_parts_do_not_satisfy_or_trigger_reminder() {
        let mut s = Schematic::default();
        s.place("XIAO_ESP32C3", [0, 0]).unwrap();
        s.place("C_0603", [30, 0]).unwrap();
        s.place("R_0805", [60, 0]).unwrap();
        label(&mut s, "U1", "12", "3V3");
        label(&mut s, "U1", "13", "GND");
        label(&mut s, "C1", "1", "3V3");
        label(&mut s, "C1", "2", "SIGNAL");
        label(&mut s, "R1", "1", "3V3");
        assert_eq!(decoupling_findings(&s).iter().map(|f| f.reference.as_str()).collect::<Vec<_>>(), vec!["U1"]);
    }

    #[test]
    fn pin_voltages_include_driven_unwired_pins_and_omit_floating_pins() {
        let mut s = Schematic::default();
        s.place("JST_PH_2", [0, 0]).unwrap();
        s.symbols[0].value = "5V".into();
        s.place("R_0805", [30, 0]).unwrap();
        s.symbols[1].value = "1k".into();
        label(&mut s, "R1", "1", "FLOATING");

        let report = test(&s, &BTreeSet::new()).unwrap();
        let read = |reference: &str, number: &str| report.pin_voltage(&(reference.into(), number.into()));
        assert!((read("J1", "1").unwrap() - read("J1", "2").unwrap() - 5.).abs() < 1e-6);
        assert_eq!(read("R1", "1"), None);
        assert_eq!(read("R1", "2"), None);
    }

    #[test]
    fn a_resistor_divider_matches_ohms_law() {
        // Hand calc: 5 V across 1 kOhm + 2 kOhm = 3 kOhm gives I = 5 / 3000 = 1.6667 mA.
        // The middle net sits I x 2 kOhm = 3.3333 V; R2 burns I^2 R = 5.556 mW.
        let mut s = Schematic::default();
        s.place("JST_PH_2", [0, 0]).unwrap();
        s.symbols[0].value = "5V".into();
        s.place("R_0805", [30, 0]).unwrap();
        s.symbols[1].value = "1k".into();
        s.place("R_0805", [60, 0]).unwrap();
        s.symbols[2].value = "2k".into();
        for (r, n, net) in [
            ("J1", "1", "TOP"),
            ("J1", "2", "GND"),
            ("R1", "1", "TOP"),
            ("R1", "2", "MID"),
            ("R2", "1", "MID"),
            ("R2", "2", "GND"),
        ] {
            label(&mut s, r, n, net);
        }
        let report = test(&s, &BTreeSet::new()).unwrap();
        assert!((report.volts["MID"] - 10. / 3.).abs() < 1e-4, "{:?}", report.volts);
        assert!((report.part("R1").unwrap().amps - 5. / 3000.).abs() < 1e-7);
        assert!((report.part("R2").unwrap().amps - 5. / 3000.).abs() < 1e-7);
        assert!((report.part("R2").unwrap().watts - (5. / 3000.) * (5. / 3000.) * 2000.).abs() < 1e-7);
    }

    /// USB-C → resistor → LED → GND, with CC resistors.
    fn usb_led(ohms: &str) -> Schematic {
        let mut s = Schematic::default();
        s.place("USB_C_Power", [0, 0]).unwrap();
        s.place("R_0805", [30, 0]).unwrap();
        s.place("LED_0805", [60, 0]).unwrap();
        s.symbols[1].value = ohms.into();
        s.symbols[2].value = "LED red".into();
        for (r, n, net) in [
            ("J1", "A9", "VBUS"),
            ("J1", "A12", "GND"),
            ("R1", "1", "VBUS"),
            ("R1", "2", "LED_A"),
            ("D1", "2", "LED_A"),
            ("D1", "1", "GND"),
        ] {
            label(&mut s, r, n, net);
        }
        for (x, cc) in [(90, "A5"), (120, "B5")] {
            let r = s.place("R_0805", [x, 0]).unwrap();
            s.symbols.last_mut().unwrap().value = "5.1k".into();
            label(&mut s, "J1", cc, &format!("CC_{cc}"));
            label(&mut s, &r, "1", &format!("CC_{cc}"));
            label(&mut s, &r, "2", "GND");
        }
        s
    }

    #[test]
    fn the_led_helper_finds_the_series_resistor() {
        let s = usb_led("330");
        let i = crate::led::series_resistor(&s, "D1").unwrap();
        assert_eq!(s.symbols[i].reference, "R1");
        assert_eq!(crate::led::series_resistor(&Schematic::default(), "D1"), None);
    }

    #[test]
    fn rc_step_response_calculates_time_constant_and_one_percent_settling() {
        let response = rc_step_response(10_000., 100e-9).unwrap();
        assert!((response.time_constant_seconds - 1e-3).abs() < 1e-12);
        assert!((response.settling_seconds - 1e-3 * 100f64.ln()).abs() < 1e-12);
    }

    #[test]
    fn rc_step_response_rejects_zero_negative_non_finite_and_overflow_values() {
        for (resistance, capacitance) in [
            (0., 1e-6),
            (-1., 1e-6),
            (f64::NAN, 1e-6),
            (f64::INFINITY, 1e-6),
            (1e3, 0.),
            (1e3, -1e-6),
            (1e3, f64::NAN),
            (1e3, f64::INFINITY),
            (f64::MAX, 2.),
        ] {
            assert!(rc_step_response(resistance, capacitance).is_err());
        }
    }

    #[test]
    fn isolated_solver_pins_never_alias_an_explicit_net_name() {
        let mut s = Schematic::default();
        s.place("BarrelJack", [0, 0]).unwrap();
        s.symbols[0].value = "12V".into();
        s.place("R_0805", [30, 0]).unwrap();
        s.place("R_0805", [60, 0]).unwrap();
        s.symbols[1].value = "1k".into();
        s.symbols[2].value = "1k".into();
        for (r, n, net) in [
            ("J1", "1", "VCC"), ("J1", "2", "GND"),
            ("R1", "1", "VCC"), ("R2", "1", "N$R1.2"), ("R2", "2", "GND"),
        ] {
            label(&mut s, r, n, net);
        }
        // R1.2 has no wire or label. The literal label on R2.1 is a
        // legitimate separate single-pin net, not a connection to R1.
        // Reserve the first fallback suffix with an otherwise isolated
        // sheet annotation, which has no solver terminal of its own.
        s.labels.insert([200, 0], "N$R1.2#2".into());
        let before = s.clone();
        let nets = s.netlist();
        assert!(s.erc().iter().any(|i| i.rule == Rule::UnconnectedPin && i.at == pin(&s, "R1", "2")));
        assert!(!s.erc().iter().any(|i| i.rule == Rule::ConflictingNetNames));
        assert_eq!(nets.nets.iter().find(|(name, _)| name == "N$R1.2").unwrap().1, vec![("R2".into(), "1".into())]);
        let report = test(&s, &BTreeSet::new()).unwrap();
        println!("named net {:.3} V, R1 {:.6} A, R2 {:.6} A", report.volts["N$R1.2"], report.part("R1").unwrap().amps, report.part("R2").unwrap().amps);
        assert!(report.volts["N$R1.2"].abs() < 1e-6, "isolated R2 must not be fed by R1");
        assert!(report.part("R1").unwrap().amps.abs() < 1e-6);
        assert!(report.part("R2").unwrap().amps.abs() < 1e-6);
        let (circuit, _, pins) = build(&s, &BTreeSet::new()).unwrap();
        let isolated = pins[&("R1".into(), "2".into())];
        let named = pins[&("R2".into(), "1".into())];
        assert_ne!(isolated, named);
        assert_eq!(circuit.names[isolated], "N$R1.2#3");
        assert_eq!(circuit.names[named], "N$R1.2");
        assert!(!circuit.index.contains_key("N$R1.2#2"));
        assert!((report.volts["N$R1.2#3"] - 12.).abs() < 1e-3);
        assert_eq!(circuit.names[pins[&("J1".into(), "3".into())]], "N$J1.3");
        assert_eq!(s, before);
        assert_eq!(s.netlist(), nets);
    }

    #[test]
    fn reads_values() {
        assert_eq!(parse_si("330 Ω, 5%"), Some(330.));
        assert_eq!(parse_si("4k7"), Some(4700.));
        assert_eq!(parse_si("4.7k"), Some(4700.));
        assert_eq!(parse_si("1M"), Some(1e6));
        assert_eq!(parse_si("1R5"), Some(1.5));
        assert!((parse_si("100n").unwrap() - 1e-7).abs() < 1e-15);
        assert_eq!(parse_si("LED"), None);
        assert_eq!(parse_volts("LiPo 3.7V"), Some(3.7));
        assert_eq!(parse_volts("+3V3"), Some(3.3));
        assert_eq!(parse_volts("12V"), Some(12.));
        assert_eq!(parse_volts("DC 5.5x2.1"), None);
        assert_eq!(net_volts("VCC"), Some(5.));
        assert_eq!(net_volts("LED_A"), None);
        assert_eq!(regulator_volts("7805"), Some(5.));
        assert_eq!(regulator_volts("LM7812"), Some(12.));
        assert_eq!(regulator_volts("AMS1117-3.3"), Some(3.3));
        assert_eq!(regulator_volts("Regulator"), None);
        assert_eq!(e12_up(150.), 150.);
        assert_eq!(e12_up(151.), 180.);
        assert_eq!(e12_up(9.5), 10.);
    }

    #[test]
    fn battery_life_text() {
        assert_eq!(battery_life(0.110, 2000., 100.), "About 15 h (110 mA average)");
        assert_eq!(battery_life(0.1, 2500., 100.), "About 20 h (100 mA average)");
        assert_eq!(battery_life(0., 2000., 100.), "Runs indefinitely (no current drawn)");
        assert_eq!(battery_life(0.1, 2000., 0.), "Runs indefinitely (no current drawn)");
        // 10% duty: 10 mA average, 160 h = 6.7 days.
        assert_eq!(battery_life(0.1, 2000., 10.), "About 6.7 days (10 mA average)");
        assert_eq!(battery_life(0.05, 2000., 100.), "About 32 h (50 mA average)");
        assert_eq!(battery_life(0.1, 0., 100.), "Enter a battery capacity above 0 mAh");
    }

    #[test]
    fn supply_current_is_read_from_the_source() {
        let s = usb_led("330");
        let report = test(&s, &BTreeSet::new()).unwrap();
        let led = report.part("D1").unwrap().amps;
        let supply = supply_amps(&s, &report);
        assert!((supply - led).abs() < 1e-4, "{supply} vs {led}");
        assert!(supply > 0.008);
        assert!(battery_life(supply, 2000., 100.).starts_with("About "));
    }

    #[test]
    fn battery_voltage_sag_covers_no_load_normal_load_and_overload() {
        assert_eq!(voltage_after_sag(3.7, 0., 0.2), 3.7);
        assert!((voltage_after_sag(3.7, 0.5, 0.2) - 3.6).abs() < 1e-12);
        assert!((voltage_after_sag(3.7, 10., 0.5) + 1.3).abs() < 1e-12);
        assert_eq!(voltage_after_sag(3.7, -1., 0.2), 3.7);
        assert_eq!(voltage_after_sag(3.7, 1., -0.2), 3.7);
    }

    #[test]
    fn copper_lead_drop_uses_pair_length_and_copper_area() {
        let (r, drop) = copper_lead_drop(1., 1., 1.).unwrap();
        assert!((r - 0.03448).abs() < 1e-9);
        assert!((drop - 0.03448).abs() < 1e-9);
        let (_, double_length) = copper_lead_drop(1., 2., 1.).unwrap();
        let (_, double_area) = copper_lead_drop(1., 1., 2.).unwrap();
        assert!((double_length - 2. * drop).abs() < 1e-9);
        assert!((double_area - drop / 2.).abs() < 1e-9);
        let (_, round_trip) = copper_lead_drop(0.5, 1., 1.).unwrap();
        assert!((round_trip - drop / 2.).abs() < 1e-9);
        for args in [(0., 1., 1.), (1., 0., 1.), (1., 1., 0.), (-1., 1., 1.), (1., -1., 1.), (1., 1., -1.)] {
            assert_eq!(copper_lead_drop(args.0, args.1, args.2), None);
        }
    }

    #[test]
    fn a_usb_led_with_330_ohms_is_fine() {
        let report = test(&usb_led("330"), &BTreeSet::new()).unwrap();
        let led = report.part("D1").unwrap();
        // (5 − ~1.95) / 330 ≈ 9 mA.
        assert!((0.008..0.0105).contains(&led.amps), "{led:?}");
        assert_eq!(led.level, Level::Good);
        assert!(!report.findings.iter().any(|f| f.reference == "D1" && f.text.contains("is reversed")));
        assert!((report.volts["VBUS"] - 5.).abs() < 1e-6);
        assert_eq!(report.worst(), Level::Good, "{:?}", report.findings);
        let usb = report.part("J1").unwrap();
        assert!((usb.amps - led.amps - 2. * 0.).abs() < 1e-4, "{usb:?}");
    }

    #[test]
    fn a_tiny_resistor_burns_the_led_and_itself() {
        let report = test(&usb_led("47"), &BTreeSet::new()).unwrap();
        assert_eq!(report.part("D1").unwrap().level, Level::Bad);
        assert_eq!(report.part("R1").unwrap().level, Level::Bad, "{:?}", report.findings);
        assert_eq!(report.findings[0].level, Level::Bad);
        assert!(report.findings.iter().any(|f| f.text.contains("burn out")));
    }

    #[test]
    fn missing_cc_resistors_are_pointed_out() {
        let mut s = usb_led("330");
        s.symbols.truncate(3);
        s.labels.retain(|_, n| !n.starts_with("CC"));
        let report = test(&s, &BTreeSet::new()).unwrap();
        assert!(report
            .findings
            .iter()
            .any(|f| f.reference == "J1" && f.text.contains("CC1 and CC2")));
    }

    #[test]
    fn a_backwards_led_stays_dark() {
        let mut s = Schematic::default();
        s.place("LED_0805", [0, 0]).unwrap();
        s.place("R_0805", [30, 0]).unwrap();
        s.symbols[1].value = "1k".into();
        label(&mut s, "R1", "1", "3V3");
        label(&mut s, "R1", "2", "MID");
        label(&mut s, "D1", "1", "MID");
        label(&mut s, "D1", "2", "GND");
        let report = test(&s, &BTreeSet::new()).unwrap();
        assert!(report.part("D1").unwrap().amps.abs() < 1e-6);
        assert!(report.findings.iter().any(|f| f.reference == "D1" && f.level == Level::Warn && f.text.contains("is reversed")));
        assert!(report.findings.iter().any(|f| f.text.contains("stays dark")));
        assert!((report.volts["3V3"] - 3.3).abs() < 1e-9);
    }

    #[test]
    fn a_regulator_regulates_and_heats_up() {
        let mut s = Schematic::default();
        s.place("BarrelJack", [0, 0]).unwrap();
        s.symbols[0].value = "12V".into();
        s.place("AMS1117", [30, 0]).unwrap();
        s.place("R_0805", [60, 0]).unwrap();
        s.symbols[2].value = "10".into();
        for (r, n, net) in [
            ("J1", "1", "VIN"),
            ("J1", "2", "GND"),
            ("U1", "3", "VIN"),
            ("U1", "1", "GND"),
            ("U1", "2", "3V3_OUT"),
            ("R1", "1", "3V3_OUT"),
            ("R1", "2", "GND"),
        ] {
            label(&mut s, r, n, net);
        }
        let report = test(&s, &BTreeSet::new()).unwrap();
        assert!((report.volts["3V3_OUT"] - 3.3).abs() < 1e-6, "{report:?}");
        let u1 = report.part("U1").unwrap();
        // 330 mA from 12 V: (12 − 3.3) × 0.33 ≈ 2.9 W.
        assert!((u1.amps - 0.33).abs() < 1e-3);
        assert!(u1.watts > 2.8);
        assert_eq!(u1.level, Level::Bad);
        // And 1.1 W in the 10 Ω resistor.
        assert_eq!(report.part("R1").unwrap().level, Level::Bad);
        // From 4 V it can't make 3.3 V.
        s.symbols[0].value = "4V".into();
        let report = test(&s, &BTreeSet::new()).unwrap();
        assert!((report.volts["3V3_OUT"] - 2.9).abs() < 1e-6);
        assert!(report.findings.iter().any(|f| f.text.contains("sags")));
    }

    #[test]
    fn a_button_and_mosfet_switch_an_led() {
        let mut s = Schematic::default();
        s.place("Button_6mm", [0, 0]).unwrap();
        s.place("2N7002", [30, 0]).unwrap();
        s.place("R_0805", [60, 0]).unwrap();
        s.place("R_0805", [90, 0]).unwrap();
        s.place("LED_0805", [120, 0]).unwrap();
        s.symbols[2].value = "10k".into(); // gate pull-down
        s.symbols[3].value = "150".into();
        for (r, n, net) in [
            ("SW1", "1", "5V"),
            ("SW1", "3", "GATE"),
            ("Q1", "1", "GATE"),
            ("R1", "1", "GATE"),
            ("R1", "2", "GND"),
            ("Q1", "2", "GND"),
            ("R2", "1", "5V"),
            ("R2", "2", "LED_A"),
            ("D1", "2", "LED_A"),
            ("D1", "1", "DRAIN"),
            ("Q1", "3", "DRAIN"),
        ] {
            label(&mut s, r, n, net);
        }
        let off = test(&s, &BTreeSet::new()).unwrap();
        assert_eq!(off.part("Q1").unwrap().summary, "off");
        assert!(off.part("D1").unwrap().amps < 1e-6);
        // With the MOSFET off nothing holds the drain: no made-up voltage.
        assert!(!off.volts.contains_key("DRAIN"));
        assert!((off.volts["LED_A"] - 5.).abs() < 1e-3);
        let on = test(&s, &BTreeSet::from(["SW1".to_owned()])).unwrap();
        assert!(on.part("Q1").unwrap().summary.starts_with("on"));
        let led = on.part("D1").unwrap().amps;
        assert!((0.015..0.022).contains(&led), "{led}");
        assert_eq!(on.worst().max(Level::Warn), Level::Warn, "{:?}", on.findings);
    }

    #[test]
    fn shorts_are_caught() {
        let mut s = Schematic::default();
        s.place("Button_6mm", [0, 0]).unwrap();
        label(&mut s, "SW1", "1", "5V");
        label(&mut s, "SW1", "3", "GND");
        let report = test(&s, &BTreeSet::from(["SW1".to_owned()])).unwrap();
        assert!(report.findings.iter().any(|f| f.text.contains("Short circuit")), "{:?}", report.findings);
        let mut t = Schematic::default();
        t.place("JST_PH_2", [0, 0]).unwrap();
        t.symbols[0].value = "3.7V".into();
        label(&mut t, "J1", "1", "BAT");
        label(&mut t, "J1", "2", "BAT");
        assert!(test(&t, &BTreeSet::new()).unwrap_err().contains("Short circuit"));
    }

    #[test]
    fn a_pico_on_usb_makes_3v3() {
        let mut s = Schematic::default();
        s.place("RPi_Pico", [0, 0]).unwrap();
        s.place("R_0805", [40, 0]).unwrap();
        s.place("LED_0805", [70, 0]).unwrap();
        s.symbols[1].value = "330".into();
        for (r, n, net) in [
            ("U1", "40", "5V"),
            ("U1", "38", "GND"),
            ("R1", "1", "PICO_3V3"),
            ("U1", "36", "PICO_3V3"),
            ("R1", "2", "A"),
            ("D1", "2", "A"),
            ("D1", "1", "GND"),
        ] {
            label(&mut s, r, n, net);
        }
        let report = test(&s, &BTreeSet::new()).unwrap();
        assert!((report.volts["PICO_3V3"] - 3.3).abs() < 1e-6);
        assert!(report.part("D1").unwrap().amps > 0.002);
        assert!(report.part("U1").unwrap().summary.starts_with("power model"));
        assert!(report.findings.iter().any(|f| f.reference == "U1" && f.text.contains("GPIO and firmware")));
    }

    #[test]
    fn the_bench_suggests_led_resistors() {
        let out = bench("LED_0805", "LED red", Bench { supply: 5., series_ohms: 0., ..Bench::default() }).unwrap();
        assert_eq!(out.result.level, Level::Bad);
        assert!(out.tips.iter().any(|t| t.contains("10 mA")), "{:?}", out.tips);
        let tip_ohms: f64 = out.tips[1]
            .split("use ")
            .nth(1)
            .and_then(parse_si)
            .unwrap();
        let ok = bench("LED_0805", "LED red", Bench { supply: 5., series_ohms: tip_ohms, ..Bench::default() }).unwrap();
        assert_eq!(ok.result.level, Level::Good, "{ok:?}");
        assert!((0.008..0.0105).contains(&ok.result.amps));
        // A 7805 on 12 V feeding 0.1 A: 0.7 W, fine.
        let reg = bench("TO-220", "7805", Bench { supply: 12., ..Bench::default() }).unwrap();
        assert!(reg.result.summary.contains("5.00 V"), "{reg:?}");
        assert_eq!(reg.result.level, Level::Good);
        // A resistor across 12 V.
        let r = bench("R_0805", "100", Bench { supply: 12., ..Bench::default() }).unwrap();
        assert_eq!(r.result.level, Level::Bad);
        assert!(r.tips[0].contains("1.2k"), "{:?}", r.tips);
        // Every part either tests or says why not.
        for info in library::PARTS {
            let value = library::part(info.id, "X1", [0.; 2], 0.).unwrap().value;
            let out = bench(info.id, &value, Bench::default());
            assert_eq!(out.is_err(), setup_for(info.id) == Setup::None, "{}: {out:?}", info.id);
        }
    }

    #[test]
    fn model_coverage_notes_explain_omitted_electrical_parts_without_mechanical_noise() {
        let mut s = Schematic::default();
        for (part, x) in [
            ("JST_PH_2", 0), ("TerminalBlock_2", 30), ("PinHeader_1x06", 60), ("MountingHole_M3", 90),
        ] {
            s.place(part, [x, 0]).unwrap();
        }
        let report = test(&s, &BTreeSet::new()).unwrap();
        assert!(!report.has_supply && report.parts.is_empty());
        for reference in ["J1", "J2"] {
            assert!(report.findings.iter().any(|f| f.reference == reference && f.text.contains("Supply model only")));
        }
        assert!(report.findings.iter().any(|f| f.reference == "J3" && f.text.contains("isn't simulated")));
        assert!(!report.findings.iter().any(|f| f.reference == "H1"));
        assert_eq!(report.worst(), Level::Note);
        s.symbols[0].value = "3.7V".into();
        label(&mut s, "J1", "1", "BAT");
        label(&mut s, "J1", "2", "GND");
        let report = test(&s, &BTreeSet::new()).unwrap();
        assert!(report.has_supply);
        assert!((report.volts["BAT"] - 3.7).abs() < 1e-6);
        assert!(report.part("J1").is_some());
        assert!(!report.findings.iter().any(|f| f.reference == "J1" && f.text.contains("Supply model only")));
    }

    #[test]
    fn film_developer_power_chain() {
        // Mains supply → fuse → buck to 5 V → ESP32 DevKitC, plus a DS18B20
        // on a 4.7k pull-up and a pump the test leaves out.
        let mut s = Schematic::default();
        for (part, x) in [
            ("LRS-200-12", 0),
            ("Fuse_Inline", 40),
            ("XL4015_Buck", 80),
            ("ESP32_DevKitC", 120),
            ("R_Axial", 160),
            ("DS18B20_Probe", 200),
            ("Pump_R385", 240),
        ] {
            s.place(part, [x, 0]).unwrap();
        }
        for (r, n, net) in [
            ("PS1", "7", "12V_RAW"),
            ("PS1", "4", "GND"),
            ("F1", "1", "12V_RAW"),
            ("F1", "2", "VFUSED"),
            ("U1", "1", "VFUSED"),
            ("U1", "2", "GND"),
            ("U1", "3", "5V_BUS"),
            ("U2", "19", "5V_BUS"),
            ("U2", "20", "GND"),
            ("U2", "1", "3V3_BUS"),
            ("R1", "1", "3V3_BUS"),
            ("R1", "2", "DQ"),
            ("U3", "3", "3V3_BUS"),
            ("U3", "2", "DQ"),
            ("U3", "1", "GND"),
        ] {
            label(&mut s, r, n, net);
        }
        let report = test(&s, &BTreeSet::new()).unwrap();
        assert!((report.volts["VFUSED"] - 12.).abs() < 1e-2, "{report:?}");
        assert!((report.volts["5V_BUS"] - 5.).abs() < 1e-6, "{report:?}");
        assert!((report.volts["3V3_BUS"] - 3.3).abs() < 1e-6, "{report:?}");
        assert_eq!(report.part("U2").unwrap().level, Level::Good, "{report:?}");
        assert!(report.findings.iter().any(|f| f.text.contains("M1") && f.text.contains("isn't simulated")));
        assert!(report.has_supply);
        assert!(report.findings.iter().any(|f| f.reference == "F1" && f.text.contains("tripping")));
        assert!(report.findings.iter().any(|f| f.reference == "U1" && f.text.contains("efficiency, ripple")));
        assert!(report.findings.iter().any(|f| f.reference == "U2" && f.text.contains("GPIO and firmware")));
        // A buck set to 5 V on the bench.
        let buck = bench("XL4015_Buck", "5V", Bench { supply: 12., load_amps: 1., ..Bench::default() }).unwrap();
        assert!(buck.findings.iter().all(|f| f.level != Level::Bad), "{:?}", buck.findings);
        let psu = bench("LRS-200-12", "12V", Bench { supply: 12., load_amps: 2., ..Bench::default() }).unwrap();
        assert!(psu.findings.iter().all(|f| f.level != Level::Bad), "{:?}", psu.findings);
    }

    fn servo_rig(servos: &[&str], supply: &str) -> Schematic {
        let mut s = Schematic::default();
        s.place("BarrelJack", [0, 0]).unwrap();
        s.symbols[0].value = supply.into();
        for (i, v) in servos.iter().enumerate() {
            s.place("Servo_MG90S", [60 + 40 * i as i32, 0]).unwrap();
            s.symbols[i + 1].value = (*v).into();
        }
        s
    }

    fn servo_line(s: &Schematic) -> Option<Finding> {
        servo_check(s)
    }

    #[test]
    fn servos_pass_running_but_fail_the_stall_peak() {
        let f = servo_line(&servo_rig(&["MG90S", "MG90S"], "1A")).unwrap();
        assert_eq!(f.level, Level::Warn);
        assert!(f.text.contains("OK at running (0.6 A of 1 A)"), "{}", f.text);
        assert!(f.text.contains("Stall peak 1.6 A is more than the 1 A supply"), "{}", f.text);
        assert!(f.text.contains("470 µF"));
    }

    #[test]
    fn servos_can_pass_both() {
        let f = servo_line(&servo_rig(&["SG90", "SG90"], "2A")).unwrap();
        assert_eq!(f.level, Level::Good);
        assert!(f.text.contains("OK at running (0.5 A of 2 A)"), "{}", f.text);
        assert!(f.text.contains("stall peak (1.3 A of 2 A)"), "{}", f.text);
    }

    #[test]
    fn no_servos_means_no_peak_line() {
        assert!(servo_line(&servo_rig(&[], "2A")).is_none());
        let report = test(&servo_rig(&[], "2A"), &BTreeSet::new()).unwrap();
        assert!(!report.findings.iter().any(|f| f.text.contains("tall peak")));
    }

    #[test]
    fn a_zero_rating_asks_for_the_max_current() {
        let mut s = servo_rig(&["MG996R"], "0A");
        let f = servo_line(&s).unwrap();
        assert!(f.text.contains("Set the supply's max current"), "{}", f.text);
        s.symbols.remove(0);
        assert!(servo_line(&s).unwrap().text.contains("Set the supply's max current"));
    }

    #[test]
    fn servo_models_and_amps_are_read() {
        assert_eq!(servo_amps("MG996R"), (0.9, 2.5));
        assert_eq!(servo_amps("sg90"), (0.25, 0.65));
        assert_eq!(parse_max_amps("5V 500mA"), Some(0.5));
        assert_eq!(parse_max_amps("12V"), None);
    }
}
