//! Surface textures for 3D printing (fuzzy skin, knurling and friends).
//!
//! A texture is a recipe kept beside a body. The body's solid is never changed:
//! the triangles are only made when the mesh is shown, exported or sliced, by
//! cutting the chosen faces finer and moving the new points along the surface
//! normal. Shared edges are always cut on both sides, so a closed mesh stays
//! closed, and points on the border of a textured area never move.

use crate::{Mesh, Point, Surface};
use std::collections::{HashMap, HashSet};

/// Most triangles one textured body may have.
pub const MAX_TEXTURE_TRIANGLES: usize = 1_500_000;
/// Faces meeting at more than this angle (degrees) keep their shared edge sharp.
const SHARP_DEGREES: f64 = 35.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    Fuzzy,
    Knurl,
    Ribs,
    Rings,
    Waves,
    Dots,
    Honeycomb,
    Leather,
    Bricks,
}

impl Pattern {
    pub const ALL: [Self; 9] = [
        Self::Fuzzy,
        Self::Knurl,
        Self::Ribs,
        Self::Rings,
        Self::Waves,
        Self::Dots,
        Self::Honeycomb,
        Self::Leather,
        Self::Bricks,
    ];

    pub fn keyword(self) -> &'static str {
        match self {
            Self::Fuzzy => "fuzzy",
            Self::Knurl => "knurl",
            Self::Ribs => "ribs",
            Self::Rings => "rings",
            Self::Waves => "waves",
            Self::Dots => "dots",
            Self::Honeycomb => "honeycomb",
            Self::Leather => "leather",
            Self::Bricks => "bricks",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fuzzy => "Fuzzy skin",
            Self::Knurl => "Knurl (diamonds)",
            Self::Ribs => "Upright ribs",
            Self::Rings => "Flat rings",
            Self::Waves => "Waves",
            Self::Dots => "Bumps",
            Self::Honeycomb => "Honeycomb",
            Self::Leather => "Leather",
            Self::Bricks => "Bricks",
        }
    }

    /// Longest triangle edge that still draws this pattern at `size` mm.
    fn edge(self, size: f64) -> f64 {
        match self {
            Self::Fuzzy => size * 0.75,
            Self::Leather => size / 6.,
            Self::Dots | Self::Honeycomb | Self::Bricks => size / 7.,
            _ => size / 6.,
        }
    }
}

/// Which way the surface moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Out,
    In,
    Both,
}

impl Direction {
    pub const ALL: [Self; 3] = [Self::Out, Self::In, Self::Both];

    pub fn keyword(self) -> &'static str {
        match self {
            Self::Out => "out",
            Self::In => "in",
            Self::Both => "both",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Out => "Raised",
            Self::In => "Sunk in",
            Self::Both => "Both ways",
        }
    }
}

/// One picked face, kept as a point on it (as fractions of the body's box, so
/// it follows a resize) and its outward normal there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceMark {
    pub at: Point,
    pub normal: Point,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Faces {
    All,
    /// Everything except the face resting on the bed.
    NotBottom,
    /// The upright walls.
    Sides,
    /// Upright walls with nothing of the same body facing them, so the inside
    /// of a box stays smooth.
    Outside,
    /// Faces that look upwards.
    Top,
    Picked(Vec<FaceMark>),
}

