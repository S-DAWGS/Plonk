use cad_model::{Body, BodyId, FaceId, Surface, Tessellator};
use glam::{DVec3, Quat, Vec3};
use std::collections::HashMap;

pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: -0.65,
            pitch: 0.52,
            zoom: 1.0,
        }
    }
}

#[derive(Default)]
pub struct Projection {
    pub vertices: Vec<[f32; 6]>,
    pub outline: Vec<[[f32; 3]; 2]>,
    owners: Vec<(BodyId, FaceId)>,
    faces: HashMap<BodyId, Vec<Surface>>,
}

impl Projection {
    pub fn surface(&self, (body, face): (BodyId, FaceId)) -> Surface {
        self.faces[&body][face.0]
    }
}

/// The same orthographic transform drives drawing, XY snapping and face dragging.
#[derive(Clone, Copy)]
pub struct View {
    centre: DVec3,
    radius: f64,
    rotation: Quat,
    horizontal: f32,
    vertical: f32,
}

impl View {
    pub fn new(bodies: &[Body], camera: &Camera, aspect: f32) -> Self {
        let (mut low, mut high) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
        for body in bodies {
            let origin = DVec3::from_array(body.origin());
            low = low.min(origin);
            high = high.max(origin + DVec3::from_array(body.size()));
        }
        let (centre, radius) = if bodies.is_empty() {
            (DVec3::ZERO, 16.)
        } else {
            let centre = low * 0.5 + high * 0.5;
            (centre, (high - centre).max(centre - low).max_element())
        };
        let rotation = Quat::from_rotation_x(camera.pitch - std::f32::consts::FRAC_PI_2)
            * Quat::from_rotation_z(camera.yaw);
        Self {
            centre,
            radius,
            rotation,
            horizontal: 0.53 * camera.zoom / aspect.max(1.),
            vertical: 0.53 * camera.zoom * aspect.min(1.),
        }
    }

    pub fn project(self, point: [f64; 3]) -> [f32; 3] {
        let q = self.rotation * ((DVec3::from_array(point) - self.centre) / self.radius).as_vec3();
        [q.x * self.horizontal, q.y * self.vertical, 0.5 - q.z * 0.25]
    }

    pub fn on_xy(self, clip: [f32; 2]) -> Option<[f64; 2]> {
        let inverse = self.rotation.conjugate();
        let ray = (inverse * Vec3::Z).as_dvec3();
        if ray.z.abs() < 0.02 {
            return None;
        }
        let start = self.centre
            + (inverse * Vec3::new(clip[0] / self.horizontal, clip[1] / self.vertical, 0.))
                .as_dvec3()
                * self.radius;
        let point = start - ray * (start.z / ray.z);
        Some([point.x.round(), point.y.round()])
    }

    /// Where the view ray through `clip` meets the plane through `origin` with `normal`.
    pub fn on_plane(self, clip: [f32; 2], origin: [f64; 3], normal: [f64; 3]) -> Option<[f64; 3]> {
        let inverse = self.rotation.conjugate();
        let ray = (inverse * Vec3::Z).as_dvec3();
        let normal = DVec3::from_array(normal);
        let facing = ray.dot(normal);
        if facing.abs() < 1e-6 {
            return None;
        }
        let start = self.centre
            + (inverse * Vec3::new(clip[0] / self.horizontal, clip[1] / self.vertical, 0.))
                .as_dvec3()
                * self.radius;
        let t = (DVec3::from_array(origin) - start).dot(normal) / facing;
        Some((start + ray * t).to_array())
    }

    pub fn pull_distance(self, delta_y: f32) -> f64 {
        let up = (self.rotation * Vec3::Z).y.abs().max(0.15);
        (f64::from(delta_y / (self.vertical * up)) * self.radius).round()
    }
}

#[cfg(test)]
pub fn vertices<'a>(
    bodies: impl IntoIterator<Item = (BodyId, &'a Body)>,
    kernel: &impl Tessellator,
    camera: &Camera,
    aspect: f32,
    selected: Option<BodyId>,
) -> Projection {
    let items: Vec<_> = bodies.into_iter().collect();
    let shapes: Vec<_> = items.iter().map(|(_, b)| (*b).clone()).collect();
    project_bodies(items, kernel, View::new(&shapes, camera, aspect), selected)
}

