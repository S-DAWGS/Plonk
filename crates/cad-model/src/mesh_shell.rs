//! Shared edge-connected shell facts for imported and serialized meshes.
//! Callers own their coordinate precision and closed/oriented edge checks.
//! A bounds check can reject impossible inward cavities, but cannot prove
//! containment or absence of self-intersections.
use crate::Point;
use std::collections::BTreeMap;

fn root(parents: &mut [usize], mut n: usize) -> usize {
    while parents[n] != n {
        parents[n] = parents[parents[n]];
        n = parents[n];
    }
    n
}

/// Join faces sharing an edge, not merely a vertex. `parents` initially
/// contains each triangle's own index, in the caller's triangle order.
pub fn join(parents: &mut [usize], first: usize, second: usize) {
    let first = root(parents, first);
    let second = root(parents, second);
    parents[second] = first;
}

pub fn signed_volume(points: [Point; 3], origin: Point) -> f64 {
    let [a, b, c] = points.map(|p| std::array::from_fn::<_, 3, _>(|i| p[i] - origin[i]));
    (a[0] * (b[1] * c[2] - b[2] * c[1])
        + a[1] * (b[2] * c[0] - b[0] * c[2])
        + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.
}

struct Shell {
    origin: Point,
    min: Point,
    max: Point,
    volume: f64,
}

impl Shell {
    fn new(origin: Point) -> Self {
        Self { origin, min: origin, max: origin, volume: 0. }
    }

    fn add(&mut self, points: [Point; 3]) {
        for point in points {
            for k in 0..3 {
                self.min[k] = self.min[k].min(point[k]);
                self.max[k] = self.max[k].max(point[k]);
            }
        }
        // Use a reference inside each component's coordinate neighbourhood.
        self.volume += signed_volume(points, self.origin);
    }

    fn bounds_contain(&self, other: &Self) -> bool {
        (0..3).all(|k| self.min[k] <= other.min[k] && self.max[k] >= other.max[k])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issue {
    Degenerate,
    DisjointInward,
}

impl Issue {
    pub fn description(self) -> &'static str {
        match self {
            Self::Degenerate => "contains a shell without finite nonzero volume",
            Self::DisjointInward => "contains an inward-facing shell outside any possible outer shell",
        }
    }

    pub fn mesh_description(self) -> &'static str {
        match self {
            Self::Degenerate => "mesh contains a shell without finite nonzero volume",
            Self::DisjointInward => "mesh contains an inward-facing shell outside any possible outer shell",
        }
    }
}

pub struct Summary {
    pub volume: f64,
    pub issue: Option<Issue>,
}

/// The triangles and joined parent indices must be in matching order.
/// Only use for closed, consistently oriented meshes; negative components
/// within a possible outer component's bounds may represent cavities.
pub fn summarize(parents: &mut [usize], triangles: impl IntoIterator<Item = [Point; 3]>) -> Summary {
    let mut shells = BTreeMap::<usize, Shell>::new();
    for (i, points) in triangles.into_iter().enumerate() {
        shells.entry(root(parents, i)).or_insert_with(|| Shell::new(points[0])).add(points);
    }
    let issue = if shells.values().any(|s| !s.volume.is_finite() || s.volume == 0.) {
        Some(Issue::Degenerate)
    } else if shells.values().filter(|s| s.volume < 0.).any(|negative| {
        !shells.values().any(|positive| positive.volume > 0. && positive.bounds_contain(negative))
    }) {
        Some(Issue::DisjointInward)
    } else { None };
    Summary { volume: shells.values().map(|s| s.volume).sum(), issue }
}
