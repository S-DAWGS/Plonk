//! Viewport display modes. The projected scene remains pickable in every mode.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplayMode {
    #[default]
    ShadedEdges,
    Shaded,
    Wireframe,
    Xray,
    Clay,
}

impl DisplayMode {
    pub const ALL: [Self; 5] = [
        Self::ShadedEdges,
        Self::Shaded,
        Self::Wireframe,
        Self::Xray,
        Self::Clay,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ShadedEdges => "Shaded with edges",
            Self::Shaded => "Shaded",
            Self::Wireframe => "Wireframe",
            Self::Xray => "X-ray",
            Self::Clay => "Clay",
        }
    }

    pub fn next(self) -> Self {
        let index = Self::ALL.iter().position(|&mode| mode == self).unwrap();
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub fn toolbar(&mut self, ctx: &egui::Context, viewport: egui::Rect) {
        egui::Area::new(egui::Id::new("display-toolbar"))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(egui::pos2(viewport.right() - 12., viewport.top() + 12.))
            .show(ctx, |ui| {
                egui::Frame::popup(&ctx.style())
                    .inner_margin(4.)
                    .show(ui, |ui| {
                        egui::ComboBox::from_id_source("viewport-display")
                            .width(128.)
                            .selected_text(self.label())
                            .show_ui(ui, |ui| {
                                for mode in Self::ALL {
                                    ui.selectable_value(self, mode, mode.label());
                                }
                            })
                            .response
                            .on_hover_text("Display mode · Option–Z");
                    });
            });
    }
}

/// The camera controls beside the axis widget, bottom left: which side to
/// look from, and flat or perspective. Returns a camera command picked.
pub fn camera_bar(
    ctx: &egui::Context,
    viewport: egui::Rect,
    camera: &crate::camera::Camera,
) -> Option<Action> {
    let mut picked = None;
    egui::Area::new(egui::Id::new("camera-toolbar"))
        .order(egui::Order::Middle)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(egui::pos2(viewport.left() + 96., viewport.bottom() - 14.))
        .show(ctx, |ui| {
            egui::Frame::popup(&ctx.style()).inner_margin(4.).show(ui, |ui| {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_source("viewport-camera")
                        .width(86.)
                        .selected_text(view_name(camera))
                        .show_ui(ui, |ui| {
                            for (action, name, key) in VIEWS {
                                if ui
                                    .selectable_label(view_name(camera) == name, name)
                                    .on_hover_text(crate::commands::shortcut_label(key))
                                    .clicked()
                                {
                                    picked = Some(action);
                                }
                            }
                        })
                        .response
                        .on_hover_text("Look from a side · 5–8, Shift+5–7");
                    for (perspective, name) in [(false, "Flat"), (true, "Perspective")] {
                        if ui
                            .selectable_label(camera.perspective == perspective, name)
                            .on_hover_text(if perspective {
                                "Far things look smaller, like a photo · 9"
                            } else {
                                "Orthographic: true sizes, parallel lines stay parallel · 9"
                            })
                            .clicked()
                            && camera.perspective != perspective
                        {
                            picked = Some(Action::Perspective);
                        }
                    }
                });
            });
        });
    picked
}

use crate::commands::Action;

/// The standard views: command, name, shortcut.
pub const VIEWS: [(Action, &str, &str); 7] = [
    (Action::ViewTop, "Top", "5"),
    (Action::ViewBottom, "Bottom", "⇧5"),
    (Action::ViewFront, "Front", "6"),
    (Action::ViewBack, "Back", "⇧6"),
    (Action::ViewLeft, "Left", "⇧7"),
    (Action::ViewRight, "Right", "7"),
    (Action::ViewIso, "Isometric", "8"),
];

