use egui::{Color32, Context, Stroke, Visuals};

pub const ACCENT: Color32 = Color32::from_rgb(41, 105, 195);

pub fn apply(ctx: &Context) {
    #[cfg(target_os = "macos")]
    if let Ok(system_font) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert(
            "macOS system".into(),
            egui::FontData::from_owned(system_font),
        );
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "macOS system".into());
        ctx.set_fonts(fonts);
    }
    let mut style = (*ctx.style()).clone();
    let mut dark = Visuals::dark();
    dark.panel_fill = Color32::from_rgb(32, 33, 36);
    dark.window_fill = Color32::from_rgb(43, 44, 48);
    dark.window_stroke = Stroke::new(1., Color32::from_rgb(71, 72, 77));
    dark.window_rounding = 11.0.into();
    dark.menu_rounding = 10.0.into();
    dark.extreme_bg_color = Color32::from_rgb(22, 23, 25);
    dark.faint_bg_color = Color32::from_rgb(49, 50, 54);
    dark.selection.bg_fill = ACCENT;
    dark.selection.stroke = Stroke::new(1., Color32::from_rgb(245, 248, 252));
    dark.hyperlink_color = Color32::from_rgb(128, 183, 255);
    dark.widgets.noninteractive.bg_stroke = Stroke::new(1., Color32::from_rgb(57, 58, 62));
    dark.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(190, 191, 196);
    dark.widgets.inactive.bg_fill = Color32::from_rgb(55, 56, 61);
    dark.widgets.inactive.weak_bg_fill = Color32::from_rgb(45, 46, 50);
    dark.widgets.hovered.bg_fill = Color32::from_rgb(66, 67, 73);
    dark.widgets.hovered.weak_bg_fill = dark.widgets.hovered.bg_fill;
    dark.widgets.active.bg_fill = ACCENT;
    dark.widgets.active.weak_bg_fill = ACCENT;
    dark.widgets.open.bg_fill = dark.widgets.hovered.bg_fill;
    dark.widgets.open.weak_bg_fill = dark.widgets.hovered.bg_fill;
    for widget in [
        &mut dark.widgets.inactive,
        &mut dark.widgets.hovered,
        &mut dark.widgets.active,
        &mut dark.widgets.open,
    ] {
        widget.rounding = 7.0.into();
        widget.bg_stroke = Stroke::NONE;
    }
    style.visuals = dark;
    style.spacing.button_padding = egui::vec2(8., 4.);
    style.spacing.item_spacing = egui::vec2(6., 6.);
    style
        .text_styles
        .insert(egui::TextStyle::Heading, egui::FontId::proportional(17.));
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(13.));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(13.));
    ctx.set_style(style);
}

const OPAQUE_CONTROLS: &str = "opaque-controls";

pub fn opaque_controls(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(egui::Id::new(OPAQUE_CONTROLS)))
        .unwrap_or_else(|| {
            #[cfg(target_os = "macos")]
            {
                crate::mac_menu::reduce_transparency()
            }
            #[cfg(not(target_os = "macos"))]
            {
                false
            }
        })
}

pub fn toggle_transparency(ctx: &Context) {
    let opaque = opaque_controls(ctx);
    ctx.data_mut(|data| data.insert_temp(egui::Id::new(OPAQUE_CONTROLS), !opaque));
}

fn panel_glass(ctx: &Context) -> egui::Frame {
    let alpha = if opaque_controls(ctx) { 255 } else { 204 };
    // Docked panels share the same backdrop and meet without outlines.
    egui::Frame::none().fill(Color32::from_rgba_unmultiplied(37, 38, 43, alpha))
}

pub fn toolbar_frame(ctx: &Context) -> egui::Frame {
    panel_glass(ctx).inner_margin(egui::Margin::symmetric(12., 6.))
}

pub fn status_frame(ctx: &Context) -> egui::Frame {
    panel_glass(ctx).inner_margin(egui::Margin::symmetric(8., 3.))
}

pub fn sidebar_frame(ctx: &Context) -> egui::Frame {
    panel_glass(ctx).inner_margin(egui::Margin::symmetric(12., 10.))
}

