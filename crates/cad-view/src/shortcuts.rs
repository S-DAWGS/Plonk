//! User keyboard shortcuts: one plain-text file, `shortcuts.txt`, with lines
//! like `Extrude = E` or `Export STL = Cmd+Shift+E`. Commands without a line
//! keep their default key. `Sweep = None` takes a key away.

use crate::commands::{self, Action, Info};
use std::collections::BTreeMap;

/// A key with its modifiers. `key` is upper case: `E`, `5`, `.`, `Esc`, `Backspace`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Combo {
    pub cmd: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: String,
}

impl Combo {
    pub fn new(key: &str, cmd: bool, shift: bool, alt: bool) -> Self {
        Self { cmd, shift, alt, key: normal_key(key, shift) }
    }

    /// "Cmd+Alt+Shift+E". Read back by `parse`.
    pub fn format(&self) -> String {
        let mut text = String::new();
        if self.cmd {
            text.push_str("Cmd+");
        }
        if self.alt {
            text.push_str("Alt+");
        }
        if self.shift {
            text.push_str("Shift+");
        }
        text.push_str(&self.key);
        text
    }

    /// Reads "Cmd+Shift+E" (any order; Command, Opt, Option, Ctrl-free) and the
    /// compact symbols used by the command list ("⇧⌘S").
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (mut cmd, mut shift, mut alt) = (false, false, false);
        let mut rest = text;
        // Symbols first, then "Word+" prefixes.
        loop {
            let before = rest;
            for (symbol, flag) in [('⌘', &mut cmd), ('⇧', &mut shift), ('⌥', &mut alt)] {
                if let Some(tail) = rest.strip_prefix(symbol) {
                    *flag = true;
                    rest = tail;
                }
            }
            if let Some((word, tail)) = rest.split_once('+') {
                let flag = match word.trim().to_ascii_lowercase().as_str() {
                    "cmd" | "command" | "super" => Some(&mut cmd),
                    "shift" => Some(&mut shift),
                    "alt" | "opt" | "option" => Some(&mut alt),
                    _ => None,
                };
                if let Some(flag) = flag {
                    *flag = true;
                    rest = tail;
                }
            }
            if rest == before {
                break;
            }
        }
        let key = match rest.trim() {
            "" => return Err(format!("no key in '{text}'")),
            word if word.eq_ignore_ascii_case("esc") || word.eq_ignore_ascii_case("escape") => "Esc".to_string(),
            word if word.eq_ignore_ascii_case("backspace") => "Backspace".to_string(),
            word if word.eq_ignore_ascii_case("space") => "Space".to_string(),
            word if word.chars().count() == 1 && !word.chars().any(char::is_whitespace) => {
                word.to_ascii_uppercase()
            }
            word => return Err(format!("'{word}' is not a key I know")),
        };
        let combo = Self { cmd, shift, alt, key };
        combo.check()?;
        Ok(combo)
    }

    /// Keys the app keeps for itself.
    fn check(&self) -> Result<(), String> {
        if self.key == "Space" {
            return Err("Space repeats the last tool, so it can't be a shortcut".into());
        }
        if self.cmd && !self.shift && !self.alt && self.key == "K" {
            return Err("Cmd+K opens the command search, so it can't be a shortcut".into());
        }
        Ok(())
    }
}

/// Shift turns the number keys into symbols: read them as the digit.
fn normal_key(key: &str, shift: bool) -> String {
    let digit = shift
        .then(|| "!@#$%^&*()".find(key).map(|i| ((i + 1) % 10).to_string()))
        .flatten();
    match digit {
        Some(digit) => digit,
        None => match key {
            "Esc" | "Backspace" | "Space" => key.to_string(),
            _ => key.to_ascii_uppercase(),
        },
    }
}

/// The key name for a key pressed while recording.
pub fn egui_key_name(key: egui::Key) -> Option<String> {
    use egui::Key::*;
    let name = match key {
        Escape => "Esc",
        Backspace => "Backspace",
        Space => "Space",
        Comma => ",",
        Period => ".",
        Minus => "-",
        Equals => "=",
        Plus => "+",
        Semicolon => ";",
        Slash => "/",
        Backslash => "\\",
        OpenBracket => "[",
        CloseBracket => "]",
        Backtick => "`",
        other => {
            let name = other.name();
            if name.len() == 1 {
                return Some(name.to_ascii_uppercase());
            }
            return name.strip_prefix("Num").filter(|n| n.len() == 1).map(str::to_string);
        }
    };
    Some(name.to_string())
}

