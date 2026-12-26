//! Schematic coordinates are integer diagram units, with Y pointing up.
mod connector;
pub use connector::check_connector_power_ground;
use cad_pcb::{library, Footprint, NetId, Netlist, PadKind, Pcb};
use std::collections::{BTreeMap, BTreeSet};

pub type Point = [i32; 2];
const LIMIT: i32 = 100_000;

pub mod pullup;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinKind {
    Passive,
    Output,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub number: String,
    pub name: &'static str,
    pub offset: Point,
    pub kind: PinKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub part: String,
    pub reference: String,
    pub value: String,
    pub at: Point,
    /// Quarter turns counter-clockwise, 0–3.
    pub rotation: u8,
    /// Flipped left-to-right (before turning).
    pub mirrored: bool,
    /// What the part is for in this project ("Fixer pump"), or empty.
    pub purpose: String,
    /// Kept in the schematic but left off the circuit board, so sending the
    /// schematic to the board doesn't put it back.
    pub off_board: bool,
    /// Unit price in thousandths of a Singapore dollar, if known.
    pub price_milli: Option<u32>,
}

/// A parts cost in thousandths of a Singapore dollar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cost {
    pub total_milli: u64,
    /// Parts on the board that have a price.
    pub priced: usize,
    /// Parts on the board with no price yet.
    pub unpriced: usize,
}

/// Read "0.25" or "1.5" as thousandths of a dollar; None if it isn't a
/// non-negative price (or has more than three decimals).
pub fn parse_price(text: &str) -> Option<u32> {
    let text = text.trim().trim_start_matches('$');
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    if frac.len() > 3
        || (whole.is_empty() && frac.is_empty())
        || !whole.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let whole: u32 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let frac: u32 = format!("{frac:0<3}").parse().ok()?;
    whole.checked_mul(1000)?.checked_add(frac)
}

/// "1.250" style text for a price in thousandths, trailing zeros trimmed to
/// at least cents ("1.25", "0.003").
pub fn format_price(milli: u64) -> String {
    let mut text = format!("{}.{:03}", milli / 1000, milli % 1000);
    if text.ends_with('0') {
        text.pop();
    }
    text
}

pub fn rail(part: &str) -> bool {
    matches!(part, "GND" | "VCC" | "3V3")
}

pub fn prefix(part: &str) -> &'static str {
    match part {
        "R_0805" | "R_0603" | "R_Axial" => "R",
        "C_0805" | "C_0603" => "C",
        "LED_0805" | "LED_0603" | "LED_5mm" | "D_SOD-123" | "D_SMA" => "D",
        "SOT-23" | "2N7002" => "Q",
        "Button_6mm" => "SW",
        "Servo_MG90S" | "Motor_JGA25-370" | "Pump_R385" => "M",
        "Heater_12V" => "HT",
        "Fuse_Inline" => "F",
        "LRS-200-12" => "PS",
        "MountingHole_M3" => "H",
        "PinHeader_1x04" | "PinHeader_1x06" | "USB_C_Power" | "BarrelJack" | "JST_PH_2"
        | "TerminalBlock_2" => "J",
        "GND" | "VCC" | "3V3" => "PWR",
        _ => "U",
    }
}

impl Symbol {
    /// A new symbol, upright and unflipped.
    pub fn new(part: &str, reference: &str, value: &str, at: Point) -> Self {
        Self {
            part: part.into(),
            reference: reference.into(),
            value: value.into(),
            at,
            rotation: 0,
            mirrored: false,
            purpose: String::new(),
            off_board: false,
            price_milli: None,
        }
    }

    /// Where a point of the symbol's own drawing (pins left and right, pin 1
    /// top left) ends up: flipped left-to-right first, then turned.
    pub fn orient(&self, [x, y]: Point) -> Point {
        let mut p = [if self.mirrored { -x } else { x }, y];
        for _ in 0..self.rotation % 4 {
            p = [-p[1], p[0]];
        }
        p
    }

    /// Pins with their offsets turned and flipped the way the symbol sits.
    pub fn pins(&self) -> Vec<Pin> {
        self.local_pins()
            .into_iter()
            .map(|pin| Pin {
                offset: self.orient(pin.offset),
                ..pin
            })
            .collect()
    }

    /// The symbol's drawing before it's turned: its body and pin ends.
    pub fn local_box(&self) -> (Point, Point) {
        if rail(&self.part) {
            return ([-1, 0], [1, 2]);
        }
        let half = self
            .local_pins()
            .iter()
            .map(|p| p.offset[1].abs())
            .max()
            .unwrap_or(0)
            + 1;
        ([-4, -half], [4, half])
    }

    /// The area the symbol covers on the sheet.
    pub fn extent(&self) -> (Point, Point) {
        let (lo, hi) = self.local_box();
        let (a, b) = (self.orient(lo), self.orient(hi));
        (
            [self.at[0] + a[0].min(b[0]), self.at[1] + a[1].min(b[1])],
            [self.at[0] + a[0].max(b[0]), self.at[1] + a[1].max(b[1])],
        )
    }

