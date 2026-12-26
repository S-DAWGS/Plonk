//! Tidy: lay parts out in neat rows, spread across the space or packed close,
//! with parts that share connections kept next to each other. Works on the
//! board (footprints) and on the schematic (symbols, re-wired afterwards).
use super::{place_footprint, plain_rectangle, route, set_rectangle, Point, Schematic, WireColour};
use cad_pcb::{Footprint, NetId, Pcb};
use std::collections::{BTreeMap, BTreeSet};

/// How tidy lays parts out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spacing {
    /// Use the whole space, with even gaps.
    Spread,
    /// Pack close together in one block.
    Compact,
}

/// What tidying the board did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tidied {
    /// Parts that moved.
    pub moved: usize,
    /// Tracks and vias cleared because their parts moved.
    pub cleared: usize,
    /// The board's new width and height, if it grew to fit.
    pub grown: Option<[f64; 2]>,
}

/// The order to lay parts out in: biggest first, then always the part with
/// the most connections to the ones already placed, so connected parts end
/// up side by side.
fn connection_order(areas: &[f64], links: impl Fn(usize, usize) -> usize) -> Vec<usize> {
    let n = areas.len();
    let mut placed = vec![false; n];
    let mut order = Vec::with_capacity(n);
    let bigger = |a: usize, b: usize| areas[a].total_cmp(&areas[b]).then(b.cmp(&a));
    while order.len() < n {
        let next = (0..n)
            .filter(|&i| !placed[i])
            .max_by(|&a, &b| {
                let score = |i: usize| order.iter().map(|&j| links(i, j)).sum::<usize>();
                score(a).cmp(&score(b)).then(bigger(a, b))
            })
            .expect("an unplaced part is left");
        placed[next] = true;
        order.push(next);
    }
    order
}

/// Fill rows left to right, starting a new row when the next part would
/// pass `wrap`.
fn shelves(order: &[usize], sizes: &[[f64; 2]], wrap: f64, gap: f64) -> Vec<Vec<usize>> {
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut width = 0.;
    for &i in order {
        match rows.last_mut() {
            Some(row) if width + gap + sizes[i][0] <= wrap + 1e-9 => {
                width += gap + sizes[i][0];
                row.push(i);
            }
            _ => {
                width = sizes[i][0];
                rows.push(vec![i]);
            }
        }
    }
    rows
}

fn row_size(row: &[usize], sizes: &[[f64; 2]], gap: f64) -> [f64; 2] {
    let width = row.iter().map(|&i| sizes[i][0]).sum::<f64>() + gap * (row.len() - 1) as f64;
    let height = row.iter().map(|&i| sizes[i][1]).fold(0., f64::max);
    [width, height]
}

/// A row width that makes a roughly 3:2 block rather than one long line.
fn block_width(sizes: &[[f64; 2]], gap: f64, stretch: f64) -> f64 {
    let area: f64 = sizes.iter().map(|s| (s[0] + gap) * (s[1] + gap)).sum();
    let widest = sizes.iter().map(|s| s[0]).fold(0., f64::max);
    ((area * 1.5).sqrt() * stretch).max(widest)
}