/// What a lookup needs to know about the default of a command.
fn default_combo(info: &Info) -> Option<Combo> {
    if info.keys.is_empty() {
        return None;
    }
    let (symbols, key) = info.keys.split_at(
        info.keys
            .char_indices()
            .find(|(_, c)| !"⌘⇧⌥".contains(*c))
            .map_or(info.keys.len(), |(i, _)| i),
    );
    let text = format!("{symbols}{key}");
    Combo::parse(&text).ok()
}

/// The user's changes on top of the defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Map {
    /// Command title -> its key, or `None` for "no key".
    overrides: BTreeMap<&'static str, Option<Combo>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Conflict {
    pub with: &'static str,
}

impl Map {
    fn infos() -> Vec<Info> {
        commands::all()
    }

    fn find(name: &str) -> Option<Info> {
        let name = name.trim();
        Self::infos().into_iter().find(|i| i.title.eq_ignore_ascii_case(name))
    }

    /// The key a command has now.
    pub fn effective(&self, title: &str) -> Option<Combo> {
        if let Some((_, key)) = self.overrides.get_key_value(title) {
            return key.clone();
        }
        Self::find(title).and_then(|i| default_combo(&i))
    }

    pub fn is_changed(&self, title: &str) -> bool {
        self.overrides.contains_key(title)
    }

    pub fn has_changes(&self) -> bool {
        !self.overrides.is_empty()
    }

    /// True when the user changed this command's key (so its default no longer fires).
    pub fn overridden(&self, action: Action) -> bool {
        self.overrides.contains_key(action.title())
    }

    /// The command another command already uses this key for.
    pub fn conflict(&self, title: &str, combo: &Combo) -> Option<Conflict> {
        Self::infos()
            .into_iter()
            .find(|i| i.title != title && self.effective(i.title).as_ref() == Some(combo))
            .map(|i| Conflict { with: i.title })
    }

    /// Give `title` a key, refusing when another command has it.
    pub fn assign(&mut self, title: &str, combo: Combo) -> Result<(), Conflict> {
        if let Some(conflict) = self.conflict(title, &combo) {
            return Err(conflict);
        }
        self.set(title, Some(combo));
        Ok(())
    }

    /// Give `title` a key and take it from whoever had it.
    pub fn assign_replace(&mut self, title: &str, combo: Combo) {
        while let Some(conflict) = self.conflict(title, &combo) {
            self.set(conflict.with, None);
        }
        self.set(title, Some(combo));
    }

    pub fn clear(&mut self, title: &str) {
        self.set(title, None);
    }

    pub fn reset(&mut self, title: &str) {
        self.overrides.remove(title);
    }

    pub fn reset_all(&mut self) {
        self.overrides.clear();
    }

    /// Store an override, or drop it when it just repeats the default.
    fn set(&mut self, title: &str, key: Option<Combo>) {
        let Some(info) = Self::find(title) else { return };
        if default_combo(&info) == key {
            self.overrides.remove(info.title);
        } else {
            self.overrides.insert(info.title, key);
        }
    }

    /// The command the user gave this key (not the defaults).
    pub fn lookup_user(&self, combo: &Combo) -> Option<Action> {
        let title = self
            .overrides
            .iter()
            .find(|(_, key)| key.as_ref() == Some(combo))
            .map(|(title, _)| *title)?;
        Self::find(title).map(|i| i.action)
    }

    /// User keys first, then the defaults of commands the user left alone.
    #[cfg(test)]
    pub fn lookup(&self, combo: &Combo) -> Option<Action> {
        self.lookup_user(combo).or_else(|| {
            Self::infos()
                .into_iter()
                .filter(|i| !self.overrides.contains_key(i.title))
                .find(|i| default_combo(i).as_ref() == Some(combo))
                .map(|i| i.action)
        })
    }

