//! Non-destructive exploded assembly preview. All offsets belong to the view.
use crate::camera::View;
use cad_model::{Body, BodyId};
use glam::{DMat3, DVec3};
use std::collections::HashMap;

#[derive(Default)]
pub struct Preview {
    pub open: bool,
    amount: f64,
}

impl Preview {
    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.amount = if self.open { 0.55 } else { 0. };
    }

    /// True when the exploded layout is visually active: open, non-zero spread,
    /// and at least two bodies are shown.
    pub fn active(&self, shown: usize) -> bool {
        self.open && self.amount > 0. && shown >= 2
    }

    pub fn show(&mut self, ctx: &egui::Context, shown: usize) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Exploded View")
            .open(&mut open)
            .resizable(false)
            .default_width(265.)
            .show(ctx, |ui| {
                ui.label("Preview only. The model stays assembled.");
                ui.weak("Spacing is approximate; collisions are not checked.");
                if shown < 2 {
                    ui.label("Show at least two separate bodies.");
                }
                ui.add_enabled(
                    shown >= 2,
                    egui::Slider::new(&mut self.amount, 0.0..=1.0)
                        .text("Spread")
                        .fixed_decimals(2),
                );
                if ui.button("Collapse").clicked() {
                    self.amount = 0.;
                }
            });
        self.open = open;
    }

    pub fn layout(&self, shown: &[(BodyId, Body)]) -> Layout<BodyId> {
        if !self.active(shown.len()) {
            return Layout::default();
        }
        Layout::new(
            shown.iter().map(|(id, body)| {
                let (low, high) = body.bounds();
                (*id, DVec3::from_array(low), DVec3::from_array(high))
            }),
            self.amount,
        )
    }
}

pub struct Layout<Id> {
    offsets: HashMap<Id, DVec3>,
    bounds: Option<(DVec3, DVec3)>,
}

impl<Id> Default for Layout<Id> {
    fn default() -> Self {
        Self {
            offsets: HashMap::new(),
            bounds: None,
        }
    }
}

