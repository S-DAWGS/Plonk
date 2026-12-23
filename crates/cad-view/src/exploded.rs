//! Non-destructive exploded assembly preview. All offsets belong to the view.
use crate::{camera::View, display_mesh::DisplayMeshes};
use cad_plop::Plop;
use cad_model::{Body, BodyId};
use glam::{DMat3, DVec3};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Direction {
    #[default]
    Radial,
    X,
    Y,
    Z,
}

impl Direction {
    fn axis(self) -> Option<usize> {
        match self {
            Self::Radial => None,
            Self::X => Some(0),
            Self::Y => Some(1),
            Self::Z => Some(2),
        }
    }
}

#[derive(Default)]
pub struct Preview {
    pub open: bool,
    amount: f64,
    direction: Direction,
    geometry_unavailable: bool,
    inspected: Option<BodyId>,
}

impl Preview {
    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.amount = if self.open { 0.55 } else { 0. };
        self.inspected = None;
    }

    /// True when the exploded layout is visually active: open, non-zero spread,
    /// and at least two bodies are shown.
    pub fn active(&self, shown: usize) -> bool {
        self.open && self.amount > 0. && shown >= 2
    }

    pub fn inspected(&self) -> Option<BodyId> { self.inspected }

    /// A read-only pick on the actual drawn, posed surface. The caller gates
    /// release on a current frame and a non-drag gesture; neither selection
    /// nor edit state outside this preview changes. Locked visible parts can
    /// be identified, but still occlude anything behind them.
    pub fn inspect_pick(&mut self, projection: &crate::camera::Projection, clip: [f32; 2], eligible: bool) {
        if eligible && self.active(projection.bodies.len()) && !self.geometry_unavailable {
            self.inspected = crate::camera::frontmost_face(projection, clip).map(|((id, _), _)| id);
        }
    }

    #[cfg(test)]
    pub fn show(&mut self, ctx: &egui::Context, shown: usize) {
        self.show_inner(ctx, shown, &[]);
    }

    pub fn show_parts(&mut self, ctx: &egui::Context, parts: &[(BodyId, String)]) {
        if self.inspected.is_some_and(|id| !parts.iter().any(|(part, _)| *part == id)) {
            self.inspected = None;
        }
        self.show_inner(ctx, parts.len(), parts);
    }

    fn show_inner(&mut self, ctx: &egui::Context, shown: usize, parts: &[(BodyId, String)]) {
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
                if self.geometry_unavailable && self.active(shown) {
                    ui.label("Could not lay out all shown geometry; preview remains assembled.");
                }
                if shown < 2 {
                    ui.label("Show at least two separate bodies.");
                }
                ui.label("Spread direction");
                ui.horizontal_wrapped(|ui| {
                    for (direction, label) in [(Direction::Radial, "Radial"), (Direction::X, "X axis"), (Direction::Y, "Y axis"), (Direction::Z, "Z axis")] {
                        ui.selectable_value(&mut self.direction, direction, label);
                    }
                });
                if self.direction != Direction::Radial {
                    ui.weak("Full spread separates the bounds along this axis. This does not check an assembly path.");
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
                if !parts.is_empty() {
                    ui.separator();
                    ui.label("Assembly parts (read-only)");
                    ui.weak("Click a part here or in the preview to identify it.");
                    let enabled = self.active(shown) && !self.geometry_unavailable;
                    if !enabled { self.inspected = None; }
                    ui.add_enabled_ui(enabled, |ui| {
                        egui::ScrollArea::vertical().max_height(170.).show(ui, |ui| {
                            for (i, (id, name)) in parts.iter().enumerate() {
                                if ui.selectable_label(self.inspected == Some(*id), format!("{}. {name}", i + 1)).clicked() {
                                    self.inspected = Some(*id);
                                }
                            }
                        });
                    });
                    if ui.add_enabled(self.inspected.is_some(), egui::Button::new("Clear identification")).clicked() {
                        self.inspected = None;
                    }
                }
            });
        self.open = open;
        if !open { self.inspected = None; }
    }

    pub fn geometry_unavailable(&self) -> bool {
        self.geometry_unavailable
    }

    pub fn layout(&mut self, shown: &[(BodyId, Body)], engine: &impl Plop, meshes: &mut DisplayMeshes) -> Layout<BodyId> {
        self.geometry_unavailable = false;
        if !self.active(shown.len()) {
            self.inspected = None;
            return Layout::default();
        }
        // Use the provider and the exact cached display mesh used by the
        // viewport. A prepared template mesh needs no new solid evaluation;
        // changing spread does not walk its vertices again. Unlike Shown's
        // analytic fallback, a failed evaluation cannot define a true layout.
        let parts = shown.iter().map(|(id, body)| {
            let mesh = engine.mesh(body).ok()?;
            let (low, high) = meshes.get(mesh).bounds()?;
            Some((*id, low, high))
        }).collect::<Option<Vec<_>>>();
        let Some(parts) = parts else {
            self.geometry_unavailable = true;
            self.inspected = None;
            return Layout::default();
        };
        let layout = match self.direction.axis() {
            Some(axis) => Layout::along_axis(parts, self.amount, axis),
            None => Layout::new(parts.into_iter(), self.amount),
        };
        self.geometry_unavailable = layout.bounds.is_none();
        if self.geometry_unavailable { self.inspected = None; }
        layout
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

    /// A single-axis view: sort by actual centre, retaining the document's
    /// order for equal centres. Build a full spread with a modest gap between
    /// projected intervals, then interpolate every offset by the slider.
    /// This is not a collision-checked removal path through the assembly.
    fn along_axis(mut parts: Vec<(Id, DVec3, DVec3)>, amount: f64, axis: usize) -> Self {
        if parts.len() < 2 || !(amount > 0. && amount.is_finite()) || axis >= 3 {
            return Self::default();
        }
        let (low, high) = parts.iter().fold(
            (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)),
            |(low, high), (_, a, b)| (low.min(*a), high.max(*b)),
        );
        let span = high[axis] - low[axis];
        if !span.is_finite() || span < 0. {
            return Self::default();
        }
        let gap = (span * 0.07).clamp(1., 20.);
        let centre = |p: &(Id, DVec3, DVec3)| p.1[axis] * 0.5 + p.2[axis] * 0.5;
        parts.sort_by(|a, b| centre(a).partial_cmp(&centre(b)).unwrap_or(std::cmp::Ordering::Equal));
        let mut shifts = vec![0.; parts.len()];
        for i in 1..parts.len() {
            let overlap = (parts[i - 1].2[axis] - parts[i].1[axis]).max(0.);
            shifts[i] = shifts[i - 1] + overlap + gap;
            if !shifts[i].is_finite() {
                return Self::default();
            }
        }
        let middle = 0.5 * shifts.last().unwrap();
        let mut outer = (low, high);
        let mut offsets = HashMap::with_capacity(parts.len());
        for ((id, a, b), shift) in parts.into_iter().zip(shifts) {
            let mut offset = DVec3::ZERO;
            offset[axis] = (shift - middle) * amount.min(1.);
            if !offset.is_finite() || !(a + offset).is_finite() || !(b + offset).is_finite() {
                return Self::default();
            }
            outer.0 = outer.0.min(a + offset);
            outer.1 = outer.1.max(b + offset);
            offsets.insert(id, offset);
        }
        Self { offsets, bounds: Some(outer) }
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
        use crate::engine_setting::Kernel;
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
        let centre = [10., 0., 0.];
        let before = view.project(centre);
        for engine in [Engine::Occt, Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            assert!(doc.bodies().iter().all(|body| cad_plop::Plop::mesh(&kernel, body).is_ok()));
            let mut meshes = DisplayMeshes::default();
            let mut p = Preview { open: true, amount: 1., ..Default::default() };
            let apart = p.layout(&shown, &kernel, &mut meshes);
            let [a, b] = [apart.offsets[&ids[0]], apart.offsets[&ids[1]]];
            assert!((a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6);
            assert!(a.z < b.z, "off-centre nested pieces must separate");
            assert!(a.x < 0. && b.x < 0.);
            assert!(apart.offsets[&ids[2]].x > 0.);
            assert!((a.z + b.z).abs() < 1e-10);
            p.amount = 0.5;
            let half = p.layout(&shown, &kernel, &mut meshes);
            assert_eq!(half.offsets[&ids[0]] * 2., a);
            assert_eq!(half.offsets[&ids[1]] * 2., b);
            p.amount = 0.;
            let collapsed = p.layout(&shown, &kernel, &mut meshes);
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
    fn layout_uses_actual_additive_mesh_extrema_for_centres_and_fit() {
        use cad_model::{Curve, Document, Feature, Profile};
        use crate::engine_setting::Kernel;
        use cad_plop::{Engine, Plop};
        let points = [[40., 0., 0.], [40., 30., 0.], [40., 30., 20.], [40., 0., 20.]];
        let extended = Body::new([0.; 3], [40., 30., 20.]).unwrap().drawn()
            .with_feature(Feature::Extrude {
                profile: Profile {
                    normal: [1., 0., 0.],
                    curves: (0..4).map(|i| Curve::Line { a: points[i], b: points[(i + 1) % 4] }).collect(),
                }, distance: 100.,
            }).unwrap();
        let other = Body::new([100., 50., 0.], [10., 10., 20.]).unwrap();
        let hidden = Body::new([500., 0., 0.], [10.; 3]).unwrap();
        let mut doc = Document::from_bodies(vec![extended, other, hidden]);
        let ids: Vec<_> = doc.ids().collect();
        let mut info = doc.body_info(ids[2]);
        info.visible = false;
        doc.set_body_info(ids[2], info);
        let before = (doc.bodies().to_vec(), doc.history_depth());
        let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).filter(|(id, _)| doc.is_body_shown(*id)).collect();
        for engine in [Engine::Occt, Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let actual = kernel.mesh(&shown[0].1).unwrap();
            assert_eq!(actual.vertices.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max), 140.);
            assert_eq!(shown[0].1.bounds().1[0], 40.);
            let mut preview = Preview { open: true, amount: 1., ..Default::default() };
            let mut display = DisplayMeshes::default();
            let layout = preview.layout(&shown, &kernel, &mut display);
            assert!(layout.offsets[&ids[0]].x.abs() < 1e-6, "{engine:?}: extended shape was incorrectly centred at proxy bounds: {:?}", layout.offsets);
            assert!((layout.offsets[&ids[1]].x - 19.25).abs() < 1e-6);
            assert!(!layout.offsets.contains_key(&ids[2]));
            let (low, high) = layout.bounds.unwrap();
            assert!((high.x - 140.).abs() < 1e-6);
            let bounds_view = layout.fit(View::new(&shown.iter().map(|(_, body)| body.clone()).collect::<Vec<_>>(), &crate::camera::Camera::default(), 1.5));
            for (id, body) in &shown {
                for &point in &kernel.mesh(body).unwrap().vertices {
                    let p = DVec3::from_array(point) + layout.offsets[id];
                    assert!(p.cmpge(low - DVec3::splat(1e-8)).all() && p.cmple(high + DVec3::splat(1e-8)).all());
                    let clip = layout.body_view(bounds_view, *id).project(point);
                    assert!(clip[0].abs() <= 1. && clip[1].abs() <= 1. && (0.0..=1.0).contains(&clip[2]), "{engine:?} clipped {p:?}: {clip:?}");
                }
            }
        }
        assert_eq!((doc.bodies().to_vec(), doc.history_depth()), before);
    }

    #[test]
    fn prepared_meshes_stay_warm_and_invalid_visible_bodies_pause_explosion() {
        use cad_model::{Curve, Feature, Profile, Document};
        use crate::engine_setting::Kernel;
        use cad_plop::{Engine, Shown};
        use crate::{camera::{self, Camera}, template_meshes::TemplateMeshes};
        use std::rc::Rc;
        let left = Body::new([0.; 3], [10.; 3]).unwrap();
        let right = Body::imported_mesh([[[20., 0., 0.], [30., 0., 0.], [30., 10., 0.]]]).unwrap();
        let bad = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap().with_feature(Feature::Extrude {
            profile: Profile { normal: [0., 0., 1.], curves: vec![Curve::Circle { centre: [100., 100., 8.], normal: [0., 0., 1.], radius: 2. }] }, distance: 5.,
        }).unwrap();
        let doc = Document::from_bodies(vec![left, right]);
        let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        for engine in [Engine::Occt, Engine::Plop] {
            let worker = Kernel::with_engine(engine);
            let mut prepared = TemplateMeshes::default();
            prepared.install(doc.bodies().iter().map(|body| (body.clone(), (*worker.mesh(body).unwrap()).clone())).collect());
            let kernel = Kernel::with_engine(engine);
            let provider = prepared.with_kernel(&kernel);
            let mut display = DisplayMeshes::default();
            let mut p = Preview { open: true, amount: 1., ..Default::default() };
            let first = p.layout(&shown, &provider, &mut display);
            assert!(!p.geometry_unavailable());
            assert!(first.offsets[&doc.id_at(1).unwrap()].x > 0.);
            let mesh = display.get(provider.mesh(&shown[0].1).unwrap());
            p.amount = 0.5;
            let half = p.layout(&shown, &provider, &mut display);
            let rendered = camera::project_scene_styled(
                doc.ids().zip(doc.bodies()), &Shown(&provider), &mut display,
                |id| half.body_view(half.fit(view), id), &[], None, false,
            );
            assert!(Rc::ptr_eq(&mesh, &rendered.bodies[0].mesh));
            assert_eq!(kernel.cached_shapes(), 0, "{engine:?} rebuilt prepared solid");
            assert_eq!(half.offsets[&doc.id_at(1).unwrap()] * 2., first.offsets[&doc.id_at(1).unwrap()]);
            assert!(kernel.mesh(&bad).is_err());
            let mut bad_shown = shown.clone();
            bad_shown[1].1 = bad.clone();
            p.inspected = doc.id_at(0);
            let invalid = p.layout(&bad_shown, &provider, &mut display);
            assert_eq!(p.inspected(), None);
            assert!(p.geometry_unavailable());
            assert!(invalid.offsets.is_empty() && invalid.bounds.is_none());
            let ctx = egui::Context::default();
            let output = ctx.run(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))), ..Default::default() }, |ctx| p.show(ctx, 2));
            fn notice(shape: &egui::Shape) -> bool {
                match shape {
                    egui::Shape::Text(text) => text.galley.job.text.contains("preview remains assembled"),
                    egui::Shape::Vec(shapes) => shapes.iter().any(notice),
                    _ => false,
                }
            }
            // A newly shown egui Window may delay its content until next frame.
            let second = ctx.run(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))), ..Default::default() }, |ctx| p.show(ctx, 2));
            assert!(output.shapes.iter().chain(second.shapes.iter()).any(|shape| notice(&shape.shape)));
            assert_eq!(p.layout(&shown, &provider, &mut display).offsets, half.offsets);
            assert!(!p.geometry_unavailable());
        }
        assert_eq!(doc.history_depth(), 0);
    }

    #[test]
    fn axial_explosion_fully_separates_real_gridhaus_drawer_without_editing_it() {
        use crate::{camera::{self, Camera}, template_meshes::{self, TemplateMeshes}};
        use crate::engine_setting::Kernel;
        use cad_plop::{Engine, Shown};
        let path = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../templates/gridhaus-drawer.cadscene"));
        for engine in [Engine::Occt, Engine::Plop] {
            let (doc, prepared) = template_meshes::prepare_scene(path, engine).unwrap();
            let before = (doc.bodies().to_vec(), doc.history_depth(), doc.params().to_vec());
            assert_eq!(doc.bodies().len(), 2);
            let mut cache = TemplateMeshes::default();
            cache.install(prepared);
            let kernel = Kernel::with_engine(engine);
            let provider = cache.with_kernel(&kernel);
            let mut display = DisplayMeshes::default();
            let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
            let actual: Vec<_> = shown.iter().map(|(id, body)| {
                let (low, high) = display.get(provider.mesh(body).unwrap()).bounds().unwrap();
                (*id, low, high)
            }).collect();
            assert!(actual[0].1.y < actual[1].2.y && actual[1].1.y < actual[0].2.y, "test requires nested drawer");
            let mut p = Preview { open: true, amount: 1., ..Default::default() };
            assert_eq!(p.direction, Direction::Radial);
            let radial = p.layout(&shown, &provider, &mut display);
            let ctx = egui::Context::default();
            let parts: Vec<_> = doc.ids().map(|id| (id, doc.body_info(id).name)).collect();
            let frame = |p: &mut Preview, events| ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 700.))), events, ..Default::default()
            }, |ctx| p.show_parts(ctx, &parts));
            fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                    _ => None,
                }
            }
            let click = |p: &mut Preview, label: &str| {
                frame(p, vec![]);
                let out = frame(p, vec![]);
                let pos = out.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap();
                let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
                frame(p, vec![egui::Event::PointerMoved(pos), press(true)]);
                frame(p, vec![press(false)]);
            };
            click(&mut p, "Y axis");
            assert_eq!(p.direction, Direction::Y);
            let axial = p.layout(&shown, &provider, &mut display);
            let view = axial.fit(View::new(doc.bodies(), &Camera::default(), 1.5));
            let projected = camera::project_scene_styled(doc.ids().zip(doc.bodies()), &Shown(&provider), &mut display,
                |id| axial.body_view(view, id), &[], None, false);
            assert_eq!(projected.bodies.len(), 2);
            click(&mut p, "1. GRIDHAUS carcass");
            assert_eq!(p.inspected(), Some(parts[0].0));
            for ((id, body), drawn) in shown.iter().zip(&projected.bodies) {
                let mesh = provider.mesh(body).unwrap();
                let clip = mesh.triangles.iter().find_map(|t| {
                    let [a,b,c] = t.map(|i| DVec3::from_array(mesh.vertices[i]));
                    let p = drawn.view.project(((a+b+c)/3.).to_array());
                    let clip = [p[0],p[1]];
                    crate::camera::frontmost_face(&projected, clip).filter(|((hit,_),_)| hit == id).map(|_| clip)
                }).expect("actual exploded body has visible surface");
                let prior = p.inspected();
                p.inspect_pick(&projected, clip, false); // stale or drag release
                assert_eq!(p.inspected(), prior);
                p.inspect_pick(&projected, clip, true);
                assert_eq!(p.inspected(), Some(*id));
            }
            click(&mut p, "2. GRIDHAUS drawer 1");
            assert_eq!(p.inspected(), Some(parts[1].0));
            let hidden = ctx.run(egui::RawInput::default(), |ctx| p.show_parts(ctx, &parts[..1]));
            let _ = hidden;
            assert_eq!(p.inspected(), None);
            let spans: Vec<_> = actual.iter().map(|(id, lo, hi)| {
                let offset = axial.offsets[id];
                assert_eq!([offset.x, offset.z], [0., 0.]);
                (lo.y + offset.y, hi.y + offset.y)
            }).collect();
            assert!(spans[0].1 < spans[1].0 || spans[1].1 < spans[0].0, "{engine:?} {spans:?}");
            let gap = (spans[0].0 - spans[1].1).max(spans[1].0 - spans[0].1);
            assert!(gap >= 1. - 1e-6, "{engine:?} gap={gap}");
            for ((id, body), drawn) in shown.iter().zip(&projected.bodies) {
                assert_eq!(*id, drawn.id);
                for point in &provider.mesh(body).unwrap().vertices {
                    let clip = drawn.view.project(*point);
                    assert!(clip[0].abs() <= 1. && clip[1].abs() <= 1. && (0.0..=1.0).contains(&clip[2]), "{engine:?} {clip:?}");
                }
            }
            p.amount = 0.5;
            let half = p.layout(&shown, &provider, &mut display);
            for (id, offset) in &axial.offsets { assert_eq!(half.offsets[id] * 2., *offset); }
            p.amount = 1.;
            click(&mut p, "Radial");
            assert_eq!(p.direction, Direction::Radial);
            assert_eq!(p.layout(&shown, &provider, &mut display).offsets, radial.offsets);
            assert_eq!(kernel.cached_shapes(), 0);
            assert_eq!((doc.bodies().to_vec(), doc.history_depth(), doc.params().to_vec()), before);
        }
    }

    #[test]
    fn axial_spread_orders_modular_stack_on_all_axes_and_keeps_ties_deterministic() {
        use cad_model::Document;
        use crate::engine_setting::Kernel;
        use cad_plop::Engine;
        let doc = Document::from_bodies((0..3).map(|i| Body::new([0., 0., 200. * i as f64], [120., 80., 200.]).unwrap()).collect());
        let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        for engine in [Engine::Occt, Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut display = DisplayMeshes::default();
            let actual: Vec<_> = shown.iter().map(|(id, body)| {
                let (low, high) = display.get(kernel.mesh(body).unwrap()).bounds().unwrap();
                (*id, low, high)
            }).collect();
            for direction in [Direction::X, Direction::Y, Direction::Z] {
                let axis = direction.axis().unwrap();
                let mut p = Preview { open: true, amount: 1., direction, ..Default::default() };
                let layout = p.layout(&shown, &kernel, &mut display);
                let mut previous_high = f64::NEG_INFINITY;
                for (id, low, high) in &actual {
                    let offset = layout.offsets[id];
                    for other in (0..3).filter(|&other| other != axis) { assert_eq!(offset[other], 0.); }
                    assert!(low[axis] + offset[axis] > previous_high);
                    previous_high = high[axis] + offset[axis];
                }
                let first = shown[0].0; let last = shown[2].0;
                assert_eq!(layout.offsets[&first][axis], -layout.offsets[&last][axis]);
                assert_eq!(layout.offsets, p.layout(&shown, &kernel, &mut display).offsets);
                p.amount = 0.;
                assert!(p.layout(&shown, &kernel, &mut display).offsets.is_empty());
            }
        }
    }

    #[test]
    fn exploded_read_only_pick_respects_actual_occlusion_and_ignores_drag() {
        use cad_model::Document;
        use crate::engine_setting::Kernel;
        use cad_plop::{Engine, Shown};
        use crate::camera::{self, Camera};
        let doc = Document::from_bodies(vec![Body::new([0.;3], [10.;3]).unwrap(), Body::new([0.,0.,20.], [10.;3]).unwrap()]);
        let ids: Vec<_> = doc.ids().collect();
        let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let camera = Camera { yaw: 0., pitch: std::f32::consts::FRAC_PI_2, perspective: false, ..Default::default() };
        for engine in [Engine::Occt, Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut meshes = DisplayMeshes::default();
            let mut p = Preview { open: true, amount: 1., direction: Direction::Z, ..Default::default() };
            let layout = p.layout(&shown, &kernel, &mut meshes);
            let view = layout.fit(View::new(doc.bodies(), &camera, 1.5));
            let mut projected = camera::project_scene_styled(doc.ids().zip(doc.bodies()), &Shown(&kernel), &mut meshes,
                |id| layout.body_view(view,id), &[], None, false);
            let point = projected.bodies[0].view.project([5.,5.,5.]);
            projected.locked.insert(ids[1]);
            p.inspect_pick(&projected, [point[0],point[1]], false);
            assert_eq!(p.inspected(), None);
            p.inspect_pick(&projected, [point[0],point[1]], true);
            assert_eq!(p.inspected(), Some(ids[1]), "frontmost locked visible part is identified without editing");
            p.inspect_pick(&projected, [0.99,0.99], true);
            assert_eq!(p.inspected(), None);
        }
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
