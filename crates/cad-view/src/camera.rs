use crate::display_mesh::{DisplayMesh, DisplayMeshes};
use cad_model::{Body, BodyId, FaceId, Surface, Tessellator};
use cad_model::{PlaneAxis, Workplane};
use glam::{DMat3, DVec3, Quat, Vec3};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    /// Sideways shift of the view, in view units (fractions of the scene size).
    pub pan: [f32; 2],
    /// Perspective instead of the flat (orthographic) view.
    pub perspective: bool,
    /// Frame this centre and radius instead of the whole model (zoom to selection).
    pub focus: Option<([f64; 3], f64)>,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: -0.65,
            pitch: 0.52,
            zoom: 1.0,
            pan: [0., 0.],
            perspective: false,
            focus: None,
        }
    }
}

/// Distance of the perspective eye from the view centre, in view units.
const EYE: f32 = 3.5;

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

/// One body on screen: its cached display mesh and how it's drawn this frame.
/// The GPU projects and lights it (see `body.wgsl`); the CPU never touches its
/// triangles again unless X-ray or a simulation colour map needs them.
pub struct ShownBody {
    pub id: BodyId,
    pub mesh: Rc<DisplayMesh>,
    pub view: View,
    /// Face under the pointer, drawn a little brighter.
    pub hovered: Option<FaceId>,
    /// Selected face, tinted amber.
    pub selected_face: Option<FaceId>,
    /// Local Y limit for the brass pull on a GRIDHAUS drawer.
    pub brass_before_y: Option<f32>,
}

/// Everything the viewport draws in one frame.
#[derive(Default)]
pub struct Projection {
    /// Bodies the GPU draws from their cached meshes.
    pub bodies: Vec<ShownBody>,
    /// Clay display: one neutral material instead of the direction colours.
    pub clay: bool,
    /// Triangles worked out on the CPU, already in screen space with colour:
    /// [x, y, depth, r, g, b] per corner. Used for X-ray and simulation colours.
    pub vertices: Vec<[f32; 6]>,
    pub outline: Vec<[[f32; 3]; 2]>,
    /// Screen-only face and edge selection strokes, separate from export lines.
    pub selected_outline: Vec<[[f32; 3]; 2]>,
    pub hover_outline: Vec<[[f32; 3]; 2]>,
    pub background_grid: Vec<Line>,
    pub model_edges: Vec<Line>,
    /// Face grids, sketches, tool overlays and other scene markings.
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
        self.move_to_cpu(|body| body.id == id);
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
        for body in self.bodies.iter_mut().filter(|b| b.id == selection.0) {
            body.selected_face = Some(selection.1);
        }
        let accent = crate::theme::colours::active().linear(0);
        for (&owner, triangle) in self.owners.iter().zip(self.vertices.chunks_exact_mut(3)) {
            if owner == selection {
                for vertex in triangle {
                    for (value, accent) in vertex[3..].iter_mut().zip(accent) {
                        *value = 0.65 * *value + 0.35 * accent;
                    }
                }
            }
        }
    }

    pub fn surface(&self, (body, face): (BodyId, FaceId)) -> Surface {
        match self.bodies.iter().find(|b| b.id == body) {
            Some(shown) => shown.mesh.surfaces[face.0],
            None => self.faces[&body][face.0],
        }
    }

    /// Bodies with any displayed vertex inside a clip-space selection box.
    /// Include both GPU meshes (with their individual poses) and the screen-space
    /// triangles used by X-ray and simulation. Overlay lines are not bodies.
    pub fn bodies_in_box(&self, a: [f32; 2], b: [f32; 2]) -> std::collections::HashSet<BodyId> {
        let (x0, x1) = (a[0].min(b[0]), a[0].max(b[0]));
        let (y0, y1) = (a[1].min(b[1]), a[1].max(b[1]));
        let inside = |[x, y, depth]: [f32; 3]| {
            (x0..=x1).contains(&x) && (y0..=y1).contains(&y) && (0. ..1.).contains(&depth)
        };
        let mut hits = std::collections::HashSet::new();
        for body in &self.bodies {
            if !self.locked.contains(&body.id) && body.mesh.has_projected_vertex(body.view, inside) {
                hits.insert(body.id);
            }
        }
        for (&(id, _), triangle) in self.owners.iter().zip(self.vertices.chunks_exact(3)) {
            if !hits.contains(&id)
                && !self.locked.contains(&id)
                && triangle.iter().any(|&[x, y, depth, ..]| inside([x, y, depth]))
            {
                hits.insert(id);
            }
        }
        hits
    }

    pub fn triangle_count(&self) -> usize {
        self.vertices.len() / 3
            + self
                .bodies
                .iter()
                .map(|b| b.mesh.triangle_count())
                .sum::<usize>()
    }

    /// Work out the matching bodies' shaded triangles on the CPU and stop drawing
    /// them on the GPU. X-ray needs this to sort triangles back to front, and the
    /// simulation needs it to colour triangles by stress or pressure.
    pub fn move_to_cpu(&mut self, which: impl Fn(&ShownBody) -> bool) {
        let (moved, kept) = std::mem::take(&mut self.bodies)
            .into_iter()
            .partition(which);
        self.bodies = kept;
        for body in moved {
            let ShownBody {
                id,
                mesh,
                view,
                hovered,
                selected_face,
                brass_before_y,
            } = body;
            for (face, triangle) in mesh.cpu_triangles(view, hovered, self.clay, brass_before_y) {
                self.owners.push((id, face));
                self.vertices.extend(triangle);
            }
            self.faces.insert(id, mesh.surfaces.clone());
            if let Some(face) = selected_face {
                self.highlight_face((id, face));
            }
        }
    }
}

