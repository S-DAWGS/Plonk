//! Align and distribute selected bodies, like Figma's align buttons: line up
//! their left sides, centres or right sides on an axis, or space them evenly.
//! Sizes come from each body's real shape (its mesh), so fillets and drafts
//! count. One click is one undo step.
use crate::engine_setting::Kernel;
use cad_model::{BodyId, Document, Motion, Tessellator};
use cad_plop::{Plop, Shown};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Low,
    Middle,
    High,
}

/// What the bodies line up with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reference {
    /// The first body picked stays put; the others move to it.
    #[default]
    FirstPicked,
    /// The box around all of them (Figma's way).
    Selection,
}

type Bounds = ([f64; 3], [f64; 3]);

fn at(b: Bounds, axis: usize, edge: Edge) -> f64 {
    match edge {
        Edge::Low => b.0[axis],
        Edge::High => b.1[axis],
        Edge::Middle => 0.5 * (b.0[axis] + b.1[axis]),
    }
}

/// How far each body moves along `axis` to line up `edge`.
pub fn align_shifts(boxes: &[Bounds], axis: usize, edge: Edge, reference: Reference) -> Vec<f64> {
    let Some(&first) = boxes.first() else {
        return Vec::new();
    };
    let target = match reference {
        Reference::FirstPicked => at(first, axis, edge),
        Reference::Selection => {
            let low = boxes.iter().map(|b| b.0[axis]).fold(f64::INFINITY, f64::min);
            let high = boxes
                .iter()
                .map(|b| b.1[axis])
                .fold(f64::NEG_INFINITY, f64::max);
            at(([low; 3], [high; 3]), axis, edge)
        }
    };
    boxes.iter().map(|&b| target - at(b, axis, edge)).collect()
}

/// How far each body moves along `axis` so the gaps between them are equal.
/// The two outermost bodies stay put.
pub fn distribute_shifts(boxes: &[Bounds], axis: usize) -> Vec<f64> {
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|&a, &b| {
        at(boxes[a], axis, Edge::Middle).total_cmp(&at(boxes[b], axis, Edge::Middle))
    });
    let mut shifts = vec![0.; boxes.len()];
    if boxes.len() < 3 {
        return shifts;
    }
    let size = |i: usize| boxes[i].1[axis] - boxes[i].0[axis];
    let start = boxes[order[0]].1[axis];
    let end = boxes[*order.last().unwrap()].0[axis];
    let inner: f64 = order[1..order.len() - 1].iter().map(|&i| size(i)).sum();
    let gap = (end - start - inner) / (order.len() - 1) as f64;
    let mut cursor = start + gap;
    for &i in &order[1..order.len() - 1] {
        shifts[i] = cursor - boxes[i].0[axis];
        cursor += size(i) + gap;
    }
    shifts
}

const MAX_GAP_MM: f64 = 10_000.;

/// Space each consecutive pair of axis-aligned bounds by an explicit gap,
/// keeping the first-picked body and the existing spatial order. This is an
/// axis measurement, not a collision check or a print-bed packing algorithm.
fn exact_gap_shifts(boxes: &[Bounds], axis: usize, gap: f64) -> Result<(Vec<f64>, Vec<usize>), String> {
    if boxes.len() < 2 || axis >= 3 || !gap.is_finite() || !(0. ..=MAX_GAP_MM).contains(&gap) {
        return Err("Select at least two bodies and a gap from 0 to 10000 mm.".into());
    }
    if boxes.iter().any(|(low, high)| (0..3).any(|i| {
        !low[i].is_finite() || !high[i].is_finite() || !((high[i] - low[i]).is_finite()) || high[i] <= low[i]
    })) {
        return Err("One body does not have valid measured bounds.".into());
    }
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    // Taking half of each endpoint avoids overflowing the midpoint sum.
    let midpoint = |i: usize| boxes[i].0[axis] * 0.5 + boxes[i].1[axis] * 0.5;
    order.sort_by(|&a, &b| midpoint(a).total_cmp(&midpoint(b)));
    let anchor = order.iter().position(|&i| i == 0).expect("first picked");
    let mut shifts = vec![0.; boxes.len()];
    let width = |i: usize| boxes[i].1[axis] - boxes[i].0[axis];
    let mut next_low = boxes[0].0[axis];
    for &i in order[..anchor].iter().rev() {
        let target_high = next_low - gap;
        shifts[i] = target_high - boxes[i].1[axis];
        next_low = target_high - width(i);
    }
    let mut previous_high = boxes[0].1[axis];
    for &i in &order[anchor + 1..] {
        let target_low = previous_high + gap;
        shifts[i] = target_low - boxes[i].0[axis];
        previous_high = target_low + width(i);
    }
    if shifts.iter().enumerate().any(|(i, shift)| {
        !shift.is_finite() || !(boxes[i].0[axis] + shift).is_finite() || !(boxes[i].1[axis] + shift).is_finite()
    }) {
        return Err("This spacing moves a body outside finite coordinates.".into());
    }
    Ok((shifts, order))
}

