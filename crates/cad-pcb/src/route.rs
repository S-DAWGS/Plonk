//! Two-layer octilinear routing and design-rule checks, in board-space mm.
use cad_pcb::{Edge, Footprint, NetId, Pad, PadKind, PadShape, Pcb, Side, Track, Via, Xy};
use std::{
    cell::Cell as Shared,
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap},
    sync::atomic::{AtomicBool, Ordering as AtomicOrdering},
};

const STOPPED: &str = "Stopped";

/// Search steps shared across routing attempts, with a stop flag.
struct Meter<'a> {
    steps: Shared<usize>,
    cancel: &'a AtomicBool,
}

impl<'a> Meter<'a> {
    fn new(cancel: &'a AtomicBool) -> Self {
        Self {
            steps: Shared::new(0),
            cancel,
        }
    }

    fn get(&self) -> usize {
        self.steps.get()
    }
    fn set(&self, steps: usize) {
        self.steps.set(steps);
    }

    fn stopped(&self) -> bool {
        self.cancel.load(AtomicOrdering::Relaxed)
    }

    fn check_stop(&self) -> Result<(), String> {
        if self.stopped() {
            return Err(STOPPED.into());
        }
        Ok(())
    }
}

const EPS: f64 = 1e-8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Clearance,
    Width,
    EdgeClearance,
    Unrouted,
    Geometry,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub rule: Rule,
    pub at: Xy,
    pub side: Option<Side>,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Airwire {
    pub net: NetId,
    pub start: Xy,
    pub end: Xy,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PadHit {
    pub footprint: usize,
    pub pad: usize,
    pub at: Xy,
    pub net: NetId,
}

#[derive(Clone)]
enum Shape {
    Capsule { a: Xy, b: Xy, radius: f64 },
    Polygon(Vec<Xy>),
}

#[derive(Clone)]
struct Item {
    shape: Shape,
    bounds: (Xy, Xy),
    at: Xy,
    net: NetId,
    layers: u8,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pad,
    Track,
    Via,
    Hole,
}

impl Item {
    fn new(shape: Shape, at: Xy, net: NetId, layers: u8, kind: Kind) -> Self {
        let bounds = shape.bounds();
        Self {
            shape,
            bounds,
            at,
            net,
            layers,
            kind,
        }
    }
}

pub fn pad_on_layer(part: &Footprint, pad: &Pad, side: Side) -> bool {
    pad.kind != PadKind::Smd || part.side == side
}

fn mask(side: Side) -> u8 {
    match side {
        Side::Top => 1,
        Side::Bottom => 2,
    }
}

fn disk(at: Xy, radius: f64) -> Shape {
    Shape::Capsule {
        a: at,
        b: at,
        radius,
    }
}

fn stroke(a: Xy, b: Xy, width: f64) -> Shape {
    Shape::Capsule {
        a,
        b,
        radius: width / 2.,
    }
}

fn shape_for_pad(part: &Footprint, pad: &Pad) -> Shape {
    let at = part.pad_position(pad);
    let [w, h] = pad.size;
    if pad.kind == PadKind::Hole {
        return disk(at, pad.drill.unwrap_or(w) / 2.);
    }
    match pad.shape {
        PadShape::Circle => disk(at, w / 2.),
        PadShape::Oval => {
            let [u, v] = if w >= h {
                [(w - h) / 2., 0.]
            } else {
                [0., (h - w) / 2.]
            };
            let delta = rotate([u, v], part.rotation_deg + pad.rotation_deg);
            stroke(sub(at, delta), add(at, delta), w.min(h))
        }
        _ => Shape::Polygon(pad_outline(part, pad, 0.)),
    }
}

/// Outline used by the board canvas and pad apertures. Rounded-rect corner
/// radii default to 25% of the short side since the PCB model has no ratio.
pub fn pad_outline(part: &Footprint, pad: &Pad, swell: f64) -> Vec<Xy> {
    let at = part.pad_position(pad);
    let [w, h] = pad.size.map(|d| d / 2.);
    let (rx, ry, radius) = match pad.shape {
        PadShape::Rect => (w, h, 0.),
        PadShape::RoundRect => (w, h, w.min(h) * 0.5),
        PadShape::Oval => (w, h, w.min(h)),
        PadShape::Circle => (w, w, w),
    };
    let angle = part.rotation_deg + pad.rotation_deg;
    let transform = |p| add(at, rotate(p, angle));
    let radius = radius + swell;
    let corners = [[1., 1.], [-1., 1.], [-1., -1.], [1., -1.]];
    if radius <= EPS {
        return corners
            .map(|[x, y]| transform([x * (rx + swell), y * (ry + swell)]))
            .to_vec();
    }
    let count = arc_steps(radius, std::f64::consts::FRAC_PI_2).max(2);
    let mut points = Vec::new();
    for (j, [x, y]) in corners.into_iter().enumerate() {
        let centre = [x * (rx + swell - radius), y * (ry + swell - radius)];
        for k in 0..=count {
            let t = (j as f64 + k as f64 / count as f64) * std::f64::consts::FRAC_PI_2;
            let point = transform(add(centre, [radius * t.cos(), radius * t.sin()]));
            if points.last().is_none_or(|&p| distance(p, point) > EPS) {
                points.push(point);
            }
        }
    }
    if distance(points[0], *points.last().unwrap()) <= EPS {
        points.pop();
    }
    points
}

pub fn pick_pad(pcb: &Pcb, side: Side, point: Xy, tolerance: f64) -> Option<PadHit> {
    let mut best = None::<(f64, PadHit)>;
    for (i, part) in pcb.footprints.iter().enumerate() {
        for (j, pad) in part.pads.iter().enumerate() {
            if pad.kind == PadKind::Hole || !pad_on_layer(part, pad, side) {
                continue;
            }
            let at = part.pad_position(pad);
            let gap = shape_gap(&shape_for_pad(part, pad), &disk(point, 0.));
            let score = distance(point, at);
            if gap <= tolerance && best.as_ref().is_none_or(|(d, _)| score < *d) {
                best = Some((
                    score,
                    PadHit {
                        footprint: i,
                        pad: j,
                        at,
                        net: pad.net,
                    },
                ));
            }
        }
    }
    best.map(|(_, hit)| hit)
}

fn items(pcb: &Pcb) -> Vec<Item> {
    let mut items = Vec::new();
    for part in &pcb.footprints {
        for pad in &part.pads {
            let kind = if pad.kind == PadKind::Hole {
                Kind::Hole
            } else {
                Kind::Pad
            };
            let layers = if pad.kind == PadKind::Smd {
                mask(part.side)
            } else {
                3
            };
            items.push(Item::new(
                shape_for_pad(part, pad),
                part.pad_position(pad),
                pad.net,
                layers,
                kind,
            ));
        }
    }
    items.extend(pcb.tracks.iter().map(track_item));
    items.extend(pcb.vias.iter().map(via_item));
    items
}

fn track_item(t: &Track) -> Item {
    Item::new(
        stroke(t.start, t.end, t.width),
        mid(t.start, t.end),
        t.net,
        mask(t.side),
        Kind::Track,
    )
}

fn via_item(v: &Via) -> Item {
    Item::new(disk(v.at, v.diameter / 2.), v.at, v.net, 3, Kind::Via)
}

fn add(a: Xy, b: Xy) -> Xy {
    [a[0] + b[0], a[1] + b[1]]
}
fn sub(a: Xy, b: Xy) -> Xy {
    [a[0] - b[0], a[1] - b[1]]
}
fn mid(a: Xy, b: Xy) -> Xy {
    [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.]
}
fn distance(a: Xy, b: Xy) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
fn cross(a: Xy, b: Xy) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn dot(a: Xy, b: Xy) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn rotate([x, y]: Xy, deg: f64) -> Xy {
    let (s, c) = deg.to_radians().sin_cos();
    [c * x - s * y, s * x + c * y]
}

fn segments(points: &[Xy]) -> impl Iterator<Item = (Xy, Xy)> + '_ {
    points
        .iter()
        .copied()
        .zip(points.iter().copied().cycle().skip(1))
}

fn point_segment(p: Xy, a: Xy, b: Xy) -> f64 {
    let v = sub(b, a);
    let length = dot(v, v);
    if length <= EPS * EPS {
        return distance(p, a);
    }
    let t = (dot(sub(p, a), v) / length).clamp(0., 1.);
    distance(p, add(a, [v[0] * t, v[1] * t]))
}

fn segment_gap(a: Xy, b: Xy, c: Xy, d: Xy) -> f64 {
    let (u, v) = (sub(b, a), sub(d, c));
    let det = cross(u, v);
    if det.abs() > EPS * EPS {
        let offset = sub(c, a);
        let t = cross(offset, v) / det;
        let s = cross(offset, u) / det;
        if (0. ..=1.).contains(&t) && (0. ..=1.).contains(&s) {
            return 0.;
        }
    }
    [
        point_segment(a, c, d),
        point_segment(b, c, d),
        point_segment(c, a, b),
        point_segment(d, a, b),
    ]
    .into_iter()
    .fold(f64::INFINITY, f64::min)
}

fn inside(poly: &[Xy], p: Xy) -> bool {
    segments(poly).fold(false, |state, (a, b)| {
        state
            ^ ((a[1] > p[1]) != (b[1] > p[1])
                && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0])
    })
}

