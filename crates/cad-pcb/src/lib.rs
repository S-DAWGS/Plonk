//! Printed circuit boards: the shared model for Plonk's electronics tools.
//!
//! One [`Pcb`] holds everything about a board: its outline and thickness, the
//! parts on it ([`Footprint`]s with their [`Pad`]s), the [`Net`]s that say which
//! pads connect, and the copper drawn so far ([`Track`]s and [`Via`]s).
//!
//! Who uses it:
//! - `kicad`: reads and writes KiCad's `.kicad_pcb` files.
//! - the 3D board, enclosure and heat tools.
//! - the schematic editor, which produces a [`Netlist`].
//! - routing and the design-rule check, which add tracks and vias.
//!
//! Units are millimetres and degrees. Board coordinates have X to the right and
//! **Y up** (KiCad's files have Y down; `kicad` converts). Angles turn
//! counter-clockwise.
pub mod kicad;
pub mod library;
pub mod references;
pub mod trace_width;
mod sexpr;

pub type Xy = [f64; 2];

/// Which face of the board.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Side {
    #[default]
    Top,
    Bottom,
}

/// One piece of the board outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Line {
        a: Xy,
        b: Xy,
    },
    /// Through three points, like KiCad.
    Arc {
        start: Xy,
        mid: Xy,
        end: Xy,
    },
    Circle {
        centre: Xy,
        radius: f64,
    },
}

/// A net's number: an index into [`Pcb::nets`]. Net 0 means "not connected".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NetId(pub usize);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Net {
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadShape {
    Rect,
    Circle,
    Oval,
    RoundRect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadKind {
    /// Surface mount: copper on the footprint's side only.
    Smd,
    /// Plated hole through the board: copper on both sides.
    ThroughHole,
    /// Bare hole, no copper: mounting holes.
    Hole,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pad {
    /// "1", "2", "A3"…: what the schematic pins refer to.
    pub number: String,
    pub kind: PadKind,
    pub shape: PadShape,
    /// Centre in the footprint's own coordinates.
    pub at: Xy,
    /// Turn relative to the footprint.
    pub rotation_deg: f64,
    pub size: Xy,
    pub drill: Option<f64>,
    pub net: NetId,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Footprint {
    pub(crate) source: Vec<kicad::Slot>,
    /// "U1", "J2", "R5".
    pub reference: String,
    /// "ESP32-C3", "10k".
    pub value: String,
    /// What the part does in this project ("Fixer pump"), or empty. Kept in
    /// KiCad files as a "Used for" property.
    pub purpose: String,
    /// The LCSC part number for assembly, or empty.
    pub lcsc: String,
    /// KiCad library and name, "Connector_USB:USB_C_Receptacle_GCT_USB4105".
    pub lib_id: String,
    pub at: Xy,
    pub rotation_deg: f64,
    pub side: Side,
    /// The keep-out rectangle around the part, in its own coordinates.
    pub courtyard: Option<(Xy, Xy)>,
    /// How tall the part stands off the board (mm).
    pub height_mm: f64,
    pub pads: Vec<Pad>,
}

impl Footprint {
    /// A point in the footprint's own coordinates, on the board.
    pub fn to_board(&self, local: Xy) -> Xy {
        let (s, c) = self.rotation_deg.to_radians().sin_cos();
        [
            self.at[0] + c * local[0] - s * local[1],
            self.at[1] + s * local[0] + c * local[1],
        ]
    }

    pub fn pad_position(&self, pad: &Pad) -> Xy {
        self.to_board(pad.at)
    }

    /// The pad numbered `number`.
    pub fn pad(&self, number: &str) -> Option<&Pad> {
        self.pads.iter().find(|p| p.number == number)
    }

    /// The courtyard (or, without one, the pads) as a board-space box.
    pub fn bounds(&self) -> Option<(Xy, Xy)> {
        let local: Vec<Xy> = match self.courtyard {
            Some((lo, hi)) => vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]],
            None => self
                .pads
                .iter()
                .flat_map(|p| {
                    let [w, h] = [p.size[0] * 0.5, p.size[1] * 0.5];
                    [[p.at[0] - w, p.at[1] - h], [p.at[0] + w, p.at[1] + h]]
                })
                .collect(),
        };
        bounds_of(local.into_iter().map(|p| self.to_board(p)))
    }
}

/// Minimum spacing between two component courtyards, measured between their
/// board-space axis-aligned bounds. Overlapping courtyards have a zero gap.
#[derive(Clone, Debug, PartialEq)]
pub struct CourtyardGap {
    pub first: String,
    pub second: String,
    pub gap_mm: f64,
    pub first_point: Xy,
    pub second_point: Xy,
}

/// A copper line on one side of the board.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Track {
    pub side: Side,
    pub start: Xy,
    pub end: Xy,
    pub width: f64,
    pub net: NetId,
}