fn space_by_gap(doc: &mut Document, kernel: &Kernel, ids: &[BodyId], axis: usize, gap: f64) -> Result<String, String> {
    // Unlike basic align, exact spacing cannot silently pin or skip a locked
    // body: doing so would no longer guarantee the requested axis gap.
    let mut unique = std::collections::HashSet::new();
    let mut boxes = Vec::with_capacity(ids.len());
    for &id in ids {
        let body = doc.bodies().get(doc.index_of(id).ok_or("A body is gone")?).ok_or("A body is gone")?;
        let name = doc.body_info(id).name;
        if !unique.insert(id) || !doc.is_body_shown(id) || doc.is_body_locked(id) || crate::board::is_board_piece(doc, id) {
            return Err(format!("{name}: exact spacing needs distinct, visible, unlocked bodies outside the circuit board."));
        }
        // No shared_mesh analytic fallback: a result claiming an exact gap
        // must be based on the evaluated world-coordinate geometry.
        let evaluated = kernel.evaluate(body);
        let solid = evaluated.as_ref().as_ref().map_err(|e| format!("{name}: {e}"))?;
        if !solid.facts.valid {
            return Err(format!("{name}: exact spacing needs valid geometry."));
        }
        boxes.push((solid.facts.lower, solid.facts.upper));
    }
    let (shifts, order) = exact_gap_shifts(&boxes, axis, gap)?;
    // Construct every translation before committing any. Validate that the
    // translated evaluated bounds still realize the requested positions.
    let mut changes = Vec::new();
    let mut actual_boxes = boxes.clone();
    for (i, &id) in ids.iter().enumerate() {
        let shift = shifts[i];
        if shift.abs() < 1e-9 { continue; }
        let mut by = [0.; 3];
        by[axis] = shift;
        let after = doc.bodies()[doc.index_of(id).ok_or("A body is gone")?].moved(&Motion::translation(by))?;
        let evaluated = kernel.evaluate(&after);
        let solid = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
        if !solid.facts.valid || (0..3).any(|k| {
            let expected_low = boxes[i].0[k] + by[k];
            let expected_high = boxes[i].1[k] + by[k];
            !solid.facts.lower[k].is_finite() || !solid.facts.upper[k].is_finite()
                || (solid.facts.lower[k] - expected_low).abs() > 1e-5
                || (solid.facts.upper[k] - expected_high).abs() > 1e-5
        }) {
            return Err(format!("{}: could not preserve its measured bounds while moving.", doc.body_info(id).name));
        }
        actual_boxes[i] = (solid.facts.lower, solid.facts.upper);
        changes.push((id, after));
    }
    if order.windows(2).any(|pair| {
        let measured = actual_boxes[pair[1]].0[axis] - actual_boxes[pair[0]].1[axis];
        !measured.is_finite() || (measured - gap).abs() > 1e-5
    }) {
        return Err("Could not realize the requested gap at these coordinates.".into());
    }
    if changes.is_empty() { return Ok("Already spaced by that gap".into()); }
    let moved = changes.len();
    doc.modify_all(changes)?;
    doc.name_last_step(format!("Space by {:.3} mm on {}", gap, AXES[axis]));
    Ok(format!("Spaced by {:.3} mm on {} · moved {moved} bod{}", gap, AXES[axis], if moved == 1 { "y" } else { "ies" }))
}

/// A body's real extent, from its mesh (falls back to its own bounds).
fn bounds(doc: &Document, kernel: &dyn Plop, id: BodyId) -> Option<Bounds> {
    let body = &doc.bodies()[doc.index_of(id)?];
    let mesh = Shown(kernel).shared_mesh(body);
    if mesh.vertices.is_empty() {
        return Some(body.bounds());
    }
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for v in &mesh.vertices {
        for i in 0..3 {
            low[i] = low[i].min(v[i]);
            high[i] = high[i].max(v[i]);
        }
    }
    Some((low, high))
}

