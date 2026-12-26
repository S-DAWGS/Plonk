//! Wires as drawn: their colours, the bridges where they cross without
//! connecting, and paths drawn corner by corner.
use super::{on_segment, rail, Point, Schematic};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    str::FromStr,
};

/// A colour for a whole net. The names are what the file stores, so they
/// never change once released.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WireColour {
    Red,
    Orange,
    Yellow,
    Lime,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
    White,
    Grey,
}

impl WireColour {
    pub const ALL: [Self; 11] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Lime,
        Self::Green,
        Self::Teal,
        Self::Blue,
        Self::Purple,
        Self::Pink,
        Self::White,
        Self::Grey,
    ];

    /// Colours that read as "a signal", for nets that aren't power or ground.
    const SIGNALS: [Self; 6] = [
        Self::Lime,
        Self::Green,
        Self::Teal,
        Self::Blue,
        Self::Purple,
        Self::Pink,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Lime => "lime",
            Self::Green => "green",
            Self::Teal => "teal",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Pink => "pink",
            Self::White => "white",
            Self::Grey => "grey",
        }
    }

    /// Bright enough to read on the dark sheet.
    pub const fn rgb(self) -> [u8; 3] {
        match self {
            Self::Red => [255, 99, 99],
            Self::Orange => [255, 160, 76],
            Self::Yellow => [246, 214, 92],
            Self::Lime => [178, 226, 92],
            Self::Green => [92, 214, 128],
            Self::Teal => [76, 212, 212],
            Self::Blue => [110, 168, 255],
            Self::Purple => [184, 140, 255],
            Self::Pink => [255, 128, 200],
            Self::White => [236, 240, 245],
            Self::Grey => [140, 150, 164],
        }
    }

    /// The colour a net gets from its name alone: ground grey, power warm
    /// (hotter for higher volts), and each signal its own steady colour.
    pub fn auto(net: &str) -> Self {
        let upper = net.to_ascii_uppercase();
        let name = upper.trim_start_matches(['+', '/']);
        if name.contains("GND") || matches!(name, "0V" | "-V" | "V-" | "VSS" | "COM") {
            return Self::Grey;
        }
        if let Some(volts) = volts(name) {
            return match volts {
                v if v >= 9. => Self::Red,
                v if v >= 4.5 => Self::Orange,
                _ => Self::Yellow,
            };
        }
        if rail(name)
            || matches!(
                name,
                "VDD" | "VIN" | "VBUS" | "VSYS" | "VMOT" | "VBAT" | "V+" | "PWR" | "VM" | "VS"
            )
        {
            return Self::Red;
        }
        // FNV-1a: unlike std's hasher, it gives the same colour in every build.
        let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        Self::SIGNALS[(hash % Self::SIGNALS.len() as u64) as usize]
    }
}

/// "12V" → 12, "3V3" → 3.3, "5V0" → 5, "VCC" → None.
fn volts(name: &str) -> Option<f64> {
    let (whole, rest) = name.split_once('V')?;
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    if !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let text = if rest.is_empty() {
        whole.to_owned()
    } else {
        format!("{whole}.{rest}")
    };
    text.parse().ok()
}

impl fmt::Display for WireColour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for WireColour {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|c| c.name() == text)
            .ok_or_else(|| format!("Unknown wire colour {text}"))
    }
}

/// Where a horizontal wire hops over a vertical one it isn't joined to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crossing {
    pub at: Point,
    /// The wire that hops (the horizontal one), as an index into `wires`.
    pub over: usize,
}

/// How a wire got its colour, for the sheet and the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    /// No colour: the sheet's usual wire colour.
    Plain,
    Picked(WireColour),
    Auto(WireColour),
}

impl Paint {
    pub const fn colour(self) -> Option<WireColour> {
        match self {
            Self::Plain => None,
            Self::Picked(c) | Self::Auto(c) => Some(c),
        }
    }
}