    /// Pins as drawn upright, before the symbol is turned or flipped.
    pub fn local_pins(&self) -> Vec<Pin> {
        if rail(&self.part) {
            return vec![Pin {
                number: String::new(),
                name: "",
                offset: [0, 0],
                kind: PinKind::Passive,
            }];
        }
        let Some(footprint) = library::part(&self.part, "", [0.; 2], 0.) else {
            return Vec::new();
        };
        let mut seen = BTreeSet::new();
        let pads: Vec<_> = footprint
            .pads
            .into_iter()
            .filter(|p| p.kind != PadKind::Hole && seen.insert(p.number.clone()))
            .collect();
        let half = pads.len().div_ceil(2);
        pads.into_iter()
            .enumerate()
            .map(|(i, pad)| {
                let left = i < half;
                let row = (i % half) as i32;
                let (name, kind) = match (self.part.as_str(), pad.number.as_str()) {
                    ("USB_C_Power", "A9" | "B9") | ("BarrelJack", "1") => ("VBUS", PinKind::Output),
                    ("USB_C_Power", "A12" | "B12") | ("BarrelJack", "2") => {
                        ("GND", PinKind::Passive)
                    }
                    ("USB_C_Power", "A5") => ("CC1", PinKind::Passive),
                    ("USB_C_Power", "B5") => ("CC2", PinKind::Passive),
                    ("USB_C_Power", "S1") => ("Shield", PinKind::Passive),
                    ("LED_0805" | "LED_0603" | "LED_5mm" | "D_SOD-123" | "D_SMA", "1") => {
                        ("K", PinKind::Passive)
                    }
                    ("LED_0805" | "LED_0603" | "LED_5mm" | "D_SOD-123" | "D_SMA", "2") => {
                        ("A", PinKind::Passive)
                    }
                    ("2N7002", "1") => ("G", PinKind::Passive),
                    ("2N7002", "2") => ("S", PinKind::Passive),
                    ("2N7002", "3") => ("D", PinKind::Passive),
                    ("AMS1117", "1") | ("TO-220", "2") => ("GND", PinKind::Passive),
                    ("AMS1117", "2") | ("TO-220", "3") => ("OUT", PinKind::Output),
                    ("AMS1117", "3") | ("TO-220", "1") => ("IN", PinKind::Passive),
                    ("JST_PH_2" | "TerminalBlock_2", "1") => ("+", PinKind::Passive),
                    ("JST_PH_2" | "TerminalBlock_2", "2") => ("−", PinKind::Passive),
                    ("RPi_Pico", "36") => ("3V3", PinKind::Output),
                    ("RPi_Pico", "39") => ("VSYS", PinKind::Passive),
                    ("RPi_Pico", "40") => ("VBUS", PinKind::Passive),
                    ("RPi_Pico", "3" | "8" | "13" | "18" | "23" | "28" | "33" | "38") => {
                        ("GND", PinKind::Passive)
                    }
                    ("XIAO_ESP32C3", "14") => ("5V", PinKind::Passive),
                    ("XIAO_ESP32C3", "13") => ("GND", PinKind::Passive),
                    ("XIAO_ESP32C3", "12") => ("3V3", PinKind::Output),
                    (part, number) => (
                        library::pin_name(part, number).unwrap_or(""),
                        if library::drives(part, number) {
                            PinKind::Output
                        } else {
                            PinKind::Passive
                        },
                    ),
                };
                Pin {
                    number: pad.number,
                    name,
                    offset: [if left { -4 } else { 4 }, half as i32 - 1 - 2 * row],
                    kind,
                }
            })
            .collect()
    }

    pub fn pin_at(&self, pin: &Pin) -> Point {
        [self.at[0] + pin.offset[0], self.at[1] + pin.offset[1]]
    }

    fn footprint(&self) -> Option<Footprint> {
        if self.off_board {
            return None;
        }
        let mut part = library::part(&self.part, &self.reference, [0.; 2], 0.)?;
        part.value.clone_from(&self.value);
        part.purpose.clone_from(&self.purpose);
        Some(part)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Schematic {
    pub symbols: Vec<Symbol>,
    pub wires: Vec<[Point; 2]>,
    pub junctions: BTreeSet<Point>,
    pub labels: BTreeMap<Point, String>,
    /// Colours picked for whole nets. Each is pinned to a point on one of the
    /// net's wires, so it follows the net when other wires join or rename it.
    pub colours: BTreeMap<Point, WireColour>,
    /// Colour every net without a picked colour by what it carries.
    pub auto_colour: bool,
}

/// Total orthogonal wire path length in schematic grid units.
pub fn wire_length(schematic: &Schematic) -> u64 {
    schematic
        .wires
        .iter()
        .map(|[a, b]| (i64::from(a[0]) - i64::from(b[0])).unsigned_abs() + (i64::from(a[1]) - i64::from(b[1])).unsigned_abs())
        .sum()
}

/// Minimum pin-to-pin jumper count for the schematic nets (a spanning tree per net).
pub fn jumper_connections(netlist: &Netlist) -> usize {
    netlist.nets.iter().map(|(_, pins)| pins.len().saturating_sub(1)).sum()
}

#[cfg(test)]
mod wire_estimate_tests {
    use super::*;

    #[test]
    fn empty_schematic_has_no_wire_estimates() {
        let schematic = Schematic::default();
        assert_eq!(wire_length(&schematic), 0);
        assert_eq!(jumper_connections(&schematic.netlist()), 0);
    }

    #[test]
    fn jumper_connections_count_spanning_tree_edges() {
        let netlist = Netlist { nets: vec![
            ("two".into(), vec![("A".into(), "1".into()), ("B".into(), "1".into())]),
            ("three".into(), vec![("A".into(), "2".into()), ("B".into(), "2".into()), ("C".into(), "1".into())]),
        ] };
        assert_eq!(jumper_connections(&netlist), 3);
        assert_eq!(jumper_connections(&Netlist { nets: vec![("two".into(), vec![("A".into(), "1".into()), ("B".into(), "1".into())])] }), 1);
        assert_eq!(jumper_connections(&Netlist { nets: vec![("three".into(), vec![("A".into(), "1".into()), ("B".into(), "1".into()), ("C".into(), "1".into())])] }), 2);
    }

    #[test]
    fn wire_length_sums_l_shaped_segments() {
        let schematic = Schematic { wires: vec![[[0, 0], [3, 0]], [[3, 0], [3, 4]]], ..Default::default() };
        assert_eq!(wire_length(&schematic), 7);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WiringRow {
    pub net: String,
    pub part: String,
    pub pin: String,
    pub pin_name: &'static str,
    pub used_for: String,
}

/// Format rows for a spreadsheet, keeping each field on one line.
pub fn wiring_table_tsv(rows: &[WiringRow]) -> String {
    let mut text = String::from("Net\tPart\tPin\tPin name\tUsed for\n");
    for row in rows {
        let fields = [&row.net, &row.part, &row.pin, row.pin_name, &row.used_for];
        for (i, field) in fields.into_iter().enumerate() {
            if i > 0 {
                text.push('\t');
            }
            text.push_str(&field.replace(['\t', '\r', '\n'], " "));
        }
        text.push('\n');
    }
    text
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    UnconnectedPin,
    SinglePinNet,
    ShortedOutputs,
    ConflictingNetNames,
    ConnectorPowerGround,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub rule: Rule,
    pub at: Point,
    pub detail: String,
}

#[derive(Clone)]
struct Terminal<'a> {
    symbol: &'a Symbol,
    pin: Pin,
    at: Point,
}

#[derive(Default)]
struct Group<'a> {
    names: BTreeSet<&'a str>,
    pins: Vec<Terminal<'a>>,
    wired: bool,
}

/// The result of joining every wire, pin, label and junction into nets.
struct Connected<'a> {
    points: BTreeMap<Point, usize>,
    sets: route::Components,
    /// Keyed by each net's root point id.
    groups: BTreeMap<usize, Group<'a>>,
}

impl Connected<'_> {
    /// The net a point belongs to, if anything is drawn there.
    fn net_of(&mut self, p: Point) -> Option<usize> {
        let id = *self.points.get(&p)?;
        Some(self.sets.root(id))
    }
}

