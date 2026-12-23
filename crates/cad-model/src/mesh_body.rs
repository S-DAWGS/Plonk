//! Faceted imports are printable geometry, not editable CAD solids.
use crate::{mesh_shell, Block, Body, Motion, Placement, Point};
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

pub const MAX_MESH_TRIANGLES: usize = 200_000;
pub const MAX_SCENE_MESH_TRIANGLES: usize = 500_000;
pub type StlTriangle = [[f32; 3]; 3];

/// Area of a triangle in square millimetres.
pub fn triangle_area(a: Point, b: Point, c: Point) -> f64 {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let cross = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    0.5 * cross.iter().map(|x| x * x).sum::<f64>().sqrt()
}

#[cfg(test)]
mod area_tests {
    use super::triangle_area;

    #[test]
    fn triangle_area_matches_known_triangle() {
        assert_eq!(triangle_area([0., 0., 0.], [4., 0., 0.], [0., 3., 0.]), 6.);
    }

    #[test]
    fn triangulated_rectangle_sums_to_its_dimensions() {
        let a = [0., 0., 0.];
        let b = [8., 0., 0.];
        let c = [8., 5., 0.];
        let d = [0., 5., 0.];
        assert_eq!(triangle_area(a, b, c) + triangle_area(a, c, d), 40.);
    }

    #[test]
    fn degenerate_triangle_has_zero_area() {
        assert_eq!(triangle_area([0., 0., 0.], [1., 1., 1.], [2., 2., 2.]), 0.);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Facets {
    points: Vec<Point>,
    triangles: Vec<[usize; 3]>,
    fingerprint: u64,
    pub volume: f64,
    pub unmatched_edges: usize,
    pub overused_edges: usize,
    pub oriented: bool,
    shell_issue: Option<mesh_shell::Issue>,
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
    pub fn shell_issue(&self) -> Option<mesh_shell::Issue> {
        self.shell_issue
    }

    fn new(input: impl IntoIterator<Item = StlTriangle>) -> Result<Self, &'static str> {
        let mut ids = HashMap::new();
        let mut points: Vec<Point> = Vec::new();
        let mut triangles = Vec::new();
        let mut collinear = Vec::new();
        let mut edges = HashMap::<(usize, usize), (u32, i32, usize)>::new();
        let mut parents = Vec::new();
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
            let index = triangles.len();
            triangles.push(idx);
            parents.push(index);
            let [a, b, c] = p.map(|p| sub(p, points[0]));
            let normal = cross(b, c);
            volume += (0..3).map(|i| a[i] * normal[i]).sum::<f64>() / 6.;
            let [a, b, c] = idx;
            for (a, b) in [(a, b), (b, c), (c, a)] {
                let e = edges.entry((a.min(b), a.max(b))).or_insert((0, 0, index));
                if e.0 == 1 { mesh_shell::join(&mut parents, e.2, index); }
                e.0 += 1;
                e.1 += if a < b { 1 } else { -1 };
            }
        }
        if triangles.is_empty() {
            return Err("STL has no usable triangles.");
        }
        // Zero-area facets whose corners all belong to real faces.
        let slivers: Vec<[usize; 3]> = collinear
            .iter()
            .filter_map(|p| {
                let [a, b, c] = p.map(|p| ids.get(&p.map(f64::to_bits)).copied());
                Some([a?, b?, c?])
            })
            .collect();
        if split_t_junctions(&points, &mut triangles, &edges, &slivers) {
            // The rebuilt mesh has no slivers left, so this recurses once.
            let rebuilt: Vec<StlTriangle> = triangles
                .into_iter()
                .map(|tri| tri.map(|i| points[i].map(|x| x as f32)))
                .collect();
            return Self::new(rebuilt);
        }
        let unmatched_edges = edges.values().filter(|e| e.0 == 1).count();
        let overused_edges = edges.values().filter(|e| e.0 > 2).count();
        let oriented = edges.values().all(|e| e.0 != 2 || e.1 == 0);
        // Facets are immutable and shared by Arc across rigid placements.
        // Check component volumes once, not on each estimate or frame.
        let shell_issue = if unmatched_edges == 0 && overused_edges == 0 && oriented {
            let checked = mesh_shell::summarize(&mut parents, triangles.iter().map(|t| t.map(|i| points[i])));
            volume = checked.volume;
            checked.issue
        } else { None };
        Ok(Self {
            points,
            triangles,
            fingerprint: hash.finish(),
            volume,
            unmatched_edges,
            overused_edges,
            oriented,
            shell_issue,
        })
    }

