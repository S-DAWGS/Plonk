use cad_model::{Body, BodyId, FaceId, Surface, Tessellator};
use cad_model::{PlaneAxis, Workplane};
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

/// A depth-tested line drawn as a ribbon `width` logical pixels wide. `bias` pulls it
/// slightly towards the viewer so edges win over the faces they bound.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub color: [f32; 3],
    pub width: f32,
    pub bias: f32,
}

/// Viewport background.
pub const BACKGROUND: [f32; 3] = [0.035, 0.041, 0.054];

#[derive(Default)]
pub struct Projection {
    pub vertices: Vec<[f32; 6]>,
    pub outline: Vec<[[f32; 3]; 2]>,
    pub background_grid: Vec<Line>,
    /// B-rep edges, face grids and other scene markings.
    pub lines: Vec<Line>,
    /// Bodies on locked layers: drawn, but picks that land on them return nothing.
    pub locked: std::collections::HashSet<BodyId>,
    owners: Vec<(BodyId, FaceId)>,
    faces: HashMap<BodyId, Vec<Surface>>,
}

impl Projection {
    pub fn tint_body(
        &mut self,
        id: BodyId,
        view: View,
        cell_mm: f64,
        color: impl Fn([f64; 3]) -> Option<[f32; 3]>,
    ) {
        let owners = std::mem::take(&mut self.owners);
        let vertices = std::mem::take(&mut self.vertices);
        let mut pending = Vec::new();
        for (owner, triangle) in owners.into_iter().zip(vertices.chunks_exact(3)) {
            let triangle = [triangle[0], triangle[1], triangle[2]];
            if owner.0 != id {
                self.owners.push(owner);
                self.vertices.extend(triangle);
                continue;
            }
            let world = triangle.map(|[x, y, z, ..]| DVec3::from_array(view.unproject([x, y], z)));
            let edge = (world[1] - world[0])
                .length()
                .max((world[2] - world[0]).length())
                .max((world[2] - world[1]).length());
            let levels = (edge / (cell_mm * 1.5)).log2().ceil().clamp(0., 5.) as usize;
            pending.push((triangle, levels));
            while let Some(([a, b, c], depth)) = pending.pop() {
                if depth == 0 {
                    let point = |[x, y, z, ..]: [f32; 6]| view.unproject([x, y], z);
                    self.owners.push(owner);
                    self.vertices.extend([a, b, c].map(|mut vertex| {
                        if let Some(rgb) = color(point(vertex)) {
                            vertex[3..].copy_from_slice(&rgb);
                        }
                        vertex
                    }));
                } else {
                    let midpoint =
                        |p: [f32; 6], q: [f32; 6]| std::array::from_fn(|i| (p[i] + q[i]) * 0.5);
                    let (ab, bc, ca) = (midpoint(a, b), midpoint(b, c), midpoint(c, a));
                    pending.extend(
                        [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]
                            .map(|tri| (tri, depth - 1)),
                    );
                }
            }
        }
    }

    pub fn highlight_face(&mut self, selection: (BodyId, FaceId)) {
        for (&owner, triangle) in self.owners.iter().zip(self.vertices.chunks_exact_mut(3)) {
            if owner == selection {
                for vertex in triangle {
                    vertex[3] = 0.65 * vertex[3] + 0.35;
                    vertex[4] = 0.65 * vertex[4] + 0.25;
                    vertex[5] = 0.65 * vertex[5] + 0.07;
                }
            }
        }
    }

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
            let (l, h) = body.bounds();
            low = low.min(DVec3::from_array(l));
            high = high.max(DVec3::from_array(h));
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

    pub fn including_workplane(mut self, plane: Option<&Workplane>) -> Self {
        if let Some(plane) = plane {
            let axis = plane.axis().perpendicular_axis();
            let distance = plane.offset() - self.centre[axis];
            if distance.abs() > 0.75 * self.radius {
                let shift = 0.5 * distance;
                self.centre[axis] += shift;
                self.radius += shift.abs();
            }
        }
        self
    }

    /// Move an orthographic view's centre by a world-space vector.
    pub fn following(mut self, displacement: DVec3) -> Self {
        self.centre += displacement;
        self
    }

