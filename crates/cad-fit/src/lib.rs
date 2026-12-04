//! Fit Check and Motion Studio geometry.
//!
//! How close two parts come, where they collide, and what happens as a hinge or
//! slider moves through its range. Everything works on the kernel's triangle
//! meshes, which Open CASCADE builds to within 0.005 mm of the true surface, so
//! clearances are good to about 0.01 mm.
//!
//! The small API:
//!
//! ```ignore
//! let lid = Part::new(lid_id, &kernel.shared_mesh(&lid_body));
//! let base = Part::new(base_id, &kernel.shared_mesh(&base_body));
//! let report = check(&[lid, base]);
//! report.clearance;   // Option<Clearance>: mm, the two closest points, the part IDs
//! report.collisions;  // Vec<Collision>: where they cut through each other, and which parts
//! ```
//!
//! Parts that only touch (a lid resting on a rim) have 0 mm clearance but no
//! collision; a collision means one part cuts into the other.
mod bvh;
pub mod coupon;
pub mod demo;
pub mod enclosure;
pub mod inserts;
mod fit;
mod geometry;
mod joint;
pub mod measured_fit;
mod study;

pub use fit::{Allowance, FeatureKind, FeatureRef, FitCheck, FitReport, Verdict};
pub use joint::{sweep, FirstCollision, Joint, Pose, Sample, Sweep};
pub use study::Study;

use bvh::Bvh;
use cad_model::{BodyId, FaceId, Mesh, Point, Surface};
use geometry::Triangle;
use glam::DVec3;
use std::sync::Arc;

/// One solid, as triangles in world space (posed where it currently is).
/// Cloning is cheap: the triangles and their tree are shared.
#[derive(Clone)]
pub struct Part {
    pub id: BodyId,
    shape: Arc<Shape>,
}

struct Shape {
    triangles: Vec<Triangle>,
    faces: Vec<FaceId>,
    surfaces: Vec<Surface>,
    bvh: Bvh,
}

/// The gap between two parts: how wide, between which points, and which parts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clearance {
    pub mm: f64,
    /// The closest point on the first part, and on the second.
    pub points: [Point; 2],
    pub parts: [BodyId; 2],
}

/// A place where two parts cut into each other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Collision {
    pub location: Point,
    pub parts: [BodyId; 2],
}

/// Everything [`check`] finds among a set of parts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// The tightest gap between any two parts (0 when some touch or collide).
    pub clearance: Option<Clearance>,
    pub collisions: Vec<Collision>,
}

impl Part {
    pub fn new(id: BodyId, mesh: &Mesh) -> Self {
        Self::posed(id, mesh, &Pose::IDENTITY)
    }

    /// The part moved by `pose` (a hinge angle or slider position, say).
    pub fn posed(id: BodyId, mesh: &Mesh, pose: &Pose) -> Self {
        let triangles: Vec<Triangle> = mesh
            .triangles
            .iter()
            .map(|t| t.map(|i| pose.apply(DVec3::from_array(mesh.vertices[i]))))
            .collect();
        Self::from_triangles(
            id,
            triangles,
            mesh.triangle_faces.clone(),
            mesh.faces.clone(),
        )
    }

    fn from_triangles(
        id: BodyId,
        triangles: Vec<Triangle>,
        faces: Vec<FaceId>,
        surfaces: Vec<Surface>,
    ) -> Self {
        let bvh = Bvh::new(&triangles);
        Self {
            id,
            shape: Arc::new(Shape {
                triangles,
                faces,
                surfaces,
                bvh,
            }),
        }
    }

    /// The face nearest to `point` (a point picked on it).
    pub fn face_at(&self, point: Point) -> Option<FaceId> {
        let p = DVec3::from_array(point);
        self.shape
            .triangles
            .iter()
            .zip(&self.shape.faces)
            .map(|(t, &face)| {
                (
                    geometry::closest_on_triangle(p, *t).distance_squared(p),
                    face,
                )
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, face)| face)
    }

    /// Just one face of this part, as a part of its own.
    pub fn face(&self, face: FaceId) -> Part {
        let triangles: Vec<Triangle> = self
            .shape
            .triangles
            .iter()
            .zip(&self.shape.faces)
            .filter(|(_, &f)| f == face)
            .map(|(t, _)| *t)
            .collect();
        let faces = vec![face; triangles.len()];
        Self::from_triangles(self.id, triangles, faces, self.shape.surfaces.clone())
    }

    pub fn feature_kind(&self, face: FaceId) -> FeatureKind {
        fit::kind(self, face)
    }

    pub fn surface(&self, face: FaceId) -> Option<Surface> {
        self.shape.surfaces.get(face.0).copied()
    }

    fn triangles_of(&self, face: FaceId) -> impl Iterator<Item = &Triangle> {
        self.shape
            .triangles
            .iter()
            .zip(&self.shape.faces)
            .filter(move |(_, &f)| f == face)
            .map(|(t, _)| t)
    }