pub fn inside_outline(loops: &[Vec<Xy>], p: Xy) -> bool {
    loops
        .iter()
        .fold(false, |state, poly| state ^ inside(poly, p))
}

fn shape_gap(a: &Shape, b: &Shape) -> f64 {
    match (a, b) {
        (
            Shape::Capsule { a, b, radius },
            Shape::Capsule {
                a: c,
                b: d,
                radius: r,
            },
        ) => segment_gap(*a, *b, *c, *d) - radius - r,
        (Shape::Capsule { a, b, radius }, Shape::Polygon(poly))
        | (Shape::Polygon(poly), Shape::Capsule { a, b, radius }) => {
            if inside(poly, *a) || inside(poly, *b) {
                return -radius;
            }
            segments(poly)
                .map(|(c, d)| segment_gap(*a, *b, c, d))
                .fold(f64::INFINITY, f64::min)
                - radius
        }
        (Shape::Polygon(a), Shape::Polygon(b)) => {
            if inside(a, b[0]) || inside(b, a[0]) {
                return 0.;
            }
            segments(a)
                .flat_map(|(p, q)| segments(b).map(move |(r, s)| segment_gap(p, q, r, s)))
                .fold(f64::INFINITY, f64::min)
        }
    }
}

impl Shape {
    fn bounds(&self) -> (Xy, Xy) {
        match self {
            Self::Capsule { a, b, radius } => (
                std::array::from_fn(|i| a[i].min(b[i]) - radius),
                std::array::from_fn(|i| a[i].max(b[i]) + radius),
            ),
            Self::Polygon(points) => points.iter().fold(
                ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
                |(lo, hi), p| {
                    (
                        std::array::from_fn(|i| lo[i].min(p[i])),
                        std::array::from_fn(|i| hi[i].max(p[i])),
                    )
                },
            ),
        }
    }

    fn clears_edge(&self, edge: &[(Xy, Xy)], loops: &[Vec<Xy>], clearance: f64) -> bool {
        let (point, gap) = match self {
            Self::Capsule { a, b, radius } => (
                *a,
                edge.iter()
                    .map(|&(p, q)| segment_gap(*a, *b, p, q) - radius)
                    .fold(f64::INFINITY, f64::min),
            ),
            Self::Polygon(poly) => {
                // Reject a routed cutout completely enclosed by a pad too.
                if edge.iter().any(|&(p, _)| inside(poly, p)) {
                    return false;
                }
                let gap = segments(poly)
                    .flat_map(|(a, b)| edge.iter().map(move |&(c, d)| segment_gap(a, b, c, d)))
                    .fold(f64::INFINITY, f64::min);
                (poly[0], gap)
            }
        };
        gap + EPS >= clearance.max(EPS * 2.) && inside_outline(loops, point)
    }
}

fn bounds_close(a: (Xy, Xy), b: (Xy, Xy), margin: f64) -> bool {
    (0..2).all(|i| a.0[i] <= b.1[i] + margin && b.0[i] <= a.1[i] + margin)
}

fn arc_steps(radius: f64, sweep: f64) -> usize {
    let angle = 2. * (1. - 0.002 / radius.max(0.002)).acos();
    (sweep.abs() / angle).ceil().clamp(1., 16_384.) as usize
}

/// Tightly sampled outlines for routing and fabrication, including exact
/// endpoints for joining adjoining edges. Reject open/branched profiles.
pub fn outline(pcb: &Pcb) -> Result<Vec<Vec<Xy>>, String> {
    let mut pieces = Vec::new();
    let mut loops = Vec::new();
    for edge in &pcb.outline {
        match *edge {
            Edge::Line { a, b } if valid_point(a) && valid_point(b) && distance(a, b) > EPS => {
                pieces.push(vec![a, b])
            }
            Edge::Circle { centre, radius } if valid_point(centre) && positive(radius) => {
                let n = arc_steps(radius, std::f64::consts::TAU).max(8);
                loops.push(
                    (0..n)
                        .map(|i| {
                            let (s, c) = (std::f64::consts::TAU * i as f64 / n as f64).sin_cos();
                            add(centre, [radius * c, radius * s])
                        })
                        .collect(),
                );
            }
            Edge::Arc { start, mid, end } if [start, mid, end].into_iter().all(valid_point) => {
                pieces.push(arc(start, mid, end)?)
            }
            _ => return Err("Invalid board outline geometry".into()),
        }
    }
    while let Some(mut chain) = pieces.pop() {
        while distance(chain[0], *chain.last().unwrap()) > 0.000_01 {
            let tail = *chain.last().unwrap();
            let mut candidates = pieces.iter().enumerate().filter(|(_, p)| {
                distance(p[0], tail) <= 0.000_01 || distance(*p.last().unwrap(), tail) <= 0.000_01
            });
            let (i, _) = candidates.next().ok_or("Board outline is open")?;
            if candidates.next().is_some() {
                return Err("Board outline branches".into());
            }
            let mut piece = pieces.swap_remove(i);
            if distance(piece[0], tail) > 0.000_01 {
                piece.reverse();
            }
            chain.extend(piece.into_iter().skip(1));
        }
        chain.pop();
        if chain.len() < 3 {
            return Err("Board outline has no area".into());
        }
        loops.push(chain);
    }
    if loops.is_empty() {
        return Err("Draw a board outline first".into());
    }
    let mut perimeter: Vec<(usize, usize, Xy, Xy)> = Vec::new();
    for (loop_index, poly) in loops.iter().enumerate() {
        let area = segments(poly).map(|(a, b)| cross(a, b)).sum::<f64>();
        if area.abs() <= EPS || poly.iter().any(|&p| !valid_point(p)) {
            return Err("Board outline has invalid coordinates or no area".into());
        }
        for (i, (a, b)) in segments(poly).enumerate() {
            if perimeter.iter().any(|&(previous_loop, j, c, d)| {
                if (0..2).any(|axis| {
                    a[axis].max(b[axis]) + EPS < c[axis].min(d[axis])
                        || c[axis].max(d[axis]) + EPS < a[axis].min(b[axis])
                }) {
                    return false;
                }
                if previous_loop != loop_index || !(i == j + 1 || j == 0 && i + 1 == poly.len()) {
                    return segment_gap(a, b, c, d) <= EPS;
                }
                // Adjacent segments meet at endpoints in the reconstructed loop.
                // With one shared endpoint, allow adjoining edges but reject retracing.
                let shared = [
                    distance(a, c),
                    distance(a, d),
                    distance(b, c),
                    distance(b, d),
                ]
                .into_iter()
                .filter(|&gap| gap <= EPS)
                .count();
                match shared {
                    0 => segment_gap(a, b, c, d) <= EPS,
                    1 => {
                        [
                            point_segment(a, c, d),
                            point_segment(b, c, d),
                            point_segment(c, a, b),
                            point_segment(d, a, b),
                        ]
                        .into_iter()
                        .filter(|&gap| gap <= EPS)
                        .count()
                            > 2
                    }
                    _ => true,
                }
            }) {
                return Err("Board outline intersects or retraces itself".into());
            }
            perimeter.push((loop_index, i, a, b));
        }
    }
    Ok(loops)
}

fn arc(start: Xy, mid: Xy, end: Xy) -> Result<Vec<Xy>, String> {
    let (m, e) = (sub(mid, start), sub(end, start));
    let det = 2. * cross(m, e);
    if det.abs() <= EPS {
        return Err("Collinear points in board outline arc".into());
    }
    let (m2, e2) = (dot(m, m), dot(e, e));
    let centre = add(
        start,
        [(m2 * e[1] - e2 * m[1]) / det, (m[0] * e2 - e[0] * m2) / det],
    );
    let radius = distance(centre, start);
    let angle = |p| {
        let [x, y] = sub(p, centre);
        y.atan2(x)
    };
    let from = angle(start);
    let length = |p| (angle(p) - from).rem_euclid(std::f64::consts::TAU);
    let sweep = length(end)
        - if length(mid) > length(end) {
            std::f64::consts::TAU
        } else {
            0.
        };
    let count = arc_steps(radius, sweep).max(2);
    let mut result = vec![start];
    result.extend((1..count).map(|i| {
        let (s, c) = (from + sweep * i as f64 / count as f64).sin_cos();
        add(centre, [radius * c, radius * s])
    }));
    result.push(end);
    Ok(result)
}

fn valid_point(p: Xy) -> bool {
    p.into_iter().all(|n| n.is_finite() && n.abs() < 10_000.)
}
fn positive(x: f64) -> bool {
    x.is_finite() && x > EPS && x < 10_000.
}

fn validate(pcb: &Pcb) -> Result<(), String> {
    let r = pcb.rules;
    if ![
        r.track_width,
        r.clearance,
        r.edge_clearance,
        r.via_diameter,
        r.via_drill,
    ]
    .into_iter()
    .all(positive)
        || r.via_drill >= r.via_diameter
    {
        return Err("Invalid routing rules".into());
    }
    let mut references = std::collections::BTreeSet::new();
    for f in &pcb.footprints {
        if !valid_point(f.at)
            || !f.rotation_deg.is_finite()
            || !references.insert(&f.reference)
            || f.pads.iter().any(|p| {
                !valid_point(f.pad_position(p))
                    || !p.rotation_deg.is_finite()
                    || !p.size.into_iter().all(positive)
                    || p.net.0 >= pcb.nets.len()
                    || p.drill.is_some_and(|d| !positive(d))
            })
        {
            return Err(format!("Invalid footprint {}", f.reference));
        }
    }
    if pcb.tracks.iter().any(|t| {
        !valid_point(t.start)
            || !valid_point(t.end)
            || !positive(t.width)
            || t.net.0 >= pcb.nets.len()
    }) || pcb.vias.iter().any(|v| {
        !valid_point(v.at)
            || !positive(v.diameter)
            || !positive(v.drill)
            || v.drill >= v.diameter
            || v.net.0 >= pcb.nets.len()
    }) {
        return Err("Invalid track or via geometry".into());
    }
    Ok(())
}

