//! Viewport display modes. The projected scene remains pickable in every mode.

use crate::camera::Camera;
use crate::commands::Action;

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
/// look from, flat or perspective, and the pinned view.
pub fn camera_bar(
    ctx: &egui::Context,
    viewport: egui::Rect,
    camera: &Camera,
    plane: &mut PlaneView,
    pinned: &PinnedView,
) -> (Option<Action>, Option<PlaneChoice>, Option<PinChoice>) {
    plane.reconcile(camera);
    let mut picked = None;
    let mut plane_choice = None;
    let mut pin_choice = None;
    egui::Area::new(egui::Id::new("camera-toolbar"))
        .order(egui::Order::Middle)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(egui::pos2(viewport.left() + 96., viewport.bottom() - 14.))
        .show(ctx, |ui| {
            egui::Frame::popup(&ctx.style())
                .inner_margin(4.)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_source("viewport-plane-view")
                            .width(104.)
                            .selected_text(plane.label(camera))
                            .show_ui(ui, |ui| {
                                for (action, name) in PLANE_VIEWS {
                                    if ui
                                        .selectable_label(plane.active == Some(action), name)
                                        .clicked()
                                    {
                                        plane_choice = Some(PlaneChoice::Select(action));
                                        ui.close_menu();
                                    }
                                }
                                if plane.active.is_some() && ui.button("Return to orbit").clicked()
                                {
                                    plane_choice = Some(PlaneChoice::Orbit);
                                    ui.close_menu();
                                }
                            })
                            .response
                            .on_hover_text("Look straight at a plane, without perspective");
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
                                ui.separator();
                                if ui
                                    .button("Pin this view")
                                    .on_hover_text("Save this framing, replacing any pinned view")
                                    .clicked()
                                {
                                    pin_choice = Some(PinChoice::Pin);
                                    ui.close_menu();
                                }
                                if ui
                                    .add_enabled(
                                        pinned.0.is_some(),
                                        egui::Button::new("Recall pinned view"),
                                    )
                                    .clicked()
                                {
                                    pin_choice = Some(PinChoice::Recall);
                                    ui.close_menu();
                                }
                            })
                            .response
                            .on_hover_text("Change the view or pin this framing · 5–8, Shift+5–7");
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
    (picked, plane_choice, pin_choice)
}

pub enum PinChoice {
    Pin,
    Recall,
}

#[derive(Default)]
pub struct PinnedView(Option<(Camera, PlaneView)>);

impl PinnedView {
    pub fn pin(&mut self, camera: &Camera, plane: &PlaneView) {
        self.0 = Some((camera.clone(), *plane));
    }

    pub fn recall(&self, camera: &mut Camera, plane: &mut PlaneView) -> bool {
        let Some((saved_camera, saved_plane)) = &self.0 else {
            return false;
        };
        *camera = saved_camera.clone();
        *plane = *saved_plane;
        true
    }
}

/// Signed directions name the side of the model that the eye is on. Selecting
/// one is camera-only: it never changes a workplane or the model.
pub const PLANE_VIEWS: [(Action, &str); 6] = [
    (Action::ViewRight, "+X · Right"),
    (Action::ViewLeft, "−X · Left"),
    (Action::ViewBack, "+Y · Back"),
    (Action::ViewFront, "−Y · Front"),
    (Action::ViewTop, "+Z · Top"),
    (Action::ViewBottom, "−Z · Bottom"),
];

pub enum PlaneChoice {
    Select(Action),
    Orbit,
}

#[derive(Clone, Copy, Default)]
pub struct PlaneView {
    active: Option<Action>,
    previous_perspective: Option<bool>,
}

