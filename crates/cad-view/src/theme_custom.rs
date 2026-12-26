//! Colour themes people make themselves. Each one is a plain text file,
//! `themes/<name>.txt` in the app data folder, with lines like `accent = #3a8ee6`.
//! Anything missing or unreadable falls back to the theme named by `based on = …`.
use super::colours::{self, Palette, KEYS};
use egui::Context;
use std::path::{Path, PathBuf};

const MAX_NAME: usize = 40;
/// WCAG's minimum for normal-size text.
pub const MIN_CONTRAST: f32 = 4.5;

#[derive(Clone, Debug, PartialEq)]
pub struct CustomTheme {
    pub name: String,
    /// Index into the built-in theme names.
    pub base: usize,
    pub set: [Option<[u8; 3]>; 13],
}

pub fn themes_dir() -> PathBuf {
    crate::recovery::application_data().join("themes")
}

fn parse_hex(v: &str) -> Option<[u8; 3]> {
    let v = v.trim().trim_start_matches('#');
    if v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()) {
        let n = u32::from_str_radix(v, 16).ok()?.to_be_bytes();
        Some([n[1], n[2], n[3]])
    } else {
        None
    }
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

impl CustomTheme {
    /// Read a theme file. Never fails: a bad line is skipped, and a skipped
    /// or missing colour comes from the base theme.
    pub fn decode(name: &str, text: &str) -> Self {
        let mut theme = Self { name: name.to_string(), base: 0, set: [None; 13] };
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let key = key.trim().to_lowercase();
            if key == "based on" {
                let wanted = value.trim().to_lowercase();
                if let Some(i) = colours::preset_names().iter().position(|n| n.to_lowercase() == wanted) {
                    theme.base = i;
                }
            } else if let Some(i) = KEYS.iter().position(|k| *k == key) {
                if let Some(rgb) = parse_hex(value) {
                    theme.set[i] = Some(rgb);
                }
            }
        }
        theme
    }

    pub fn encode(&self) -> String {
        let mut text = format!("based on = {}\n", colours::preset_names()[self.base]);
        for (key, set) in KEYS.iter().zip(self.set) {
            if let Some(rgb) = set {
                text.push_str(&format!("{key} = {}\n", hex(rgb)));
            }
        }
        text
    }

    pub fn palette(&self) -> Palette {
        let mut p = colours::preset_palette(self.base);
        for (key, set) in self.set.iter().enumerate() {
            if let Some(rgb) = set {
                p.set(key, *rgb);
            }
        }
        p
    }

    /// Capture every colour of `p` under `name`.
    pub fn from_palette(name: &str, p: Palette) -> Self {
        let mut set = [None; 13];
        for (key, slot) in set.iter_mut().enumerate() {
            *slot = Some(p.value(key));
        }
        Self { name: name.to_string(), base: p.base(), set }
    }
}

/// A name that is safe as a file name and is not a built-in theme.
pub fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the theme a name first".into());
    }
    if name.chars().count() > MAX_NAME || !name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')) {
        return Err("Use letters, numbers, spaces, - or _ (up to 40)".into());
    }
    if colours::preset_names().iter().any(|n| n.eq_ignore_ascii_case(name)) {
        return Err(format!("{name} is a built-in theme and can't be replaced. Pick another name"));
    }
    Ok(name.to_string())
}

/// Names of the saved custom themes, A to Z.
pub fn list_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            (path.extension()?.to_str()? == "txt").then_some(())?;
            clean_name(path.file_stem()?.to_str()?).ok()
        })
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Every theme the user can pick: the built-ins, then their own.
pub fn all_names_in(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = colours::preset_names().iter().map(|n| n.to_string()).collect();
    all.extend(list_in(dir));
    all
}

pub fn save_in(dir: &Path, theme: &CustomTheme) -> Result<String, String> {
    let name = clean_name(&theme.name)?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("{name}.txt")), theme.encode()).map_err(|e| e.to_string())?;
    Ok(name)
}

pub fn load_in(dir: &Path, name: &str) -> Option<CustomTheme> {
    let name = clean_name(name).ok()?;
    let text = std::fs::read_to_string(dir.join(format!("{name}.txt"))).ok()?;
    Some(CustomTheme::decode(&name, &text))
}

