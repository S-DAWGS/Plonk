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
        }
    }
}

impl Modeling {
    /// The Tab box is open: the mouse leaves the tool's values alone.
    pub fn typing(&self) -> bool {
        self.quick.is_some()
    }

    /// Tools whose values the Tab box can type.
    fn has_quick_values(&self) -> bool {
        matches!(
            self.tool,
            Tool::Extrude { .. }
                | Tool::DragFace { .. }
                | Tool::SketchExtrude { .. }
                | Tool::Move { .. }
                | Tool::Rotate { .. }
                | Tool::Fillet { .. }
                | Tool::Hole(_)
                | Tool::Shell { .. }
                | Tool::Draft { .. }
        )
    }

    /// Open, draw and close the Tab box. Call it before the tool panel so a
    /// value typed and confirmed with Enter is applied in the same frame.
    pub fn quick_box(
        &mut self,
        ctx: &egui::Context,
        doc: &mut Document,
        kernel: &OcctKernel,
        workspace: egui::Rect,
    ) {
        if !self.has_quick_values() {
            self.quick = None;
            return;
        }
        let tab = ctx.input(|i| i.key_pressed(egui::Key::Tab) && i.modifiers.is_none());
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
                self.quick = Some(Quick::new(at));
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab));
            }
            None if std::mem::take(&mut self.want_values) => {
                self.grip_drag = None;
                // Top right, clear of the key bar along the bottom.
                self.quick = Some(Quick::new(egui::pos2(workspace.right() - 300., workspace.top())));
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
        let focus_first = std::mem::take(&mut quick.focus_first);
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
            if first && focus_first {
                response.request_focus();
            }
            // Arriving in a value (Tab or click) selects its text, so typing
            // replaces it instead of adding to it.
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
                    egui::Grid::new("quick-values-grid")
                        .num_columns(2)
                        .spacing([8., 4.])
                        .show(ui, |ui| match &mut self.tool {
                            Tool::Extrude {
                                profile, height, ..
                            } => {
                                field(ui, "Width", &mut profile.width, " mm", true);
                                field(ui, "Depth", &mut profile.depth, " mm", true);
                                field(ui, "Height", height, " mm", false);
                            }
                            Tool::DragFace { offset, .. } => {
                                field(ui, "Distance", offset, " mm", false)
                            }
                            Tool::SketchExtrude { distance, .. } => {
                                field(ui, "Distance", distance, " mm", false)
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
                                if self.insert.is_some() {
                                    field(ui, "Hole Ø", &mut self.insert_hole, " mm", true);
                                } else {
                                    field(ui, "Diameter", &mut self.diameter, " mm", true);
                                }
                            }
                            Tool::Shell { .. } => {
                                field(ui, "Wall", &mut self.thickness, " mm", true)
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
            self.commit(doc, kernel);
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
    pub(super) fn click_applies(&mut self, doc: &mut Document, kernel: &OcctKernel) -> bool {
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
        let kernel = OcctKernel::default();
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

    #[test]
    fn the_number_pad_types_and_fills_the_active_value() {
        let mut typed = String::new();
        for key in [Pad::Minus, Pad::Point, Pad::Digit('5'), Pad::Point, Pad::Back, Pad::Digit('2')] {
            key.type_into(&mut typed);
        }
        assert_eq!(typed, "-0.2");

        let kernel = OcctKernel::default();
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
