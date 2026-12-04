use crate::camera::{self, Projection, View};
use cad_model::{BodyId, Document};
use cad_occt::{EdgeKind, OcctKernel};
use glam::Vec2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    Sketch,
    Edge,
    Face,
    #[default]
    Body,
}

impl Mode {
    pub const ALL: [Self; 4] = [Self::Sketch, Self::Edge, Self::Face, Self::Body];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sketch => "Sketch",
            Self::Edge => "Edge",
            Self::Face => "Face",
            Self::Body => "Body",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EdgeHit {
    pub body: BodyId,
    pub index: usize,
}

impl EdgeHit {
    pub fn label(self, doc: &Document, kernel: &OcctKernel) -> Option<String> {
        let evaluated = kernel.evaluate(&doc.bodies()[doc.index_of(self.body)?]);
        let edge = evaluated.as_ref().as_ref().ok()?.edges.get(self.index)?;
        let kind = match edge.kind {
            EdgeKind::Line => "line",
            EdgeKind::Circle => "circular",
            EdgeKind::Other => "curve",
        };
        Some(format!("Edge {} · {kind}", self.index + 1))
    }

    pub fn outline(self, doc: &Document, kernel: &OcctKernel, view: View) -> Vec<[[f32; 3]; 2]> {
        let Some(index) = doc.index_of(self.body) else {
            return Vec::new();
        };
        if !doc.is_body_shown(self.body) || doc.is_body_locked(self.body) {
            return Vec::new();
        }
        let evaluated = kernel.evaluate(&doc.bodies()[index]);
        let Some(edge) = evaluated
            .as_ref()
            .as_ref()
            .ok()
            .and_then(|b| b.edges.get(self.index))
        else {
            return Vec::new();
        };
        edge.points
            .windows(2)
            .map(|points| [view.project(points[0]), view.project(points[1])])
            .collect()
    }
}

/// Find the nearest screened topological edge within eight logical pixels.
/// Test visibility at the closest point on the edge, including locked occluders.
pub fn edge_at(
    position: [f32; 2],
    view: View,
    scene: &Projection,
    doc: &Document,
    kernel: &OcctKernel,
    viewport: [f32; 2],
) -> Option<EdgeHit> {
    let scale = Vec2::from_array(viewport) * 0.5;
    let cursor = Vec2::from_array(position) * scale;
    let mut best: Option<(f32, f32, EdgeHit)> = None;
    for (body, recipe) in doc.ids().zip(doc.bodies()) {
        if !doc.is_body_shown(body) || doc.is_body_locked(body) {
            continue;
        }
        let view = scene
            .bodies
            .iter()
            .find(|shown| shown.id == body)
            .map_or(view, |shown| shown.view);
        let evaluated = kernel.evaluate(recipe);
        let Ok(solid) = evaluated.as_ref() else {
            continue;
        };
        for (index, edge) in solid.edges.iter().enumerate() {
            for pair in edge.points.windows(2) {
                let [ax, ay, az] = view.project(pair[0]);
                let [bx, by, bz] = view.project(pair[1]);
                let start = Vec2::new(ax, ay) * scale;
                let step = Vec2::new(bx, by) * scale - start;
                let t = if step.length_squared() > 0. {
                    ((cursor - start).dot(step) / step.length_squared()).clamp(0., 1.)
                } else {
                    0.
                };
                let nearest = start + step * t;
                let distance = (nearest - cursor).length();
                let depth = az + t * (bz - az);
                if distance > 8.
                    || !(0. ..1.).contains(&depth)
                    || best.is_some_and(|(d, z, _)| {
                        distance > d + 0.5 || (distance > d - 0.5 && depth >= z)
                    })
                {
                    continue;
                }
                if camera::frontmost_face(scene, (nearest / scale).to_array())
                    .is_some_and(|(_, front)| depth > front + 0.002)
                {
                    continue;
                }
                best = Some((distance, depth, EdgeHit { body, index }));
            }
        }
    }
    best.map(|(_, _, hit)| hit)
}

/// Box select in Edge mode: every visible edge whose middle point is inside the
/// screen box from `a` to `b` (clip coordinates). Edges behind a face are left out.
pub fn edges_in_box(
    a: [f32; 2],
    b: [f32; 2],
    view: View,
    scene: &Projection,
    doc: &Document,
    kernel: &OcctKernel,
) -> Vec<EdgeHit> {
    let (x0, x1) = (a[0].min(b[0]), a[0].max(b[0]));
    let (y0, y1) = (a[1].min(b[1]), a[1].max(b[1]));
    let mut hits = Vec::new();
    for (body, recipe) in doc.ids().zip(doc.bodies()) {
        if !doc.is_body_shown(body) || doc.is_body_locked(body) {
            continue;
        }
        let evaluated = kernel.evaluate(recipe);
        let Ok(solid) = evaluated.as_ref() else {
            continue;
        };
        for (index, edge) in solid.edges.iter().enumerate() {
            // The polyline's middle: a straight edge is just its two ends.
            let n = edge.points.len();
            if n == 0 {
                continue;
            }
            let (a, b) = (edge.points[(n - 1) / 2], edge.points[n / 2]);
            let middle = [0, 1, 2].map(|i| 0.5 * (a[i] + b[i]));
            let [x, y, depth] = view.project(middle);
            let inside = (x0..=x1).contains(&x) && (y0..=y1).contains(&y);
            let hidden = camera::frontmost_face(scene, [x, y])
                .is_some_and(|(_, front)| depth > front + 0.002);
            if inside && (0. ..1.).contains(&depth) && !hidden {
                hits.push(EdgeHit { body, index });
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{project_scene, Camera};
    use cad_model::Body;

    #[test]
    fn edge_mode_selects_a_bore_rim_and_respects_hidden_and_locked_bodies() {
        let kernel = OcctKernel::default();
        let body = Body::new([0.; 3], [20., 10., 8.])
            .unwrap()
            .drill_through([0.5, 0.5], 2.)
            .unwrap();
        let mut doc = Document::from_bodies(vec![body]);
        let id = doc.id_at(0).unwrap();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let scene = project_scene(doc.ids().zip(doc.bodies()), &kernel, |_| view, &[], None);
        let result = kernel.evaluate(&doc.bodies()[0]);
        let solid = result.as_ref().as_ref().unwrap();
        let top = solid
            .edges
            .iter()
            .position(|e| e.kind == EdgeKind::Circle && e.points[0][2] == 8.)
            .unwrap();
        let point = solid.edges[top].points[0];
        let [x, y, _] = view.project(point);
        let pick = |doc: &Document| edge_at([x, y], view, &scene, doc, &kernel, [1000., 700.]);
        assert_eq!(
            pick(&doc),
            Some(EdgeHit {
                body: id,
                index: top
            })
        );
        doc.layer_mut(0).unwrap().locked = true;
        assert_eq!(pick(&doc), None);
        doc.layer_mut(0).unwrap().locked = false;
        doc.layer_mut(0).unwrap().visible = false;
        assert_eq!(pick(&doc), None);
    }
}