impl Group<'_> {
    /// A real netlist entry, as opposed to an isolated unwired pin.
    fn is_net(&self) -> bool {
        self.wired || !self.names.is_empty() || self.pins.len() > 1
    }

    /// The net's name, if it has a label or a pin to name it after.
    fn try_name(&self) -> Option<String> {
        (!self.names.is_empty() || !self.pins.is_empty()).then(|| self.name())
    }

    fn name(&self) -> String {
        self.names.first().map_or_else(
            || {
                let pin = &self.pins[0];
                format!("N${}.{}", pin.symbol.reference, pin.pin.number)
            },
            |name| (*name).to_owned(),
        )
    }
}

impl Schematic {
    pub fn place(&mut self, part: &str, at: Point) -> Result<String, String> {
        let prefix = prefix(part);
        let name = (1..)
            .map(|i| format!("{prefix}{i}"))
            .find(|name| self.symbols.iter().all(|part| part.reference != *name))
            .unwrap();
        let value = if rail(part) {
            part.to_owned()
        } else {
            library::part(part, &name, [0.; 2], 0.)
                .ok_or_else(|| format!("Unknown schematic part {part}"))?
                .value
        };
        check_point(at)?;
        self.symbols.push(Symbol::new(part, &name, &value, at));
        Ok(name)
    }

    /// Adds an orthogonal wire, with the horizontal segment first.
    pub fn wire(&mut self, a: Point, b: Point) {
        let elbow = [b[0], a[1]];
        for (start, end) in [(a, elbow), (elbow, b)] {
            if start != end
                && !self.wires.contains(&[start, end])
                && !self.wires.contains(&[end, start])
            {
                self.wires.push([start, end]);
            }
        }
    }

