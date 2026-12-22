//! Two-layer octilinear routing and design-rule checks, in board-space mm.
use cad_pcb::{Edge, Footprint, NetId, Pad, PadKind, PadShape, Pcb, Side, Track, Via, Xy};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BinaryHeap, HashMap},
};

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
    items.extend(pcb.tracks.iter().map(|t| {
        Item::new(
            stroke(t.start, t.end, t.width),
            mid(t.start, t.end),
            t.net,
            mask(t.side),
            Kind::Track,
        )
    }));
    items.extend(
        pcb.vias
            .iter()
            .map(|v| Item::new(disk(v.at, v.diameter / 2.), v.at, v.net, 3, Kind::Via)),
    );
    items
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

struct Region {
    loops: Vec<Vec<Xy>>,
    edges: Vec<(Xy, Xy)>,
    copper: Vec<Item>,
    clearance: f64,
    edge_clearance: f64,
}

impl Region {
    fn new(pcb: &Pcb) -> Result<Self, String> {
        validate(pcb)?;
        let loops = outline(pcb)?;
        let edges = loops.iter().flat_map(|p| segments(p)).collect();
        Ok(Self {
            loops,
            edges,
            copper: items(pcb),
            clearance: pcb.rules.clearance,
            edge_clearance: pcb.rules.edge_clearance,
        })
    }

    fn clear(&self, shape: &Shape, net: NetId, layers: u8) -> bool {
        let bounds = shape.bounds();
        shape.clears_edge(&self.edges, &self.loops, self.edge_clearance)
            && self
                .copper
                .iter()
                .filter(|item| {
                    item.layers & layers != 0
                        && (item.net != net || item.kind == Kind::Hole)
                        && bounds_close(bounds, item.bounds, self.clearance)
                })
                .all(|item| shape_gap(&item.shape, shape) + EPS >= self.clearance)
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
    let width = pcb.rules.track_width;
    let layer = mask(side);
    let clear = |a, b| region.clear(&stroke(a, b, width), net, layer);
    if !clear(start, start) || !clear(end, end) {
        return Err("Route endpoint violates clearance. Move it or choose another layer.".into());
    }
    let points = if let Some(points) = elbow(start, end, &clear) {
        points
    } else {
        search(start, end, (width * 0.6).clamp(0.08, 0.35), &clear)?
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

type Cell = [i32; 2];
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
    clear: &impl Fn(Xy, Xy) -> bool,
) -> Result<Vec<Xy>, String> {
    let world = |p: Cell| add(start, p.map(|x| f64::from(x) * step));
    let mut visited = HashMap::from([([0, 0], (0., [0, 0]))]);
    let mut queue = BinaryHeap::from([Queue {
        point: [0, 0],
        cost: 0.,
        score: octile(sub(end, start)),
    }]);
    let mut budget = 65_000;
    while let Some(Queue { point, cost, .. }) = queue.pop() {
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
            let next_cost = cost + distance(at, xyz);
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
        Footprint {
            reference: reference.into(),
            value: "Test pad".into(),
            purpose: String::new(),
            lib_id: "test".into(),
            at,
            rotation_deg: 0.,
            side,
            courtyard: None,
            height_mm: 0.,
            pads: vec![Pad {
                number: "1".into(),
                kind: PadKind::Smd,
                shape: PadShape::Circle,
                at: [0., 0.],
                rotation_deg: 0.,
                size: [1., 1.],
                drill: None,
                net,
            }],
        }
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
            let error = crate::fab::files(board, &BTreeMap::new()).unwrap_err();
            assert!(error.contains("Overlapping drill holes"), "{error}");
        };

        // Two pads on the same net can share copper, but not physical drills.
        board.footprints.extend([first, second]);
        issue(&board);
        board.footprints[1].at = [10.7, 10.];
        assert!(drc(&board).is_empty());
        assert!(crate::fab::files(&board, &BTreeMap::new()).is_ok());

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
        assert!(crate::fab::files(&board, &BTreeMap::new()).is_ok());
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
}