/// Side of the square buckets copper is filed in, so a clearance check only
/// looks at what's nearby.
const CELL: f64 = 2.;

#[derive(Clone)]
struct Region {
    loops: Vec<Vec<Xy>>,
    edges: Vec<(Xy, Xy)>,
    copper: Vec<Item>,
    /// Which copper items touch each bucket, in the order they were added.
    grid: HashMap<[i32; 2], Vec<usize>, Quick>,
    /// Copper too big to file in buckets: always checked.
    wide: Vec<usize>,
    clearance: f64,
    edge_clearance: f64,
}

fn cell_range((lo, hi): (Xy, Xy), margin: f64) -> ([i32; 2], [i32; 2]) {
    let cell = |x: f64| (x / CELL).floor().clamp(-1e6, 1e6) as i32;
    (
        [cell(lo[0] - margin), cell(lo[1] - margin)],
        [cell(hi[0] + margin), cell(hi[1] + margin)],
    )
}

/// Buckets past this many, an item goes on the always-checked list.
const MAX_CELLS: i64 = 1024;

fn cell_count(range: ([i32; 2], [i32; 2])) -> i64 {
    let (lo, hi) = range;
    (i64::from(hi[0]) - i64::from(lo[0]) + 1) * (i64::from(hi[1]) - i64::from(lo[1]) + 1)
}

fn cells(range: ([i32; 2], [i32; 2])) -> impl Iterator<Item = [i32; 2]> {
    let (lo, hi) = range;
    (lo[0]..=hi[0]).flat_map(move |x| (lo[1]..=hi[1]).map(move |y| [x, y]))
}

impl Region {
    fn new(pcb: &Pcb) -> Result<Self, String> {
        validate(pcb)?;
        let loops = outline(pcb)?;
        let edges = loops.iter().flat_map(|p| segments(p)).collect();
        let mut region = Self {
            loops,
            edges,
            copper: Vec::new(),
            grid: HashMap::default(),
            wide: Vec::new(),
            clearance: pcb.rules.clearance,
            edge_clearance: pcb.rules.edge_clearance,
        };
        for item in items(pcb) {
            region.push(item);
        }
        Ok(region)
    }

    fn push(&mut self, item: Item) {
        let index = self.copper.len();
        let range = cell_range(item.bounds, 0.);
        if cell_count(range) > MAX_CELLS {
            self.wide.push(index);
        } else {
            for key in cells(range) {
                self.grid.entry(key).or_default().push(index);
            }
        }
        self.copper.push(item);
    }

    /// Forget the copper added since there were `count` items.
    fn truncate(&mut self, count: usize) {
        while self.copper.len() > count {
            let item = self.copper.pop().expect("more copper than count");
            let index = self.copper.len();
            let range = cell_range(item.bounds, 0.);
            if cell_count(range) > MAX_CELLS {
                self.wide.pop();
                continue;
            }
            for key in cells(range) {
                if let Some(list) = self.grid.get_mut(&key) {
                    if list.last() == Some(&index) {
                        list.pop();
                    }
                }
            }
        }
    }

    fn clear(&self, shape: &Shape, net: NetId, layers: u8) -> bool {
        let bounds = shape.bounds();
        let ok = |item: &Item| {
            item.layers & layers == 0
                || (item.net == net && item.kind != Kind::Hole)
                || !bounds_close(bounds, item.bounds, self.clearance)
                || shape_gap(&item.shape, shape) + EPS >= self.clearance
        };
        if !shape.clears_edge(&self.edges, &self.loops, self.edge_clearance) {
            return false;
        }
        let range = cell_range(bounds, self.clearance);
        if cell_count(range) > MAX_CELLS {
            return self.copper.iter().all(ok);
        }
        cells(range)
            .filter_map(|key| self.grid.get(&key))
            .flatten()
            .chain(&self.wide)
            .all(|&i| ok(&self.copper[i]))
    }
}

/// Disjoint components for copper and diagram connectivity.
#[derive(Clone)]
pub struct Components(Vec<usize>);

impl Components {
    pub fn new(count: usize) -> Self {
        Self((0..count).collect())
    }

    pub fn root(&mut self, mut x: usize) -> usize {
        while self.0[x] != x {
            self.0[x] = self.0[self.0[x]];
            x = self.0[x];
        }
        x
    }

    pub fn join(&mut self, a: usize, b: usize) -> bool {
        let a = self.root(a);
        let b = self.root(b);
        self.0[b] = a;
        a != b
    }
}

fn connected(items: &[Item]) -> Components {
    let mut sets = Components::new(items.len());
    for (i, a) in items.iter().enumerate() {
        if a.net == NetId(0) || a.kind == Kind::Hole {
            continue;
        }
        for (j, b) in items[..i].iter().enumerate() {
            if b.kind != Kind::Hole
                && a.net == b.net
                && a.layers & b.layers != 0
                && bounds_close(a.bounds, b.bounds, EPS)
                && shape_gap(&a.shape, &b.shape) <= EPS
            {
                sets.join(i, j);
            }
        }
    }
    sets
}

fn mst(copper: &[Item]) -> Vec<Airwire> {
    let mut components = connected(copper);
    let mut pads = BTreeMap::<NetId, Vec<usize>>::new();
    for (i, item) in copper.iter().enumerate() {
        if item.kind == Kind::Pad && item.net != NetId(0) {
            pads.entry(item.net).or_default().push(i);
        }
    }
    let mut result = Vec::new();
    for (net, terminals) in pads {
        let mut links = Vec::new();
        for (i, &a) in terminals.iter().enumerate() {
            for &b in &terminals[..i] {
                if components.root(a) != components.root(b) {
                    links.push((distance(copper[a].at, copper[b].at), a, b));
                }
            }
        }
        links.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| (a.1, a.2).cmp(&(b.1, b.2)))
        });
        for (_, a, b) in links {
            if components.join(a, b) {
                result.push(Airwire {
                    net,
                    start: copper[a].at,
                    end: copper[b].at,
                });
            }
        }
    }
    result
}

pub fn ratsnest(pcb: &Pcb) -> Vec<Airwire> {
    validate(pcb).map_or_else(|_| Vec::new(), |()| mst(&items(pcb)))
}

/// A physical drill crosses the entire board, independent of its copper net.
fn drills(pcb: &Pcb) -> impl Iterator<Item = (Xy, f64, String)> + '_ {
    pcb.footprints
        .iter()
        .flat_map(|f| {
            f.pads.iter().filter_map(move |p| {
                let drill = p.drill?;
                Some((f.pad_position(p), drill, format!("{} pad {}", f.reference, p.number)))
            })
        })
        .chain(pcb.vias.iter().enumerate().map(|(i, v)| {
            (v.at, v.drill, format!("via {}", i + 1))
        }))
}

fn drills_overlap(a: Xy, a_diameter: f64, b: Xy, b_diameter: f64) -> bool {
    distance(a, b) + EPS < (a_diameter + b_diameter) * 0.5
}

pub fn drc(pcb: &Pcb) -> Vec<Issue> {
    let region = match Region::new(pcb) {
        Ok(region) => region,
        Err(detail) => {
            return vec![Issue {
                rule: Rule::Geometry,
                at: [0.; 2],
                side: None,
                detail,
            }]
        }
    };
    let mut result = Vec::new();
    for track in &pcb.tracks {
        if track.width + EPS < pcb.rules.track_width {
            result.push(Issue {
                rule: Rule::Width,
                at: mid(track.start, track.end),
                side: Some(track.side),
                detail: format!(
                    "Track is {:.3} mm wide; minimum {:.3} mm",
                    track.width, pcb.rules.track_width
                ),
            });
        }
    }
    for via in &pcb.vias {
        if via.diameter + EPS < pcb.rules.via_diameter
            || via.drill + EPS < pcb.rules.via_drill
            || via.diameter - via.drill + EPS < pcb.rules.via_diameter - pcb.rules.via_drill
        {
            result.push(Issue {
                rule: Rule::Width,
                at: via.at,
                side: None,
                detail: "Via diameter, drill, or annular ring is below the routing rules".into(),
            });
        }
    }
    // Copper on the same net is allowed to overlap, but physical drill hits
    // cannot overlap merely because they share a net. Check imported boards
    // and moved footprints too, not only holes created by the via tool.
    let holes: Vec<_> = drills(pcb).collect();
    for (i, (a, a_diameter, a_name)) in holes.iter().enumerate() {
        for (b, b_diameter, b_name) in &holes[..i] {
            if drills_overlap(*a, *a_diameter, *b, *b_diameter) {
                result.push(Issue {
                    rule: Rule::Geometry,
                    at: mid(*a, *b),
                    side: None,
                    detail: format!("Overlapping drill holes: {a_name} and {b_name}"),
                });
            }
        }
    }
    for (i, a) in region.copper.iter().enumerate() {
        if !a
            .shape
            .clears_edge(&region.edges, &region.loops, region.edge_clearance)
        {
            result.push(Issue {
                rule: Rule::EdgeClearance,
                at: a.at,
                side: one_side(a.layers),
                detail: format!(
                    "Feature is outside the outline or within {:.3} mm of an edge",
                    region.edge_clearance
                ),
            });
        }
        for b in &region.copper[..i] {
            let both = a.layers & b.layers;
            let same_net =
                a.net != NetId(0) && a.net == b.net && a.kind != Kind::Hole && b.kind != Kind::Hole;
            if both == 0 || same_net || !bounds_close(a.bounds, b.bounds, region.clearance) {
                continue;
            }
            let gap = shape_gap(&a.shape, &b.shape);
            if gap + EPS < region.clearance {
                result.push(Issue {
                    rule: Rule::Clearance,
                    at: mid(a.at, b.at),
                    side: one_side(both),
                    detail: format!(
                        "Clearance {:.3} mm between {} and {}; minimum {:.3} mm",
                        gap.max(0.),
                        display_net(pcb, a.net),
                        display_net(pcb, b.net),
                        region.clearance
                    ),
                });
            }
        }
    }
    result.extend(mst(&region.copper).into_iter().map(|link| Issue {
        rule: Rule::Unrouted,
        at: mid(link.start, link.end),
        side: None,
        detail: format!("{} still needs a connection", display_net(pcb, link.net)),
    }));
    result
}

