//! The Tab box: press Tab while a tool runs and type its exact values in a
//! small box at the cursor. Tab moves between the values,
//! Enter or a click in the viewport applies, Esc cancels.
//!
//! While the box is open the mouse no longer changes the values, so a drag can
//! be paused with Tab and finished by typing.
use super::*;

pub(super) struct Quick {
    /// Where the box sits, in points.
    at: egui::Pos2,
    /// Put the cursor in the first value on the next frame.
    focus_first: bool,
    /// The value being typed in, so a newly reached one gets its text selected.
    focused: Option<egui::Id>,
    /// Touch mode: which value the number pad types into, what's been tapped
    /// so far, and a number waiting to go into that value.
    active: usize,
    entry: Option<String>,
    pending: Option<f64>,
    /// A number typed before the box opened: it goes into the first value.
    seed: Option<String>,
    /// The value boxes, in order, as last drawn.
    ids: Vec<egui::Id>,
}

impl Quick {
    fn new(at: egui::Pos2) -> Self {
        Self {
            at,
            focus_first: true,
            focused: None,
            active: 0,
            entry: None,
            pending: None,
            seed: None,
            ids: Vec::new(),
        }
    }
}

impl Modeling {
    /// The Tab box is open: the mouse leaves the tool's values alone.
    pub fn typing(&self) -> bool {
        self.quick.is_some()
    }

    /// Tools whose values the Tab box can type: every tool with a number.
    pub fn has_quick_values(&self) -> bool {
        match self.tool {
            Tool::Extrude { .. }
            | Tool::DragFace { .. }
            | Tool::SketchExtrude { .. }
            | Tool::Move { .. }
            | Tool::Rotate { .. }
            | Tool::Fillet { .. }
            | Tool::Hole(_)
            | Tool::Shell { .. }
            | Tool::ShellPick
            | Tool::Draft { .. }
            | Tool::Corner { .. }
            | Tool::OffsetFace { .. }
            | Tool::PushFace { .. }
            | Tool::OffsetOutline { picked: true }
            | Tool::OffsetSolid { .. }
            | Tool::RoundCorner
            | Tool::Pattern { .. }
            | Tool::Split { .. }
            | Tool::SketchCircle { centre: Some(_), .. }
            | Tool::SketchRect { start: Some(_), .. }
            | Tool::SketchPolygon { centre: Some(_), .. } => true,
            Tool::SketchLine { plane: Some(_) } => !self.sketch_points.is_empty(),
            _ => false,
        }
    }

    /// A number key pressed while a tool runs: open the Tab box with that
    /// number already in the first value. False if this tool has no values
    /// (the key is then a shortcut as usual).
    pub fn start_typing(&mut self, typed: &str) -> bool {
        let number = |c: char| c.is_ascii_digit() || c == '.' || c == '-';
        // Keys typed before the box has opened add on to the number.
        if let Some(seed) = &mut self.typed_seed {
            if typed.chars().all(number) {
                seed.push_str(typed);
                return true;
            }
        }
        if let Some(quick) = &mut self.quick {
            if let Some(seed) = &mut quick.seed {
                if typed.chars().all(number) {
                    seed.push_str(typed);
                    return true;
                }
            }
            return false;
        }
        let starts_number = typed.chars().next().is_some_and(number);
        if !starts_number || !self.has_quick_values() {
            return false;
        }
        self.prepare_typed();
        self.grip_drag = None;
        self.want_values = true;
        self.typed_seed = Some(typed.to_owned());
        true
    }

    /// Fill the typed sizes from what's being drawn, as the box opens.
    fn prepare_typed(&mut self) {
        if let Tool::Corner { start, end } = self.tool {
            let size = [(end[0] - start[0]).abs(), (end[1] - start[1]).abs()];
            if size[0] > 1e-9 && size[1] > 1e-9 {
                self.typed_size = size;
            }
        }
    }