/// A plated hole joining the copper on both sides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Via {
    pub at: Xy,
    pub diameter: f64,
    pub drill: f64,
    pub net: NetId,
}

/// Manufacturing limits. The defaults suit cheap hobby fabs (JLCPCB, PCBWay
/// standard two-layer service), with a little margin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    /// Smallest gap between copper of different nets.
    pub clearance: f64,
    pub track_width: f64,
    pub via_diameter: f64,
    pub via_drill: f64,
    /// Copper kept this far from the board edge.
    pub edge_clearance: f64,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            clearance: 0.2,
            track_width: 0.25,
            via_diameter: 0.6,
            via_drill: 0.3,
            edge_clearance: 0.3,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pcb {
    pub(crate) source: kicad::BoardSource,
    pub outline: Vec<Edge>,
    pub thickness_mm: f64,
    /// Net 0 is always the unconnected net, named "".
    pub nets: Vec<Net>,
    pub footprints: Vec<Footprint>,
    pub tracks: Vec<Track>,
    pub vias: Vec<Via>,
    pub rules: Rules,
}

impl Pcb {
    /// The same board, ignoring how the KiCad file it came from was laid out.
    pub fn same_design(&self, other: &Pcb) -> bool {
        self.outline == other.outline
            && self.thickness_mm == other.thickness_mm
            && self.nets == other.nets
            && self.footprints == other.footprints
            && self.tracks == other.tracks
            && self.vias == other.vias
            && self.rules == other.rules
    }
}

impl Default for Pcb {
    fn default() -> Self {
        Self {
            outline: Vec::new(),
            thickness_mm: 1.6,
            nets: vec![Net {
                name: String::new(),
            }],
            footprints: Vec::new(),
            tracks: Vec::new(),
            vias: Vec::new(),
            rules: Rules::default(),
            source: kicad::BoardSource::default(),
        }
    }
}

/// Which pads each net joins, by part reference and pad number. This is what a
/// schematic boils down to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Netlist {
    pub nets: Vec<(String, Vec<(String, String)>)>,
}

impl Pcb {
    /// Component pairs whose courtyard gap is below `minimum_mm`, nearest first.
    /// Footprints without a courtyard are skipped. Rotated courtyards are
    /// compared using their board-space bounding boxes.
    pub fn courtyard_gaps_below(&self, minimum_mm: f64) -> Vec<CourtyardGap> {
        if !minimum_mm.is_finite() || minimum_mm < 0. {
            return Vec::new();
        }
        let mut gaps = Vec::new();
        for (i, first) in self.footprints.iter().enumerate() {
            let Some(a) = first.bounds().filter(|_| first.courtyard.is_some()) else {
                continue;
            };
            for second in &self.footprints[i + 1..] {
                let Some(b) = second.bounds().filter(|_| second.courtyard.is_some()) else {
                    continue;
                };
                let mut pa = [0.; 2];
                let mut pb = [0.; 2];
                for axis in 0..2 {
                    if a.1[axis] < b.0[axis] {
                        pa[axis] = a.1[axis];
                        pb[axis] = b.0[axis];
                    } else if b.1[axis] < a.0[axis] {
                        pa[axis] = a.0[axis];
                        pb[axis] = b.1[axis];
                    } else {
                        let overlap_mid =
                            (a.0[axis].max(b.0[axis]) + a.1[axis].min(b.1[axis])) * 0.5;
                        pa[axis] = overlap_mid;
                        pb[axis] = overlap_mid;
                    }
                }
                let gap_mm = (pa[0] - pb[0]).hypot(pa[1] - pb[1]);
                if gap_mm < minimum_mm {
                    gaps.push(CourtyardGap {
                        first: first.reference.clone(),
                        second: second.reference.clone(),
                        gap_mm,
                        first_point: pa,
                        second_point: pb,
                    });
                }
            }
        }
        gaps.sort_by(|a, b| a.gap_mm.total_cmp(&b.gap_mm));
        gaps
    }