/// Lay the board's parts out neatly. Parts keep their turn and side. A plain
/// rectangle board grows if they don't fit; a shaped one keeps its outline.
/// Tracks are cleared if any part moves, since they'd no longer reach.
pub fn tidy_board(pcb: &mut Pcb, spacing: Spacing) -> Result<Tidied, String> {
    if pcb.footprints.is_empty() {
        return Err("Nothing to tidy yet. Send the schematic to the board first.".into());
    }
    let (lo, mut hi) = pcb.bounds().ok_or("Give the board an outline first.")?;
    let plain = plain_rectangle(pcb).is_some();
    let boxes: Vec<(Point2, Point2)> = pcb
        .footprints
        .iter()
        .map(|fp| fp.bounds().ok_or(format!("{} has no size.", fp.reference)))
        .collect::<Result<_, _>>()?;
    // Sizes snapped to a micrometre, so turning maths noise can't nudge the
    // layout from one tidy to the next.
    let sizes: Vec<[f64; 2]> = boxes
        .iter()
        .map(|(a, b)| [0, 1].map(|k| ((b[k] - a[k]) * 1e6).round() / 1e6))
        .collect();
    let nets: Vec<BTreeSet<NetId>> = pcb
        .footprints
        .iter()
        .map(|fp| fp.pads.iter().map(|p| p.net).filter(|n| *n != NetId(0)).collect())
        .collect();
    // Rounded, so equal parts tie exactly and keep their order every time.
    let areas: Vec<f64> = sizes.iter().map(|s| (s[0] * s[1] * 100.).round()).collect();
    let order = connection_order(&areas, |a, b| nets[a].intersection(&nets[b]).count());

    // Rows sit further apart than parts in a row, leaving room for the
    // name above each part and what it's for below.
    let (gap, row_gap, margin) = match spacing {
        Spacing::Spread => (3., 5., 3.),
        Spacing::Compact => (1.5, 4., 2.),
    };
    let widest = sizes.iter().map(|s| s[0]).fold(0., f64::max);
    let mut grown = None;
    if plain && widest + 2. * margin > hi[0] - lo[0] {
        hi[0] = lo[0] + (widest + 2. * margin).ceil();
        grown = Some([hi[0] - lo[0], hi[1] - lo[1]]);
    }
    let room = [hi[0] - lo[0] - 2. * margin, hi[1] - lo[1] - 2. * margin];
    let wrap = match spacing {
        Spacing::Spread => room[0],
        Spacing::Compact => block_width(&sizes, gap, 1.).min(room[0]),
    };
    let rows = shelves(&order, &sizes, wrap, gap);
    let row_sizes: Vec<[f64; 2]> = rows.iter().map(|r| row_size(r, &sizes, gap)).collect();
    let height = row_sizes.iter().map(|s| s[1]).sum::<f64>() + row_gap * (rows.len() - 1) as f64;
    if height > room[1] + 1e-9 {
        if !plain {
            return place_one_by_one(pcb, &order);
        }
        let need = (height + 2. * margin).ceil();
        if need > 2_000. {
            return Err("The parts need a board over 2 m long. Make the board wider first.".into());
        }
        hi[1] = lo[1] + need;
        grown = Some([hi[0] - lo[0], hi[1] - lo[1]]);
    }
    let room = [hi[0] - lo[0] - 2. * margin, hi[1] - lo[1] - 2. * margin];

    // Where each part's box goes (its low corner).
    let mut corners = vec![[0.; 2]; sizes.len()];
    match spacing {
        Spacing::Spread => {
            // Even gaps between rows, and between parts along each row.
            let spare = (room[1] - height).max(0.) / (rows.len() + 1) as f64;
            let mut y = lo[1] + margin + spare;
            for (row, size) in rows.iter().zip(&row_sizes) {
                let free = (room[0] - size[0]).max(0.) / (row.len() + 1) as f64;
                let mut x = lo[0] + margin + free;
                for &i in row {
                    corners[i] = [x, y + (size[1] - sizes[i][1]) / 2.];
                    x += sizes[i][0] + gap + free;
                }
                y += size[1] + row_gap + spare;
            }
        }
        Spacing::Compact => {
            // One block in the middle of the board, rows lined up on the left.
            let block = row_sizes.iter().map(|s| s[0]).fold(0., f64::max);
            let x0 = lo[0] + margin + (room[0] - block).max(0.) / 2.;
            let mut y = lo[1] + margin + (room[1] - height).max(0.) / 2.;
            for (row, size) in rows.iter().zip(&row_sizes) {
                let mut x = x0;
                for &i in row {
                    corners[i] = [x, y + (size[1] - sizes[i][1]) / 2.];
                    x += sizes[i][0] + gap;
                }
                y += size[1] + row_gap;
            }
        }
    }
    let mut next = pcb.clone();
    if let Some(size) = grown {
        set_rectangle(&mut next, lo, [lo[0] + size[0], lo[1] + size[1]]);
    }
    for (fp, ((low, _), corner)) in next.footprints.iter_mut().zip(boxes.iter().zip(&corners)) {
        // Boxes sit on a tenth-of-a-millimetre grid, so a second tidy lands
        // in exactly the same place.
        let at = [0, 1].map(|k| fp.at[k] - low[k] + (corner[k] * 10.).round() / 10.);
        // Leave a part that's already in place exactly as it is.
        if (0..2).any(|k| (at[k] - fp.at[k]).abs() > 1e-6) {
            fp.at = at;
        }
    }
    if !plain {
        let shapes = next.outline_loops();
        let inside = next.footprints.iter().filter_map(Footprint::bounds).all(|(a, b)| {
            [a, [a[0], b[1]], b, [b[0], a[1]]]
                .into_iter()
                .all(|p| route::inside_outline(&shapes, p))
        });
        if !inside {
            return place_one_by_one(pcb, &order);
        }
    }
    let tidied = finish(pcb, next, grown);
    Ok(tidied)
}

type Point2 = [f64; 2];

/// For a shaped board: drop each part into the first free spot, in
/// connection order, so connected parts still sit together.
fn place_one_by_one(pcb: &mut Pcb, order: &[usize]) -> Result<Tidied, String> {
    let mut next = pcb.clone();
    let mut parts: Vec<Option<Footprint>> = next.footprints.drain(..).map(Some).collect();
    let (min, max) = next.bounds().ok_or("Give the board an outline first.")?;
    let mut done: Vec<Option<Footprint>> = vec![None; parts.len()];
    for &i in order {
        let mut part = parts[i].take().expect("each part once");
        place_footprint(&next, &mut part, min, max)?;
        next.footprints.push(part.clone());
        done[i] = Some(part);
    }
    // Keep the parts in their original order in the file.
    next.footprints = done.into_iter().map(|p| p.expect("placed")).collect();
    Ok(finish(pcb, next, None))
}

fn finish(pcb: &mut Pcb, mut next: Pcb, grown: Option<[f64; 2]>) -> Tidied {
    let moved = pcb
        .footprints
        .iter()
        .zip(&next.footprints)
        .filter(|(a, b)| (0..2).any(|k| (a.at[k] - b.at[k]).abs() > 1e-6))
        .count();
    let mut cleared = 0;
    if moved > 0 {
        cleared = next.tracks.len() + next.vias.len();
        next.tracks.clear();
        next.vias.clear();
    }
    *pcb = next;
    Tidied { moved, cleared, grown }
}

/// One net to redraw: its pins, its name if the user (or a rail) named it,
/// and its colour.
struct Net {
    name: String,
    named: bool,
    pins: Vec<(String, String)>,
    colour: Option<WireColour>,
}

