//! Faceted imports are printable geometry, not editable CAD solids.
use crate::{Block, Body, Motion, Placement, Point};
use std::{
    collections::{HashMap, HashSet},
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
        let mut collinear = Vec::new();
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
                if p[0] != p[1] && p[1] != p[2] && p[0] != p[2] {
                    collinear.push(p);
                }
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
        if !collinear.is_empty() {
            let key = |a: usize, b: usize| (a.min(b), a.max(b));
            let sense = |a, b| if a < b { 1 } else { -1 };
            let mut mids = HashMap::<(usize, usize), Option<usize>>::new();
            for p in collinear {
                let [Some(a), Some(b), Some(c)] = p.map(|p| ids.get(&p.map(f64::to_bits)).copied())
                else {
                    continue;
                };
                let [a, b, mid] = [[a, b, c], [a, c, b], [b, c, a]]
                    .into_iter()
                    .max_by(|[a, b, _], [c, d, _]| {
                        let square =
                            |a, b| sub(points[a], points[b]).iter().map(|x| x * x).sum::<f64>();
                        square(*a, *b).total_cmp(&square(*c, *d))
                    })
                    .unwrap();
                mids.entry(key(a, b))
                    .and_modify(|value| *value = None)
                    .or_insert(Some(mid));
            }
            // A zero-area facet can mark one long boundary edge facing two short
            // ones. Split the real face instead of exporting a degenerate facet.
            let mut changed = Vec::new();
            let mut used = HashSet::new();
            for tri in &mut triangles {
                for i in 0..3 {
                    let (a, b, c) = (tri[i], tri[(i + 1) % 3], tri[(i + 2) % 3]);
                    let Some(&Some(mid)) = mids.get(&key(a, b)) else {
                        continue;
                    };
                    let group = [key(a, b), key(a, mid), key(mid, b), key(mid, c)];
                    if [a, b, c].contains(&mid)
                        || group.iter().any(|edge| used.contains(edge))
                        || edges.get(&group[0]) != Some(&(1, sense(a, b)))
                        || edges.get(&group[1]) != Some(&(1, -sense(a, mid)))
                        || edges.get(&group[2]) != Some(&(1, -sense(mid, b)))
                        || edges.contains_key(&group[3])
                    {
                        continue;
                    }
                    used.extend(group);
                    *tri = [a, mid, c];
                    changed.push([mid, b, c]);
                    break;
                }
            }
            if !changed.is_empty() {
                triangles.extend(changed);
                let rebuilt: Vec<StlTriangle> = triangles
                    .into_iter()
                    .map(|tri| tri.map(|i| points[i].map(|x| x as f32)))
                    .collect();
                return Self::new(rebuilt);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_a_boundary_sliver_with_real_faces_without_hiding_open_meshes() {
        let (a, b, c, d, m) = (
            [0., 0., 0.],
            [2., 0., 0.],
            [0., 2., 0.],
            [0., 0., 2.],
            [1., 0., 0.],
        );
        let faces = [
            [a, c, b],
            [a, m, d],
            [m, b, d],
            [a, d, c],
            [b, c, d],
            [a, b, m],
        ];
        let repaired = Facets::new(faces).unwrap();
        assert!(repaired.printable());
        assert_eq!(repaired.triangles().len(), 6);
        assert!((repaired.volume - 8. / 6.).abs() < 1e-12);
        assert!(repaired.triangles().iter().all(|t| ![a, b, m]
            .into_iter()
            .all(|p| { t.iter().any(|&i| repaired.points()[i] == p.map(f64::from)) })));
        let unsealed = Facets::new(
            faces
                .into_iter()
                .enumerate()
                .filter_map(|(i, t)| (i != 3).then_some(t)),
        )
        .unwrap();
        assert!(!unsealed.printable());
    }
}
