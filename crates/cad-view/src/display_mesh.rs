//! What the viewport keeps for each shape, built once from the kernel's mesh:
//!
//! - the triangle corners in the layout the GPU reads (position, normal, face),
//! - the model edges (where two B-rep faces meet) and the edges two triangles share,
//! - a double-precision copy of the triangles for picking with the mouse.
//!
//! Orbiting, panning and hovering then only change the camera. Nothing here is
//! rebuilt until the shape itself changes.
use crate::camera::{face_colour, Line, View};
use cad_model::{FaceId, Mesh, Surface};
use glam::{DVec3, Vec3};
use std::collections::HashMap;
use std::rc::Rc;

/// One triangle corner as the GPU reads it (see `body.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Corner {
    pub position: [f32; 3],
    /// Flat on planes, averaged across the face on curved surfaces.
    pub normal: [f32; 3],
    /// B-rep face number, so the shader can light up the hovered or selected face.
    pub face: u32,
    /// 1 on curved faces (cylinders and the like), 0 on planes.
    pub curved: u32,
}

// SAFETY: `#[repr(C)]` with only f32 and u32 fields, so no padding and any bit
// pattern is a valid value.
unsafe impl bytemuck::Zeroable for Corner {}
unsafe impl bytemuck::Pod for Corner {}

/// An edge shared by two triangles, for the selection outline.
struct SharedEdge {
    ends: [usize; 2],
    triangles: [usize; 2],
}

pub struct DisplayMesh {
    /// Three per triangle, in triangle order.
    pub corners: Vec<Corner>,
    pub surfaces: Vec<Surface>,
    points: Vec<DVec3>,
    triangles: Vec<[usize; 3]>,
    triangle_faces: Vec<FaceId>,
    /// Pairs of point indices where two different B-rep faces meet.
    model_edges: Vec<[usize; 2]>,
    shared_edges: Vec<SharedEdge>,
    face_boundaries: Vec<Vec<[usize; 2]>>,
    low: DVec3,
    high: DVec3,
}

impl DisplayMesh {
    /// Extrema of the exact vertices retained for viewport drawing and picking.
    pub fn bounds(&self) -> Option<(DVec3, DVec3)> {
        (self.low.is_finite() && self.high.is_finite() && self.low.cmple(self.high).all())
            .then_some((self.low, self.high))
    }