/// The corner of an L from `a` to `b`: across first, or up/down first.
pub const fn elbow(a: Point, b: Point, vertical_first: bool) -> Point {
    if vertical_first {
        [a[0], b[1]]
    } else {
        [b[0], a[1]]
    }
}

fn horizontal(w: &[Point; 2]) -> bool {
    w[0][1] == w[1][1] && w[0][0] != w[1][0]
}

fn vertical(w: &[Point; 2]) -> bool {
    w[0][0] == w[1][0] && w[0][1] != w[1][1]
}

/// Strictly between the ends, not on them.
fn inside(x: i32, a: i32, b: i32) -> bool {
    a.min(b) < x && x < a.max(b)
}

impl Schematic {
    /// The net each wire is on: wires with the same number are connected.
    pub fn wire_nets(&self) -> Vec<usize> {
        let mut connected = self.connect();
        self.wires
            .iter()
            .map(|w| connected.net_of(w[0]).unwrap_or(usize::MAX))
            .collect()
    }

    /// The points on the same net as a pin, label or wire endpoint.
    /// Use a wire's endpoint to pick a side at an unjoined crossing.
    pub fn trace_net(&self, anchor: Point) -> BTreeSet<Point> {
        let mut connected = self.connect();
        let Some(net) = connected.net_of(anchor) else {
            return BTreeSet::new();
        };
        connected
            .points
            .into_iter()
            .filter_map(|(point, id)| (connected.sets.root(id) == net).then_some(point))
            .collect()
    }

    /// How each wire is painted: a picked colour for its net wins, then the
    /// automatic colour if that's on.
    pub fn wire_paint(&self) -> Vec<Paint> {
        let mut connected = self.connect();
        let picked: Vec<_> = self
            .colours
            .iter()
            .filter_map(|(&at, &colour)| Some((connected.net_of(at)?, colour)))
            .collect();
        self.wires
            .iter()
            .map(|w| {
                let Some(net) = connected.net_of(w[0]) else {
                    return Paint::Plain;
                };
                if let Some(&(_, colour)) = picked.iter().find(|(n, _)| *n == net) {
                    return Paint::Picked(colour);
                }
                if !self.auto_colour {
                    return Paint::Plain;
                }
                connected.groups[&net]
                    .try_name()
                    .map_or(Paint::Plain, |name| Paint::Auto(WireColour::auto(&name)))
            })
            .collect()
    }

    /// Colours the whole net that wire `index` is on; `None` clears the pick.
    pub fn set_net_colour(&mut self, index: usize, colour: Option<WireColour>) {
        let Some(&wire) = self.wires.get(index) else {
            return;
        };
        let mut connected = self.connect();
        let net = connected.net_of(wire[0]);
        let same: Vec<Point> = self
            .colours
            .keys()
            .copied()
            .filter(|&at| connected.net_of(at) == net)
            .collect();
        drop(connected);
        for at in same {
            self.colours.remove(&at);
        }
        if let Some(colour) = colour {
            self.colours.insert(wire[0], colour);
        }
    }

    /// Keep picked colours on their nets after an edit: a colour whose point
    /// lost its wire moves to a surviving wire of the same colour, and
    /// colours no wire can carry any more are dropped.
    pub(crate) fn keep_colours(&mut self, before: &Self) {
        if before.colours.is_empty() {
            return;
        }
        let painted: Vec<_> = before
            .wires
            .iter()
            .zip(before.wire_paint())
            .filter_map(|(w, paint)| match paint {
                Paint::Picked(c) => Some((*w, c)),
                _ => None,
            })
            .collect();
        let wires = &self.wires;
        self.colours
            .retain(|&at, _| wires.iter().any(|w| on_segment(at, w[0], w[1])));
        for (wire, colour) in painted {
            let Some(index) = self.wires.iter().position(|w| *w == wire) else {
                continue;
            };
            if !matches!(self.wire_paint()[index], Paint::Picked(_)) {
                self.colours.insert(wire[0], colour);
            }
        }
    }

