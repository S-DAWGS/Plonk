//! Editing helpers: moving, turning and copying symbols with their wires,
//! the parts list, and the part search.
use super::{check_point, on_segment, rail, Connected, Point, Schematic, Symbol};
use cad_pcb::library::{self, Category};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReshapeSafety {
    Unrestricted,
    KeepPins,
    KeepConnections,
}

/// Capture named connections even when a label or power rail has no pins.
/// Ignore new names that simply make an old anonymous net explicit after
/// rerouting, but preserve each existing name's grouping and pin membership.
fn named_connections(graph: &Connected<'_>, known: &BTreeSet<String>) -> BTreeSet<(Vec<String>, Vec<(String, String)>)> {
    graph.groups.values().filter_map(|group| {
        let names: Vec<_> = group.names.iter().copied().filter(|name| known.contains(*name)).map(str::to_owned).collect();
        if names.is_empty() { return None; }
        let mut pins: Vec<_> = group.pins.iter().map(|t| (t.symbol.reference.clone(), t.pin.number.clone())).collect();
        pins.sort();
        Some((names, pins))
    }).collect()
}

/// Preserve membership of existing electrical anchors, including anonymous
/// wire-only nets omitted by the pin netlist. Anchor coordinates can follow
/// the moved symbol. Compare component partitions, not the rerouted lines.
fn same_anchor_connections(
    before: &mut Connected<'_>,
    after: &mut Connected<'_>,
    moved: impl Fn(Point) -> Point,
) -> bool {
    let anchors: Vec<_> = before.points.keys().copied().collect();
    let mut forward = BTreeMap::new();
    let mut reverse = BTreeMap::new();
    for old in anchors {
        let (Some(a), Some(b)) = (before.net_of(old), after.net_of(moved(old))) else {
            return false;
        };
        // Every original component maps to exactly one new component, and
        // vice versa. A many-to-one mapping is an unintended short; a
        // one-to-many mapping is an unintended disconnection.
        if forward.insert(a, b).is_some_and(|previous| previous != b)
            || reverse.insert(b, a).is_some_and(|previous| previous != a)
        {
            return false;
        }
    }
    true
}

impl Schematic {
    /// Change symbol `i` with `change`, keeping the wires, labels and junctions
    /// that end on its pins attached. A wire that would go diagonal gets an
    /// elbow. Nothing changes if the symbol would leave the sheet.
    pub fn reshape(&mut self, i: usize, change: impl FnOnce(&mut Symbol)) -> Result<(), String> {
        self.reshape_with(i, change, ReshapeSafety::Unrestricted)
    }

