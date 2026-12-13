//! Saved interface and model colours. The renderer reads the active palette on the UI thread.
use egui::{Color32, Context};
use std::cell::Cell;

const LEGACY_DARK_ACCENT: [u8; 3] = [41, 105, 195];
const CLAY_DARK_ACCENT: [u8; 3] = [171, 77, 46];
const PALETTE_VERSION: &str = "palette-version=2";

const NAMES: [&str; 6] = [
    "Dark",
    "Light",
    "Midnight blue",
    "Sakura",
    "Matcha",
    "High contrast",
];
const LABELS: [&str; 6] = [
    "Accent",
    "Viewport",
    "Top and bottom",
    "Front and back",
    "Left and right",
    "Curved faces",
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    preset: usize,
    colours: [[u8; 3]; 6],
}

const fn preset(index: usize) -> Palette {
    let colours = match index {
        1 => [
            [28, 91, 171],
            [223, 229, 236],
            [113, 160, 211],
            [88, 164, 153],
            [194, 157, 112],
            [196, 120, 99],
        ],
        2 => [
            [104, 144, 244],
            [21, 30, 56],
            [110, 149, 222],
            [81, 166, 171],
            [211, 177, 128],
            [193, 123, 115],
        ],
        3 => [
            [166, 58, 107],
            [244, 221, 231],
            [193, 149, 188],
            [157, 182, 170],
            [214, 179, 148],
            [202, 116, 143],
        ],
        4 => [
            [65, 109, 55],
            [222, 233, 210],
            [155, 185, 135],
            [114, 166, 151],
            [199, 172, 121],
            [182, 128, 104],
        ],
        5 => [
            [255, 211, 50],
            [18, 18, 18],
            [124, 190, 255],
            [91, 225, 180],
            [255, 219, 127],
            [255, 146, 117],
        ],
        _ => [
            CLAY_DARK_ACCENT,
            [53, 57, 66],
            [142, 181, 215],
            [118, 189, 184],
            [209, 186, 153],
            [221, 158, 129],
        ],
    };
    Palette {
        preset: index,
        colours,
    }
}
thread_local! { static ACTIVE: Cell<Palette> = const { Cell::new(preset(0)) }; }
pub fn active() -> Palette {
    ACTIVE.with(Cell::get)
}

impl Palette {
    pub fn dark_base(self) -> bool {
        self.preset == 0
    }
    pub fn light(self) -> bool {
        matches!(self.preset, 1 | 3 | 4)
    }
    pub fn panel(self) -> Color32 {
        let [r, g, b] = [
            [37, 38, 43],
            [246, 248, 251],
            [29, 39, 66],
            [251, 237, 243],
            [237, 244, 228],
            [8, 8, 8],
        ][self.preset];
        Color32::from_rgb(r, g, b)
    }
    /// The default Dark preset, unchanged.
    pub fn is_default_dark(self) -> bool {
        self.preset == 0
    }

    pub fn accent(self) -> Color32 {
        let [r, g, b] = self.colours[0];
        Color32::from_rgb(r, g, b)
    }
    pub fn linear(self, index: usize) -> [f32; 3] {
        self.colours[index].map(egui::ecolor::linear_f32_from_gamma_u8)
    }
    fn encode(self) -> String {
        let mut text = format!("preset={}\n{PALETTE_VERSION}\n", NAMES[self.preset]);
        for (label, [r, g, b]) in LABELS.into_iter().zip(self.colours) {
            text.push_str(&format!("{label}={r:02x}{g:02x}{b:02x}\n"));
        }
        text
    }
    fn decode(text: &str) -> Self {
        let index = text
            .lines()
            .filter_map(|l| l.strip_prefix("preset="))
            .find_map(|v| NAMES.iter().position(|&name| name == v))
            .unwrap_or(0);
        let mut p = preset(index);
        for (key, v) in text.lines().filter_map(|l| l.split_once('=')) {
            if let Some(i) = LABELS.iter().position(|s| *s == key) {
                if v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()) {
                    let bytes = u32::from_str_radix(v, 16).unwrap().to_be_bytes();
                    p.colours[i] = [bytes[1], bytes[2], bytes[3]];
                }
            }
        }
        // Update the old stock Dark palette, not other presets or edited colours.
        // A newly saved custom palette can still deliberately use the old blue.
        let mut legacy_dark = preset(0);
        legacy_dark.colours[0] = LEGACY_DARK_ACCENT;
        if p == legacy_dark && !text.lines().any(|line| line == PALETTE_VERSION) {
            return preset(0);
        }
        p
    }
}