/// How far each pin's stub wire leaves its symbol, in grid steps.
const STUB: i32 = 2;
/// What a bend costs in the wire search, in steps of wire.
const BEND: u32 = 3;
/// What crossing another net's wire costs, in steps of wire.
const CROSS: u32 = 4;
const NOBODY: u32 = 0;
const AROUND: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];

/// The sheet as a grid, for finding wire paths. Nets are numbered from 1.
struct Board {
    lo: Point,
    w: i32,
    h: i32,
    /// Inside a symbol (its edge and pins included): no wire may go here.
    solid: Vec<bool>,
    /// Who owns a spot where a wire starts, ends or bends, or a stub runs.
    node: Vec<u32>,
    /// Who has a wire running straight through, left-right and up-down.
    run: [Vec<u32>; 2],
}

impl Board {
    fn new(lo: Point, hi: Point) -> Self {
        let (w, h) = (hi[0] - lo[0] + 1, hi[1] - lo[1] + 1);
        let n = (w * h) as usize;
        Self { lo, w, h, solid: vec![false; n], node: vec![NOBODY; n], run: [vec![NOBODY; n], vec![NOBODY; n]] }
    }

    fn at(&self, p: Point) -> Option<usize> {
        let (x, y) = (p[0] - self.lo[0], p[1] - self.lo[1]);
        (x >= 0 && y >= 0 && x < self.w && y < self.h).then(|| (y * self.w + x) as usize)
    }

    fn point(&self, i: usize) -> Point {
        [self.lo[0] + i as i32 % self.w, self.lo[1] + i as i32 / self.w]
    }

    /// Another net's wire runs through this spot.
    fn foreign(&self, i: usize, me: u32) -> bool {
        self.run.iter().any(|r| r[i] != NOBODY && r[i] != me)
    }

    /// The cheapest square path from `from` (leaving in direction `facing`)
    /// to `to`. It never goes through symbols or other nets' pins and wire
    /// ends, never runs along another net's wire, and only crosses one head on.
    fn route(&self, me: u32, from: Point, facing: usize, to: Point) -> Option<Vec<Point>> {
        let (start, goal) = (self.at(from)?, self.at(to)?);
        let total = (self.w * self.h) as usize;
        let mut best = vec![u32::MAX; total * 4];
        let mut parent = vec![usize::MAX; total * 4];
        let mut heap = std::collections::BinaryHeap::new();
        let goal_at = self.point(goal);
        let guess = |i: usize| {
            let p = self.point(i);
            ((p[0] - goal_at[0]).abs() + (p[1] - goal_at[1]).abs()) as u32
        };
        for d in 0..4 {
            if d == (facing + 2) % 4 {
                continue;
            }
            let g = if d == facing { 0 } else { BEND };
            best[start * 4 + d] = g;
            heap.push(std::cmp::Reverse((g + guess(start), g, start * 4 + d)));
        }
        while let Some(std::cmp::Reverse((_, g, s))) = heap.pop() {
            if g > best[s] {
                continue;
            }
            let (c, d) = (s / 4, s % 4);
            if c == goal {
                let mut cells = vec![c];
                let mut at = s;
                while parent[at] != usize::MAX {
                    at = parent[at];
                    cells.push(at / 4);
                }
                cells.reverse();
                let points: Vec<Point> = cells.iter().map(|&i| self.point(i)).collect();
                let mut path = vec![points[0]];
                for k in 1..points.len() - 1 {
                    let (a, b, n) = (points[k - 1], points[k], points[k + 1]);
                    if (b[0] - a[0], b[1] - a[1]) != (n[0] - b[0], n[1] - b[1]) {
                        path.push(b);
                    }
                }
                path.push(points[points.len() - 1]);
                return Some(path);
            }
            let here = self.point(c);
            for (d2, around) in AROUND.iter().enumerate() {
                if d2 == (d + 2) % 4 {
                    continue;
                }
                let bend = d2 != d;
                // A bend is a wire end, so it can't sit on another net's wire.
                if bend && c != start && self.foreign(c, me) {
                    continue;
                }
                let Some(c2) = self.at([here[0] + around[0], here[1] + around[1]]) else { continue };
                if self.solid[c2] || (c2 != goal && self.node[c2] != NOBODY) {
                    continue;
                }
                let run = &self.run[d2 % 2];
                if run[c2] != NOBODY && run[c2] != me {
                    continue;
                }
                let across = &self.run[1 - d2 % 2];
                let crossing = across[c2] != NOBODY && across[c2] != me;
                if crossing && c2 == goal {
                    continue;
                }
                let cost = g + 1 + if bend { BEND } else { 0 } + if crossing { CROSS } else { 0 };
                let t = c2 * 4 + d2;
                if cost < best[t] {
                    best[t] = cost;
                    parent[t] = s;
                    heap.push(std::cmp::Reverse((cost + guess(c2), cost, t)));
                }
            }
        }
        None
    }

    /// Mark a drawn path as taken.
    fn claim(&mut self, me: u32, path: &[Point]) {
        for w in path.windows(2) {
            let axis = usize::from(w[0][0] == w[1][0]);
            let steps = (w[1][0] - w[0][0]).abs().max((w[1][1] - w[0][1]).abs());
            let (dx, dy) = ((w[1][0] - w[0][0]).signum(), (w[1][1] - w[0][1]).signum());
            for k in 0..=steps {
                if let Some(i) = self.at([w[0][0] + dx * k, w[0][1] + dy * k]) {
                    if k == 0 || k == steps {
                        self.node[i] = me;
                    } else {
                        self.run[axis][i] = me;
                    }
                }
            }
        }
    }
}