    /// Enter in the Tab box. Tools that draw by clicking finish the shape
    /// from the typed sizes; the rest apply as usual.
    pub(super) fn apply_typed(&mut self, doc: &mut Document, kernel: &crate::engine_setting::Kernel) {
        let [w, d] = self.typed_size;
        match self.tool {
            Tool::Corner { start, end } => {
                if !(w > 1e-9 && d > 1e-9) {
                    self.error = Some("Type a width and depth bigger than 0.".into());
                    return;
                }
                // Keep the direction the mouse was dragging in.
                let sx = if end[0] < start[0] { -1. } else { 1. };
                let sy = if end[1] < start[1] { -1. } else { 1. };
                let profile = Rectangle::between(start, [start[0] + sx * w, start[1] + sy * d]);
                self.tool = Tool::Extrude { profile, anchor: 0., height: 0. };
                // Straight on to the height, still typing.
                self.want_values = true;
            }
            Tool::SketchCircle { centre: Some(centre), plane: Some(plane) } => {
                let curve = Curve::Circle { centre, normal: plane.normal, radius: self.sketch_radius };
                self.add_curve(doc, curve, "a circle");
            }
            Tool::SketchRect { start: Some(start), plane: Some(plane) } => {
                let [first, _] = snapping::plane_axes(plane.normal);
                let u = in_plane(plane.normal, first);
                let v = cross(plane.normal, u);
                let far = [0, 1, 2].map(|i| start[i] + u[i] * w + v[i] * d);
                match rect_corners(start, far, plane.normal) {
                    Some(corners) => self.add_shape(doc, corners.to_vec(), "a rectangle"),
                    None => self.error = Some("Type a width and height bigger than 0.".into()),
                }
            }
            Tool::SketchPolygon { centre: Some(centre), plane: Some(plane) } => {
                let [first, _] = snapping::plane_axes(plane.normal);
                let u = in_plane(plane.normal, first);
                let corner = [0, 1, 2].map(|i| centre[i] + u[i] * self.sketch_radius);
                match polygon_corners(centre, corner, plane.normal, self.polygon_sides) {
                    Some(corners) => {
                        let label = format!("a {}-sided polygon", self.polygon_sides);
                        self.add_shape(doc, corners, &label);
                    }
                    None => self.error = Some("Type a size bigger than 0.".into()),
                }
            }
            Tool::SketchLine { plane: Some(plane) } => {
                let Some(&last) = self.sketch_points.last() else { return };
                let [first, _] = snapping::plane_axes(plane.normal);
                let u = in_plane(plane.normal, first);
                let v = cross(plane.normal, u);
                let (s, c) = self.line_angle.to_radians().sin_cos();
                let next = [0, 1, 2].map(|i| last[i] + self.line_length * (c * u[i] + s * v[i]));
                if self.line_length > 1e-9 {
                    self.sketch_points.push(next);
                }
                // Keep typing the next piece; Esc then Enter finishes the line.
                self.want_values = true;
            }
            // Typing only sets the radius; clicking a corner rounds it.
            Tool::RoundCorner => {}
            _ => self.commit(doc, kernel),
        }
    }