    fn groups(&self) -> Vec<Group<'_>> {
        self.connect()
            .groups
            .into_values()
            .filter(|g| !g.pins.is_empty())
            .collect()
    }

    /// Every connected piece of the drawing, pins or not.
    fn connect(&self) -> Connected<'_> {
        let mut terminals = Vec::new();
        for symbol in &self.symbols {
            if !rail(&symbol.part) {
                for pin in symbol.pins() {
                    let at = symbol.pin_at(&pin);
                    terminals.push(Terminal { symbol, pin, at });
                }
            }
        }
        let power: Vec<_> = self
            .symbols
            .iter()
            .filter(|s| rail(&s.part))
            .map(|s| (s.at, s.part.as_str()))
            .collect();
        // Keep both a user label and a power label if they share a point.
        let named: Vec<_> = self
            .labels
            .iter()
            .filter(|(_, name)| !name.is_empty())
            .map(|(&at, name)| (at, name.as_str()))
            .chain(power)
            .collect();
        let points: BTreeMap<_, _> = self
            .wires
            .iter()
            .flatten()
            .copied()
            .chain(self.junctions.iter().copied())
            .chain(named.iter().map(|&(p, _)| p))
            .chain(terminals.iter().map(|t| t.at))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .enumerate()
            .map(|(i, p)| (p, i))
            .collect();
        let mut sets = route::Components::new(points.len());
        let mut wired = BTreeSet::new();
        for &[a, b] in &self.wires {
            for (&p, &id) in &points {
                if on_segment(p, a, b) {
                    sets.join(points[&a], id);
                    wired.insert(id);
                }
            }
        }
        let mut first_by_name = BTreeMap::new();
        for &(p, name) in &named {
            let id = points[&p];
            if let Some(first) = first_by_name.insert(name, id) {
                sets.join(first, id);
            }
        }
        let mut groups = BTreeMap::<usize, Group<'_>>::new();
        for (p, name) in named {
            groups
                .entry(sets.root(points[&p]))
                .or_default()
                .names
                .insert(name);
        }
        for id in wired {
            groups.entry(sets.root(id)).or_default().wired = true;
        }
        for terminal in terminals {
            groups
                .entry(sets.root(points[&terminal.at]))
                .or_default()
                .pins
                .push(terminal);
        }
        Connected {
            points,
            sets,
            groups,
        }
    }

    /// The netlist for the board: pins of parts left off the board are dropped.
    fn board_netlist(&self) -> Netlist {
        let off: BTreeSet<_> = self
            .symbols
            .iter()
            .filter(|s| s.off_board)
            .map(|s| s.reference.as_str())
            .collect();
        let mut netlist = self.netlist();
        if !off.is_empty() {
            for (_, pins) in &mut netlist.nets {
                pins.retain(|(reference, _)| !off.contains(reference.as_str()));
            }
        }
        netlist
    }

    /// Leave a part off the board, or put it back. False if there's no such part.
    pub fn set_off_board(&mut self, reference: &str, off: bool) -> bool {
        match self
            .symbols
            .iter_mut()
            .find(|s| s.reference == reference && !rail(&s.part))
        {
            Some(symbol) => {
                symbol.off_board = off;
                true
            }
            None => false,
        }
    }

    /// What the parts cost for `boards` boards, skipping parts left off the
    /// board. Parts without a price are counted in `unpriced`, not charged.
    pub fn cost(&self, boards: u32) -> Cost {
        let mut cost = Cost::default();
        for s in self.symbols.iter().filter(|s| !rail(&s.part) && !s.off_board) {
            match s.price_milli {
                Some(p) => {
                    cost.total_milli += u64::from(p) * u64::from(boards);
                    cost.priced += 1;
                }
                None => cost.unpriced += 1,
            }
        }
        cost
    }

    /// The parts kept in the schematic but left off the board.
    pub fn off_board(&self) -> impl Iterator<Item = &Symbol> {
        self.symbols.iter().filter(|s| s.off_board)
    }

    fn netlist_groups(&self) -> impl Iterator<Item = Group<'_>> {
        self.groups()
            .into_iter()
            .filter(Group::is_net)
    }

    pub fn netlist(&self) -> Netlist {
        let mut nets: Vec<_> = self
            .netlist_groups()
            .map(|g| {
                (
                    g.name(),
                    g.pins
                        .into_iter()
                        .map(|t| (t.symbol.reference.clone(), t.pin.number))
                        .collect(),
                )
            })
            .collect();
        nets.sort();
        Netlist { nets }
    }

    /// One row per connected pin, sorted by net name.
    pub fn wiring_table(&self) -> Vec<WiringRow> {
        let mut rows = Vec::new();
        for group in self.netlist_groups() {
            let net = group.name();
            for Terminal { symbol, pin, .. } in group.pins {
                rows.push(WiringRow {
                    net: net.clone(),
                    part: if symbol.off_board {
                        format!("{} (off board)", symbol.reference)
                    } else {
                        symbol.reference.clone()
                    },
                    pin: pin.number,
                    pin_name: pin.name,
                    used_for: symbol.purpose.clone(),
                });
            }
        }
        rows.sort_by(|a, b| a.net.cmp(&b.net));
        rows
    }

    pub fn erc(&self) -> Vec<Issue> {
        let mut issues = Vec::new();
        let groups = self.groups();
        for group in &groups {
            let first = &group.pins[0];
            let mut add = |rule, detail| {
                issues.push(Issue {
                    rule,
                    at: first.at,
                    detail,
                })
            };
            if group.pins.len() == 1 {
                if !group.wired && group.names.is_empty() {
                    add(
                        Rule::UnconnectedPin,
                        format!(
                            "{} pin {} is unconnected",
                            first.symbol.reference, first.pin.number
                        ),
                    );
                } else {
                    add(
                        Rule::SinglePinNet,
                        format!(
                            "{} connects only {} pin {}",
                            group.name(),
                            first.symbol.reference,
                            first.pin.number
                        ),
                    );
                }
            }
            let outputs: BTreeSet<_> = group
                .pins
                .iter()
                .filter(|t| t.pin.kind == PinKind::Output)
                .map(|t| t.symbol.reference.as_str())
                .collect();
            if outputs.len() > 1 {
                add(
                    Rule::ShortedOutputs,
                    format!(
                        "Outputs {} share {}",
                        outputs.into_iter().collect::<Vec<_>>().join(", "),
                        group.name()
                    ),
                );
            }
            if group.names.len() > 1 {
                add(
                    Rule::ConflictingNetNames,
                    format!(
                        "Conflicting net names: {}",
                        group.names.iter().copied().collect::<Vec<_>>().join(", ")
                    ),
                );
            }
        }
        // The connection solver joins equal explicit labels, but a user
        // label can also equal an *unlabeled* group's generated name. Those
        // are separate schematic groups. The PCB and circuit solver both
        // use names as identities, so refuse to silently merge them.
        let mut effective = BTreeMap::new();
        for group in groups.iter().filter(|group| group.is_net()) {
            let name = group.name();
            if let Some(previous) = effective.insert(name.clone(), group) {
                // Locate the labeled group so the user knows where to rename
                // it, rather than pointing at a generated/uneditable name.
                let target = if group.names.is_empty() { previous } else { group };
                issues.push(Issue {
                    rule: Rule::ConflictingNetNames,
                    at: target.pins[0].at,
                    detail: format!("Separate connections share net name {name}; rename the matching label."),
                });
            }
        }
        issues
    }

    /// Adds/updates library parts and applies the current netlist. Existing copper
    /// on nets whose pin assignments changed is cleared and reported to the caller.
    pub fn update_board(&self, pcb: &mut Pcb) -> Result<BoardUpdate, String> {
        self.update_board_from(pcb, None)
    }

    /// Synchronize the previous schematic's managed parts, preserving unrelated
    /// board-only footprints and their nets.
    pub fn update_board_from(
        &self,
        pcb: &mut Pcb,
        previous: Option<&Self>,
    ) -> Result<BoardUpdate, String> {
        if self
            .erc()
            .iter()
            .any(|i| matches!(i.rule, Rule::ShortedOutputs | Rule::ConflictingNetNames))
        {
            return Err(
                "Resolve shorted outputs and conflicting net labels before updating the board."
                    .into(),
            );
        }
        let mut next = pcb.clone();
        if next.outline.is_empty() {
            next.outline = Pcb::rectangle(70., 55.).outline;
        }
        let mut grown = None;
        // Parts left off the board are taken off it, like deleted ones.
        let current: BTreeSet<_> = self
            .symbols
            .iter()
            .filter(|s| !rail(&s.part) && !s.off_board)
            .map(|s| s.reference.as_str())
            .collect();
        let managed: BTreeSet<_> = previous
            .into_iter()
            .flat_map(|d| &d.symbols)
            .filter(|s| !rail(&s.part))
            .map(|s| s.reference.as_str())
            .collect();
        let mut changed = BTreeSet::new();
        next.footprints.retain(|part| {
            let keep = current.contains(part.reference.as_str())
                || !managed.contains(part.reference.as_str());
            if !keep {
                changed.extend(part.pads.iter().map(|p| p.net));
            }
            keep
        });
        let mut new_parts = Vec::new();
        for symbol in &self.symbols {
            let Some(mut part) = symbol.footprint() else {
                continue;
            };
            if let Some(existing) = next
                .footprints
                .iter_mut()
                .find(|f| f.reference == part.reference)
            {
                if existing.lib_id != part.lib_id {
                    if !managed.contains(part.reference.as_str()) {
                        return Err(format!(
                            "{} already has a different PCB footprint",
                            part.reference
                        ));
                    }
                    changed.extend(existing.pads.iter().map(|p| p.net));
                    part.at = existing.at;
                    part.rotation_deg = existing.rotation_deg;
                    part.side = existing.side;
                    *existing = part;
                } else {
                    existing.value = part.value;
                    existing.purpose = part.purpose;
                }
            } else {
                new_parts.push(part);
            }
        }
        // Big parts first, so the small ones fill the gaps around them.
        new_parts.sort_by(|a, b| area(b).total_cmp(&area(a)));
        for mut part in new_parts {
            loop {
                let (min, max) = next.bounds().ok_or("Give the board an outline first.")?;
                match place_footprint(&next, &mut part, min, max) {
                    Ok(()) => break,
                    // A plain rectangle board grows to fit; a shaped one is the
                    // user's design, so it's left alone.
                    Err(error) => {
                        let (lo, hi) = plain_rectangle(&next).ok_or(error.clone())?;
                        let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
                        if w.max(h) > 2_000. {
                            return Err(error);
                        }
                        let (plo, phi) = part.bounds().unwrap_or(([0.; 2], [0.; 2]));
                        let need = [phi[0] - plo[0] + 4., phi[1] - plo[1] + 4.];
                        // Grow the side that needs it most, keeping the corner.
                        let size = [
                            (w * 1.25).max(need[0]).max(w + 10.).round(),
                            (h * 1.25).max(need[1]).max(h + 10.).round(),
                        ];
                        set_rectangle(&mut next, lo, [lo[0] + size[0], lo[1] + size[1]]);
                        grown = Some(size);
                    }
                }
            }
            next.footprints.push(part);
        }
        let netlist = self.board_netlist();
        let missing = next.apply_netlist(&netlist);
        if !missing.is_empty() {
            return Err(format!("Missing PCB pads: {missing:?}"));
        }
        // apply_netlist currently visits only the first physical pad per pin.
        let connections: BTreeMap<_, _> = netlist
            .nets
            .iter()
            .flat_map(|(name, pins)| {
                let net = next
                    .nets
                    .iter()
                    .position(|net| net.name == *name)
                    .map_or(NetId(0), NetId);
                pins.iter()
                    .map(move |(reference, number)| ((reference.as_str(), number.as_str()), net))
            })
            .collect();
        for part in &mut next.footprints {
            let original = pcb.footprint(&part.reference);
            for (i, pad) in part.pads.iter_mut().enumerate() {
                let old = original
                    .and_then(|f| f.pads.get(i))
                    .map_or(NetId(0), |p| p.net);
                if !current.contains(part.reference.as_str()) {
                    pad.net = old;
                    continue;
                }
                pad.net = connections
                    .get(&(part.reference.as_str(), pad.number.as_str()))
                    .copied()
                    .unwrap_or_default();
                if old != pad.net {
                    changed.insert(old);
                    changed.insert(pad.net);
                }
            }
        }
        changed.remove(&NetId(0));
        // The first time parts go onto a board, lay them out neatly rather
        // than wherever they first fit.
        if pcb.footprints.is_empty() && !next.footprints.is_empty() {
            grown = layout::tidy_board(&mut next, Spacing::Spread)?.grown.or(grown);
        }
        let original = next.tracks.len() + next.vias.len();
        next.tracks.retain(|track| !changed.contains(&track.net));
        next.vias.retain(|via| !changed.contains(&via.net));
        let removed = original - next.tracks.len() - next.vias.len();
        *pcb = next;
        Ok(BoardUpdate { removed, grown })
    }

    /// Used when a board undo may have restored pre-synchronization copper.
    pub fn matches_board(&self, pcb: &Pcb) -> bool {
        let netlist = self.board_netlist();
        // A legacy PCB may already contain the merged net. Equal pad name
        // strings don't prove that distinct schematic groups were preserved.
        let mut names = BTreeSet::new();
        if !netlist.nets.iter().all(|(name, _)| names.insert(name)) {
            return false;
        }
        let expected: BTreeMap<_, _> = netlist
            .nets
            .iter()
            .flat_map(|(name, pins)| {
                pins.iter().map(move |(reference, number)| {
                    ((reference.as_str(), number.as_str()), name.as_str())
                })
            })
            .collect();
        self.symbols
            .iter()
            .filter_map(Symbol::footprint)
            .all(|part| {
                pcb.footprint(&part.reference).is_some_and(|existing| {
                    existing.lib_id == part.lib_id
                        && existing.value == part.value
                        && existing.purpose == part.purpose
                        && part.pads.iter().all(|p| {
                            let name = expected
                                .get(&(part.reference.as_str(), p.number.as_str()))
                                .copied()
                                .unwrap_or("");
                            existing.pads.iter().any(|pad| pad.number == p.number)
                                && existing
                                    .pads
                                    .iter()
                                    .filter(|pad| pad.number == p.number)
                                    .all(|p| pcb.net_name(p.net) == name)
                        })
                })
            })
    }
}