impl Schematic {
    /// Lay the symbols out in neat rows and redraw the wires between them.
    /// Every connection stays the same: where a clean wire can't be drawn,
    /// the two ends get matching net labels instead, at the end of a short
    /// stub so they never sit on a pin. Labels, colours and names are kept.
    /// Returns how many symbols moved.
    pub fn tidy(&mut self, spacing: Spacing) -> Result<usize, String> {
        if self.symbols.is_empty() {
            return Err("Nothing to tidy yet. Add some parts first.".into());
        }
        let original = self.clone();
        let netlist = self.netlist();
        let before = super::edit::groups(&netlist);

        let mut connected = self.connect();
        let mut colour_of = BTreeMap::new();
        for (&at, &colour) in &self.colours {
            if let Some(root) = connected.net_of(at) {
                colour_of.entry(root).or_insert(colour);
            }
        }
        let mut nets: Vec<Net> = Vec::new();
        for (root, group) in &connected.groups {
            if group.pins.is_empty() {
                continue;
            }
            let mut pins: Vec<_> = group
                .pins
                .iter()
                .map(|t| (t.symbol.reference.clone(), t.pin.number.clone()))
                .collect();
            pins.sort();
            // Only nets the netlist keeps (a lone unwired pin is no net).
            let Some((name, _)) = netlist.nets.iter().find(|(_, p)| {
                let mut a = p.clone();
                a.sort();
                a == pins
            }) else {
                continue;
            };
            nets.push(Net {
                name: name.clone(),
                named: !group.names.is_empty(),
                pins,
                colour: colour_of.get(root).copied(),
            });
        }
        drop(connected);
        // A fixed order, so tidying twice draws the same thing twice.
        nets.sort_by(|a, b| a.pins.cmp(&b.pins));

        // Try the layout as asked; if some wires can't be drawn, leave wider
        // channels between the parts and try again.
        let mut chosen: Option<(Schematic, usize, usize)> = None;
        for extra in [0, 4, 8, 12, 16, 24, 32] {
            let mut attempt = original.clone();
            let (moved, failed) = attempt.arrange(&nets, spacing, extra)?;
            if chosen.as_ref().is_none_or(|(_, _, f)| failed < *f) {
                chosen = Some((attempt, moved, failed));
            }
            if failed == 0 {
                break;
            }
        }
        let (done, moved, _) = chosen.expect("one attempt was made");
        *self = done;
        if super::edit::groups(&self.netlist()) != before {
            *self = original;
            return Err("Tidy couldn't keep every connection, so nothing changed.".into());
        }
        Ok(moved)
    }