/// Yaw and pitch for a standard view.
pub fn angles(action: Action) -> Option<(f32, f32)> {
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};
    Some(match action {
        Action::ViewTop => (0., FRAC_PI_2),
        Action::ViewBottom => (0., -FRAC_PI_2),
        Action::ViewFront => (0., 0.),
        Action::ViewBack => (PI, 0.),
        Action::ViewLeft => (FRAC_PI_2, 0.),
        Action::ViewRight => (-FRAC_PI_2, 0.),
        Action::ViewIso => (-FRAC_PI_4, 0.6155),
        _ => return None,
    })
}

/// The standard view the camera is at, or "Custom" after orbiting.
pub fn view_name(camera: &crate::camera::Camera) -> &'static str {
    use std::f32::consts::TAU;
    VIEWS
        .iter()
        .find(|(action, ..)| {
            angles(*action).is_some_and(|(yaw, pitch)| {
                let turn = (camera.yaw - yaw).rem_euclid(TAU);
                // Straight up or down, the turn only spins the picture.
                let flat = pitch.abs() > 1.5;
                (camera.pitch - pitch).abs() < 0.01 && (flat || turn < 0.01 || turn > TAU - 0.01)
            })
        })
        .map_or("Custom", |(_, name, _)| name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera;
    use crate::commands::shortcut;

    #[test]
    fn every_side_has_a_view_and_a_key() {
        let mut camera = Camera::default();
        assert_eq!(view_name(&camera), "Custom");
        for (action, name, _) in VIEWS {
            let (yaw, pitch) = angles(action).unwrap();
            camera.yaw = yaw;
            camera.pitch = pitch;
            assert_eq!(view_name(&camera), name);
        }
        // A full turn later it's still the same side.
        camera.yaw = std::f32::consts::PI + std::f32::consts::TAU;
        camera.pitch = 0.;
        assert_eq!(view_name(&camera), "Back");
        // Shift turns 5 into %, 6 into ^, 7 into &.
        assert_eq!(shortcut("%", false, true), Some(Action::ViewBottom));
        assert_eq!(shortcut("^", false, true), Some(Action::ViewBack));
        assert_eq!(shortcut("&", false, true), Some(Action::ViewLeft));
        assert_eq!(shortcut("5", false, false), Some(Action::ViewTop));
    }
}

/// The section view's bar, above the camera bar: which way to cut, where
/// (slide or type, in mm), which side to keep, and Off.
pub fn section_bar(
    ctx: &egui::Context,
    viewport: egui::Rect,
    axis: &mut Option<usize>,
    at: &mut Option<f64>,
    flip: &mut bool,
    range: Option<(f64, f64)>,
) {
    let Some(current) = *axis else {
        return;
    };
    egui::Area::new(egui::Id::new("section-bar"))
        .order(egui::Order::Middle)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(egui::pos2(viewport.left() + 96., viewport.bottom() - 56.))
        .show(ctx, |ui| {
            egui::Frame::popup(&ctx.style()).inner_margin(4.).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Section");
                    let mut chosen = current;
                    for (k, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                        ui.selectable_value(&mut chosen, k, name);
                    }
                    if chosen != current {
                        *axis = Some(chosen);
                        *at = None;
                    }
                    if let Some((low, high)) = range {
                        let mut value = at.unwrap_or(0.5 * (low + high)).clamp(low, high);
                        let before = value;
                        ui.add(
                            egui::Slider::new(&mut value, low..=high)
                                .suffix(" mm")
                                .max_decimals(2),
                        )
                        .on_hover_text("Where the cut is. Drag, or click the number to type it.");
                        if value != before {
                            *at = Some(value);
                        }
                    }
                    ui.selectable_value(flip, false, "Keep low")
                        .on_hover_text("Show the side with the lower numbers (left, front or bottom)");
                    ui.selectable_value(flip, true, "Keep high")
                        .on_hover_text("Show the side with the higher numbers (right, back or top)");
                    if ui.button("Off").clicked() {
                        *axis = None;
                        *at = None;
                    }
                });
            });
        });
}
