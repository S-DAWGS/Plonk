//! The "What's New" window (Help → What's New, or ⌘K "What's New").
//!
//! The words live in `docs/WHATS_NEW.md`, which is bundled into the app, so editing that
//! one plain text file is all it takes to change what the window says. After an update the
//! window opens by itself once; the build it last showed for is remembered in
//! `whats_new_seen.txt` in the app's data folder.
use crate::commands::{self, Action};
use std::path::{Path, PathBuf};

const TEXT: &str = include_str!("../../../docs/WHATS_NEW.md");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub title: String,
    pub line: String,
    pub try_it: String,
    /// The exact ⌘K command title the "Show me" button runs.
    pub show_me: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub items: Vec<Item>,
}

/// Read the markdown: `## Group`, `### Item`, one plain line, `Try it:` and `Show me:`.
pub fn parse(text: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(name) = line.strip_prefix("## ") {
            groups.push(Group { name: name.trim().to_string(), items: Vec::new() });
        } else if let Some(title) = line.strip_prefix("### ") {
            if let Some(group) = groups.last_mut() {
                group.items.push(Item {
                    title: title.trim().to_string(),
                    line: String::new(),
                    try_it: String::new(),
                    show_me: None,
                });
            }
        } else if let Some(item) = groups.last_mut().and_then(|g| g.items.last_mut()) {
            if let Some(rest) = line.strip_prefix("Try it:") {
                item.try_it = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("Show me:") {
                item.show_me = Some(rest.trim().to_string()).filter(|s| !s.is_empty());
            } else if !line.is_empty() && !item.line.is_empty() {
                item.line.push(' ');
                item.line.push_str(line);
            } else if !line.is_empty() {
                item.line = line.to_string();
            }
        }
    }
    groups.retain(|g| !g.items.is_empty());
    groups
}

/// The ⌘K command a "Show me" names, if there is one.
pub fn command_for(title: &str) -> Option<Action> {
    commands::all().into_iter().find(|c| c.title == title).map(|c| c.action)
}

/// Identifies this build: the version plus a fingerprint of the notes, so a new build with
/// new notes always shows the window once.
pub fn build_id() -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in TEXT.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{}-{:08x}", env!("CARGO_PKG_VERSION"), hash as u32)
}

fn seen_file(root: &Path) -> PathBuf {
    root.join("whats_new_seen.txt")
}

/// True when the window has not yet been shown for `build`.
pub fn should_show(root: &Path, build: &str) -> bool {
    std::fs::read_to_string(seen_file(root)).map_or(true, |seen| seen.trim() != build)
}

pub fn mark_seen(root: &Path, build: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(root)?;
    std::fs::write(seen_file(root), format!("{build}\n"))
}

pub struct Window {
    pub open: bool,
    groups: Vec<Group>,
}

impl Default for Window {
    fn default() -> Self {
        Self { open: false, groups: parse(TEXT) }
    }
}

impl Window {
    /// Open the window by itself the first time this build runs.
    pub fn open_if_new(&mut self, root: &Path) {
        let build = build_id();
        if should_show(root, &build) && !crate::ui_shot::active() {
            self.open = true;
            let _ = mark_seen(root, &build);
        }
    }

    /// Draws the window; returns the ⌘K command a "Show me" button chose.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<Action> {
        if !self.open {
            return None;
        }
        let mut open = true;
        let mut chosen = None;
        egui::Window::new("What's New")
            .open(&mut open)
            .default_width(520.)
            .default_height(520.)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for group in &self.groups {
                        egui::CollapsingHeader::new(egui::RichText::new(&group.name).heading())
                            .id_source(("whats-new", &group.name))
                            .default_open(true)
                            .show(ui, |ui| {
                                for item in &group.items {
                                    ui.add_space(4.);
                                    ui.label(egui::RichText::new(&item.title).strong());
                                    ui.label(&item.line);
                                    if !item.try_it.is_empty() {
                                        ui.weak(format!("Try it: {}", item.try_it));
                                    }
                                    if let Some(action) = item.show_me.as_deref().and_then(command_for) {
                                        if ui.small_button("Show me").clicked() {
                                            chosen = Some(action);
                                        }
                                    }
                                }
                            });
                    }
                });
            });
        if !open || chosen.is_some() {
            self.open = false;
        }
        chosen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_groups_and_items() {
        let g = parse("# T\n## A\n### One\nLine a\nTry it: do x\nShow me: Settings\n### Two\nonly line\n## Empty\n## B\n### Three\nz\n");
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].name, "A");
        assert_eq!(g[0].items[0].line, "Line a");
        assert_eq!(g[0].items[0].try_it, "do x");
        assert_eq!(g[0].items[0].show_me.as_deref(), Some("Settings"));
        assert_eq!(g[0].items[1].show_me, None);
        assert_eq!(g[1].items[0].title, "Three");
    }

    #[test]
    fn bundled_notes_are_complete_and_plain() {
        let groups = parse(TEXT);
        let names: Vec<_> = groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Interface", "Printing", "Electronics", "Simulation", "Import/Export", "Engine"]);
        let count: usize = groups.iter().map(|g| g.items.len()).sum();
        assert!((20..=45).contains(&count), "{count}");
        for item in groups.iter().flat_map(|g| &g.items) {
            assert!(!item.line.is_empty() && !item.try_it.is_empty(), "{}", item.title);
        }
        let lower = TEXT.to_lowercase();
        for banned in ["plonk/", "branch", "commit"] {
            assert!(!lower.contains(banned), "{banned}");
        }
    }

    #[test]
    fn every_show_me_names_a_palette_command() {
        for item in parse(TEXT).iter().flat_map(|g| &g.items) {
            if let Some(title) = &item.show_me {
                assert!(command_for(title).is_some(), "{}: no ⌘K command called {title:?}", item.title);
            }
        }
    }

    #[test]
    fn shown_once_per_build() {
        let dir = std::env::temp_dir().join(format!("plonk-whats-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(should_show(&dir, "a"));
        mark_seen(&dir, "a").unwrap();
        assert!(!should_show(&dir, "a"));
        assert!(should_show(&dir, "b"));

        let mut w = Window::default();
        w.open_if_new(&dir);
        assert!(w.open);
        let mut again = Window::default();
        again.open_if_new(&dir);
        assert!(!again.open);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_draws_without_choosing_anything() {
        let ctx = egui::Context::default();
        let mut w = Window { open: true, ..Window::default() };
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            assert_eq!(w.ui(ctx), None);
        });
        assert!(w.open);
    }
}
