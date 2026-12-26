//! Reading and writing KiCad `.kicad_pcb` files (KiCad 6 to 10).
//!
//! KiCad's Y axis points down the screen; ours points up. Every point is
//! flipped on the way in and out. Angles need no change: a part turned
//! counter-clockwise on screen is turned counter-clockwise either way.
//!
//! Read: the board outline (Edge.Cuts), thickness, nets, footprints with pads
//! and courtyards, and top/bottom tracks and vias. Other board items and
//! footprint children are kept as source text.
use crate::library::height_for;
use crate::sexpr::{num, parse_spanned, write as write_sexp, Sexp, MAX_DEPTH};
use crate::{
    arc_points, Edge, Footprint, NetId, Pad, PadKind, PadShape, Pcb, Side, Track, Via, Xy,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
    sync::Arc,
};

/// KiCad 6's first release. Older files use another format.
const OLDEST: u64 = 20211014;
/// KiCad 8's format: every newer KiCad opens it and upgrades it.
const WRITTEN: u64 = 20240108;

/// KiCad 10 stores net names directly on the items that use them.
const NAMED_NETS: u64 = 20260206;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BoardSource {
    layout: Vec<Slot>,
    version: u64,
    net_numbers: HashMap<NetId, u64>,
    raw_ids: HashSet<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Slot {
    Generated(&'static str, usize),
    Raw(Arc<str>),
    Replaces(&'static str, Arc<str>),
}

impl Slot {
    fn keep_ids(&self, item: &Sexp, ids: &mut HashSet<Arc<str>>) {
        if matches!(self, Self::Generated(..)) {
            return;
        }
        collect_ids(item, ids);
    }
}

fn raw(source: &str) -> Slot {
    Slot::Raw(source.into())
}

fn collect_ids(item: &Sexp, ids: &mut HashSet<Arc<str>>) {
    if matches!(item.head(), Some("uuid" | "tstamp")) {
        if let Some(id) = item.arg(0) {
            ids.insert(id.into());
        }
    }
    for child in item.rest() {
        collect_ids(child, ids);
    }
}

/// Put generated nodes back in their original slots. Extra nodes of a kind
/// go after its last slot, or at the end if that kind is new to the file.
fn in_source_order(
    items: Vec<Sexp>,
    layout: &[Slot],
    key: impl Fn(&Sexp) -> &'static str,
) -> Vec<Sexp> {
    if layout.is_empty() {
        return items;
    }
    let mut positions: HashMap<&'static str, VecDeque<usize>> = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        positions.entry(key(item)).or_default().push_back(i);
    }
    let mut remaining = HashMap::new();
    for slot in layout {
        if let Slot::Generated(kind, _) = slot {
            *remaining.entry(*kind).or_insert(0) += 1;
        }
    }
    let mut items: Vec<_> = items.into_iter().map(Some).collect();
    let mut out = Vec::new();
    for slot in layout {
        match slot {
            Slot::Raw(text) => out.push(Sexp::Raw(text.clone())),
            Slot::Replaces(kind, text) => {
                if let Some(indices) = positions.remove(kind) {
                    for i in indices {
                        items[i] = None;
                    }
                }
                out.push(Sexp::Raw(text.clone()));
            }
            Slot::Generated(kind, count) => {
                let left = remaining.get_mut(kind).unwrap();
                *left -= 1;
                if let Some(indices) = positions.get_mut(kind) {
                    let count = if *left == 0 { indices.len() } else { *count };
                    for _ in 0..count.min(indices.len()) {
                        out.extend(items[indices.pop_front().unwrap()].take());
                    }
                }
            }
        }
    }
    out.extend(items.into_iter().flatten());
    out
}

/// A board read from KiCad, and notes about what Plonk can show or edit.
#[derive(Debug)]
pub struct Import {
    pub pcb: Pcb,
    pub notes: Vec<String>,
    /// The board rewritten with unique references, when any had to change.
    pub repaired_text: Option<String>,
}

fn xy(s: &Sexp) -> Option<Xy> {
    let n = s.numbers();
    Some([*n.first()?, -*n.get(1)?])
}

fn point(parent: &Sexp, head: &str) -> Option<Xy> {
    xy(parent.get(head)?)
}

fn layer(s: &Sexp) -> Option<&str> {
    s.get("layer")?.arg(0)
}

/// Read a `.kicad_pcb` file.
pub fn read(text: &str) -> Result<Import, String> {
    let mut top = Vec::new();
    let mut children = Vec::new();
    let root = parse_spanned(text, MAX_DEPTH, |depth, span| match depth {
        1 => top.push(span),
        2 => children.push(span),
        _ => {}
    })?;
    if root.head() != Some("kicad_pcb") {
        return Err("This isn't a KiCad board file.".into());
    }
    let version = root
        .get("version")
        .and_then(Sexp::number_child)
        .unwrap_or(0.) as u64;
    if version < OLDEST {
        return Err(
            "This board is from KiCad 5 or older. Open it in KiCad and save it once to update it."
                .into(),
        );
    }
    let mut pcb = Pcb::default();
    pcb.source.version = version;
    let mut notes = Vec::new();
    if let Some(t) = root.get("general").and_then(|g| g.get("thickness")) {
        pcb.thickness_mm = t.numbers().first().copied().unwrap_or(1.6);
    }
    // File net numbers to ours. KiCad 10 may name nets without a number.
    let mut nets: HashMap<String, NetId> = HashMap::new();
    for n in root.all("net") {
        if let (Some(number), Some(name)) = (n.arg(0), n.arg(1)) {
            let id = pcb.net(name);
            nets.insert(number.into(), id);
            if let Ok(number) = number.parse() {
                pcb.source.net_numbers.insert(id, number);
            }
        }
    }
    let mut net_of = |pcb: &mut Pcb, s: &Sexp| -> NetId {
        let Some(n) = s.get("net") else {
            return NetId(0);
        };
        match (n.arg(0), n.arg(1)) {
            (_, Some(name)) => pcb.net(name),
            (Some(name), None) if matches!(n.rest().first(), Some(Sexp::Str(_))) => pcb.net(name),
            (Some(only), None) => match nets.get(only) {
                Some(&id) => id,
                // A bare name, or a number we haven't seen.
                None if only.parse::<u64>().is_err() => pcb.net(only),
                None => NetId(0),
            },
            _ => NetId(0),
        }
    };
    let (mut inner, mut zones, mut skipped_edges) = (0, 0, 0);
    for (item, span) in root.rest().iter().zip(top.into_iter().skip(1)) {
        let source = &text[span.clone()];
        let slot = match item.head() {
            Some("version" | "generator" | "generator_version" | "general" | "net") => {
                Slot::Generated(board_key(item), 1)
            }
            Some("paper" | "layers" | "setup") => Slot::Replaces(board_key(item), source.into()),
            Some("gr_line" | "gr_arc" | "gr_circle" | "gr_rect" | "gr_poly")
                if layer(item) == Some("Edge.Cuts") =>
            {
                let before = pcb.outline.len();
                if outline(item, &mut pcb.outline) {
                    Slot::Generated("edge", pcb.outline.len() - before)
                } else {
                    skipped_edges += 1;
                    raw(source)
                }
            }
            Some("footprint" | "module") => {
                let start =
                    children.partition_point(|child: &Range<usize>| child.start < span.start);
                let end = children.partition_point(|child| child.start < span.end);
                let fp = footprint(item, &mut pcb, &mut net_of, text, &children[start..end]);
                pcb.footprints.push(fp);
                Slot::Generated("footprint", 1)
            }
            Some("segment" | "arc") => {
                let side = match layer(item) {
                    Some("F.Cu") => Side::Top,
                    Some("B.Cu") => Side::Bottom,
                    _ => {
                        inner += 1;
                        collect_ids(item, &mut pcb.source.raw_ids);
                        pcb.source.layout.push(raw(source));
                        continue;
                    }
                };
                let width = item
                    .get("width")
                    .and_then(Sexp::number_child)
                    .unwrap_or(0.25);
                let net = net_of(&mut pcb, item);
                let (Some(start), Some(end)) = (point(item, "start"), point(item, "end")) else {
                    collect_ids(item, &mut pcb.source.raw_ids);
                    pcb.source.layout.push(raw(source));
                    continue;
                };
                let path = match point(item, "mid") {
                    Some(mid) if item.head() == Some("arc") => arc_points(start, mid, end),
                    _ => vec![start, end],
                };
                for w in path.windows(2) {
                    pcb.tracks.push(Track {
                        side,
                        start: w[0],
                        end: w[1],
                        width,
                        net,
                    });
                }
                Slot::Generated("segment", path.len().saturating_sub(1))
            }
            Some("via") => {
                let Some(at) = point(item, "at") else {
                    collect_ids(item, &mut pcb.source.raw_ids);
                    pcb.source.layout.push(raw(source));
                    continue;
                };
                let size = |head| item.get(head).and_then(Sexp::number_child);
                let net = net_of(&mut pcb, item);
                pcb.vias.push(Via {
                    at,
                    diameter: size("size").unwrap_or(0.6),
                    drill: size("drill").unwrap_or(0.3),
                    net,
                });
                Slot::Generated("via", 1)
            }
            Some("zone") => {
                zones += 1;
                raw(source)
            }
            _ => raw(source),
        };
        slot.keep_ids(item, &mut pcb.source.raw_ids);
        pcb.source.layout.push(slot);
    }
    if inner > 0 {
        notes.push(format!(
            "{inner} track pieces on inner layers are kept for KiCad. Plonk only edits outer-layer tracks."
        ));
    }
    if zones > 0 {
        notes.push(format!(
            "{zones} copper pours are kept for KiCad. Plonk does not show or refill them."
        ));
    }
    if skipped_edges > 0 {
        notes.push(format!(
            "{skipped_edges} board-edge shapes couldn't be read."
        ));
    }
    if pcb.outline.is_empty() {
        notes.push("The board has no outline (Edge.Cuts).".into());
    }
    let renamed = crate::references::repair(
        pcb.footprints
            .iter_mut()
            .map(|fp| (&mut fp.reference, reference_prefix(&fp.lib_id))),
    );
    let repaired_text = renamed.is_some().then(|| write(&pcb));
    if let Some(note) = renamed {
        notes.insert(0, note);
    }
    Ok(Import {
        pcb,
        notes,
        repaired_text,
    })
}

fn reference_prefix(lib_id: &str) -> &'static str {
    let name = lib_id.rsplit(':').next().unwrap_or(lib_id);
    match name.split('_').next().unwrap_or(name) {
        "R" => "R",
        "C" | "CP" => "C",
        "L" => "L",
        "D" | "LED" => "D",
        "Q" => "Q",
        "SW" | "Button" => "SW",
        "F" | "Fuse" => "F",
        "J" | "JST" | "USB" | "BarrelJack" | "PinHeader" | "PinSocket" | "TerminalBlock" => "J",
        "MountingHole" => "H",
        _ => "U",
    }
}

impl Sexp {
    /// The first number in a list: `0.25` for `(width 0.25)`.
    fn number_child(&self) -> Option<f64> {
        self.numbers().first().copied()
    }
}

/// Add an Edge.Cuts shape to the outline. False if it couldn't be read.
fn outline(item: &Sexp, out: &mut Vec<Edge>) -> bool {
    match item.head() {
        Some("gr_line") => match (point(item, "start"), point(item, "end")) {
            (Some(a), Some(b)) => out.push(Edge::Line { a, b }),
            _ => return false,
        },
        Some("gr_arc") => match (point(item, "start"), point(item, "mid"), point(item, "end")) {
            (Some(start), Some(mid), Some(end)) => out.push(Edge::Arc { start, mid, end }),
            _ => return false,
        },
        Some("gr_circle") => match (point(item, "center"), point(item, "end")) {
            (Some(centre), Some(end)) => out.push(Edge::Circle {
                centre,
                radius: (end[0] - centre[0]).hypot(end[1] - centre[1]),
            }),
            _ => return false,
        },
        Some("gr_rect") => match (point(item, "start"), point(item, "end")) {
            (Some(a), Some(b)) => {
                let c = [a, [b[0], a[1]], b, [a[0], b[1]]];
                for i in 0..4 {
                    out.push(Edge::Line {
                        a: c[i],
                        b: c[(i + 1) % 4],
                    });
                }
            }
            _ => return false,
        },
        Some("gr_poly") => {
            let points: Vec<Xy> = item
                .get("pts")
                .map(|p| p.all("xy").filter_map(xy).collect())
                .unwrap_or_default();
            if points.len() < 3 {
                return false;
            }
            for i in 0..points.len() {
                out.push(Edge::Line {
                    a: points[i],
                    b: points[(i + 1) % points.len()],
                });
            }
        }
        _ => return false,
    }
    true
}

fn footprint(
    item: &Sexp,
    pcb: &mut Pcb,
    net_of: &mut impl FnMut(&mut Pcb, &Sexp) -> NetId,
    text: &str,
    spans: &[Range<usize>],
) -> Footprint {
    let at = item.get("at");
    let place = at.and_then(xy).unwrap_or([0., 0.]);
    let rotation = at.and_then(|a| a.numbers().get(2).copied()).unwrap_or(0.);
    let side = if layer(item) == Some("B.Cu") {
        Side::Bottom
    } else {
        Side::Top
    };
    // KiCad 8+: (property "Reference" "U1"); KiCad 6–7: (fp_text reference "U1").
    let property = |name: &str| {
        item.all("property")
            .find(|p| p.arg(0) == Some(name))
            .and_then(|p| p.arg(1))
    };
    let field = |name: &str, old: &str| {
        property(name)
            .or_else(|| {
                item.all("fp_text")
                    .find(|t| old == t.arg(0).unwrap_or("") && !old.is_empty())
                    .and_then(|t| t.arg(1))
            })
            .unwrap_or("")
            .to_string()
    };
    let lib_id = item.arg(0).unwrap_or("").to_string();
    // Courtyard: every point drawn on the courtyard layer.
    let mut corners: Vec<Xy> = Vec::new();
    for shape in item.rest() {
        if !matches!(layer(shape), Some("F.CrtYd" | "B.CrtYd")) {
            continue;
        }
        match shape.head() {
            Some("fp_circle") => {
                if let (Some(c), Some(e)) = (point(shape, "center"), point(shape, "end")) {
                    let r = (e[0] - c[0]).hypot(e[1] - c[1]);
                    corners.extend([[c[0] - r, c[1] - r], [c[0] + r, c[1] + r]]);
                }
            }
            Some("fp_poly") => {
                if let Some(pts) = shape.get("pts") {
                    corners.extend(pts.all("xy").filter_map(xy));
                }
            }
            _ => corners.extend(
                ["start", "mid", "end"]
                    .iter()
                    .filter_map(|h| point(shape, h)),
            ),
        }
    }
    let courtyard = (!corners.is_empty()).then(|| {
        let lo = [0, 1].map(|i| corners.iter().map(|c| c[i]).fold(f64::INFINITY, f64::min));
        let hi = [0, 1].map(|i| {
            corners
                .iter()
                .map(|c| c[i])
                .fold(f64::NEG_INFINITY, f64::max)
        });
        (lo, hi)
    });
    let pads = item
        .all("pad")
        .map(|p| {
            let kind = match p.arg(1) {
                Some("thru_hole") => PadKind::ThroughHole,
                Some("np_thru_hole") => PadKind::Hole,
                _ => PadKind::Smd,
            };
            let shape = match p.arg(2) {
                Some("circle") => PadShape::Circle,
                Some("oval") => PadShape::Oval,
                Some("roundrect") => PadShape::RoundRect,
                _ => PadShape::Rect,
            };
            let pad_at = p.get("at");
            let size = p.get("size").map(|s| s.numbers()).unwrap_or_default();
            // `(drill 1)` or `(drill oval 1 2)`: the first number either way.
            let drill = p.get("drill").and_then(Sexp::number_child);
            Pad {
                number: p.arg(0).unwrap_or("").to_string(),
                kind,
                shape,
                at: pad_at.and_then(xy).unwrap_or([0., 0.]),
                // KiCad writes the pad's angle on the board; keep it relative.
                rotation_deg: pad_at
                    .and_then(|a| a.numbers().get(2).copied())
                    .map_or(0., |a| a - rotation),
                size: [
                    size.first().copied().unwrap_or(1.),
                    size.get(1).copied().unwrap_or(1.),
                ],
                drill,
                net: net_of(pcb, p),
            }
        })
        .collect();
    let source = item
        .rest()
        .iter()
        .zip(spans.iter().skip(1))
        .skip(1)
        .map(|(child, span)| {
            let source = &text[span.clone()];
            let slot = match footprint_key(child) {
                // The outline gives us a bounding box, but KiCad needs the actual shapes.
                "court" if courtyard.is_some() => Slot::Replaces("court", source.into()),
                "uuid" => Slot::Replaces("uuid", source.into()),
                kind @ ("layer" | "at" | "reference" | "value" | "purpose" | "lcsc" | "pad") => {
                    Slot::Generated(kind, 1)
                }
                _ => raw(source),
            };
            slot.keep_ids(child, &mut pcb.source.raw_ids);
            slot
        })
        .collect();
    Footprint {
        source,
        reference: field("Reference", "reference"),
        value: field("Value", "value"),
        purpose: field("Used for", ""),
        lcsc: property("LCSC").unwrap_or_default().to_string(),
        height_mm: height_for(&lib_id),
        lib_id,
        at: place,
        rotation_deg: rotation,
        side,
        courtyard,
        pads,
    }
}

fn footprint_key(item: &Sexp) -> &'static str {
    match (item.head(), item.arg(0)) {
        (Some("property"), Some("Reference")) | (Some("fp_text"), Some("reference")) => "reference",
        (Some("property"), Some("Value")) | (Some("fp_text"), Some("value")) => "value",
        (Some("property"), Some("Used for")) => "purpose",
        (Some("property"), Some("LCSC")) => "lcsc",
        (Some("layer"), _) => "layer",
        (Some("at"), _) => "at",
        (Some("pad"), _) => "pad",
        (Some("uuid" | "tstamp"), _) => "uuid",
        _ if matches!(layer(item), Some("F.CrtYd" | "B.CrtYd")) => "court",
        _ => "",
    }
}

