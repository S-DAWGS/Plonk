//! Faceted imports are printable geometry, not editable CAD solids.
use crate::{Block, Body, Motion, Placement, Point};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

pub const MAX_MESH_TRIANGLES: usize = 200_000;
pub const MAX_SCENE_MESH_TRIANGLES: usize = 500_000;
pub type StlTriangle = [[f32; 3]; 3];

#[derive(Clone, Debug, PartialEq)]
pub struct Facets {
    points: Vec<Point>,
    triangles: Vec<[usize; 3]>,
    fingerprint: u64,
    pub volume: f64,
    pub unmatched_edges: usize,
    pub overused_edges: usize,
    pub oriented: bool,
}

impl Facets {
    pub fn points(&self) -> &[Point] {
        &self.points
    }
    pub fn triangles(&self) -> &[[usize; 3]] {
        &self.triangles
    }
    pub fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    fn new(input: impl IntoIterator<Item = StlTriangle>) -> Result<Self, &'static str> {
        let mut ids = HashMap::new();
        let mut points: Vec<Point> = Vec::new();
        let mut triangles = Vec::new();
        let mut edges = HashMap::<(usize, usize), (u32, i32)>::new();
        let mut hash = DefaultHasher::new();
        let mut volume = 0.0;
        let sub = |a: Point, b: Point| std::array::from_fn(|i| a[i] - b[i]);
        let cross = |a: Point, b: Point| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        for (n, tri) in input.into_iter().enumerate() {
            if n >= MAX_MESH_TRIANGLES {
                return Err("An STL can have up to 200,000 triangles. Simplify it and try again.");
            }
            if tri
                .iter()
                .flatten()
                .any(|&x| !x.is_finite() || x.abs() > 1e9)
            {
                return Err("STL coordinates must be finite and within ±1 billion mm.");
            }
            let p = tri.map(|p| p.map(|x| f64::from(x) + 0.0));
            if cross(sub(p[1], p[0]), sub(p[2], p[0])) == [0.; 3] {
                continue;
            }
            let idx = p.map(|p| {
                let bits = p.map(f64::to_bits);
                bits.hash(&mut hash);
                *ids.entry(bits).or_insert_with(|| {
                    let i = points.len();
                    points.push(p);
                    i
                })
            });
            triangles.push(idx);
            let [a, b, c] = p.map(|p| sub(p, points[0]));
            let normal = cross(b, c);
            volume += (0..3).map(|i| a[i] * normal[i]).sum::<f64>() / 6.;
            let [a, b, c] = idx;
            for (a, b) in [(a, b), (b, c), (c, a)] {
                let e = edges.entry((a.min(b), a.max(b))).or_default();
                e.0 += 1;
                e.1 += if a < b { 1 } else { -1 };
            }
        }
        if triangles.is_empty() {
            return Err("STL has no usable triangles.");
        }
        Ok(Self {
            points,
            triangles,
            fingerprint: hash.finish(),
            volume,
            unmatched_edges: edges.values().filter(|e| e.0 == 1).count(),
            overused_edges: edges.values().filter(|e| e.0 > 2).count(),
            oriented: edges.values().all(|e| e.0 != 2 || e.1 == 0),
        })
    }

    pub fn printable(&self) -> bool {
        self.unmatched_edges == 0 && self.overused_edges == 0 && self.oriented && self.volume > 0.
    }
}

impl Body {
    pub fn imported_mesh(
        input: impl IntoIterator<Item = StlTriangle>,
    ) -> Result<Self, &'static str> {
        Self::placed_mesh(Arc::new(Facets::new(input)?), crate::IDENTITY_PLACEMENT)
    }

    pub fn placed_mesh(facets: Arc<Facets>, placement: Placement) -> Result<Self, &'static str> {
        let axes = [0, 1, 2].map(|i| [placement[i], placement[3 + i], placement[6 + i]]);
        let dot = |a: Point, b: Point| (0..3).map(|i| a[i] * b[i]).sum::<f64>();
        let [a, b, c] = axes;
        let handed = dot(
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ],
            c,
        );
        if placement.iter().any(|x| !x.is_finite())
            || (handed.abs() - 1.).abs() > 1e-6
            || axes.iter().any(|&a| (dot(a, a) - 1.).abs() > 1e-6)
            || [(a, b), (a, c), (b, c)]
                .into_iter()
                .any(|(a, b)| dot(a, b).abs() > 1e-6)
        {
            return Err("Invalid mesh placement.");
        }
        let motion = Motion::from_placement(placement);
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for &point in facets.points() {
            for (i, v) in motion.point(point).into_iter().enumerate() {
                if !v.is_finite() || v.abs() > 1e9 {
                    return Err("Mesh placement is outside the supported range.");
                }
                low[i] = low[i].min(v);
                high[i] = high[i].max(v);
            }
        }
        Ok(Self::ImportedMesh {
            facets,
            placement,
            block: Block {
                origin: low,
                size: std::array::from_fn(|i| high[i] - low[i]),
            },
        })
    }

    pub fn is_mesh(&self) -> bool {
        matches!(self, Self::ImportedMesh { .. })
    }
}