impl Faces {
    pub fn label(&self) -> &'static str {
        match self {
            Self::All => "All faces",
            Self::NotBottom => "All but the bottom",
            Self::Sides => "Side walls",
            Self::Outside => "Outside walls",
            Self::Top => "Top faces",
            Self::Picked(_) => "Picked faces",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub pattern: Pattern,
    /// How far the surface moves, mm.
    pub depth: f64,
    /// Point spacing for fuzzy skin, otherwise the width of one repeat, mm.
    pub size: f64,
    pub direction: Direction,
    /// Width of the smooth band kept along the border of the textured area, mm.
    pub margin: f64,
    /// Turns the pattern on the face, degrees.
    pub angle: f64,
    /// Another number gives another random layout.
    pub seed: u32,
    pub faces: Faces,
}

impl Default for Texture {
    fn default() -> Self {
        Self::preset(Pattern::Fuzzy)
    }
}

impl Texture {
    /// Settings that print well with a 0.4 mm nozzle.
    pub fn preset(pattern: Pattern) -> Self {
        let (depth, size, margin) = match pattern {
            Pattern::Fuzzy => (0.3, 0.8, 0.4),
            Pattern::Knurl => (0.6, 2.4, 1.0),
            Pattern::Ribs | Pattern::Rings => (0.5, 2.0, 0.8),
            Pattern::Waves => (0.6, 4.0, 1.0),
            Pattern::Dots => (0.6, 3.0, 1.0),
            Pattern::Honeycomb => (0.5, 5.0, 1.0),
            Pattern::Leather => (0.3, 2.5, 0.8),
            Pattern::Bricks => (0.5, 6.0, 1.0),
        };
        Self {
            pattern,
            depth,
            size,
            direction: Direction::Out,
            margin,
            angle: 0.,
            seed: 1,
            faces: Faces::Sides,
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !(0.02..=5.).contains(&self.depth) {
            return Err("Texture depth must be between 0.02 and 5 mm");
        }
        if !(0.2..=50.).contains(&self.size) {
            return Err("Texture spacing must be between 0.2 and 50 mm");
        }
        if !(0.0..=20.).contains(&self.margin) {
            return Err("Texture edge margin must be between 0 and 20 mm");
        }
        if !self.angle.is_finite() {
            return Err("Texture angle must be a number");
        }
        if let Faces::Picked(marks) = &self.faces {
            let finite = |p: &Point| p.iter().all(|v| v.is_finite());
            if marks.iter().any(|m| !finite(&m.at) || !finite(&m.normal)) {
                return Err("Texture face marks must be finite");
            }
        }
        Ok(())
    }

    /// The settings as the words of one scene-file line.
    pub fn encode(&self) -> String {
        let faces = match &self.faces {
            Faces::All => "all".into(),
            Faces::NotBottom => "notbottom".into(),
            Faces::Sides => "sides".into(),
            Faces::Outside => "outside".into(),
            Faces::Top => "top".into(),
            Faces::Picked(marks) => marks.iter().fold("picked".to_string(), |mut s, m| {
                for v in m.at.iter().chain(&m.normal) {
                    s.push_str(&format!(" {v}"));
                }
                s
            }),
        };
        format!(
            "{} {} {} {} {} {} {} {faces}",
            self.pattern.keyword(),
            self.depth,
            self.size,
            self.direction.keyword(),
            self.margin,
            self.angle,
            self.seed
        )
    }

    pub fn parse(line: &str) -> Result<Self, &'static str> {
        const BAD: &str = "Unreadable texture settings";
        let mut words = line.split_whitespace();
        let mut next = || words.next().ok_or(BAD);
        let word = next()?;
        let pattern = *Pattern::ALL
            .iter()
            .find(|p| p.keyword() == word)
            .ok_or(BAD)?;
        let depth: f64 = next()?.parse().map_err(|_| BAD)?;
        let size: f64 = next()?.parse().map_err(|_| BAD)?;
        let word = next()?;
        let direction = *Direction::ALL
            .iter()
            .find(|d| d.keyword() == word)
            .ok_or(BAD)?;
        let margin: f64 = next()?.parse().map_err(|_| BAD)?;
        let angle: f64 = next()?.parse().map_err(|_| BAD)?;
        let seed: u32 = next()?.parse().map_err(|_| BAD)?;
        let kind = next()?;
        let rest = words
            .map(|w| w.parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| BAD)?;
        let faces = match kind {
            "all" => Faces::All,
            "notbottom" => Faces::NotBottom,
            "sides" => Faces::Sides,
            "outside" => Faces::Outside,
            "top" => Faces::Top,
            "picked" if rest.len() % 6 == 0 => Faces::Picked(
                rest.chunks(6)
                    .map(|c| FaceMark {
                        at: [c[0], c[1], c[2]],
                        normal: [c[3], c[4], c[5]],
                    })
                    .collect(),
            ),
            _ => return Err(BAD),
        };
        let texture = Self {
            pattern,
            depth,
            size,
            direction,
            margin,
            angle,
            seed,
            faces,
        };
        texture.validate()?;
        Ok(texture)
    }
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: Point, s: f64) -> Point {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn length(a: Point) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: Point) -> Point {
    let l = length(a);
    if l > 1e-12 {
        scale(a, 1. / l)
    } else {
        [0.; 3]
    }
}

/// Twice-area normal of one triangle.
fn area_normal(vertices: &[Point], t: [usize; 3]) -> Point {
    let [a, b, c] = t.map(|i| vertices[i]);
    cross(sub(b, a), sub(c, a))
}

fn bounds(vertices: &[Point]) -> (Point, Point) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for v in vertices {
        for i in 0..3 {
            lo[i] = lo[i].min(v[i]);
            hi[i] = hi[i].max(v[i]);
        }
    }
    (lo, hi)
}

/// Squared distance from `p` to the segment `a`–`b`.
fn segment_distance2(p: Point, a: Point, b: Point) -> f64 {
    let ab = sub(b, a);
    let t = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-18)).clamp(0., 1.);
    let d = sub(p, add(a, scale(ab, t)));
    dot(d, d)
}

fn triangle_distance(p: Point, [a, b, c]: [Point; 3]) -> f64 {
    let n = unit(cross(sub(b, a), sub(c, a)));
    let height = dot(sub(p, a), n);
    let q = sub(p, scale(n, height));
    let inside = [(a, b), (b, c), (c, a)]
        .iter()
        .all(|&(s, e)| dot(cross(sub(e, s), sub(q, s)), n) >= -1e-9);
    if inside {
        height.abs()
    } else {
        segment_distance2(p, a, b)
            .min(segment_distance2(p, b, c))
            .min(segment_distance2(p, c, a))
            .sqrt()
    }
}