fn one_side(layers: u8) -> Option<Side> {
    match layers {
        1 => Some(Side::Top),
        2 => Some(Side::Bottom),
        _ => None,
    }
}

fn display_net(pcb: &Pcb, net: NetId) -> &str {
    if net == NetId(0) {
        "unassigned copper or hole"
    } else {
        pcb.net_name(net)
    }
}

/// Find an obstacle-free route on one layer. This is a bounded local search.
/// Start/end keep their exact pad coordinates even when off the search grid.
pub fn route(pcb: &Pcb, net: NetId, side: Side, start: Xy, end: Xy) -> Result<Vec<Track>, String> {
    if net == NetId(0) || net.0 >= pcb.nets.len() || !valid_point(start) || !valid_point(end) {
        return Err("Start a route from a pad with an assigned net.".into());
    }
    let region = Region::new(pcb)?;
    let cancel = AtomicBool::new(false);
    let spent = Meter::new(&cancel);
    route_in(
        &region,
        pcb.rules.track_width,
        net,
        side,
        start,
        end,
        65_000,
        0.,
        &spent,
    )
}

/// [`route`] against copper already gathered, with a search budget.
#[allow(clippy::too_many_arguments)]
fn route_in(
    region: &Region,
    width: f64,
    net: NetId,
    side: Side,
    start: Xy,
    end: Xy,
    budget: usize,
    room: f64,
    spent: &Meter<'_>,
) -> Result<Vec<Track>, String> {
    let layer = mask(side);
    let clear = |a, b| region.clear(&stroke(a, b, width), net, layer);
    // With `room`, steps that pass closer than that to other copper cost
    // triple, so tracks keep out of gaps between pads unless they must.
    let cost = |a, b, length: f64| {
        if room > 0. && !region.clear(&stroke(a, b, width + 2. * room), net, layer) {
            length * 3.
        } else {
            length
        }
    };
    if !clear(start, start) || !clear(end, end) {
        return Err("Route endpoint violates clearance. Move it or choose another layer.".into());
    }
    let points = if let Some(points) = elbow(start, end, &clear) {
        points
    } else {
        let step = (width * 0.6).clamp(0.08, 0.35);
        let path = search(start, end, step, budget, spent, &clear, &cost)?;
        straighten(&path, &clear)
    };
    let mut tracks: Vec<Track> = Vec::new();
    for pair in points.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        if distance(a, b) <= EPS {
            continue;
        }
        if let Some(last) = tracks.last_mut().filter(|last| {
            let (before, after) = (sub(last.end, last.start), sub(b, a));
            cross(before, after).abs() <= EPS && dot(before, after) > 0.
        }) {
            last.end = b;
        } else {
            tracks.push(Track {
                side,
                start: a,
                end: b,
                width,
                net,
            });
        }
    }
    Ok(tracks)
}

pub fn via(pcb: &Pcb, net: NetId, at: Xy) -> Result<Via, String> {
    if net == NetId(0) || net.0 >= pcb.nets.len() || !valid_point(at) {
        return Err("A via needs a valid position and assigned net.".into());
    }
    let region = Region::new(pcb)?;
    via_in(&region, pcb, net, at)
}

/// [`via`] against copper already gathered.
fn via_in(region: &Region, pcb: &Pcb, net: NetId, at: Xy) -> Result<Via, String> {
    let (diameter, drill) = (pcb.rules.via_diameter, pcb.rules.via_drill);
    if !region.clear(&disk(at, diameter / 2.), net, 3) {
        return Err("Via violates clearance on at least one layer.".into());
    }
    if drills(pcb).any(|(other, diameter, _)| drills_overlap(at, drill, other, diameter)) {
        return Err("Via drill overlaps an existing hole.".into());
    }
    Ok(Via {
        at,
        diameter,
        drill,
        net,
    })
}

fn elbow(start: Xy, end: Xy, clear: &impl Fn(Xy, Xy) -> bool) -> Option<Vec<Xy>> {
    let [x, y] = sub(end, start);
    let short = x.abs().min(y.abs());
    let diagonal = [short.copysign(x), short.copysign(y)];
    [add(start, diagonal), sub(end, diagonal)]
        .into_iter()
        .find(|&k| clear(start, k) && clear(k, end))
        .map(|k| vec![start, k, end])
}

/// Pull a grid path tight: from each corner, jump to the furthest later
/// corner that one straight or one elbowed (45°) run can reach in the clear.
/// Grid searches zig-zag between equally short moves; this irons them out.
fn straighten(path: &[Xy], clear: &impl Fn(Xy, Xy) -> bool) -> Vec<Xy> {
    let mut result = vec![path[0]];
    let mut i = 0;
    while i + 1 < path.len() {
        let (next, knee) = (i + 2..path.len())
            .rev()
            .find_map(|j| Some((j, elbow(path[i], path[j], clear)?[1])))
            .unwrap_or((i + 1, path[i]));
        result.push(knee);
        result.push(path[next]);
        i = next;
    }
    result
}

type Cell = [i32; 2];

/// A plain multiply-and-rotate hash for grid cells: the search and the copper
/// buckets look cells up millions of times, and they need no protection
/// against crafted keys.
#[derive(Default, Clone, Copy)]
struct CellHasher(u64);

impl std::hash::Hasher for CellHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(u64::from(n));
    }
    fn write_i32(&mut self, n: i32) {
        self.write_u64(u64::from(n as u32));
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(26) ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

type Quick = std::hash::BuildHasherDefault<CellHasher>;
#[derive(Clone, Copy)]
struct Queue {
    point: Cell,
    score: f64,
    cost: f64,
}
impl PartialEq for Queue {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Queue {}
impl PartialOrd for Queue {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Queue {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.cost.total_cmp(&other.cost))
            .then_with(|| self.point.cmp(&other.point))
    }
}

fn octile([x, y]: Xy) -> f64 {
    let (x, y) = (x.abs(), y.abs());
    x.max(y) + (std::f64::consts::SQRT_2 - 1.) * x.min(y)
}

fn search(
    start: Xy,
    end: Xy,
    step: f64,
    mut budget: usize,
    spent: &Meter<'_>,
    clear: &impl Fn(Xy, Xy) -> bool,
    cost: &impl Fn(Xy, Xy, f64) -> f64,
) -> Result<Vec<Xy>, String> {
    let world = |p: Cell| add(start, p.map(|x| f64::from(x) * step));
    let mut visited: HashMap<Cell, (f64, Cell), Quick> = HashMap::default();
    visited.insert([0, 0], (0., [0, 0]));
    let mut queue = BinaryHeap::from([Queue {
        point: [0, 0],
        cost: 0.,
        score: octile(sub(end, start)),
    }]);
    let step_cost = cost;
    while let Some(Queue { point, cost, .. }) = queue.pop() {
        spent.check_stop()?;
        if cost > visited[&point].0 + EPS {
            continue;
        }
        let at = world(point);
        let remaining = octile(sub(end, at));
        if remaining < step * 4. {
            if let Some(mut tail) = elbow(at, end, clear) {
                let mut prefix = Vec::new();
                let mut cursor = point;
                while cursor != [0, 0] {
                    cursor = visited[&cursor].1;
                    prefix.push(world(cursor));
                }
                prefix.reverse();
                prefix.append(&mut tail);
                return Ok(prefix);
            }
        }
        if budget == 0 {
            break;
        }
        budget -= 1;
        spent.set(spent.get() + 1);
        let diagonal = step * std::f64::consts::SQRT_2;
        for [dx, dy] in [
            [1, 0],
            [0, 1],
            [-1, 0],
            [0, -1],
            [1, 1],
            [1, -1],
            [-1, 1],
            [-1, -1],
        ] {
            let neighbor = [point[0] + dx, point[1] + dy];
            let xyz = world(neighbor);
            let length = if dx != 0 && dy != 0 { diagonal } else { step };
            let next_cost = cost + step_cost(at, xyz, length);
            if visited
                .get(&neighbor)
                .is_some_and(|(old, _)| *old <= next_cost + EPS)
                || !clear(at, xyz)
            {
                continue;
            }
            visited.insert(neighbor, (next_cost, point));
            queue.push(Queue {
                point: neighbor,
                cost: next_cost,
                score: next_cost + octile(sub(end, xyz)),
            });
        }
    }
    Err("No clear route in the search area. Add a waypoint or switch layers with a via.".into())
}

/// What re-routing the whole board did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wired {
    /// Connections given copper.
    pub routed: usize,
    /// Connections still missing, like "U1.3 → R2.1".
    pub unrouted: Vec<String>,
    /// Vias placed to hop between sides.
    pub vias: usize,
}

