//! Welding loose triangles into a mesh, and checking that the mesh is closed.

use crate::Point;
use std::collections::HashMap;

/// Corners are rounded to a grid of 1e-8 mm before they are compared.
const GRID_PER_MM: f64 = 1e8;

/// A welded triangle mesh and the result of its edge check.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Welded {
    /// Shared corners, in the order they were first seen.
    pub vertices: Vec<Point>,
    /// Indices into `vertices`, keeping each input triangle's winding.
    pub triangles: Vec<[usize; 3]>,
    /// For each kept triangle, its position in the input.
    pub source: Vec<usize>,
    /// Every edge has exactly two triangles, one in each direction, and no
    /// triangle was dropped.
    pub manifold: bool,
    pub unmatched_edges: usize,
    pub overused_edges: usize,
    pub collapsed_edges: usize,
    /// Triangles left out because a corner was not a finite number.
    pub dropped_triangles: usize,
}

/// Joins corners that round to the same 1e-8 mm grid point into one vertex, then
/// checks every edge. A triangle with a NaN or infinite corner is dropped, and
/// the mesh then counts as not manifold.
pub fn weld(triangles: &[[Point; 3]]) -> Welded {
    let mut vertices: Vec<Point> = Vec::new();
    let mut ids = HashMap::<[i64; 3], usize>::with_capacity(triangles.len());
    // How many triangles use each edge in each direction.
    let mut directed = HashMap::<(usize, usize), u32>::with_capacity(triangles.len() * 3);
    let mut out = Welded::default();
    for (source, corners) in triangles.iter().enumerate() {
        if corners.iter().flatten().any(|x| !x.is_finite()) {
            out.dropped_triangles += 1;
            continue;
        }
        let index = corners.map(|p| {
            // Rounds half away from zero, like C++ llround.
            let key = p.map(|x| (x * GRID_PER_MM).round() as i64);
            *ids.entry(key).or_insert_with(|| {
                vertices.push(p);
                vertices.len() - 1
            })
        });
        for k in 0..3 {
            *directed.entry((index[k], index[(k + 1) % 3])).or_default() += 1;
        }
        out.triangles.push(index);
        out.source.push(source);
    }

    // Each undirected edge needs one triangle per direction. An edge used both
    // ways is counted once, from its lower-numbered end.
    out.manifold = !directed.is_empty() && out.dropped_triangles == 0;
    for (&(a, b), &forward) in &directed {
        let reverse = directed.get(&(b, a)).copied().unwrap_or(0);
        if reverse > 0 && b < a {
            continue;
        }
        if a != b && forward == 1 && reverse == 1 {
            continue;
        }
        out.manifold = false;
        if a == b {
            out.collapsed_edges += 1;
        } else if forward + reverse > 2 {
            out.overused_edges += 1;
        } else {
            out.unmatched_edges += 1;
        }
    }
    out.vertices = vertices;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const O: Point = [0., 0., 0.];
    const X: Point = [1., 0., 0.];
    const Y: Point = [0., 1., 0.];
    const Z: Point = [0., 0., 1.];

    /// A closed tetrahedron with outward counter-clockwise winding.
    fn tetrahedron() -> Vec<[Point; 3]> {
        vec![[O, Y, X], [O, X, Z], [O, Z, Y], [X, Y, Z]]
    }

    fn nudged(p: Point, by: f64) -> Point {
        [p[0] + by, p[1], p[2]]
    }

    #[test]
    fn empty_input_is_not_manifold() {
        let welded = weld(&[]);
        assert!(welded.vertices.is_empty() && welded.triangles.is_empty());
        assert!(!welded.manifold);
    }

    #[test]
    fn closed_tetrahedron_is_manifold() {
        let welded = weld(&tetrahedron());
        assert_eq!(welded.vertices.len(), 4);
        assert_eq!(welded.triangles.len(), 4);
        assert!(welded.manifold);
        assert_eq!(
            (
                welded.unmatched_edges,
                welded.overused_edges,
                welded.collapsed_edges
            ),
            (0, 0, 0)
        );
    }

    #[test]
    fn vertices_keep_first_seen_order() {
        let welded = weld(&tetrahedron());
        assert_eq!(welded.vertices, vec![O, Y, X, Z]);
        assert_eq!(
            welded.triangles,
            vec![[0, 1, 2], [0, 2, 3], [0, 3, 1], [2, 1, 3]]
        );
        assert_eq!(welded.source, vec![0, 1, 2, 3]);
    }

    #[test]
    fn points_within_weld_gap_merge() {
        let mut mesh = tetrahedron();
        mesh[3][0] = nudged(X, 0.4e-8);
        let welded = weld(&mesh);
        assert_eq!(welded.vertices.len(), 4);
        assert!(welded.manifold);
        // The first corner seen is the one kept.
        assert_eq!(welded.vertices[2], X);
    }

    #[test]
    fn points_past_weld_gap_stay_apart() {
        let mut mesh = tetrahedron();
        mesh[3][0] = nudged(X, 2e-8);
        let welded = weld(&mesh);
        assert_eq!(welded.vertices.len(), 5);
        assert!(!welded.manifold);
        assert_eq!(welded.unmatched_edges, 4);
    }

    #[test]
    fn negative_coordinates_weld_like_positive() {
        // Mirror the tetrahedron through the origin and flip each winding so it
        // still faces outward.
        let mirror = |p: Point| p.map(|x| -x);
        let mut mesh: Vec<[Point; 3]> = tetrahedron()
            .into_iter()
            .map(|[a, b, c]| [mirror(a), mirror(c), mirror(b)])
            .collect();
        mesh[3][0] = nudged(mirror(X), -0.4e-8);
        // Either side of zero rounds to the same grid point.
        mesh[1][0] = nudged(O, -0.4e-8);
        mesh[2][0] = nudged(O, 0.4e-8);
        let welded = weld(&mesh);
        assert_eq!(welded.vertices.len(), 4);
        assert!(welded.manifold);
    }

    #[test]
    fn missing_triangle_leaves_unmatched_edges() {
        let mut mesh = tetrahedron();
        mesh.pop();
        let welded = weld(&mesh);
        assert!(!welded.manifold);
        assert_eq!(
            (
                welded.unmatched_edges,
                welded.overused_edges,
                welded.collapsed_edges
            ),
            (3, 0, 0)
        );
    }

    #[test]
    fn three_triangles_on_one_edge_are_overused() {
        let mut mesh = tetrahedron();
        mesh.push([X, O, [0., -1., 0.]]);
        let welded = weld(&mesh);
        assert!(!welded.manifold);
        assert_eq!(
            (
                welded.unmatched_edges,
                welded.overused_edges,
                welded.collapsed_edges
            ),
            (2, 1, 0)
        );
    }

    #[test]
    fn degenerate_triangle_counts_collapsed_edge() {
        let welded = weld(&[[X, nudged(X, 0.4e-8), Y]]);
        assert_eq!(welded.triangles, vec![[0, 0, 1]]);
        assert!(!welded.manifold);
        assert_eq!(
            (
                welded.unmatched_edges,
                welded.overused_edges,
                welded.collapsed_edges
            ),
            (0, 0, 1)
        );
    }

    #[test]
    fn corners_that_are_not_numbers_drop_their_triangle() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut mesh = tetrahedron();
            mesh[1][2] = [bad, 0., 1.];
            let welded = weld(&mesh);
            assert_eq!(welded.dropped_triangles, 1);
            assert_eq!(welded.source, vec![0, 2, 3]);
            assert!(welded.vertices.iter().flatten().all(|x| x.is_finite()));
            assert!(!welded.manifold);
            assert_eq!(welded.unmatched_edges, 3);
        }
    }

    #[test]
    fn a_dropped_triangle_alone_still_marks_the_mesh_not_manifold() {
        // The tetrahedron is closed; the broken triangle shares no edges with it.
        let mut mesh = tetrahedron();
        mesh.push([[f64::NAN; 3], [5., 5., 5.], [6., 5., 5.]]);
        let welded = weld(&mesh);
        assert_eq!(welded.dropped_triangles, 1);
        assert_eq!(welded.unmatched_edges, 0);
        assert!(!welded.manifold);
    }
}