pub fn glass(
    ctx: &Context,
    id: &str,
    anchor: egui::Align2,
    position: egui::Pos2,
    width: f32,
    content: impl FnOnce(&mut egui::Ui),
) {
    let opaque = opaque_controls(ctx);
    let alpha = if opaque { 255 } else { 226 };
    egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Middle)
        .fixed_pos(position)
        .pivot(anchor)
        .show(ctx, |ui| {
            let frame = egui::Frame::none()
                .fill(Color32::from_rgba_unmultiplied(38, 39, 43, alpha))
                .stroke(Stroke::new(
                    1.,
                    Color32::from_rgba_unmultiplied(197, 201, 210, 48),
                ))
                .rounding(14.)
                .inner_margin(egui::Margin::symmetric(8., 6.))
                .shadow(egui::epaint::Shadow {
                    offset: egui::vec2(0., 3.),
                    blur: 12.,
                    spread: 0.,
                    color: Color32::from_black_alpha(100),
                });
            let shown = frame.show(ui, |ui| {
                ui.set_min_width(width);
                ui.set_max_width(width);
                content(ui);
            });
            let edge = shown.response.rect;
            ui.painter().add(egui::Shape::line_segment(
                [
                    edge.left_top() + egui::vec2(13., 1.4),
                    edge.right_top() + egui::vec2(-13., 1.4),
                ],
                Stroke::new(1., Color32::from_white_alpha(27)),
            ));
        });
}

#[derive(Clone, Copy)]
pub enum Icon {
    Sidebar,
    Inspector,
    Undo,
    Redo,
    Search,
    Eye,
    EyeOff,
    Lock,
    Unlock,
    Select,
    Extrude,
    Pull,
    Hole,
    Fillet,
    Chamfer,
    Measure,
}