    pub fn new(mesh: &Mesh) -> Self {
        let points: Vec<DVec3> = mesh
            .vertices
            .iter()
            .map(|&p| DVec3::from_array(p))
            .collect();
        let flat: Vec<DVec3> = mesh
            .triangles
            .iter()
            .map(|&[a, b, c]| {
                (points[b] - points[a])
                    .cross(points[c] - points[a])
                    .normalize_or_zero()
            })
            .collect();
        let curved = |face: FaceId| mesh.faces[face.0] != Surface::Plane;

        // Curved faces shade smoothly: average the triangle normals at each point,
        // separately per face so a fillet doesn't blur into the flat face beside it.
        let mut smooth: HashMap<(usize, usize), DVec3> = HashMap::new();
        for ((triangle, &face), normal) in
            mesh.triangles.iter().zip(&mesh.triangle_faces).zip(&flat)
        {
            if curved(face) {
                for &point in triangle {
                    *smooth.entry((point, face.0)).or_default() += *normal;
                }
            }
        }

        let mut corners = Vec::with_capacity(mesh.triangles.len() * 3);
        for (index, (triangle, &face)) in
            mesh.triangles.iter().zip(&mesh.triangle_faces).enumerate()
        {
            for &point in triangle {
                let normal = smooth
                    .get(&(point, face.0))
                    .map_or(flat[index], |n| n.normalize_or_zero());
                corners.push(Corner {
                    position: points[point].as_vec3().to_array(),
                    normal: normal.as_vec3().to_array(),
                    face: face.0 as u32,
                    curved: u32::from(curved(face)),
                });
            }
        }

        // Walk every triangle side. A side seen before is shared with that earlier
        // triangle; if the two lie on different B-rep faces it is a model edge.
        let mut last_seen: HashMap<[usize; 2], (usize, bool)> = HashMap::new();
        let mut model_edges = Vec::new();
        let mut shared_edges = Vec::new();
        let mut face_boundaries = vec![Vec::new(); mesh.faces.len()];
        for (index, &[a, b, c]) in mesh.triangles.iter().enumerate() {
            for (x, y) in [(a, b), (b, c), (c, a)] {
                let ends = [x.min(y), x.max(y)];
                if let Some((previous, has_neighbor)) = last_seen.get_mut(&ends) {
                    let other = *previous;
                    *previous = index;
                    *has_neighbor = true;
                    let [first, second] = [mesh.triangle_faces[other], mesh.triangle_faces[index]];
                    if first != second {
                        model_edges.push([x, y]);
                        face_boundaries[first.0].push([x, y]);
                        face_boundaries[second.0].push([x, y]);
                    }
                    shared_edges.push(SharedEdge {
                        ends: [x, y],
                        triangles: [other, index],
                    });
                } else {
                    last_seen.insert(ends, (index, false));
                }
            }
        }

        for (ends, (triangle, has_neighbor)) in last_seen {
            if !has_neighbor {
                face_boundaries[mesh.triangle_faces[triangle].0].push(ends);
            }
        }

        let low = points.iter().copied().fold(DVec3::INFINITY, DVec3::min);
        let high = points.iter().copied().fold(DVec3::NEG_INFINITY, DVec3::max);
        Self {
            corners,
            surfaces: mesh.faces.clone(),
            points,
            triangles: mesh.triangles.clone(),
            triangle_faces: mesh.triangle_faces.clone(),
            model_edges,
            shared_edges,
            face_boundaries,
            low,
            high,
        }
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    /// Test the actual cached mesh at its displayed pose, without tessellating
    /// the document again just because the user drew a selection box.
    pub fn has_projected_vertex(&self, view: View, inside: impl Fn([f32; 3]) -> bool) -> bool {
        self.points.iter().any(|p| inside(view.project(p.to_array())))
    }

    /// The model edges as dark lines for this frame's camera.
    pub fn edge_lines(&self, view: View, out: &mut Vec<Line>) {
        out.extend(self.model_edges.iter().map(|&[a, b]| Line {
            a: view.project(self.points[a].to_array()),
            b: view.project(self.points[b].to_array()),
            color: [0.03, 0.035, 0.045],
            width: 1.2,
            bias: 0.0004,
        }));
    }

    /// The B-rep boundary, excluding triangle edges inside the face.
    pub fn face_outline(&self, view: View, face: FaceId, out: &mut Vec<[[f32; 3]; 2]>) {
        if let Some(edges) = self.face_boundaries.get(face.0) {
            out.extend(
                edges
                    .iter()
                    .map(|ends| ends.map(|i| view.project(self.points[i].to_array()))),
            );
        }
    }

    /// The selection outline: shared edges where one triangle faces the camera and
    /// the other faces away.
    pub fn silhouette(&self, view: View, out: &mut Vec<[[f32; 3]; 2]>) {
        let projected: Vec<[f32; 3]> = self
            .points
            .iter()
            .map(|p| view.project(p.to_array()))
            .collect();
        let facing = |triangle: usize| {
            let [a, b, c] = self.triangles[triangle].map(|i| projected[i]);
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) > 0.
        };
        for edge in &self.shared_edges {
            if facing(edge.triangles[0]) != facing(edge.triangles[1]) {
                out.push(edge.ends.map(|i| projected[i]));
            }
        }
    }