/// Per-body camera numbers for the GPU, laid out like `Camera` in `body.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BodyCamera {
    pub rotation: [[f32; 4]; 4],
    /// World centre of the view, and 1 / its radius.
    pub centre: [f32; 4],
    /// Pan x, pan y, horizontal and vertical scale.
    pub pan_scale: [f32; 4],
    /// Perspective (0 or 1), clay (0 or 1), hovered face, selected face (−1: none).
    pub style: [f32; 4],
    /// Clip depth offset and scale; z/w are padding for WGSL alignment.
    pub depth: [f32; 4],
    /// Where the body is posed (a hinge angle, a slider position): applied to its
    /// mesh before the camera. Identity when it sits where it was modelled.
    pub model: [[f32; 4]; 4],
    pub colours: [[f32; 4]; 5],
}

// SAFETY: `#[repr(C)]` and nothing but f32, so no padding and every bit pattern is valid.
unsafe impl bytemuck::Zeroable for BodyCamera {}
unsafe impl bytemuck::Pod for BodyCamera {}

/// The same orthographic transform drives drawing, XY snapping and face dragging.
#[derive(Clone, Copy)]
pub struct View {
    centre: DVec3,
    radius: f64,
    rotation: Quat,
    horizontal: f32,
    vertical: f32,
    pan: [f32; 2],
    perspective: bool,
    /// Far and near limits along the view axis, in view-radius units.
    depth_range: [f32; 2],
    /// A body drawn somewhere other than where it was modelled: p' = R p + t,
    /// applied before the camera (Motion Studio playback). `None` for most views.
    pose: Option<(DMat3, DVec3)>,
}

impl View {
    pub fn new(bodies: &[Body], camera: &Camera, aspect: f32) -> Self {
        let (mut low, mut high) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
        for body in bodies {
            let (l, h) = body.bounds();
            low = low.min(DVec3::from_array(l));
            high = high.max(DVec3::from_array(h));
        }
        let (centre, radius) = if let Some((centre, radius)) = camera.focus {
            (DVec3::from_array(centre), radius.max(1.))
        } else if bodies.is_empty() {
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
            pan: camera.pan,
            perspective: camera.perspective,
            depth_range: [-2., 2.],
            pose: None,
        }
    }

    /// This view for a body moved by `rotation` then `shift`. Drawing, edges and
    /// mouse picks all follow; the body's mesh itself is not rebuilt.
    pub fn posed(mut self, rotation: DMat3, shift: DVec3) -> Self {
        self.pose = Some((rotation, shift));
        self
    }