    /// Open, draw and close the Tab box. Call it before the tool panel so a
    /// value typed and confirmed with Enter is applied in the same frame.
    pub fn quick_box(
        &mut self,
        ctx: &egui::Context,
        doc: &mut Document,
        kernel: &crate::engine_setting::Kernel,
        workspace: egui::Rect,
    ) {
        if !self.has_quick_values() {
            self.quick = None;
            return;
        }
        let tab = ctx.input(|i| i.key_pressed(egui::Key::Tab) && i.modifiers.is_none());
        // Tab moves the keyboard to the next value. Draw again straight away,
        // so that value has its text selected before the next key arrives;
        // otherwise typing fast adds to the old number instead of replacing it.
        if ctx.input(|i| i.key_pressed(egui::Key::Tab)) {
            ctx.request_repaint();
        }
        // egui moves focus on Tab before this runs, so ask whether a text field
        // had the keyboard *last* frame: then Tab belongs to that field.
        let busy_before = std::mem::replace(&mut self.keyboard_busy, ctx.wants_keyboard_input());
        match &mut self.quick {
            None if tab && !busy_before => {
                let at = ctx
                    .pointer_hover_pos()
                    .filter(|p| workspace.contains(*p))
                    .unwrap_or(workspace.center());
                // Stop following the mouse; the values stay where the drag left them.
                self.grip_drag = None;
                self.prepare_typed();
                self.quick = Some(Quick::new(at));
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab));
            }
            None if std::mem::take(&mut self.want_values) => {
                self.grip_drag = None;
                // Next to the cursor when there is one (typing a number), else top
                // right, clear of the key bar along the bottom.
                let at = ctx
                    .pointer_hover_pos()
                    .filter(|p| workspace.contains(*p))
                    .unwrap_or(egui::pos2(workspace.right() - 300., workspace.top()));
                let mut quick = Quick::new(at);
                quick.seed = self.typed_seed.take();
                self.quick = Some(quick);
            }
            None => return,
            // Tab with nothing focused (after Esc left a field): back to the first value.
            Some(quick) if tab && ctx.memory(|m| m.focused().is_none()) => {
                quick.focus_first = true;
            }
            Some(_) => {}
        }
        let Some(quick) = &mut self.quick else {
            return;
        };
        // Tab or Shift+Tab: select the text of the value the keyboard is about
        // to move to, now, so whatever is typed next replaces it, however fast.
        let (tab_on, back) = ctx.input(|i| (i.key_pressed(egui::Key::Tab), i.modifiers.shift));
        if tab_on && !quick.ids.is_empty() {
            let now = ctx.memory(|m| m.focused());
            if let Some(k) = now.and_then(|id| quick.ids.iter().position(|x| *x == id)) {
                let n = quick.ids.len();
                let next = quick.ids[if back { (k + n - 1) % n } else { (k + 1) % n }];
                let mut state = egui::text_edit::TextEditState::load(ctx, next).unwrap_or_default();
                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(64),
                )));
                state.store(ctx, next);
            }
        }
        let focus_first = std::mem::take(&mut quick.focus_first);
        let mut seed = quick.seed.clone();
        let had_seed = seed.is_some();
        let mut ids = Vec::new();
        let at = quick.at;
        let mut focused = quick.focused;
        let touch = crate::theme::touch_mode(ctx);
        let active = quick.active;
        let entry = quick.entry.clone();
        let pending = quick.pending.take();
        let mut tapped = None;
        let mut index = 0;
        let mut first = true;
        let mut field = |ui: &mut egui::Ui, name: &str, value: &mut f64, unit: &str, positive: bool| {
            ui.label(name);
            if touch {
                // Fingers: tap a value, then type it on the number pad below.
                let k = index;
                index += 1;
                if k == active {
                    if let Some(v) = pending {
                        *value = if positive { v.max(0.000_001) } else { v };
                    }
                }
                let text = match (&entry, k == active) {
                    (Some(typed), true) => format!("{typed}|{unit}"),
                    _ => format!("{}{unit}", exact_mm(*value)),
                };
                if ui
                    .add_sized([140., 40.], egui::SelectableLabel::new(k == active, text))
                    .clicked()
                {
                    tapped = Some(k);
                }
                ui.end_row();
                return;
            }
            let mut drag = egui::DragValue::new(value)
                .custom_parser(crate::params::parse)
                .speed(if unit == "°" { 0.5 } else { 0.05 })
                .custom_formatter(|v, _| exact_mm(v))
                .suffix(unit);
            if positive {
                drag = drag.clamp_range(0.000_001..=f64::MAX);
            }
            let response = ui.add_sized([110., 20.], drag);
            ids.push(response.id);
            if first && focus_first {
                response.request_focus();
            }
            // Arriving in a value (Tab or click) selects its text, so typing
            // replaces it instead of adding to it. A number typed before the
            // box opened goes in instead, with the cursor after it.
            if response.has_focus() && focused != Some(response.id) {
                focused = Some(response.id);
                let ctx = ui.ctx();
                let text = ctx
                    .data(|d| d.get_temp::<String>(response.id))
                    .unwrap_or_else(|| exact_mm(*value));
                let mut state =
                    egui::text_edit::TextEditState::load(ctx, response.id).unwrap_or_default();
                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(text.chars().count()),
                )));
                state.store(ctx, response.id);
            }
            // egui clears a number box's text on the frame it gains focus, so
            // the number typed before the box opened goes in on that frame,
            // after the clearing, with the cursor after it.
            if first && response.gained_focus() {
                if let Some(text) = seed.take() {
                    // The value itself too: the box only reads its text again
                    // on the next key, and Enter might come first.
                    if let Some(v) = crate::params::parse(&text) {
                        *value = if positive { v.max(0.000_001) } else { v };
                    }
                    let ctx = ui.ctx();
                    ctx.data_mut(|d| d.insert_temp(response.id, text.clone()));
                    let end = egui::text::CCursor::new(text.chars().count());
                    let mut state =
                        egui::text_edit::TextEditState::load(ctx, response.id).unwrap_or_default();
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(end, end)));
                    state.store(ctx, response.id);
                    ctx.request_repaint();
                }
            }
            first = false;
            ui.end_row();
        };
        let mut pad = None;
        let frame = egui::Frame::none()
            .fill(Color32::from_rgb(25, 34, 43))
            .stroke(Stroke::new(1., Color32::from_rgb(106, 175, 169)))
            .rounding(8.)
            .inner_margin(egui::Margin::symmetric(10., 8.));
        // The touch box carries a number pad, so it needs much more room.
        let (wide, tall) = if touch { (260., 560.) } else { (220., 160.) };
        let place = egui::pos2(
            (at.x + 18.).min(workspace.right() - wide).max(workspace.left()),
            (at.y + 18.).min(workspace.bottom() - tall).max(workspace.top() + 4.),
        );
        egui::Area::new(egui::Id::new("quick-values"))
            .order(egui::Order::Foreground)
            .fixed_pos(place)
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    // Each tool's values get their own ids, so text left in a box
                    // from the previous step (rectangle → height) can't land in
                    // a different value that happens to sit in the same row.
                    egui::Grid::new(("quick-values-grid", std::mem::discriminant(&self.tool)))
                        .num_columns(2)
                        .spacing([8., 4.])
                        .show(ui, |ui| match &mut self.tool {
                            Tool::Extrude {
                                profile, height, ..
                            } => {
                                // Height first: it's what's being set now, so a
                                // number typed straight after the base goes there.
                                field(ui, "Height", height, " mm", false);
                                field(ui, "Width", &mut profile.width, " mm", true);
                                field(ui, "Depth", &mut profile.depth, " mm", true);
                            }
                            Tool::DragFace { offset, .. } => {
                                field(ui, "Distance", offset, " mm", false)
                            }
                            Tool::SketchExtrude { distance, .. } => {
                                field(ui, "Distance", distance, " mm", false);
                                // Chosen in the side panel; shown here so Enter's effect is clear.
                                ui.label("Result");
                                ui.label(self.extrude_op.label());
                                ui.end_row();
                            }
                            Tool::Move { offset, .. } => {
                                for (k, value) in offset.iter_mut().enumerate() {
                                    field(ui, AXES[k], value, " mm", false);
                                }
                            }
                            Tool::Rotate { angle, .. } => field(ui, "Angle", angle, "°", false),
                            Tool::Fillet { .. } => {
                                if self.chamfer {
                                    field(ui, "Distance", &mut self.chamfer_distance, " mm", true)
                                } else {
                                    field(ui, "Radius", &mut self.radius, " mm", true)
                                }
                            }
                            Tool::Hole(p) => {
                                for k in 0..2 {
                                    field(ui, AXES[p.axes[k]], &mut p.uv[k], " mm", false);
                                }
                                let d = if self.insert.is_some() { &mut self.insert_hole } else { &mut self.diameter };
                                field(ui, "Ø", d, " mm", true);
                                let mut r = *d / 2.;
                                field(ui, "R", &mut r, " mm", true);
                                if (r - *d / 2.).abs() > 1e-12 {
                                    *d = 2. * r;
                                }
                            }
                            Tool::Shell { .. } | Tool::ShellPick => {
                                field(ui, "Wall", &mut self.thickness, " mm", true)
                            }
                            Tool::Corner { .. } => {
                                field(ui, "Width", &mut self.typed_size[0], " mm", true);
                                field(ui, "Depth", &mut self.typed_size[1], " mm", true);
                            }
                            Tool::SketchRect { .. } => {
                                field(ui, "Width", &mut self.typed_size[0], " mm", false);
                                field(ui, "Height", &mut self.typed_size[1], " mm", false);
                            }
                            Tool::SketchCircle { .. } | Tool::SketchPolygon { .. } => {
                                let mut d = 2. * self.sketch_radius;
                                field(ui, "Ø", &mut d, " mm", true);
                                if (d / 2. - self.sketch_radius).abs() > 1e-12 {
                                    self.sketch_radius = d / 2.;
                                }
                                field(ui, "R", &mut self.sketch_radius, " mm", true);
                                if matches!(self.tool, Tool::SketchPolygon { .. }) {
                                    let mut sides = self.polygon_sides as f64;
                                    field(ui, "Sides", &mut sides, "", true);
                                    self.polygon_sides = (sides.round() as usize).clamp(3, 64);
                                }
                            }
                            Tool::SketchLine { .. } => {
                                field(ui, "Length", &mut self.line_length, " mm", true);
                                field(ui, "Angle", &mut self.line_angle, "°", false);
                            }
                            Tool::RoundCorner => {
                                field(ui, "Radius", &mut self.corner_radius, " mm", true)
                            }
                            Tool::OffsetFace { offset, .. } | Tool::PushFace { offset, .. } => {
                                field(ui, "Distance", offset, " mm", false)
                            }
                            Tool::OffsetSolid { distance, .. } => {
                                field(ui, "Offset per side", distance, " mm", false)
                            }
                            Tool::OffsetOutline { .. } => {
                                field(ui, "Distance", &mut self.outline_distance, " mm", false)
                            }
                            Tool::Split { .. } => {
                                field(ui, &format!("Plane {} =", AXES[self.split_axis]), &mut self.split_at, " mm", false)
                            }
                            Tool::Pattern { .. } => {
                                let p = &mut self.pattern;
                                match p.kind {
                                    PatternKind::Mirror => field(ui, &format!("Plane {} =", AXES[p.axis]), &mut p.at, " mm", false),
                                    _ => {
                                        let mut count = p.count as f64;
                                        field(ui, "Count", &mut count, "", true);
                                        p.count = (count.round() as usize).clamp(1, 100);
                                        if p.kind != PatternKind::Circle {
                                            field(ui, "Spacing", &mut p.spacing, " mm", false);
                                        }
                                        if p.kind == PatternKind::Grid {
                                            let mut count2 = p.count2 as f64;
                                            field(ui, "Count", &mut count2, "", true);
                                            p.count2 = (count2.round() as usize).clamp(1, 50);
                                            field(ui, "Spacing", &mut p.spacing2, " mm", false);
                                        }
                                    }
                                }
                            }
                            Tool::Draft { id, .. } => {
                                field(ui, "Angle", &mut self.draft_angle, "°", false);
                                if let Some(span) = draft_span(doc, *id, self.draft_axis) {
                                    let mut shift = draft_shift(self.draft_angle, span);
                                    let before = shift;
                                    field(ui, "Far end", &mut shift, " mm", false);
                                    if shift != before {
                                        self.draft_angle = draft_angle_for(shift, span);
                                    }
                                }
                            }
                            _ => {}
                        });
                    if touch {
                        pad = keypad(ui);
                    } else {
                        ui.label(
                            egui::RichText::new("Tab next · Enter apply · Esc cancel")
                                .small()
                                .weak(),
                        );
                    }
                });
            });
        let count = index;
        let (mut enter, mut escape) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if let Some(quick) = &mut self.quick {
            quick.focused = focused;
            quick.ids = ids;
            if had_seed && seed.is_none() {
                quick.seed = None;
            }
            if let Some(k) = tapped {
                quick.active = k;
                quick.entry = None;
            }
            match pad {
                Some(Pad::Apply) => enter = true,
                Some(Pad::Cancel) => escape = true,
                Some(Pad::Next) => {
                    quick.active = (quick.active + 1) % count.max(1);
                    quick.entry = None;
                }
                Some(key) => {
                    let typed = quick.entry.get_or_insert_with(String::new);
                    key.type_into(typed);
                    quick.pending = typed.parse::<f64>().ok();
                    ctx.request_repaint();
                }
                None => {}
            }
        }
        if enter {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            self.quick = None;
            self.apply_typed(doc, kernel);
        } else if escape {
            self.quick = None;
        }
    }

    /// Open the Tab box without a keyboard (Touch mode's Values key).
    pub fn open_values(&mut self) {
        if self.has_quick_values() {
            self.want_values = true;
        }
    }

    /// A click in the viewport while the box is open applies the typed values.
    pub(super) fn click_applies(&mut self, doc: &mut Document, kernel: &crate::engine_setting::Kernel) -> bool {
        if self.quick.take().is_none() {
            return false;
        }
        self.commit(doc, kernel);
        true
    }
}