/// Stable made-up UUIDs, so the same board writes the same file.
struct Ids<'a> {
    seed: u64,
    reserved: &'a HashSet<Arc<str>>,
}

impl Ids<'_> {
    fn next(&mut self) -> Sexp {
        loop {
            let id = self.next_string();
            if !self.reserved.contains(id.as_str()) {
                return Sexp::node("uuid", [Sexp::string(id)]);
            }
        }
    }

    fn next_string(&mut self) -> String {
        self.seed = self
            .seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let a = self.seed;
        let b = a.rotate_left(29) ^ 0x9e37_79b9_7f4a_7c15;
        let hex = format!("{a:016x}{b:016x}");
        format!(
            "{}-{}-4{}-a{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[13..16],
            &hex[17..20],
            &hex[20..32]
        )
    }
}

fn at(p: Xy) -> [Sexp; 2] {
    [num(p[0]), num(-p[1])]
}

fn layer_of(name: &str) -> Sexp {
    Sexp::node("layer", [Sexp::string(name)])
}

fn stroke(width: f64) -> Sexp {
    Sexp::node(
        "stroke",
        [
            Sexp::node("width", [num(width)]),
            Sexp::node("type", [Sexp::atom("solid")]),
        ],
    )
}

fn board_key(item: &Sexp) -> &'static str {
    match item.head() {
        Some("version") => "version",
        Some("generator") => "generator",
        Some("generator_version") => "generator_version",
        Some("general") => "general",
        Some("paper") => "paper",
        Some("layers") => "layers",
        Some("setup") => "setup",
        Some("net") => "net",
        Some("footprint") => "footprint",
        Some("gr_line" | "gr_arc" | "gr_circle") => "edge",
        Some("segment") => "segment",
        Some("via") => "via",
        _ => "",
    }
}