    /// Positions the net graph treats as electrical vertices, whether or
    /// not a dedicated junction dot is stored (e.g. a legacy label or pin).
    fn connection_markers(&self) -> BTreeSet<Point> {
        self.wires.iter().flatten().copied()
            .chain(self.junctions.iter().copied())
            .chain(self.labels.iter().filter(|(_, name)| !name.is_empty()).map(|(&at, _)| at))
            .chain(self.symbols.iter().flat_map(|s| {
                if rail(&s.part) { vec![s.at] } else { s.pins().iter().map(|pin| s.pin_at(pin)).collect() }
            }))
            .collect()
    }

    fn interior_crossing_at(&self, at: Point) -> bool {
        let h = self.wires.iter().any(|w| horizontal(w) && at[1] == w[0][1] && inside(at[0], w[0][0], w[1][0]));
        let v = self.wires.iter().any(|w| vertical(w) && at[0] == w[0][0] && inside(at[1], w[0][1], w[1][1]));
        h && v
    }

    /// Labeling a coordinate on an unjoined crossing would turn it into
    /// an electrical vertex and unintentionally short two wires together.
    pub fn unjoined_crossing_at(&self, at: Point) -> bool {
        self.interior_crossing_at(at) && !self.connection_markers().contains(&at)
    }

    /// Places where wires cross without connecting, so the sheet can draw a
    /// little bridge. Any existing electrical vertex connects the crossing.
    pub fn crossings(&self) -> Vec<Crossing> {
        let markers = self.connection_markers();
        let mut found = Vec::new();
        for (over, h) in self.wires.iter().enumerate().filter(|(_, w)| horizontal(w)) {
            for v in self.wires.iter().filter(|w| vertical(w)) {
                let at = [v[0][0], h[0][1]];
                if inside(at[0], h[0][0], h[1][0])
                    && inside(at[1], v[0][1], v[1][1])
                    && !markers.contains(&at)
                {
                    found.push(Crossing { at, over });
                }
            }
        }
        found.sort_by_key(|c| (c.over, c.at));
        found
    }

    /// Every point where wires join, for the sheet's dots: picked junctions,
    /// wire ends that land partway along another wire (a T), and points where
    /// three or more wire ends meet. Without these a join looks like a
    /// crossing.
    pub fn connection_dots(&self) -> BTreeSet<Point> {
        let mut dots = self.junctions.clone();
        let mut ends = BTreeMap::<Point, usize>::new();
        for w in &self.wires {
            for end in *w {
                *ends.entry(end).or_default() += 1;
            }
        }
        for (&end, &count) in &ends {
            let tee = self
                .wires
                .iter()
                .any(|w| on_segment(end, w[0], w[1]) && !w.contains(&end));
            if tee || count >= 3 {
                dots.insert(end);
            }
        }
        // Old scenes may already have a label, pin, rail or another wire
        // endpoint connecting two interior-crossing wires. Draw the same
        // connection dot the electrical graph sees; do not alter the file.
        dots.extend(self.connection_markers().into_iter().filter(|p| {
            // Endpoints and explicit junctions were already handled above.
            !ends.contains_key(p) && !self.junctions.contains(p) && self.interior_crossing_at(*p)
        }));
        dots
    }

    /// Something to connect to at this point: a pin, a wire, a label or a dot.
    pub fn connects_at(&self, p: Point) -> bool {
        self.junctions.contains(&p)
            || self.labels.contains_key(&p)
            || self.wires.iter().any(|w| on_segment(p, w[0], w[1]))
            || self.symbols.iter().any(|s| {
                if rail(&s.part) {
                    s.at == p
                } else {
                    s.pins().iter().any(|pin| s.pin_at(pin) == p)
                }
            })
    }