/// Move `ids` by `shifts` along `axis` as one undo step named `what`.
fn apply(
    doc: &mut Document,
    ids: &[BodyId],
    axis: usize,
    shifts: &[f64],
    what: &str,
) -> Result<String, String> {
    let mut changes = Vec::new();
    for (&id, &shift) in ids.iter().zip(shifts) {
        if shift.abs() < 1e-9 {
            continue;
        }
        let mut by = [0.; 3];
        by[axis] = shift;
        let body = &doc.bodies()[doc.index_of(id).ok_or("A body is gone")?];
        changes.push((id, body.moved(&Motion::translation(by))?));
    }
    if changes.is_empty() {
        return Ok("Already lined up".into());
    }
    let moved = changes.len();
    doc.modify_all(changes)?;
    doc.name_last_step(what);
    Ok(format!(
        "{what} · moved {moved} bod{}",
        if moved == 1 { "y" } else { "ies" }
    ))
}

pub const AXES: [&str; 3] = ["X", "Y", "Z"];
/// Button names per axis: low, middle, high.
const NAMES: [[&str; 3]; 3] = [
    ["Left", "Centre", "Right"],
    ["Front", "Middle", "Back"],
    ["Bottom", "Middle", "Top"],
];

#[derive(Default)]
pub struct Panel {
    pub reference: Reference,
    gap_mm: f64,
    message: Option<Result<String, String>>,
}

