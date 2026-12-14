//! Where the side panels sit: docked left, docked right, floating or hidden.
//!
//! Each panel header has a small "⋯" menu: Dock left / Dock right / Float / Hide.
//! The choice is saved in the app data folder as `panels.txt`, plain text you can
//! edit and share, one panel per line:
//! ```text
//! Inspector right 320
//! Layers float 40 80 280 500
//! Simulation hidden
//! ```
//! A missing file, a missing panel or a garbled line falls back to today's layout.
//! Calm mode only covers the panels, so their placement is never touched by it.
//! View → Reset Panel Layout (or ⌘K "Reset Panel Layout") puts everything back.
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Panel {
    Layers,
    Inspector,
    Simulation,
}

impl Panel {
    pub const ALL: [Panel; 3] = [Panel::Layers, Panel::Inspector, Panel::Simulation];

    pub fn name(self) -> &'static str {
        match self {
            Panel::Layers => "Layers",
            Panel::Inspector => "Inspector",
            Panel::Simulation => "Simulation",
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    fn default_place(self) -> Place {
        match self {
            Panel::Layers => Place::Left { width: None },
            _ => Place::Right { width: None },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Left { width: Option<f32> },
    Right { width: Option<f32> },
    Float { x: f32, y: f32, w: f32, h: f32 },
    Hidden,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    places: [Place; 3],
    /// Where a hidden panel returns to.
    before_hidden: [Place; 3],
    changed: bool,
}

impl Default for Layout {
    fn default() -> Self {
        let places = Panel::ALL.map(Panel::default_place);
        Layout { places, before_hidden: places, changed: false }
    }
}

fn number(word: Option<&str>) -> Option<f32> {
    word?.parse::<f32>().ok().filter(|v| v.is_finite())
}

impl Layout {
    pub fn place(&self, panel: Panel) -> Place {
        self.places[panel.index()]
    }

    pub fn is_hidden(&self, panel: Panel) -> bool {
        self.place(panel) == Place::Hidden
    }

    pub fn set(&mut self, panel: Panel, place: Place) {
        let i = panel.index();
        if self.places[i] == place {
            return;
        }
        if place == Place::Hidden && self.places[i] != Place::Hidden {
            self.before_hidden[i] = self.places[i];
        }
        self.places[i] = place;
        self.changed = true;
    }

    /// Brings a hidden panel back where it was.
    pub fn reveal(&mut self, panel: Panel) {
        if self.is_hidden(panel) {
            let back = self.before_hidden[panel.index()];
            self.set(panel, back);
        }
    }

    pub fn reset(&mut self) {
        *self = Layout::default();
        self.changed = true;
    }

    pub fn is_changed(&self) -> bool {
        self.changed
    }

    /// True once after something changed and should be saved.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub fn parse(text: &str) -> Self {
        let mut layout = Layout::default();
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let first = words.next();
            let Some(panel) = Panel::ALL.into_iter().find(|p| Some(p.name()) == first) else {
                continue;
            };
            let place = match words.next() {
                Some("left") => Place::Left { width: number(words.next()) },
                Some("right") => Place::Right { width: number(words.next()) },
                Some("hidden") => Place::Hidden,
                Some("float") => {
                    let v: Vec<Option<f32>> = (0..4).map(|_| number(words.next())).collect();
                    match v[..] {
                        [Some(x), Some(y), Some(w), Some(h)] if w >= 80. && h >= 60. => {
                            Place::Float { x, y, w, h }
                        }
                        _ => continue,
                    }
                }
                _ => continue,
            };
            layout.places[panel.index()] = place;
        }
        layout.before_hidden = layout.places.map(|p| if p == Place::Hidden { Place::Left { width: None } } else { p });
        for panel in Panel::ALL {
            if layout.is_hidden(panel) {
                layout.before_hidden[panel.index()] = panel.default_place();
            }
        }
        layout
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for panel in Panel::ALL {
            let name = panel.name();
            let width = |w: Option<f32>| w.map(|w| format!(" {}", w.round() as i32)).unwrap_or_default();
            match self.place(panel) {
                Place::Left { width: w } => out += &format!("{name} left{}\n", width(w)),
                Place::Right { width: w } => out += &format!("{name} right{}\n", width(w)),
                Place::Float { x, y, w, h } => {
                    out += &format!("{name} float {} {} {} {}\n", x.round(), y.round(), w.round(), h.round())
                }
                Place::Hidden => out += &format!("{name} hidden\n"),
            }
        }
        out
    }

    fn file(root: &Path) -> PathBuf {
        root.join("panels.txt")
    }

    pub fn load(root: &Path) -> Self {
        std::fs::read_to_string(Self::file(root)).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(root)?;
        std::fs::write(Self::file(root), self.to_text())
    }
}

/// Draws one panel where the layout says, with the "⋯" placement menu at the top.
pub fn show(
    ctx: &egui::Context,
    layout: &mut Layout,
    panel: Panel,
    default_width: f32,
    range: std::ops::RangeInclusive<f32>,
    frame: egui::Frame,
    content: impl FnOnce(&mut egui::Ui),
) {
    let place = layout.place(panel);
    let id = egui::Id::new(("dock", panel.name()));
    let mut choice = None;
    let mut content = Some(content);
    let mut body = |ui: &mut egui::Ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            ui.menu_button("⋯", |ui| {
                for (label, to) in [
                    ("Dock left", Place::Left { width: None }),
                    ("Dock right", Place::Right { width: None }),
                    ("Float", Place::Float { x: 80., y: 80., w: default_width.max(240.), h: 460. }),
                    ("Hide", Place::Hidden),
                ] {
                    if ui.button(label).clicked() {
                        choice = Some(to);
                        ui.close_menu();
                    }
                }
            })
            .response
            .on_hover_text("Move this panel: dock left, dock right, float or hide");
        });
        if let Some(content) = content.take() {
            content(ui);
        }
    };
    match place {
        Place::Hidden => {}
        Place::Left { width } | Place::Right { width } => {
            let left = matches!(place, Place::Left { .. });
            let side = if left { egui::panel::Side::Left } else { egui::panel::Side::Right };
            let shown = egui::SidePanel::new(side, id.with(left))
                .default_width(width.unwrap_or(default_width).clamp(*range.start(), *range.end()))
                .width_range(range.clone())
                .resizable(true)
                .show_separator_line(false)
                .frame(frame)
                .show(ctx, &mut body);
            let w = shown.response.rect.width();
            let known = width.unwrap_or(default_width);
            if (w - known).abs() > 1. && !ctx.input(|i| i.pointer.any_down()) {
                let now = if left { Place::Left { width: Some(w) } } else { Place::Right { width: Some(w) } };
                layout.set(panel, now);
            }
        }
        Place::Float { x, y, w, h } => {
            let shown = egui::Window::new(panel.name())
                .id(id.with("float"))
                .default_pos(egui::pos2(x, y))
                .default_size(egui::vec2(w, h))
                .resizable(true)
                .collapsible(false)
                .title_bar(false)
                .frame(frame)
                .show(ctx, &mut body);
            if let Some(r) = shown {
                let r = r.response.rect;
                if (r.min.x - x).abs() > 1. || (r.min.y - y).abs() > 1. || (r.width() - w).abs() > 1. || (r.height() - h).abs() > 1. {
                    layout.set(panel, Place::Float { x: r.min.x, y: r.min.y, w: r.width(), h: r.height() });
                }
            }
        }
    }
    if let Some(to) = choice {
        layout.set(panel, to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut l = Layout::default();
        l.set(Panel::Inspector, Place::Right { width: Some(320.) });
        l.set(Panel::Layers, Place::Float { x: 40., y: 80., w: 280., h: 500. });
        l.set(Panel::Simulation, Place::Hidden);
        let text = l.to_text();
        assert!(text.contains("Inspector right 320"));
        assert!(text.contains("Layers float 40 80 280 500"));
        let back = Layout::parse(&text);
        for p in Panel::ALL {
            assert_eq!(back.place(p), l.place(p));
        }
    }

    #[test]
    fn garbled_gives_defaults() {
        let d = Layout::default();
        for text in ["", "???", "Layers float 1 2", "Layers sideways", "Inspector right abc\nLayers float a b c d", "Layers float 1 2 3 4"] {
            let l = Layout::parse(text);
            let expect = if text == "Inspector right abc\nLayers float a b c d" {
                // Width is optional: the side is kept, the garbage width dropped.
                Place::Right { width: None }
            } else {
                d.place(Panel::Inspector)
            };
            assert_eq!(l.place(Panel::Inspector), expect, "{text}");
            assert_eq!(l.place(Panel::Layers), d.place(Panel::Layers), "{text}");
        }
    }

    #[test]
    fn hide_and_reveal_keep_placement() {
        let mut l = Layout::default();
        l.set(Panel::Layers, Place::Right { width: Some(250.) });
        l.set(Panel::Layers, Place::Hidden);
        assert!(l.is_hidden(Panel::Layers));
        l.reveal(Panel::Layers);
        assert_eq!(l.place(Panel::Layers), Place::Right { width: Some(250.) });
    }

    #[test]
    fn reset_restores_defaults() {
        let mut l = Layout::default();
        l.set(Panel::Inspector, Place::Hidden);
        l.set(Panel::Layers, Place::Float { x: 1., y: 2., w: 300., h: 300. });
        l.reset();
        assert_eq!(l.place(Panel::Inspector), Place::Right { width: None });
        assert_eq!(l.place(Panel::Layers), Place::Left { width: None });
        assert!(l.take_changed());
    }

    #[test]
    fn calm_toggle_keeps_placement() {
        let mut l = Layout::default();
        l.set(Panel::Layers, Place::Float { x: 40., y: 80., w: 280., h: 500. });
        let before = l.clone();
        let mut look = crate::calm::Ui::default();
        look.toggle_calm();
        assert!(!look.shows(true));
        look.toggle_calm();
        assert!(look.shows(true));
        assert_eq!(l, before);
    }

    #[test]
    fn saves_and_loads_from_the_data_folder() {
        let dir = std::env::temp_dir().join(format!("plonk-panels-{}", std::process::id()));
        let mut l = Layout::default();
        l.set(Panel::Inspector, Place::Left { width: Some(300.) });
        l.save(&dir).unwrap();
        assert_eq!(Layout::load(&dir).place(Panel::Inspector), Place::Left { width: Some(300.) });
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Layout::load(&dir), Layout::default());
    }

    #[test]
    fn shows_in_every_place_without_panicking() {
        let ctx = egui::Context::default();
        let mut l = Layout::default();
        for place in [Place::Left { width: None }, Place::Right { width: Some(300.) }, Place::Float { x: 50., y: 50., w: 260., h: 300. }, Place::Hidden] {
            l.set(Panel::Layers, place);
            for _ in 0..2 {
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    show(ctx, &mut l, Panel::Layers, 200., 185. ..=320., egui::Frame::default(), |ui| {
                        ui.label("x");
                    });
                });
            }
        }
    }
}