fn luminance(c: Color32) -> f32 {
    let [r, g, b, _] = egui::Rgba::from(c).to_array();
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
pub fn ink(bg: Color32) -> Color32 {
    if luminance(bg) > 0.179 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

pub fn load() {
    let path = crate::recovery::application_data().join("theme.txt");
    let p = std::fs::read_to_string(path).map_or(preset(0), |s| Palette::decode(&s));
    ACTIVE.with(|a| a.set(p));
}

fn save(ctx: &Context, p: Palette) {
    ACTIVE.with(|a| a.set(p));
    let dir = crate::recovery::application_data();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("theme.txt"), p.encode());
    super::restyle(ctx);
    ctx.request_repaint();
}

/// The bundled colour themes, in menu order.
pub fn preset_names() -> [&'static str; 6] {
    NAMES
}

/// Which bundled theme is active (0 is Dark).
pub fn current_preset() -> usize {
    active().preset
}

/// Switch to a bundled theme and save it, as View > Theme does.
pub fn choose_preset(ctx: &Context, index: usize) {
    save(ctx, preset(index.min(NAMES.len() - 1)));
}

pub fn menu(ctx: &Context, tag: i32) {
    if tag == 46 {
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("custom-theme"), true));
    } else if (40..46).contains(&tag) {
        save(ctx, preset((tag - 40) as usize));
    }
}
pub fn editor(ctx: &Context) {
    let id = egui::Id::new("custom-theme");
    let mut open = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if !open {
        return;
    }
    let old = active();
    let mut next = old;
    egui::Window::new("Custom theme")
        .open(&mut open)
        .resizable(false)
        .show(ctx, |ui| {
            for (label, rgb) in LABELS.into_iter().zip(&mut next.colours) {
                ui.horizontal(|ui| {
                    ui.color_edit_button_srgb(rgb);
                    ui.label(label);
                });
            }
            if ui
                .button("Reset")
                .on_hover_text(format!("Restore the {} colours", NAMES[old.preset]))
                .clicked()
            {
                next = preset(old.preset);
            }
        });
    if old != next {
        save(ctx, next);
    }
    ctx.data_mut(|d| d.insert_temp(id, open));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_dark_uses_clay_selection_and_white_foreground() {
        let desired = Color32::from_rgb(171, 77, 46);
        let saved_default = "preset=Dark\nAccent=2969c3\nViewport=353942\n";
        let customized_dark = "preset=Dark\nAccent=2969c3\nViewport=121212\n";
        assert_eq!(preset(0).accent(), desired);
        assert_eq!(Palette::decode(saved_default).accent(), desired);
        assert_eq!(Palette::decode(customized_dark).accent(), Color32::from_rgb(41, 105, 195));
        let mut deliberately_blue = preset(0);
        deliberately_blue.colours[0] = LEGACY_DARK_ACCENT;
        assert_eq!(Palette::decode(&deliberately_blue.encode()), deliberately_blue);
        assert_eq!(ink(desired), Color32::WHITE);
        assert!((1.05 / (luminance(desired) + 0.05)) >= 4.5);
    }

    #[test]
    fn custom_colours_round_trip_and_invalid_lines_are_ignored() {
        for i in 0..6 {
            let mut p = preset(i);
            p.colours[2] = [17, 99, 250];
            assert_eq!(
                Palette::decode(&(p.encode() + "Top and bottom=猫猫\nAccent=nothex\n")),
                p
            );
        }
        assert_eq!(Palette::decode("preset=unknown\njunk"), preset(0));
    }
    #[test]
    fn viewport_strokes_cover_bundled_and_custom_palettes() {
        for (index, name) in NAMES.into_iter().enumerate() {
            crate::render::assert_viewport_contrast(preset(index), name);
            crate::render::assert_grid_axis_contrast(preset(index), name);
        }
        crate::render::assert_viewport_contrast(
            Palette::decode("preset=unknown\nAccent=000000\nViewport=7f7f7f\nTop and bottom=000000\nFront and back=ffffff"),
            "custom",
        );
    }

    #[test]
    fn fillet_and_chamfer_colours_stand_apart_in_every_preset() {
        use crate::theme::Icon;
        let contrast = |a: Color32, b: Color32| {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for (i, name) in NAMES.into_iter().enumerate() {
            let p = preset(i);
            let v = super::super::visuals(p);
            let fillet = Icon::Fillet.accent(p.light()).unwrap();
            let chamfer = Icon::Chamfer.accent(p.light()).unwrap();
            for bg in [
                v.window_fill,
                v.widgets.inactive.weak_bg_fill,
                v.widgets.hovered.weak_bg_fill,
            ] {
                for colour in [fillet, chamfer] {
                    assert!(contrast(colour, bg) >= 3., "{name}: {colour:?} on {bg:?}");
                }
            }
            // Two different hues, not two shades of one.
            let [a, b] = [fillet, chamfer].map(|c| egui::ecolor::Hsva::from(c).h * 360.);
            let apart = (a - b).abs().min(360. - (a - b).abs());
            assert!(apart >= 120., "{name}: hues {a} and {b}");
        }
        assert_eq!(Icon::Pull.accent(true), None);
    }

    #[test]
    fn readable_text_in_every_preset() {
        for (i, name) in NAMES.iter().enumerate() {
            let p = preset(i);
            let v = super::super::visuals(p);
            for (fg, bg) in [
                (v.text_color(), p.panel()),
                (v.text_color(), v.window_fill),
                (v.strong_text_color(), p.panel()),
                (v.strong_text_color(), v.widgets.active.bg_fill),
                (
                    v.widgets.inactive.fg_stroke.color,
                    v.widgets.inactive.bg_fill,
                ),
                (v.widgets.hovered.fg_stroke.color, v.widgets.hovered.bg_fill),
                (v.selection.stroke.color, v.selection.bg_fill),
            ] {
                let (a, b) = (luminance(fg), luminance(bg));
                assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5, "{}", name);
            }
        }
    }
}
