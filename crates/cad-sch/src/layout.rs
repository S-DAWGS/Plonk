//! Tidy: lay parts out in neat rows, spread across the space or packed close,
//! with parts that share connections kept next to each other. Works on the
//! board (footprints) and on the schematic (symbols, re-wired afterwards).
use super::{on_segment, place_footprint, plain_rectangle, route, set_rectangle, Point, Schematic, WireColour};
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

impl Schematic {
    /// Lay the symbols out in neat rows and redraw the wires between them.
    /// Every connection stays the same: where a clean wire can't be drawn,
    /// the two ends get matching net labels instead. Labels, colours and
    /// names are kept. Returns how many symbols moved.
    pub fn tidy(&mut self, spacing: Spacing) -> Result<usize, String> {
        if self.symbols.is_empty() {
            return Err("Nothing to tidy yet. Add some parts first.".into());
        }
        let original = self.clone();
        let netlist = self.netlist();
        let before = super::edit::groups(&netlist);

        // Each net: its pins, its name if the user (or a rail) named it,
        // and its colour.
        struct Net {
            name: String,
            named: bool,
            pins: Vec<(String, String)>,
            colour: Option<WireColour>,
        }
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
            let pins: Vec<_> = group
                .pins
                .iter()
                .map(|t| (t.symbol.reference.clone(), t.pin.number.clone()))
                .collect();
            // Only nets the netlist keeps (a lone unwired pin is no net).
            let Some((name, _)) = netlist.nets.iter().find(|(_, p)| {
                let mut a = p.clone();
                let mut b = pins.clone();
                a.sort();
                b.sort();
                a == b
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

        // Lay the symbols out.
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
        for net in &nets {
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
        let pin_at = |symbols: &[super::Symbol], (reference, number): &(String, String)| {
            let symbol = &symbols[index[reference.as_str()]];
            symbol
                .pins()
                .into_iter()
                .find(|p| p.number == *number)
                .map(|p| symbol.pin_at(&p))
        };
        let net_pins: Vec<Vec<Point>> = nets
            .iter()
            .map(|net| {
                let mut points: Vec<Point> =
                    net.pins.iter().filter_map(|p| pin_at(&self.symbols, p)).collect();
                points.sort();
                points.dedup();
                points
            })
            .collect();
        let every_pin: Vec<Point> = self
            .symbols
            .iter()
            .flat_map(|s| s.pins().into_iter().map(move |p| s.pin_at(&p)))
            .collect();
        let bodies: Vec<(Point, Point)> = self.symbols.iter().map(|s| s.extent()).collect();
        // Wires drawn so far, with the net each belongs to.
        let mut drawn: Vec<([Point; 2], usize)> = Vec::new();
        // Biggest nets first: they're hardest to fit.
        let mut by_size: Vec<usize> = (0..nets.len()).collect();
        by_size.sort_by_key(|&n| std::cmp::Reverse(net_pins[n].len()));
        for &n in &by_size {
            let points = &net_pins[n];
            let Some(&first) = points.first() else { continue };
            let label = |labels: &mut BTreeMap<Point, String>, at: Point| {
                labels.insert(at, nets[n].name.clone());
            };
            if nets[n].named {
                label(&mut self.labels, first);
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
                let others: Vec<Point> = every_pin
                    .iter()
                    .copied()
                    .filter(|p| !points.contains(p))
                    .collect();
                let cost = |path: &[Point]| route_cost(path, n, &others, &drawn, &bodies);
                let mut paths = vec![
                    vec![from, [to[0], from[1]], to],
                    vec![from, [from[0], to[1]], to],
                ];
                for d in [2, -2, 4, -4, 6, -6, 8, -8] {
                    paths.push(vec![from, [from[0] + d, from[1]], [from[0] + d, to[1]], to]);
                    paths.push(vec![from, [from[0], from[1] + d], [to[0], from[1] + d], to]);
                }
                let (best, hits) = paths
                    .into_iter()
                    .map(|p| {
                        let c = cost(&p);
                        (p, c)
                    })
                    .min_by_key(|(_, c)| *c)
                    .expect("there are paths");
                // A named net (GND, a labelled signal) joins far-off pins by name.
                let far = distance(from, to) > 60 && nets[n].named;
                if hits.0 > 0 || far {
                    // Join by name instead of a wire.
                    label(&mut self.labels, from);
                    label(&mut self.labels, to);
                } else {
                    for w in best.windows(2) {
                        if w[0] != w[1] {
                            drawn.push(([w[0], w[1]], n));
                        }
                    }
                }
                tree.push(from);
            }
        }
        self.wires = drawn.iter().map(|(w, _)| *w).collect();
        // Colours go back on a pin of their net, which every wire touches.
        for (net, points) in nets.iter().zip(&net_pins) {
            if let (Some(colour), Some(&at)) = (net.colour, points.first()) {
                self.colours.insert(at, colour);
            }
        }
        if super::edit::groups(&self.netlist()) != before {
            *self = original;
            return Err("Tidy couldn't keep every connection, so nothing changed.".into());
        }
        Ok(moved)
    }
}

/// How bad a wire path is: first, how many other nets it would touch (which
/// would join them); then, how many symbols it runs through; then its length.
fn route_cost(
    path: &[Point],
    net: usize,
    other_pins: &[Point],
    drawn: &[([Point; 2], usize)],
    bodies: &[(Point, Point)],
) -> (usize, usize, i32) {
    let segments: Vec<[Point; 2]> = path.windows(2).filter(|w| w[0] != w[1]).map(|w| [w[0], w[1]]).collect();
    let foreign: Vec<[Point; 2]> = drawn.iter().filter(|(_, n)| *n != net).map(|(w, _)| *w).collect();
    let on_path = |p: Point| segments.iter().any(|s| on_segment(p, s[0], s[1]));
    let touches = other_pins.iter().filter(|&&p| on_path(p)).count()
        + foreign.iter().flatten().filter(|&&p| on_path(p)).count()
        + path
            .iter()
            .filter(|&&p| foreign.iter().any(|w| on_segment(p, w[0], w[1])))
            .count();
    let through = bodies
        .iter()
        .filter(|(lo, hi)| {
            segments.iter().any(|s| {
                // A segment crossing the inside of a symbol (not just its edge).
                let (a, b) = (s[0], s[1]);
                let x = (a[0].min(b[0]), a[0].max(b[0]));
                let y = (a[1].min(b[1]), a[1].max(b[1]));
                // Strict, so a wire along an edge doesn't count.
                x.0 < hi[0] && x.1 > lo[0] && y.0 < hi[1] && y.1 > lo[1]
            })
        })
        .count();
    let length = segments
        .iter()
        .map(|s| (s[0][0] - s[1][0]).abs() + (s[0][1] - s[1][1]).abs())
        .sum();
    (touches, through, length)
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
}