impl Panel {
    /// Buttons for the selected bodies (`ids[0]` is the first picked).
    /// Returns true when bodies moved.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &crate::engine_setting::Kernel,
        ids: &[BodyId],
    ) -> bool {
        // Circuit board pieces move with their board, and locked bodies not at all.
        let movable: Vec<BodyId> = ids
            .iter()
            .copied()
            .filter(|&id| !doc.is_body_locked(id) && !crate::board::is_board_piece(doc, id))
            .collect();
        crate::units::section_header(ui, &format!("Align {} bodies", ids.len()));
        if movable.len() < ids.len() {
            ui.weak(format!(
                "{} can't move (locked or part of the circuit board).",
                ids.len() - movable.len()
            ));
        }
        ui.horizontal(|ui| {
            ui.label("To");
            ui.selectable_value(&mut self.reference, Reference::FirstPicked, "First picked")
                .on_hover_text(format!(
                    "{} stays put, the others line up with it",
                    doc.body_info(ids[0]).name
                ));
            ui.selectable_value(&mut self.reference, Reference::Selection, "All of them")
                .on_hover_text("Line up with the box around all of them");
        });
        let mut action = None;
        egui::Grid::new("align-grid").num_columns(4).spacing([4., 4.]).show(ui, |ui| {
            for axis in 0..3 {
                ui.label(AXES[axis]);
                for (k, edge) in [Edge::Low, Edge::Middle, Edge::High].into_iter().enumerate() {
                    if ui
                        .add(egui::Button::new(NAMES[axis][k]).wrap(false).min_size(egui::vec2(52., 0.)))
                        .on_hover_text(format!("Line up their {} on {}", NAMES[axis][k].to_lowercase(), AXES[axis]))
                        .clicked()
                    {
                        action = Some((axis, Some(edge)));
                    }
                }
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Space evenly");
            for (axis, name) in AXES.iter().enumerate().take(3) {
                if ui
                    .add_enabled(ids.len() >= 3, egui::Button::new(*name))
                    .on_hover_text("Equal gaps between them; the two outer ones stay put")
                    .on_disabled_hover_text("Select at least three bodies")
                    .clicked()
                {
                    action = Some((axis, None));
                }
            }
        });
        let mut gap_axis = None;
        ui.horizontal_wrapped(|ui| {
            ui.label("Space by gap");
            ui.add(egui::DragValue::new(&mut self.gap_mm).clamp_range(0. ..=MAX_GAP_MM).speed(0.1).fixed_decimals(2).suffix(" mm"));
            for (axis, name) in AXES.into_iter().enumerate() {
                if ui.button(name).on_hover_text("Keep the first picked body fixed; preserve spatial order and set the gap along this axis.").clicked() {
                    gap_axis = Some(axis);
                }
            }
        });
        ui.weak("Axis spacing only; does not check collisions or arrange a print bed.");
        let mut moved = false;
        if let Some(axis) = gap_axis {
            let before = doc.history_depth();
            self.message = Some(space_by_gap(doc, kernel, ids, axis, self.gap_mm));
            moved = doc.history_depth() > before;
        } else if let Some((axis, edge)) = action {
            let all: Option<Vec<Bounds>> = ids.iter().map(|&id| bounds(doc, kernel, id)).collect();
            self.message = Some(match all {
                None => Err("A body is gone".into()),
                Some(boxes) => {
                    let (shifts, what) = match edge {
                        Some(edge) => (
                            align_shifts(&boxes, axis, edge, self.reference),
                            format!("Align {} on {}", NAMES[axis][edge as usize].to_lowercase(), AXES[axis]),
                        ),
                        None => (distribute_shifts(&boxes, axis), format!("Space evenly on {}", AXES[axis])),
                    };
                    // Bodies that can't move keep their place.
                    let shifts: Vec<f64> = ids
                        .iter()
                        .zip(shifts)
                        .map(|(id, s)| if movable.contains(id) { s } else { 0. })
                        .collect();
                    let before = doc.history_depth();
                    let result = apply(doc, ids, axis, &shifts, &what);
                    moved = doc.history_depth() > before;
                    result
                }
            });
        }
        match &self.message {
            Some(Ok(text)) => {
                ui.weak(text);
            }
            Some(Err(text)) => {
                ui.colored_label(egui::Color32::LIGHT_RED, text);
            }
            None => {}
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Body;

    fn b(low: [f64; 3], size: [f64; 3]) -> Bounds {
        (low, std::array::from_fn(|i| low[i] + size[i]))
    }

    #[test]
    fn centres_and_edges_line_up() {
        let boxes = [b([0.; 3], [10.; 3]), b([30., 5., 0.], [4.; 3])];
        // Centre on X to the first picked: the small one moves from 32 to 5.
        assert_eq!(align_shifts(&boxes, 0, Edge::Middle, Reference::FirstPicked), [0., -27.]);
        // Right sides to the box around both (34).
        assert_eq!(align_shifts(&boxes, 0, Edge::High, Reference::Selection), [24., 0.]);
        assert_eq!(align_shifts(&boxes, 2, Edge::Low, Reference::FirstPicked), [0., 0.]);
    }

    #[test]
    fn spacing_evenly_makes_equal_gaps() {
        let boxes = [b([0.; 3], [10.; 3]), b([12., 0., 0.], [5.; 3]), b([50., 0., 0.], [10.; 3])];
        let shifts = distribute_shifts(&boxes, 0);
        // Gaps: (50 − 10 − 5) / 2 = 17.5, so the middle one starts at 27.5.
        assert_eq!(shifts, [0., 15.5, 0.]);
    }

    #[test]
    fn exact_spacing_keeps_first_pick_fixed_in_middle_with_different_part_extents() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            for axis in 0..3 {
                for gap in [0., 2.5] {
                    let body = |coordinate: f64, span: f64| {
                        let mut origin = [5.; 3]; origin[axis] = coordinate;
                        let mut size = [10.; 3]; size[axis] = span;
                        Body::new(origin, size).unwrap()
                    };
                    let original = vec![body(30., 7.), body(75., 13.), body(-50., 2.), body(-10., 16.), body(90., 12.), body(200., 5.)];
                    let mut doc = Document::from_bodies(original.clone());
                    let all: Vec<_> = doc.ids().collect();
                    let ids = &all[..5];
                    space_by_gap(&mut doc, &kernel, ids, axis, gap).unwrap();
                    assert_eq!(doc.history_depth(), 1);
                    assert_eq!(doc.bodies()[0], original[0]);
                    assert_eq!(doc.bodies()[5], original[5]);
                    let bounds = |index: usize| {
                        let result = kernel.evaluate(&doc.bodies()[index]);
                        let facts = &result.as_ref().as_ref().unwrap().facts;
                        (facts.lower, facts.upper)
                    };
                    for pair in [2, 3, 0, 1, 4].windows(2) {
                        let (a, b) = (bounds(pair[0]), bounds(pair[1]));
                        assert!((b.0[axis] - a.1[axis] - gap).abs() < 1e-6);
                    }
                    assert!(doc.undo());
                    assert_eq!(doc.bodies(), original.as_slice());
                    assert_eq!(doc.steps().1.last().copied(), Some(format!("Space by {:.3} mm on {}", gap, AXES[axis]).as_str()));
                    assert!(doc.redo());
                    assert_eq!(doc.history_depth(), 1);
                    space_by_gap(&mut doc, &kernel, ids, axis, gap).unwrap();
                    assert_eq!(doc.history_depth(), 1);
                }
            }
        }
    }

    #[test]
    fn exact_spacing_uses_extended_solid_bounds_and_refuses_invalid_or_uneditable_parts() {
        use cad_model::{Curve, Feature, Profile};
        let points = [[40., 0., 0.], [40., 30., 0.], [40., 30., 20.], [40., 0., 20.]];
        let source = Body::new([0.; 3], [40., 30., 20.]).unwrap().drawn()
            .with_feature(Feature::Extrude {
                profile: Profile { normal: [1., 0., 0.], curves: (0..4).map(|i| Curve::Line { a: points[i], b: points[(i+1)%4] }).collect() },
                distance: 100.,
            }).unwrap();
        let other = Body::new([220., 0., 0.], [10., 20., 20.]).unwrap();
        let kernel = Kernel::default();
        let mut doc = Document::from_bodies(vec![source.clone(), other.clone()]);
        let ids: Vec<_> = doc.ids().collect();
        space_by_gap(&mut doc, &kernel, &ids, 0, 2.5).unwrap();
        assert!((doc.bodies()[1].origin()[0] - 142.5).abs() < 1e-6);
        assert!(doc.undo());
        let original = doc.bodies().to_vec();
        let mut info = doc.body_info(ids[1]); info.visible = false;
        doc.set_body_info(ids[1], info.clone());
        let before = doc.history_depth();
        assert!(space_by_gap(&mut doc, &kernel, &ids, 0, 1.).is_err());
        assert_eq!(doc.history_depth(), before);
        info.visible = true;
        let layer = doc.add_layer("Locked"); info.layer = layer;
        doc.set_body_info(ids[1], info);
        doc.layer_mut(layer).unwrap().locked = true;
        let before = doc.history_depth();
        assert!(space_by_gap(&mut doc, &kernel, &ids, 0, 1.).is_err());
        assert_eq!(doc.history_depth(), before);
        assert_eq!(doc.bodies(), original.as_slice());
        doc.layer_mut(layer).unwrap().locked = false;
        for (axis, gap) in [(3, 1.), (0, -0.01), (0, f64::NAN), (0, MAX_GAP_MM + 1.)] {
            assert!(space_by_gap(&mut doc, &kernel, &ids, axis, gap).is_err());
        }
        let z = [0., 0., 1.];
        let invalid = other.drawn().with_feature(Feature::Extrude { profile: Profile {
            normal: z, curves: vec![Curve::Circle { centre: [270., 60., 20.], normal: z, radius: 2. }],
        }, distance: 5. }).unwrap();
        doc.modify(ids[1], invalid).unwrap();
        let before = doc.history_depth();
        let bodies = doc.bodies().to_vec();
        assert!(space_by_gap(&mut doc, &kernel, &ids, 0, 2.5).is_err());
        assert_eq!(doc.history_depth(), before);
        assert_eq!(doc.bodies(), bodies.as_slice());
    }

    #[test]
    fn aligning_real_bodies_is_one_named_undo_step() {
        let kernel = crate::test_engine::kernel();
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [10.; 3]).unwrap());
        doc.add(Body::new([30., 7., 2.], [4.; 3]).unwrap());
        doc.add(Body::new([-20., -9., 0.], [6.; 3]).unwrap());
        let ids: Vec<BodyId> = doc.ids().collect();
        let boxes: Vec<Bounds> = ids.iter().map(|&id| bounds(&doc, &kernel, id).unwrap()).collect();
        let shifts = align_shifts(&boxes, 1, Edge::Middle, Reference::FirstPicked);
        let depth = doc.history_depth();
        apply(&mut doc, &ids, 1, &shifts, "Align middle on Y").unwrap();
        assert_eq!(doc.history_depth(), depth + 1);
        assert_eq!(doc.steps().0.last().copied(), Some("Align middle on Y"));
        for &id in &ids {
            let (low, high) = bounds(&doc, &kernel, id).unwrap();
            assert!((0.5 * (low[1] + high[1]) - 5.).abs() < 1e-6);
        }
        doc.undo();
        assert_eq!(bounds(&doc, &kernel, ids[1]).unwrap().0[1], 7.);
    }
}