/// What sending the schematic to the board changed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoardUpdate {
    /// Tracks and vias cleared because their nets changed.
    pub removed: usize,
    /// The board's new width and height, if it grew to fit the parts.
    pub grown: Option<[f64; 2]>,
}

fn area(part: &Footprint) -> f64 {
    part.bounds()
        .map_or(0., |(lo, hi)| (hi[0] - lo[0]) * (hi[1] - lo[1]))
}

/// The corners of a board that's a plain upright rectangle.
fn plain_rectangle(pcb: &Pcb) -> Option<([f64; 2], [f64; 2])> {
    use cad_pcb::Edge;
    let (lo, hi) = pcb.bounds()?;
    let corner = |p: [f64; 2]| {
        (p[0] == lo[0] || p[0] == hi[0]) && (p[1] == lo[1] || p[1] == hi[1])
    };
    (pcb.outline.len() == 4
        && pcb.outline.iter().all(|edge| match edge {
            Edge::Line { a, b } => corner(*a) && corner(*b) && (a[0] == b[0] || a[1] == b[1]),
            _ => false,
        }))
    .then_some((lo, hi))
}

fn set_rectangle(pcb: &mut Pcb, lo: [f64; 2], hi: [f64; 2]) {
    let corners = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]];
    pcb.outline = (0..4)
        .map(|i| cad_pcb::Edge::Line {
            a: corners[i],
            b: corners[(i + 1) % 4],
        })
        .collect();
}

fn place_footprint(
    board: &Pcb,
    part: &mut Footprint,
    min: [f64; 2],
    max: [f64; 2],
) -> Result<(), String> {
    let (lo, hi) = part.bounds().ok_or("A part has no placement bounds.")?;
    let occupied: Vec<_> = board
        .footprints
        .iter()
        .filter_map(Footprint::bounds)
        .collect();
    let size = [hi[0] - lo[0], hi[1] - lo[1]];
    let shapes = board.outline_loops();
    let fits = |a: [f64; 2], b: [f64; 2]| {
        let corners = [a, [a[0], b[1]], b, [b[0], a[1]]];
        corners
            .into_iter()
            .all(|point| route::inside_outline(&shapes, point))
            && occupied
                .iter()
                .all(|&(left, right)| (0..2).any(|i| b[i] + 1. <= left[i] || right[i] + 1. <= a[i]))
    };
    for y in 1..=((max[1] - min[1] - size[1] - 1.).max(0.) as u32).min(1_000) {
        for x in 1..=((max[0] - min[0] - size[0] - 1.).max(0.) as u32).min(1_000) {
            let a = [min[0] + f64::from(x), min[1] + f64::from(y)];
            let b = [a[0] + size[0], a[1] + size[1]];
            if fits(a, b) {
                part.at = [a[0] - lo[0], a[1] - lo[1]];
                return Ok(());
            }
        }
    }
    Err(format!(
        "No room for {}. Resize the board or move its existing parts.",
        part.reference
    ))
}

fn on_segment(p: Point, a: Point, b: Point) -> bool {
    (0..2).all(|i| (a[i].min(b[i])..=a[i].max(b[i])).contains(&p[i]))
        && (a[0] == b[0] || a[1] == b[1])
}

fn check_point(p: Point) -> Result<(), String> {
    p.into_iter()
        .all(|x| (-LIMIT..=LIMIT).contains(&x))
        .then_some(())
        .ok_or_else(|| "Coordinate is outside the diagram".into())
}

pub mod bands;
mod edit;
mod format;
mod layout;
pub mod led;
pub mod sim;
mod wires;
mod wiring;
pub use edit::{search, BomLine, PartMatch};
pub use layout::{tidy_board, Spacing, Tidied};
pub use wires::{elbow, Crossing, Paint, WireColour};
pub use format::{decode, decode_with_notice, encode, netlist_csv};