    pub fn including_bounds(mut self, low: [f64; 3], high: [f64; 3]) -> Self {
        let low = DVec3::from_array(low).min(self.centre - self.radius);
        let high = DVec3::from_array(high).max(self.centre + self.radius);
        self.centre = 0.5 * (low + high);
        self.radius = 0.5 * (high - low).max_element();
        self
    }

    pub fn unproject(self, clip: [f32; 2], depth: f32) -> [f64; 3] {
        let point = Vec3::new(
            clip[0] / self.horizontal,
            clip[1] / self.vertical,
            (0.5 - depth) * 4.,
        );
        (self.centre + (self.rotation.conjugate() * point).as_dvec3() * self.radius).to_array()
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
        // Unsnapped: the modelling tools apply the snap setting.
        Some([point.x, point.y])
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
        f64::from(delta_y / (self.vertical * up)) * self.radius
    }

    /// Screen direction (x right, y up) and depth of a unit world axis, for the gizmo.
    pub fn axis(self, axis: usize) -> [f32; 3] {
        let mut unit = Vec3::ZERO;
        unit[axis] = 1.;
        let q = self.rotation * unit;
        [q.x, q.y, q.z]
    }

    /// Draw the entire visible workplane. Bounds are in the scene's clip space
    /// and can include the area behind the translucent panels.
    pub fn grid_on(self, bounds: [[f32; 2]; 2], orientation: PlaneAxis, offset: f64) -> Vec<Line> {
        let axes = orientation.planar_axes();
        let axis = orientation.perpendicular_axis();
        let mut origin = [0.; 3];
        let mut normal = [0.; 3];
        origin[axis] = offset;
        normal[axis] = 1.;
        let [[left, bottom], [right, top]] = bounds;
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        for corner in [[left, bottom], [left, top], [right, bottom], [right, top]] {
            let Some(point) = self.on_plane(corner, origin, normal) else {
                return Vec::new();
            };
            for (i, world_axis) in axes.into_iter().enumerate() {
                low[i] = low[i].min(point[world_axis]);
                high[i] = high[i].max(point[world_axis]);
            }
        }
        let span = [0, 1].map(|i| high[i] - low[i]);
        // Keep regular spacing even at shallow angles, with a bounded line count.
        let minor = nice_step((span[0].max(span[1]) / 48.).max(span[0].min(span[1]) / 30.));
        let major = if nice_mantissa(minor) == 5. { 2 } else { 5 };
        let mut lines = Vec::new();
        for i in 0..2 {
            let other = 1 - i;
            let first = (low[i] / minor).floor() as i64;
            let last = (high[i] / minor).ceil() as i64;
            for k in first..=last {
                let (color, width) = if k == 0 {
                    (
                        [[0.47, 0.15, 0.17], [0.15, 0.36, 0.23], [0.17, 0.29, 0.52]][axes[other]],
                        1.5,
                    )
                } else if k % major == 0 {
                    ([0.105, 0.126, 0.16], 1.1)
                } else {
                    ([0.066, 0.081, 0.107], 0.85)
                };
                let [a, b] = [low[other] - minor, high[other] + minor].map(|along| {
                    let mut point = origin;
                    point[axes[i]] = k as f64 * minor;
                    point[axes[other]] = along;
                    Vec3::from_array(self.project(point))
                });
                // Preserve depth where it intersects geometry, while continuing the
                // background at either end. Split at the depth clamps before drawing.
                let delta = b.z - a.z;
                let depths = [0.001, 0.998];
                let mut cuts = [0., 1., 1., 1.];
                if delta.abs() > f32::EPSILON {
                    for (index, depth) in depths.into_iter().enumerate() {
                        cuts[index + 1] = ((depth - a.z) / delta).clamp(0., 1.);
                    }
                    cuts.sort_by(f32::total_cmp);
                }
                for pair in cuts.windows(2).filter(|pair| pair[0] < pair[1]) {
                    let point = |t| {
                        let mut p = a.lerp(b, t);
                        p.z = p.z.clamp(depths[0], depths[1]);
                        p.to_array()
                    };
                    lines.push(Line {
                        a: point(pair[0]),
                        b: point(pair[1]),
                        color,
                        width,
                        bias: 0.,
                    });
                }
            }
        }
        lines
    }
}