    /// As [`Schematic::reshape`]. In a preserving mode, a wire that can't be
    /// re-routed without touching another net is replaced by a pair of net
    /// labels, and the change is refused if the circuit would still differ.
    fn reshape_with(
        &mut self,
        i: usize,
        change: impl FnOnce(&mut Symbol),
        safety: ReshapeSafety,
    ) -> Result<(), String> {
        let original = self.clone();
        let nets_before = self.netlist();
        let symbol = self.symbols.get(i).ok_or("No such symbol")?;
        let before: BTreeMap<String, Point> = symbol
            .pins()
            .iter()
            .map(|pin| (pin.number.clone(), symbol.pin_at(pin)))
            .collect();
        let mut changed = symbol.clone();
        change(&mut changed);
        let (lo, hi) = changed.extent();
        check_point(lo)?;
        check_point(hi)?;
        let moves: BTreeMap<Point, Point> = changed
            .pins()
            .iter()
            .filter_map(|pin| {
                let old = *before.get(&pin.number)?;
                let new = changed.pin_at(pin);
                (old != new).then_some((old, new))
            })
            .collect();
        self.symbols[i] = changed;
        let pins: Vec<Point> = self
            .symbols
            .iter()
            .flat_map(|s| s.pins().into_iter().map(move |p| s.pin_at(&p)))
            .collect();
        let moved = |p: Point| moves.get(&p).copied().unwrap_or(p);
        let new_pins: BTreeMap<Point, String> = self.symbols[i]
            .pins()
            .iter()
            .map(|p| (self.symbols[i].pin_at(p), p.number.clone()))
            .collect();
        let mut reroute = Vec::new();
        for [a, b] in std::mem::take(&mut self.wires) {
            let (a2, b2) = (moved(a), moved(b));
            if (a2, b2) == (a, b) {
                self.wires.push([a, b]);
            } else if a2 != b2 {
                // From the end that moved, so the bend sits by the part.
                reroute.push(if a2 != a { (a2, b2) } else { (b2, a2) });
            }
        }
        let routed_from = self.wires.len();
        for &(from, to) in &reroute {
            // Bend whichever way doesn't run over another pin or wire, which
            // would join it to this net; jog sideways if both simple bends would.
            let wires = &self.wires;
            let hits = |path: &[Point]| {
                let crossed = pins
                    .iter()
                    .copied()
                    .chain(wires.iter().flatten().copied())
                    .filter(|&p| p != from && p != to)
                    .filter(|&p| path.windows(2).any(|w| on_segment(p, w[0], w[1])))
                    .count();
                let landed = path[1..path.len() - 1]
                    .iter()
                    .filter(|&&c| wires.iter().any(|&[a, b]| on_segment(c, a, b)))
                    .count();
                crossed + landed
            };
            let mut paths = vec![
                vec![from, [to[0], from[1]], to],
                vec![from, [from[0], to[1]], to],
            ];
            for d in [2, -2, 4, -4, 6, -6] {
                paths.push(vec![from, [from[0] + d, from[1]], [from[0] + d, to[1]], to]);
                paths.push(vec![from, [from[0], from[1] + d], [to[0], from[1] + d], to]);
            }
            let path = paths.iter().min_by_key(|p| hits(p)).unwrap().clone();
            for w in path.windows(2) {
                let (start, end) = (w[0], w[1]);
                if start != end
                    && !self.wires.contains(&[start, end])
                    && !self.wires.contains(&[end, start])
                {
                    self.wires.push([start, end]);
                }
            }
        }
        self.labels = std::mem::take(&mut self.labels)
            .into_iter()
            .map(|(p, name)| (moved(p), name))
            .collect();
        self.junctions = std::mem::take(&mut self.junctions)
            .into_iter()
            .map(moved)
            .collect();
        self.colours = std::mem::take(&mut self.colours)
            .into_iter()
            .map(|(p, colour)| (moved(p), colour))
            .collect();
        self.keep_colours(&original);
        if safety != ReshapeSafety::Unrestricted && groups(&self.netlist()) != groups(&nets_before) {
            // Join each moved wire by name instead of by copper.
            self.wires.truncate(routed_from);
            let reference = self.symbols[i].reference.clone();
            for &(from, to) in &reroute {
                let Some(number) = new_pins.get(&from) else {
                    continue;
                };
                let Some((name, _)) = nets_before
                    .nets
                    .iter()
                    .find(|(_, pins)| pins.iter().any(|(r, n)| *r == reference && n == number))
                else {
                    continue;
                };
                for at in [from, to] {
                    self.labels.entry(at).or_insert_with(|| name.clone());
                }
            }
            if groups(&self.netlist()) != groups(&nets_before) {
                *self = original;
                return Err(format!(
                    "{} {reference} here would change circuit connections. Move it into open space first.",
                    if safety == ReshapeSafety::KeepConnections { "Moving" } else { "Turning" }
                ));
            }
        }
        if safety == ReshapeSafety::KeepConnections {
            let known: BTreeSet<_> = original.labels.values().filter(|v| !v.is_empty()).cloned()
                .chain(original.symbols.iter().filter(|s| rail(&s.part)).map(|s| s.part.clone())).collect();
            let preserved = {
                let mut before = original.connect();
                let mut after = self.connect();
                self.netlist() == nets_before
                    && named_connections(&after, &known) == named_connections(&before, &known)
                    && same_anchor_connections(&mut before, &mut after, moved)
            };
            if !preserved {
                let reference = self.symbols[i].reference.clone();
                *self = original;
                return Err(format!("Moving {reference} here would change circuit connections. Use Wire to join nets deliberately."));
            }
        }
        Ok(())
    }

    /// Slide symbol `i` by `delta`, wires and all.
    pub fn move_symbol(&mut self, i: usize, delta: Point) -> Result<(), String> {
        self.reshape(i, |s| {
            s.at = [s.at[0] + delta[0], s.at[1] + delta[1]];
        })
    }

