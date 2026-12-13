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
                // Typing in the Tab box: the typed size, the way the mouse went.
                let end = if self.typing() {
                    let [w, d] = self.typed_size;
                    let sx = if end[0] < start[0] { -1. } else { 1. };
                    let sy = if end[1] < start[1] { -1. } else { 1. };
                    [start[0] + sx * w, start[1] + sy * d]
                } else {
                    *end
                };
                let r = Rectangle::between(*start, end);
                box_dimensions(r.base, r.width, r.depth, None)
            }
            Tool::SketchCircle { plane: Some(plane), centre: Some(c) }
            | Tool::SketchPolygon { plane: Some(plane), centre: Some(c) } => {
                // Out to the cursor, or along the plane's first axis when typed.
                let _ = plane;
                let Some(edge) = self.sketch_target() else { return Vec::new() };
                let r = distance(*c, edge);
                if r < 1e-9 {
                    return Vec::new();
                }
                let text = if matches!(self.tool, Tool::SketchPolygon { .. }) {
                    format!("R {} mm · {} sides", round(r), self.polygon_sides)
                } else {
                    format!("Ø {} · R {} mm", round(2. * r), round(r))
                };
                vec![dim(*c, edge, text, NEUTRAL)]
            }
            Tool::SketchRect { plane: Some(plane), start: Some(a) } => {
                let (u, v) = sketch_axes(plane.normal);
                let Some(p) = self.sketch_target() else { return Vec::new() };
                let d = [0, 1, 2].map(|i| p[i] - a[i]);
                let along = |axis: Point| (0..3).map(|i| d[i] * axis[i]).sum::<f64>();
                let (w, h) = (along(u), along(v));
                let mut out = Vec::new();
                if w.abs() > 1e-9 {
                    out.push(dim(*a, plus_along(*a, u, w), format!("{} mm", round(w.abs())), X_RED));
                }
                if h.abs() > 1e-9 {
                    let corner = plus_along(*a, u, w);
                    out.push(dim(corner, plus_along(corner, v, h), format!("{} mm", round(h.abs())), Y_GREEN));
                }
                out
            }
            Tool::SketchLine { plane: Some(plane) } => {
                let Some(&last) = self.sketch_points.last() else { return Vec::new() };
                let (u, v) = sketch_axes(plane.normal);
                let Some(to) = self.sketch_target() else { return Vec::new() };
                let len = distance(last, to);
                if len < 1e-9 {
                    return Vec::new();
                }
                let d = [0, 1, 2].map(|i| to[i] - last[i]);
                let angle = (0..3).map(|i| d[i] * v[i]).sum::<f64>().atan2((0..3).map(|i| d[i] * u[i]).sum::<f64>());
                vec![dim(last, to, format!("{} mm · {}°", round(len), round(angle.to_degrees())), NEUTRAL)]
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

/// A sketch plane's two in-plane directions: the same ones typed sizes use.
fn sketch_axes(normal: Point) -> (Point, Point) {
    let [first, _] = snapping::plane_axes(normal);
    let u = in_plane(normal, first);
    (u, cross(normal, u))
}

fn plus_along(p: Point, dir: Point, by: f64) -> Point {
    [0, 1, 2].map(|i| p[i] + dir[i] * by)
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
#[allow(clippy::field_reassign_with_default)] // tests set one field after Default for readability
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

    fn at(point: Point) -> ([f32; 2], crate::snapping::Snapped) {
        ([0.; 2], crate::snapping::Snapped { point, kind: None, guides: Vec::new() })
    }

    #[test]
    fn sketch_shapes_show_their_size_while_being_drawn() {
        let doc = Document::default();
        let plane = Plane { origin: [0.; 3], normal: [0., 0., 1.] };
        let mut model = Modeling::default();
        // Circle: centre placed, cursor 13.6 mm away (snapped point).
        model.tool = Tool::SketchCircle { plane: Some(plane), centre: Some([0.; 3]) };
        model.snapped = Some(at([13.6, 0., 0.]));
        let dims = model.dimensions(&doc);
        assert_eq!(dims.len(), 1);
        assert_eq!(dims[0].text, "Ø 27.2 · R 13.6 mm");
        assert_eq!(dims[0].b, [13.6, 0., 0.], "the line reaches the cursor");
        // Rectangle: 30 across, 20 up, from its first corner.
        model.tool = Tool::SketchRect { plane: Some(plane), start: Some([5., 5., 0.]) };
        model.snapped = Some(at([35., 25., 0.]));
        let texts: Vec<String> = model.dimensions(&doc).into_iter().map(|d| d.text).collect();
        assert_eq!(texts, ["30 mm", "20 mm"]);
        // Line: from the last point to the cursor, with its angle.
        model.tool = Tool::SketchLine { plane: Some(plane) };
        model.sketch_points = vec![[0.; 3]];
        model.snapped = Some(at([0., 10., 0.]));
        assert_eq!(model.dimensions(&doc)[0].text, "10 mm · 90°");
        // Nothing placed yet: nothing to measure.
        model.tool = Tool::SketchCircle { plane: Some(plane), centre: None };
        assert!(model.dimensions(&doc).is_empty());
    }

    #[test]
    fn typed_values_win_over_the_mouse_while_typing() {
        let doc = Document::default();
        let plane = Plane { origin: [0.; 3], normal: [0., 0., 1.] };
        let mut model = Modeling::default();
        model.tool = Tool::SketchRect { plane: Some(plane), start: Some([0.; 3]) };
        model.snapped = Some(at([99., 99., 0.]));
        model.typed_size = [30., 20.];
        model.want_values = true;
        let ctx = egui::Context::default();
        let kernel = crate::test_engine::kernel();
        let mut doc_mut = Document::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.));
        let _ = ctx.run(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ctx| {
            model.quick_box(ctx, &mut doc_mut, &kernel, screen)
        });
        assert!(model.typing());
        let texts: Vec<String> = model.dimensions(&doc).into_iter().map(|d| d.text).collect();
        assert_eq!(texts, ["30 mm", "20 mm"], "not the 99 mm the mouse is at");
        // The block's base, typed 27.2 × 10 while the mouse dragged towards -Y.
        model.tool = Tool::Corner { start: [1., 2.], end: [5., -3.] };
        model.typed_size = [27.2, 10.];
        let dims = model.dimensions(&doc);
        assert_eq!(dims[0].text, "27.2 mm");
        assert_eq!(dims[1].text, "10 mm");
        assert_eq!(dims[1].a, [1., -8., 0.], "measured on the side the mouse went");
    }
}