    /// Adds a wire through these points, in order. Neighbouring points must
    /// line up across or up and down. Ends that land partway along another
    /// wire get a junction dot, so the join shows.
    pub fn add_path(&mut self, points: &[Point]) -> Result<(), String> {
        if points.len() < 2 {
            return Err("A wire needs a start and an end.".into());
        }
        if points
            .windows(2)
            .any(|p| p[0] != p[1] && p[0][0] != p[1][0] && p[0][1] != p[1][1])
        {
            return Err("Wires run across or up and down, not at an angle.".into());
        }
        let before_ends: Vec<_> = [points[0], points[points.len() - 1]]
            .into_iter()
            .filter(|&p| {
                self.wires
                    .iter()
                    .any(|w| on_segment(p, w[0], w[1]) && !w.contains(&p))
            })
            .collect();
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if a != b && !self.wires.contains(&[a, b]) && !self.wires.contains(&[b, a]) {
                self.wires.push([a, b]);
            }
        }
        self.junctions.extend(before_ends);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_get_sensible_colours() {
        assert_eq!(WireColour::auto("GND"), WireColour::Grey);
        assert_eq!(WireColour::auto("12V"), WireColour::Red);
        assert_eq!(WireColour::auto("+5V"), WireColour::Orange);
        assert_eq!(WireColour::auto("3V3"), WireColour::Yellow);
        assert_eq!(WireColour::auto("VCC"), WireColour::Red);
        let signal = WireColour::auto("SDA");
        assert!(WireColour::SIGNALS.contains(&signal));
        assert_eq!(signal, WireColour::auto("SDA"), "same name, same colour");
        assert_eq!(volts("V12"), None);
    }

    #[test]
    fn colour_names_read_back() {
        for colour in WireColour::ALL {
            assert_eq!(colour.to_string().parse::<WireColour>(), Ok(colour));
        }
        assert!("mauve".parse::<WireColour>().is_err());
    }

    #[test]
    fn a_colour_covers_the_whole_net_and_follows_new_wires() {
        let mut s = Schematic::default();
        s.add_path(&[[0, 0], [10, 0], [10, 10]]).unwrap();
        s.add_path(&[[30, 0], [40, 0]]).unwrap();
        s.set_net_colour(0, Some(WireColour::Blue));
        let paint = s.wire_paint();
        assert_eq!(paint[0], Paint::Picked(WireColour::Blue));
        assert_eq!(
            paint[1],
            Paint::Picked(WireColour::Blue),
            "the other leg of the L"
        );
        assert_eq!(paint[2], Paint::Plain, "a separate net");
        // A wire drawn onto the net takes its colour.
        s.add_path(&[[10, 10], [20, 10]]).unwrap();
        assert_eq!(s.wire_paint()[3], Paint::Picked(WireColour::Blue));
        // Recolouring replaces the pick rather than adding a second one.
        s.set_net_colour(3, Some(WireColour::Red));
        assert_eq!(s.colours.len(), 1);
        s.set_net_colour(1, None);
        assert!(s.colours.is_empty());
    }

    #[test]
    fn crossing_wires_hop_but_joined_ones_do_not() {
        let mut s = Schematic::default();
        s.add_path(&[[0, 0], [20, 0]]).unwrap();
        s.add_path(&[[10, -10], [10, 10]]).unwrap();
        assert_eq!(
            s.crossings(),
            vec![Crossing {
                at: [10, 0],
                over: 0
            }]
        );
        // A T (one wire ends on the other) is a connection, not a crossing.
        s.add_path(&[[5, 0], [5, 10]]).unwrap();
        assert_eq!(s.crossings().len(), 1);
        assert!(s.junctions.contains(&[5, 0]), "the T gets a dot");
        // A dot on the crossing joins them.
        s.junctions.insert([10, 0]);
        assert!(s.crossings().is_empty());
        let nets = s.wire_nets();
        assert_eq!(nets[0], nets[1]);
    }