/// Keep the numbers that zones and other raw items refer to.
fn file_net_numbers(pcb: &Pcb) -> Vec<u64> {
    let mut used: HashSet<_> = pcb.source.net_numbers.values().copied().collect();
    let mut next = 1;
    (0..pcb.nets.len())
        .map(|i| {
            if i == 0 {
                return 0;
            }
            if let Some(&number) = pcb.source.net_numbers.get(&NetId(i)) {
                return number;
            }
            while !used.insert(next) {
                next += 1;
            }
            next
        })
        .collect()
}

fn copper(side: Side) -> &'static str {
    match side {
        Side::Top => "F.Cu",
        Side::Bottom => "B.Cu",
    }
}

/// Write the board as a `.kicad_pcb` file KiCad 8 and newer can open.
pub fn write(pcb: &Pcb) -> String {
    let mut ids = Ids {
        seed: 0x5eed,
        reserved: &pcb.source.raw_ids,
    };
    let version = pcb.source.version.max(WRITTEN);
    let named_nets = version >= NAMED_NETS;
    let numbers = file_net_numbers(pcb);
    let net = |id: NetId, with_name: bool| {
        let name = Sexp::string(pcb.net_name(id));
        if named_nets {
            Sexp::node("net", [name])
        } else {
            let number = numbers.get(id.0).copied().unwrap_or(0);
            Sexp::node(
                "net",
                [Sexp::atom(number)]
                    .into_iter()
                    .chain(with_name.then_some(name)),
            )
        }
    };
    let mut items = vec![
        Sexp::node("version", [Sexp::atom(version)]),
        Sexp::node("generator", [Sexp::string("plonk")]),
        Sexp::node("generator_version", [Sexp::string("0.1")]),
        Sexp::node(
            "general",
            [
                Sexp::node("thickness", [num(pcb.thickness_mm)]),
                Sexp::node("legacy_teardrops", [Sexp::atom("no")]),
            ],
        ),
        Sexp::node("paper", [Sexp::string("A4")]),
        Sexp::node(
            "layers",
            [
                (0, "F.Cu", "signal", None),
                (31, "B.Cu", "signal", None),
                (32, "B.Adhes", "user", Some("B.Adhesive")),
                (33, "F.Adhes", "user", Some("F.Adhesive")),
                (34, "B.Paste", "user", None),
                (35, "F.Paste", "user", None),
                (36, "B.SilkS", "user", Some("B.Silkscreen")),
                (37, "F.SilkS", "user", Some("F.Silkscreen")),
                (38, "B.Mask", "user", None),
                (39, "F.Mask", "user", None),
                (40, "Dwgs.User", "user", Some("User.Drawings")),
                (41, "Cmts.User", "user", Some("User.Comments")),
                (44, "Edge.Cuts", "user", None),
                (45, "Margin", "user", None),
                (46, "B.CrtYd", "user", Some("B.Courtyard")),
                (47, "F.CrtYd", "user", Some("F.Courtyard")),
                (48, "B.Fab", "user", None),
                (49, "F.Fab", "user", None),
            ]
            .map(|(n, name, kind, long)| {
                Sexp::list(
                    [Sexp::atom(n), Sexp::string(name), Sexp::atom(kind)]
                        .into_iter()
                        .chain(long.map(Sexp::string)),
                )
            }),
        ),
        Sexp::node("setup", [Sexp::node("pad_to_mask_clearance", [num(0.)])]),
    ];
    if !named_nets {
        items.extend((0..pcb.nets.len()).map(|i| net(NetId(i), true)));
    }
    for fp in &pcb.footprints {
        items.push(write_footprint(fp, &mut ids, &net));
    }
    for edge in &pcb.outline {
        let (head, points): (&str, Vec<(&str, Xy)>) = match *edge {
            Edge::Line { a, b } => ("gr_line", vec![("start", a), ("end", b)]),
            Edge::Arc { start, mid, end } => {
                ("gr_arc", vec![("start", start), ("mid", mid), ("end", end)])
            }
            Edge::Circle { centre, radius } => (
                "gr_circle",
                vec![("center", centre), ("end", [centre[0] + radius, centre[1]])],
            ),
        };
        let mut parts: Vec<Sexp> = points
            .into_iter()
            .map(|(h, p)| Sexp::node(h, at(p)))
            .collect();
        parts.extend([stroke(0.05), layer_of("Edge.Cuts"), ids.next()]);
        items.push(Sexp::node(head, parts));
    }
    for t in &pcb.tracks {
        items.push(Sexp::node(
            "segment",
            [
                Sexp::node("start", at(t.start)),
                Sexp::node("end", at(t.end)),
                Sexp::node("width", [num(t.width)]),
                layer_of(copper(t.side)),
                net(t.net, false),
                ids.next(),
            ],
        ));
    }
    for v in &pcb.vias {
        items.push(Sexp::node(
            "via",
            [
                Sexp::node("at", at(v.at)),
                Sexp::node("size", [num(v.diameter)]),
                Sexp::node("drill", [num(v.drill)]),
                Sexp::node("layers", [Sexp::string("F.Cu"), Sexp::string("B.Cu")]),
                net(v.net, false),
                ids.next(),
            ],
        ));
    }
    let items = in_source_order(items, &pcb.source.layout, board_key);
    write_sexp(&Sexp::node("kicad_pcb", items))
}