fn edge_key(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

/// The (up to two) triangles on each edge.
fn edge_triangles(triangles: &[[usize; 3]]) -> HashMap<(usize, usize), Vec<usize>> {
    let mut edges: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (i, &[a, b, c]) in triangles.iter().enumerate() {
        for (s, e) in [(a, b), (b, c), (c, a)] {
            edges.entry(edge_key(s, e)).or_default().push(i);
        }
    }
    edges
}

/// The triangle a mark lands on, if the body still has a matching surface there.
fn marked_triangle(mesh: &Mesh, mark: &FaceMark) -> Option<usize> {
    let (lo, hi) = bounds(&mesh.vertices);
    let p: Point = std::array::from_fn(|i| lo[i] + mark.at[i] * (hi[i] - lo[i]));
    let reach = (length(sub(hi, lo)) * 0.02).max(0.5);
    let normal = unit(mark.normal);
    mesh.triangles
        .iter()
        .enumerate()
        .filter(|(_, &t)| dot(unit(area_normal(&mesh.vertices, t)), normal) > 0.85)
        .filter(|(_, &t)| {
            // Off the surface means another face, however close it is.
            let off = dot(sub(p, mesh.vertices[t[0]]), unit(area_normal(&mesh.vertices, t)));
            off.abs() <= reach * 0.1
        })
        .map(|(i, &t)| (i, triangle_distance(p, t.map(|v| mesh.vertices[v]))))
        .filter(|&(_, d)| d <= reach)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// A mark for the surface at `point` with outward `normal` on this mesh.
pub fn mark_at(mesh: &Mesh, point: Point, normal: Point) -> FaceMark {
    let (lo, hi) = bounds(&mesh.vertices);
    let at = std::array::from_fn(|i| {
        let size = hi[i] - lo[i];
        if size > 1e-9 {
            (point[i] - lo[i]) / size
        } else {
            0.
        }
    });
    FaceMark {
        at,
        normal: unit(normal),
    }
}

/// The triangles belonging to the same face as triangle `start`. A CAD body has
/// its own faces; an imported mesh is followed until the surface turns sharply.
pub fn face_of(mesh: &Mesh, start: usize) -> Vec<usize> {
    if mesh.faces.len() > 1 {
        let face = mesh.triangle_faces[start];
        return (0..mesh.triangles.len())
            .filter(|&i| mesh.triangle_faces[i] == face)
            .collect();
    }
    let edges = edge_triangles(&mesh.triangles);
    let limit = SHARP_DEGREES.to_radians().cos();
    let normal = |i: usize| unit(area_normal(&mesh.vertices, mesh.triangles[i]));
    let mut seen = HashSet::from([start]);
    let mut todo = vec![start];
    while let Some(i) = todo.pop() {
        let [a, b, c] = mesh.triangles[i];
        for (s, e) in [(a, b), (b, c), (c, a)] {
            for &j in &edges[&edge_key(s, e)] {
                if dot(normal(i), normal(j)) > limit && seen.insert(j) {
                    todo.push(j);
                }
            }
        }
    }
    seen.into_iter().collect()
}

/// Which triangles get the texture, and how many picked faces were not found.
pub fn chosen(mesh: &Mesh, faces: &Faces) -> (Vec<bool>, usize) {
    chosen_up(mesh, faces, [0., 0., 1.])
}

/// Above this many triangles, looking for facing walls would stall the screen;
/// every upright wall then counts as outside.
const MAX_RAY_TRIANGLES: usize = 20_000;

/// Whether nothing of the body is in front of triangle `from`.
fn open_air(mesh: &Mesh, from: usize) -> bool {
    if mesh.triangles.len() > MAX_RAY_TRIANGLES {
        return true;
    }
    let t = mesh.triangles[from].map(|i| mesh.vertices[i]);
    let ray = unit(area_normal(&mesh.vertices, mesh.triangles[from]));
    // Slightly off centre, so the ray doesn't run exactly along a shared edge.
    let start: Point = std::array::from_fn(|i| 0.33 * t[0][i] + 0.34 * t[1][i] + 0.33 * t[2][i]);
    !mesh.triangles.iter().enumerate().any(|(other, &o)| {
        if other == from {
            return false;
        }
        let [a, b, c] = o.map(|i| mesh.vertices[i]);
        let (e1, e2) = (sub(b, a), sub(c, a));
        let p = cross(ray, e2);
        let det = dot(e1, p);
        if det.abs() < 1e-12 {
            return false;
        }
        let s = sub(start, a);
        let u = dot(s, p) / det;
        let q = cross(s, e1);
        let v = dot(ray, q) / det;
        u >= -1e-9 && v >= -1e-9 && u + v <= 1. + 1e-9 && dot(e2, q) / det > 1e-6
    })
}

/// Whether each face is the inside of a hole: a cylinder facing its own axis.
fn bores(mesh: &Mesh) -> Vec<bool> {
    mesh.faces
        .iter()
        .enumerate()
        .map(|(face, surface)| {
            let Surface::Cylinder { radius } = surface else {
                return false;
            };
            let Some(axis) = axis(mesh, face, *radius) else {
                return false;
            };
            let mine: Vec<[usize; 3]> = mesh
                .triangles
                .iter()
                .zip(&mesh.triangle_faces)
                .filter(|(_, f)| f.0 == face)
                .map(|(&t, _)| t)
                .collect();
            let Some(&first) = mine.first() else {
                return false;
            };
            let start = unit(area_normal(&mesh.vertices, first));
            // A hole goes most of the way round; a rounded inside corner doesn't.
            let around = mine
                .iter()
                .any(|&t| dot(start, unit(area_normal(&mesh.vertices, t))) < -0.5);
            let d = sub(mesh.vertices[first[0]], axis.origin);
            let out = sub(d, scale(axis.along, dot(d, axis.along)));
            around && dot(out, area_normal(&mesh.vertices, first)) < 0.
        })
        .collect()
}

/// [`chosen`], with `up` being the way off the print bed.
fn chosen_up(mesh: &Mesh, faces: &Faces, up: Point) -> (Vec<bool>, usize) {
    let count = mesh.triangles.len();
    let mut on = vec![false; count];
    let mut lost = 0;
    if let Faces::Picked(marks) = faces {
        for mark in marks {
            match marked_triangle(mesh, mark) {
                Some(start) => face_of(mesh, start).into_iter().for_each(|i| on[i] = true),
                None => lost += 1,
            }
        }
        return (on, lost);
    }
    let floor = mesh
        .vertices
        .iter()
        .map(|&v| dot(v, up))
        .fold(f64::INFINITY, f64::min);
    let bores = bores(mesh);
    for (i, &t) in mesh.triangles.iter().enumerate() {
        let rise = dot(unit(area_normal(&mesh.vertices, t)), up);
        let bore = bores
            .get(mesh.triangle_faces[i].0)
            .copied()
            .unwrap_or(false);
        on[i] = match faces {
            Faces::All => true,
            Faces::NotBottom => {
                !bore
                    && !(rise < -0.99
                        && t.iter().all(|&v| dot(mesh.vertices[v], up) - floor < 1e-6))
            }
            Faces::Sides => !bore && rise.abs() < 0.5,
            Faces::Top => !bore && rise >= 0.5,
            // Not `bore`: an outward ray already tells a hole from a wall.
            Faces::Outside => rise.abs() < 0.5 && open_air(mesh, i),
            Faces::Picked(_) => unreachable!("handled above"),
        };
    }
    (on, lost)
}

/// Roughly how many triangles the textured body will have.
pub fn estimate(mesh: &Mesh, texture: &Texture) -> usize {
    let (on, _) = chosen(mesh, &texture.faces);
    let edge = texture.pattern.edge(texture.size);
    let area: f64 = mesh
        .triangles
        .iter()
        .zip(&on)
        .filter(|(_, &on)| on)
        .map(|(&t, _)| length(area_normal(&mesh.vertices, t)) / 2.)
        .sum();
    // A triangle with sides up to `edge` covers about a third of its square.
    mesh.triangles.len() + (area / (0.3 * edge * edge)) as usize
}

struct Cut {
    vertices: Vec<Point>,
    triangles: Vec<[usize; 3]>,
    /// For each triangle, the triangle of the input mesh it was cut from.
    source: Vec<usize>,
}

/// Cut until no textured triangle has a side longer than `edge`. A side is split
/// for every triangle that uses it, so no cracks can open.
fn refine(mesh: &Mesh, on: &[bool], edge: f64) -> Result<Cut, String> {
    let mut cut = Cut {
        vertices: mesh.vertices.clone(),
        triangles: mesh.triangles.clone(),
        source: (0..mesh.triangles.len()).collect(),
    };
    let limit = edge * edge;
    let long = |v: &[Point], a: usize, b: usize| {
        let d = sub(v[a], v[b]);
        dot(d, d) > limit
    };
    loop {
        let mut middles: HashMap<(usize, usize), usize> = HashMap::new();
        for (t, &source) in cut.triangles.iter().zip(&cut.source) {
            if !on[source] {
                continue;
            }
            let [a, b, c] = *t;
            for (s, e) in [(a, b), (b, c), (c, a)] {
                if long(&cut.vertices, s, e) {
                    middles.entry(edge_key(s, e)).or_insert(usize::MAX);
                }
            }
        }
        if middles.is_empty() {
            return Ok(cut);
        }
        let mut triangles = Vec::with_capacity(cut.triangles.len() * 2);
        let mut source = Vec::with_capacity(triangles.capacity());
        for (&[a, b, c], &from) in cut.triangles.iter().zip(&cut.source) {
            let corner = [a, b, c];
            let mid: [Option<usize>; 3] = std::array::from_fn(|i| {
                let (s, e) = (corner[i], corner[(i + 1) % 3]);
                let slot = middles.get_mut(&edge_key(s, e))?;
                if *slot == usize::MAX {
                    *slot = cut.vertices.len();
                    let m = scale(add(cut.vertices[s], cut.vertices[e]), 0.5);
                    cut.vertices.push(m);
                }
                Some(*slot)
            });
            let mut push = |t: [usize; 3]| {
                triangles.push(t);
                source.push(from);
            };
            match mid.iter().flatten().count() {
                0 => push(corner),
                1 => {
                    let i = (0..3).find(|&i| mid[i].is_some()).unwrap_or(0);
                    let (p, q, r, m) = (
                        corner[i],
                        corner[(i + 1) % 3],
                        corner[(i + 2) % 3],
                        mid[i].unwrap_or(0),
                    );
                    push([p, m, r]);
                    push([m, q, r]);
                }
                2 => {
                    // Turn so that the unsplit side is r–p.
                    let i = (0..3).find(|&i| mid[(i + 2) % 3].is_none()).unwrap_or(0);
                    let (p, q, r) = (corner[i], corner[(i + 1) % 3], corner[(i + 2) % 3]);
                    let (m, n) = (mid[i].unwrap_or(0), mid[(i + 1) % 3].unwrap_or(0));
                    push([m, q, n]);
                    let d1 = sub(cut.vertices[p], cut.vertices[n]);
                    let d2 = sub(cut.vertices[m], cut.vertices[r]);
                    if dot(d1, d1) <= dot(d2, d2) {
                        push([p, m, n]);
                        push([p, n, r]);
                    } else {
                        push([p, m, r]);
                        push([m, n, r]);
                    }
                }
                _ => {
                    let (x, y, z) = (
                        mid[0].unwrap_or(0),
                        mid[1].unwrap_or(0),
                        mid[2].unwrap_or(0),
                    );
                    push([a, x, z]);
                    push([x, b, y]);
                    push([z, y, c]);
                    push([x, y, z]);
                }
            }
        }
        if triangles.len() > MAX_TEXTURE_TRIANGLES {
            return Err(too_fine());
        }
        cut.triangles = triangles;
        cut.source = source;
    }
}

fn too_fine() -> String {
    format!(
        "This texture needs more than {MAX_TEXTURE_TRIANGLES} triangles. Use a larger spacing or texture fewer faces."
    )
}

fn hash(x: i64, y: i64, z: i64, seed: u32) -> f64 {
    let mut h = seed as u64 ^ 0x9e37_79b9_7f4a_7c15;
    for v in [x, y, z] {
        h ^= v as u64;
        h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h ^= h >> 31;
    }
    (h >> 11) as f64 / (1u64 << 53) as f64
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Random but continuous heights in space, one random value every `size` mm.
fn noise(p: Point, size: f64, seed: u32) -> f64 {
    let q = scale(p, 1. / size);
    let base = q.map(|v| v.floor() as i64);
    let f: Point = std::array::from_fn(|i| q[i] - base[i] as f64);
    let mut sum = 0.;
    for corner in 0..8 {
        let d: [i64; 3] = std::array::from_fn(|i| (corner >> i) & 1);
        let weight: f64 = (0..3)
            .map(|i| if d[i] == 1 { f[i] } else { 1. - f[i] })
            .product();
        sum += weight * hash(base[0] + d[0], base[1] + d[1], base[2] + d[2], seed);
    }
    // Averaging pulls values to the middle; stretch them back out.
    ((sum - 0.5) * 1.8 + 0.5).clamp(0., 1.)
}

/// Cells around scattered points: high inside a cell, low in the creases.
fn leather(p: Point, size: f64, seed: u32) -> f64 {
    let q = scale(p, 1. / size);
    let base = q.map(|v| v.floor() as i64);
    let (mut near, mut next) = (f64::INFINITY, f64::INFINITY);
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                let c = [base[0] + dx, base[1] + dy, base[2] + dz];
                let point: Point = std::array::from_fn(|i| {
                    c[i] as f64 + hash(c[0], c[1], c[2], seed.wrapping_add(1 + i as u32))
                });
                let d = length(sub(q, point));
                if d < near {
                    next = near;
                    near = d;
                } else if d < next {
                    next = d;
                }
            }
        }
    }
    smooth((next - near) / 0.3)
}

