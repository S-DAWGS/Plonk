use egui::{Color32, Context, Stroke, Visuals};

#[path = "theme_colours.rs"]
pub mod colours;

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
    colours::load();
    restyle(ctx);
}

/// Build the app's look; Touch mode makes every control finger-sized.
pub fn restyle(ctx: &Context) {
    let touch = touch_mode(ctx);
    let mut style = (*ctx.style()).clone();
    style.visuals = visuals(colours::active());
    // About 44 points is the smallest comfortable finger target.
    let (padding, spacing, interact, text) = if touch {
        (
            egui::vec2(14., 10.),
            egui::vec2(10., 10.),
            egui::vec2(44., 40.),
            17.,
        )
    } else {
        (
            egui::vec2(8., 4.),
            egui::vec2(6., 6.),
            egui::vec2(40., 18.),
            13.,
        )
    };
    style.spacing.button_padding = padding;
    style.spacing.item_spacing = spacing;
    style.spacing.interact_size = interact;
    style.spacing.icon_width = if touch { 22. } else { 14. };
    style.spacing.combo_height = if touch { 400. } else { 200. };
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::proportional(text + 4.),
    );
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(text));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(text));
    ctx.set_style(style);
}

fn visuals(p: colours::Palette) -> Visuals {
    let mut dark = Visuals::dark();
    dark.panel_fill = Color32::from_rgb(32, 33, 36);
    dark.window_fill = Color32::from_rgb(43, 44, 48);
    dark.window_stroke = Stroke::new(1., Color32::from_rgb(71, 72, 77));
    dark.window_rounding = 11.0.into();
    dark.menu_rounding = 10.0.into();
    dark.extreme_bg_color = Color32::from_rgb(22, 23, 25);
    dark.faint_bg_color = Color32::from_rgb(49, 50, 54);
    dark.selection.stroke = Stroke::new(1., Color32::from_rgb(245, 248, 252));
    dark.hyperlink_color = Color32::from_rgb(128, 183, 255);
    dark.widgets.noninteractive.bg_stroke = Stroke::new(1., Color32::from_rgb(57, 58, 62));
    dark.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(190, 191, 196);
    dark.widgets.inactive.bg_fill = Color32::from_rgb(55, 56, 61);
    dark.widgets.inactive.weak_bg_fill = Color32::from_rgb(45, 46, 50);
    dark.widgets.hovered.bg_fill = Color32::from_rgb(66, 67, 73);
    dark.widgets.hovered.weak_bg_fill = dark.widgets.hovered.bg_fill;
    dark.widgets.open.bg_fill = dark.widgets.hovered.bg_fill;
    dark.widgets.open.weak_bg_fill = dark.widgets.hovered.bg_fill;
    if !p.dark_base() {
        dark = if p.light() {
            Visuals::light()
        } else {
            Visuals::dark()
        };
        dark.panel_fill = p.panel();
        dark.window_fill = p.panel();
        dark.window_rounding = 11.0.into();
        dark.menu_rounding = 10.0.into();
        dark.widgets.noninteractive.fg_stroke.color = colours::ink(p.panel());
    }
    dark.selection.bg_fill = p.accent();
    dark.selection.stroke.color = colours::ink(p.accent());
    // egui also uses the active button foreground for headings on panels.
    let pressed = if colours::ink(p.accent()) == colours::ink(p.panel()) {
        p.accent()
    } else {
        p.panel()
    };
    dark.widgets.active.bg_fill = pressed;
    dark.widgets.active.weak_bg_fill = pressed;
    for widget in [
        &mut dark.widgets.inactive,
        &mut dark.widgets.hovered,
        &mut dark.widgets.active,
        &mut dark.widgets.open,
    ] {
        widget.fg_stroke.color = colours::ink(widget.bg_fill);
        widget.rounding = 7.0.into();
        widget.bg_stroke = Stroke::NONE;
    }
    dark
}

const TOUCH_MODE: &str = "touch-mode";

fn touch_file() -> std::path::PathBuf {
    crate::recovery::application_data().join("touch-mode.txt")
}