    /// Visual assembly/motion transforms are not committed CAD locations.
    pub(crate) fn has_nonidentity_pose(self) -> bool {
        self.pose.is_some_and(|(rotation, shift)| rotation != DMat3::IDENTITY || shift != DVec3::ZERO)
    }

    /// View units moved by a cursor move of `delta` in clip space, for panning.
    pub fn pan_delta(self, delta: [f32; 2]) -> [f32; 2] {
        [delta[0] / self.horizontal, delta[1] / self.vertical]
    }

    /// A direction on the body, turned with its pose (normals for lighting).
    pub fn posed_direction(self, v: Vec3) -> Vec3 {
        match self.pose {
            Some((r, _)) => (r * v.as_dvec3()).as_vec3(),
            None => v,
        }
    }

    pub fn is_perspective(self) -> bool {
        self.perspective
    }

    pub fn rotation(self) -> Quat {
        self.rotation
    }

    /// The GPU's copy of this view (see `body.wgsl`), for a body drawn with it.
    pub fn uniform(self) -> BodyCamera {
        let rotation = glam::Mat4::from_quat(self.rotation);
        let centre = self.centre.as_vec3();
        let (offset, scale) = self.depth_transform();
        BodyCamera {
            colours: [2, 3, 4, 5, 0].map(|i| {
                let [r, g, b] = crate::theme::colours::active().linear(i);
                [r, g, b, 1.]
            }),
            rotation: rotation.to_cols_array_2d(),
            centre: [centre.x, centre.y, centre.z, (1. / self.radius) as f32],
            pan_scale: [self.pan[0], self.pan[1], self.horizontal, self.vertical],
            style: [f32::from(u8::from(self.perspective)), 0., -1., -1.],
            depth: [offset, scale, 0., 0.],
            model: self
                .pose
                .map_or(glam::Mat4::IDENTITY, |(r, t)| {
                    glam::Mat4::from_cols(
                        r.x_axis.as_vec3().extend(0.),
                        r.y_axis.as_vec3().extend(0.),
                        r.z_axis.as_vec3().extend(0.),
                        t.as_vec3().extend(1.),
                    )
                })
                .to_cols_array_2d(),
        }
    }

    /// Where the mouse ray through `clip` starts and which way it points (world).
    /// The view ray through `clip`: a start point and a unit direction. For a
    /// posed view the ray is given in the body's own (modelled) frame, so it can be
    /// tested straight against the body's mesh.
    pub fn ray(self, clip: [f32; 2]) -> (DVec3, DVec3) {
        let (start, direction) = self.world_ray(clip);
        match self.pose {
            Some((r, t)) => (r.transpose() * (start - t), r.transpose() * direction),
            None => (start, direction),
        }
    }