    /// Move from the editor without unintentionally changing existing nets.
    /// Deliberate layout/placement operations may use the unrestricted method.
    pub fn move_symbol_preserving(&mut self, i: usize, delta: Point) -> Result<(), String> {
        let source = self.symbols.get(i).ok_or("No such symbol")?;
        let at = [
            source.at[0].checked_add(delta[0]).ok_or("Move outside the sheet")?,
            source.at[1].checked_add(delta[1]).ok_or("Move outside the sheet")?,
        ];
        check_point(at)?;
        self.reshape_with(i, |s| s.at = at, ReshapeSafety::KeepConnections)
    }

    /// Turn symbol `i` a quarter turn counter-clockwise.
    pub fn rotate_symbol(&mut self, i: usize) -> Result<(), String> {
        self.reshape_with(i, |s| s.rotation = (s.rotation + 1) % 4, ReshapeSafety::KeepPins)
    }

    /// Flip symbol `i` left-to-right.
    pub fn mirror_symbol(&mut self, i: usize) -> Result<(), String> {
        self.reshape_with(i, |s| s.mirrored = !s.mirrored, ReshapeSafety::KeepPins)
    }

    /// A copy of symbol `i` at `at`, with the next free reference. Returns its index.
    pub fn duplicate_symbol(&mut self, i: usize, at: Point) -> Result<usize, String> {
        let source = self.symbols.get(i).ok_or("No such symbol")?.clone();
        self.place(&source.part, at)?;
        let copy = self.symbols.last_mut().unwrap();
        copy.value = source.value;
        copy.rotation = source.rotation;
        copy.mirrored = source.mirrored;
        Ok(self.symbols.len() - 1)
    }

    /// The topmost symbol whose area holds `at`.
    pub fn symbol_at(&self, at: Point) -> Option<usize> {
        self.symbols
            .iter()
            .enumerate()
            .rev()
            .find(|(_, s)| {
                let (lo, hi) = s.extent();
                (lo[0] + 1..=hi[0] - 1).contains(&at[0]) && (lo[1]..=hi[1]).contains(&at[1])
                    || rail(&s.part)
                        && (lo[0]..=hi[0]).contains(&at[0])
                        && (lo[1]..=hi[1]).contains(&at[1])
            })
            .map(|(i, _)| i)
    }

    /// The last-drawn wire that passes through `at`.
    pub fn wire_at(&self, at: Point) -> Option<usize> {
        self.wires.iter().rposition(|&[a, b]| on_segment(at, a, b))
    }

    /// Remove wire `i`, and any junction left with no wire through it.
    pub fn remove_wire(&mut self, i: usize) {
        if i < self.wires.len() {
            let before = self.clone();
            self.wires.remove(i);
            let wires = &self.wires;
            self.junctions
                .retain(|&j| wires.iter().any(|&[a, b]| on_segment(j, a, b)));
            self.keep_colours(&before);
        }
    }

    /// Remove symbol `i`; its wires stay for the next part.
    pub fn remove_symbol(&mut self, i: usize) -> Option<Symbol> {
        (i < self.symbols.len()).then(|| self.symbols.remove(i))
    }

    /// The parts list: one line per part and value, in shelf order.
    pub fn bom(&self) -> Vec<BomLine> {
        let mut lines: BTreeMap<(usize, &str, &str), BomLine> = BTreeMap::new();
        for s in self.symbols.iter().filter(|s| !rail(&s.part)) {
            let info = library::info_for(&s.part);
            let shelf = info.map_or(usize::MAX, |i| {
                Category::ALL
                    .iter()
                    .position(|c| *c == i.category)
                    .unwrap_or(0)
            });
            let line = lines
                .entry((shelf, s.part.as_str(), s.value.as_str()))
                .or_insert_with(|| BomLine {
                    part: s.part.clone(),
                    title: info.map_or("", |i| i.title),
                    value: s.value.clone(),
                    references: Vec::new(),
                    uses: Vec::new(),
                });
            line.references.push(s.reference.clone());
            let purpose = s.purpose.trim();
            if !purpose.is_empty() {
                line.uses.push(format!("{}: {purpose}", s.reference));
            }
        }
        let mut lines: Vec<_> = lines.into_values().collect();
        for line in &mut lines {
            line.references.sort_by_key(|r| natural(r));
            line.uses
                .sort_by_key(|u| natural(u.split(':').next().unwrap_or_default()));
        }
        lines
    }