pub fn delete_in(dir: &Path, name: &str) -> Result<(), String> {
    let name = clean_name(name)?;
    std::fs::remove_file(dir.join(format!("{name}.txt"))).map_err(|e| e.to_string())
}

/// Copy a shared theme file into `dir`, named after the file.
pub fn import_into(dir: &Path, file: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("Can't read that file: {e}"))?;
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let name = clean_name(stem).map_err(|why| format!("Not imported: {why}"))?;
    save_in(dir, &CustomTheme::decode(&name, &text))
}

pub fn export_to(theme: &CustomTheme, file: &Path) -> Result<(), String> {
    std::fs::write(file, theme.encode()).map_err(|e| e.to_string())
}

/// Contrast between two colours, from 1 (identical) to 21 (black on white).
pub fn contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f32 {
    let lum = |[r, g, b]: [u8; 3]| {
        let [r, g, b] = [r, g, b].map(egui::ecolor::linear_f32_from_gamma_u8);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// A short warning when the text is hard to read on the panel or background.
pub fn contrast_warning(p: Palette) -> Option<String> {
    let text = p.value(2);
    let worst = contrast_ratio(text, p.value(1)).min(contrast_ratio(text, p.value(0)));
    (worst < MIN_CONTRAST).then(|| format!("Text is hard to read here ({worst:.1}:1; aim for {MIN_CONTRAST}:1 or more)"))
}

/// Re-colour the viewport grid when the theme sets one. Axis lines keep their hues.
pub fn recolour_grid(lines: &mut [crate::camera::Line], p: Palette) {
    if let Some((minor, major)) = p.grid_lines() {
        for line in lines.iter_mut().filter(|l| l.width < 1.5) {
            line.color = if line.width > 1.0 { major } else { minor };
        }
    }
}

/// Use the saved custom theme `name` now. False if it can't be found.
pub fn use_theme(ctx: &Context, name: &str) -> bool {
    match load_in(&themes_dir(), name) {
        Some(t) => {
            colours::save_named(ctx, t.palette(), Some(t.name));
            true
        }
        None => false,
    }
}

/// Use the n-th entry of the custom list (what ⌘K's "`Theme: <name>`" rows hold).
pub fn use_index(ctx: &Context, n: usize) {
    if let Some(name) = list_in(&themes_dir()).get(n) {
        use_theme(ctx, name);
    }
}

/// "`Theme: <name>`" rows for ⌘K, one per custom theme.
pub fn theme_commands(names: &[String], query: &str) -> Vec<(String, usize)> {
    names
        .iter()
        .enumerate()
        .map(|(k, n)| (format!("Theme: {n}"), k))
        .filter(|(title, _)| {
            let searchable = format!("{} colours appearance custom", title.to_lowercase());
            query.split_whitespace().all(|w| searchable.contains(w))
        })
        .collect()
}

#[derive(Clone, Default)]
struct EditorState {
    name: String,
    note: String,
}

const LABELS: [&str; 13] = [
    "Background",
    "Panel",
    "Text",
    "Accent",
    "Selection",
    "Grid",
    "Viewport background",
    "Warning",
    "Error",
    "Top and bottom faces",
    "Front and back faces",
    "Left and right faces",
    "Curved faces",
];

/// The "Edit theme" window: start from the current theme, change colours with live preview.
pub fn editor(ctx: &Context) {
    let open_id = egui::Id::new("custom-theme");
    let mut open = ctx.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    if !open {
        return;
    }
    let state_id = egui::Id::new("custom-theme-state");
    let mut state = ctx.data(|d| d.get_temp::<EditorState>(state_id)).unwrap_or_default();
    let old = colours::active();
    let mut next = old;
    let dir = themes_dir();
    let mut action: Option<&'static str> = None;
    egui::Window::new("Edit theme").open(&mut open).resizable(false).show(ctx, |ui| {
        let now = colours::active_custom_name().unwrap_or_else(|| colours::preset_names()[old.base()].to_string());
        ui.weak(format!("Starting from {now}. Changes show straight away."));
        for (key, label) in LABELS.iter().enumerate().take(KEYS.len()) {
            ui.horizontal(|ui| {
                let mut rgb = old.value(key);
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    next.set(key, rgb);
                }
                ui.label(*label);
            });
        }
        if let Some(warning) = contrast_warning(next) {
            ui.colored_label(next.override_of(7).unwrap_or(egui::Color32::from_rgb(240, 170, 50)), warning);
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut state.name).hint_text("Name for this theme").desired_width(150.));
            if ui.button("Save as…").on_hover_text("Keeps these colours in themes/<name>.txt").clicked() {
                action = Some("save");
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Reset").on_hover_text(format!("Restore the {} colours", colours::preset_names()[old.base()])).clicked() {
                action = Some("reset");
            }
            if ui.button("Import…").clicked() {
                action = Some("import");
            }
            if ui.button("Export…").clicked() {
                action = Some("export");
            }
            if colours::active_custom_name().is_some() && ui.button("Delete").clicked() {
                action = Some("delete");
            }
        });
        let names = list_in(&dir);
        if !names.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label("Your themes:");
                for n in &names {
                    if ui.small_button(n).clicked() {
                        use_theme(ctx, n);
                    }
                }
            });
        }
        if !state.note.is_empty() {
            ui.weak(state.note.clone());
        }
    });
    let mut applied = None;
    match action {
        Some("save") => {
            let theme = CustomTheme::from_palette(&state.name, old);
            state.note = match save_in(&dir, &theme) {
                Ok(name) => {
                    applied = Some(name.clone());
                    format!("Saved theme {name}")
                }
                Err(why) => why,
            };
        }
        Some("reset") => next = colours::preset_palette(old.base()),
        Some("delete") => {
            if let Some(name) = colours::active_custom_name() {
                state.note = match delete_in(&dir, &name) {
                    Ok(()) => format!("Deleted theme {name}"),
                    Err(why) => why,
                };
                next = colours::preset_palette(old.base());
            }
        }
        Some("import") => {
            if let Some(file) = rfd::FileDialog::new().add_filter("Plonk theme", &["txt"]).pick_file() {
                state.note = match import_into(&dir, &file) {
                    Ok(name) => {
                        applied = Some(name.clone());
                        format!("Imported theme {name}")
                    }
                    Err(why) => why,
                };
            }
        }
        Some("export") => {
            let name = colours::active_custom_name().unwrap_or_else(|| "My theme".into());
            if let Some(file) = rfd::FileDialog::new().set_file_name(format!("{name}.txt")).save_file() {
                state.note = match export_to(&CustomTheme::from_palette(&name, old), &file) {
                    Ok(()) => "Theme exported".to_string(),
                    Err(why) => format!("Couldn't export: {why}"),
                };
            }
        }
        _ => {}
    }
    if let Some(name) = applied {
        use_theme(ctx, &name);
        state.name.clear();
    } else if old != next {
        // Edited by hand, so it is no longer exactly the saved one.
        colours::save_named(ctx, next, None);
    }
    ctx.data_mut(|d| {
        d.insert_temp(open_id, open);
        d.insert_temp(state_id, state);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("plonk-themes-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn file_round_trip() {
        let mut p = colours::preset_palette(3);
        p.set(3, [0x3a, 0x8e, 0xe6]);
        p.set(0, [10, 20, 30]);
        let theme = CustomTheme::from_palette("Mine", p);
        let text = theme.encode();
        assert!(text.contains("based on = Sakura") && text.contains("accent = #3a8ee6"));
        let back = CustomTheme::decode("Mine", &text);
        assert_eq!(back, theme);
        assert_eq!(back.palette().value(3), [0x3a, 0x8e, 0xe6]);
        assert_eq!(back.palette().value(0), [10, 20, 30]);
        let dir = temp("rt");
        save_in(&dir, &theme).unwrap();
        assert_eq!(load_in(&dir, "Mine"), Some(theme));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_and_bad_keys_fall_back_to_the_base_theme() {
        let t = CustomTheme::decode("x", "based on = Sakura\naccent = #123456\ntext = banana\npanel =\ngrid\n\u{0}junk\nviewport = #12");
        let p = t.palette();
        let sakura = colours::preset_palette(3);
        assert_eq!(p.value(3), [0x12, 0x34, 0x56]);
        assert_eq!(p.value(2), sakura.value(2));
        assert_eq!(p.value(1), sakura.value(1));
        assert_eq!(p.value(6), sakura.value(6));
        // No based-on line, or an unknown one: Dark.
        assert_eq!(CustomTheme::decode("x", "").palette(), colours::preset_palette(0));
        assert_eq!(CustomTheme::decode("x", "based on = Nope").base, 0);
        assert_eq!(CustomTheme::decode("x", "\u{ffff}=\n===\n").palette(), colours::preset_palette(0));
    }

    #[test]
    fn built_in_names_are_refused() {
        for n in ["Dark", "sakura", " High contrast "] {
            assert!(clean_name(n).is_err(), "{n}");
        }
        let dir = temp("builtin");
        let t = CustomTheme::from_palette("Sakura", colours::preset_palette(3));
        assert!(save_in(&dir, &t).is_err());
        assert!(!dir.join("Sakura.txt").exists());
        let shared = dir.join("Matcha.txt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&shared, "accent = #ffffff").unwrap();
        assert!(import_into(&dir, &shared).is_err());
        assert!(clean_name("../evil").is_err() && clean_name("").is_err());
        assert_eq!(clean_name(" Sunset 2 ").unwrap(), "Sunset 2");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn contrast_numbers() {
        assert!((contrast_ratio([0, 0, 0], [255, 255, 255]) - 21.).abs() < 0.01);
        assert!((contrast_ratio([9, 9, 9], [9, 9, 9]) - 1.).abs() < 0.001);
        assert!((contrast_ratio([0x77, 0x77, 0x77], [255, 255, 255]) - 4.48).abs() < 0.02);
        assert!(contrast_ratio([0x76, 0x76, 0x76], [255, 255, 255]) >= MIN_CONTRAST);
        let mut p = colours::preset_palette(1);
        assert_eq!(contrast_warning(p), None);
        p.set(2, [0xcc, 0xcc, 0xcc]);
        assert!(contrast_warning(p).unwrap().contains(":1"));
        // Every built-in theme reads well.
        for i in 0..colours::preset_names().len() {
            assert_eq!(contrast_warning(colours::preset_palette(i)), None, "{i}");
        }
    }

    #[test]
    fn theme_list_includes_custom_ones_import_export_and_delete() {
        let dir = temp("list");
        assert_eq!(all_names_in(&dir).len(), colours::preset_names().len());
        let mut p = colours::preset_palette(2);
        p.set(3, [1, 2, 3]);
        save_in(&dir, &CustomTheme::from_palette("Zed", p)).unwrap();
        save_in(&dir, &CustomTheme::from_palette("alpha", p)).unwrap();
        std::fs::write(dir.join("notes.md"), "x").unwrap();
        let all = all_names_in(&dir);
        assert_eq!(&all[colours::preset_names().len()..], ["alpha", "Zed"]);
        assert_eq!(theme_commands(&list_in(&dir), "zed")[0].0, "Theme: Zed");
        let outside = temp("shared");
        std::fs::create_dir_all(&outside).unwrap();
        let out = outside.join("shared.txt");
        export_to(&load_in(&dir, "Zed").unwrap(), &out).unwrap();
        delete_in(&dir, "Zed").unwrap();
        assert_eq!(list_in(&dir), ["alpha"]);
        assert_eq!(import_into(&dir, &out).unwrap(), "shared");
        assert_eq!(load_in(&dir, "shared").unwrap().palette().value(3), [1, 2, 3]);
        assert_eq!(list_in(&dir), ["alpha", "shared"]);
        let _ = std::fs::remove_dir_all(outside);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn colours_reach_the_interface() {
        let mut p = colours::preset_palette(0);
        p.set(2, [250, 240, 230]);
        p.set(7, [1, 2, 3]);
        let v = super::super::visuals(p);
        assert_eq!(v.override_text_color, Some(egui::Color32::from_rgb(250, 240, 230)));
        assert_eq!(v.warn_fg_color, egui::Color32::from_rgb(1, 2, 3));
        // The saved theme.txt keeps the extra colours.
        assert_eq!(colours::preset_palette(0).value(5), [89, 100, 118]);
    }
}