/// Search budgets: a whole connection on one side, and one leg of a hop.
const WHOLE: usize = 30_000;
const LEG: usize = 12_000;
/// How many via spots to try per connection before giving up on it.
const VIA_TRIES: usize = 5;
const HOP_TRIES: usize = 3;
/// How many times one stuck connection may tear up the nets in its way.
const RIP_TRIES: usize = 3;
/// Search steps for the whole board, all goes together; past this, only
/// direct and elbowed tracks are tried, so a hopeless board still finishes
/// quickly.
const TOTAL: usize = 4_000_000;

/// A pad as the router sees it: where, which net, which sides it has copper on.
struct Terminal {
    at: Xy,
    net: NetId,
    layers: u8,
    name: String,
}

/// Every pad, in the same order as [`items`] lists them.
fn terminals(pcb: &Pcb) -> Vec<Terminal> {
    pcb.footprints
        .iter()
        .flat_map(|part| {
            part.pads.iter().map(move |pad| Terminal {
                at: part.pad_position(pad),
                net: pad.net,
                layers: match pad.kind {
                    PadKind::Hole => 0,
                    PadKind::Smd => mask(part.side),
                    PadKind::ThroughHole => 3,
                },
                name: format!("{}.{}", part.reference, pad.number),
            })
        })
        .collect()
}

#[derive(Clone, Copy)]
struct Link {
    net: NetId,
    a: usize,
    b: usize,
    length: f64,
}

/// The shortest set of pad-to-pad connections that joins each net, skipping
/// pads that already touch.
fn links(pads: &[Item], terminals: &[Terminal]) -> Vec<Link> {
    let mut sets = connected(pads);
    let mut nets = BTreeMap::<NetId, Vec<usize>>::new();
    for (i, t) in terminals.iter().enumerate() {
        if t.net != NetId(0) && t.layers != 0 {
            nets.entry(t.net).or_default().push(i);
        }
    }
    let mut result = Vec::new();
    for (net, members) in nets {
        let mut pairs = Vec::new();
        for (i, &a) in members.iter().enumerate() {
            for &b in &members[..i] {
                pairs.push((distance(terminals[a].at, terminals[b].at), b, a));
            }
        }
        pairs.sort_by(|x, y| {
            x.0.total_cmp(&y.0)
                .then_with(|| (x.1, x.2).cmp(&(y.1, y.2)))
        });
        for (length, a, b) in pairs {
            if sets.join(a, b) {
                result.push(Link { net, a, b, length });
            }
        }
    }
    result
}

fn flip(side: Side) -> Side {
    match side {
        Side::Top => Side::Bottom,
        Side::Bottom => Side::Top,
    }
}

/// Where a connection starts or ends, and the sides it can be reached on.
#[derive(Clone, Copy, PartialEq)]
struct End {
    at: Xy,
    layers: u8,
}

/// Cut the front off a path for as long as it runs over existing copper,
/// tested every 0.05 mm, so it starts where it leaves that copper. Short
/// overlaps, like two tracks fanning out of one pad, are left alone.
fn trim_start(path: &[Xy], covered: impl Fn(Xy) -> bool) -> Vec<Xy> {
    let mut cut = None;
    let mut run = 0.;
    'walk: for (k, pair) in path.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let steps = (distance(a, b) / 0.05).ceil().max(1.) as usize;
        for n in 0..=steps {
            let t = n as f64 / steps as f64;
            let p = add(a, sub(b, a).map(|d| d * t));
            if !covered(p) {
                break 'walk;
            }
            if let Some((_, q)) = cut {
                run += distance(q, p);
            }
            cut = Some((k, p));
        }
    }
    match cut {
        Some((k, p)) if run >= 0.5 => std::iter::once(p)
            .chain(path[k + 1..].iter().copied())
            .collect(),
        _ => path.to_vec(),
    }
}

/// A board being wired: the copper kept in step with the search obstacles.
struct Wiring<'a> {
    pcb: Pcb,
    region: Region,
    /// How far tracks try to keep from other copper (0: don't mind).
    room: f64,
    /// Search steps used so far, shared by every go at the board.
    spent: &'a Meter<'a>,
}

type Mark = (usize, usize, usize);