    pub fn bounds(&self) -> Option<(Point, Point)> {
        self.shape
            .bvh
            .bounds()
            .map(|(l, h)| (l.to_array(), h.to_array()))
    }
}

/// How close two parts come: 0 when they touch or cut into each other.
pub fn clearance(a: &Part, b: &Part) -> Option<Clearance> {
    let mut points = None;
    let mut found = f64::INFINITY;
    a.shape.bvh.nearest(&b.shape.bvh, &mut |i, j| {
        let (ta, tb) = (&a.shape.triangles[i], &b.shape.triangles[j]);
        if let Some(at) = geometry::crossing(ta, tb) {
            points = Some((at, at));
            found = 0.;
            return 0.;
        }
        let (p, q) = geometry::closest_between(ta, tb);
        let d = p.distance(q);
        if d < found {
            found = d;
            points = Some((p, q));
        }
        d
    });
    points.map(|(p, q)| Clearance {
        mm: found,
        points: [p.to_array(), q.to_array()],
        parts: [a.id, b.id],
    })
}

/// Where two parts cut into each other. Nearby crossings are merged, so each
/// collision is one spot to look at (crossings within 3 mm are one spot).
pub fn collisions(a: &Part, b: &Part) -> Vec<Collision> {
    const MERGE_MM: f64 = 3.;
    let mut spots: Vec<(DVec3, usize)> = Vec::new();
    a.shape.bvh.pairs_near(&b.shape.bvh, 0., &mut |i, j| {
        if let Some(at) = geometry::crossing(&a.shape.triangles[i], &b.shape.triangles[j]) {
            match spots
                .iter_mut()
                .find(|(centre, n)| (*centre / *n as f64).distance(at) < MERGE_MM)
            {
                Some((sum, n)) => {
                    *sum += at;
                    *n += 1;
                }
                None => spots.push((at, 1)),
            }
        }
    });
    spots
        .into_iter()
        .map(|(sum, n)| Collision {
            location: (sum / n as f64).to_array(),
            parts: [a.id, b.id],
        })
        .collect()
}

/// Every pair of `parts`: the tightest clearance and all collisions.
pub fn check(parts: &[Part]) -> Report {
    let mut report = Report::default();
    for (i, a) in parts.iter().enumerate() {
        for b in &parts[i + 1..] {
            add_pair(&mut report, a, b);
        }
    }
    report
}

/// One moving part against the others (Motion Studio's question).
pub fn check_against(moving: &Part, others: &[Part]) -> Report {
    let mut report = Report::default();
    for other in others.iter().filter(|o| o.id != moving.id) {
        add_pair(&mut report, moving, other);
    }
    report
}

fn add_pair(report: &mut Report, a: &Part, b: &Part) {
    report.collisions.extend(collisions(a, b));
    if let Some(gap) = clearance(a, b) {
        if report.clearance.is_none_or(|best| gap.mm < best.mm) {
            report.clearance = Some(gap);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use cad_model::{Body, BoxKernel, Tessellator};

    pub fn block_part(id: usize, origin: Point, size: Point) -> Part {
        let body = Body::new(origin, size).unwrap();
        Part::new(body_id(id), &BoxKernel.tessellate(&body))
    }

    pub fn body_id(n: usize) -> BodyId {
        cad_model::Document::from_bodies(vec![Body::new([0.; 3], [1.; 3]).unwrap(); n + 1])
            .id_at(n)
            .unwrap()
    }

    #[test]
    fn blocks_apart_touching_and_overlapping() {
        let a = block_part(0, [0.; 3], [10.; 3]);
        // 0.25 mm to the right.
        let b = block_part(1, [10.25, 2., 2.], [5.; 3]);
        let gap = clearance(&a, &b).unwrap();
        assert!((gap.mm - 0.25).abs() < 1e-9, "{}", gap.mm);
        assert_eq!(gap.parts, [a.id, b.id]);
        assert!((gap.points[0][0] - 10.).abs() < 1e-9 && (gap.points[1][0] - 10.25).abs() < 1e-9);
        assert!(collisions(&a, &b).is_empty());
        // Resting against it: no gap, but no collision either.
        let resting = block_part(1, [10., 2., 2.], [5.; 3]);
        assert_eq!(clearance(&a, &resting).unwrap().mm, 0.);
        assert!(collisions(&a, &resting).is_empty());
        // Pushed 1 mm in: collisions along the overlap, reported at their spots.
        let inside = block_part(1, [9., 2., 2.], [5.; 3]);
        let hits = collisions(&a, &inside);
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|c| c.parts == [a.id, inside.id]));
        assert!(hits
            .iter()
            .all(|c| (9. - 1e-9..=10. + 1e-9).contains(&c.location[0])));
        let report = check(&[a, inside]);
        assert_eq!(report.clearance.unwrap().mm, 0.);
        assert_eq!(report.collisions.len(), hits.len());
    }
}