pub fn project_bodies<'a>(
    bodies: impl IntoIterator<Item = (BodyId, &'a Body)>,
    kernel: &impl Tessellator,
    view: View,
    selected: Option<BodyId>,
) -> Projection {
    let light = Vec3::new(-0.4, -0.5, 0.8).normalize();
    let mut projection = Projection::default();
    for (id, body) in bodies {
        let mesh = kernel.tessellate(body);
        // Across a silhouette the two incident triangles have opposite projected winding.
        let mut edges = HashMap::new();
        for (tri, &face) in mesh.triangles.iter().zip(&mesh.triangle_faces) {
            if selected == Some(id) {
                let [a, b, c] = tri.map(|i| view.project(mesh.vertices[i]));
                let facing = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) > 0.;
                for (x, y) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                    let edge = (x.min(y), x.max(y));
                    if let Some(other) = edges.insert(edge, facing) {
                        if other != facing {
                            projection.outline.push([
                                view.project(mesh.vertices[x]),
                                view.project(mesh.vertices[y]),
                            ]);
                        }
                    }
                }
            }
            projection.owners.push((id, face));
            let [a, b, c] = tri.map(|i| DVec3::from_array(mesh.vertices[i]));
            let normal = (b - a).cross(c - a).normalize_or_zero();
            let color = face_colour(mesh.faces[face.0], normal.as_vec3(), light);
            for p in [a, b, c] {
                let [x, y, z] = view.project(p.to_array());
                projection
                    .vertices
                    .push([x, y, z, color.x, color.y, color.z]);
            }
        }
        projection.faces.insert(id, mesh.faces);
    }
    projection
}

fn face_colour(surface: Surface, normal: Vec3, light: Vec3) -> Vec3 {
    let n = normal.abs();
    let (base, sign) = match surface {
        Surface::Plane if n.z >= n.x && n.z >= n.y => (Vec3::new(0.27, 0.46, 0.68), normal.z),
        Surface::Plane if n.y >= n.x => (Vec3::new(0.18, 0.51, 0.48), normal.y),
        Surface::Plane => (Vec3::new(0.64, 0.49, 0.32), normal.x),
        _ => (Vec3::new(0.72, 0.34, 0.22), 0.),
    };
    base * (0.70 + 0.24 * normal.dot(light).max(0.) + 0.10 * sign.max(0.))
}

pub fn pick(projected: &Projection, position: [f32; 2]) -> Option<(BodyId, FaceId)> {
    pick_with_depth(projected, position).map(|(hit, _)| hit)
}