/// Height from 0 to 1 of a flat pattern at surface position `u`, `v` (mm).
fn flat_height(pattern: Pattern, u: f64, v: f64, size: f64) -> f64 {
    let wave = |t: f64| 0.5 - 0.5 * (std::f64::consts::TAU * t).cos();
    // 0 on a whole number, 1 half way between.
    let peak = |t: f64| 1. - 2. * (t - t.floor() - 0.5).abs();
    let (a, b) = (u / size, v / size);
    match pattern {
        Pattern::Knurl => peak(a + b).min(peak(a - b)),
        Pattern::Ribs => wave(a),
        Pattern::Rings => wave(b),
        Pattern::Waves => wave(a + 0.35 * (std::f64::consts::TAU * b / 2.).sin()),
        Pattern::Dots => {
            let row = 3f64.sqrt() / 2.;
            let near = (b / row).floor() as i64;
            let mut best = f64::INFINITY;
            for j in near - 1..=near + 2 {
                let shift = if j.rem_euclid(2) == 0 { 0. } else { 0.5 };
                let i = (a - shift).round();
                best = best.min((a - shift - i).hypot(b - j as f64 * row));
            }
            (1. - (best / 0.42).powi(2)).max(0.).sqrt()
        }
        Pattern::Honeycomb => {
            // Distance to the two nearest cell centres gives the wall lines.
            let row = 3f64.sqrt() / 2.;
            let near = (b / row).floor() as i64;
            let (mut first, mut second) = (f64::INFINITY, f64::INFINITY);
            for j in near - 1..=near + 2 {
                let shift = if j.rem_euclid(2) == 0 { 0. } else { 0.5 };
                let mid = (a - shift).round();
                for i in [mid - 1., mid, mid + 1.] {
                    let d = (a - shift - i).hypot(b - j as f64 * row);
                    if d < first {
                        second = first;
                        first = d;
                    } else if d < second {
                        second = d;
                    }
                }
            }
            smooth((second - first) / 0.2)
        }
        Pattern::Bricks => {
            let course = b * 2.;
            let shift = if (course.floor() as i64).rem_euclid(2) == 0 {
                0.
            } else {
                0.5
            };
            let along = a + shift;
            let to_joint = (along - along.round()).abs() * size;
            let to_bed = (course - course.round()).abs() * size / 2.;
            smooth(to_joint.min(to_bed) / (size * 0.08))
        }
        Pattern::Fuzzy | Pattern::Leather => 0.,
    }
}

