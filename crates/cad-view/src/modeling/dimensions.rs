//! Live dimension lines on the model while a tool runs: how far a body moves
//! on each axis, a box's width, depth and height, how far a face is pushed.
//! They're worked out from the tool's current values every frame, so they
//! follow a drag and change as you type in the Tab box.
use super::*;

pub(super) const X_RED: Color32 = Color32::from_rgb(236, 96, 96);
pub(super) const Y_GREEN: Color32 = Color32::from_rgb(112, 204, 112);
pub(super) const Z_BLUE: Color32 = Color32::from_rgb(104, 152, 250);
const NEUTRAL: Color32 = Color32::from_rgb(106, 175, 169);
const AXIS_COLOURS: [Color32; 3] = [X_RED, Y_GREEN, Z_BLUE];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Dimension {
    pub a: Point,
    pub b: Point,
    pub text: String,
    pub colour: Color32,
}

fn dim(a: Point, b: Point, text: String, colour: Color32) -> Dimension {
    Dimension { a, b, text, colour }
}

fn plus(p: Point, axis: usize, by: f64) -> Point {
    let mut q = p;
    q[axis] += by;
    q
}

impl Modeling {
    /// The dimension lines for the running tool, in model space.
    pub(super) fn dimensions(&self, doc: &Document) -> Vec<Dimension> {
        let bounds = |id: BodyId| doc.index_of(id).map(|i| doc.bodies()[i].bounds());
        match &self.tool {
            Tool::Move { id, offset } => {
                let Some((low, high)) = bounds(*id) else {
                    return Vec::new();
                };
                // One leg per axis, chained from the body's centre.
                let mut at: Point = std::array::from_fn(|i| 0.5 * (low[i] + high[i]));
                let mut legs = Vec::new();
                for axis in 0..3 {
                    if offset[axis].abs() > 1e-9 {
                        let to = plus(at, axis, offset[axis]);
                        legs.push(dim(
                            at,
                            to,
                            format!("{} {} mm", AXES[axis], round(offset[axis])),
                            AXIS_COLOURS[axis],
                        ));
                        at = to;
                    }
                }
                legs
            }
            Tool::Corner { start, end } => {
                let r = Rectangle::between(*start, *end);
                box_dimensions(r.base, r.width, r.depth, None)
            }
            Tool::Extrude {
                profile, height, ..
            } => box_dimensions(profile.base, profile.width, profile.depth, Some(*height)),
            Tool::DragFace {
                id,
                axis,
                positive,
                offset,
                ..
            } => {
                let Some((low, high)) = bounds(*id) else {
                    return Vec::new();
                };
                let mut face: Point = std::array::from_fn(|i| 0.5 * (low[i] + high[i]));
                face[*axis] = if *positive { high[*axis] } else { low[*axis] };
                let signed = if *positive { *offset } else { -*offset };
                let size = high[*axis] - low[*axis] + offset;
                vec![dim(
                    face,
                    plus(face, *axis, signed),
                    format!(
                        "{}{} mm → {} {} mm",
                        if *offset >= 0. { "+" } else { "" },
                        round(*offset),
                        ["Width", "Depth", "Height"][*axis],
                        round(size)
                    ),
                    AXIS_COLOURS[*axis],
                )]
            }
            Tool::SketchExtrude { distance, .. } => {
                let Some((profile, _)) = &self.extrude else {
                    return Vec::new();
                };
                let points: Vec<Point> = profile.curves.iter().flat_map(|c| c.samples()).collect();
                if points.is_empty() {
                    return Vec::new();
                }
                let n = points.len() as f64;
                let centre: Point =
                    std::array::from_fn(|i| points.iter().map(|p| p[i]).sum::<f64>() / n);
                let to = std::array::from_fn(|i| centre[i] + profile.normal[i] * distance);
                vec![dim(centre, to, format!("{} mm", round(*distance)), NEUTRAL)]
            }
            _ => Vec::new(),
        }
    }
}