impl PlaneView {
    pub fn apply(
        &mut self,
        camera: &mut crate::camera::Camera,
        choice: PlaneChoice,
        request_redraw: impl FnOnce(),
    ) -> &'static str {
        match choice {
            PlaneChoice::Select(action) => self.select(camera, action),
            PlaneChoice::Orbit => {
                self.leave(camera);
            }
        }
        // The current frame has already projected with the previous camera.
        request_redraw();
        projection_status(camera)
    }

    fn select(&mut self, camera: &mut crate::camera::Camera, action: Action) {
        if !PLANE_VIEWS.iter().any(|(a, _)| *a == action) {
            return;
        }
        if self.active.is_none() {
            self.previous_perspective = Some(camera.perspective);
        }
        if let Some((yaw, pitch)) = angles(action) {
            camera.yaw = yaw;
            camera.pitch = pitch;
            camera.perspective = false;
            self.active = Some(action);
        }
    }

    /// Restore only projection when orbiting: the user keeps their current view.
    pub fn leave(&mut self, camera: &mut crate::camera::Camera) -> Option<&'static str> {
        self.active = None;
        camera.perspective = self.previous_perspective.take()?;
        Some(projection_status(camera))
    }

    fn reconcile(&mut self, camera: &crate::camera::Camera) {
        if let Some(action) = self.active {
            if camera.perspective
                || view_name(camera) != VIEWS.iter().find(|(a, _, _)| *a == action).unwrap().1
            {
                self.active = None;
                self.previous_perspective = None;
            }
        }
    }

    fn label(&self, camera: &crate::camera::Camera) -> &'static str {
        self.active
            .filter(|_| !camera.perspective)
            .and_then(|a| PLANE_VIEWS.iter().find(|(b, _)| *b == a).map(|(_, n)| *n))
            .unwrap_or("View plane")
    }
}