    /// Plain-text file contents: only the lines that differ from the defaults.
    pub fn format(&self) -> String {
        let mut text = String::from(
            "# Plonk keyboard shortcuts. One line per command: Name = Key\n\
             # Keys look like E, Shift+P, Cmd+Shift+E. Use None to remove a key.\n\
             # Commands not listed here keep their default key.\n",
        );
        for info in Self::infos() {
            if let Some(key) = self.overrides.get(info.title) {
                let key = key.as_ref().map_or("None".to_string(), Combo::format);
                text.push_str(&format!("{} = {key}\n", info.title));
            }
        }
        text
    }

    /// Reads the file. Lines that can't be used are skipped and described in the notes.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut map = Self::default();
        let mut notes = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let number = index + 1;
            let Some((name, value)) = line.split_once('=') else {
                notes.push(format!("Line {number}: expected 'Command = Key', skipped"));
                continue;
            };
            let Some(info) = Self::find(name) else {
                notes.push(format!("Line {number}: no command called '{}', skipped", name.trim()));
                continue;
            };
            let value = value.trim();
            if value.is_empty() || value.eq_ignore_ascii_case("none") {
                map.set(info.title, None);
                continue;
            }
            match Combo::parse(value) {
                Ok(combo) => {
                    if let Some(conflict) = map.conflict(info.title, &combo) {
                        notes.push(format!(
                            "Line {number}: {} was used by {}, now {}",
                            combo.format(),
                            conflict.with,
                            info.title
                        ));
                    }
                    map.assign_replace(info.title, combo);
                }
                Err(error) => notes.push(format!("Line {number}: {error}, skipped")),
            }
        }
        (map, notes)
    }
}

fn file() -> std::path::PathBuf {
    crate::recovery::application_data().join("shortcuts.txt")
}

/// The shortcut list window and the map the key handler reads.
#[derive(Default)]
pub struct Panel {
    pub open: bool,
    map: Map,
    notes: Vec<String>,
    search: String,
    recording: Option<&'static str>,
    ask: Option<(&'static str, Combo, &'static str)>,
}

/// One line of the list.
#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub title: &'static str,
    pub keys: String,
    pub changed: bool,
}

impl Panel {
    pub fn load() -> Self {
        let (map, notes) = std::fs::read_to_string(file())
            .map(|t| Map::parse(&t))
            .unwrap_or_default();
        Self { map, notes, ..Self::default() }
    }

    pub fn map(&self) -> &Map {
        &self.map
    }


    /// True while waiting for a key: the main key handler must stay quiet.
    pub fn recording(&self) -> bool {
        self.open && self.recording.is_some()
    }