    /// A rectangular board with its lower-left corner at the origin.
    pub fn rectangle(width: f64, height: f64) -> Self {
        let corners = [[0., 0.], [width, 0.], [width, height], [0., height]];
        Self {
            outline: (0..4)
                .map(|i| Edge::Line {
                    a: corners[i],
                    b: corners[(i + 1) % 4],
                })
                .collect(),
            ..Self::default()
        }
    }

    /// The net called `name`, added if it's new.
    pub fn net(&mut self, name: &str) -> NetId {
        if name.is_empty() {
            return NetId(0);
        }
        if let Some(i) = self.nets.iter().position(|n| n.name == name) {
            return NetId(i);
        }
        self.nets.push(Net { name: name.into() });
        NetId(self.nets.len() - 1)
    }

    pub fn net_name(&self, net: NetId) -> &str {
        self.nets.get(net.0).map_or("", |n| &n.name)
    }

    pub fn footprint(&self, reference: &str) -> Option<&Footprint> {
        self.footprints.iter().find(|f| f.reference == reference)
    }

    /// Give every pad the net the netlist says. Pads it doesn't mention lose
    /// their net. Pads sharing a number (a USB socket's two shield tabs, both
    /// "S1") all get it. Returns the (reference, pad) pairs it couldn't find.
    pub fn apply_netlist(&mut self, netlist: &Netlist) -> Vec<(String, String)> {
        for pad in self.footprints.iter_mut().flat_map(|f| f.pads.iter_mut()) {
            pad.net = NetId(0);
        }
        let mut missing = Vec::new();
        for (name, pins) in &netlist.nets {
            let id = self.net(name);
            for (reference, number) in pins {
                let mut found = false;
                for pad in self
                    .footprints
                    .iter_mut()
                    .filter(|f| &f.reference == reference)
                    .flat_map(|f| f.pads.iter_mut())
                    .filter(|p| &p.number == number)
                {
                    pad.net = id;
                    found = true;
                }
                if !found {
                    missing.push((reference.clone(), number.clone()));
                }
            }
        }
        missing
    }

    /// Every pad on a net, with where it is on the board.
    pub fn pads_on(&self, net: NetId) -> Vec<(&Footprint, &Pad, Xy)> {
        self.footprints
            .iter()
            .flat_map(|f| f.pads.iter().map(move |p| (f, p, f.pad_position(p))))
            .filter(|(_, p, _)| p.net == net && net != NetId(0))
            .collect()
    }

    /// Bare holes for screws, and plated ones from mounting-hole footprints.
    pub fn mounting_holes(&self) -> Vec<(Xy, f64)> {
        self.footprints
            .iter()
            .flat_map(|f| {
                let mounting = f.lib_id.starts_with("MountingHole");
                f.pads
                    .iter()
                    .filter(move |p| p.kind == PadKind::Hole || mounting)
                    .filter_map(move |p| Some((f.pad_position(p), p.drill?)))
            })
            .collect()
    }