pub fn projection_status(camera: &crate::camera::Camera) -> &'static str {
    if camera.perspective {
        "Perspective view"
    } else {
        "Flat (orthographic) view"
    }
}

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
                (camera.pitch - pitch).abs() < 0.01 && (flat || !(0.01..=TAU - 0.01).contains(&turn))
            })
        })
        .map_or("Custom", |(_, name, _)| name)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::shortcut;

    #[test]
    fn recalling_a_close_up_restores_camera_and_preserves_the_active_workplane() {
        use crate::camera::View;
        use cad_model::{Document, PlaneAxis, Workplane};

        let mut doc = Document::default();
        let base = doc.add_workplane(Workplane::new("Base", PlaneAxis::XY, 0.).unwrap());
        let bracket = doc.add_workplane(Workplane::new("Bracket", PlaneAxis::XZ, 6.).unwrap());
        doc.activate_workplane(Some(base)).unwrap();
        let original = Camera {
            yaw: 0.3,
            pitch: 0.7,
            zoom: 4.,
            pan: [0.3, -0.4],
            perspective: true,
            focus: Some(([4., 5., 6.], 9.)),
        };
        let mut camera = original.clone();
        let mut plane = PlaneView::default();
        let mut pinned = PinnedView::default();
        let project = |doc: &Document, camera: &Camera| {
            View::new(doc.bodies(), camera, 1.5)
                .including_workplane(doc.active_workplane())
                .project([4., 6., 8.])
        };
        let framing = project(&doc, &camera);
        pinned.pin(&camera, &plane);

        plane.apply(&mut camera, PlaneChoice::Select(Action::ViewLeft), || {});
        assert_eq!(plane.label(&camera), "−X · Left");
        assert!(!camera.perspective);
        camera.zoom = 2.;
        camera.pan = [0., 0.];
        camera.focus = None;
        doc.activate_workplane(Some(bracket)).unwrap();

        assert!(pinned.recall(&mut camera, &mut plane));
        assert_eq!(camera, original);
        assert_eq!(plane.label(&camera), "View plane");
        assert_eq!(plane.leave(&mut camera), None);
        assert_eq!(doc.active_workplane_index(), Some(bracket));
        assert_eq!(project(&doc, &camera), framing);
    }

    #[test]
    fn pinning_again_replaces_the_view_and_keeps_signed_plane_controls() {
        let mut camera = Camera {
            perspective: true,
            ..Camera::default()
        };
        let mut plane = PlaneView::default();
        let mut pinned = PinnedView::default();
        pinned.pin(&camera, &plane);
        plane.apply(&mut camera, PlaneChoice::Select(Action::ViewBottom), || {});
        let bottom = camera.clone();
        pinned.pin(&camera, &plane);

        for _ in 0..2 {
            plane.apply(&mut camera, PlaneChoice::Orbit, || {});
            assert!(camera.perspective);
            assert!(pinned.recall(&mut camera, &mut plane));
            assert_eq!(camera, bottom);
            assert_eq!(plane.label(&camera), "−Z · Bottom");
        }
    }

    #[test]
    fn signed_plane_views_are_flat_and_preserve_framing() {
        use glam::{Quat, Vec3};
        let expected = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z];
        let zoom = 2.25;
        let pan = [0.3, -0.4];
        let centre = [4., 5., 6.];
        let focus = Some((centre, 9.));
        let aspect = 1.;
        let depth_step = 3.;
        let tolerance = 1e-5;
        let mut camera = Camera {
            perspective: true,
            zoom,
            pan,
            focus,
            ..Camera::default()
        };
        let mut plane = PlaneView::default();
        for ((action, label), direction) in PLANE_VIEWS.into_iter().zip(expected) {
            plane.select(&mut camera, action);
            assert!(!camera.perspective);
            assert_eq!(plane.label(&camera), label);
            assert_eq!(camera.zoom, zoom);
            assert_eq!(camera.pan, pan);
            assert_eq!(camera.focus, focus);
            let rotation = Quat::from_rotation_x(camera.pitch - std::f32::consts::FRAC_PI_2)
                * Quat::from_rotation_z(camera.yaw);
            let eye = rotation.conjugate() * Vec3::Z;
            assert!((eye - direction).length() < tolerance, "{label}: {eye:?}");
            let view = crate::camera::View::new(&[], &camera, aspect);
            let p = view.project(centre);
            let deeper = glam::DVec3::from_array(centre) + direction.as_dvec3() * depth_step;
            let q = view.project(deeper.to_array());
            assert!(
                (p[0] - q[0]).abs() < tolerance && (p[1] - q[1]).abs() < tolerance,
                "{label}: depth must not change screen position"
            );
            assert!(!view.is_perspective());
        }
        assert_eq!(plane.leave(&mut camera), Some("Perspective view"));
        assert!(camera.perspective);
        assert_eq!(plane.label(&camera), "View plane");
        assert_eq!(camera.zoom, zoom);
    }

    #[test]
    fn toolbar_choices_request_a_new_frame_and_report_its_projection() {
        use crate::camera::View;

        let mut camera = Camera {
            perspective: true,
            ..Camera::default()
        };
        let mut plane = PlaneView::default();
        let aspect = 1.;
        let sample = [0., 10., 0.];
        let first = View::new(&[], &camera, aspect);

        let mut redraw = false;
        let status = plane.apply(&mut camera, PlaneChoice::Select(Action::ViewRight), || {
            redraw = true;
        });
        assert!(redraw, "selecting a plane must schedule a fresh frame");
        assert_eq!(status, "Flat (orthographic) view");
        let flat = View::new(&[], &camera, aspect);
        assert!(first.is_perspective());
        assert!(!flat.is_perspective());
        assert_ne!(first.project(sample), flat.project(sample));

        redraw = false;
        let status = plane.apply(&mut camera, PlaneChoice::Orbit, || redraw = true);
        assert!(redraw, "leaving the plane must schedule a fresh frame");
        assert_eq!(status, "Perspective view");
        assert!(View::new(&[], &camera, aspect).is_perspective());
    }

    #[test]
    fn changing_projection_explicitly_does_not_restore_a_stale_choice() {
        let mut camera = Camera::default();
        let mut plane = PlaneView::default();
        plane.select(&mut camera, Action::ViewTop);
        camera.perspective = true;
        plane.reconcile(&camera);
        assert_eq!(plane.leave(&mut camera), None);
        assert!(camera.perspective);
        assert_eq!(plane.label(&camera), "View plane");
    }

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