    fn world_ray(self, clip: [f32; 2]) -> (DVec3, DVec3) {
        let inverse = self.rotation.conjugate();
        let on_screen = Vec3::new(
            clip[0] / self.horizontal + self.pan[0],
            clip[1] / self.vertical + self.pan[1],
            0.,
        );
        if self.perspective {
            let eye = Vec3::new(self.pan[0], self.pan[1], EYE);
            let start = self.centre + (inverse * eye).as_dvec3() * self.radius;
            (start, (inverse * (on_screen - eye)).as_dvec3().normalize())
        } else {
            let start = self.centre + (inverse * on_screen).as_dvec3() * self.radius;
            (start, (inverse * Vec3::Z).as_dvec3())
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

    /// Extend the clipping range without changing the view centre, the screen
    /// projection or the mouse ray. Bounds are in world coordinates.
    pub fn including_depth_bounds(mut self, low: [f64; 3], high: [f64; 3]) -> Self {
        let low = (DVec3::from_array(low) - self.centre) / self.radius;
        let high = (DVec3::from_array(high) - self.centre) / self.radius;
        let axis = (self.rotation.conjugate() * Vec3::Z).as_dvec3();
        let middle = axis.dot(low * 0.5 + high * 0.5);
        let half_depth = axis.abs().dot((high - low) * 0.5);
        let far = (middle - half_depth) as f32;
        let near = (middle + half_depth) as f32;
        if far.is_finite() && near.is_finite() && far <= near {
            let margin = 0.01 * (near.abs().max(far.abs()).max(1.));
            self.depth_range[0] = self.depth_range[0].min(far - margin);
            // Don't reveal geometry past the perspective projection's near limit.
            let near_limit = if self.perspective {
                EYE - 0.2
            } else {
                f32::INFINITY
            };
            self.depth_range[1] = self.depth_range[1].max((near + margin).min(near_limit));
        }
        self
    }

    fn depth_transform(self) -> (f32, f32) {
        let [far, near] = self.depth_range;
        let scale = (near - far).recip();
        (near * scale, scale)
    }

    pub fn unproject(self, clip: [f32; 2], depth: f32) -> [f64; 3] {
        let (offset, scale) = self.depth_transform();
        let point = Vec3::new(
            clip[0] / self.horizontal,
            clip[1] / self.vertical,
            (offset - depth) / scale,
        );
        let world = self.centre + (self.rotation.conjugate() * point).as_dvec3() * self.radius;
        match self.pose {
            Some((r, t)) => (r.transpose() * (world - t)).to_array(),
            None => world.to_array(),
        }
    }

    pub fn project(self, point: [f64; 3]) -> [f32; 3] {
        let point = match self.pose {
            Some((r, t)) => r * DVec3::from_array(point) + t,
            None => DVec3::from_array(point),
        };
        let q = self.rotation * ((point - self.centre) / self.radius).as_vec3();
        let (x, y) = (q.x - self.pan[0], q.y - self.pan[1]);
        let s = if self.perspective {
            EYE / (EYE - q.z).max(0.2)
        } else {
            1.
        };
        let (offset, scale) = self.depth_transform();
        [
            x * s * self.horizontal,
            y * s * self.vertical,
            offset - q.z * scale,
        ]
    }

    pub fn on_xy(self, clip: [f32; 2]) -> Option<[f64; 2]> {
        let (start, ray) = self.ray(clip);
        if ray.z.abs() < 0.02 {
            return None;
        }
        let point = start - ray * (start.z / ray.z);
        // Unsnapped: the modelling tools apply the snap setting.
        Some([point.x, point.y])
    }

    /// Where the view ray through `clip` meets the plane through `origin` with `normal`.
    pub fn on_plane(self, clip: [f32; 2], origin: [f64; 3], normal: [f64; 3]) -> Option<[f64; 3]> {
        let (start, ray) = self.ray(clip);
        let normal = DVec3::from_array(normal);
        let facing = ray.dot(normal);
        if facing.abs() < 1e-6 {
            return None;
        }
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
    pub fn grid_on(
        self, bounds: [[f32; 2]; 2], orientation: PlaneAxis, offset: f64,
        axis_colours: [[f32; 3]; 3],
    ) -> Vec<Line> {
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
                    (axis_colours[axes[other]], 2.35)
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
    project_scene(bodies, kernel, |_| view, selected.as_slice(), None)
}

/// Shaded triangles, B-rep edge lines and the selection silhouette for every body.
/// `hovered` brightens one face.
#[cfg(test)]
pub fn project_scene<'a>(
    bodies: impl IntoIterator<Item = (BodyId, &'a Body)>,
    kernel: &impl Tessellator,
    body_view: impl Fn(BodyId) -> View,
    selected: &[BodyId],
    hovered: Option<(BodyId, FaceId)>,
) -> Projection {
    let mut meshes = DisplayMeshes::default();
    project_scene_styled(
        bodies,
        kernel,
        &mut meshes,
        body_view,
        selected,
        hovered,
        false,
    )
}

/// Every shown body for this frame: its cached mesh, model edges and, when
/// selected, its outline. Only the edges are projected here; the GPU does the
/// triangles.
pub fn project_scene_styled<'a>(
    bodies: impl IntoIterator<Item = (BodyId, &'a Body)>,
    kernel: &impl Tessellator,
    meshes: &mut DisplayMeshes,
    body_view: impl Fn(BodyId) -> View,
    selected: &[BodyId],
    hovered: Option<(BodyId, FaceId)>,
    clay: bool,
) -> Projection {
    let mut projection = Projection {
        clay,
        ..Projection::default()
    };
    for (id, body) in bodies {
        let view = body_view(id);
        let mesh = meshes.get(kernel.shared_mesh(body));
        mesh.edge_lines(view, &mut projection.model_edges);
        if selected.contains(&id) {
            mesh.silhouette(view, &mut projection.outline);
        }
        projection.bodies.push(ShownBody {
            id,
            mesh,
            view,
            hovered: hovered
                .filter(|(body, _)| *body == id)
                .map(|(_, face)| face),
            selected_face: None,
            brass_before_y: None,
        });
    }
    projection
}

/// Direction palette (Z blue, Y teal, X sand, curved terracotta) under a key light and
/// a fill light fixed to the camera, so every visible face stays readable.
pub(crate) fn face_colour(
    surface: Surface,
    normal: Vec3,
    rotation: Quat,
    clay: bool,
    palette: &[Vec3; 4],
) -> Vec3 {
    if clay {
        let seen = rotation * normal;
        let key = Vec3::new(-0.30, 0.46, 0.84).normalize();
        let diffuse = 0.5 + 0.5 * seen.dot(key);
        return Vec3::new(0.58, 0.56, 0.52) * (0.37 + 0.63 * diffuse.powf(1.5));
    }
    let n = normal.abs();
    let (base, sign) = match surface {
        Surface::Plane if n.z >= n.x && n.z >= n.y => (palette[0], normal.z),
        Surface::Plane if n.y >= n.x => (palette[1], normal.y),
        Surface::Plane => (palette[2], normal.x),
        _ => (palette[3], 0.),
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
    // Bodies on the GPU: cast the mouse ray at their cached triangles instead.
    for body in &projected.bodies {
        let wanted = |face| include((body.id, face));
        if let Some((face, depth)) = body.mesh.hit(body.view, position, wanted) {
            if depth < closest {
                closest = depth;
                hit = Some(((body.id, face), depth));
            }
        }
    }
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::{BoxKernel, Document};

    /// A busy scene for timing: 25 drilled, rounded blocks (about 60k triangles).
    pub(crate) fn busy_scene() -> Document {
        use cad_model::Feature;
        let mut bodies = Vec::new();
        for i in 0..5 {
            for j in 0..5 {
                let (x, y) = (f64::from(i) * 30., f64::from(j) * 30.);
                let mut body = Body::extrude_rectangle([x, y, 0.], 20., 20., 10.)
                    .unwrap()
                    .with_feature(Feature::Hole {
                        centre: [x + 10., y + 10., 10.],
                        direction: [0., 0., -1.],
                        diameter: 8.,
                    })
                    .unwrap();
                for (cx, cy) in [(x, y), (x + 20., y), (x + 20., y + 20.), (x, y + 20.)] {
                    body = body
                        .with_feature(Feature::Fillet {
                            start: [cx, cy, 0.],
                            end: [cx, cy, 10.],
                            radius: 3.,
                        })
                        .unwrap();
                }
                bodies.push(body);
            }
        }
        Document::from_bodies(bodies)
    }

    /// `cargo test --release -p cad-view frame_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "timing, run by hand"]
    fn frame_cost() {
        let kernel = crate::test_engine::kernel();
        let doc = busy_scene();
        let camera = Camera::default();
        let view = View::new(doc.bodies(), &camera, 1.5);
        let mut meshes = DisplayMeshes::default();
        let mut frame = || {
            let scene = project_scene_styled(
                doc.ids().zip(doc.bodies()),
                &kernel,
                &mut meshes,
                |_| view,
                &[],
                None,
                false,
            );
            meshes.end_frame();
            scene
        };
        let first = frame();
        let triangles: usize = doc
            .bodies()
            .iter()
            .map(|b| kernel.tessellate(b).triangles.len())
            .sum();
        let start = std::time::Instant::now();
        for _ in 0..50 {
            std::hint::black_box(frame());
        }
        let per_frame = start.elapsed().as_secs_f64() * 1000. / 50.;
        let start = std::time::Instant::now();
        let mut hits = 0;
        for k in 0..200 {
            let t = f32::from(k as u16) / 200.;
            hits += usize::from(pick(&first, [t * 1.6 - 0.8, 0.3 - t * 0.6]).is_some());
        }
        let per_pick = start.elapsed().as_secs_f64() * 1000. / 200.;
        println!("{triangles} triangles · scene {per_frame:.2} ms/frame · pick {per_pick:.3} ms ({hits}/200 hit)");
    }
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
        assert_eq!(projection.model_edges.len(), 12);
    }

    #[test]
    fn face_outline_excludes_diagonals_in_orthographic_and_perspective() {
        let doc = Document::from_bodies(vec![Body::new([0.; 3], [2., 3., 4.]).unwrap()]);
        for perspective in [false, true] {
            let camera = Camera {
                perspective,
                ..Camera::default()
            };
            let scene = vertices(doc.ids().zip(doc.bodies()), &BoxKernel, &camera, 1.4, None);
            let body = &scene.bodies[0];
            for index in 0..body.mesh.surfaces.len() {
                let mut outline = Vec::new();
                body.mesh
                    .face_outline(body.view, FaceId(index), &mut outline);
                assert_eq!(outline.len(), 4);
                assert!(outline
                    .iter()
                    .all(|&[a, b]| scene
                        .model_edges
                        .iter()
                        .any(|line| [line.a, line.b] == [a, b] || [line.b, line.a] == [a, b])));
            }
        }
    }

    #[test]
    fn perspective_depth_fit_keeps_the_eye_and_does_not_draw_behind_it() {
        let camera = Camera {
            yaw: 0.,
            pitch: std::f32::consts::FRAC_PI_2,
            perspective: true,
            ..Camera::default()
        };
        let view = View::new(&[], &camera, 1.);
        let expanded = view.including_depth_bounds([-1., -1., -80.], [1., 1., 80.]);
        assert_eq!(view.ray([0.1, 0.2]), expanded.ray([0.1, 0.2]));
        let front = expanded.project([1., 1., 45.]);
        assert_eq!(front[..2], view.project([1., 1., 45.])[..2]);
        assert!((0.0..1.0).contains(&front[2]));
        assert!((0.0..1.0).contains(&expanded.project([0., 0., -80.])[2]));
        assert!(expanded.project([0., 0., 60.])[2] < 0.);
    }

    #[test]
    fn grid_covers_the_canvas_without_fading() {
        let camera = Camera {
            yaw: 0.,
            pitch: std::f32::consts::FRAC_PI_2,
            zoom: 1.,
            ..Camera::default()
        };
        let bounds = [[-1.6, -1.2], [1.4, 1.3]];
        let view = View::new(&[], &camera, 1.5);
        let inks = [[0.5, 0.1, 0.1], [0.1, 0.5, 0.1], [0.1, 0.1, 0.5]];
        let lines = view.grid_on(bounds, PlaneAxis::XY, 0., inks);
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
        for colour in &inks[..2] {
            assert!(lines.iter().any(|line| line.color == *colour && line.width > 2.));
        }
        let oblique = View::new(&[], &Camera::default(), 1.5).grid_on(bounds, PlaneAxis::XY, 0., inks);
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
        let mut normal = draw(None);
        let mut selected = draw(doc.id_at(0));
        // Selecting adds an outline only: the shaded triangles stay the same.
        normal.move_to_cpu(|_| true);
        selected.move_to_cpu(|_| true);
        assert!(!normal.vertices.is_empty());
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
            ..Camera::default()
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
            ..Camera::default()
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
            let kernel = crate::test_engine::kernel();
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
        let kernel = crate::test_engine::kernel();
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
        for (hit, expected) in [(wall, "cylinder, Ø4 · R2 mm"), (top, "plane")] {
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
            ..Camera::default()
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
            let mut scene = vertices(
                doc.ids().zip(doc.bodies()),
                &BoxKernel,
                &Camera::default(),
                aspect,
                None,
            );
            // Worked out on the CPU here, exactly as the GPU would place them.
            scene.move_to_cpu(|_| true);
            let v = scene.vertices;
            assert_eq!(v.len(), 72);
            assert!(v
                .iter()
                .all(|p| p[0].abs() < 1. && p[1].abs() < 1. && (0.0..1.0).contains(&p[2])));
        }
    }
}