/// Sketch curves as bright lines, pulled slightly forward so they show on the face
/// they were drawn on.
pub fn curve_lines(curves: &[cad_model::Curve], view: View) -> Vec<Line> {
    let mut lines = Vec::new();
    for curve in curves {
        for pair in curve.samples().windows(2) {
            lines.push(Line {
                a: view.project(pair[0]),
                b: view.project(pair[1]),
                color: [0.47, 0.86, 0.96],
                width: 1.8,
                bias: 0.0015,
            });
        }
    }
    lines
}

/// Smallest of 1, 2 or 5 times a power of ten that is at least `raw`.
fn nice_step(raw: f64) -> f64 {
    let power = 10f64.powf(raw.max(1e-6).log10().floor());
    [1., 2., 5., 10.]
        .into_iter()
        .map(|m| m * power)
        .find(|&step| step >= raw)
        .unwrap()
}

fn nice_mantissa(step: f64) -> f64 {
    (step / 10f64.powf(step.log10().floor())).round()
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

#[cfg(test)]
pub fn project_bodies<'a>(
    bodies: impl IntoIterator<Item = (BodyId, &'a Body)>,
    kernel: &impl Tessellator,
    view: View,
    selected: Option<BodyId>,
) -> Projection {
    project_scene(bodies, kernel, |_| view, selected, None)
}

/// Shaded triangles, B-rep edge lines and the selection silhouette for every body.
/// `hovered` brightens one face.
pub fn project_scene<'a>(
    bodies: impl IntoIterator<Item = (BodyId, &'a Body)>,
    kernel: &impl Tessellator,
    body_view: impl Fn(BodyId) -> View,
    selected: Option<BodyId>,
    hovered: Option<(BodyId, FaceId)>,
) -> Projection {
    let mut projection = Projection::default();
    for (id, body) in bodies {
        let view = body_view(id);
        let mesh = kernel.tessellate(body);
        let normals: Vec<DVec3> = mesh
            .triangles
            .iter()
            .map(|tri| {
                let [a, b, c] = tri.map(|i| DVec3::from_array(mesh.vertices[i]));
                (b - a).cross(c - a).normalize_or_zero()
            })
            .collect();
        // Curved faces shade smoothly: average the triangle normals at each vertex.
        let mut smooth: HashMap<(usize, usize), DVec3> = HashMap::new();
        for ((tri, &face), n) in mesh
            .triangles
            .iter()
            .zip(&mesh.triangle_faces)
            .zip(&normals)
        {
            if mesh.faces[face.0] != Surface::Plane {
                for &v in tri {
                    *smooth.entry((v, face.0)).or_default() += *n;
                }
            }
        }
        // Mesh edges between triangles of different B-rep faces are the model's edges.
        let mut owners: HashMap<(usize, usize), (usize, bool)> = HashMap::new();
        let mut silhouette = HashMap::new();
        for (index, (tri, &face)) in mesh.triangles.iter().zip(&mesh.triangle_faces).enumerate() {
            let projected = tri.map(|i| view.project(mesh.vertices[i]));
            let [a, b, c] = projected;
            let facing = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) > 0.;
            for (x, y) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                let edge = (x.min(y), x.max(y));
                match owners.insert(edge, (face.0, facing)) {
                    Some((other, _)) if other != face.0 => projection.lines.push(Line {
                        a: view.project(mesh.vertices[x]),
                        b: view.project(mesh.vertices[y]),
                        color: [0.03, 0.035, 0.045],
                        width: 1.2,
                        bias: 0.0004,
                    }),
                    _ => {}
                }
                if selected == Some(id) {
                    if let Some(other) = silhouette.insert(edge, facing) {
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
            let lit = hovered == Some((id, face));
            for (k, &v) in tri.iter().enumerate() {
                let normal = smooth
                    .get(&(v, face.0))
                    .map_or(normals[index], |n| n.normalize_or_zero());
                let mut color = face_colour(mesh.faces[face.0], normal.as_vec3(), view.rotation);
                if lit {
                    color = color * 1.12 + Vec3::splat(0.035);
                }
                let [x, y, z] = projected[k];
                projection
                    .vertices
                    .push([x, y, z, color.x, color.y, color.z]);
            }
        }
        projection.faces.insert(id, mesh.faces);
    }
    projection
}

/// Direction palette (Z blue, Y teal, X sand, curved terracotta) under a key light and
/// a fill light fixed to the camera, so every visible face stays readable.
fn face_colour(surface: Surface, normal: Vec3, rotation: Quat) -> Vec3 {
    let n = normal.abs();
    let (base, sign) = match surface {
        Surface::Plane if n.z >= n.x && n.z >= n.y => (Vec3::new(0.27, 0.46, 0.68), normal.z),
        Surface::Plane if n.y >= n.x => (Vec3::new(0.18, 0.51, 0.48), normal.y),
        Surface::Plane => (Vec3::new(0.64, 0.49, 0.32), normal.x),
        _ => (Vec3::new(0.72, 0.34, 0.22), 0.),
    };
    let seen = rotation * normal;
    let key = Vec3::new(-0.35, 0.55, 0.76).normalize();
    let fill = Vec3::new(0.6, -0.25, 0.5).normalize();
    let light = 0.50 + 0.42 * seen.dot(key).max(0.) + 0.14 * seen.dot(fill).max(0.);
    base * (light + 0.06 * sign.max(0.))
}

pub fn pick(projected: &Projection, position: [f32; 2]) -> Option<(BodyId, FaceId)> {
    pick_with_depth(projected, position).map(|(hit, _)| hit)
}

/// The nearest visible face under `position`, with its depth (smaller is nearer).
pub fn pick_with_depth(
    projected: &Projection,
    position: [f32; 2],
) -> Option<((BodyId, FaceId), f32)> {
    // A locked body still hides what is behind it.
    frontmost_face(projected, position).filter(|((body, _), _)| !projected.locked.contains(body))
}

pub fn frontmost_face(
    projected: &Projection,
    position: [f32; 2],
) -> Option<((BodyId, FaceId), f32)> {
    nearest_face(projected, position, |_| true)
}

pub fn nearest_face(
    projected: &Projection,
    position: [f32; 2],
    include: impl Fn((BodyId, FaceId)) -> bool,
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
        if !include(owner) {
            continue;
        }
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
        if a >= -1e-6 && b >= -1e-6 && c >= -1e-6 {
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
    fn edges_are_face_boundaries_not_diagonals() {
        let doc = Document::from_bodies(vec![Body::new([0.; 3], [2., 3., 4.]).unwrap()]);
        let projection = vertices(
            doc.ids().zip(doc.bodies()),
            &BoxKernel,
            &Camera::default(),
            1.,
            None,
        );
        // A box has 12 edges; its 6 face diagonals are not edges.
        assert_eq!(projection.lines.len(), 12);
    }

    #[test]
    fn grid_covers_the_canvas_without_fading() {
        let camera = Camera {
            yaw: 0.,
            pitch: std::f32::consts::FRAC_PI_2,
            zoom: 1.,
        };
        let bounds = [[-1.6, -1.2], [1.4, 1.3]];
        let view = View::new(&[], &camera, 1.5);
        let lines = view.grid_on(bounds, PlaneAxis::XY, 0.);
        assert!(lines.len() > 30 && lines.len() < 120);
        assert!(lines.iter().all(|line| {
            let axis = usize::from(line.a[0] == line.b[0]);
            line.a[axis] < bounds[0][axis]
                && line.b[axis] > bounds[1][axis]
                && [line.a[2], line.b[2]]
                    .into_iter()
                    .all(|z| (0.0..1.0).contains(&z))
        }));
        assert!(lines.iter().any(|l| l.color[0] > l.color[1] + 0.1));
        assert!(lines.iter().any(|l| l.color[1] > l.color[0] + 0.1));
        let oblique = View::new(&[], &Camera::default(), 1.5).grid_on(bounds, PlaneAxis::XY, 0.);
        assert!(oblique
            .iter()
            .any(|line| line.a[2] == 0.998 || line.b[2] == 0.998));
        assert!(oblique
            .iter()
            .all(|l| (0.0..1.0).contains(&l.a[2]) && (0.0..1.0).contains(&l.b[2])));
    }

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