    /// Shaded triangles worked out on the CPU, in the old screen-space vertex
    /// format. Only X-ray (which sorts triangles back to front) and the simulation
    /// colour maps need this; everything else is drawn from `corners` on the GPU.
    pub fn cpu_triangles(
        &self,
        view: View,
        hovered: Option<FaceId>,
        clay: bool,
        brass_before_y: Option<f32>,
    ) -> impl Iterator<Item = (FaceId, [[f32; 6]; 3])> + '_ {
        let palette = [2, 3, 4, 5].map(|i| Vec3::from(crate::theme::colours::active().linear(i)));
        let corners = self.corners.chunks_exact(3).zip(&self.triangles);
        corners
            .zip(&self.triangle_faces)
            .map(move |((corners, triangle), &face)| {
                let vertex = |k: usize| {
                    let corner = &corners[k];
                    let surface = if corner.curved == 1 {
                        Surface::Other
                    } else {
                        Surface::Plane
                    };
                    let mut color = face_colour(
                        surface,
                        view.posed_direction(Vec3::from(corner.normal)),
                        view.rotation(),
                        clay,
                        &palette,
                    );
                    if !clay && brass_before_y.is_some_and(|y| corner.position[1] < y) {
                        color = Vec3::new(0.72, 0.45, 0.16) * (0.65 + 0.25 * corner.normal[2].abs());
                    }
                    if hovered == Some(face) {
                        color = color * 1.12 + Vec3::splat(0.035);
                    }
                    let [x, y, z] = view.project(self.points[triangle[k]].to_array());
                    [x, y, z, color.x, color.y, color.z]
                };
                (face, [vertex(0), vertex(1), vertex(2)])
            })
    }

    /// The nearest face under the mouse and its depth (smaller is nearer), found
    /// by casting the view ray through `clip` at the triangles of the faces
    /// `wanted` accepts.
    pub fn hit(
        &self,
        view: View,
        clip: [f32; 2],
        wanted: impl Fn(FaceId) -> bool,
    ) -> Option<(FaceId, f32)> {
        let (start, direction) = view.ray(clip);
        // In perspective the ray starts at the eye; orthographic rays run both ways.
        let forward_only = view.is_perspective();
        if !ray_meets_box(start, direction, self.low, self.high, forward_only) {
            return None;
        }
        let mut best: Option<(FaceId, f32)> = None;
        for (triangle, &face) in self.triangles.iter().zip(&self.triangle_faces) {
            if !wanted(face) {
                continue;
            }
            let Some(t) = ray_meets_triangle(start, direction, triangle.map(|i| self.points[i]))
            else {
                continue;
            };
            if forward_only && t < 0. {
                continue;
            }
            let depth = view.project((start + direction * t).to_array())[2];
            if (0.0..1.0).contains(&depth) && best.is_none_or(|(_, nearest)| depth < nearest) {
                best = Some((face, depth));
            }
        }
        best
    }
}

/// Steepest downward-facing triangle angle from vertical, in degrees. A
/// horizontal underside is 90°; a vertical wall is 0°. Upward faces and
/// degenerate triangles do not need support and are ignored.
pub(crate) fn steepest_overhang_angle(points: &[[f64; 3]], triangles: &[[usize; 3]]) -> Option<f64> {
    triangles.iter().filter_map(|&[a, b, c]| {
        let point = |i: usize| Some(glam::DVec3::from_array(*points.get(i)?));
        let (a, b, c) = (point(a)?, point(b)?, point(c)?);
        let normal = (b - a).cross(c - a);
        let length = normal.length();
        if !length.is_finite() || length <= f64::EPSILON || normal.z > 0. {
            return None;
        }
        Some((-normal.z).atan2(normal.x.hypot(normal.y)).to_degrees())
    }).reduce(f64::max)
}

/// Möller–Trumbore: how far along the ray it meets the triangle, edges included.
fn ray_meets_triangle(start: DVec3, direction: DVec3, [a, b, c]: [DVec3; 3]) -> Option<f64> {
    const EDGE: f64 = 1e-9;
    let (ab, ac) = (b - a, c - a);
    let p = direction.cross(ac);
    let det = ab.dot(p);
    if det.abs() < 1e-15 {
        return None; // the ray runs along the triangle's plane
    }
    let from_a = start - a;
    let u = from_a.dot(p) / det;
    if !(-EDGE..=1. + EDGE).contains(&u) {
        return None;
    }
    let q = from_a.cross(ab);
    let v = direction.dot(q) / det;
    if v < -EDGE || u + v > 1. + EDGE {
        return None;
    }
    Some(ac.dot(q) / det)
}

