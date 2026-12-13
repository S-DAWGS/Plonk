//! Calm mode and the Simple / Full detail level.
//!
//! Calm mode (press `\`, or View → Calm Mode, or ⌘K "Calm mode") hides every
//! side panel, toolbar and the status bar, leaving the model and one slim hint.
//! Press it again and each panel is exactly as you left it: calm mode never
//! changes the panels' own on/off switches, it only covers them.
//!
//! Detail: Simple keeps long panels short by tucking advanced fields under a
//! "More…" line; Full shows everything. Panels call [`advanced`].
//! Both choices are saved in the app's data folder as `ui.txt`, plain text:
//! ```text
//! calm off
//! detail simple
//! ```
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Detail {
    Simple,
    #[default]
    Full,
}

impl Detail {
    pub fn label(self) -> &'static str {
        match self {
            Detail::Simple => "Simple",
            Detail::Full => "Full",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ui {
    pub calm: bool,
    pub detail: Detail,
}

impl Ui {
    pub fn parse(text: &str) -> Self {
        let mut s = Ui::default();
        for line in text.lines() {
            let Some((key, value)) = line.trim().split_once(' ') else { continue };
            match (key, value.trim()) {
                ("calm", "on") => s.calm = true,
                ("calm", _) => s.calm = false,
                ("detail", "simple") => s.detail = Detail::Simple,
                ("detail", _) => s.detail = Detail::Full,
                _ => {}
            }
        }
        s
    }

    pub fn to_text(self) -> String {
        format!(
            "calm {}\ndetail {}\n",
            if self.calm { "on" } else { "off" },
            if self.detail == Detail::Simple { "simple" } else { "full" }
        )
    }

    fn file(root: &Path) -> PathBuf {
        root.join("ui.txt")
    }

    pub fn load(root: &Path) -> Self {
        std::fs::read_to_string(Self::file(root)).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    pub fn save(self, root: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(root)?;
        std::fs::write(Self::file(root), self.to_text())
    }

    pub fn toggle_calm(&mut self) {
        self.calm = !self.calm;
    }

    /// Whether a panel whose own switch is `wanted` is drawn right now.
    pub fn shows(self, wanted: bool) -> bool {
        wanted && !self.calm
    }
}

/// The hint shown in calm mode.
pub const HINT: &str = "Press \\ to bring panels back · ⌘K for commands";

pub fn hint(ctx: &egui::Context) {
    egui::Area::new(egui::Id::new("calm-hint"))
        .anchor(egui::Align2::CENTER_BOTTOM, [0., -10.])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .rounding(12.)
                .inner_margin(egui::Margin::symmetric(12., 5.))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(HINT).size(11.5).weak());
                });
        });
}

fn detail_id() -> egui::Id {
    egui::Id::new("plonk-detail-level")
}

/// Tell every panel the current detail level (call once a frame).
pub fn set_detail(ctx: &egui::Context, detail: Detail) {
    ctx.data_mut(|d| d.insert_temp(detail_id(), detail));
}

pub fn detail(ctx: &egui::Context) -> Detail {
    ctx.data(|d| d.get_temp(detail_id())).unwrap_or_default()
}

/// The open/closed state of a "More…" line, for tests.
pub fn more_id(ui: &egui::Ui, key: &str) -> egui::Id {
    ui.make_persistent_id(("more", key))
}

/// Advanced fields: always shown in Full; in Simple they sit under "More…".
pub fn advanced(ui: &mut egui::Ui, key: &str, content: impl FnOnce(&mut egui::Ui)) {
    if detail(ui.ctx()) == Detail::Full {
        content(ui);
        return;
    }
    // The open state lives under `more_id`, so tests and callers can find it.
    let id = more_id(ui, key);
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let arrow = if state.is_open() { "▾ More…" } else { "▸ More…" };
    let header = ui.selectable_label(false, egui::RichText::new(arrow).size(12.));
    if header.clicked() {
        state.toggle(ui);
    }
    state.show_body_indented(&header, ui, content);
    state.store(ui.ctx());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("plonk-calm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn calm_round_trip_restores_every_panel() {
        let panels = [(true, false), (true, true), (false, true), (false, false)];
        for (layers, inspector) in panels {
            let mut ui = Ui::default();
            ui.toggle_calm();
            assert!(!ui.shows(layers) && !ui.shows(inspector));
            ui.toggle_calm();
            assert_eq!((ui.shows(layers), ui.shows(inspector)), (layers, inspector));
        }
    }

    #[test]
    fn settings_save_and_load() {
        let d = dir("save");
        assert_eq!(Ui::load(&d), Ui::default());
        let s = Ui { calm: true, detail: Detail::Simple };
        s.save(&d).unwrap();
        assert_eq!(Ui::load(&d), s);
        assert_eq!(std::fs::read_to_string(d.join("ui.txt")).unwrap(), "calm on\ndetail simple\n");
        assert_eq!(Ui::parse("junk\ncalm maybe\ndetail ???"), Ui::default());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Draw one frame with a field inside `advanced`; true when it was drawn.
    fn frame(ctx: &egui::Context, detail: Detail, open: bool) -> bool {
        let mut drawn = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            set_detail(ctx, detail);
            egui::CentralPanel::default().show(ctx, |ui| {
                if open {
                    let id = more_id(ui, "t");
                    let mut state =
                        egui::collapsing_header::CollapsingState::load_with_default_open(ctx, id, false);
                    state.set_open(true);
                    state.store(ctx);
                }
                advanced(ui, "t", |_| drawn = true);
            });
        });
        drawn
    }

    #[test]
    fn simple_hides_advanced_until_more_is_opened_and_full_shows_it() {
        let ctx = egui::Context::default();
        // No clock runs in a test, so turn the open animation off.
        ctx.style_mut(|s| s.animation_time = 0.0);
        assert!(!frame(&ctx, Detail::Simple, false));
        assert!(!frame(&ctx, Detail::Simple, false));
        // Opening a collapsing header animates its body, so it may not be
        // drawn in the same frame that its open state changes.
        let _ = frame(&ctx, Detail::Simple, true);
        assert!((0..30).any(|_| frame(&ctx, Detail::Simple, false)));
        let ctx = egui::Context::default();
        assert!(frame(&ctx, Detail::Full, false));
    }
}