/// The axis of one cylindrical face: a point on it, its direction and whether
/// the surface normals point away from it.
struct Axis {
    origin: Point,
    along: Point,
    side: Point,
    radius: f64,
}

fn axis(mesh: &Mesh, face: usize, radius: f64) -> Option<Axis> {
    let triangles: Vec<[usize; 3]> = mesh
        .triangles
        .iter()
        .zip(&mesh.triangle_faces)
        .filter(|(_, f)| f.0 == face)
        .map(|(&t, _)| t)
        .collect();
    let first = unit(area_normal(&mesh.vertices, *triangles.first()?));
    let along = triangles
        .iter()
        .map(|&t| cross(first, unit(area_normal(&mesh.vertices, t))))
        .max_by(|a, b| dot(*a, *a).total_cmp(&dot(*b, *b)))?;
    if length(along) < 0.05 {
        return None;
    }
    let mut along = unit(along);
    // Keep "up" pointing the same way on every body.
    let main = (0..3).max_by(|&a, &b| along[a].abs().total_cmp(&along[b].abs()))?;
    if along[main] < 0. {
        along = scale(along, -1.);
    }
    // Try the centre on either side of one facet; the right one is a radius
    // away from every corner of the face.
    let t = triangles[0];
    let middle = scale(
        add(
            add(mesh.vertices[t[0]], mesh.vertices[t[1]]),
            mesh.vertices[t[2]],
        ),
        1. / 3.,
    );
    let out = unit(sub(first, scale(along, dot(first, along))));
    let error = |origin: Point| {
        triangles
            .iter()
            .flat_map(|t| t.iter())
            .map(|&i| {
                let d = sub(mesh.vertices[i], origin);
                (length(sub(d, scale(along, dot(d, along)))) - radius).abs()
            })
            .fold(0., f64::max)
    };
    let origin = [-radius, radius]
        .map(|r| add(middle, scale(out, r)))
        .into_iter()
        .min_by(|&a, &b| error(a).total_cmp(&error(b)))?;
    if error(origin) > radius * 0.1 + 0.05 {
        return None;
    }
    let other = if along[0].abs() < 0.9 {
        [1., 0., 0.]
    } else {
        [0., 1., 0.]
    };
    let side = unit(sub(other, scale(along, dot(other, along))));
    Some(Axis {
        origin,
        along,
        side,
        radius,
    })
}

