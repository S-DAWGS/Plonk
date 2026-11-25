//! The on-screen key bar in Touch mode: the keys a touchscreen or Apple Pencil
//! doesn't have. Shift stays on until tapped again, so taps add to the
//! selection and drags draw a selection box.
use crate::commands::Action;
use crate::modeling::Request;

/// What a key on the bar asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Open the Tab box to type values (Tab).
    Values,
    /// Apply the tool (Enter).
    Apply,
    /// Cancel the tool (Esc).
    Cancel,
    Command(Action),
}

#[derive(Default)]
pub struct Bar {
    /// Sticky Shift: on until tapped again.
    pub shift: bool,
}

impl Bar {
    /// Draw the bar along the bottom of the viewport. `tool` is whether a
    /// tool is running (Apply and Cancel only make sense then).
    pub fn show(&mut self, ctx: &egui::Context, viewport: egui::Rect, tool: bool) -> Option<Key> {
        if !crate::theme::touch_mode(ctx) {
            self.shift = false;
            return None;
        }
        let mut pressed = None;
        egui::Area::new(egui::Id::new("touch-bar"))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(egui::pos2(viewport.center().x, viewport.bottom() - 70.))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(6.).show(ui, |ui| {
                    // Wraps onto a second row in a narrow window instead of
                    // covering the side panels.
                    ui.set_max_width((viewport.width() - 40.).max(200.));
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .selectable_label(self.shift, "⇧ Shift")
                            .on_hover_text("Stays on: taps add to the selection, drags draw a box")
                            .clicked()
                        {
                            self.shift = !self.shift;
                        }
                        ui.separator();
                        if ui.add_enabled(tool, egui::Button::new("123 Values")).clicked() {
                            pressed = Some(Key::Values);
                        }
                        if ui.add_enabled(tool, egui::Button::new("Apply")).clicked() {
                            pressed = Some(Key::Apply);
                        }
                        if ui.add_enabled(tool, egui::Button::new("Cancel")).clicked() {
                            pressed = Some(Key::Cancel);
                        }
                        ui.separator();
                        for (label, action) in [
                            ("Undo", Action::Request(Request::Undo)),
                            ("Redo", Action::Request(Request::Redo)),
                            ("Duplicate", Action::Duplicate),
                            ("Delete", Action::Delete),
                        ] {
                            if ui.button(label).clicked() {
                                pressed = Some(Key::Command(action));
                            }
                        }
                    });
                });
            });
        pressed
    }
}