    /// Lay the symbols out (with `extra` more space between them) and redraw
    /// every net. Returns how many symbols moved and how many connections
    /// had to be joined by name because no wire path was left.
    fn arrange(&mut self, nets: &[Net], spacing: Spacing, extra: i32) -> Result<(usize, usize), String> {
        let boxes: Vec<(Point, Point)> = self.symbols.iter().map(|s| s.extent()).collect();
        let sizes: Vec<[f64; 2]> = boxes
            .iter()
            .map(|(a, b)| [f64::from(b[0] - a[0]), f64::from(b[1] - a[1])])
            .collect();
        let index: BTreeMap<String, usize> = self
            .symbols
            .iter()
            .enumerate()
            .map(|(i, s)| (s.reference.clone(), i))
            .collect();
        let mut shared = vec![vec![0usize; sizes.len()]; sizes.len()];
        for net in nets {
            let members: BTreeSet<usize> =
                net.pins.iter().filter_map(|(r, _)| index.get(r.as_str()).copied()).collect();
            for &a in &members {
                for &b in &members {
                    if a != b {
                        shared[a][b] += 1;
                    }
                }
            }
        }
        let areas: Vec<f64> = sizes.iter().map(|s| s[0] * s[1]).collect();
        let order = connection_order(&areas, |a, b| shared[a][b]);
        let (gap, stretch) = match spacing {
            Spacing::Spread => (14., 1.6),
            Spacing::Compact => (6., 1.),
        };
        let gap = gap + f64::from(extra);
        let wrap = block_width(&sizes, gap, stretch);
        let rows = shelves(&order, &sizes, wrap, gap);
        let start = [
            boxes.iter().map(|b| b.0[0]).min().unwrap_or(0),
            boxes.iter().map(|b| b.0[1]).min().unwrap_or(0),
        ];
        let mut y = start[1];
        let mut moved = 0;
        for row in &rows {
            let height = row_size(row, &sizes, gap)[1];
            let mut x = start[0];
            for &i in row {
                let (low, _) = boxes[i];
                // Centre each symbol in its row, on whole grid steps.
                let dy = ((height - sizes[i][1]) / 2.).floor() as i32;
                let target = [x, y + dy];
                let at = [
                    self.symbols[i].at[0] + target[0] - low[0],
                    self.symbols[i].at[1] + target[1] - low[1],
                ];
                if at != self.symbols[i].at {
                    moved += 1;
                }
                self.symbols[i].at = at;
                x += sizes[i][0] as i32 + gap as i32;
            }
            y += height as i32 + gap as i32;
        }
        for symbol in &self.symbols {
            let (lo, hi) = symbol.extent();
            super::check_point(lo)?;
            super::check_point(hi)?;
        }

        // Redraw the wires.
        self.wires.clear();
        self.junctions.clear();
        self.labels.clear();
        self.colours.clear();

        // Where every pin is, and which way it faces (away from its symbol).
        let mut facing: BTreeMap<Point, usize> = BTreeMap::new();
        let mut place: BTreeMap<(String, String), Point> = BTreeMap::new();
        for symbol in &self.symbols {
            let local = symbol.local_pins();
            let oriented = symbol.pins();
            for (pin, local) in oriented.iter().zip(&local) {
                let at = symbol.pin_at(pin);
                let out = symbol.orient([local.offset[0].signum(), 0]);
                let d = AROUND.iter().position(|a| *a == out).unwrap_or(0);
                facing.insert(at, d);
                place.insert((symbol.reference.clone(), pin.number.clone()), at);
            }
        }
        let net_pins: Vec<Vec<Point>> = nets
            .iter()
            .map(|net| {
                let mut points: Vec<Point> = net
                    .pins
                    .iter()
                    .filter_map(|key| place.get(key).copied())
                    .collect();
                points.sort();
                points.dedup();
                points
            })
            .collect();

        // The grid: the design with room around it for stubs and channels.
        let bodies: Vec<(Point, Point)> = self.symbols.iter().map(|s| s.extent()).collect();
        let margin = 12 + 2 * nets.len().min(40) as i32;
        let lo = [
            bodies.iter().map(|b| b.0[0]).min().unwrap_or(0) - margin,
            bodies.iter().map(|b| b.0[1]).min().unwrap_or(0) - margin,
        ];
        let hi = [
            bodies.iter().map(|b| b.1[0]).max().unwrap_or(0) + margin,
            bodies.iter().map(|b| b.1[1]).max().unwrap_or(0) + margin,
        ];
        let mut board = Board::new(lo, hi);
        for (a, b) in &bodies {
            for yy in a[1]..=b[1] {
                for xx in a[0]..=b[0] {
                    if let Some(i) = board.at([xx, yy]) {
                        board.solid[i] = true;
                    }
                }
            }
        }
        // Every pin of a net leaves with a short straight stub, the room
        // where its wire starts or its label sits. Nets' stubs are kept clear
        // of each other.
        let mut stub_end: BTreeMap<Point, Point> = BTreeMap::new();
        for (n, points) in net_pins.iter().enumerate() {
            let me = n as u32 + 1;
            for &pin in points {
                let d = AROUND[facing[&pin]];
                let mut len = 0;
                for k in 1..=STUB {
                    let cell = [pin[0] + d[0] * k, pin[1] + d[1] * k];
                    match board.at(cell) {
                        Some(i) if !board.solid[i] && board.node[i] == NOBODY => len = k,
                        _ => break,
                    }
                }
                for k in 1..=len {
                    let i = board.at([pin[0] + d[0] * k, pin[1] + d[1] * k]).expect("checked above");
                    board.node[i] = me;
                }
                stub_end.insert(pin, [pin[0] + d[0] * len, pin[1] + d[1] * len]);
            }
        }

        // Wires drawn so far, and the pins whose stubs are in use.
        let mut drawn: Vec<[Point; 2]> = Vec::new();
        let mut stubbed: BTreeSet<Point> = BTreeSet::new();
        let mut failed = 0;
        // Biggest nets first: they're hardest to fit.
        let mut by_size: Vec<usize> = (0..nets.len()).collect();
        by_size.sort_by_key(|&n| (std::cmp::Reverse(net_pins[n].len()), n));
        for &n in &by_size {
            let me = n as u32 + 1;
            let points = &net_pins[n];
            let Some(&first) = points.first() else { continue };
            if nets[n].named {
                stubbed.insert(first);
                self.labels.insert(stub_end[&first], nets[n].name.clone());
            }
            let mut tree = vec![first];
            let mut left: Vec<Point> = points[1..].to_vec();
            while !left.is_empty() {
                // Join the pin nearest to what's already drawn.
                let distance = |a: Point, b: Point| (a[0] - b[0]).abs() + (a[1] - b[1]).abs();
                let (k, from, to) = left
                    .iter()
                    .enumerate()
                    .flat_map(|(k, &p)| tree.iter().map(move |&t| (k, p, t)))
                    .min_by_key(|&(_, p, t)| (distance(p, t), p, t))
                    .expect("pins are left");
                left.remove(k);
                stubbed.insert(from);
                stubbed.insert(to);
                // A named net (GND, a labelled signal) joins far-off pins by name.
                let far = distance(from, to) > 60 && nets[n].named;
                let path = if far || stub_end[&from] == from || stub_end[&to] == to {
                    None
                } else {
                    board.route(me, stub_end[&from], facing[&from], stub_end[&to])
                };
                match path {
                    Some(path) => {
                        board.claim(me, &path);
                        for w in path.windows(2) {
                            drawn.push([w[0], w[1]]);
                        }
                    }
                    None => {
                        if !far {
                            failed += 1;
                        }
                        // Join by name instead of a wire.
                        for end in [from, to] {
                            self.labels.insert(stub_end[&end], nets[n].name.clone());
                        }
                    }
                }
                tree.push(from);
            }
        }
        for pin in stubbed {
            if stub_end[&pin] != pin {
                drawn.push([pin, stub_end[&pin]]);
            }
        }
        self.wires = drawn;
        // Colours go back on a pin of their net, which every wire touches.
        for (net, points) in nets.iter().zip(&net_pins) {
            if let (Some(colour), Some(&at)) = (net.colour, points.first()) {
                self.colours.insert(at, colour);
            }
        }
        Ok((moved, failed))
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use cad_pcb::library;

    fn overlap(a: (Point2, Point2), b: (Point2, Point2), gap: f64) -> bool {
        (0..2).all(|k| a.0[k] < b.1[k] + gap - 1e-6 && b.0[k] < a.1[k] + gap - 1e-6)
    }

    fn scattered_board() -> Pcb {
        let s = crate::format::decode(include_str!("../../../examples/usb-led-board.cassch")).unwrap();
        let mut pcb = Pcb::rectangle(80., 60.);
        s.update_board(&mut pcb).unwrap();
        // Scatter them, and add a track so we can see it cleared.
        for (k, fp) in pcb.footprints.iter_mut().enumerate() {
            fp.at = [12. + 17. * (k % 4) as f64, 47. - 11. * (k / 4) as f64];
        }
        pcb
    }

    fn check_neat(pcb: &Pcb, gap: f64) {
        let boxes: Vec<_> = pcb.footprints.iter().map(|f| f.bounds().unwrap()).collect();
        let (lo, hi) = pcb.bounds().unwrap();
        for (i, a) in boxes.iter().enumerate() {
            assert!(a.0[0] >= lo[0] + 1.9 && a.0[1] >= lo[1] + 1.9, "{a:?} near the edge");
            assert!(a.1[0] <= hi[0] - 1.9 && a.1[1] <= hi[1] - 1.9, "{a:?} near the edge");
            for b in &boxes[i + 1..] {
                // Positions are rounded to 0.1 mm, so allow that much.
                assert!(!overlap(*a, *b, gap - 0.11), "{a:?} and {b:?} too close");
            }
        }
    }

    #[test]
    fn tidy_spreads_or_packs_the_board_without_overlaps() {
        let mut spread = scattered_board();
        let count = spread.footprints.len();
        assert!(count >= 3);
        let mut compact = spread.clone();
        let done = tidy_board(&mut spread, Spacing::Spread).unwrap();
        assert!(done.moved > 0 && done.grown.is_none());
        check_neat(&spread, 3.);
        tidy_board(&mut compact, Spacing::Compact).unwrap();
        check_neat(&compact, 1.5);
        let block = |pcb: &Pcb| {
            let boxes: Vec<_> = pcb.footprints.iter().map(|f| f.bounds().unwrap()).collect();
            let x = boxes.iter().map(|b| b.1[0]).fold(f64::MIN, f64::max) - boxes.iter().map(|b| b.0[0]).fold(f64::MAX, f64::min);
            let y = boxes.iter().map(|b| b.1[1]).fold(f64::MIN, f64::max) - boxes.iter().map(|b| b.0[1]).fold(f64::MAX, f64::min);
            x * y
        };
        assert!(block(&compact) < block(&spread) * 0.8, "compact packs closer");
        // Nothing else about the parts changes.
        for (a, b) in spread.footprints.iter().zip(&compact.footprints) {
            assert_eq!((&a.reference, a.rotation_deg, &a.pads.len()), (&b.reference, b.rotation_deg, &b.pads.len()));
        }
        // A second tidy has nothing left to do, so routed copper stays.
        spread.tracks.push(cad_pcb::Track {
            start: [5., 5.],
            end: [10., 5.],
            width: 0.25,
            side: cad_pcb::Side::Top,
            net: NetId(1),
        });
        let again = tidy_board(&mut spread, Spacing::Spread).unwrap();
        assert_eq!((again.moved, again.cleared, spread.tracks.len()), (0, 0, 1));
        let moved = tidy_board(&mut spread, Spacing::Compact).unwrap();
        assert_eq!((moved.cleared, spread.tracks.len()), (1, 0), "moving parts clears tracks");
    }

    #[test]
    fn a_crowded_plain_board_grows_to_fit_neatly() {
        let mut pcb = Pcb::rectangle(20., 12.);
        for k in 0..8 {
            let mut part = library::part("R_0805", &format!("R{k}"), [5., 5.], 0.).unwrap();
            part.at = [5. + k as f64, 5.];
            pcb.footprints.push(part);
        }
        let done = tidy_board(&mut pcb, Spacing::Compact).unwrap();
        assert!(done.grown.is_some());
        check_neat(&pcb, 1.5);
        assert!(tidy_board(&mut Pcb::rectangle(10., 10.), Spacing::Spread).is_err());
    }

    #[test]
    fn connected_parts_are_laid_out_next_to_each_other() {
        // Two separate little circuits: each pair shares a net.
        let mut pcb = Pcb::rectangle(100., 60.);
        for (reference, net) in [("R1", 1), ("R2", 2), ("R3", 1), ("R4", 2)] {
            let mut part = library::part("R_0805", reference, [50., 30.], 0.).unwrap();
            part.pads[0].net = NetId(net);
            pcb.footprints.push(part);
        }
        let order = {
            let nets: Vec<BTreeSet<NetId>> = pcb.footprints.iter()
                .map(|fp| fp.pads.iter().map(|p| p.net).filter(|n| *n != NetId(0)).collect())
                .collect();
            connection_order(&[1.; 4], |a, b| nets[a].intersection(&nets[b]).count())
        };
        let position = |i: usize| order.iter().position(|&o| o == i).unwrap();
        assert_eq!(position(0).abs_diff(position(2)), 1, "{order:?}");
        assert_eq!(position(1).abs_diff(position(3)), 1, "{order:?}");
    }

    fn pin(s: &Schematic, reference: &str, k: usize) -> Point {
        let symbol = s.symbols.iter().find(|x| x.reference == reference).unwrap();
        symbol.pin_at(&symbol.pins()[k])
    }

    /// A USB-powered LED with CC resistors, all joined by real wires.
    fn wired() -> Schematic {
        let mut s = Schematic::default();
        for (part, at) in [
            ("USB_C_Power", [0, 0]),
            ("R_0805", [30, -20]),
            ("R_0805", [30, 20]),
            ("R_0805", [60, 0]),
            ("LED_0805", [90, 10]),
            ("GND", [50, 40]),
        ] {
            s.place(part, at).unwrap();
        }
        s.symbols[1].purpose = "CC pull-down".into();
        let gnd = s.symbols[5].reference.clone();
        for (a, ka, b, kb) in [
            ("J1", 0, "R3", 0),
            ("R3", 1, "D1", 0),
            ("D1", 1, gnd.as_str(), 0),
            ("J1", 1, "R1", 0),
            ("J1", 2, "R2", 0),
            ("R1", 1, gnd.as_str(), 0),
            ("R2", 1, gnd.as_str(), 0),
        ] {
            let (from, to) = (pin(&s, a, ka), pin(&s, b, kb));
            s.wire(from, to);
        }
        let at = s.wires[0][0];
        s.colours.insert(at, WireColour::Blue);
        s
    }

    fn colour_nets(s: &Schematic) -> BTreeSet<(Vec<(String, String)>, WireColour)> {
        let mut connected = s.connect();
        let anchors: Vec<_> = s.colours.iter().map(|(p, c)| (connected.net_of(*p).unwrap(), *c)).collect();
        anchors
            .into_iter()
            .map(|(root, colour)| {
                let mut pins: Vec<_> = connected.groups[&root]
                    .pins
                    .iter()
                    .map(|t| (t.symbol.reference.clone(), t.pin.number.clone()))
                    .collect();
                pins.sort();
                (pins, colour)
            })
            .collect()
    }

    #[test]
    fn tidying_the_schematic_keeps_every_connection_and_colour() {
        let labelled = crate::format::decode(include_str!("../../../examples/usb-led-board.cassch")).unwrap();
        for (spacing, sample) in [
            (Spacing::Spread, wired()),
            (Spacing::Compact, wired()),
            (Spacing::Spread, labelled.clone()),
            (Spacing::Compact, labelled),
        ] {
            let mut s = sample;
            assert!(s.netlist().nets.len() >= 3, "{:?}", s.netlist());
            // Scramble the parts first, wires and all.
            for i in 0..s.symbols.len() {
                s.move_symbol(i, [(i as i32 * 37) % 50 - 20, (i as i32 * 23) % 40 - 15]).unwrap();
            }
            let nets = crate::edit::groups(&s.netlist());
            let colours = colour_nets(&s);
            let purposes: Vec<_> = s.symbols.iter().map(|x| (x.reference.clone(), x.purpose.clone(), x.rotation)).collect();
            assert!(s.tidy(spacing).unwrap() > 0);
            assert_eq!(crate::edit::groups(&s.netlist()), nets, "{spacing:?}");
            assert_eq!(colour_nets(&s), colours, "{spacing:?}");
            assert_eq!(s.symbols.iter().map(|x| (x.reference.clone(), x.purpose.clone(), x.rotation)).collect::<Vec<_>>(), purposes);
            let boxes: Vec<_> = s.symbols.iter().map(|x| x.extent()).collect();
            for (i, a) in boxes.iter().enumerate() {
                for b in &boxes[i + 1..] {
                    let apart = (0..2).any(|k| a.1[k] < b.0[k] || b.1[k] < a.0[k]);
                    assert!(apart, "{a:?} overlaps {b:?}");
                }
            }
            // Every wire is square, and the result saves and loads.
            assert!(s.wires.iter().all(|[a, b]| a[0] == b[0] || a[1] == b[1]));
            assert_eq!(crate::format::decode(&crate::format::encode(&s)).unwrap(), s);
            // Tidy again: already neat.
            assert_eq!(s.tidy(spacing).unwrap(), 0);
            assert_eq!(crate::edit::groups(&s.netlist()), nets);
        }
        assert!(Schematic::default().tidy(Spacing::Spread).is_err());
    }

    #[test]
    fn the_example_board_wires_itself_after_a_tidy() {
        for spacing in [Spacing::Spread, Spacing::Compact] {
            let mut pcb = scattered_board();
            tidy_board(&mut pcb, spacing).unwrap();
            let links = route::ratsnest(&pcb).len();
            assert!(links >= 5, "{links}");
            let start = std::time::Instant::now();
            let done = route::tidy_wiring(&mut pcb).unwrap();
            println!(
                "{spacing:?}: {links} connections, routed {}, unrouted {:?}, vias {}, {:?}",
                done.routed,
                done.unrouted,
                done.vias,
                start.elapsed()
            );
            let issues = route::drc(&pcb);
            assert!(issues.iter().all(|i| i.rule == route::Rule::Unrouted), "{issues:?}");
            assert_eq!(route::ratsnest(&pcb).len(), done.unrouted.len());
            assert!(done.routed * 10 >= links * 8, "{done:?}");
        }
    }

    /// An ESP32 module and a 62-pin PCA9685 board, `count` pin pairs joined
    /// by wires that cross each other on the way.
    fn two_big_chips(count: usize) -> Schematic {
        let mut s = Schematic::default();
        s.place("ESP32_DevKitC", [0, 0]).unwrap();
        s.place("PCA9685_Servo", [60, 1]).unwrap();
        for k in 0..count {
            let a = pin(&s, "U1", 19 + k);
            let b = pin(&s, "U2", count - 1 - k);
            let channel = 10 + 2 * k as i32;
            for w in [[a, [channel, a[1]]], [[channel, a[1]], [channel, b[1]]], [[channel, b[1]], b]] {
                s.wires.push(w);
            }
        }
        s
    }

    fn check_labels(s: &Schematic) {
        let pins: BTreeSet<Point> = s
            .symbols
            .iter()
            .flat_map(|x| x.pins().into_iter().map(move |p| x.pin_at(&p)))
            .collect();
        let names: Vec<(Point, &String)> = s.labels.iter().map(|(p, n)| (*p, n)).collect();
        for (i, (a, an)) in names.iter().enumerate() {
            assert!(!pins.contains(a), "label {an} sits on a pin at {a:?}");
            for (b, bn) in &names[i + 1..] {
                if an != bn {
                    let apart = (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
                    assert!(apart >= 2, "labels {an} and {bn} are only {apart} apart");
                }
            }
        }
    }

    #[test]
    fn two_big_chips_keep_their_wires_and_labels_stay_clear() {
        for (count, named) in [(10, false), (19, false), (10, true), (19, true)] {
            for spacing in [Spacing::Spread, Spacing::Compact] {
                let mut s = two_big_chips(count);
                if named {
                    // Every net carries a name, so each gets a label too.
                    for k in 0..count {
                        let at = pin(&s, "U1", 19 + k);
                        s.labels.insert(at, format!("SIG{k}"));
                    }
                }
                let nets = crate::edit::groups(&s.netlist());
                assert_eq!(nets.len(), count);
                let start = std::time::Instant::now();
                s.tidy(spacing).unwrap();
                println!("{count} {spacing:?}: {} labels, {:?}", s.labels.len(), start.elapsed());
                assert_eq!(crate::edit::groups(&s.netlist()), nets, "{spacing:?}");
                let labelled: BTreeSet<&String> = s.labels.values().collect();
                if named {
                    assert_eq!(labelled.len(), count);
                } else {
                    assert!(labelled.len() * 5 <= count, "{} of {count} nets need labels", labelled.len());
                }
                assert!(s.wires.iter().all(|[a, b]| a[0] == b[0] || a[1] == b[1]));
                check_labels(&s);
                // Tidy again: already neat.
                assert_eq!(s.tidy(spacing).unwrap(), 0);
                assert_eq!(crate::edit::groups(&s.netlist()), nets);
                check_labels(&s);
            }
        }
    }

    #[test]
    fn tidy_edge_cases_do_not_panic() {
        for spacing in [Spacing::Spread, Spacing::Compact] {
            // One symbol, nothing wired.
            let mut s = Schematic::default();
            s.place("R_0805", [0, 0]).unwrap();
            s.tidy(spacing).unwrap();
            // A single-pin named net.
            let mut s = Schematic::default();
            s.place("R_0805", [0, 0]).unwrap();
            let a = pin(&s, "R1", 0);
            s.labels.insert(a, "LONE".into());
            s.tidy(spacing).unwrap();
            // Same label on both pins of one part, plus a wire.
            let mut s = Schematic::default();
            s.place("R_0805", [0, 0]).unwrap();
            let (a, b) = (pin(&s, "R1", 0), pin(&s, "R1", 1));
            s.labels.insert(a, "X".into());
            s.labels.insert(b, "X".into());
            s.tidy(spacing).unwrap();
            // A wire shorting two pins of one part.
            let mut s = Schematic::default();
            s.place("R_0805", [0, 0]).unwrap();
            let (a, b) = (pin(&s, "R1", 0), pin(&s, "R1", 1));
            s.wire(a, b);
            s.tidy(spacing).unwrap();
        }
        // Empty is a clean error.
        assert!(Schematic::default().tidy(Spacing::Spread).is_err());
    }

    #[test]
    fn tidy_big_design_is_quick() {
        let mut s = Schematic::default();
        for k in 0..120 {
            s.place("R_0805", [(k % 12) * 20, (k / 12) * 20]).unwrap();
        }
        for k in 0..119 {
            let (a, b) = (pin(&s, &format!("R{}", k + 1), 1), pin(&s, &format!("R{}", k + 2), 0));
            s.wire(a, b);
        }
        for k in (0..100).step_by(7) {
            let (a, b) = (pin(&s, &format!("R{}", k + 1), 0), pin(&s, &format!("R{}", 120 - k), 1));
            s.wire(a, b);
        }
        let nets = crate::edit::groups(&s.netlist());
        let start = std::time::Instant::now();
        s.tidy(Spacing::Spread).unwrap();
        let took = start.elapsed();
        println!("big tidy {took:?}");
        assert_eq!(crate::edit::groups(&s.netlist()), nets);
        assert!(took.as_secs_f64() < 2.0, "{took:?}");
    }
}