/// A key on the Touch mode number pad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pad {
    Digit(char),
    Point,
    Minus,
    Back,
    Next,
    Apply,
    Cancel,
}

impl Pad {
    /// Change the typed text the way this key does.
    fn type_into(self, typed: &mut String) {
        match self {
            Pad::Digit(d) => typed.push(d),
            Pad::Point if !typed.contains('.') => {
                if typed.is_empty() || typed == "-" {
                    typed.push('0');
                }
                typed.push('.');
            }
            Pad::Minus => {
                if typed.starts_with('-') {
                    typed.remove(0);
                } else {
                    typed.insert(0, '-');
                }
            }
            Pad::Back => {
                typed.pop();
            }
            _ => {}
        }
    }
}

/// A phone-style number pad with big keys. Returns the key tapped.
fn keypad(ui: &mut egui::Ui) -> Option<Pad> {
    let mut pressed = None;
    let size = egui::vec2(56., 44.);
    egui::Grid::new("quick-keypad").spacing([6., 6.]).show(ui, |ui| {
        let rows: [[(&str, Pad); 3]; 4] = [
            [("7", Pad::Digit('7')), ("8", Pad::Digit('8')), ("9", Pad::Digit('9'))],
            [("4", Pad::Digit('4')), ("5", Pad::Digit('5')), ("6", Pad::Digit('6'))],
            [("1", Pad::Digit('1')), ("2", Pad::Digit('2')), ("3", Pad::Digit('3'))],
            [("+/-", Pad::Minus), ("0", Pad::Digit('0')), (".", Pad::Point)],
        ];
        for row in rows {
            for (label, key) in row {
                if ui.add_sized(size, egui::Button::new(label)).clicked() {
                    pressed = Some(key);
                }
            }
            ui.end_row();
        }
        for (label, key) in [("← Del", Pad::Back), ("Next", Pad::Next), ("Cancel", Pad::Cancel)] {
            if ui.add_sized(size, egui::Button::new(label)).clicked() {
                pressed = Some(key);
            }
        }
        ui.end_row();
    });
    if ui
        .add_sized([3. * size.x + 12., 48.], egui::Button::new("Apply"))
        .clicked()
    {
        pressed = Some(Pad::Apply);
    }
    pressed
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)] // tests set one field after Default for readability
mod tests {
    use super::*;

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn tab_then_typing_moves_a_body_by_an_exact_amount() {
        let kernel = crate::test_engine::kernel();
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap());
        let id = doc.id_at(0).unwrap();
        let mut model = Modeling::default();
        model.move_body(Some(id));
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 700.));
        // Like the app: the tool panel's own number fields are on screen too,
        // and egui hands Tab focus to one of them before the box looks.
        let mut panel_value = 0.;
        let mut frame = |model: &mut Modeling, doc: &mut Document, events: Vec<egui::Event>| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    model.quick_box(ctx, doc, &kernel, screen);
                    egui::SidePanel::right("tool-panel").show(ctx, |ui| {
                        ui.add(egui::DragValue::new(&mut panel_value));
                    });
                },
            );
        };
        frame(&mut model, &mut doc, vec![egui::Event::PointerMoved(egui::pos2(400., 300.))]);
        assert!(!model.typing());
        frame(&mut model, &mut doc, vec![key(egui::Key::Tab)]);
        assert!(model.typing());
        // The mouse no longer moves the body while the box is open.
        assert!(!model.dragging());
        frame(&mut model, &mut doc, vec![]);
        frame(
            &mut model,
            &mut doc,
            vec![egui::Event::Text("12.345".into())],
        );
        // Tab to Y, which already holds 5: typing replaces it, not "53.5".
        if let Tool::Move { offset, .. } = &mut model.tool {
            offset[1] = 5.;
        }
        frame(&mut model, &mut doc, vec![key(egui::Key::Tab)]);
        frame(&mut model, &mut doc, vec![]);
        frame(&mut model, &mut doc, vec![egui::Event::Text("3.5".into())]);
        frame(&mut model, &mut doc, vec![key(egui::Key::Enter)]);
        assert!(!model.typing());
        assert!(model.error.is_none(), "{:?}", model.error);
        let centre = doc.bodies()[0].centre();
        assert!((centre[0] - 22.345).abs() < 1e-9, "{centre:?}");
        assert!((centre[1] - 8.5).abs() < 1e-9, "{centre:?}");
        // The History step is named after what happened.
        assert_eq!(doc.steps().0.last().copied(), Some("Moved by (12.345, 3.5, 0) mm"));
        assert_eq!(
            step_name("Duplicated Board. Drag it away, or press Tab to type how far."),
            "Duplicated Board"
        );
        assert_eq!(step_name("Imported box: 50 × 30 mm board"), "Imported box");
    }

    fn run(
        ctx: &egui::Context,
        model: &mut Modeling,
        doc: &mut Document,
        kernel: &crate::engine_setting::Kernel,
        events: Vec<egui::Event>,
    ) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 700.));
        let _ = ctx.run(
            egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
            |ctx| model.quick_box(ctx, doc, kernel, screen),
        );
    }

    #[test]
    fn typing_a_negative_offset_changes_each_side_on_enter() {
        let kernel = crate::test_engine::kernel();
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [12., 8., 6.]).unwrap()]);
        let mut model = Modeling::default();
        model.offset_solid_tool(doc.id_at(0));
        let ctx = egui::Context::default();
        for key in ["-", "0", ".", "7", "5"] {
            assert!(model.start_typing(key));
        }
        for _ in 0..3 {
            run(&ctx, &mut model, &mut doc, &kernel, vec![]);
        }
        assert!(model.typing());
        run(&ctx, &mut model, &mut doc, &kernel, vec![key(egui::Key::Enter)]);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert_eq!(doc.history_depth(), 1);
        assert_eq!(doc.bodies()[0].size(), [10.5, 6.5, 4.5]);
        assert_eq!(doc.bodies()[0].centre(), [6., 4., 3.]);
    }

    #[test]
    fn typing_a_number_opens_the_box_with_it_in_the_first_value() {
        let kernel = crate::test_engine::kernel();
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap());
        let mut model = Modeling::default();
        model.move_body(doc.id_at(0));
        let ctx = egui::Context::default();
        assert!(!model.start_typing("x"), "letters stay shortcuts");
        // Fast typing: the rest of the number arrives before the box opens.
        assert!(model.start_typing("2"));
        assert!(model.start_typing("7"));
        assert!(model.start_typing("."));
        for _ in 0..3 {
            run(&ctx, &mut model, &mut doc, &kernel, vec![]);
        }
        assert!(model.typing());
        run(&ctx, &mut model, &mut doc, &kernel, vec![egui::Event::Text("5".into())]);
        run(&ctx, &mut model, &mut doc, &kernel, vec![key(egui::Key::Enter)]);
        assert!(model.error.is_none(), "{:?}", model.error);
        let centre = doc.bodies()[0].centre();
        assert!((centre[0] - 37.5).abs() < 1e-9, "27.5 mm along X: {centre:?}");
        // With no tool running, numbers are shortcuts again.
        model.cancel();
        assert!(!model.start_typing("3"));
    }

    #[test]
    fn typing_then_tab_replaces_the_next_value() {
        let kernel = crate::test_engine::kernel();
        let mut doc = Document::default();
        let mut model = Modeling::default();
        let plane = Plane { origin: [0.; 3], normal: [0., 0., 1.] };
        model.tool = Tool::SketchRect { plane: Some(plane), start: Some([0.; 3]) };
        let ctx = egui::Context::default();
        assert!(model.start_typing("3"));
        assert!(model.start_typing("0"));
        for _ in 0..3 {
            run(&ctx, &mut model, &mut doc, &kernel, vec![]);
        }
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 700.))),
                events: vec![key(egui::Key::Tab)],
                ..Default::default()
            },
            |ctx| model.quick_box(ctx, &mut doc, &kernel, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 700.))),
        );
        // The app draws again at once, without waiting for the next key.
        let repaint = output.viewport_output.values().any(|v| v.repaint_delay.is_zero());
        assert!(repaint, "Tab asks for a redraw straight away");
        // Typed straight after Tab, with no frame in between: still replaces.
        run(&ctx, &mut model, &mut doc, &kernel, vec![egui::Event::Text("20".into())]);
        run(&ctx, &mut model, &mut doc, &kernel, vec![]);
        assert_eq!(model.typed_size, [30., 20.]);
    }

    #[test]
    fn typing_a_whole_block_gives_exactly_those_sizes() {
        let kernel = crate::test_engine::kernel();
        let mut doc = Document::default();
        let mut model = Modeling::default();
        model.tool = Tool::Corner { start: [0., 0.], end: [1., 1.] };
        let ctx = egui::Context::default();
        let text = |t: &str| vec![egui::Event::Text(t.into())];
        assert!(model.start_typing("3"));
        assert!(model.start_typing("0"));
        for _ in 0..3 {
            run(&ctx, &mut model, &mut doc, &kernel, vec![]);
        }
        run(&ctx, &mut model, &mut doc, &kernel, vec![key(egui::Key::Tab)]);
        run(&ctx, &mut model, &mut doc, &kernel, text("20"));
        run(&ctx, &mut model, &mut doc, &kernel, vec![key(egui::Key::Enter)]);
        assert!(matches!(model.tool, Tool::Extrude { .. }), "on to the height");
        // Straight on: the number goes into Height.
        assert!(model.start_typing("1"));
        assert!(model.start_typing("2"));
        for _ in 0..3 {
            run(&ctx, &mut model, &mut doc, &kernel, vec![]);
        }
        let Tool::Extrude { profile, height, .. } = model.tool else { panic!("not extruding") };
        assert_eq!((profile.width, profile.depth, height), (30., 20., 12.));
        run(&ctx, &mut model, &mut doc, &kernel, vec![key(egui::Key::Enter)]);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert_eq!(doc.bodies().len(), 1);
        assert_eq!(doc.bodies()[0].size(), [30., 20., 12.]);
    }

    #[test]
    fn a_rectangle_typed_goes_straight_on_to_its_height() {
        let kernel = crate::test_engine::kernel();
        let mut doc = Document::default();
        let mut model = Modeling::default();
        model.tool = Tool::Corner { start: [1., 2.], end: [5., -3.] };
        model.prepare_typed();
        assert_eq!(model.typed_size, [4., 5.]);
        model.typed_size = [27.2, 10.];
        model.apply_typed(&mut doc, &kernel);
        let Tool::Extrude { profile, .. } = model.tool else { panic!("not extruding") };
        // Dragged towards -Y, so the 10 mm goes that way.
        assert_eq!((profile.base[0], profile.base[1], profile.width, profile.depth), (1., -8., 27.2, 10.));
        assert!(model.want_values, "the box comes back for the height");
    }

    #[test]
    fn sketch_shapes_come_from_typed_sizes() {
        let kernel = crate::test_engine::kernel();
        let mut doc = Document::default();
        let mut model = Modeling::default();
        let plane = Plane { origin: [0.; 3], normal: [0., 0., 1.] };
        // A circle typed as Ø 27.2 has radius 13.6.
        model.tool = Tool::SketchCircle { plane: Some(plane), centre: Some([0.; 3]) };
        model.sketch_radius = 27.2 / 2.;
        model.apply_typed(&mut doc, &kernel);
        assert!(matches!(doc.curves()[0], Curve::Circle { radius, .. } if (radius - 13.6).abs() < 1e-12));
        // A 30 × 12 rectangle from its corner.
        model.tool = Tool::SketchRect { plane: Some(plane), start: Some([5., 5., 0.]) };
        model.typed_size = [30., 12.];
        model.apply_typed(&mut doc, &kernel);
        assert_eq!(doc.curves().len(), 5);
        assert!(doc.curves()[1..].iter().any(|c| matches!(c, Curve::Line { b, .. } if *b == [35., 17., 0.])));
        // A line: 10 mm at 90° from the last point goes straight up Y.
        model.tool = Tool::SketchLine { plane: Some(plane) };
        model.sketch_points = vec![[0.; 3]];
        model.line_length = 10.;
        model.line_angle = 90.;
        model.apply_typed(&mut doc, &kernel);
        let p = model.sketch_points[1];
        assert!(p[0].abs() < 1e-9 && (p[1] - 10.).abs() < 1e-9, "{p:?}");
    }

    #[test]
    fn the_number_pad_types_and_fills_the_active_value() {
        let mut typed = String::new();
        for key in [Pad::Minus, Pad::Point, Pad::Digit('5'), Pad::Point, Pad::Back, Pad::Digit('2')] {
            key.type_into(&mut typed);
        }
        assert_eq!(typed, "-0.2");

        let kernel = crate::test_engine::kernel();
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap());
        let mut model = Modeling::default();
        model.move_body(doc.id_at(0));
        let ctx = egui::Context::default();
        // Touch mode on for this context only (no settings file).
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("touch-mode"), true));
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 700.));
        let frame = |model: &mut Modeling, doc: &mut Document| {
            let _ = ctx.run(
                egui::RawInput { screen_rect: Some(screen), ..Default::default() },
                |ctx| model.quick_box(ctx, doc, &kernel, screen),
            );
        };
        model.open_values();
        frame(&mut model, &mut doc);
        assert!(model.typing(), "the Values key opens the box");
        // As if 1, 2, ., 5 were tapped on the pad for the second value (Y).
        let quick = model.quick.as_mut().unwrap();
        quick.active = 1;
        quick.entry = Some("12.5".into());
        quick.pending = Some(12.5);
        frame(&mut model, &mut doc);
        assert!(matches!(model.tool, Tool::Move { offset, .. } if offset == [0., 12.5, 0.]));
    }
}