/// Big controls and the on-screen key bar, for fingers and Apple Pencil.
/// Saved between launches.
pub fn touch_mode(ctx: &Context) -> bool {
    if let Some(on) = ctx.data(|data| data.get_temp::<bool>(egui::Id::new(TOUCH_MODE))) {
        return on;
    }
    let on = std::fs::read_to_string(touch_file()).is_ok_and(|t| t.trim() == "on");
    ctx.data_mut(|data| data.insert_temp(egui::Id::new(TOUCH_MODE), on));
    on
}

pub fn set_touch_mode(ctx: &Context, on: bool) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::new(TOUCH_MODE), on));
    let _ = std::fs::create_dir_all(crate::recovery::application_data());
    let _ = std::fs::write(touch_file(), if on { "on\n" } else { "off\n" });
    restyle(ctx);
}

const PANEL_OPACITY: &str = "panel-opacity";
const SEE_THROUGH: &str = "panel-opacity-see-through";
/// Panels are a little see-through unless the user (or macOS) says otherwise.
const DEFAULT_OPACITY: f32 = 0.8;
pub const MIN_OPACITY: f32 = 0.3;

fn opacity_file() -> std::path::PathBuf {
    crate::recovery::application_data().join("panel-opacity.txt")
}

/// How solid the panels are, from 0.3 (very see-through) to 1 (solid). Saved
/// between launches; the first time it follows macOS's Reduce Transparency.
pub fn panel_opacity(ctx: &Context) -> f32 {
    if let Some(v) = ctx.data(|data| data.get_temp::<f32>(egui::Id::new(PANEL_OPACITY))) {
        return v;
    }
    let saved = std::fs::read_to_string(opacity_file())
        .ok()
        .and_then(|text| text.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite());
    let system_solid = {
        #[cfg(target_os = "macos")]
        {
            crate::mac_menu::reduce_transparency()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    };
    let v = saved
        .unwrap_or(if system_solid { 1. } else { DEFAULT_OPACITY })
        .clamp(MIN_OPACITY, 1.);
    ctx.data_mut(|data| data.insert_temp(egui::Id::new(PANEL_OPACITY), v));
    v
}

pub fn set_panel_opacity(ctx: &Context, v: f32) {
    let v = v.clamp(MIN_OPACITY, 1.);
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::new(PANEL_OPACITY), v);
        if v < 0.999 {
            data.insert_temp(egui::Id::new(SEE_THROUGH), v);
        }
    });
    let _ = std::fs::create_dir_all(crate::recovery::application_data());
    let _ = std::fs::write(opacity_file(), format!("{v:.2}\n"));
}

pub fn opaque_controls(ctx: &Context) -> bool {
    panel_opacity(ctx) >= 0.999
}

/// The View menu's Reduce Transparency: solid, or back to the last
/// see-through setting.
pub fn toggle_transparency(ctx: &Context) {
    if opaque_controls(ctx) {
        let before = ctx
            .data(|data| data.get_temp::<f32>(egui::Id::new(SEE_THROUGH)))
            .unwrap_or(DEFAULT_OPACITY);
        set_panel_opacity(ctx, before);
    } else {
        set_panel_opacity(ctx, 1.);
    }
}

fn alpha(opacity: f32) -> u8 {
    (opacity.clamp(0., 1.) * 255.).round() as u8
}

fn glass_colour(alpha: u8) -> Color32 {
    let [r, g, b, _] = colours::active().panel().to_array();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

fn panel_glass(ctx: &Context) -> egui::Frame {
    let alpha = alpha(panel_opacity(ctx));
    // Docked panels share the same backdrop and meet without outlines.
    egui::Frame::none().fill(glass_colour(alpha))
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
    // Floating glass stays a bit more solid than docked panels, so it reads
    // over the model: 80% panels give 89% glass.
    let opacity = panel_opacity(ctx);
    let alpha = alpha(opacity + (1. - opacity) * 0.45);
    egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Middle)
        .fixed_pos(position)
        .pivot(anchor)
        .show(ctx, |ui| {
            let frame = egui::Frame::none()
                .fill(glass_colour(alpha))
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
                ui.visuals().selection.bg_fill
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
        } else if selected {
            ui.visuals().selection.stroke.color
        } else {
            ui.visuals().text_color()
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
