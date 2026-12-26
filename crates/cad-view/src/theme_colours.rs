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
    /// Colours a custom theme has set on top of the base theme, in `EXTRA_LABELS` order.
    extra: [Option<[u8; 3]>; 7],
}

/// Names a custom theme file uses, in order. The first nine are the main colours;
/// the last four are the model face colours.
pub const KEYS: [&str; 13] = [
    "background",
    "panel",
    "text",
    "accent",
    "selection",
    "grid",
    "viewport",
    "warning",
    "error",
    "top and bottom",
    "front and back",
    "left and right",
    "curved faces",
];
const EXTRA_LABELS: [&str; 7] = ["Background", "Panel", "Text", "Selection", "Grid", "Warning", "Error"];

/// Where each key lives: Ok(index in `colours`) or Err(index in `extra`).
const fn slot(key: usize) -> Result<usize, usize> {
    match key {
        0 => Err(0),
        1 => Err(1),
        2 => Err(2),
        3 => Ok(0),
        4 => Err(3),
        5 => Err(4),
        6 => Ok(1),
        7 => Err(5),
        8 => Err(6),
        _ => Ok(key - 7),
    }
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
        extra: [None; 7],
    }
}
thread_local! { static ACTIVE: Cell<Palette> = const { Cell::new(preset(0)) }; }
thread_local! { static ACTIVE_NAME: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) }; }

/// The custom theme in use, if the colours still match one that was chosen by name.
pub fn active_custom_name() -> Option<String> {
    ACTIVE_NAME.with(|n| n.borrow().clone())
}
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
        if let Some([r, g, b]) = self.extra[1] {
            return Color32::from_rgb(r, g, b);
        }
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

    /// The theme the colours started from (an index into `preset_names`).
    pub fn base(self) -> usize {
        self.preset
    }
    pub fn override_of(self, key: usize) -> Option<Color32> {
        slot(key).err().and_then(|i| self.extra[i]).map(|[r, g, b]| Color32::from_rgb(r, g, b))
    }
    /// The colour a key shows right now: what the theme set, or the base theme's own.
    pub fn value(self, key: usize) -> [u8; 3] {
        match slot(key) {
            Ok(i) => self.colours[i],
            Err(i) => self.extra[i].unwrap_or_else(|| match i {
                0 if self.dark_base() => [32, 33, 36],
                0 | 1 => {
                    let c = self.panel();
                    [c.r(), c.g(), c.b()]
                }
                2 => {
                    let c = ink(self.panel());
                    [c.r(), c.g(), c.b()]
                }
                3 => self.colours[0],
                4 => [89, 100, 118],
                5 => [240, 170, 50],
                _ => [230, 80, 70],
            }),
        }
    }
    pub fn set(&mut self, key: usize, rgb: [u8; 3]) {
        match slot(key) {
            Ok(i) => self.colours[i] = rgb,
            Err(i) => self.extra[i] = Some(rgb),
        }
    }
    /// Grid line colours (minor, major) in linear light, when a theme sets the grid.
    pub fn grid_lines(self) -> Option<([f32; 3], [f32; 3])> {
        let [r, g, b] = self.extra[4]?;
        let major = [r, g, b].map(egui::ecolor::linear_f32_from_gamma_u8);
        Some((major.map(|c| c * 0.6), major))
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
        for (label, set) in EXTRA_LABELS.into_iter().zip(self.extra) {
            if let Some([r, g, b]) = set {
                text.push_str(&format!("{label}={r:02x}{g:02x}{b:02x}\n"));
            }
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
            if v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()) {
                let bytes = u32::from_str_radix(v, 16).unwrap().to_be_bytes();
                let rgb = [bytes[1], bytes[2], bytes[3]];
                if let Some(i) = LABELS.iter().position(|s| *s == key) {
                    p.colours[i] = rgb;
                } else if let Some(i) = EXTRA_LABELS.iter().position(|s| *s == key) {
                    p.extra[i] = Some(rgb);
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
    let text = std::fs::read_to_string(path).ok();
    let p = text.as_deref().map_or(preset(0), Palette::decode);
    let name = text.as_deref().and_then(|t| t.lines().find_map(|l| l.strip_prefix("custom=")).map(str::to_string));
    ACTIVE_NAME.with(|n| *n.borrow_mut() = name);
    ACTIVE.with(|a| a.set(p));
}

fn save(ctx: &Context, p: Palette) {
    save_named(ctx, p, None);
}

/// Use `p` now and keep it for next launch; `name` is the saved custom theme it came from.
pub(crate) fn save_named(ctx: &Context, p: Palette, name: Option<String>) {
    ACTIVE.with(|a| a.set(p));
    let dir = crate::recovery::application_data();
    let _ = std::fs::create_dir_all(&dir);
    let mut text = p.encode();
    if let Some(n) = &name {
        text.push_str(&format!("custom={n}\n"));
    }
    ACTIVE_NAME.with(|a| *a.borrow_mut() = name);
    let _ = std::fs::write(dir.join("theme.txt"), text);
    super::restyle(ctx);
    ctx.request_repaint();
}

/// The bundled colour themes, in menu order.
pub fn preset_names() -> [&'static str; 6] {
    NAMES
}

/// A bundled theme's own palette (for custom themes to start from).
pub fn preset_palette(index: usize) -> Palette {
    preset(index.min(NAMES.len() - 1))
}

/// Which bundled theme is active (0 is Dark).
pub fn current_preset() -> usize {
    active().preset
}

/// Switch to a bundled theme and save it, as View > Theme does.
pub fn choose_preset(ctx: &Context, index: usize) {
    // A built-in clears any custom theme in use.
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
    super::custom::editor(ctx);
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