impl Wiring<'_> {
    fn mark(&self) -> Mark {
        (
            self.pcb.tracks.len(),
            self.pcb.vias.len(),
            self.region.copper.len(),
        )
    }

    fn undo(&mut self, (tracks, vias, copper): Mark) {
        self.pcb.tracks.truncate(tracks);
        self.pcb.vias.truncate(vias);
        self.region.truncate(copper);
    }

    fn track(&mut self, net: NetId, side: Side, a: Xy, b: Xy, budget: usize) -> bool {
        if self.spent.stopped() {
            return false;
        }
        let width = self.pcb.rules.track_width;
        let budget = budget.min(TOTAL.saturating_sub(self.spent.get()));
        let found = route_in(
            &self.region,
            width,
            net,
            side,
            a,
            b,
            budget,
            self.room,
            self.spent,
        );
        let Ok(tracks) = found else {
            return false;
        };
        let mut path: Vec<Xy> = tracks.iter().map(|t| t.start).collect();
        path.extend(tracks.last().map(|t| t.end));
        // Where the search ran back along a track of its own net, drop the
        // doubled-up part at either end.
        let on_track = |p: Xy| self.on_track(net, mask(side), p);
        let mut trimmed = trim_start(&path, on_track);
        trimmed.reverse();
        let mut trimmed = trim_start(&trimmed, on_track);
        trimmed.reverse();
        if trimmed.len() >= 2 && distance(trimmed[0], *trimmed.last().unwrap()) > EPS {
            path = trimmed;
        }
        for pair in path.windows(2) {
            if distance(pair[0], pair[1]) <= EPS {
                continue;
            }
            let t = Track {
                side,
                start: pair[0],
                end: pair[1],
                width,
                net,
            };
            self.region.push(track_item(&t));
            self.pcb.tracks.push(t);
        }
        true
    }

    /// Whether `p` is well inside a track of `net` on `layer`.
    fn on_track(&self, net: NetId, layer: u8, p: Xy) -> bool {
        cells(cell_range((p, p), 0.))
            .filter_map(|key| self.region.grid.get(&key))
            .flatten()
            .chain(&self.region.wide)
            .map(|&i| &self.region.copper[i])
            .any(|item| match item.shape {
                Shape::Capsule { a, b, radius } => {
                    item.kind == Kind::Track
                        && item.net == net
                        && item.layers & layer != 0
                        && point_segment(p, a, b) < radius * 0.8
                }
                Shape::Polygon(_) => false,
            })
    }

    fn via(&mut self, net: NetId, at: Xy) -> bool {
        let Ok(v) = via_in(&self.region, &self.pcb, net, at) else {
            return false;
        };
        self.region.push(via_item(&v));
        self.pcb.vias.push(v);
        true
    }

    /// Every copper item joined to item `start` (a pad, here) through
    /// copper of its own net.
    fn component(&self, net: NetId, start: usize) -> Vec<usize> {
        let copper = &self.region.copper;
        let mut rest: Vec<usize> = (0..copper.len())
            .filter(|&i| i != start && copper[i].net == net && copper[i].kind != Kind::Hole)
            .collect();
        let mut found = vec![start];
        let mut k = 0;
        while k < found.len() {
            let item = &copper[found[k]];
            let (touching, apart): (Vec<usize>, Vec<usize>) = rest.into_iter().partition(|&j| {
                item.layers & copper[j].layers != 0
                    && bounds_close(item.bounds, copper[j].bounds, EPS)
                    && shape_gap(&item.shape, &copper[j].shape) <= EPS
            });
            found.extend(touching);
            rest = apart;
            k += 1;
        }
        found
    }

    /// Places a new track could start or end on this copper item, and which
    /// sides they're on: the middle of a pad or via, either end of a track.
    fn ends(&self, i: usize) -> Vec<End> {
        let item = &self.region.copper[i];
        let end = |at| End {
            at,
            layers: item.layers,
        };
        match (&item.shape, item.kind) {
            (Shape::Capsule { a, b, .. }, Kind::Track) => vec![end(*a), end(*b)],
            _ => vec![end(item.at)],
        }
    }

    /// The point on copper item `i` nearest `toward`.
    fn nearest_on(&self, i: usize, toward: Xy) -> End {
        let item = &self.region.copper[i];
        match (&item.shape, item.kind) {
            (Shape::Capsule { a, b, .. }, Kind::Track) => {
                let v = sub(*b, *a);
                let length = dot(v, v);
                let t = if length <= EPS * EPS {
                    0.
                } else {
                    (dot(sub(toward, *a), v) / length).clamp(0., 1.)
                };
                let at = add(*a, [v[0] * t, v[1] * t]).map(|x| (x * 1e4).round() / 1e4);
                End {
                    at,
                    layers: item.layers,
                }
            }
            _ => End {
                at: item.at,
                layers: item.layers,
            },
        }
    }

    /// The closest pair of points between two separate pieces of a net, so a
    /// new connection can tee into copper already laid rather than always
    /// running pad to pad.
    fn closest(&self, from: &[usize], to: &[usize]) -> Option<(End, End)> {
        let mut best: Option<(f64, End, End)> = None;
        let mut consider = |p: End, q: End| {
            let d = distance(p.at, q.at);
            if best.as_ref().is_none_or(|b| d < b.0 - 1e-6) {
                best = Some((d, p, q));
            }
        };
        for &i in from {
            for p in self.ends(i) {
                for &j in to {
                    consider(p, self.nearest_on(j, p.at));
                }
            }
        }
        for &j in to {
            for q in self.ends(j) {
                for &i in from {
                    consider(self.nearest_on(i, q.at), q);
                }
            }
        }
        best.map(|(_, p, q)| (p, q))
    }

    /// Spots for a via around the given points, off every pad, nearest first.
    fn via_spots(&self, around: &[Xy], cost: impl Fn(Xy) -> f64) -> Vec<Xy> {
        let keep = self.pcb.rules.via_diameter / 2. + self.region.clearance;
        let mut spots = Vec::new();
        for &centre in around {
            for radius in [0.9, 1.4, 2.0, 2.8, 4.0] {
                for k in 0..8 {
                    let (s, c) = (k as f64 * std::f64::consts::FRAC_PI_4).sin_cos();
                    let at = add(centre, [radius * c, radius * s]);
                    let at = at.map(|x| (x * 1e4).round() / 1e4);
                    let off_pads = self
                        .region
                        .copper
                        .iter()
                        .filter(|item| matches!(item.kind, Kind::Pad | Kind::Hole))
                        .all(|item| shape_gap(&item.shape, &disk(at, 0.)) >= keep);
                    if off_pads {
                        spots.push((cost(at), spots.len(), at));
                    }
                }
            }
        }
        spots.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        spots.into_iter().map(|(_, _, at)| at).collect()
    }

    /// Copper from `a` to `b` on one side, whichever reaches.
    fn flat(&mut self, net: NetId, a: End, b: End) -> bool {
        let shared = a.layers & b.layers;
        [Side::Top, Side::Bottom]
            .into_iter()
            .any(|side| shared & mask(side) != 0 && self.track(net, side, a.at, b.at, WHOLE))
    }

    /// Copper from `a` to `b` that changes sides: hopping across through one
    /// via, else ducking under through two. Returns whether it got there.
    fn hop(&mut self, net: NetId, a: End, b: End) -> bool {
        if self.spent.stopped() {
            return false;
        }
        let shared = a.layers & b.layers;
        // One via: start on a side `a` has, finish on the other.
        let middle = mid(a.at, b.at);
        let along = |v: Xy| octile(sub(v, a.at)) + octile(sub(b.at, v));
        let spots = self.via_spots(&[middle, a.at, b.at], along);
        for side in [Side::Top, Side::Bottom] {
            let other = flip(side);
            if a.layers & mask(side) == 0 || b.layers & mask(other) == 0 {
                continue;
            }
            let mut tries = 0;
            for &v in &spots {
                if tries == VIA_TRIES || self.spent.stopped() {
                    break;
                }
                let mark = self.mark();
                if !self.via(net, v) {
                    continue;
                }
                tries += 1;
                if self.track(net, side, a.at, v, LEG) && self.track(net, other, v, b.at, LEG) {
                    return true;
                }
                self.undo(mark);
            }
        }
        // Two vias: both pads on one side only, so duck under on the other.
        if shared.count_ones() == 1 && !self.spent.stopped() {
            let side = if shared == 1 { Side::Top } else { Side::Bottom };
            let near_a = self.via_spots(&[a.at], |v| along(v) + distance(v, a.at));
            let near_b = self.via_spots(&[b.at], |v| along(v) + distance(v, b.at));
            let mut first = 0;
            for &v1 in &near_a {
                if first == HOP_TRIES || self.spent.stopped() {
                    break;
                }
                let start = self.mark();
                if !(self.via(net, v1) && self.track(net, side, a.at, v1, LEG)) {
                    self.undo(start);
                    continue;
                }
                first += 1;
                let mut second = 0;
                for &v2 in &near_b {
                    if second == HOP_TRIES || self.spent.stopped() {
                        break;
                    }
                    let end = self.mark();
                    if !(self.via(net, v2) && self.track(net, side, v2, b.at, LEG)) {
                        self.undo(end);
                        continue;
                    }
                    second += 1;
                    if self.track(net, flip(side), v1, v2, WHOLE) {
                        return true;
                    }
                    self.undo(end);
                }
                self.undo(start);
            }
        }
        false
    }
}

impl<'a> Wiring<'a> {
    fn new(pcb: Pcb, room: f64, spent: &'a Meter<'a>) -> Result<Self, String> {
        Ok(Self {
            region: Region::new(&pcb)?,
            pcb,
            room,
            spent,
        })
    }

    /// Give one connection copper unless copper already joins its pads:
    /// first teeing into the nearest copper of each side, then pad to pad.
    fn wire(&mut self, link: &Link, terminals: &[Terminal]) -> bool {
        let from = self.component(link.net, link.a);
        if from.contains(&link.b) {
            return true;
        }
        let to = self.component(link.net, link.b);
        let pad = |t: &Terminal| End {
            at: t.at,
            layers: t.layers,
        };
        let pads = (pad(&terminals[link.a]), pad(&terminals[link.b]));
        let mut tries = vec![pads];
        if let Some(tee) = self.closest(&from, &to) {
            if tee != pads {
                tries.insert(0, tee);
            }
        }
        // Every way on one side first; changing sides costs vias, so only
        // the best pair of ends gets that.
        tries.iter().any(|&(a, b)| self.flat(link.net, a, b))
            || self.hop(link.net, tries[0].0, tries[0].1)
    }

    /// Wire every connection in turn. Returns the ones that failed.
    fn wire_all(&mut self, order: &[usize], links: &[Link], terminals: &[Terminal]) -> Vec<usize> {
        let spent = self.spent;
        order
            .iter()
            .copied()
            .take_while(|_| !spent.stopped())
            .filter(|&i| !self.wire(&links[i], terminals))
            .collect()
    }

    /// Nets whose tracks or vias are too close to the copper added since
    /// `mark` on another board.
    fn in_the_way(&self, other: &Wiring<'_>, (tracks, vias, _): Mark) -> BTreeSet<NetId> {
        let new = other.pcb.tracks[tracks..]
            .iter()
            .map(track_item)
            .chain(other.pcb.vias[vias..].iter().map(via_item));
        let mut nets = BTreeSet::new();
        for item in new {
            let range = cell_range(item.bounds, self.region.clearance);
            for &i in cells(range)
                .filter_map(|key| self.region.grid.get(&key))
                .flatten()
                .chain(&self.region.wide)
            {
                let old = &self.region.copper[i];
                if matches!(old.kind, Kind::Track | Kind::Via)
                    && old.net != item.net
                    && old.layers & item.layers != 0
                    && bounds_close(old.bounds, item.bounds, self.region.clearance)
                    && shape_gap(&old.shape, &item.shape) + EPS < self.region.clearance
                {
                    nets.insert(old.net);
                }
            }
        }
        nets
    }

    fn unjoined(&self) -> usize {
        mst(&self.region.copper).len()
    }
}

/// One go at wiring a bare board: every connection in turn, then stuck ones
/// tearing up the nets in their way. Returns the best board seen and how
/// many connections it leaves over.
fn wire_board(
    bare: &Pcb,
    room: f64,
    spent: &Meter<'_>,
    links: &[Link],
    order: &[usize],
    terminals: &[Terminal],
) -> Result<(usize, Pcb), String> {
    spent.check_stop()?;
    let mut work = Wiring::new(bare.clone(), room, spent)?;
    let mut failed = work.wire_all(order, links, terminals);
    spent.check_stop()?;
    let mut left = work.unjoined();
    // Each stuck connection gets a few goes at pushing through: routed as
    // though the other nets' tracks weren't there, the nets in its way torn
    // up, and everything not joined routed again. A go that leaves no more
    // connections over is kept, so the board can shuffle towards a layout
    // where everything fits; the best board seen wins.
    let mut tried = BTreeMap::<usize, usize>::new();
    let mut best = (left, work.pcb.clone());
    while best.0 > 0 && spent.get() < TOTAL && !spent.stopped() {
        let Some(&stuck) = failed
            .iter()
            .find(|i| tried.get(*i).is_none_or(|&n| n < RIP_TRIES))
        else {
            break;
        };
        *tried.entry(stuck).or_default() += 1;
        let link = links[stuck];
        let mut alone = work.pcb.clone();
        alone.tracks.retain(|t| t.net == link.net);
        alone.vias.retain(|v| v.net == link.net);
        let mut alone = Wiring::new(alone, room, spent)?;
        let mark = alone.mark();
        if !alone.wire(&link, terminals) {
            continue;
        }
        let victims = work.in_the_way(&alone, mark);
        let mut torn = work.pcb.clone();
        torn.tracks.retain(|t| !victims.contains(&t.net));
        torn.vias.retain(|v| !victims.contains(&v.net));
        torn.tracks.extend_from_slice(&alone.pcb.tracks[mark.0..]);
        torn.vias.extend_from_slice(&alone.pcb.vias[mark.1..]);
        let mut trial = Wiring::new(torn, room, spent)?;
        let trial_failed = trial.wire_all(order, links, terminals);
        spent.check_stop()?;
        let trial_left = trial.unjoined();
        if trial_left <= left {
            if trial_left < best.0 {
                best = (trial_left, trial.pcb.clone());
            }
            (work, failed, left) = (trial, trial_failed, trial_left);
        }
    }
    Ok(best)
}