fn write_footprint(fp: &Footprint, ids: &mut Ids, net: &impl Fn(NetId, bool) -> Sexp) -> Sexp {
    let (face, silk, fab, court) = match fp.side {
        Side::Top => ("F", "F.SilkS", "F.Fab", "F.CrtYd"),
        Side::Bottom => ("B", "B.SilkS", "B.Fab", "B.CrtYd"),
    };
    let text = |name: &str, value: &str, y: f64, layer: &str, hidden: bool, ids: &mut Ids| {
        let mut items = vec![
            Sexp::string(name),
            Sexp::string(value),
            Sexp::node("at", [num(0.), num(y), num(fp.rotation_deg)]),
            layer_of(layer),
        ];
        if hidden {
            items.push(Sexp::node("hide", [Sexp::atom("yes")]));
        }
        items.extend([
            ids.next(),
            Sexp::node(
                "effects",
                [Sexp::node(
                    "font",
                    [
                        Sexp::node("size", [num(1.), num(1.)]),
                        Sexp::node("thickness", [num(0.15)]),
                    ],
                )],
            ),
        ]);
        Sexp::node("property", items)
    };
    let (lo, hi) = fp.courtyard.unwrap_or(([-1., -1.], [1., 1.]));
    let mut parts = vec![
        layer_of(copper(fp.side)),
        ids.next(),
        Sexp::node(
            "at",
            [
                at(fp.at)[0].clone(),
                at(fp.at)[1].clone(),
                num(fp.rotation_deg),
            ],
        ),
        text("Reference", &fp.reference, lo[1] - 1.5, silk, false, ids),
        text("Value", &fp.value, -hi[1] - 1.5, fab, false, ids),
        Sexp::node(
            "fp_rect",
            [
                Sexp::node("start", at(lo)),
                Sexp::node("end", at(hi)),
                stroke(0.05),
                Sexp::node("fill", [Sexp::atom("none")]),
                layer_of(court),
                ids.next(),
            ],
        ),
    ];
    if !fp.purpose.is_empty() {
        let used_for = text("Used for", &fp.purpose, hi[1] + 1.5, fab, false, ids);
        parts.push(used_for);
    }
    if !fp.lcsc.is_empty() {
        parts.push(text("LCSC", &fp.lcsc, 0., fab, true, ids));
    }
    for p in &fp.pads {
        let (kind, layers): (&str, Vec<String>) = match p.kind {
            PadKind::Smd => (
                "smd",
                ["Cu", "Paste", "Mask"]
                    .iter()
                    .map(|l| format!("{face}.{l}"))
                    .collect(),
            ),
            PadKind::ThroughHole => ("thru_hole", vec!["*.Cu".into(), "*.Mask".into()]),
            PadKind::Hole => ("np_thru_hole", vec!["*.Cu".into(), "*.Mask".into()]),
        };
        let shape = match p.shape {
            PadShape::Rect => "rect",
            PadShape::Circle => "circle",
            PadShape::Oval => "oval",
            PadShape::RoundRect => "roundrect",
        };
        let mut pad = vec![
            Sexp::string(&p.number),
            Sexp::atom(kind),
            Sexp::atom(shape),
            Sexp::node(
                "at",
                [
                    at(p.at)[0].clone(),
                    at(p.at)[1].clone(),
                    num(fp.rotation_deg + p.rotation_deg),
                ],
            ),
            Sexp::node("size", [num(p.size[0]), num(p.size[1])]),
        ];
        if let Some(d) = p.drill {
            pad.push(Sexp::node("drill", [num(d)]));
        }
        pad.push(Sexp::node("layers", layers.into_iter().map(Sexp::string)));
        if p.shape == PadShape::RoundRect {
            pad.push(Sexp::node("roundrect_rratio", [num(0.25)]));
        }
        if p.net != NetId(0) {
            pad.push(net(p.net, true));
        }
        pad.push(ids.next());
        parts.push(Sexp::node("pad", pad));
    }
    let parts = in_source_order(parts, &fp.source, footprint_key);
    Sexp::node(
        "footprint",
        std::iter::once(Sexp::string(&fp.lib_id)).chain(parts),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::part;

    /// A small hand-written KiCad 8 board: a 40 × 30 mm rectangle with one
    /// rounded corner, a resistor turned 90°, an M3 hole, a track and a via.
    const BOARD: &str = r#"(kicad_pcb (version 20240108) (generator "pcbnew")
  (general (thickness 1.2))
  (net 0 "") (net 1 "GND") (net 2 "+5V")
  (gr_line (start 100 100) (end 136 100) (layer "Edge.Cuts"))
  (gr_arc (start 136 100) (mid 138.828427 101.171573) (end 140 104) (layer "Edge.Cuts"))
  (gr_line (start 140 104) (end 140 130) (layer "Edge.Cuts"))
  (gr_line (start 140 130) (end 100 130) (layer "Edge.Cuts"))
  (gr_line (start 100 130) (end 100 100) (layer "Edge.Cuts"))
  (footprint "Resistor_SMD:R_0805_2012Metric" (layer "F.Cu") (at 120 110 90)
    (property "Reference" "R1" (at 0 -1.65 90) (layer "F.SilkS"))
    (property "Value" "10k" (at 0 1.65 90) (layer "F.Fab"))
    (fp_line (start -1.68 0.95) (end 1.68 0.95) (layer "F.CrtYd"))
    (fp_line (start -1.68 -0.95) (end 1.68 -0.95) (layer "F.CrtYd"))
    (pad "1" smd roundrect (at -0.9125 0 90) (size 1.025 1.4) (layers "F.Cu" "F.Paste" "F.Mask") (net 1 "GND"))
    (pad "2" smd roundrect (at 0.9125 0 90) (size 1.025 1.4) (layers "F.Cu" "F.Paste" "F.Mask") (net 2 "+5V")))
  (module "MountingHole:MountingHole_3.2mm_M3" (layer "F.Cu") (at 104 126)
    (fp_text reference "H1" (at 0 -4) (layer "F.SilkS"))
    (pad "" np_thru_hole circle (at 0 0) (size 3.2 3.2) (drill 3.2) (layers "*.Cu" "*.Mask")))
  (segment (start 120 109.0875) (end 130 109.0875) (width 0.3) (layer "B.Cu") (net 1))
  (segment (start 1 1) (end 2 2) (width 0.2) (layer "In1.Cu") (net 1))
  (via (at 130 109.0875) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 1))
  (zone (net 1) (layer "B.Cu"))
)"#;

    #[test]
    fn reads_a_kicad_board() {
        let Import { pcb, notes, .. } = read(BOARD).unwrap();
        assert_eq!(pcb.thickness_mm, 1.2);
        // Y is flipped: KiCad's 100..130 down becomes -130..-100 up.
        let (lo, hi) = pcb.bounds().unwrap();
        assert!((lo[0] - 100.).abs() < 1e-6 && (hi[0] - 140.).abs() < 1e-6);
        assert!((lo[1] + 130.).abs() < 1e-6 && (hi[1] + 100.).abs() < 1e-6);
        assert_eq!(pcb.outline_loops().len(), 1);
        let r1 = pcb.footprint("R1").unwrap();
        assert_eq!((r1.value.as_str(), r1.rotation_deg), ("10k", 90.));
        assert_eq!(r1.height_mm, 0.6);
        assert_eq!(pcb.net_name(r1.pad("1").unwrap().net), "GND");
        // Pad 1 is 0.9125 mm left of centre. KiCad turns counter-clockwise on
        // screen, so a quarter turn takes it straight down: y = 110.9125 in
        // KiCad's downward Y, which is -110.9125 in ours.
        let one = r1.pad_position(r1.pad("1").unwrap());
        assert!(
            (one[0] - 120.).abs() < 1e-6 && (one[1] + 110.9125).abs() < 1e-6,
            "{one:?}"
        );
        assert_eq!(r1.pad("1").unwrap().rotation_deg, 0.);
        // KiCad 6-style module with fp_text works too.
        assert_eq!(pcb.mounting_holes(), [([104., -126.], 3.2)]);
        assert_eq!(pcb.footprint("H1").unwrap().height_mm, 0.);
        // Tracks on top and bottom only; the inner one and the pour are noted.
        assert_eq!(pcb.tracks.len(), 1);
        assert_eq!(pcb.tracks[0].side, Side::Bottom);
        assert_eq!(pcb.net_name(pcb.tracks[0].net), "GND");
        assert_eq!(pcb.vias.len(), 1);
        assert_eq!(notes.len(), 2, "{notes:?}");
    }

    #[test]
    fn lcsc_survives_repeated_saves_without_duplicating_or_going_stale() {
        let count = |text: &str| text.matches("\"LCSC\"").count();
        let mut pcb = read(BOARD).unwrap().pcb;
        pcb.footprints[0].lcsc = "C111".into();
        let mut text = write(&pcb);
        for _ in 0..3 {
            pcb = read(&text).unwrap().pcb;
            text = write(&pcb);
            assert_eq!(count(&text), 1, "{text}");
        }
        pcb.footprints[0].lcsc = "C222".into();
        let text = write(&pcb);
        assert_eq!(count(&text), 1);
        assert_eq!(read(&text).unwrap().pcb.footprint("R1").unwrap().lcsc, "C222");
        let mut pcb = read(&text).unwrap().pcb;
        pcb.footprints[0].lcsc.clear();
        let text = write(&pcb);
        assert_eq!(count(&text), 0);
        assert!(read(&text).unwrap().pcb.footprint("R1").unwrap().lcsc.is_empty());
    }

    #[test]
    fn lcsc_is_a_hidden_footprint_property_and_defaults_to_empty() {
        let mut pcb = read(BOARD).unwrap().pcb;
        assert!(pcb.footprint("R1").unwrap().lcsc.is_empty());
        pcb.footprints[0].lcsc = "C123456".into();

        let text = write(&pcb);
        let tree = crate::sexpr::parse(&text).unwrap();
        let property = tree
            .get("footprint")
            .unwrap()
            .all("property")
            .find(|property| property.arg(0) == Some("LCSC"))
            .unwrap();
        assert_eq!(property.arg(1), Some("C123456"));
        assert_eq!(property.get("hide").unwrap().arg(0), Some("yes"));

        let reopened = read(&text).unwrap().pcb;
        assert_eq!(reopened.footprint("R1").unwrap().lcsc, "C123456");
        assert!(reopened.footprint("H1").unwrap().lcsc.is_empty());
    }

    #[test]
    fn repairs_references_and_keeps_other_kicad_fields() {
        let text = r#"(kicad_pcb (version 20240108)
            (footprint "Resistor_SMD:R_0805" (property "Reference" "R1"))
            (module "Resistor_SMD:R_0805" (fp_text reference R1))
            (footprint "Resistor_SMD:R_0805" (property "Reference" "R?"))
            (footprint "Capacitor_SMD:C_0805" (property "Reference" "?"))
            (footprint "Resistor_SMD:R_0805" (property "Reference" "R1_2"))
            (footprint "Resistor_SMD:R_0805" (property "Reference" "R2"))
            (footprint "Resistor_SMD:R_0805" (property "Reference" "?"))
            (zone (name "Cuivré\q") (net 1) (layer "B.Cu")))"#;
        let imported = read(text).unwrap();
        let refs: Vec<_> = imported.pcb.footprints.iter().map(|fp| fp.reference.as_str()).collect();
        assert_eq!(refs, ["R1", "R1_3", "R3", "C1", "R1_2", "R2", "R4"]);
        assert_eq!(imported.notes[0], "Renamed references: R1 → R1_3, R? → R3, ? → C1, ? → R4.");

        let repaired = imported.repaired_text.unwrap();
        let reopened = read(&repaired).unwrap();
        let key = |pcb: &Pcb| {
            pcb.footprints
                .iter()
                .map(|fp| (fp.reference.clone(), fp.lib_id.clone(), fp.side))
                .collect::<Vec<_>>()
        };
        assert_eq!(key(&reopened.pcb), key(&imported.pcb));
        assert!(reopened.repaired_text.is_none());
        assert!(repaired.contains("(zone"), "{repaired}");
    }

    #[test]
    fn what_we_write_reads_back_the_same() {
        let mut pcb = read(BOARD).unwrap().pcb;
        pcb.footprints
            .push(part("USB_C_Power", "J1", [110., -105.], 180.).unwrap());
        let again = read(&write(&pcb)).unwrap();
        assert_eq!(again.notes.len(), 2, "{:?}", again.notes);
        let back = again.pcb;
        assert_eq!(back.outline_loops().len(), 1);
        assert_eq!(back.thickness_mm, pcb.thickness_mm);
        assert_eq!(back.footprints.len(), pcb.footprints.len());
        for (a, b) in pcb.footprints.iter().zip(&back.footprints) {
            assert_eq!(
                (&a.reference, &a.lib_id, a.side),
                (&b.reference, &b.lib_id, b.side)
            );
            assert!((a.at[0] - b.at[0]).abs() < 1e-6 && (a.at[1] - b.at[1]).abs() < 1e-6);
            for (p, q) in a.pads.iter().zip(&b.pads) {
                let (pp, qq) = (a.pad_position(p), b.pad_position(q));
                assert!(
                    (pp[0] - qq[0]).hypot(pp[1] - qq[1]) < 1e-6,
                    "{} {}",
                    a.reference,
                    p.number
                );
                assert_eq!(pcb.net_name(p.net), back.net_name(q.net));
            }
        }
        assert_eq!(back.tracks, pcb.tracks);
        assert_eq!(back.vias, pcb.vias);
        // Older files are refused with a way forward.
        assert!(read("(kicad_pcb (version 20171130))")
            .unwrap_err()
            .contains("KiCad 5"));
    }

    #[test]
    fn moving_a_footprint_keeps_raw_items_in_place() {
        let zone = "(zone  (net 42)\r\n\t(layer \"B.Cu\"))";
        let silk = r#"(gr_text   "café (rev \"B\")"
          (at 4.00  6) (layer "F.SilkS"))"#;
        let unknown = r#"(future_item  (opaque "keep \\ exactly"))"#;
        let model = r#"(model   "${KICAD8_3DMODEL_DIR}/R.wrl" (offset (xyz 0  0 0)))"#;
        let property = r#"(property "Manufacturer"  "Example")"#;
        let uuid = r#"(uuid "ef8d2b8d-c280-43f8-a667-61c662bbd964")"#;
        let group = r#"(group "Parts" (members "ef8d2b8d-c280-43f8-a667-61c662bbd964"))"#;
        let courtyard = r#"(fp_line (start -1  1) (end 1 1) (layer "F.CrtYd"))"#;
        let user_text = r#"(fp_text user "Pin one" (at 1  2) (layer "F.SilkS"))"#;
        let original = format!(
            r#"(kicad_pcb (version 20240108) (net 0 "") (net 42 "GND")
  {zone}
  (footprint "R" (at 4 5) {model} {uuid}
    (layer "F.Cu") {property}
    (property "Reference" "R1") {courtyard} {user_text}
    (pad "1" smd rect (at 0 0) (size 1 1) (net 42 "GND")))
  {silk}
  (segment (start 4 5) (end 8 8) (width 0.25) (layer "B.Cu") (net 42))
  {group} {unknown})"#
        );
        let mut pcb = read(&original).unwrap().pcb;
        pcb.footprints[0].at = [7., -8.];
        let new_net = pcb.net("New net");
        pcb.footprints[0].pads[0].net = new_net;
        let written = write(&pcb);
        for item in [
            zone, silk, unknown, group, model, uuid, property, courtyard, user_text,
        ] {
            assert_eq!(written.matches(item).count(), 1, "{item}\n{written}");
        }
        let top = crate::sexpr::parse(&written).unwrap();
        let heads: Vec<_> = top.rest().iter().filter_map(Sexp::head).collect();
        assert!(
            heads.windows(6).any(|w| w
                == [
                    "zone",
                    "footprint",
                    "gr_text",
                    "segment",
                    "group",
                    "future_item"
                ]),
            "{written}"
        );
        let footprint = top.get("footprint").unwrap();
        let heads: Vec<_> = footprint.rest().iter().filter_map(Sexp::head).collect();
        assert!(
            heads.windows(9).any(|w| w
                == [
                    "at", "model", "uuid", "layer", "property", "property", "fp_line", "fp_text",
                    "pad"
                ]),
            "{written}"
        );
        let id = footprint.get("uuid").unwrap().arg(0).unwrap();
        assert_eq!(
            written.matches(id).count(),
            2,
            "the footprint and its group member"
        );
        assert!(written.contains(r#"(net 42 "GND")"#), "{written}");
        let back = read(&written).unwrap().pcb;
        assert_eq!(back.footprints[0].at, [7., -8.]);
        assert_eq!(back.net_name(back.footprints[0].pads[0].net), "New net");
        assert_eq!(back.net_name(back.tracks[0].net), "GND");
        assert_eq!(write(&back), written);
    }

    #[test]
    fn keeps_named_nets_with_kicad_10_zones() {
        let zone = r#"(zone  (net "123") (layer "F.Cu"))"#;
        let original = format!(
            r#"(kicad_pcb (version 20260206) {zone}
  (segment (start 4 5) (end 8 8) (width 0.25) (layer "F.Cu") (net "123")))"#
        );
        let pcb = read(&original).unwrap().pcb;
        let written = write(&pcb);
        assert!(written.contains(zone), "{written}");
        assert!(written.contains("(version 20260206)"), "{written}");
        let back = read(&written).unwrap().pcb;
        assert_eq!(back.net_name(back.tracks[0].net), "123");
    }

    /// Every board in KiCad's own demos reads, has an outline, and survives
    /// a trip through our writer with its parts and pads in place. Needs
    /// KiCad installed: `cargo test -p cad-pcb kicad_demos -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn kicad_demos() {
        let root = std::path::Path::new("/Library/Application Support/kicad/demos");
        let mut boards = Vec::new();
        let mut walk = vec![root.to_path_buf()];
        while let Some(dir) = walk.pop() {
            for entry in std::fs::read_dir(&dir)
                .expect("KiCad demos installed")
                .flatten()
            {
                let path = entry.path();
                if path.is_dir() {
                    walk.push(path);
                } else if path.extension().is_some_and(|e| e == "kicad_pcb") {
                    boards.push(path);
                }
            }
        }
        boards.sort();
        assert!(!boards.is_empty());
        for path in boards {
            let text = std::fs::read_to_string(&path).unwrap();
            let name = path.file_name().unwrap().to_string_lossy();
            let Import { pcb, notes, .. } = read(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
            let pads: usize = pcb.footprints.iter().map(|f| f.pads.len()).sum();
            println!(
                "{name}: {} parts, {pads} pads, {} nets, {} tracks, {} vias, {} outline loops {:?}",
                pcb.footprints.len(),
                pcb.nets.len() - 1,
                pcb.tracks.len(),
                pcb.vias.len(),
                pcb.outline_loops().len(),
                notes
            );
            let back = read(&write(&pcb)).unwrap().pcb;
            assert_eq!(back.footprints.len(), pcb.footprints.len(), "{name}");
            assert_eq!(back.tracks.len(), pcb.tracks.len(), "{name}");
            for (a, b) in pcb.footprints.iter().zip(&back.footprints) {
                for (p, q) in a.pads.iter().zip(&b.pads) {
                    let (pp, qq) = (a.pad_position(p), b.pad_position(q));
                    assert!(
                        (pp[0] - qq[0]).hypot(pp[1] - qq[1]) < 1e-4,
                        "{name} {}",
                        a.reference
                    );
                }
            }
        }
    }

    #[test]
    fn malformed_boards_are_errors_not_panics() {
        for bad in [
            "",
            "   \n",
            "(",
            ")",
            "(kicad_pcb",
            "(kicad_pcb (version 20240108)",
            "(kicad_pcb (version 20240108) \"unterminated)",
            "(footprint \"R\")",
            "not a board at all",
            "(kicad_pcb (version 4))",
        ] {
            assert!(read(bad).is_err(), "accepted {bad:?}");
        }
        let deep = format!("{}{}", "(a ".repeat(10_000), ")".repeat(10_000));
        assert!(read(&deep).is_err());
    }

    #[test]
    fn a_cut_short_board_never_panics() {
        assert!(read(BOARD).is_ok());
        for end in (0..BOARD.len()).filter(|&i| BOARD.is_char_boundary(i)) {
            // The closing bracket is missing, so the file is never whole.
            assert!(read(&BOARD[..end]).is_err(), "cut at {end} was accepted");
        }
    }
}