    #[test]
    fn trace_follows_power_symbols_and_labels_but_stops_at_unjoined_crossings() {
        let mut s = Schematic::default();
        s.place("R_0805", [24, 0]).unwrap();
        s.place("GND", [0, 0]).unwrap();
        s.place("GND", [0, 20]).unwrap();
        s.wire([0, 0], [20, 0]);
        s.wire([10, -5], [10, 5]);
        s.wire([0, 20], [20, 20]);
        s.labels.insert([20, 20], "RETURN".into());
        s.labels.insert([30, 20], "RETURN".into());

        let expected = BTreeSet::from([[0, 0], [20, 0], [0, 20], [20, 20], [30, 20]]);
        assert_eq!(s.trace_net([20, 0]), expected);
        assert_eq!(s.trace_net([30, 20]), expected);
        assert_eq!(
            s.trace_net([10, -5]),
            BTreeSet::from([[10, -5], [10, 5]])
        );
        assert!(s.trace_net([10, 0]).is_empty());
        assert_eq!(s.trace_net([28, 0]), BTreeSet::from([[28, 0]]));

        s.junctions.insert([10, 0]);
        assert_eq!(
            s.trace_net([20, 0]),
            expected
                .into_iter()
                .chain([[10, -5], [10, 0], [10, 5]])
                .collect()
        );
    }

    #[test]
    fn every_join_gets_a_dot_but_crossings_and_corners_do_not() {
        let mut s = Schematic::default();
        s.wires.push([[0, 0], [20, 0]]);
        // A T made without the wire tool (no junction stored).
        s.wires.push([[10, 0], [10, 10]]);
        // A crossing.
        s.wires.push([[15, -5], [15, 5]]);
        // A plain corner.
        s.wires.push([[20, 0], [20, 10]]);
        assert_eq!(s.connection_dots(), BTreeSet::from([[10, 0]]));
        let nets = s.wire_nets();
        assert_eq!(nets[0], nets[1], "the T is joined, so it must show a dot");
        assert_ne!(nets[0], nets[2], "the crossing isn't, so it hops instead");
    }

    #[test]
    fn crossings_and_dots_match_real_net_graph_for_legacy_connection_markers() {
        let check_crossing = |s: &Schematic, at: Point, joined: bool| {
            assert_eq!(s.unjoined_crossing_at(at), !joined);
            assert_eq!(s.crossings().iter().any(|c| c.at == at), !joined);
            assert_eq!(s.connection_dots().contains(&at), joined);
            let nets = s.wire_nets();
            assert_eq!(nets[0] == nets[1], joined);
        };
        let mut base = Schematic::default();
        base.wire([-10, 0], [10, 0]);
        base.wire([0, -10], [0, 10]);
        check_crossing(&base, [0, 0], false);
        let mut label = base.clone();
        label.labels.insert([0, 0], "SIGNAL".into());
        check_crossing(&label, [0, 0], true);
        let mut rail = base.clone();
        rail.place("GND", [0, 0]).unwrap();
        check_crossing(&rail, [0, 0], true);
        let mut endpoint = base.clone();
        endpoint.wires.push([[0, 0], [5, 0]]);
        check_crossing(&endpoint, [0, 0], true);
        let mut pin = Schematic::default();
        pin.place("R_0805", [0, 0]).unwrap();
        let at = pin.symbols[0].pin_at(&pin.symbols[0].pins()[0]);
        pin.wire([at[0]-2, at[1]], [at[0]+2, at[1]]);
        pin.wire([at[0], at[1]-2], [at[0], at[1]+2]);
        check_crossing(&pin, at, true);
    }

    #[test]
    fn paths_must_be_square() {
        let mut s = Schematic::default();
        assert!(s.add_path(&[[0, 0], [3, 4]]).is_err());
        assert!(s.add_path(&[[0, 0]]).is_err());
        assert_eq!(elbow([0, 0], [5, 7], false), [5, 0]);
        assert_eq!(elbow([0, 0], [5, 7], true), [0, 7]);
    }
}