    /// The same mesh with every point multiplied by `factor` (about the origin).
    fn scaled(&self, factor: f64) -> Self {
        let points: Vec<Point> = self.points.iter().map(|p| p.map(|x| x * factor)).collect();
        let mut hash = DefaultHasher::new();
        for &[a, b, c] in &self.triangles {
            for i in [a, b, c] {
                points[i].map(f64::to_bits).hash(&mut hash);
            }
        }
        Self {
            points,
            triangles: self.triangles.clone(),
            fingerprint: hash.finish(),
            volume: self.volume * factor.powi(3),
            ..*self
        }
    }

    pub fn printable(&self) -> bool {
        self.unmatched_edges == 0 && self.overused_edges == 0 && self.oriented
            && self.volume.is_finite() && self.volume > 0. && self.shell_issue.is_none()

    }
}

/// The largest length a measured size may be: 10 m.
pub const MAX_MEASURED_MM: f64 = 10_000.;

/// The width, depth and height (mm) of a mesh body, for the Inspector.
pub fn mesh_size(body: &Body) -> Option<Point> {
    body.is_mesh().then(|| body.size())
}

/// The axis with the longest side (the default for "Scale to measured size").
pub fn longest_axis(size: Point) -> usize {
    (1..3).fold(0, |best, i| if size[i] > size[best] { i } else { best })
}

/// The factor that makes a body of `size` measure `target_mm` along `axis`.
pub fn measured_scale_factor(size: Point, axis: usize, target_mm: f64) -> Result<f64, &'static str> {
    if axis > 2 {
        return Err("Pick X, Y or Z.");
    }
    if !target_mm.is_finite() || target_mm <= 0. {
        return Err("Type the length you measured, in mm. It must be more than 0.");
    }
    if target_mm > MAX_MEASURED_MM {
        return Err("That is longer than 10 m. Check the number you typed.");
    }
    if !size[axis].is_finite() || size[axis] <= 1e-9 {
        return Err("This mesh has no thickness along that direction. Pick another one.");
    }
    Ok(target_mm / size[axis])
}

/// The most points one patch of zero-area facets may join. Real T-junctions
/// have a handful; larger patches are left alone rather than searched.
const MAX_JUNCTION_POINTS: usize = 64;

