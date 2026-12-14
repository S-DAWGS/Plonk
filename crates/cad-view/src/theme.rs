use egui::{Color32, Context, Stroke, Visuals};

#[path = "theme_colours.rs"]
pub mod colours;
#[path = "theme_custom.rs"]
pub mod custom;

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
    if let Some(background) = p.override_of(0) {
        dark.panel_fill = background;
    }
    if p.override_of(1).is_some() {
        dark.window_fill = p.panel();
        dark.widgets.noninteractive.fg_stroke.color = colours::ink(p.panel());
    }
    let selection = p.override_of(3).unwrap_or_else(|| p.accent());
    dark.selection.bg_fill = selection;
    dark.selection.stroke.color = colours::ink(selection);
    if let Some(warning) = p.override_of(7) {
        dark.warn_fg_color = warning;
    }
    if let Some(error) = p.override_of(8) {
        dark.error_fg_color = error;
    }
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
    if let Some(text) = p.override_of(2) {
        dark.override_text_color = Some(text);
        dark.widgets.noninteractive.fg_stroke.color = text;
        for widget in [&mut dark.widgets.inactive, &mut dark.widgets.hovered, &mut dark.widgets.open] {
            widget.fg_stroke.color = text;
        }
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
pub const DEFAULT_OPACITY: f32 = 0.8;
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
    Line,
    SketchRectangle,
    Polygon,
    Circle,
    Arc,
    Spline,
    Trim,
    RoundCorner,
    OffsetOutline,
    Block,
    Revolve,
    Loft,
    Sweep,
    Pipe,
    DripLip,
    Shell,
    Draft,
    OffsetFace,
    OffsetSolid,
    DeleteFace,
    Split,
    Combine,
    Move,
    Rotate,
    Pattern,
    Duplicate,
    Centre,
    Thread,
    Text,
    Mold,
    Enclosure,
    Section,
    FitCheck,
    Motion,
    Simulate,
    Slice,
    TestKit,
    Export3mf,
    ExportStl,
    ExportStep,
    Cura,
}

impl Icon {
    /// The second colour some icons use so they're told apart at a glance:
    /// Fillet's round corner and Chamfer's flat bevel. `light` is the theme's
    /// base, so the colour stays readable on it.
    pub fn accent(self, light: bool) -> Option<Color32> {
        match (self, light) {
            (Self::Fillet, false) => Some(Color32::from_rgb(64, 200, 255)),
            (Self::Fillet, true) => Some(Color32::from_rgb(0, 106, 168)),
            (Self::Chamfer, false) => Some(Color32::from_rgb(255, 160, 64)),
            (Self::Chamfer, true) => Some(Color32::from_rgb(178, 74, 0)),
            _ => None,
        }
    }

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
        let (colour, accent) = Self::colours(ui, selected);
        let painter = ui.painter();
        self.paint(painter, origin, 1., colour, accent.then(|| self.accent(colours::active().light())).flatten());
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

    /// The line colour for an icon on a button, and whether its accent shows
    /// (not on a selected or disabled button, where one colour reads best).
    pub fn colours(ui: &egui::Ui, selected: bool) -> (Color32, bool) {
        if !ui.is_enabled() {
            (Color32::from_gray(112), false)
        } else if selected {
            (ui.visuals().selection.stroke.color, false)
        } else {
            (ui.visuals().text_color(), true)
        }
    }