impl Icon {
    pub fn button(
        self,
        ui: &mut egui::Ui,
        label: &str,
        selected: bool,
        show_text: bool,
    ) -> egui::Response {
        let mut button = egui::Button::new("").min_size(if show_text {
            egui::vec2(49., 39.)
        } else {
            egui::vec2(28., 28.)
        });
        if selected {
            button = button.fill(if ui.is_enabled() {
                ACCENT
            } else {
                ui.visuals().faint_bg_color
            });
        }
        let response = ui.add(button);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, selected, label)
        });
        let origin = egui::pos2(
            response.rect.center().x - 8.,
            if show_text {
                response.rect.top() + 5.
            } else {
                response.rect.center().y - 8.
            },
        );
        let colour = if !ui.is_enabled() {
            Color32::from_gray(112)
        } else if selected || response.hovered() {
            Color32::WHITE
        } else {
            Color32::from_rgb(211, 213, 220)
        };
        let painter = ui.painter();
        let stroke = Stroke::new(1.25, colour);
        let point = |[x, y]: [f32; 2]| origin + egui::vec2(x, y);
        let path = |points: &[[f32; 2]]| {
            painter.add(egui::Shape::line(
                points.iter().copied().map(point).collect(),
                stroke,
            ))
        };
        let marker = |centre, radius| painter.circle_stroke(point(centre), radius, stroke);
        let up = || path(&[[8., 11.], [8., 2.], [5., 5.], [8., 2.], [11., 5.]]);
        match self {
            Self::Sidebar | Self::Inspector => {
                path(&[[1., 3.], [15., 3.], [15., 13.], [1., 13.], [1., 3.]]);
                let x = if matches!(self, Self::Sidebar) {
                    6.
                } else {
                    10.
                };
                path(&[[x, 3.], [x, 13.]]);
            }
            Self::Undo | Self::Redo => {
                let points = [
                    [2., 7.],
                    [5., 3.],
                    [2., 7.],
                    [10., 7.],
                    [13., 8.],
                    [14., 10.],
                    [13., 12.],
                    [11., 13.],
                    [8., 13.],
                ];
                let direction = |[x, y]: [f32; 2]| {
                    [
                        if matches!(self, Self::Redo) {
                            16. - x
                        } else {
                            x
                        },
                        y,
                    ]
                };
                path(&points.map(direction));
                path(&[[2., 7.], [6., 10.]].map(direction));
            }
            Self::Search => {
                marker([6.6, 6.6], 4.2);
                path(&[[10., 10.], [14., 14.]]);
            }
            Self::Eye | Self::EyeOff => {
                path(&[
                    [1., 8.],
                    [4., 5.],
                    [8., 4.],
                    [12., 5.],
                    [15., 8.],
                    [12., 11.],
                    [8., 12.],
                    [4., 11.],
                    [1., 8.],
                ]);
                marker([8., 8.], 1.6);
                if matches!(self, Self::EyeOff) {
                    path(&[[2., 14.], [14., 2.]]);
                }
            }
            Self::Lock | Self::Unlock => {
                path(&[[4., 7.], [12., 7.], [12., 14.], [4., 14.], [4., 7.]]);
                if matches!(self, Self::Lock) {
                    path(&[[6., 7.], [6., 4.], [7., 2.], [9., 2.], [10., 4.], [10., 7.]]);
                } else {
                    path(&[[6., 7.], [6., 4.], [7., 2.], [9., 2.], [10., 4.]]);
                }
            }
            Self::Select => {
                path(&[[3., 2.], [13., 9.], [8., 9.], [6., 14.], [3., 2.]]);
            }
            Self::Extrude => {
                path(&[
                    [2., 11.],
                    [8., 8.],
                    [14., 11.],
                    [8., 14.],
                    [2., 11.],
                    [2., 13.],
                    [8., 16.],
                    [14., 13.],
                    [14., 11.],
                ]);
                up();
            }
            Self::Pull => {
                path(&[[2., 10.], [8., 7.], [14., 10.], [8., 13.], [2., 10.]]);
                up();
            }
            Self::Hole => {
                path(&[
                    [1., 7.],
                    [8., 3.],
                    [15., 7.],
                    [15., 10.],
                    [8., 14.],
                    [1., 10.],
                    [1., 7.],
                ]);
                marker([8., 8.], 2.1);
            }
            Self::Fillet => {
                path(&[
                    [2., 14.],
                    [2., 3.],
                    [9., 3.],
                    [11.3, 3.6],
                    [13., 5.2],
                    [14., 7.8],
                    [14., 14.],
                    [2., 14.],
                ]);
            }
            Self::Chamfer => {
                path(&[
                    [2., 14.],
                    [2., 3.],
                    [9., 3.],
                    [14., 8.],
                    [14., 14.],
                    [2., 14.],
                ]);
            }
            Self::Measure => {
                path(&[[1., 9.], [10., 1.], [15., 6.], [6., 14.], [1., 9.]]);
                for x in [5., 8., 11.] {
                    path(&[[x, 10. - x * 0.7], [x + 2., 12. - x * 0.7]]);
                }
            }
        }
        if show_text {
            painter.text(
                egui::pos2(response.rect.center().x, response.rect.bottom() - 4.),
                egui::Align2::CENTER_BOTTOM,
                label,
                egui::FontId::proportional(11.),
                colour,
            );
        }
        if response.has_focus() {
            painter.rect_stroke(
                response.rect.shrink(1.),
                7.,
                Stroke::new(1., Color32::from_rgb(151, 201, 255)),
            );
        }
        response
    }
}

pub fn sketch_icon(ui: &egui::Ui, rect: egui::Rect) {
    let origin = egui::pos2(rect.left() + 7., rect.center().y - 7.);
    let path = [
        [1., 13.],
        [2., 9.],
        [10., 1.],
        [13., 4.],
        [5., 12.],
        [1., 13.],
    ];
    ui.painter().add(egui::Shape::line(
        path.into_iter()
            .map(|[x, y]| origin + egui::vec2(x, y))
            .collect(),
        Stroke::new(1.25, Color32::from_rgb(211, 213, 220)),
    ));
}

pub fn transport(ui: &mut egui::Ui, playing: bool, time: &mut f64, end: f64) -> (bool, bool, bool) {
    let result = ui.horizontal(|ui| {
        let toggle = ui.button(if playing { "Pause" } else { "Play" }).clicked();
        let replay = ui.button("Replay").clicked();
        ui.label(egui::RichText::new(format!("{:.2} / {end:.2} s", *time)).monospace());
        let scrubbed = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = ui.available_width().max(30.);
                ui.add(egui::Slider::new(time, 0.0..=end).show_value(false))
                    .on_hover_text("Scrub simulation time")
                    .changed()
            })
            .inner;
        (toggle, replay, scrubbed)
    });
    result.inner
}