/// Zero-area facets often seal a T-junction: one long boundary edge facing a
/// chain of shorter edges that meet it at points along its length. Split the
/// long edge's face into a fan across those points, so real faces close the
/// mesh. Only a chain that exactly matches the other side is repaired, so a
/// mesh that is really open stays open. Returns whether anything changed.
fn split_t_junctions(
    points: &[Point],
    triangles: &mut Vec<[usize; 3]>,
    edges: &HashMap<(usize, usize), (u32, i32, usize)>,
    slivers: &[[usize; 3]],
) -> bool {
    if slivers.is_empty() {
        return false;
    }
    let key = |a: usize, b: usize| (a.min(b), a.max(b));
    let sense = |a: usize, b: usize| if a < b { 1 } else { -1 };
    // Used by exactly one face, which runs from `a` to `b`.
    let boundary = |a: usize, b: usize| edges.get(&key(a, b)).is_some_and(|&(count, balance, _)| count == 1 && balance == sense(a, b));
    let sub = |a: Point, b: Point| -> Point { std::array::from_fn(|i| a[i] - b[i]) };
    let dot = |a: Point, b: Point| (0..3).map(|i| a[i] * b[i]).sum::<f64>();

    // Group sliver corners into patches: points joined through zero-area facets.
    let mut links = HashMap::<usize, Vec<usize>>::new();
    for &[a, b, c] in slivers {
        for (x, y) in [(a, b), (b, c), (c, a)] {
            links.entry(x).or_default().push(y);
            links.entry(y).or_default().push(x);
        }
    }
    let mut patch_of = HashMap::<usize, usize>::new();
    let mut patches: Vec<Vec<usize>> = Vec::new();
    for &start in links.keys() {
        if patch_of.contains_key(&start) {
            continue;
        }
        let id = patches.len();
        patch_of.insert(start, id);
        let mut members = vec![start];
        let mut next = 0;
        while let Some(&p) = members.get(next) {
            next += 1;
            for &q in &links[&p] {
                if let std::collections::hash_map::Entry::Vacant(slot) = patch_of.entry(q) {
                    slot.insert(id);
                    members.push(q);
                }
            }
        }
        patches.push(members);
    }

    let mut used = HashSet::new();
    let mut fans = Vec::new();
    for face in triangles.iter_mut() {
        let tri = *face;
        for i in 0..3 {
            let (a, b, c) = (tri[i], tri[(i + 1) % 3], tri[(i + 2) % 3]);
            let (Some(&patch), Some(&other)) = (patch_of.get(&a), patch_of.get(&b)) else {
                continue;
            };
            let members = &patches[patch];
            if patch != other
                || members.len() > MAX_JUNCTION_POINTS
                || !boundary(a, b)
                || used.contains(&key(a, b))
            {
                continue;
            }
            // Patch points strictly inside the edge, in order from `a` to `b`.
            let u = sub(points[b], points[a]);
            let length = dot(u, u);
            let mut mids: Vec<(f64, usize)> = members
                .iter()
                .filter(|&&p| p != a && p != b)
                .filter_map(|&p| {
                    let v = sub(points[p], points[a]);
                    let along = dot(u, v) / length;
                    let off = sub(v, u.map(|x| x * along));
                    (along > 0. && along < 1. && dot(off, off) <= 1e-12 * length)
                        .then_some((along, p))
                })
                .collect();
            if mids.is_empty() {
                continue;
            }
            mids.sort_by(|x, y| x.0.total_cmp(&y.0));
            let chain: Vec<usize> = std::iter::once(a)
                .chain(mids.iter().map(|&(_, p)| p))
                .chain(std::iter::once(b))
                .collect();
            // The other side must run back along every piece of the chain.
            let sealed = chain
                .windows(2)
                .all(|w| boundary(w[1], w[0]) && !used.contains(&key(w[0], w[1])))
                && mids
                    .iter()
                    .all(|&(_, m)| m != c && !edges.contains_key(&key(m, c)));
            if !sealed {
                continue;
            }
            used.insert(key(a, b));
            used.extend(chain.windows(2).map(|w| key(w[0], w[1])));
            used.extend(mids.iter().map(|&(_, m)| key(m, c)));
            let mut fan = chain.windows(2).map(|w| [w[0], w[1], c]);
            *face = fan.next().expect("a chain with a midpoint has two pieces");
            fans.extend(fan);
            break;
        }
    }
    let changed = !fans.is_empty();
    triangles.extend(fans);
    changed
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

    /// Scale a mesh uniformly so its `axis` (0 = X width, 1 = Y depth, 2 = Z
    /// height) measures `target_mm`. The body grows or shrinks about its own
    /// centre; if it sat on the bed (lowest point at Z 0) it stays on the bed.
    pub fn scaled_to_measured(&self, axis: usize, target_mm: f64) -> Result<Self, &'static str> {
        let Self::ImportedMesh { facets, placement, block } = self else {
            return Err("Scale to measured size works on STL meshes only.");
        };
        let factor = measured_scale_factor(block.size, axis, target_mm)?;
        let scaled = Arc::new(facets.scaled(factor));
        let moved = Self::placed_mesh(scaled.clone(), *placement)?;
        let Self::ImportedMesh { block: now, .. } = &moved else {
            unreachable!()
        };
        let on_bed = block.origin[2].abs() < 1e-9;
        let mut shifted = *placement;
        for i in 0..3 {
            let centre = |b: &Block| b.origin[i] + b.size[i] / 2.;
            shifted[9 + i] += if i == 2 && on_bed {
                block.origin[2] - now.origin[2]
            } else {
                centre(block) - centre(now)
            };
        }
        Self::placed_mesh(scaled, shifted)
    }

    pub fn is_mesh(&self) -> bool {
        matches!(self, Self::ImportedMesh { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immutable_facets_check_each_connected_shell_without_rejecting_cavities() {
        use crate::{BoxKernel, Tessellator};
        let cube = |origin, size| {
            let mesh = BoxKernel.tessellate(&Body::new(origin, [size; 3]).unwrap());
            mesh.triangles.into_iter().map(|tri| tri.map(|i| mesh.vertices[i].map(|v| v as f32))).collect::<Vec<_>>()
        };
        let outer = cube([0.; 3], 20.);
        let inward = |tri: StlTriangle| [tri[0], tri[2], tri[1]];
        let bad = Facets::new(outer.iter().copied().chain(cube([30., 0., 0.], 10.).into_iter().map(inward))).unwrap();
        assert!(!bad.printable() && bad.oriented && bad.unmatched_edges == 0);
        assert_eq!(bad.shell_issue(), Some(mesh_shell::Issue::DisjointInward));
        assert!((bad.volume - 7000.).abs() < 1e-6);
        let (a,b,c,d) = ([30., 0., 0.], [31., 0., 0.], [30., 1., 0.], [31., 1., 0.]);
        let flat = Facets::new(outer.iter().copied().chain([[a,c,b], [a,b,d], [a,d,c], [b,c,d]])).unwrap();
        assert!(!flat.printable());
        assert_eq!(flat.shell_issue(), Some(mesh_shell::Issue::Degenerate));
        let cavity = Facets::new(outer.iter().copied().chain(cube([5.; 3], 10.).into_iter().map(inward))).unwrap();
        assert!(cavity.printable() && cavity.shell_issue().is_none());
        assert!((cavity.volume - 7000.).abs() < 1e-6);
        let independent = Facets::new(outer.into_iter().chain(cube([30., 0., 0.], 10.))).unwrap();
        assert!(independent.printable());
        assert!((independent.volume - 9000.).abs() < 1e-6);
    }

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

    #[test]
    fn repairs_an_edge_with_two_t_junctions_sealed_by_several_slivers() {
        let (a, b, c, d) = ([0., 0., 0.], [3., 0., 0.], [0., 3., 0.], [0., 0., 3.]);
        let (m1, m2) = ([1., 0., 0.], [2., 0., 0.]);
        // The front face meets edge a–b at m1 and m2; the bottom face doesn't.
        let real = [
            [a, c, b],
            [a, m1, d],
            [m1, m2, d],
            [m2, b, d],
            [a, d, c],
            [b, c, d],
        ];
        // Two zero-area facets in a fan from `a` seal the gap between them.
        let slivers = [[a, b, m2], [a, m2, m1]];
        let repaired = Facets::new(real.into_iter().chain(slivers)).unwrap();
        assert!(repaired.printable(), "{repaired:?}");
        assert_eq!(repaired.triangles().len(), 8);
        assert!((repaired.volume - 27. / 6.).abs() < 1e-12);

        // Same chain but one sliver missing: still open, never hidden.
        let open = Facets::new(real.into_iter().chain([slivers[0]])).unwrap();
        assert!(!open.printable());
    }

    /// A closed box mesh from `low` with `size`.
    fn box_mesh(low: [f32; 3], size: [f32; 3]) -> Body {
        let p = |x: usize, y: usize, z: usize| {
            [
                low[0] + size[0] * x as f32,
                low[1] + size[1] * y as f32,
                low[2] + size[2] * z as f32,
            ]
        };
        let quads = [
            [p(0, 0, 0), p(0, 1, 0), p(1, 1, 0), p(1, 0, 0)],
            [p(0, 0, 1), p(1, 0, 1), p(1, 1, 1), p(0, 1, 1)],
            [p(0, 0, 0), p(1, 0, 0), p(1, 0, 1), p(0, 0, 1)],
            [p(1, 0, 0), p(1, 1, 0), p(1, 1, 1), p(1, 0, 1)],
            [p(1, 1, 0), p(0, 1, 0), p(0, 1, 1), p(1, 1, 1)],
            [p(0, 1, 0), p(0, 0, 0), p(0, 0, 1), p(0, 1, 1)],
        ];
        let tris: Vec<StlTriangle> = quads
            .iter()
            .flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]])
            .collect();
        Body::imported_mesh(tris).unwrap()
    }

    #[test]
    fn longest_axis_defaults_to_the_biggest_side() {
        assert_eq!(longest_axis([10., 30., 20.]), 1);
        assert_eq!(longest_axis([5., 5., 5.]), 0);
    }

    #[test]
    fn scale_reaches_the_measured_size_and_keeps_proportions() {
        let body = box_mesh([5., -3., 0.], [20., 30., 10.]);
        for axis in 0..3 {
            let after = body.scaled_to_measured(axis, 42.0).unwrap();
            let (s0, s1) = (body.size(), after.size());
            assert!((s1[axis] - 42.0).abs() < 1e-6);
            for i in 0..3 {
                assert!((s1[i] / s1[axis] - s0[i] / s0[axis]).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn scale_keeps_the_centre_and_the_bed() {
        let on_bed = box_mesh([5., -3., 0.], [20., 30., 10.]);
        let after = on_bed.scaled_to_measured(1, 45.).unwrap();
        let (a, b) = (on_bed.bounds(), after.bounds());
        assert!(b.0[2].abs() < 1e-9);
        for i in 0..2 {
            assert!(((a.0[i] + a.1[i]) - (b.0[i] + b.1[i])).abs() < 1e-9);
        }
        let floating = box_mesh([1., 1., 4.], [10., 10., 10.]);
        let (a, b) = (floating.bounds(), floating.scaled_to_measured(0, 25.).unwrap().bounds());
        for i in 0..3 {
            assert!(((a.0[i] + a.1[i]) - (b.0[i] + b.1[i])).abs() < 1e-9);
        }
    }

    #[test]
    fn bad_measurements_are_rejected_with_a_plain_message() {
        let body = box_mesh([0.; 3], [10.; 3]);
        for bad in [0., -5., f64::NAN, f64::INFINITY, 10_000.5, 1e12] {
            assert!(body.scaled_to_measured(0, bad).is_err(), "{bad}");
        }
        assert!(body.scaled_to_measured(3, 10.).is_err());
        assert!(measured_scale_factor([10., 10., 0.], 2, 5.).is_err());
        assert!(measured_scale_factor([10., 10., 0.], 0, 5.).is_ok());
        assert!(Body::new([0.; 3], [1.; 3]).unwrap().scaled_to_measured(0, 5.).is_err());
    }

    #[test]
    fn document_scale_is_one_undo_step_and_rejections_change_nothing() {
        let mut doc = crate::Document::default();
        doc.add(box_mesh([5., -3., 0.], [20., 30., 10.]));
        let id = doc.id_at(0).unwrap();
        let original = doc.bodies()[0].clone();
        for bad in [0., -1., f64::NAN, 20_000.] {
            assert!(doc.scale_to_measured(id, 0, bad).is_err());
        }
        assert_eq!(doc.bodies()[0], original);
        assert!(doc.steps().0.len() == 1);
        doc.scale_to_measured(id, 0, 42.).unwrap();
        assert!((doc.bodies()[0].size()[0] - 42.).abs() < 1e-6);
        assert_eq!(doc.steps().0.len(), 2);
        assert!(doc.undo());
        assert_eq!(doc.bodies()[0], original);
        assert!(doc.redo());
        assert!((doc.bodies()[0].size()[0] - 42.).abs() < 1e-6);
    }
}