    /// The parts list as tab-separated text, ready to paste into a spreadsheet.
    pub fn bom_text(&self) -> String {
        let mut text = String::from("Qty\tPart\tValue\tReferences\tUsed for\n");
        for line in self.bom() {
            text.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\n",
                line.references.len(),
                super::wiring::spreadsheet_cell(if line.title.is_empty() {
                    &line.part
                } else {
                    line.title
                }),
                super::wiring::spreadsheet_cell(&line.value),
                super::wiring::spreadsheet_cell(&line.references.join(", ")),
                super::wiring::spreadsheet_cell(&line.uses.join("; "))
            ));
        }
        text
    }
}

/// Which pins are joined, whatever the nets are called.
pub(crate) fn groups(netlist: &super::Netlist) -> std::collections::BTreeSet<Vec<(String, String)>> {
    netlist
        .nets
        .iter()
        .map(|(_, pins)| {
            let mut pins = pins.clone();
            pins.sort();
            pins
        })
        .collect()
}

/// "R10" after "R9": the letters, then the number.
fn natural(reference: &str) -> (String, u64) {
    let split = reference
        .find(|c: char| c.is_ascii_digit())
        .unwrap_or(reference.len());
    let (letters, digits) = reference.split_at(split);
    (letters.to_owned(), digits.parse().unwrap_or(0))
}

/// One line of the parts list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BomLine {
    pub part: String,
    pub title: &'static str,
    pub value: String,
    pub references: Vec<String>,
    /// "M1: Dev tank valve" for each part that has a "Used for" name.
    pub uses: Vec<String>,
}

/// One search result.
#[derive(Clone, Debug, PartialEq)]
pub struct PartMatch {
    pub id: &'static str,
    pub title: &'static str,
    /// Its shelf; `None` for power symbols.
    pub category: Option<Category>,
    pub pins: usize,
    /// Why it matched, when it isn't plain from the title: "pin SDA".
    pub why: Option<String>,
}

const RAILS: [(&str, &str); 3] = [
    ("GND", "Ground symbol"),
    ("VCC", "VCC power symbol"),
    ("3V3", "3.3 V power symbol"),
];

/// Everyday words for each part, so "thermometer" finds the DS18B20.
fn keywords(id: &str) -> &'static str {
    match id {
        "R_0805" | "R_0603" | "R_Axial" => "resistor pull-up pulldown pull-down ohm",
        "C_0805" | "C_0603" => "capacitor cap decoupling bypass",
        "LED_0805" | "LED_0603" | "LED_5mm" => "led light indicator lamp",
        "D_SOD-123" => "diode signal 1n4148 flyback",
        "D_SMA" => "diode schottky ss14 flyback reverse protection",
        "2N7002" => "mosfet transistor n-channel fet switch",
        "SOT-23" => "transistor regulator small",
        "AMS1117" => "regulator ldo linear 3.3v power",
        "TO-220" => "regulator 7805 linear 5v power",
        "SOIC-8" => "chip ic op-amp eeprom timer 555",
        "RPi_Pico" => "microcontroller mcu rp2040 raspberry board",
        "XIAO_ESP32C3" => "microcontroller mcu wifi bluetooth esp32 board",
        "ESP32_DevKitC" => {
            "microcontroller mcu wifi bluetooth esp32 wroom devkit board arduino i2c spi uart"
        }
        "PCA9685_Servo" => "servo driver pwm i2c 16 channel led dimmer controller",
        "TB6612_Pololu" => "motor driver h-bridge dc motor dual controller",
        "MOSFET_30A" => "mosfet switch module heater load relay pwm high power",
        "MOSFET_D4184" => "mosfet switch module pump load relay pwm",
        "DS18B20_Probe" => "temperature sensor thermometer probe waterproof onewire 1-wire",
        "A3144" => "hall sensor magnet float level switch",
        "Servo_MG90S" => "servo motor pinch valve actuator",
        "Motor_JGA25-370" => "dc motor gear geared agitation rotation",
        "Pump_R385" => "pump water diaphragm liquid fluid",
        "Heater_12V" => "heater heating element water warm",
        "LRS-200-12" => "power supply psu mains 12v adapter smps",
        "XL4015_Buck" => "buck converter step-down regulator dc-dc 5v power",
        "Fuse_Inline" => "fuse protection blade holder",
        "USB_C_Power" => "usb power socket connector 5v",
        "BarrelJack" => "dc jack power socket adapter connector",
        "JST_PH_2" => "battery connector lipo",
        "TerminalBlock_2" => "screw terminal connector wire power",
        "PinHeader_1x04" | "PinHeader_1x06" => "header connector pins dupont",
        "Button_6mm" => "button switch push tactile",
        "MountingHole_M3" => "screw hole mount",
        "GND" => "ground 0v power rail",
        "VCC" | "3V3" => "power rail supply",
        _ => "",
    }
}