fn height(texture: &Texture, p: Point, normal: Point, axis: Option<&Axis>) -> f64 {
    let size = texture.size;
    match texture.pattern {
        Pattern::Fuzzy => return noise(p, size, texture.seed),
        Pattern::Leather => return leather(p, size, texture.seed),
        _ => {}
    }
    let (u, v, size, angle) = match axis {
        Some(axis) => {
            let d = sub(p, axis.origin);
            let v = dot(d, axis.along);
            let x = dot(d, axis.side);
            let y = dot(d, cross(axis.along, axis.side));
            let round = std::f64::consts::TAU * axis.radius;
            let (size, angle) = fit_around(texture.pattern, round, size, texture.angle);
            (y.atan2(x) * axis.radius, v, size, angle)
        }
        None => {
            let angle = texture.angle.to_radians();
            if normal[2].abs() > 0.7 {
                (p[0], p[1], size, angle)
            } else if normal[0].abs() > normal[1].abs() {
                (p[1], p[2], size, angle)
            } else {
                (p[0], p[2], size, angle)
            }
        }
    };
    let (sin, cos) = angle.sin_cos();
    flat_height(
        texture.pattern,
        u * cos + v * sin,
        v * cos - u * sin,
        size,
    )
}

/// The repeat size and angle (radians) nearest to those asked for that join up
/// after once round a cylinder of circumference `round`.
fn fit_around(pattern: Pattern, round: f64, size: f64, degrees: f64) -> (f64, f64) {
    // How far up the pattern repeats, in repeat sizes.
    let tall = match pattern {
        Pattern::Waves => 2.,
        Pattern::Dots | Pattern::Honeycomb => 3f64.sqrt(),
        _ => 1.,
    };
    let repeats = (round / size).max(1.);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let mut across = (repeats * cos).round();
    let up = (repeats * sin / tall).round() * tall;
    if across == 0. && up == 0. {
        across = 1.;
    }
    (round / across.hypot(up), up.atan2(across))
}

/// The mesh with its texture, and how many picked faces no longer match.
pub struct Textured {
    pub mesh: Mesh,
    pub lost_faces: usize,
}

pub fn apply(mesh: &Mesh, texture: &Texture) -> Result<Textured, String> {
    apply_up(mesh, texture, [0., 0., 1.])
}