    /// Points along the outline, arcs and circles split into short straight
    /// pieces, as closed loops.
    pub fn outline_loops(&self) -> Vec<Vec<Xy>> {
        let mut pieces: Vec<Vec<Xy>> = Vec::new();
        let mut loops = Vec::new();
        for edge in &self.outline {
            match *edge {
                Edge::Circle { centre, radius } => loops.push(
                    (0..64)
                        .map(|k| {
                            let t = k as f64 / 64. * std::f64::consts::TAU;
                            [centre[0] + radius * t.cos(), centre[1] + radius * t.sin()]
                        })
                        .collect(),
                ),
                Edge::Line { a, b } => pieces.push(vec![a, b]),
                Edge::Arc { start, mid, end } => pieces.push(arc_points(start, mid, end)),
            }
        }
        // Chain the pieces end to start; KiCad doesn't promise any order.
        while let Some(mut chain) = pieces.pop() {
            loop {
                let tail = *chain.last().unwrap();
                let next = pieces
                    .iter()
                    .position(|p| close(p[0], tail) || close(*p.last().unwrap(), tail));
                let Some(i) = next else { break };
                let mut piece = pieces.swap_remove(i);
                if !close(piece[0], tail) {
                    piece.reverse();
                }
                chain.extend(piece.into_iter().skip(1));
            }
            if chain.len() > 2 && close(chain[0], *chain.last().unwrap()) {
                chain.pop();
            }
            loops.push(chain);
        }
        loops
    }

    /// The outline's box.
    pub fn bounds(&self) -> Option<(Xy, Xy)> {
        bounds_of(self.outline_loops().into_iter().flatten())
    }
}

fn close(a: Xy, b: Xy) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-4
}