/// Width along X and depth along Y on the base, and height up Z from the
/// far corner (when there is a height yet).
fn box_dimensions(base: Point, width: f64, depth: f64, height: Option<f64>) -> Vec<Dimension> {
    let mut out = Vec::new();
    if width > 1e-9 {
        out.push(dim(base, plus(base, 0, width), format!("{} mm", round(width)), X_RED));
    }
    if depth > 1e-9 {
        out.push(dim(base, plus(base, 1, depth), format!("{} mm", round(depth)), Y_GREEN));
    }
    if let Some(h) = height.filter(|h| h.abs() > 1e-9) {
        let corner = plus(base, 0, width);
        out.push(dim(corner, plus(corner, 2, h), format!("{} mm", round(h)), Z_BLUE));
    }
    out
}

/// Draw dimension lines: the line with end ticks, and its value in a pill
/// beside the middle.
pub(super) fn paint(painter: &egui::Painter, screen: &impl Fn(Point) -> Pos2, dims: &[Dimension]) {
    let mut placed: Vec<egui::Rect> = Vec::new();
    for d in dims {
        let (a, b) = (screen(d.a), screen(d.b));
        let along = b - a;
        let length = along.length();
        let stroke = Stroke::new(1.8, d.colour);
        let side = if length > 0.5 {
            egui::vec2(-along.y, along.x) / length
        } else {
            egui::vec2(0., -1.)
        };
        if length > 0.5 {
            painter.line_segment([a, b], stroke);
            for end in [a, b] {
                painter.line_segment([end - side * 6., end + side * 6.], stroke);
            }
        }
        let galley =
            painter.layout_no_wrap(d.text.clone(), egui::FontId::monospace(12.), Color32::WHITE);
        let centre = a + along * 0.5 + side * (10. + galley.size().y * 0.5);
        let mut rect = egui::Rect::from_center_size(centre, galley.size() + egui::vec2(10., 4.));
        // Never on top of another label: step it further out until clear.
        let step = side * (rect.height() + 4.);
        for _ in 0..8 {
            if !placed.iter().any(|r| r.expand(2.).intersects(rect)) {
                break;
            }
            rect = rect.translate(step);
        }
        placed.push(rect);
        painter.rect(rect, 4., Color32::from_rgb(25, 34, 43), stroke);
        painter.galley(rect.min + egui::vec2(5., 2.), galley, Color32::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_shows_one_coloured_leg_per_axis_that_moves() {
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap());
        let id = doc.id_at(0).unwrap();
        let mut model = Modeling::default();
        model.move_body(Some(id));
        assert!(model.dimensions(&doc).is_empty(), "nothing moved yet");
        if let Tool::Move { offset, .. } = &mut model.tool {
            *offset = [7.25, 0., -2.];
        }
        let dims = model.dimensions(&doc);
        assert_eq!(dims.len(), 2);
        assert_eq!(dims[0].text, "X 7.25 mm");
        assert_eq!(dims[0].a, [10., 5., 4.]);
        assert_eq!(dims[0].b, [17.25, 5., 4.]);
        assert_eq!(dims[1].text, "Z -2 mm");
        assert_eq!(dims[1].a, dims[0].b, "the legs chain");
        assert_eq!(dims[1].colour, Z_BLUE);
    }

    #[test]
    fn a_box_being_drawn_shows_width_depth_then_height() {
        let dims = box_dimensions([1., 2., 0.], 30., 12.5, None);
        assert_eq!(dims.iter().map(|d| d.text.as_str()).collect::<Vec<_>>(), ["30 mm", "12.5 mm"]);
        let dims = box_dimensions([1., 2., 0.], 30., 12.5, Some(8.));
        assert_eq!(dims[2].a, [31., 2., 0.]);
        assert_eq!(dims[2].b, [31., 2., 8.]);
    }
}