/// [`apply`] for a part that will be turned before printing: `up` is the
/// direction in this mesh that will point away from the bed.
pub fn apply_up(mesh: &Mesh, texture: &Texture, up: Point) -> Result<Textured, String> {
    texture.validate()?;
    let mut clean = mesh.clone();
    // Triangles with a repeated corner have no area and confuse the edge count.
    let keep: Vec<bool> = clean
        .triangles
        .iter()
        .map(|&[a, b, c]| a != b && b != c && c != a)
        .collect();
    let mut k = keep.iter();
    clean.triangles.retain(|_| *k.next().unwrap_or(&false));
    let mut k = keep.iter();
    clean.triangle_faces.retain(|_| *k.next().unwrap_or(&false));

    let (on, lost_faces) = chosen_up(&clean, &texture.faces, up);
    if !on.contains(&true) {
        return Ok(Textured {
            mesh: clean,
            lost_faces,
        });
    }
    if estimate(&clean, texture) > MAX_TEXTURE_TRIANGLES {
        return Err(too_fine());
    }
    let cut = refine(&clean, &on, texture.pattern.edge(texture.size))?;

    // Borders of the textured area and sharp edges inside it stay where they are.
    let normals: Vec<Point> = clean
        .triangles
        .iter()
        .map(|&t| unit(area_normal(&clean.vertices, t)))
        .collect();
    let sharp = SHARP_DEGREES.to_radians().cos();
    let pinned: Vec<(Point, Point)> = edge_triangles(&clean.triangles)
        .into_iter()
        .filter(|(_, uses)| match uses.as_slice() {
            &[i, j] => on[i] != on[j] || (on[i] && dot(normals[i], normals[j]) < sharp),
            uses => uses.iter().any(|&i| on[i]),
        })
        .map(|((a, b), _)| (clean.vertices[a], clean.vertices[b]))
        .collect();
    let reach = texture.margin.max(1e-3);
    let cell = reach.max(texture.pattern.edge(texture.size) * 4.);
    let slot = |p: Point| p.map(|v| (v / cell).floor() as i64);
    let mut grid: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    let around = reach + cell / 2.;
    for (index, &(a, b)) in pinned.iter().enumerate() {
        // Walk along the edge, so a long one only fills the cells it passes.
        let steps = (length(sub(b, a)) / cell).ceil().max(1.) as usize;
        for step in 0..=steps {
            let p = add(a, scale(sub(b, a), step as f64 / steps as f64));
            let lo = slot(p.map(|v| v - around));
            let hi = slot(p.map(|v| v + around));
            for x in lo[0]..=hi[0] {
                for y in lo[1]..=hi[1] {
                    for z in lo[2]..=hi[2] {
                        let list = grid.entry([x, y, z]).or_default();
                        if list.last() != Some(&index) {
                            list.push(index);
                        }
                    }
                }
            }
        }
    }

    let mut push = vec![[0.; 3]; cut.vertices.len()];
    let mut owner: Vec<Option<usize>> = vec![None; cut.vertices.len()];
    for (&t, &source) in cut.triangles.iter().zip(&cut.source) {
        if !on[source] {
            continue;
        }
        let n = area_normal(&cut.vertices, t);
        for i in t {
            push[i] = add(push[i], n);
            owner[i] = Some(source);
        }
    }
    let axes: Vec<Option<Axis>> = clean
        .faces
        .iter()
        .enumerate()
        .map(|(face, surface)| match surface {
            Surface::Cylinder { radius } => axis(&clean, face, *radius),
            _ => None,
        })
        .collect();

    let mut vertices = cut.vertices.clone();
    for (i, vertex) in vertices.iter_mut().enumerate() {
        let Some(source) = owner[i] else { continue };
        let p = cut.vertices[i];
        let near = grid
            .get(&slot(p))
            .into_iter()
            .flatten()
            .map(|&s| segment_distance2(p, pinned[s].0, pinned[s].1))
            .fold(f64::INFINITY, f64::min)
            .sqrt();
        if near <= 1e-6 {
            continue;
        }
        let fade = if texture.margin > 0. {
            smooth(near / texture.margin)
        } else {
            1.
        };
        let normal = unit(push[i]);
        let face = clean.triangle_faces[source].0;
        let h = height(texture, p, normal, axes.get(face).and_then(Option::as_ref));
        let offset = texture.depth
            * match texture.direction {
                Direction::Out => h,
                Direction::In => -h,
                Direction::Both => h - 0.5,
            };
        *vertex = add(p, scale(normal, offset * fade));
    }
    Ok(Textured {
        mesh: Mesh {
            faces: clean.faces.clone(),
            triangle_faces: cut
                .source
                .iter()
                .map(|&s| clean.triangle_faces[s])
                .collect(),
            vertices,
            triangles: cut.triangles,
        },
        lost_faces,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Body, BoxKernel, Tessellator};

    fn cube(side: f64) -> Mesh {
        BoxKernel.tessellate(&Body::new([0.; 3], [side; 3]).unwrap())
    }

    fn closed(mesh: &Mesh) -> bool {
        let mut edges = HashMap::<(usize, usize), (u32, i32)>::new();
        for &[a, b, c] in &mesh.triangles {
            for (s, e) in [(a, b), (b, c), (c, a)] {
                let entry = edges.entry(edge_key(s, e)).or_default();
                entry.0 += 1;
                entry.1 += if s < e { 1 } else { -1 };
            }
        }
        edges.values().all(|&(uses, turn)| uses == 2 && turn == 0)
    }

    fn volume(mesh: &Mesh) -> f64 {
        mesh.triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| mesh.vertices[i]);
                dot(a, cross(b, c)) / 6.
            })
            .sum()
    }

    #[test]
    fn every_pattern_keeps_a_cube_closed_and_within_depth() {
        let base = cube(12.);
        for pattern in Pattern::ALL {
            for direction in Direction::ALL {
                let texture = Texture {
                    direction,
                    faces: Faces::All,
                    ..Texture::preset(pattern)
                };
                let out = apply(&base, &texture).unwrap().mesh;
                assert!(closed(&out), "{pattern:?} {direction:?} opened the mesh");
                let (lo, hi) = bounds(&out.vertices);
                for i in 0..3 {
                    assert!(lo[i] >= -texture.depth - 1e-9, "{pattern:?}");
                    assert!(hi[i] <= 12. + texture.depth + 1e-9, "{pattern:?}");
                }
                let change = volume(&out) - 1728.;
                match direction {
                    Direction::Out => assert!(change > 1., "{pattern:?} {change}"),
                    Direction::In => assert!(change < -1., "{pattern:?} {change}"),
                    Direction::Both => {}
                }
            }
        }
    }

    #[test]
    fn untextured_faces_do_not_move() {
        let base = cube(10.);
        let out = apply(&base, &Texture::preset(Pattern::Fuzzy)).unwrap().mesh;
        assert!(closed(&out));
        let (lo, hi) = bounds(&out.vertices);
        // Side walls only: the top and bottom stay flat.
        assert_eq!((lo[2], hi[2]), (0., 10.));
        assert!(hi[0] > 10.05);
    }

    #[test]
    fn the_edge_margin_stays_smooth() {
        let texture = Texture {
            margin: 2.,
            ..Texture::preset(Pattern::Fuzzy)
        };
        let out = apply(&cube(10.), &texture).unwrap().mesh;
        for v in &out.vertices {
            if v[2] == 0. || v[2] == 10. {
                assert!(v[0] <= 10. + 1e-9 && v[0] >= -1e-9);
            }
        }
    }

    #[test]
    fn a_picked_face_follows_a_resize_and_reports_when_lost() {
        let base = cube(10.);
        let mark = mark_at(&base, [10., 5., 5.], [1., 0., 0.]);
        let faces = Faces::Picked(vec![mark]);
        let bigger = cube(30.);
        let (on, lost) = chosen(&bigger, &faces);
        assert_eq!(lost, 0);
        assert_eq!(on.iter().filter(|&&v| v).count(), 2);
        let gone = Faces::Picked(vec![FaceMark {
            at: [0.5; 3],
            normal: [1., 0., 0.],
        }]);
        assert_eq!(chosen(&bigger, &gone).1, 1);
    }

    #[test]
    fn settings_round_trip_and_bad_lines_are_refused() {
        let mut texture = Texture {
            angle: 30.,
            seed: 7,
            ..Texture::preset(Pattern::Knurl)
        };
        texture.faces = Faces::Picked(vec![FaceMark {
            at: [1., 0.5, 0.25],
            normal: [0., 0., 1.],
        }]);
        assert_eq!(Texture::parse(&texture.encode()), Ok(texture.clone()));
        texture.faces = Faces::NotBottom;
        assert_eq!(Texture::parse(&texture.encode()), Ok(texture));
        for bad in ["", "fuzzy", "fuzzy 9 1 out 0 0 1 all", "fuzzy 0.3 0 out 0 0 1 all"] {
            assert!(Texture::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_turned_pattern_still_joins_up_around_a_cylinder() {
        let round = 62.8;
        for pattern in Pattern::ALL {
            if matches!(pattern, Pattern::Fuzzy | Pattern::Leather) {
                continue;
            }
            for degrees in [0., 17., 30., 45., 90.] {
                let (size, angle) = fit_around(pattern, round, 3., degrees);
                let (sin, cos) = angle.sin_cos();
                let at = |u: f64, v: f64| {
                    flat_height(pattern, u * cos + v * sin, v * cos - u * sin, size)
                };
                for (u, v) in [(0.3, 0.1), (11., 4.2), (-20., 7.7)] {
                    let gap = (at(u, v) - at(u + round, v)).abs();
                    assert!(gap < 1e-6, "{pattern:?} {degrees}: {gap}");
                }
            }
        }
    }

    /// An upright cylindrical face of radius 5 seen from inside, `degrees` round.
    fn inside_of_cylinder(degrees: f64) -> Mesh {
        let steps = 24;
        let mut vertices = Vec::new();
        for i in 0..=steps {
            let a = (degrees * i as f64 / steps as f64).to_radians();
            vertices.push([5. * a.cos(), 5. * a.sin(), 0.]);
            vertices.push([5. * a.cos(), 5. * a.sin(), 10.]);
        }
        let triangles: Vec<_> = (0..steps)
            .flat_map(|i| {
                let k = 2 * i;
                [[k, k + 1, k + 2], [k + 2, k + 1, k + 3]]
            })
            .collect();
        Mesh {
            faces: vec![Surface::Cylinder { radius: 5. }],
            triangle_faces: vec![crate::FaceId(0); triangles.len()],
            vertices,
            triangles,
        }
    }

    #[test]
    fn holes_stay_smooth_but_inside_corners_do_not() {
        let (hole, lost) = chosen(&inside_of_cylinder(360.), &Faces::Sides);
        assert_eq!((hole.iter().filter(|&&on| on).count(), lost), (0, 0));
        let (corner, _) = chosen(&inside_of_cylinder(90.), &Faces::Sides);
        assert!(corner.iter().all(|&on| on));
    }

    #[test]
    fn outside_walls_leave_the_inside_of_a_tube_smooth() {
        let mut both = inside_of_cylinder(360.);
        // Around it, a wider wall seen from outside.
        let shift = both.vertices.len();
        let outer: Vec<Point> = both.vertices.iter().map(|v| [v[0] * 2., v[1] * 2., v[2]]).collect();
        let turned: Vec<[usize; 3]> = both
            .triangles
            .iter()
            .map(|&[a, b, c]| {
                // Whichever way the inner wall faces, face the other way.
                [a + shift, c + shift, b + shift]
            })
            .collect();
        let inner = turned.len();
        both.vertices.extend(outer);
        both.triangles.extend(turned);
        both.triangle_faces.extend(vec![crate::FaceId(0); inner]);
        both.faces = vec![Surface::Other];
        let (on, _) = chosen(&both, &Faces::Outside);
        let count = |range: &[bool]| range.iter().filter(|&&on| on).count();
        // One wall of the pair faces open air and the other faces across the tube.
        assert_eq!(count(&on[..inner]) + count(&on[inner..]), inner);
        assert!(count(&on[..inner]) == 0 || count(&on[inner..]) == 0);
        let texture = Texture {
            faces: Faces::Outside,
            ..Texture::default()
        };
        assert_eq!(Texture::parse(&texture.encode()), Ok(texture));
    }

    #[test]
    fn a_removed_step_does_not_hand_its_texture_to_the_face_below() {
        let plate = BoxKernel.tessellate(&Body::new([0.; 3], [100., 100., 4.]).unwrap());
        let above = FaceMark {
            at: [0.5, 0.5, 1.25],
            normal: [0., 0., 1.],
        };
        assert_eq!(chosen(&plate, &Faces::Picked(vec![above])).1, 1);
    }

    #[test]
    fn a_texture_that_is_too_fine_is_refused() {
        let texture = Texture {
            size: 0.2,
            faces: Faces::All,
            ..Texture::preset(Pattern::Fuzzy)
        };
        assert!(apply(&cube(400.), &texture).is_err());
    }
}