/// Clear the board's tracks and vias and route every connection again, one
/// at a time, short ones first, each new track an obstacle for the next. A
/// connection tees into the nearest copper of its net, on one side if it
/// can, else hopping sides through vias; stuck ones tear up the nets in
/// their way and have them routed again. If that still leaves some over, the
/// whole board is tried once more with tracks keeping clear of other copper
/// where they can, and the better board is kept. Whatever still can't be
/// routed is left as an airwire and listed; everything else is kept.
pub fn tidy_wiring(pcb: &mut Pcb) -> Result<Wired, String> {
    tidy_wiring_with(pcb, &AtomicBool::new(false))
}

/// [`tidy_wiring`] that can be stopped: once `cancel` is set the search gives
/// up and this returns `Err("Stopped")`, leaving `pcb` untouched.
pub fn tidy_wiring_with(pcb: &mut Pcb, cancel: &AtomicBool) -> Result<Wired, String> {
    let spent = Meter::new(cancel);
    spent.check_stop()?;
    let mut bare = pcb.clone();
    bare.tracks.clear();
    bare.vias.clear();
    let (terminals, links) = {
        let start = Wiring::new(bare.clone(), 0., &spent)?;
        let terminals = terminals(&bare);
        let links = links(&start.region.copper, &terminals);
        (terminals, links)
    };
    let mut order: Vec<usize> = (0..links.len()).collect();
    order.sort_by(|&x, &y| {
        let key = |l: &Link| (l.length * 1e4).round() as i64;
        key(&links[x]).cmp(&key(&links[y])).then(x.cmp(&y))
    });
    let mut best: Option<(usize, Pcb)> = None;
    for room in [0., bare.rules.clearance * 2.] {
        let (left, wired) = wire_board(&bare, room, &spent, &links, &order, &terminals)?;
        spent.check_stop()?;
        if best.as_ref().is_none_or(|b| left < b.0) {
            best = Some((left, wired));
        }
        if best.as_ref().is_some_and(|b| b.0 == 0) || spent.get() >= TOTAL {
            break;
        }
    }
    let wired = best.expect("one pass ran").1;
    let name = |net: NetId, at: Xy| {
        terminals
            .iter()
            .find(|t| t.net == net && distance(t.at, at) <= EPS)
            .map_or_else(|| format!("{at:?}"), |t| t.name.clone())
    };
    let unrouted: Vec<String> = ratsnest(&wired)
        .into_iter()
        .map(|w| format!("{} → {}", name(w.net, w.start), name(w.net, w.end)))
        .collect();
    spent.check_stop()?;
    let done = Wired {
        routed: links.len() - unrouted.len(),
        unrouted,
        vias: wired.vias.len(),
    };
    *pcb = wired;
    Ok(done)
}