// cad-pcb's module list belongs to the PCB branch. Keep this registration
// here until route and fab are registered in that crate during integration.
#[path = "../../cad-pcb/src/fab.rs"]
pub mod fab;
#[path = "../../cad-pcb/src/route.rs"]
pub mod route;

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(s: &Schematic, reference: &str, number: &str) -> Point {
        let symbol = s.symbols.iter().find(|s| s.reference == reference).unwrap();
        symbol.pin_at(
            &symbol
                .pins()
                .into_iter()
                .find(|p| p.number == number)
                .unwrap(),
        )
    }

    #[test]
    fn usb_resistor_led_netlist_matches_pcb_pads() {
        let mut s = Schematic::default();
        s.place("USB_C_Power", [0, 0]).unwrap();
        s.place("R_0805", [24, 0]).unwrap();
        s.place("LED_0805", [48, 8]).unwrap();
        for (reference, number, net) in [
            ("J1", "A9", "VCC"),
            ("J1", "B9", "VCC"),
            ("R1", "1", "VCC"),
            ("J1", "A12", "GND"),
            ("J1", "B12", "GND"),
            ("J1", "S1", "GND"),
            ("D1", "1", "GND"),
        ] {
            s.labels.insert(pin(&s, reference, number), net.into());
        }
        s.wire(pin(&s, "R1", "2"), pin(&s, "D1", "2"));
        s.symbols[1].value = "330 Ω, 5%".into();
        let expected = [
            (
                "GND",
                vec![("J1", "A12"), ("J1", "B12"), ("J1", "S1"), ("D1", "1")],
            ),
            ("N$R1.2", vec![("R1", "2"), ("D1", "2")]),
            ("VCC", vec![("J1", "A9"), ("J1", "B9"), ("R1", "1")]),
        ];
        let expected = Netlist {
            nets: expected
                .into_iter()
                .map(|(name, pins)| {
                    (
                        name.into(),
                        pins.into_iter()
                            .map(|(r, n)| (r.into(), n.into()))
                            .collect(),
                    )
                })
                .collect(),
        };
        assert_eq!(s.netlist(), expected);
        assert_eq!(netlist_csv(&s.netlist()), concat!(
            "net,part,pin\n",
            "GND,D1,1\nGND,J1,A12\nGND,J1,B12\nGND,J1,S1\n",
            "N$R1.2,D1,2\nN$R1.2,R1,2\n",
            "VCC,J1,A9\nVCC,J1,B9\nVCC,R1,1\n",
        ));
        assert_eq!(decode(&encode(&s)).unwrap(), s);
        let mut pcb = Pcb::default();
        assert_eq!(s.update_board(&mut pcb).map(|u| u.removed), Ok(0));
        assert!(pcb.apply_netlist(&s.netlist()).is_empty());
        s.update_board(&mut pcb).unwrap();
        assert_eq!(
            pcb.footprints[0]
                .pads
                .iter()
                .filter(|p| p.number == "S1" && pcb.net_name(p.net) == "GND")
                .count(),
            2
        );
    }

    #[test]
    fn distinct_schematic_groups_with_the_same_effective_name_cannot_short_at_sync() {
        let mut s = Schematic::default();
        s.place("BarrelJack", [0, 0]).unwrap();
        s.symbols[0].value = "12V".into();
        for (at, value) in [([30, 0], "1k"), ([60, 0], "3k"), ([90, 0], "3k"), ([120, 0], "1k")] {
            s.place("R_0805", at).unwrap();
            s.symbols.last_mut().unwrap().value = value.into();
        }
        // Two separate voltage-divider midpoints, one unnamed and one
        // explicitly labeled at both pins. They should be 9 V and 3 V.
        s.wire(pin(&s, "R1", "2"), pin(&s, "R2", "1"));
        for (reference, number, name) in [
            ("J1", "1", "VCC"), ("J1", "2", "GND"),
            ("R1", "1", "VCC"), ("R2", "2", "GND"),
            ("R3", "1", "VCC"), ("R4", "2", "GND"),
            ("R3", "2", "SECOND"), ("R4", "1", "SECOND"),
        ] {
            s.labels.insert(pin(&s, reference, number), name.into());
        }
        let named = s.netlist();
        let auto = named.nets.iter().find(|(name, _)| name.starts_with("N$")).unwrap().0.clone();
        assert_eq!(auto, "N$R1.2");
        assert!(!s.erc().iter().any(|i| i.rule == Rule::ConflictingNetNames));
        let safe_report = sim::test(&s, &BTreeSet::new()).unwrap();
        assert!((safe_report.volts[&auto] - 9.).abs() < 1e-3);
        assert!((safe_report.volts["SECOND"] - 3.).abs() < 1e-3);
        let prior = s.clone();
        let mut board = Pcb::rectangle(70., 55.);
        s.update_board(&mut board).unwrap();
        let net_at = |pcb: &Pcb, reference: &str, number: &str| {
            pcb.footprint(reference).unwrap().pads.iter().find(|pad| pad.number == number).unwrap().net
        };
        let a = net_at(&board, "R1", "2");
        let b = net_at(&board, "R3", "2");
        assert_ne!(a, b);
        board.tracks.push(cad_pcb::Track { side: cad_pcb::Side::Top, start: [10., 10.], end: [15., 10.], width: 0.25, net: a });
        board.vias.push(cad_pcb::Via { at: [15., 10.], diameter: 0.6, drill: 0.3, net: a });
        let before = board.clone();

        // Explicitly labeling the other branch with the first branch's
        // generated name does not connect them in the schematic.
        for name in s.labels.values_mut() {
            if name == "SECOND" { *name = auto.clone(); }
        }
        let groups = s.netlist();
        let collisions: Vec<_> = groups.nets.iter().filter(|(name, _)| name == &auto).collect();
        assert_eq!(collisions.len(), 2);
        assert_ne!(collisions[0].1, collisions[1].1);
        let merged = s.update_board_from(&mut board, Some(&prior));
        let simulation = sim::test(&s, &BTreeSet::new());
        if merged.is_ok() {
            println!("Bad sync maps separate divider midpoints to {:?} and {:?}",
                net_at(&board, "R1", "2"), net_at(&board, "R3", "2"));
        }
        if let Ok(report) = &simulation {
            println!("Bad simulation combines expected 9 V and 3 V into {:.3} V", report.volts[&auto]);
        }
        assert!(merged.is_err(), "must refuse ambiguous net names rather than assigning both to one PCB net");
        assert_eq!(board, before);
        assert!(simulation.unwrap_err().contains("net name"));
        let issue = s.erc().into_iter().find(|i| i.rule == Rule::ConflictingNetNames).expect("actionable ERC");
        assert!(issue.detail.contains(&auto) && issue.detail.contains("rename"));
        assert!([pin(&s, "R3", "2"), pin(&s, "R4", "1")].contains(&issue.at));

        // A legacy PCB accidentally built with aliased names must not be
        // treated as in sync even if all its pad name strings match.
        let mut legacy = before.clone();
        assert!(legacy.apply_netlist(&groups).is_empty());
        assert_eq!(net_at(&legacy, "R1", "2"), net_at(&legacy, "R3", "2"));
        assert!(!s.matches_board(&legacy));

        // Renaming the conflicting explicit label restores both distinct
        // physical nets and valid independent simulated readings.
        for name in s.labels.values_mut() {
            if name == &auto { *name = "RENAMED".into(); }
        }
        assert!(!s.erc().iter().any(|i| i.rule == Rule::ConflictingNetNames));
        s.update_board_from(&mut board, Some(&prior)).unwrap();
        assert_ne!(net_at(&board, "R1", "2"), net_at(&board, "R3", "2"));
        assert_eq!(net_at(&board, "R3", "2"), net_at(&board, "R4", "1"));
        assert_eq!(board.tracks, before.tracks);
        assert_eq!(board.vias, before.vias);
        assert!(s.matches_board(&board));
        let report = sim::test(&s, &BTreeSet::new()).unwrap();
        assert!((report.volts[&auto] - 9.).abs() < 1e-3);
        assert!((report.volts["RENAMED"] - 3.).abs() < 1e-3);
    }

    #[test]
    fn erc_reports_unconnected_single_pin_and_output_conflicts() {
        let mut s = Schematic::default();
        s.place("R_0805", [0, 0]).unwrap();
        s.labels.insert(pin(&s, "R1", "2"), "Solo".into());
        s.place("BarrelJack", [20, 0]).unwrap();
        s.place("BarrelJack", [40, 0]).unwrap();
        s.labels.insert(pin(&s, "J1", "1"), "VCC".into());
        s.labels.insert(pin(&s, "J2", "1"), "VCC".into());
        let issues = s.erc();
        assert!(issues
            .iter()
            .any(|i| i.rule == Rule::UnconnectedPin && i.at == pin(&s, "R1", "1")));
        assert!(issues
            .iter()
            .any(|i| i.rule == Rule::SinglePinNet && i.at == pin(&s, "R1", "2")));
        assert!(issues.iter().any(|i| i.rule == Rule::ShortedOutputs));
        let mut board = Pcb::default();
        assert!(s.update_board(&mut board).is_err());
        assert_eq!(board, Pcb::default());
    }

    #[test]
    fn wiring_table_lists_each_usb_led_board_pin_once() {
        let mut s = decode(include_str!("../../../examples/usb-led-board.cassch")).unwrap();
        assert!(s.set_off_board("J1", true));
        let usb = s.symbols.iter_mut().find(|p| p.reference == "J1").unwrap();
        usb.purpose = "USB power".into();

        let rows = s.wiring_table();
        let expected: BTreeMap<_, _> = s
            .netlist()
            .nets
            .into_iter()
            .flat_map(|(net, pins)| pins.into_iter().map(move |pin| (pin, net.clone())))
            .collect();
        let actual: BTreeMap<_, _> = rows
            .iter()
            .map(|row| {
                let part = row.part.strip_suffix(" (off board)").unwrap_or(&row.part);
                ((part.to_owned(), row.pin.clone()), row.net.clone())
            })
            .collect();
        assert_eq!(rows.len(), 19);
        assert_eq!(rows.len(), actual.len());
        assert_eq!(actual, expected);
        assert!(rows.windows(2).all(|pair| pair[0].net <= pair[1].net));
        assert_eq!(
            rows.iter().filter(|row| row.part == "J1 (off board)").count(),
            7
        );
        assert!(wiring_table_tsv(&rows).contains("CC1\tJ1 (off board)\tA5\tCC1\tUSB power\n"));
    }

    #[test]
    fn wiring_table_keeps_single_pin_nets_and_skips_unconnected_pins() {
        let mut s = Schematic::default();
        s.place("R_0805", [0, 0]).unwrap();
        s.place("GND", pin(&s, "R1", "1")).unwrap();
        s.symbols[0].purpose = "Pull\tdown\nresistor".into();

        assert_eq!(
            wiring_table_tsv(&s.wiring_table()),
            "Net\tPart\tPin\tPin name\tUsed for\nGND\tR1\t1\t\tPull down resistor\n"
        );
    }

    #[test]
    fn junction_connects_a_crossing_and_rail_symbols_join_by_name() {
        let mut s = Schematic::default();
        s.place("R_0805", [-14, 0]).unwrap();
        s.place("R_0805", [14, 0]).unwrap();
        s.wire([-10, 0], [10, 0]);
        s.place("GND", [0, -6]).unwrap();
        s.place("GND", [0, 6]).unwrap();
        s.wire([0, -6], [0, 6]);
        assert_eq!(s.netlist().nets[0].0, "N$R1.2");
        s.junctions.insert([0, 0]);
        assert_eq!(s.netlist().nets[0].0, "GND");
        for name in library::PARTS.iter().map(|p| p.id) {
            let fp = library::part(name, "U1", [0.; 2], 0.).unwrap();
            let symbol = Symbol::new(name, "U1", &fp.value, [0, 0]);
            let model: BTreeSet<_> = symbol.pins().into_iter().map(|p| p.number).collect();
            let pads: BTreeSet<_> = fp
                .pads
                .into_iter()
                .filter(|p| p.kind != PadKind::Hole)
                .map(|p| p.number)
                .collect();
            assert_eq!(model, pads, "{name}");
        }
    }

    #[test]
    fn film_developer_modules_show_their_pin_names() {
        let mut s = Schematic::default();
        assert_eq!(s.place("ESP32_DevKitC", [0, 0]).unwrap(), "U1");
        assert_eq!(s.place("Servo_MG90S", [40, 0]).unwrap(), "M1");
        assert_eq!(s.place("LRS-200-12", [80, 0]).unwrap(), "PS1");
        assert_eq!(s.place("Fuse_Inline", [120, 0]).unwrap(), "F1");
        let esp = s.symbols[0].pins();
        assert_eq!(esp.len(), 38);
        let named = |pins: &[Pin], number: &str| {
            let p = pins.iter().find(|p| p.number == number).unwrap();
            (p.name, p.kind)
        };
        assert_eq!(named(&esp, "1"), ("3V3", PinKind::Output));
        assert_eq!(named(&esp, "34"), ("IO2", PinKind::Passive));
        let servo = s.symbols[1].pins();
        assert_eq!(named(&servo, "1").0, "PWM");
        // Only one of the supply's three +V terminals counts as the output.
        let psu = s.symbols[2].pins();
        let outputs = psu.iter().filter(|p| p.kind == PinKind::Output).count();
        assert_eq!(outputs, 1);
    }

    #[test]
    fn a_part_left_off_the_board_stays_off_until_put_back() {
        let s = decode(include_str!("../../../examples/usb-led-board.cassch")).unwrap();
        let mut board = Pcb::rectangle(70., 55.);
        s.update_board(&mut board).unwrap();
        // A part that's wired to something.
        let wired = s.board_netlist();
        let reference = s
            .symbols
            .iter()
            .find(|sym| !rail(&sym.part) && wired.nets.iter().any(|(_, pins)| pins.iter().any(|(r, _)| *r == sym.reference)))
            .unwrap()
            .reference
            .clone();
        let count = board.footprints.len();
        let previous = s.clone();
        let mut off = s.clone();
        assert!(off.set_off_board(&reference, true));
        assert!(!off.set_off_board("NOPE", true));
        assert_eq!(off.off_board().count(), 1);
        // Sending to the board takes it off and doesn't complain about its pins.
        off.update_board_from(&mut board, Some(&previous)).unwrap();
        assert_eq!(board.footprints.len(), count - 1);
        assert!(board.footprint(&reference).is_none());
        assert!(off.matches_board(&board), "the board is up to date without it");
        assert!(!s.matches_board(&board), "the full schematic wants it back");
        // Sending again doesn't put it back.
        off.update_board_from(&mut board, Some(&off)).unwrap();
        assert!(board.footprint(&reference).is_none());
        // It's still in the schematic, wired as before.
        assert_eq!(off.netlist(), s.netlist());
        // The flag survives saving.
        let reopened = decode(&encode(&off)).unwrap();
        assert_eq!(reopened, off);
        assert!(encode(&off).contains(&format!("offboard {reference}")));
        assert!(!encode(&s).contains("offboard"), "plain schematics don't carry it");
        // Put back: the next send places it again.
        let mut back = off.clone();
        back.set_off_board(&reference, false);
        back.update_board_from(&mut board, Some(&off)).unwrap();
        assert!(board.footprint(&reference).is_some());
        assert_eq!(board.footprints.len(), count);
        assert!(back.matches_board(&board));
    }

    #[test]
    fn prices_read_and_write() {
        assert_eq!(parse_price("0.25"), Some(250));
        assert_eq!(parse_price("$1.5"), Some(1500));
        assert_eq!(parse_price("3"), Some(3000));
        assert_eq!(parse_price("0.003"), Some(3));
        for bad in ["", ".", "-1", "1.2345", "abc", "1e3", "9999999999"] {
            assert_eq!(parse_price(bad), None, "{bad}");
        }
        assert_eq!(format_price(250), "0.25");
        assert_eq!(format_price(3), "0.003");
        assert_eq!(format_price(1500), "1.50");
        assert_eq!(format_price(12_340_000), "12340.00");
    }

    #[test]
    fn old_files_load_without_prices_and_unpriced_files_write_the_same() {
        let old = "cassch 1\nsymbol R_0805 R1 0 0 10k\noffboard R1\n";
        let s = decode(old).unwrap();
        assert_eq!(s.symbols[0].price_milli, None);
        assert_eq!(encode(&s), encode(&decode(&encode(&s)).unwrap()));
        assert!(!encode(&s).contains("price"));
    }

    #[test]
    fn prices_survive_saving_and_totals_skip_parts_left_off() {
        let mut s = Schematic::default();
        for at in [[0, 0], [10, 0], [20, 0], [30, 0]] {
            s.place("R_0805", at).unwrap();
        }
        s.place("GND", [0, 20]).unwrap();
        s.symbols[0].price_milli = Some(250);
        s.symbols[1].price_milli = Some(3);
        s.symbols[2].price_milli = Some(1000);
        // The fourth has no price. A rail never counts.
        s.symbols[2].off_board = true;
        let text = encode(&s);
        assert!(text.contains(&format!("price {} 0.25", s.symbols[0].reference)));
        let back = decode(&text).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.symbols[1].price_milli, Some(3));
        let one = s.cost(1);
        assert_eq!((one.total_milli, one.priced, one.unpriced), (253, 2, 1));
        assert_eq!(s.cost(10).total_milli, 2530);
        assert_eq!(s.cost(0).total_milli, 0);
        assert_eq!(Schematic::default().cost(5), Cost::default());
        assert!(decode("cassch 1\nsymbol R_0805 R1 0 0 10k\nprice R2 1.00\n").is_err());
        assert!(decode("cassch 1\nsymbol R_0805 R1 0 0 10k\nprice R1 x\n").is_err());
    }

    #[test]
    fn an_offboard_record_needs_a_real_part() {
        assert!(decode("cassch 1\nsymbol R_0805 R1 0 0 10k\noffboard R1\n").unwrap().symbols[0].off_board);
        assert!(decode("cassch 1\nsymbol R_0805 R1 0 0 10k\noffboard R2\n").is_err());
    }

    #[test]
    fn big_modules_grow_a_plain_board_and_nothing_overlaps() {
        let mut s = Schematic::default();
        s.place("ESP32_DevKitC", [0, 0]).unwrap();
        s.place("LRS-200-12", [40, 0]).unwrap();
        s.place("R_Axial", [80, 0]).unwrap();
        s.symbols[1].purpose = "12 V supply".into();
        let mut board = Pcb::rectangle(70., 55.);
        let update = s.update_board(&mut board).unwrap();
        let [w, h] = update.grown.expect("the supply needs a bigger board");
        assert!(w >= 115. && h >= 215., "{w} × {h}");
        let boxes: Vec<_> = board.footprints.iter().filter_map(Footprint::bounds).collect();
        assert_eq!(boxes.len(), 3);
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[i + 1..] {
                let apart = (0..2).any(|k| a.1[k] <= b.0[k] || b.1[k] <= a.0[k]);
                assert!(apart, "{a:?} overlaps {b:?}");
            }
        }
        assert_eq!(board.footprint("PS1").unwrap().purpose, "12 V supply");
        assert!(s.matches_board(&board));
        // A second send has room already.
        assert_eq!(s.update_board(&mut board).unwrap().grown, None);
    }

    #[test]
    fn names_colours_and_auto_colour_save_and_load() {
        let mut s = Schematic::default();
        s.place("Pump_R385", [0, 0]).unwrap();
        s.symbols[0].purpose = "Fixer pump, tank 2".into();
        s.add_path(&[[10, 0], [20, 0]]).unwrap();
        s.set_net_colour(0, Some(WireColour::Teal));
        s.auto_colour = true;
        let text = encode(&s);
        assert_eq!(decode(&text), Ok(s.clone()));
        // Plain schematics write none of the new records.
        let plain = encode(&Schematic::default());
        assert!(!plain.contains("use") && !plain.contains("colour"));
        assert!(decode("cassch 1\ncolour 0 0 mauve\n").is_err());
        assert!(decode("cassch 1\nuse M9 Nothing\n").is_err());
    }
}