    fn save(&self) {
        let path = file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, self.map.format());
    }

    /// Commands matching the search, with the key each has now.
    pub fn rows(&self, query: &str) -> Vec<Row> {
        let query = query.to_lowercase();
        commands::all()
            .into_iter()
            .map(|info| {
                let keys = self.map.effective(info.title).map_or(String::new(), |c| c.format());
                (info, keys)
            })
            .filter(|(info, keys)| {
                let text = format!("{} {} {}", info.title.to_lowercase(), keys.to_lowercase(), info.keywords);
                query.split_whitespace().all(|word| text.contains(word))
            })
            .map(|(info, keys)| Row { title: info.title, keys, changed: self.map.is_changed(info.title) })
            .collect()
    }

    /// A key was recorded for `title`: set it, or ask when another command has it.
    pub fn record(&mut self, title: &'static str, combo: Combo) {
        self.recording = None;
        match self.map.assign(title, combo.clone()) {
            Ok(()) => self.save(),
            Err(conflict) => self.ask = Some((title, combo, conflict.with)),
        }
    }

    pub fn confirm_replace(&mut self) {
        if let Some((title, combo, _)) = self.ask.take() {
            self.map.assign_replace(title, combo);
            self.save();
        }
    }

    fn pressed(ctx: &egui::Context) -> Option<Combo> {
        ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Key { key, pressed: true, modifiers, repeat: false, .. } => {
                    let name = egui_key_name(*key)?;
                    Some(Combo::new(&name, modifiers.command, modifiers.shift, modifiers.alt))
                }
                _ => None,
            })
        })
    }

    pub fn ui(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = true;
        let mut recorded = None;
        if self.recording.is_some() {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.recording = None;
            } else if let Some(combo) = Self::pressed(ctx) {
                recorded = Some(combo);
            }
        }
        egui::Window::new("Keyboard Shortcuts")
            .open(&mut open)
            .default_width(460.)
            .default_height(480.)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.search)
                            .hint_text("Search commands or keys…")
                            .desired_width(f32::INFINITY),
                    );
                });
                ui.weak("Click a key, then press the new combination. Esc cancels.");
                for note in &self.notes {
                    ui.colored_label(egui::Color32::from_rgb(220, 160, 60), note);
                }
                if let Some((title, combo, with)) = self.ask.clone() {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} is already used by {with}. Replace?", combo.format()));
                        if ui.button("Replace").clicked() {
                            self.confirm_replace();
                        }
                        if ui.button("Cancel").clicked() {
                            self.ask = None;
                        }
                    });
                    let _ = title;
                }
                ui.separator();
                let rows = self.rows(&self.search);
                let mut changed = false;
                egui::ScrollArea::vertical()
                    .max_height((ui.available_height() - 36.).max(120.))
                    .show(ui, |ui| {
                        egui::Grid::new("shortcut-rows").num_columns(4).striped(true).show(ui, |ui| {
                            for row in &rows {
                                ui.label(row.title);
                                let waiting = self.recording == Some(row.title);
                                let text = if waiting {
                                    "Press keys…".to_string()
                                } else if row.keys.is_empty() {
                                    "—".to_string()
                                } else {
                                    row.keys.clone()
                                };
                                if ui.add_sized([130., 20.], egui::Button::new(text).selected(waiting)).clicked() {
                                    self.recording = if waiting { None } else { Some(row.title) };
                                    self.ask = None;
                                }
                                if ui.add_enabled(!row.keys.is_empty(), egui::Button::new("Clear")).clicked() {
                                    self.map.clear(row.title);
                                    changed = true;
                                }
                                if ui.add_enabled(row.changed, egui::Button::new("Reset")).clicked() {
                                    self.map.reset(row.title);
                                    changed = true;
                                }
                                ui.end_row();
                            }
                        });
                    });
                if rows.is_empty() {
                    ui.weak("No matching commands");
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.map.has_changes(), egui::Button::new("Reset all to default"))
                        .clicked()
                    {
                        self.map.reset_all();
                        changed = true;
                    }
                    ui.weak(format!("Saved in {}", file().display()));
                });
                if changed {
                    self.save();
                }
            });
        if let (Some(title), Some(combo)) = (self.recording, recorded) {
            self.record(title, combo);
        }
        if !open {
            self.open = false;
            self.recording = None;
            self.ask = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(text: &str) -> Combo {
        Combo::parse(text).unwrap()
    }

    #[test]
    fn combos_round_trip_through_text() {
        for text in ["E", "Shift+P", "Cmd+Shift+E", "Cmd+Alt+S", "Esc", "Backspace", "5", "."] {
            assert_eq!(combo(text).format(), text);
        }
        assert_eq!(combo("shift+cmd+e").format(), "Cmd+Shift+E");
        assert_eq!(combo("⇧⌘S"), combo("Cmd+Shift+S"));
        assert_eq!(combo("⌥Z"), combo("Alt+Z"));
        assert_eq!(Combo::new("%", false, true, false), combo("Shift+5"));
    }

    #[test]
    fn map_file_round_trips() {
        let text = "Extrude = Cmd+9\nSweep = Shift+W\nFillet = None\n";
        let (map, notes) = Map::parse(text);
        assert!(notes.is_empty(), "{notes:?}");
        let (again, notes) = Map::parse(&map.format());
        assert!(notes.is_empty());
        assert_eq!(map, again);
        assert!(!map.format().contains("Export STL…"));
    }

    #[test]
    fn bad_lines_are_skipped_with_a_note() {
        let text = "# comment\nNoSuchCommand = E\nExtrude = Banana\nExtrude\nSweep = Cmd+K\nLine = Cmd+9\n";
        let (map, notes) = Map::parse(text);
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert_eq!(map.effective("Line"), Some(combo("Cmd+9")));
        assert_eq!(map.effective("Extrude"), Some(combo("E")));
        assert!(Map::parse("").0 == Map::default());
    }

    #[test]
    fn conflicts_are_found_and_replaced() {
        let mut map = Map::default();
        // E is Extrude's default.
        let conflict = map.assign("Line", combo("E")).unwrap_err();
        assert_eq!(conflict, Conflict { with: "Extrude" });
        assert_eq!(map.effective("Line"), Some(combo("I")));
        map.assign_replace("Line", combo("E"));
        assert_eq!(map.effective("Line"), Some(combo("E")));
        assert_eq!(map.effective("Extrude"), None);
        assert_eq!(map.lookup(&combo("E")), Some(Action::Line));
        // Putting a command back to its own default is no change at all.
        map.reset("Line");
        map.reset("Extrude");
        assert!(!map.has_changes());
        assert!(map.assign("Extrude", combo("E")).is_ok());
        assert!(!map.has_changes());
    }

    #[test]
    fn user_key_beats_default() {
        let mut map = Map::default();
        assert_eq!(map.lookup(&combo("E")), Some(Action::Extrude));
        map.assign_replace("Hole", combo("E"));
        assert_eq!(map.lookup_user(&combo("E")), Some(Action::Hole));
        assert_eq!(map.lookup(&combo("E")), Some(Action::Hole));
        // The old default of a moved command stops firing.
        map.assign("Extrude", combo("Cmd+9")).unwrap();
        assert_eq!(map.lookup(&combo("Cmd+9")), Some(Action::Extrude));
        assert!(map.overridden(Action::Extrude));
        // Untouched defaults still work.
        assert_eq!(map.lookup(&combo("Shift+E")), Some(Action::Request(crate::modeling::Request::ExportStep)));
        assert_eq!(map.lookup(&combo("Cmd+D")), Some(Action::Duplicate));
    }

    #[test]
    fn defaults_in_the_table_all_parse_and_titles_are_unique() {
        let all = commands::all();
        let mut titles = std::collections::BTreeSet::new();
        let mut keys = std::collections::BTreeSet::new();
        for info in &all {
            assert!(titles.insert(info.title.to_lowercase()), "duplicate title {}", info.title);
            assert!(!info.title.contains('='), "{}", info.title);
            if !info.keys.is_empty() {
                let c = default_combo(info).unwrap_or_else(|| panic!("bad default {}", info.keys));
                assert!(keys.insert(c.clone()), "default key used twice: {}", c.format());
            }
        }
    }

    #[test]
    fn every_command_appears_in_the_list() {
        let panel = Panel::default();
        let rows = panel.rows("");
        let all = commands::all();
        assert_eq!(rows.len(), all.len());
        for info in &all {
            assert!(rows.iter().any(|r| r.title == info.title), "{}", info.title);
        }
        assert!(panel.rows("keyboard").iter().any(|r| r.title == "Keyboard Shortcuts…"));
        let extrude = panel.rows("extrude");
        assert!(extrude.iter().any(|r| r.title == "Extrude" && r.keys == "E"));
        assert!(panel.rows("zzzz-nothing").is_empty());
    }

    #[test]
    fn every_palette_command_accepts_a_user_shortcut() {
        let mut map = Map::default();
        for info in commands::all() {
            let key = Combo::new("F", true, true, true);
            map.assign_replace(info.title, key.clone());
            assert_eq!(map.effective(info.title), Some(key), "{}", info.title);
            assert_eq!(Map::find(info.title).map(|found| found.action), Some(info.action));
        }
    }

    #[test]
    fn recording_asks_before_taking_a_key() {
        let mut panel = Panel::default();
        panel.record("Line", combo("E"));
        assert_eq!(panel.ask.as_ref().map(|a| a.2), Some("Extrude"));
        assert_eq!(panel.map().effective("Line"), Some(combo("I")));
        panel.confirm_replace();
        assert_eq!(panel.map().effective("Line"), Some(combo("E")));
        assert_eq!(panel.map().effective("Extrude"), None);
        panel.map.reset_all();
        assert_eq!(panel.map().effective("Extrude"), Some(combo("E")));
    }

    #[test]
    fn window_draws_without_a_panic() {
        let ctx = egui::Context::default();
        let mut panel = Panel { open: true, recording: Some("Line"), ..Panel::default() };
        let _ = ctx.run(egui::RawInput::default(), |ctx| panel.ui(ctx));
        assert!(panel.recording());
    }
}