/// The nearest visible face under `position`, with its depth (smaller is nearer).
pub fn pick_with_depth(
    projected: &Projection,
    position: [f32; 2],
) -> Option<((BodyId, FaceId), f32)> {
    use glam::Vec2;
    let point = Vec2::from_array(position);
    let mut closest = 1.0;
    let mut hit = None;
    for (&owner, triangle) in projected
        .owners
        .iter()
        .zip(projected.vertices.chunks_exact(3))
    {
        let xy = |vertex: usize| Vec2::new(triangle[vertex][0], triangle[vertex][1]);
        let ab = xy(1) - xy(0);
        let ac = xy(2) - xy(0);
        let area = ab.perp_dot(ac);
        if area == 0.0 {
            continue;
        }
        let ap = point - xy(0);
        let b = ap.perp_dot(ac) / area;
        let c = ab.perp_dot(ap) / area;
        let a = 1.0 - b - c;
        if a >= 0.0 && b >= 0.0 && c >= 0.0 {
            let depth = a * triangle[0][2] + b * triangle[1][2] + c * triangle[2][2];
            if depth >= 0.0 && depth < closest {
                closest = depth;
                hit = Some((owner, depth));
            }
        }
    }
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::{BoxKernel, Document};
    #[test]
    fn selection_adds_only_the_silhouette() {
        let doc = Document::from_bodies(vec![Body::new([0.; 3], [1.; 3]).unwrap()]);
        let draw = |id| {
            vertices(
                doc.ids().zip(doc.bodies()),
                &BoxKernel,
                &Camera::default(),
                1.,
                id,
            )
        };
        let normal = draw(None);
        let selected = draw(doc.id_at(0));
        assert_eq!(selected.vertices, normal.vertices);
        assert!(normal.outline.is_empty());
        assert_eq!(selected.outline.len(), 6);
    }

    #[test]
    fn drilled_fixture_has_open_center_and_variable_mesh_ownership() {
        let doc = cad_io::decode(include_str!("../../../examples/drilled-block.cadscene")).unwrap();
        let camera = Camera {
            yaw: 0.,
            pitch: std::f32::consts::FRAC_PI_2,
            zoom: 1.,
        };
        let projection = vertices(doc.ids().zip(doc.bodies()), &BoxKernel, &camera, 1., None);
        assert_eq!(pick(&projection, [0., 0.]), None);
        assert_eq!(
            pick(&projection, [0.4, 0.]),
            Some((doc.id_at(0).unwrap(), FaceId(1)))
        );
        let mut bodies = doc.bodies().to_vec();
        bodies.push(Body::new([8., 3., -2.], [4., 4., 1.]).unwrap());
        let doc = Document::from_bodies(bodies);
        assert_eq!(
            pick(
                &vertices(doc.ids().zip(doc.bodies()), &BoxKernel, &camera, 1., None),
                [0., 0.]
            ),
            Some((doc.id_at(1).unwrap(), FaceId(1)))
        );
    }

    /// Top-down view of an OCCT-backed drilled block. Clicking through the bore misses,
    /// clicking solid material hits, and neither redraws nor picks rerun the Boolean.
    #[test]
    fn occt_drilled_blocks_pick_through_the_bore() {
        let top = Camera {
            yaw: 0.,
            pitch: std::f32::consts::FRAC_PI_2,
            zoom: 1.,
        };
        let scenes = [
            include_str!("../../../examples/drilled-block.cadscene"),
            include_str!("../../../examples/drilled-offset.cadscene"),
        ];
        for scene in scenes {
            let doc = cad_io::decode(scene).unwrap();
            let body = &doc.bodies()[0];
            let ([cx, cy, _], radius, _) = body.cutter().unwrap().parameters();
            // The fixtures span X 0..20 and Y 0..10, so the view centre is (10, 5) and
            // the normalising radius is 10 mm. Map millimetres to clip space.
            let clip = |x: f64, y: f64| {
                [
                    ((x - 10.) / 10. * 0.53) as f32,
                    ((y - 5.) / 10. * 0.53) as f32,
                ]
            };
            let kernel = cad_occt::OcctKernel::default();
            for _ in 0..3 {
                let projection = vertices(doc.ids().zip(doc.bodies()), &kernel, &top, 1., None);
                assert_eq!(
                    pick(&projection, clip(cx, cy)),
                    None,
                    "bore centre ({cx}, {cy})"
                );
                assert_eq!(
                    pick(&projection, clip(cx + 0.9 * radius, cy)),
                    None,
                    "inside the bore"
                );
                assert_eq!(
                    pick(&projection, clip(cx + 1.2 * radius, cy)).map(|hit| hit.0),
                    doc.id_at(0),
                    "wall beside the bore"
                );
                assert_eq!(
                    pick(&projection, clip(2., 2.)).map(|hit| hit.0),
                    doc.id_at(0),
                    "corner material"
                );
            }
            assert_eq!(kernel.booleans(), 1);
        }
    }

    #[test]
    fn angled_pick_reports_occt_faces_and_history_reuses_the_boolean() {
        let mut doc =
            cad_io::decode(include_str!("../../../examples/drilled-block.cadscene")).unwrap();
        let kernel = cad_occt::OcctKernel::default();
        let id = doc.id_at(0).unwrap();
        let mut inspector = crate::inspector::Inspector::default();
        let mut camera = Camera::default();
        let project = |doc: &Document, camera: &Camera| {
            vertices(doc.ids().zip(doc.bodies()), &kernel, camera, 1., Some(id))
        };
        project(&doc, &camera);
        assert_eq!(kernel.booleans(), 1);
        // Orbit to 45 degrees. A ray through the centre of the top opening
        // crosses the inner wall 2 mm below the top. At x=15 it hits the top.
        camera.yaw = 0.;
        camera.pitch = std::f32::consts::FRAC_PI_4;
        let displayed = project(&doc, &camera);
        let top_y = 0.53 * 4.0 / 10.0 * camera.pitch.cos();
        let wall = pick(&displayed, [0., top_y]).unwrap();
        let top = pick(&displayed, [0.265, top_y]).unwrap();
        assert_eq!((wall.0, top.0), (id, id));
        assert_ne!(wall.1, top.1);
        let evaluated = kernel.evaluate(&doc.bodies()[0]);
        let mesh = &evaluated.as_ref().as_ref().unwrap().mesh.mesh;
        assert_eq!(mesh.triangles.len(), mesh.triangle_faces.len());
        // Every triangle of the selected plane is on the upper cap.
        for (triangle, &face) in mesh.triangles.iter().zip(&mesh.triangle_faces) {
            if face == top.1 {
                assert!(triangle.iter().all(|&i| mesh.vertices[i][2] == 8.));
            }
        }
        for (hit, expected) in [(wall, "cylinder, radius 2 mm"), (top, "plane")] {
            inspector.select(&doc, Some((hit, displayed.surface(hit))));
            let label = inspector.face_label().unwrap();
            assert!(label.ends_with(expected), "{label}");
            println!("picked {label}");
        }
        assert_eq!(kernel.booleans(), 1);
        doc.resize(id, [20., 10., 12.]).unwrap();
        project(&doc, &camera);
        assert_eq!(kernel.booleans(), 2);
        let evaluated = kernel.evaluate(&doc.bodies()[0]);
        let solid = evaluated.as_ref().as_ref().unwrap();
        let facts = &solid.facts;
        let expected = (200. - 4. * std::f64::consts::PI) * 12.;
        let error = (facts.volume - expected).abs();
        println!(
            "resized OCCT volume {:.12} mm³, absolute error {error:e}",
            facts.volume
        );
        assert!(facts.valid && solid.mesh.manifold);
        assert_eq!(
            (
                facts.solids,
                facts.closed_shells,
                facts.faces,
                facts.cylindrical_faces
            ),
            (1, 1, 7, 1)
        );
        let hole = facts.cylinders[0];
        assert_eq!((hole.x, hole.y, hole.radius), (10., 5., 2.));
        assert!(error <= 1e-6);
        assert!(doc.undo());
        project(&doc, &camera);
        assert_eq!(kernel.booleans(), 2);
        assert!(doc.redo());
        project(&doc, &camera);
        assert_eq!(kernel.booleans(), 2);
        inspector.delete(&mut doc);
        assert!(doc.index_of(id).is_none());
        assert!(inspector.selected().is_none());
        assert!(doc.undo());
        project(&doc, &camera);
        assert_eq!(kernel.booleans(), 2);
    }

    #[test]
    fn overlapping_boxes_pick_nearest_surface_and_blank_clears() {
        let camera = Camera {
            yaw: 0.0,
            pitch: std::f32::consts::FRAC_PI_2,
            zoom: 1.0,
        };
        let front = Body::new([0., 0., 3.], [2.; 3]).unwrap();
        let back = Body::new([0.; 3], [2.; 3]).unwrap();
        for (bodies, expected) in [([back.clone(), front.clone()], 1), ([front, back], 0)] {
            let doc = Document::from_bodies(bodies.to_vec());
            let projected = vertices(doc.ids().zip(doc.bodies()), &BoxKernel, &camera, 1.0, None);
            assert_eq!(
                pick(&projected, [0.1, 0.2]).map(|hit| hit.0),
                doc.id_at(expected)
            );
            assert_eq!(pick(&projected, [0.9, 0.9]), None);
        }
    }
    #[test]
    fn fits_all_demo_triangles_in_landscape_and_portrait() {
        let doc = cad_io::decode(cad_io::DEMO).unwrap();
        for aspect in [0.5, 2.0] {
            let v = vertices(
                doc.ids().zip(doc.bodies()),
                &BoxKernel,
                &Camera::default(),
                aspect,
                None,
            )
            .vertices;
            assert_eq!(v.len(), 72);
            assert!(v
                .iter()
                .all(|p| p[0].abs() < 1. && p[1].abs() < 1. && (0.0..1.0).contains(&p[2])));
        }
    }
}