    /// Draw the icon in a 16 × 16 square at `origin`, `scale` times that size.
    pub fn paint(
        self,
        painter: &egui::Painter,
        origin: egui::Pos2,
        scale: f32,
        colour: Color32,
        accent: Option<Color32>,
    ) {
        let stroke = Stroke::new(1.25 * scale.max(0.8), colour);
        let point = |[x, y]: [f32; 2]| origin + egui::vec2(x, y) * scale;
        let line = |points: &[[f32; 2]], stroke: Stroke| {
            painter.add(egui::Shape::line(
                points.iter().copied().map(point).collect(),
                stroke,
            ))
        };
        let path = |points: &[[f32; 2]]| line(points, stroke);
        let dashed = |points: &[[f32; 2]]| {
            painter.extend(egui::Shape::dashed_line(
                &points.iter().copied().map(point).collect::<Vec<_>>(),
                stroke,
                2. * scale,
                1.6 * scale,
            ))
        };
        let marker = |centre, radius: f32| painter.circle_stroke(point(centre), radius * scale, stroke);
        let dot = |centre, radius: f32| painter.circle_filled(point(centre), radius * scale, colour);
        // Points round an ellipse, angles in degrees, clockwise on screen.
        let ellipse = |[cx, cy]: [f32; 2], [rx, ry]: [f32; 2], from: f32, to: f32| -> Vec<[f32; 2]> {
            (0..=24)
                .map(|k| {
                    let a = (from + (to - from) * k as f32 / 24.).to_radians();
                    [cx + rx * a.cos(), cy + ry * a.sin()]
                })
                .collect()
        };
        let arc = |centre, radius: f32, from, to| ellipse(centre, [radius; 2], from, to);
        let wave = |y: f32, height: f32| -> Vec<[f32; 2]> {
            (0..=20)
                .map(|k| {
                    let t = k as f32 / 20.;
                    [1.5 + 13. * t, y - height * (t * std::f32::consts::TAU).sin()]
                })
                .collect()
        };
        let head = |tip: [f32; 2], [dx, dy]: [f32; 2]| {
            // Two short strokes back from `tip`, opposite the unit direction.
            let (bx, by) = (tip[0] - 2.6 * dx, tip[1] - 2.6 * dy);
            path(&[[bx - 1.8 * dy, by + 1.8 * dx], tip, [bx + 1.8 * dy, by - 1.8 * dx]]);
        };
        let rect = |[x0, y0]: [f32; 2], [x1, y1]: [f32; 2]| {
            path(&[[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]])
        };
        let cube = || {
            path(&[[2., 5.], [8., 2.], [14., 5.], [8., 8.], [2., 5.]]);
            path(&[[2., 5.], [2., 11.], [8., 14.], [14., 11.], [14., 5.]]);
            path(&[[8., 8.], [8., 14.]]);
        };
        let tag = |text: &str| {
            painter.text(
                point([8., 12.]),
                egui::Align2::CENTER_CENTER,
                text,
                egui::FontId::proportional(5.6 * scale),
                colour,
            );
        };
        let export = |text: &str| {
            path(&[[2., 8.], [2., 15.], [14., 15.], [14., 8.]]);
            path(&[[8., 7.], [8., 1.]]);
            head([8., 1.], [0., -1.]);
            tag(text);
        };
        let up = || path(&[[8., 11.], [8., 2.], [5., 5.], [8., 2.], [11., 5.]]);
        let highlight = |points: &[[f32; 2]]| match accent {
            Some(accent) => line(points, Stroke::new(stroke.width * 1.6, accent)),
            None => path(points),
        };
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
                path(&[[9., 3.], [2., 3.], [2., 14.], [14., 14.], [14., 7.8]]);
                highlight(&[[9., 3.], [11.3, 3.6], [13., 5.2], [14., 7.8]]);
            }
            Self::Chamfer => {
                path(&[[9., 3.], [2., 3.], [2., 14.], [14., 14.], [14., 8.]]);
                highlight(&[[9., 3.], [14., 8.]]);
            }
            Self::Measure => {
                path(&[[1., 9.], [10., 1.], [15., 6.], [6., 14.], [1., 9.]]);
                for x in [5., 8., 11.] {
                    path(&[[x, 10. - x * 0.7], [x + 2., 12. - x * 0.7]]);
                }
            }
            Self::Line => {
                path(&[[2.5, 13.5], [13.5, 2.5]]);
                dot([2.5, 13.5], 1.4);
                dot([13.5, 2.5], 1.4);
            }
            Self::SketchRectangle => {
                rect([2., 4.], [14., 12.]);
                dot([2., 4.], 1.4);
                dot([14., 12.], 1.4);
            }
            Self::Polygon => {
                path(&ellipse([8., 8.], [6.5, 6.5], -90., 270.).iter().step_by(4).copied().collect::<Vec<_>>());
            }
            Self::Circle => {
                marker([8., 8.], 6.);
                dot([8., 8.], 1.);
            }
            Self::Arc => {
                path(&arc([8., 11.], 6., 180., 360.));
                dot([2., 11.], 1.3);
                dot([14., 11.], 1.3);
                dot([8., 11.], 0.9);
            }
            Self::Spline => {
                path(&wave(8., 4.5));
                dot([1.5, 8.], 1.3);
                dot([14.5, 8.], 1.3);
            }
            Self::Trim => {
                path(&[[1., 8.], [5., 8.]]);
                path(&[[11., 8.], [15., 8.]]);
                dashed(&[[5., 8.], [11., 8.]]);
                path(&[[5., 2.], [5., 14.]]);
                path(&[[11., 2.], [11., 14.]]);
            }
            Self::RoundCorner => {
                path(&[[3., 14.], [3., 9.]]);
                path(&arc([9., 9.], 6., 180., 270.));
                path(&[[9., 3.], [14., 3.]]);
            }
            Self::OffsetOutline => {
                path(&[[2., 10.], [6., 3.], [10., 9.], [14., 3.]]);
                dashed(&[[2., 14.], [6., 7.], [10., 13.], [14., 7.]]);
            }
            Self::Block => cube(),
            Self::Revolve => {
                dashed(&[[5., 1.], [5., 15.]]);
                path(&[[7., 3.], [12., 3.], [12., 10.], [7., 10.], [7., 3.]]);
                let turn = ellipse([5., 13.], [8., 1.8], 200., 520.);
                path(&turn);
                head(turn[turn.len() - 1], [-1., 0.]);
            }
            Self::Loft => {
                path(&ellipse([8., 12.5], [6., 2.], 0., 360.));
                path(&ellipse([8., 3.5], [3., 1.2], 0., 360.));
                path(&[[2., 12.5], [5., 3.5]]);
                path(&[[14., 12.5], [11., 3.5]]);
            }
            Self::Sweep => {
                let curve: Vec<[f32; 2]> = (0..=16)
                    .map(|k| {
                        let t = k as f32 / 16.;
                        let s = 1. - t;
                        [s * s * 3. + 2. * s * t * 3. + t * t * 13.5, s * s * 13. + 2. * s * t * 2.5 + t * t * 2.5]
                    })
                    .collect();
                dashed(&curve);
                marker([3., 13.], 2.4);
                path(&ellipse([13.5, 2.5], [1., 2.2], 0., 360.));
            }
            Self::Pipe => {
                path(&arc([2., 14.], 7., 270., 360.));
                path(&arc([2., 14.], 11., 270., 360.));
                path(&[[2., 3.], [2., 7.]]);
                path(&[[9., 14.], [13., 14.]]);
            }
            Self::DripLip => {
                path(&[[2., 4.], [11., 4.], [11., 13.], [8., 13.], [8., 7.], [2., 7.], [2., 4.]]);
                dashed(&[[2., 10.], [8., 10.]]);
            }
            Self::Shell => {
                cube();
                path(&[[5., 5.], [8., 3.5], [11., 5.], [8., 6.5], [5., 5.]]);
            }
            Self::Draft => {
                path(&[[5., 3.], [11., 3.], [14., 14.], [2., 14.], [5., 3.]]);
                dashed(&[[11., 3.], [11., 14.]]);
            }
            Self::OffsetFace => {
                rect([2., 4.], [8., 13.]);
                path(&[[8.5, 8.5], [15., 8.5]]);
                head([15., 8.5], [1., 0.]);
            }
            Self::OffsetSolid => {
                rect([5., 5.], [11., 11.]);
                dashed(&[[2., 2.], [14., 2.], [14., 14.], [2., 14.], [2., 2.]]);
            }
            Self::DeleteFace => {
                cube();
                path(&[[6., 3.8], [10., 6.2]]);
                path(&[[10., 3.8], [6., 6.2]]);
            }
            Self::Split => {
                rect([1.5, 4.], [7., 14.]);
                rect([9., 2.], [14.5, 12.]);
            }
            Self::Combine => {
                marker([6., 8.], 4.5);
                marker([10., 8.], 4.5);
            }
            Self::Move => {
                path(&[[8., 1.], [8., 15.]]);
                path(&[[1., 8.], [15., 8.]]);
                head([8., 1.], [0., -1.]);
                head([8., 15.], [0., 1.]);
                head([1., 8.], [-1., 0.]);
                head([15., 8.], [1., 0.]);
            }
            Self::Rotate => {
                let turn = arc([8., 8.], 5.5, -60., 240.);
                path(&turn);
                head(turn[turn.len() - 1], [0.87, -0.5]);
            }
            Self::Pattern => {
                for [x, y] in [[2., 2.], [9.5, 2.], [2., 9.5], [9.5, 9.5]] {
                    rect([x, y], [x + 4.5, y + 4.5]);
                }
            }
            Self::Duplicate => {
                rect([2., 5.], [10., 14.]);
                path(&[[6., 5.], [6., 2.], [14., 2.], [14., 10.], [10., 10.]]);
            }
            Self::Centre => {
                marker([8., 8.], 5.);
                for [a, b] in [[[8., 1.], [8., 5.]], [[8., 11.], [8., 15.]], [[1., 8.], [5., 8.]], [[11., 8.], [15., 8.]]] {
                    path(&[a, b]);
                }
                dot([8., 8.], 1.);
            }
            Self::Thread => {
                rect([5., 1.5], [11., 14.5]);
                for y in [5., 8., 11., 14.] {
                    path(&[[5., y], [11., y - 2.5]]);
                }
            }
            Self::Text => {
                path(&[[3., 4.], [3., 2.5], [13., 2.5], [13., 4.]]);
                path(&[[8., 2.5], [8., 14.]]);
                path(&[[6., 14.], [10., 14.]]);
            }
            Self::Mold => {
                rect([2., 3.], [14., 13.]);
                path(&[[2., 8.], [14., 8.]]);
                marker([8., 8.], 2.5);
                path(&[[8., 3.], [8., 5.5]]);
            }
            Self::Enclosure => {
                path(&[[2., 8.], [2., 14.], [14., 14.], [14., 8.]]);
                rect([1.5, 3.5], [14.5, 6.]);
                dot([4.5, 11.], 1.);
                dot([11.5, 11.], 1.);
            }
            Self::Section => {
                rect([2., 2.], [14., 14.]);
                path(&[[2., 14.], [14., 2.]]);
                path(&[[6., 14.], [14., 6.]]);
                path(&[[10., 14.], [14., 10.]]);
            }
            Self::FitCheck => {
                rect([1., 4.], [5.5, 12.]);
                rect([10.5, 4.], [15., 12.]);
                path(&[[6.5, 8.], [9.5, 8.]]);
                head([6.5, 8.], [-1., 0.]);
                head([9.5, 8.], [1., 0.]);
            }
            Self::Motion => {
                path(&[[2., 13.], [8., 13.]]);
                path(&[[8., 13.], [12., 3.5]]);
                dashed(&[[8., 13.], [14.5, 8.]]);
                marker([8., 13.], 1.6);
            }
            Self::Simulate => {
                for y in [3.5, 8., 12.5] {
                    path(&wave(y, 1.6));
                }
            }
            Self::Slice => {
                for (y, inset) in [(14., 1.), (11., 2.5), (8., 4.), (5., 5.5)] {
                    path(&[[inset, y], [16. - inset, y]]);
                }
                path(&[[7., 1.], [9., 1.], [8., 3.], [7., 1.]]);
            }
            Self::TestKit => {
                rect([2., 2.], [14., 14.]);
                marker([6., 6.], 2.);
                path(&[[7., 11.], [9., 13.], [13., 8.5]]);
            }
            Self::Export3mf => export("3MF"),
            Self::ExportStl => export("STL"),
            Self::ExportStep => export("STEP"),
            Self::Cura => {
                path(&[[5., 1.5], [11., 1.5], [11., 5.], [9., 8.], [7., 8.], [5., 5.], [5., 1.5]]);
                path(&[[2., 14.5], [14., 14.5]]);
                path(&[[4.5, 12.], [11.5, 12.]]);
            }
        }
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