impl<Id: Copy + Eq + std::hash::Hash> Layout<Id> {
    fn new(parts: impl Iterator<Item = (Id, DVec3, DVec3)>, amount: f64) -> Self {
        let parts: Vec<_> = parts
            .filter(|(_, low, high)| low.is_finite() && high.is_finite())
            .collect();
        if amount <= 0. || !amount.is_finite() || parts.len() < 2 {
            return Self::default();
        }
        let (low, high) = parts.iter().fold(
            (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)),
            |(low, high), (_, a, b)| (low.min(*a), high.max(*b)),
        );
        let centre = 0.5 * low + 0.5 * high;
        let span = (high - low).max_element().max(1.);
        if !span.is_finite() {
            return Self::default();
        }
        let distance = span * 0.55 * amount.min(1.);
        let mut outer = (low, high);
        let mut offsets = HashMap::with_capacity(parts.len());
        let radials: Vec<_> = parts.iter().map(|(_, a, b)| {
            (0.5 * *a + 0.5 * *b - centre) / span
        }).collect();
        // Group shared centres wherever they occur in the assembly, not just
        // at the origin. Quantise at a tiny fraction of its total span to
        // accommodate round-off. Centres on opposite sides of a rounding
        // boundary are not grouped. This is a visual spacing aid, not a
        // collision solver. Hashing keeps the pass linear for assemblies,
        // and group order remains the document's drawing order.
        let centre_key = |radial: DVec3| radial.to_array().map(|v| (v * 1e8).round() as i64);
        let mut counts = HashMap::<_, usize>::new();
        for &radial in &radials {
            *counts.entry(centre_key(radial)).or_default() += 1;
        }
        let mut seen = HashMap::<_, usize>::new();
        for ((id, a, b), radial) in parts.into_iter().zip(radials) {
            let key = centre_key(radial);
            let count = counts[&key];
            let mut offset = radial * distance;
            if count > 1 {
                // Concentric pieces keep their common radial displacement,
                // with extra symmetric Z separation within the group. A
                // solitary body at the assembly centre stays centred.
                let i = seen.entry(key).or_default();
                offset += DVec3::Z * distance * (2. * *i as f64 / (count - 1) as f64 - 1.);
                *i += 1;
            }
            if offset.is_finite() && (a + offset).is_finite() && (b + offset).is_finite() {
                offsets.insert(id, offset);
                outer.0 = outer.0.min(a + offset);
                outer.1 = outer.1.max(b + offset);
            }
        }
        Self {
            offsets,
            bounds: Some(outer),
        }
    }

    pub fn fit(&self, view: View) -> View {
        self.bounds.map_or(view, |(low, high)| {
            view.including_bounds(low.to_array(), high.to_array())
        })
    }

    pub fn body_view(&self, view: View, id: Id) -> View {
        self.offsets
            .get(&id)
            .map_or(view, |offset| view.posed(DMat3::IDENTITY, *offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreads_apart_from_the_assembly_centre_and_fits_shifted_bounds() {
        let parts = [
            (1, DVec3::new(-5., -1., -1.), DVec3::new(-3., 1., 1.)),
            (2, DVec3::new(3., -1., -1.), DVec3::new(5., 1., 1.)),
        ];
        let layout = Layout::new(parts.into_iter(), 1.);
        // span=10, distance=5.5; radial1=(-0.4,0,0), radial2=(0.4,0,0)
        assert_eq!(layout.offsets[&1], -DVec3::X * 2.2);
        assert_eq!(layout.offsets[&2], DVec3::X * 2.2);
        let (low, high) = layout.bounds.unwrap();
        assert_eq!((low.x, high.x), (-7.2, 7.2));
        assert_eq!(parts[0].1.x, -5.);
    }

    #[test]
    fn concentric_parts_separate_and_a_single_body_does_not_move() {
        let nested = [
            (1, -DVec3::splat(1.), DVec3::splat(1.)),
            (2, -DVec3::splat(2.), DVec3::splat(2.)),
        ];
        let layout = Layout::new(nested.into_iter(), 0.6);
        assert!(layout.offsets[&1].z < 0. && layout.offsets[&2].z > 0.);
        assert!(Layout::new(nested.into_iter().take(1), 1.)
            .offsets
            .is_empty());
    }

    #[test]
    fn off_centre_concentric_parts_receive_distinct_cached_display_poses_in_both_engines() {
        use crate::{camera::{self, Camera}, display_mesh::DisplayMeshes};
        use cad_model::{Cylinder, Document};
        use cad_occt::OcctKernel;
        use cad_plop::{Engine, Shown};
        use std::rc::Rc;

        let peg = Body::new([9., -1., -1.], [2.; 3]).unwrap();
        let sleeve = Body::new([6., -4., -4.], [8.; 3]).unwrap()
            .subtract(Cylinder::new([10., 0., -5.], 3., 10.).unwrap()).unwrap();
        let bracket = Body::new([100., -1., -1.], [2.; 3]).unwrap();
        let doc = Document::from_bodies(vec![peg, sleeve, bracket]);
        let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let ids: Vec<_> = doc.ids().collect();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let mut p = Preview { open: true, amount: 1. };
        let apart = p.layout(&shown);
        let [a, b] = [apart.offsets[&ids[0]], apart.offsets[&ids[1]]];
        assert_eq!([a.x, a.y], [b.x, b.y]);
        assert!(a.z < b.z, "off-centre nested pieces must separate");
        assert!(a.x < 0. && b.x < 0.);
        assert!(apart.offsets[&ids[2]].x > 0.);
        assert!((a.z + b.z).abs() < 1e-10);
        p.amount = 0.5;
        let half = p.layout(&shown);
        assert_eq!(half.offsets[&ids[0]] * 2., a);
        assert_eq!(half.offsets[&ids[1]] * 2., b);
        p.amount = 0.;
        let collapsed = p.layout(&shown);
        let centre = [10., 0., 0.];
        let before = view.project(centre);
        for engine in [Engine::Occt, Engine::Plop] {
            let kernel = OcctKernel::with_engine(engine);
            assert!(doc.bodies().iter().all(|body| cad_plop::Plop::mesh(&kernel, body).is_ok()));
            let mut meshes = DisplayMeshes::default();
            let normal = camera::project_scene_styled(
                doc.ids().zip(doc.bodies()), &Shown(&kernel), &mut meshes,
                |id| collapsed.body_view(view, id), &[], None, false,
            );
            let shifted_view = apart.fit(view);
            let exploded = camera::project_scene_styled(
                doc.ids().zip(doc.bodies()), &Shown(&kernel), &mut meshes,
                |id| apart.body_view(shifted_view, id), &[], None, false,
            );
            assert_eq!(normal.bodies.len(), 3);
            assert_eq!(exploded.bodies.len(), 3);
            assert_eq!(normal.bodies[0].view.project(centre), before);
            assert_eq!(normal.bodies[1].view.project(centre), before);
            assert_ne!(exploded.bodies[0].view.project(centre), exploded.bodies[1].view.project(centre));
            for (assembled, separated) in normal.bodies.iter().zip(&exploded.bodies) {
                assert_eq!(assembled.id, separated.id);
                assert!(Rc::ptr_eq(&assembled.mesh, &separated.mesh), "{engine:?} rebuilt a display mesh");
            }
        }
        assert_eq!(doc.bodies(), shown.iter().map(|(_, b)| b.clone()).collect::<Vec<_>>());
        assert_eq!(doc.history_depth(), 0);
    }

    #[test]
    fn solitary_centre_does_not_get_an_arbitrary_z_offset() {
        let parts = [(1, -DVec3::X, -DVec3::X), (2, DVec3::ZERO, DVec3::ZERO), (3, DVec3::X, DVec3::X)];
        let layout = Layout::new(parts.into_iter(), 1.);
        assert_eq!(layout.offsets[&2], DVec3::ZERO);
    }

    #[test]
    fn zero_spread_is_identity_and_slider_scales_the_offset() {
        let parts = [(1, -DVec3::X, -DVec3::X), (2, DVec3::X, DVec3::X)];
        let collapsed = Layout::new(parts.into_iter(), 0.);
        assert!(collapsed.offsets.is_empty() && collapsed.bounds.is_none());
        let half = Layout::new(parts.into_iter(), 0.5);
        let full = Layout::new(parts.into_iter(), 1.);
        assert_eq!(half.offsets[&2] * 2., full.offsets[&2]);
        assert!(!full.offsets.contains_key(&3));
    }

    #[test]
    fn collinear_bodies_receive_distinct_distance_sensitive_offsets() {
        // Bodies at X=0, 2, 100 lie along the same axis; each receives a unique
        // offset proportional to its distance from the assembly centre.
        let pt = |x: f64| DVec3::new(x, 0., 0.);
        let parts = [
            (1, pt(0.), pt(0.)),
            (2, pt(2.), pt(2.)),
            (3, pt(100.), pt(100.)),
        ];
        let zero = Layout::new(parts.into_iter(), 0.);
        assert!(zero.offsets.is_empty());
        let full = Layout::new(parts.into_iter(), 1.);
        assert!(full.offsets[&3].x > 0.);
        assert!(full.offsets[&1].x < full.offsets[&2].x);
        let half = Layout::new(parts.into_iter(), 0.5);
        let gap_half = half.offsets[&2].x - half.offsets[&1].x;
        let gap_full = full.offsets[&2].x - full.offsets[&1].x;
        assert!(gap_full > 0.);
        assert!((gap_full - 2. * gap_half).abs() < 1e-10);
    }

    #[test]
    fn active_predicate_reflects_open_amount_and_body_count() {
        let mut p = Preview::default();
        assert!(!p.active(2));
        p.toggle();
        assert!(p.active(2));
        assert!(!p.active(1));
        p.amount = 0.;
        assert!(!p.active(2));
        p.open = false;
        p.amount = 0.55;
        assert!(!p.active(2));
    }
}
