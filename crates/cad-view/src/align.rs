//! Align and distribute selected bodies, like Figma's align buttons: line up
//! their left sides, centres or right sides on an axis, or space them evenly.
//! Sizes come from each body's real shape (its mesh), so fillets and drafts
//! count. One click is one undo step.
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
    message: Option<Result<String, String>>,
}

impl Panel {
    /// Buttons for the selected bodies (`ids[0]` is the first picked).
    /// Returns true when bodies moved.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &dyn Plop,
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
        let mut moved = false;
        if let Some((axis, edge)) = action {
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
    use cad_occt::OcctKernel;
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
    fn aligning_real_bodies_is_one_named_undo_step() {
        let kernel = OcctKernel::default();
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