/// Quick test against the shape's bounding box, so most bodies are skipped
/// without looking at a single triangle.
fn ray_meets_box(
    start: DVec3,
    direction: DVec3,
    low: DVec3,
    high: DVec3,
    forward_only: bool,
) -> bool {
    let pad = DVec3::splat(1e-6 * (high - low).max_element().max(1.));
    let (low, high) = (low - pad, high + pad);
    let (mut near, mut far) = (f64::NEG_INFINITY, f64::INFINITY);
    for axis in 0..3 {
        if direction[axis].abs() < 1e-15 {
            if start[axis] < low[axis] || start[axis] > high[axis] {
                return false;
            }
            continue;
        }
        let a = (low[axis] - start[axis]) / direction[axis];
        let b = (high[axis] - start[axis]) / direction[axis];
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    near <= far && (!forward_only || far >= 0.)
}

/// Display meshes by kernel mesh. The kernel hands out the same `Rc<Mesh>` for
/// the same shape, so its pointer is the key; the `Rc` is kept with the entry so
/// the pointer can't be reused by another mesh while the entry lives.
#[derive(Default)]
pub struct DisplayMeshes {
    by_mesh: HashMap<*const Mesh, Kept>,
    frame: u64,
}

struct Kept {
    _mesh: Rc<Mesh>,
    display: Rc<DisplayMesh>,
    used: u64,
}

impl DisplayMeshes {
    pub fn get(&mut self, mesh: Rc<Mesh>) -> Rc<DisplayMesh> {
        let frame = self.frame;
        let kept = self
            .by_mesh
            .entry(Rc::as_ptr(&mesh))
            .or_insert_with(|| Kept {
                display: Rc::new(DisplayMesh::new(&mesh)),
                _mesh: mesh,
                used: frame,
            });
        kept.used = frame;
        kept.display.clone()
    }

    /// Call once per drawn frame: shapes not shown this frame or the last are let go.
    pub fn end_frame(&mut self) {
        let frame = self.frame;
        self.by_mesh.retain(|_, kept| frame - kept.used <= 1);
        self.frame += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera;
    use cad_model::{Body, BoxKernel, Tessellator};

    #[test]
    fn a_box_has_twelve_edges_and_rays_find_the_front_face() {
        let body = Body::new([0.; 3], [2., 3., 4.]).unwrap();
        let mesh = DisplayMesh::new(&BoxKernel.tessellate(&body));
        let view = View::new(std::slice::from_ref(&body), &Camera::default(), 1.);
        let mut edges = Vec::new();
        mesh.edge_lines(view, &mut edges);
        assert_eq!(edges.len(), 12);
        // Through the box's middle: a hit, and the nearer of the two faces it crosses.
        let centre = view.project([1., 1.5, 2.]);
        let (face, depth) = mesh.hit(view, [centre[0], centre[1]], |_| true).unwrap();
        assert!(depth < centre[2]);
        assert!(face.0 < mesh.surfaces.len());
        // Far off to the side: nothing.
        assert!(mesh.hit(view, [0.99, 0.99], |_| true).is_none());
        // Leaving out the face that was hit finds the one behind it instead.
        let (behind, far) = mesh
            .hit(view, [centre[0], centre[1]], |f| f != face)
            .unwrap();
        assert!(behind != face && far > centre[2]);
    }

    #[test]
    fn a_posed_body_is_drawn_and_picked_where_it_moved_to() {
        let body = Body::new([0.; 3], [2.; 3]).unwrap();
        let mesh = DisplayMesh::new(&BoxKernel.tessellate(&body));
        let view = View::new(std::slice::from_ref(&body), &Camera::default(), 1.);
        // Moved 3 mm along X: the old spot is empty, the new one is hit.
        let moved = view.posed(glam::DMat3::IDENTITY, DVec3::new(3., 0., 0.));
        let old = view.project([1., 1., 1.]);
        let new = view.project([4., 1., 1.]);
        assert!(mesh.hit(moved, [old[0], old[1]], |_| true).is_none());
        assert!(mesh.hit(moved, [new[0], new[1]], |_| true).is_some());
        assert_eq!(moved.project([1., 1., 1.]), new);
    }

    #[test]
    fn meshes_are_kept_while_shown_and_dropped_after() {
        let body = Body::new([0.; 3], [1.; 3]).unwrap();
        let shared = Rc::new(BoxKernel.tessellate(&body));
        let mut meshes = DisplayMeshes::default();
        let first = meshes.get(shared.clone());
        meshes.end_frame();
        assert!(Rc::ptr_eq(&first, &meshes.get(shared.clone())));
        meshes.end_frame();
        meshes.end_frame();
        meshes.end_frame();
        assert!(meshes.by_mesh.is_empty());
    }
}