/// Courtyard outline strokes that clear copper/mask openings and the board edge.
pub(crate) fn silk_outline(pcb: &Pcb, side: Side) -> Vec<(Xy, Xy)> {
    let Ok(region) = Region::new(pcb) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for part in pcb.footprints.iter().filter(|p| p.side == side) {
        let Some((a, b)) = part.courtyard else {
            continue;
        };
        let corners = [a, [b[0], a[1]], b, [a[0], b[1]]].map(|p| part.to_board(p));
        lines.extend(segments(&corners).filter(|&(a, b)| {
            let line = stroke(a, b, 0.15);
            let bounds = line.bounds();
            line.clears_edge(&region.edges, &region.loops, 0.20)
                && region
                    .copper
                    .iter()
                    .filter(|c| {
                        c.layers & mask(side) != 0
                            && c.kind != Kind::Track
                            && bounds_close(bounds, c.bounds, 0.17)
                    })
                    .all(|c| shape_gap(&line, &c.shape) >= 0.17)
        }));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(reference: &str, at: Xy, side: Side, net: NetId) -> Footprint {
        let mut part = cad_pcb::library::part("R_0805", reference, at, 0.).unwrap();
        part.value = "Test pad".into();
        part.lib_id = "test".into();
        part.side = side;
        part.courtyard = None;
        part.height_mm = 0.;
        part.pads = vec![Pad {
            number: "1".into(),
            kind: PadKind::Smd,
            shape: PadShape::Circle,
            at: [0., 0.],
            rotation_deg: 0.,
            size: [1., 1.],
            drill: None,
            net,
        }];
        part
    }

    #[test]
    fn two_nets_route_around_an_obstacle_and_drc_catches_point_one_gap() {
        let mut board = Pcb::rectangle(26., 22.);
        let a = board.net("A");
        let b = board.net("B");
        let (left, right, low, high) = ([3., 10.], [23., 10.], [12., 3.], [12., 16.]);
        board.footprints.extend([
            terminal("A1", left, Side::Top, a),
            terminal("A2", right, Side::Top, a),
            terminal("B1", low, Side::Top, b),
            terminal("B2", high, Side::Top, b),
        ]);
        assert_eq!(ratsnest(&board).len(), 2);
        board
            .tracks
            .extend(route(&board, b, Side::Top, low, high).unwrap());
        let walk = route(&board, a, Side::Top, left, right).unwrap();
        assert!(walk.len() >= 3, "{walk:?}");
        assert!(walk.iter().all(|t| {
            let [x, y] = sub(t.end, t.start).map(f64::abs);
            x < EPS || y < EPS || (x - y).abs() < EPS
        }));
        board.tracks.extend(walk);
        assert!(ratsnest(&board).is_empty());
        assert!(drc(&board).is_empty(), "{:?}", drc(&board));
        let t = *board
            .tracks
            .iter()
            .find(|t| t.net == a && distance(t.start, t.end) > 1.)
            .unwrap();
        let [x, y] = sub(t.end, t.start);
        let d = (x.hypot(y)).recip() * (t.width + 0.1);
        let delta = [-y * d, x * d];
        board.tracks[0].start = add(t.start, delta);
        board.tracks[0].end = add(t.end, delta);
        assert!(drc(&board)
            .iter()
            .any(|i| i.rule == Rule::Clearance && i.detail.contains("0.100")));
    }

    #[test]
    fn fabrication_geometry_rejects_overlapping_drills_even_on_one_net() {
        let mut board = Pcb::rectangle(20., 20.);
        let net = board.net("GND");
        let mut first = terminal("J1", [10., 10.], Side::Top, net);
        first.pads[0].kind = PadKind::ThroughHole;
        first.pads[0].drill = Some(0.5);
        let mut second = first.clone();
        second.reference = "J2".into();
        second.side = Side::Bottom;
        second.at = [10.3, 10.];

        let issue = |board: &Pcb| {
            let issues = drc(board);
            assert_eq!(issues.len(), 1, "{issues:?}");
            assert_eq!(issues[0].rule, Rule::Geometry);
            assert_eq!(issues[0].side, None);
            assert!(issues[0].detail.contains("Overlapping drill holes"));
            let error = crate::fab::files(board).unwrap_err();
            assert!(error.contains("Overlapping drill holes"), "{error}");
        };

        // Two pads on the same net can share copper, but not physical drills.
        board.footprints.extend([first, second]);
        issue(&board);
        board.footprints[1].at = [10.7, 10.];
        assert!(drc(&board).is_empty());
        assert!(crate::fab::files(&board).is_ok());

        // A via accidentally left under a moved plated pad.
        board.footprints.pop();
        let v = Via { at: [10.2, 10.], diameter: 0.6, drill: 0.3, net };
        assert!(via(&board, net, v.at).is_err());
        board.vias.push(v);
        issue(&board);
        board.vias[0].at = [10.6, 10.];
        assert!(drc(&board).is_empty());

        // Imported overlapping vias are checked, even without footprints.
        board.footprints.clear();
        board.vias.push(Via { at: [10.7, 10.], ..v });
        issue(&board);
        board.vias[1].at = [11., 10.];
        assert!(drc(&board).is_empty());
        assert!(crate::fab::files(&board).is_ok());
    }

    #[test]
    fn via_joins_layers_and_mst_chooses_shortest_links() {
        let mut board = Pcb::rectangle(20., 15.);
        let net = board.net("signal");
        let (a, b, c) = ([2., 5.], [9., 5.], [16., 5.]);
        board.footprints.extend([
            terminal("P1", a, Side::Top, net),
            terminal("P2", b, Side::Bottom, net),
            terminal("P3", c, Side::Bottom, net),
        ]);
        let links = ratsnest(&board);
        assert_eq!(links.len(), 2);
        assert!(links.iter().all(|r| distance(r.start, r.end) == 7.));
        let through = [5., 5.];
        let v = via(&board, net, through).unwrap();
        board
            .tracks
            .extend(route(&board, net, Side::Top, a, through).unwrap());
        board.vias.push(v);
        board
            .tracks
            .extend(route(&board, net, Side::Bottom, through, b).unwrap());
        board
            .tracks
            .extend(route(&board, net, Side::Bottom, b, c).unwrap());
        assert!(drc(&board).is_empty(), "{:?}", drc(&board));
        board.vias.clear();
        assert_eq!(ratsnest(&board).len(), 1);
    }

    /// Different nets' tracks on one side never come closer than the rules.
    fn no_overlaps(board: &Pcb) {
        for (i, a) in board.tracks.iter().enumerate() {
            for b in &board.tracks[..i] {
                if a.net != b.net && a.side == b.side {
                    let gap =
                        segment_gap(a.start, a.end, b.start, b.end) - (a.width + b.width) / 2.;
                    assert!(
                        gap + EPS >= board.rules.clearance,
                        "{a:?} and {b:?} overlap"
                    );
                }
            }
        }
    }

    /// Four nets whose straight lines all cross in the middle.
    fn crossing_board() -> Pcb {
        let mut board = Pcb::rectangle(30., 30.);
        let pairs = [
            ("A", [4., 15.], [26., 15.]),
            ("B", [15., 4.], [15., 26.]),
            ("C", [5., 5.], [25., 25.]),
            ("D", [5., 25.], [25., 5.]),
        ];
        for (name, p, q) in pairs {
            let net = board.net(name);
            board
                .footprints
                .push(terminal(&format!("{name}1"), p, Side::Top, net));
            board
                .footprints
                .push(terminal(&format!("{name}2"), q, Side::Top, net));
        }
        board
    }

    #[test]
    fn tidy_wiring_routes_crossing_nets_cleanly() {
        let mut board = crossing_board();
        assert_eq!(ratsnest(&board).len(), 4);
        let done = tidy_wiring(&mut board).unwrap();
        assert_eq!(done.routed, 4, "{done:?}");
        assert!(done.unrouted.is_empty(), "{done:?}");
        assert_eq!(done.vias, board.vias.len());
        assert!(ratsnest(&board).is_empty());
        assert!(drc(&board).is_empty(), "{:?}", drc(&board));
        no_overlaps(&board);
        // Again: same clean, identical result.
        let mut again = board.clone();
        assert_eq!(tidy_wiring(&mut again).unwrap(), done);
        assert_eq!(again, board);
    }

    #[test]
    fn tidy_wiring_with_a_stop_flag_set_leaves_the_board_alone() {
        let mut board = crossing_board();
        tidy_wiring(&mut board).unwrap();
        let before = board.clone();
        let stop = AtomicBool::new(true);
        let started = std::time::Instant::now();
        assert_eq!(tidy_wiring_with(&mut board, &stop), Err(STOPPED.into()));
        assert!(started.elapsed().as_secs() < 1);
        assert_eq!(board, before);
    }

    #[test]
    fn router_search_stops_after_cancellation() {
        let cancel = AtomicBool::new(false);
        let spent = Meter::new(&cancel);
        let clear = |_, _| {
            cancel.store(true, AtomicOrdering::Relaxed);
            true
        };
        let result = search([0., 0.], [10., 10.], 0.25, 100, &spent, &clear, &|_, _, d| d);
        assert_eq!(result, Err(STOPPED.into()));
        assert_eq!(spent.get(), 1);
    }

    #[test]
    fn tidy_wiring_cleans_up_messy_overlapping_tracks() {
        let mut board = crossing_board();
        // Straight lines for every net: they all cross in the middle.
        for k in 0..4 {
            let (a, b) = (&board.footprints[2 * k], &board.footprints[2 * k + 1]);
            board.tracks.push(Track {
                side: Side::Top,
                start: a.at,
                end: b.at,
                width: 0.25,
                net: a.pads[0].net,
            });
        }
        let a = board.net("A");
        board.vias.push(Via {
            at: [15., 15.],
            diameter: 0.6,
            drill: 0.3,
            net: a,
        });
        assert!(drc(&board).iter().any(|i| i.rule == Rule::Clearance));
        let done = tidy_wiring(&mut board).unwrap();
        assert!(done.unrouted.is_empty(), "{done:?}");
        assert!(drc(&board).is_empty(), "{:?}", drc(&board));
        no_overlaps(&board);
    }

    #[test]
    fn tidy_wiring_reports_what_it_cannot_reach() {
        // A wall of bare holes, too tight for a track or a via, splits the
        // board. Net A has to cross it; net B stays on one side.
        let mut board = Pcb::rectangle(30., 9.7);
        let a = board.net("A");
        let b = board.net("B");
        board.footprints.extend([
            terminal("A1", [4., 5.], Side::Top, a),
            terminal("A2", [26., 5.], Side::Top, a),
            terminal("B1", [3., 2.], Side::Top, b),
            terminal("B2", [8., 8.], Side::Top, b),
        ]);
        let mut wall = terminal("H1", [15., 0.], Side::Top, NetId(0));
        wall.pads = (0..6)
            .map(|k| Pad {
                number: format!("{}", k + 1),
                kind: PadKind::Hole,
                shape: PadShape::Circle,
                at: [0., 1.1 + 1.5 * k as f64],
                rotation_deg: 0.,
                size: [1., 1.],
                drill: Some(1.),
                net: NetId(0),
            })
            .collect();
        board.footprints.push(wall);
        assert!(
            drc(&board).iter().all(|i| i.rule == Rule::Unrouted),
            "{:?}",
            drc(&board)
        );
        let done = tidy_wiring(&mut board).unwrap();
        assert_eq!(done.routed, 1, "{done:?}");
        assert_eq!(done.unrouted, ["A2.1 → A1.1"]);
        let issues = drc(&board);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].rule, Rule::Unrouted);
        // Without an outline there's nothing to route against.
        let mut blank = Pcb::default();
        assert!(tidy_wiring(&mut blank).is_err());
    }

    #[test]
    fn tidy_wiring_handles_a_board_of_real_parts() {
        use cad_pcb::library::part;
        let mut board = Pcb::rectangle(60., 45.);
        let names = ["GND", "VCC", "SDA", "SCL", "EN", "LED", "IO1", "IO2"];
        let nets: Vec<NetId> = names.iter().map(|n| board.net(n)).collect();
        let mut parts = vec![
            part("SOIC-8", "U1", [20., 22.], 0.).unwrap(),
            part("SOIC-8", "U2", [40., 22.], 90.).unwrap(),
            part("PinHeader_1x04", "J1", [6., 22.], 0.).unwrap(),
            part("PinHeader_1x04", "J2", [54., 22.], 0.).unwrap(),
        ];
        for k in 0..16 {
            let at = [8. + 6.5 * (k % 8) as f64, if k < 8 { 8. } else { 37. }];
            let name = if k % 3 == 0 { "C_0805" } else { "R_0805" };
            parts.push(part(name, &format!("R{k}"), at, 90. * (k % 2) as f64).unwrap());
        }
        // Spread the nets over the pads, deterministically.
        let mut n = 0;
        for f in &mut parts {
            for p in &mut f.pads {
                p.net = nets[n % nets.len()];
                n += 3;
            }
        }
        board.footprints = parts;
        assert!(
            drc(&board).iter().all(|i| i.rule == Rule::Unrouted),
            "{:?}",
            drc(&board)
        );
        let links = ratsnest(&board).len();
        let start = std::time::Instant::now();
        let done = tidy_wiring(&mut board).unwrap();
        let took = start.elapsed();
        println!(
            "{links} connections: routed {}, unrouted {}, vias {}, {took:?}",
            done.routed,
            done.unrouted.len(),
            done.vias
        );
        assert!(
            drc(&board).iter().all(|i| i.rule == Rule::Unrouted),
            "{:?}",
            drc(&board)
        );
        assert_eq!(ratsnest(&board).len(), done.unrouted.len());
        assert!(done.routed * 10 >= links * 8, "{done:?}");
        no_overlaps(&board);
    }

    #[test]
    fn tidy_wiring_copes_with_odd_boards() {
        // Nothing on the board.
        let mut empty = Pcb::rectangle(20., 20.);
        let done = tidy_wiring(&mut empty).unwrap();
        assert_eq!((done.routed, done.unrouted.len()), (0, 0));
        // A lone pad on a net, and a net holding only a bare hole.
        let mut board = Pcb::rectangle(20., 20.);
        let a = board.net("A");
        let b = board.net("B");
        board.footprints.push(terminal("A1", [5., 5.], Side::Top, a));
        let mut hole = terminal("H1", [10., 10.], Side::Top, b);
        hole.pads[0].kind = PadKind::Hole;
        hole.pads[0].drill = Some(0.6);
        board.footprints.push(hole);
        let mut hole = terminal("H2", [14., 10.], Side::Top, b);
        hole.pads[0].kind = PadKind::Hole;
        hole.pads[0].drill = Some(0.6);
        board.footprints.push(hole);
        let done = tidy_wiring(&mut board).unwrap();
        assert!(done.routed <= 1, "{done:?}");
        // Two pads of one net on exactly the same spot, and a pad outside the outline.
        let mut board = Pcb::rectangle(20., 20.);
        let a = board.net("A");
        board.footprints.push(terminal("A1", [5., 5.], Side::Top, a));
        board.footprints.push(terminal("A2", [5., 5.], Side::Top, a));
        board.footprints.push(terminal("A3", [50., 5.], Side::Top, a));
        let _ = tidy_wiring(&mut board);
    }
}