fn bounds_of(points: impl Iterator<Item = Xy>) -> Option<(Xy, Xy)> {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in points {
        for i in 0..2 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    lo[0].is_finite().then_some((lo, hi))
}

/// The circle through three points, sampled from `start` through `mid` to `end`.
pub fn arc_points(start: Xy, mid: Xy, end: Xy) -> Vec<Xy> {
    let (ax, ay, bx, by, cx, cy) = (start[0], start[1], mid[0], mid[1], end[0], end[1]);
    let d = 2. * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() < 1e-12 {
        return vec![start, end];
    }
    let sq = |x: f64, y: f64| x * x + y * y;
    let ux = (sq(ax, ay) * (by - cy) + sq(bx, by) * (cy - ay) + sq(cx, cy) * (ay - by)) / d;
    let uy = (sq(ax, ay) * (cx - bx) + sq(bx, by) * (ax - cx) + sq(cx, cy) * (bx - ax)) / d;
    let r = (ax - ux).hypot(ay - uy);
    let angle = |x: f64, y: f64| (y - uy).atan2(x - ux);
    let (a0, am, a1) = (angle(ax, ay), angle(bx, by), angle(cx, cy));
    let tau = std::f64::consts::TAU;
    // Go the way round that passes the middle point.
    let ccw = |from: f64, to: f64| (to - from).rem_euclid(tau);
    let sweep = if ccw(a0, am) < ccw(a0, a1) {
        ccw(a0, a1)
    } else {
        ccw(a0, a1) - tau
    };
    let steps = ((sweep.abs() / tau * 64.).ceil() as usize).max(2);
    (0..=steps)
        .map(|k| {
            let t = a0 + sweep * k as f64 / steps as f64;
            [ux + r * t.cos(), uy + r * t.sin()]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resistor(reference: &str, at: Xy, rotation_deg: f64) -> Footprint {
        library::part("R_0805", reference, at, rotation_deg).unwrap()
    }

    #[test]
    fn pads_turn_with_their_part() {
        let r = resistor("R1", [10., 5.], 90.);
        let one = r.pad_position(r.pad("1").unwrap());
        // Pad 1 sits left of centre; turned a quarter, it ends up below.
        assert!((one[0] - 10.).abs() < 1e-9 && one[1] < 5., "{one:?}");
        let (lo, hi) = r.bounds().unwrap();
        assert!(hi[1] - lo[1] > hi[0] - lo[0], "turned: taller than wide");
    }

    #[test]
    fn courtyard_spacing_finds_separated_touching_and_overlapping_parts() {
        let mut pcb = Pcb::rectangle(30., 20.);
        let mut first = resistor("R1", [5., 5.], 0.);
        first.courtyard = Some(([-1., -1.], [1., 1.]));
        let mut separated = resistor("R2", [7.5, 5.], 0.);
        separated.courtyard = first.courtyard;
        let mut touching = resistor("R3", [9., 5.], 0.);
        touching.courtyard = first.courtyard;
        let mut overlapping = resistor("R4", [6., 5.], 0.);
        overlapping.courtyard = first.courtyard;
        pcb.footprints = vec![first, separated, touching, overlapping];

        let gaps = pcb.courtyard_gaps_below(2.1);
        assert_eq!(
            gaps.iter()
                .find(|g| g.first == "R1" && g.second == "R2")
                .unwrap()
                .gap_mm,
            0.5
        );
        assert_eq!(
            gaps.iter()
                .find(|g| g.first == "R1" && g.second == "R3")
                .unwrap()
                .gap_mm,
            2.
        );
        assert_eq!(
            gaps.iter()
                .find(|g| g.first == "R1" && g.second == "R4")
                .unwrap()
                .gap_mm,
            0.
        );
        assert_eq!(gaps.first().unwrap().gap_mm, 0.);
        assert!(pcb.courtyard_gaps_below(2.).iter().all(|g| g.gap_mm < 2.));
    }

    #[test]
    fn courtyard_spacing_skips_missing_courtyards_and_bad_thresholds() {
        let mut pcb = Pcb::rectangle(30., 20.);
        let mut first = resistor("R1", [5., 5.], 0.);
        first.courtyard = Some(([-1., -1.], [1., 1.]));
        let mut second = resistor("R2", [5., 5.], 0.);
        second.courtyard = None;
        pcb.footprints = vec![first, second];
        assert!(pcb.courtyard_gaps_below(1.).is_empty());
        assert!(pcb.courtyard_gaps_below(f64::NAN).is_empty());
        assert!(pcb.courtyard_gaps_below(-1.).is_empty());
    }

    #[test]
    fn a_netlist_wires_the_pads() {
        let mut pcb = Pcb::rectangle(30., 20.);
        pcb.footprints.push(resistor("R1", [10., 10.], 0.));
        pcb.footprints.push(resistor("R2", [20., 10.], 0.));
        let netlist = Netlist {
            nets: vec![
                (
                    "GND".into(),
                    vec![("R1".into(), "2".into()), ("R2".into(), "1".into())],
                ),
                (
                    "VCC".into(),
                    vec![("R1".into(), "1".into()), ("R9".into(), "1".into())],
                ),
            ],
        };
        let missing = pcb.apply_netlist(&netlist);
        assert_eq!(missing, [("R9".to_string(), "1".to_string())]);
        let gnd = pcb.net("GND");
        assert_eq!(pcb.pads_on(gnd).len(), 2);
        assert_eq!(pcb.net_name(gnd), "GND");
        assert_eq!(pcb.footprint("R2").unwrap().pad("2").unwrap().net, NetId(0));
        // Both of a USB-C socket's "S1" shield tabs join the net.
        pcb.footprints
            .push(library::part("USB_C_Power", "J1", [5., 5.], 0.).unwrap());
        pcb.apply_netlist(&Netlist {
            nets: vec![("SHIELD".into(), vec![("J1".into(), "S1".into())])],
        });
        let shield = pcb.net("SHIELD");
        assert_eq!(pcb.pads_on(shield).len(), 2);
    }

    #[test]
    fn outlines_chain_into_loops_whatever_the_order() {
        let mut pcb = Pcb::rectangle(40., 30.);
        pcb.outline.swap(0, 2);
        if let Edge::Line { a, b } = &mut pcb.outline[1] {
            std::mem::swap(a, b);
        }
        let loops = pcb.outline_loops();
        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0].len(), 4);
        assert_eq!(pcb.bounds(), Some(([0., 0.], [40., 30.])));
        // A rounded corner: a quarter arc through its middle.
        let arc = arc_points([0., 1.], [1. - 0.5f64.sqrt(), 1. - 0.5f64.sqrt()], [1., 0.]);
        assert!(arc
            .iter()
            .all(|p| ((p[0] - 1.).hypot(p[1] - 1.) - 1.).abs() < 1e-9));
        assert!(arc.iter().all(|p| p[0] <= 1. + 1e-9 && p[1] <= 1. + 1e-9));
    }
}