/// Parts and power symbols that match every word of `query`, best first.
/// Words are looked for in the name, the description, everyday words for the
/// part, its shelf and its pin names. An empty search lists everything.
pub fn search(query: &str) -> Vec<PartMatch> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let candidates = library::PARTS
        .iter()
        .map(|p| (p.id, p.title, Some(p.category)))
        .chain(RAILS.iter().map(|&(id, title)| (id, title, None)));
    let mut found: Vec<(i32, usize, PartMatch)> = Vec::new();
    for (order, (id, title, category)) in candidates.enumerate() {
        let pins = Symbol::new(id, "", "", [0, 0]).pins();
        let (lid, ltitle) = (id.to_lowercase(), title.to_lowercase());
        let shelf = category
            .map_or("power symbols", |c| c.title())
            .to_lowercase();
        let mut score = 0;
        let mut why = None;
        let mut every = true;
        for &word in &words {
            let starts = |text: &str| {
                text.split(|c: char| !c.is_alphanumeric())
                    .any(|w| w.starts_with(word))
            };
            let best = if starts(&ltitle) || starts(&lid) {
                30
            } else if ltitle.contains(word) || lid.contains(word) {
                20
            } else if keywords(id).split(' ').any(|k| k.starts_with(word)) {
                12
            } else if let Some(pin) = pins.iter().find(|p| p.name.to_lowercase() == word) {
                why.get_or_insert_with(|| format!("pin {}", pin.name));
                10
            } else if shelf.contains(word) {
                8
            } else {
                every = false;
                break;
            };
            score += best;
        }
        if !every {
            continue;
        }
        if !query.is_empty() && ltitle.starts_with(&query) {
            score += 15;
        }
        found.push((
            score,
            order,
            PartMatch {
                id,
                title,
                category,
                pins: if rail(id) { 1 } else { pins.len() },
                why,
            },
        ));
    }
    // Ties go to the shorter, more specific title: "servo" lists the servo
    // before the servo driver.
    found.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.2.title.len().cmp(&b.2.title.len()))
            .then(a.1.cmp(&b.1))
    });
    found.into_iter().map(|(_, _, m)| m).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(s: &Schematic, i: usize, number: &str) -> Point {
        let symbol = &s.symbols[i];
        let pin = symbol
            .pins()
            .into_iter()
            .find(|p| p.number == number)
            .unwrap();
        symbol.pin_at(&pin)
    }

    #[test]
    fn moving_a_part_drags_its_wires_along() {
        let mut s = Schematic::default();
        s.place("R_0805", [0, 0]).unwrap();
        s.place("LED_0805", [20, 0]).unwrap();
        let (a, b) = (pin(&s, 0, "2"), pin(&s, 1, "1"));
        s.wire(a, b);
        s.labels.insert(pin(&s, 0, "1"), "IN".into());
        let nets = s.netlist();
        s.move_symbol(0, [0, 6]).unwrap();
        assert_eq!(s.symbols[0].at, [0, 6]);
        // Still the same circuit, with an elbow where the wire went diagonal.
        assert_eq!(s.netlist(), nets);
        assert!(s.wires.iter().all(|[a, b]| a[0] == b[0] || a[1] == b[1]));
        assert!(s.labels.contains_key(&pin(&s, 0, "1")));
        // Too far off the sheet: nothing changes.
        let before = s.clone();
        assert!(s.move_symbol(0, [200_000, 0]).is_err());
        assert_eq!(s, before);
    }

    #[test]
    fn move_cannot_join_anonymous_stationary_wire_to_a_wired_pin() {
        let mut s = Schematic::default();
        s.place("R_0805", [0, 0]).unwrap();
        let a = pin(&s, 0, "2");
        s.wire(a, [a[0] + 10, a[1]]);
        s.wire([a[0], a[1] + 4], [a[0], a[1] + 8]);
        let before = s.clone();
        assert_ne!(s.wire_nets()[0], s.wire_nets()[1]);

        // The two old wire networks merge, despite identical pin netlists.
        let mut unsafe_move = s.clone();
        unsafe_move.move_symbol(0, [0, 6]).unwrap();
        assert_eq!(unsafe_move.netlist(), before.netlist());
        assert!(unsafe_move.wire_nets().windows(2).all(|nets| nets[0] == nets[1]));

        assert!(s.move_symbol_preserving(0, [0, 6]).is_err());
        assert_eq!(s, before);
        s.move_symbol_preserving(0, [0, -6]).unwrap();
        assert_eq!(s.netlist(), before.netlist());
        assert_eq!(s.symbols[0].at, [0, -6]);
        // Deliberate wiring remains available.
        let mut deliberate = before.clone();
        deliberate.wire(a, [a[0], a[1] + 4]);
        assert!(deliberate.wire_nets().windows(2).all(|nets| nets[0] == nets[1]));
    }

    #[test]
    fn safe_editor_move_rejects_pin_and_label_joins_but_allows_wired_rearrangement() {
        let mut s = Schematic::default();
        s.place("R_0805", [0, 0]).unwrap();
        s.place("LED_0805", [30, 0]).unwrap();
        let (a, b) = (pin(&s, 0, "2"), pin(&s, 1, "1"));
        let before = s.clone();
        let delta = [b[0] - a[0], b[1] - a[1]];
        // An unconstrained geometry move can silently join these pins.
        let mut unrestricted = s.clone();
        unrestricted.move_symbol(0, delta).unwrap();
        assert_ne!(unrestricted.netlist(), before.netlist());
        assert!(s.move_symbol_preserving(0, delta).unwrap_err().contains("connections"));
        assert_eq!(s, before);
        s.wire(a, b);
        let before = s.netlist();
        s.move_symbol_preserving(0, [0, 6]).unwrap();
        assert_eq!(s.netlist(), before);
        assert_eq!(s.symbols[0].at, [0, 6]);

        // Named-only networks also matter even when the pin netlist is empty.
        let mut rails = Schematic::default();
        rails.place("GND", [0, 0]).unwrap();
        rails.labels.insert([10, 0], "SUPPLY".into());
        let before = rails.clone();
        assert!(rails.move_symbol_preserving(0, [10, 0]).is_err());
        assert_eq!(rails, before);
        rails.move_symbol_preserving(0, [0, 5]).unwrap();
        assert_eq!(rails.symbols[0].at, [0, 5]);
    }

    #[test]
    fn turning_and_flipping_keep_the_connections() {
        let mut s = Schematic::default();
        s.place("ESP32_DevKitC", [0, 0]).unwrap();
        s.place("R_Axial", [-30, 0]).unwrap();
        s.wire(pin(&s, 0, "1"), pin(&s, 1, "2"));
        s.wire(pin(&s, 0, "20"), [20, 18]);
        assert_eq!(s.netlist().nets.len(), 2);
        let nets = s.netlist();
        let before = pin(&s, 0, "1");
        s.rotate_symbol(0).unwrap();
        assert_eq!(s.symbols[0].rotation, 1);
        assert_ne!(pin(&s, 0, "1"), before);
        assert_eq!(s.netlist(), nets);
        s.mirror_symbol(0).unwrap();
        assert_eq!(s.netlist(), nets);
        // Four turns come back to the start.
        let mut t = Schematic::default();
        t.place("R_0805", [0, 0]).unwrap();
        let start = pin(&t, 0, "1");
        for _ in 0..4 {
            t.rotate_symbol(0).unwrap();
        }
        assert_eq!(pin(&t, 0, "1"), start);
        // Turned once, the pins sit above and below instead of left and right.
        t.rotate_symbol(0).unwrap();
        assert_eq!(pin(&t, 0, "1")[0], 0);
    }

    #[test]
    fn turned_symbols_save_and_load() {
        let mut s = Schematic::default();
        s.place("Servo_MG90S", [4, 2]).unwrap();
        s.place("R_0805", [20, 0]).unwrap();
        s.rotate_symbol(0).unwrap();
        s.mirror_symbol(0).unwrap();
        let text = crate::encode(&s);
        assert!(text.contains(" r1m\n"), "{text}");
        // Upright symbols keep the old record, so older Plonk still reads them.
        assert!(text.contains("symbol R_0805 R1 20 0 10k\n"), "{text}");
        assert_eq!(crate::decode(&text).unwrap(), s);
        assert!(crate::decode("cassch 1\nsymbol R_0805 R1 0 0 10k r7\n").is_err());
    }

    #[test]
    fn copies_wires_and_clicks() {
        let mut s = Schematic::default();
        s.place("DS18B20_Probe", [0, 0]).unwrap();
        s.symbols[0].value = "Tank 1".into();
        s.rotate_symbol(0).unwrap();
        let i = s.duplicate_symbol(0, [20, 0]).unwrap();
        assert_eq!(s.symbols[i].reference, "U2");
        assert_eq!(s.symbols[i].value, "Tank 1");
        assert_eq!(s.symbols[i].rotation, 1);
        assert_eq!(s.symbol_at([20, 0]), Some(i));
        assert_eq!(s.symbol_at([60, 60]), None);
        s.wire([40, 0], [50, 0]);
        s.junctions.insert([45, 0]);
        assert_eq!(s.wire_at([45, 0]), Some(0));
        s.remove_wire(0);
        assert!(s.wires.is_empty() && s.junctions.is_empty());
    }

    #[test]
    fn the_parts_list_counts_each_part_and_value() {
        let mut s = Schematic::default();
        for x in 0..10 {
            s.place("Servo_MG90S", [x * 20, 0]).unwrap();
        }
        s.place("R_Axial", [0, 40]).unwrap();
        s.place("GND", [0, 60]).unwrap();
        s.symbols[9].value = "MG996R".into();
        let bom = s.bom();
        assert_eq!(bom.len(), 3, "{bom:?}");
        let servos = bom.iter().find(|l| l.value == "MG90S").unwrap();
        assert_eq!(servos.references.len(), 9);
        // Natural order: M9 before M10.
        assert_eq!(servos.references.last().unwrap(), "M9");
        assert!(s
            .bom_text()
            .contains("9\tTowerPro MG90S servo\tMG90S\tM1, M2"));
        assert!(!s.bom_text().contains("GND"));
    }

    #[test]
    fn parts_list_text_keeps_one_safe_spreadsheet_row_per_part() {
        let mut s = Schematic::default();
        s.place("R_0805", [0,0]).unwrap();
        s.symbols[0].value = "=1+2".into();
        s.symbols[0].purpose = "filter\tline\n\"quoted\"".into();
        let before = s.clone();
        let text = s.bom_text();
        println!("Actual BOM TSV:\n{text}");
        assert_eq!(text.lines().count(), 2, "purpose introduced an extra spreadsheet row");
        let fields: Vec<_> = text.lines().nth(1).unwrap().split('\t').collect();
        assert_eq!(fields.len(), 5, "purpose introduced an extra spreadsheet column");
        assert_eq!(fields[2], "'=1+2", "spreadsheet formula must be stored as text");
        assert_eq!(fields[4], "\"R1: filter line \"\"quoted\"\"\"");
        assert_eq!(s, before);
    }

    #[test]
    fn search_finds_parts_by_name_everyday_word_and_pin() {
        let first = |q: &str| search(q).first().map(|m| m.id);
        assert_eq!(first("ds18"), Some("DS18B20_Probe"));
        assert_eq!(first("thermometer"), Some("DS18B20_Probe"));
        assert_eq!(first("float"), Some("A3144"));
        assert_eq!(first("buck"), Some("XL4015_Buck"));
        assert_eq!(first("ground"), Some("GND"));
        assert_eq!(first("servo"), Some("Servo_MG90S"));
        // Every word must match: "servo driver" is the PCA9685, not the servo.
        assert_eq!(first("servo driver"), Some("PCA9685_Servo"));
        let sda = search("SDA");
        let pca = sda.iter().find(|m| m.id == "PCA9685_Servo").unwrap();
        assert_eq!(pca.why.as_deref(), Some("pin SDA"));
        assert_eq!(pca.pins, 62);
        assert!(search("zzzz").is_empty());
        assert_eq!(search("").len(), library::PARTS.len() + 3);
    }
}
