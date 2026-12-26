//! One searchable Settings window. The settings stay where they have always
//! been saved; this window only reads and writes them through the same
//! functions the menus use.
use crate::modeling::{Snap, SNAP_STEPS};
use crate::print_cost::CostSettings;
use crate::print_profile::{PrintProfile, Supports, MATERIALS, QUALITIES};
use crate::toolbox::{Labels, Place, Settings as Toolbar, Size};
use cad_plop::Engine;
use egui::Context;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Id {
    Theme,
    PanelOpacity,
    ReduceTransparency,
    TouchMode,
    ShowGrid,
    SnapToGrid,
    SnapStep,
    ToolbarPlace,
    ToolbarSize,
    ToolbarLabels,
    ToolbarLength,
    ToolbarSmart,
    ToolbarTips,
    Engine,
    Material,
    Quality,
    Supports,
    FilamentPrice,
    PrinterWatts,
    ElectricityPrice,
    Autosave,
    LiveControl,
}

/// What the Live control row shows, and what the person asked for.
#[derive(Default)]
pub struct Connection {
    pub on: bool,
    /// Started with `PLONK_SOCKET`, so the switch can't turn it on again.
    pub from_launch: bool,
    pub path: String,
    pub problem: Option<String>,
    pub want: Option<bool>,
}

pub struct Row {
    pub id: Id,
    pub group: &'static str,
    pub name: &'static str,
    pub explain: &'static str,
    pub keywords: &'static str,
}

const fn row(id: Id, group: &'static str, name: &'static str, explain: &'static str, keywords: &'static str) -> Row {
    Row { id, group, name, explain, keywords }
}

pub const ROWS: &[Row] = &[
    row(Id::Theme, "Look", "Theme", "The colours of the panels and the 3D view.", "dark light colour color midnight sakura matcha contrast appearance custom edit theme share"),
    row(Id::PanelOpacity, "Look", "Panel opacity", "How solid the panels are. Lower lets the model show through.", "transparent see through glass transparency"),
    row(Id::ReduceTransparency, "Look", "Reduce transparency", "Make every panel solid. Turn off to go back to the last see-through level.", "solid opaque accessibility glass"),
    row(Id::TouchMode, "Look", "Touch mode", "Bigger buttons, an on-screen key bar and a number pad, for fingers and Apple Pencil.", "ipad pencil finger big tablet"),
    row(Id::ShowGrid, "Canvas", "Show grid", "Draw the grid on the work plane. Not saved between launches.", "lines plane"),
    row(Id::SnapToGrid, "Canvas", "Snap to grid", "Mouse points jump to the grid. Hold Shift to flip it for one move. Not saved between launches.", "magnet round"),
    row(Id::SnapStep, "Canvas", "Snap step", "How far apart the snap points are, in mm. Not saved between launches.", "units millimetre mm size distance"),
    row(Id::ToolbarPlace, "Toolbar", "Toolbar position", "Where the tool shelf sits: top, left or bottom.", "shelf tools side"),
    row(Id::ToolbarSize, "Toolbar", "Toolbar size", "How big the tool buttons are.", "shelf small large buttons"),
    row(Id::ToolbarLabels, "Toolbar", "Tool labels", "Show icons only, icons with names, or names only.", "shelf text icons names"),
    row(Id::ToolbarLength, "Toolbar", "Tools shown", "How many pinned tools show before the rest go into the menu.", "shelf pinned count length"),
    row(Id::ToolbarSmart, "Toolbar", "Suggest tools", "Show the tools that fit what you have picked.", "smart shelf context"),
    row(Id::ToolbarTips, "Toolbar", "Hover tips", "Show tool names and hints when you hover.", "tooltips help hints"),
    row(Id::Engine, "Geometry", "Geometry engine", "Open CASCADE is the proven default. Plop is experimental and only changes who welds each solid's mesh.", "occt opencascade plop kernel mesh"),
    row(Id::Material, "Printing", "Material", "The filament you print with. It sets the fit gaps and the temperatures.", "pla petg filament plastic bed nozzle temperature"),
    row(Id::Quality, "Printing", "Print quality", "Layer height for slicing: Fine is slow and smooth, Draft is quick.", "layer height slicer cura fine draft standard"),
    row(Id::Supports, "Printing", "Supports", "Off, only where needed (Smart), or everywhere under overhangs.", "overhang scaffold"),
    row(Id::FilamentPrice, "Printing", "Filament price", "What a 1 kg spool costs you, in SGD. Used for the cost estimate.", "sgd money spool cost dollars"),
    row(Id::PrinterWatts, "Printing", "Printer power", "What your printer draws while printing, in watts.", "electricity watt cost"),
    row(Id::ElectricityPrice, "Printing", "Electricity price", "Your tariff in SGD per kWh, for the cost estimate.", "sgd money tariff cost kwh"),
    row(Id::Autosave, "Files", "Autosave", "Plonk keeps a recovery copy every 2 minutes while you have unsaved changes. Fixed; find copies under File > Open Autosave.", "backup recover crash save"),
    row(Id::LiveControl, "Connections", "Live control", "Let tools on this Mac read the open document, add boxes and undo. While it's on, any program running under your account can do that, so turn it on only when you need it.", "mcp socket connect local automation script remote"),
];

/// Rows matching `query`: every word must appear in the name, explanation,
/// group or keywords, ignoring case. An empty query shows everything.
pub fn search(query: &str) -> Vec<&'static Row> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    ROWS.iter()
        .filter(|r| {
            let hay = format!("{} {} {} {}", r.name, r.explain, r.group, r.keywords).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

/// The live values this window edits.
pub struct Live<'a> {
    pub grid: &'a mut bool,
    pub snap: &'a mut Snap,
    pub shelf: &'a mut Toolbar,
    pub profile: &'a mut PrintProfile,
    pub cost: &'a mut CostSettings,
    pub engine: Engine,
    pub connection: &'a mut Connection,
}

/// Put one setting back to its default and save it where it is normally saved.
/// Returns the engine to switch to, if that is what changed.
pub fn reset(id: Id, ctx: &Context, live: &mut Live) -> Option<Engine> {
    let toolbar = Toolbar::default();
    let profile = PrintProfile::default();
    let cost = CostSettings::default();
    match id {
        Id::Theme => crate::theme::colours::choose_preset(ctx, 0),
        Id::PanelOpacity | Id::ReduceTransparency => crate::theme::set_panel_opacity(ctx, crate::theme::DEFAULT_OPACITY),
        Id::TouchMode => crate::theme::set_touch_mode(ctx, false),
        Id::ShowGrid => *live.grid = true,
        Id::SnapToGrid => live.snap.on = Snap::default().on,
        Id::SnapStep => live.snap.step = Snap::default().step,
        Id::ToolbarPlace => live.shelf.place = toolbar.place,
        Id::ToolbarSize => live.shelf.size = toolbar.size,
        Id::ToolbarLabels => live.shelf.labels = toolbar.labels,
        Id::ToolbarLength => live.shelf.length = toolbar.length,
        Id::ToolbarSmart => live.shelf.smart = toolbar.smart,
        Id::ToolbarTips => live.shelf.tooltips = toolbar.tooltips,
        Id::Engine => return (live.engine != Engine::Occt).then_some(Engine::Occt),
        Id::Material => live.profile.material = profile.material,
        Id::Quality => live.profile.quality = profile.quality,
        Id::Supports => live.profile.supports = profile.supports,
        Id::FilamentPrice => live.cost.price_per_kg = cost.price_per_kg,
        Id::PrinterWatts => live.cost.printer_watts = cost.printer_watts,
        Id::ElectricityPrice => live.cost.price_per_kwh = cost.price_per_kwh,
        Id::Autosave => {}
        Id::LiveControl => live.connection.want = Some(false),
    }
    save(id, live);
    None
}

fn save(id: Id, live: &Live) {
    match id {
        Id::ToolbarPlace | Id::ToolbarSize | Id::ToolbarLabels | Id::ToolbarLength | Id::ToolbarSmart | Id::ToolbarTips => live.shelf.save(),
        Id::Material | Id::Quality | Id::Supports => live.profile.save(),
        Id::FilamentPrice | Id::PrinterWatts | Id::ElectricityPrice => live.cost.save(),
        _ => {}
    }
}

/// The data folder: toolbar.txt, theme.txt and the other plain-text settings live here.
pub fn settings_folder() -> std::path::PathBuf {
    crate::recovery::application_data()
}

fn reveal_folder() -> std::io::Result<()> {
    let folder = settings_folder();
    std::fs::create_dir_all(&folder)?;
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(not(target_os = "macos"))]
    let opener = "xdg-open";
    std::process::Command::new(opener).arg(&folder).spawn().map(|_| ())
}

#[derive(Default)]
pub struct Window {
    open: bool,
    query: String,
    focus: bool,
    message: Option<String>,
}

impl Window {
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }

    /// Draw the window. Returns an engine the caller should switch to.
    pub fn show(&mut self, ctx: &Context, live: &mut Live) -> Option<Engine> {
        if !self.open {
            return None;
        }
        let mut open = true;
        let mut engine = None;
        egui::Window::new("Settings")
            .open(&mut open)
            .default_width(520.)
            .default_height(560.)
            .show(ctx, |ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("Search settings, e.g. dark, snap, PETG")
                        .desired_width(f32::INFINITY),
                );
                if std::mem::take(&mut self.focus) {
                    edit.request_focus();
                }
                ui.add_space(6.);
                let rows = search(&self.query);
                egui::ScrollArea::vertical().max_height(ui.available_height() - 60.).show(ui, |ui| {
                    if rows.is_empty() {
                        ui.weak("No settings match. Try a shorter word.");
                    }
                    let mut group = "";
                    for r in rows {
                        if r.group != group {
                            group = r.group;
                            ui.add_space(8.);
                            ui.heading(group);
                        }
                        ui.add_space(4.);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(250.);
                                ui.strong(r.name);
                                ui.weak(r.explain);
                            });
                            ui.vertical(|ui| {
                                control(ui, r.id, ctx, live, &mut engine);
                                if r.id != Id::Autosave
                                    && ui.small_button("Reset").on_hover_text("Back to the default").clicked()
                                {
                                    engine = engine.or(reset(r.id, ctx, live));
                                }
                            });
                        });
                        ui.separator();
                    }
                });
                ui.horizontal(|ui| {
                    if ui
                        .button("Open settings folder")
                        .on_hover_text("Plain text files you can edit and share (toolbar.txt, theme.txt)")
                        .clicked()
                    {
                        self.message = reveal_folder().err().map(|e| format!("Couldn't open the folder: {e}"));
                    }
                    ui.weak(settings_folder().display().to_string());
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Export workspace…").clicked() {
                        if let Some(path) = rfd::FileDialog::new().set_file_name("plonk-workspace.txt").add_filter("Text file", &["txt"]).save_file() {
                            self.message = crate::workspace_file::export(&settings_folder()).and_then(|text| std::fs::write(path, text).map_err(|e| e.to_string())).err().map(|e| format!("Workspace export failed: {e}"));
                            if self.message.is_none() { self.message = Some("Workspace exported. Settings that reload at launch need a restart after import.".into()); }
                        }
                    }
                    if ui.button("Import workspace…").clicked() {
                        if let Some(path) = rfd::FileDialog::new().add_filter("Text file", &["txt"]).pick_file() {
                            self.message = match std::fs::read_to_string(path) {
                                Err(e) => Some(format!("Workspace import failed: {e}")),
                                Ok(text) => match crate::workspace_file::import(&settings_folder(), &text) {
                                    Err(e) => Some(format!("Workspace import failed: {e}")),
                                    Ok((unknown, backup)) => {
                                        let skipped = if unknown.is_empty() { String::new() } else { format!(" Skipped unknown sections: {}.", unknown.join(", ")) };
                                        Some(format!("Workspace imported. Backup: {}. Restart Plonk to apply all settings.{skipped}", backup.display()))
                                    }
                                },
                            };
                        }
                    }
                    if ui.button("Reset everything to default").clicked() {
                        live.connection.want = Some(false);
                        match crate::workspace_file::reset(&settings_folder()) {
                            Ok(path) => self.message = Some(format!("Settings reset. Backup: {}. Restart Plonk to apply defaults.", path.display())),
                            Err(e) => self.message = Some(format!("Couldn't reset settings: {e}")),
                        }
                    }
                });
                if let Some(m) = &self.message {
                    ui.colored_label(egui::Color32::LIGHT_RED, m);
                }
            });
        self.open = open;
        engine
    }
}

fn pick<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let before = *value;
    ui.horizontal_wrapped(|ui| {
        for (v, label) in options {
            ui.selectable_value(value, *v, *label);
        }
    });
    *value != before
}

fn control(ui: &mut egui::Ui, id: Id, ctx: &Context, live: &mut Live, want: &mut Option<Engine>) {
    let changed = match id {
        Id::Theme => {
            let all = crate::theme::custom::all_names_in(&crate::theme::custom::themes_dir());
            let built_in = crate::theme::colours::preset_names().len();
            let using = crate::theme::colours::active_custom_name();
            let shown = using.clone().unwrap_or_else(|| all[crate::theme::colours::current_preset()].clone());
            let mut pick = None;
            egui::ComboBox::from_id_source("settings theme").selected_text(shown).show_ui(ui, |ui| {
                for (i, n) in all.iter().enumerate() {
                    if i == built_in {
                        ui.separator();
                    }
                    let on = if i < built_in { using.is_none() && i == crate::theme::colours::current_preset() } else { using.as_ref() == Some(n) };
                    if ui.selectable_label(on, n).clicked() {
                        pick = Some(if i < built_in { Err(i) } else { Ok(n.clone()) });
                    }
                }
            });
            match pick {
                Some(Err(i)) => crate::theme::colours::choose_preset(ctx, i),
                Some(Ok(name)) => {
                    crate::theme::custom::use_theme(ctx, &name);
                }
                None => {}
            }
            if ui.small_button("Edit Theme…").on_hover_text("Change the colours, save your own theme, share it as a file").clicked() {
                crate::theme::colours::menu(ctx, 46);
            }
            false
        }
        Id::PanelOpacity => {
            let mut percent = crate::theme::panel_opacity(ctx) * 100.;
            if ui
                .add(egui::Slider::new(&mut percent, crate::theme::MIN_OPACITY * 100. ..=100.).step_by(1.).suffix("%"))
                .changed()
            {
                crate::theme::set_panel_opacity(ctx, percent / 100.);
            }
            false
        }
        Id::ReduceTransparency => {
            let mut solid = crate::theme::opaque_controls(ctx);
            if ui.checkbox(&mut solid, "Solid panels").changed() {
                crate::theme::toggle_transparency(ctx);
            }
            false
        }
        Id::TouchMode => {
            let mut on = crate::theme::touch_mode(ctx);
            if ui.checkbox(&mut on, "On").changed() {
                crate::theme::set_touch_mode(ctx, on);
            }
            false
        }
        Id::ShowGrid => ui.checkbox(live.grid, "On").changed(),
        Id::SnapToGrid => ui.checkbox(&mut live.snap.on, "On").changed(),
        Id::SnapStep => {
            let steps: Vec<(f64, String)> = SNAP_STEPS.iter().map(|s| (*s, format!("{s} mm"))).collect();
            let before = live.snap.step;
            egui::ComboBox::from_id_source("settings snap step")
                .selected_text(format!("{} mm", live.snap.step))
                .show_ui(ui, |ui| {
                    for (s, label) in &steps {
                        ui.selectable_value(&mut live.snap.step, *s, label);
                    }
                });
            live.snap.step != before
        }
        Id::ToolbarPlace => pick(ui, &mut live.shelf.place, &[(Place::Top, "Top"), (Place::Left, "Left"), (Place::Bottom, "Bottom")]),
        Id::ToolbarSize => pick(ui, &mut live.shelf.size, &[(Size::Small, "Small"), (Size::Medium, "Medium"), (Size::Large, "Large")]),
        Id::ToolbarLabels => pick(ui, &mut live.shelf.labels, &[(Labels::Icons, "Icons"), (Labels::Both, "Both"), (Labels::Names, "Names")]),
        Id::ToolbarLength => ui.add(egui::Slider::new(&mut live.shelf.length, 1..=crate::toolbox::ENTRIES.len())).changed(),
        Id::ToolbarSmart => ui.checkbox(&mut live.shelf.smart, "On").changed(),
        Id::ToolbarTips => ui.checkbox(&mut live.shelf.tooltips, "On").changed(),
        Id::Engine => {
            let mut wanted = live.engine;
            pick(ui, &mut wanted, &[(Engine::Occt, "Open CASCADE"), (Engine::Plop, "Plop (experimental)")]);
            if wanted != live.engine {
                *want = Some(wanted);
            }
            false
        }
        Id::Material => {
            let options: Vec<(usize, &str)> = MATERIALS.iter().enumerate().map(|(i, m)| (i, m.name)).collect();
            pick(ui, &mut live.profile.material, &options)
        }
        Id::Quality => {
            let options: Vec<(usize, &str)> = QUALITIES.iter().enumerate().map(|(i, q)| (i, q.name)).collect();
            pick(ui, &mut live.profile.quality, &options)
        }
        Id::Supports => pick(ui, &mut live.profile.supports, &[(Supports::Off, "Off"), (Supports::Smart, "Smart"), (Supports::Everywhere, "Everywhere")]),
        Id::FilamentPrice => ui.add(egui::DragValue::new(&mut live.cost.price_per_kg).clamp_range(0.0..=1000.0).prefix("S$").suffix(" /kg")).changed(),
        Id::PrinterWatts => ui.add(egui::DragValue::new(&mut live.cost.printer_watts).clamp_range(0.0..=5000.0).suffix(" W")).changed(),
        Id::ElectricityPrice => ui.add(egui::DragValue::new(&mut live.cost.price_per_kwh).clamp_range(0.0..=10.0).speed(0.01).prefix("S$").suffix(" /kWh")).changed(),
        Id::Autosave => {
            ui.label("Every 2 min");
            false
        }
        Id::LiveControl => {
            let connection = &mut *live.connection;
            let mut on = connection.on;
            let enabled = on || !connection.from_launch;
            if ui.add_enabled(enabled, egui::Checkbox::new(&mut on, "Let local tools connect")).changed() {
                connection.want = Some(on);
            }
            if connection.from_launch {
                ui.weak("Set by PLONK_SOCKET for this launch only.");
            }
            if let Some(problem) = &connection.problem {
                ui.colored_label(egui::Color32::LIGHT_RED, problem);
            }
            if ui.small_button("Copy socket path").on_hover_text(&connection.path).clicked() {
                ui.output_mut(|o| o.copied_text = connection.path.clone());
            }
            false
        }
    };
    if changed {
        save(id, live);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(q: &str) -> Vec<&'static str> {
        search(q).into_iter().map(|r| r.name).collect()
    }

    #[test]
    fn empty_search_shows_every_row() {
        assert_eq!(search("").len(), ROWS.len());
        assert_eq!(search("   ").len(), ROWS.len());
    }

    #[test]
    fn search_matches_name_explanation_keyword_and_ignores_case() {
        assert!(names("TOUCH MODE").contains(&"Touch mode"));
        assert!(names("apple pencil").contains(&"Touch mode")); // explanation
        assert!(names("dark").contains(&"Theme")); // keyword
        assert!(names("PETG").contains(&"Material"));
        assert!(names("sgd").contains(&"Filament price"));
        assert_eq!(names("mcp"), ["Live control"]);
        assert!(names("zzzz-nothing").is_empty());
    }

    #[test]
    fn every_row_is_explained_and_ids_are_unique() {
        for (i, r) in ROWS.iter().enumerate() {
            assert!(r.explain.len() > 15, "{} needs a plain explanation", r.name);
            assert!(!r.name.is_empty() && !r.group.is_empty());
            assert!(ROWS[..i].iter().all(|o| o.id != r.id), "{:?} twice", r.id);
        }
    }

    #[test]
    fn reset_restores_defaults() {
        let ctx = Context::default();
        let mut grid = false;
        let mut snap = Snap { on: false, step: 5., shift: false };
        let mut shelf = Toolbar { place: Place::Left, length: 3, ..Toolbar::default() };
        let mut profile = PrintProfile { material: 1, supports: Supports::Everywhere, ..PrintProfile::default() };
        let mut cost = CostSettings { price_per_kg: 99., ..CostSettings::default() };
        let mut connection = Connection { on: true, ..Connection::default() };
        let mut live = Live {
            connection: &mut connection,
            grid: &mut grid,
            snap: &mut snap,
            shelf: &mut shelf,
            profile: &mut profile,
            cost: &mut cost,
            engine: Engine::Plop,
        };
        for id in [Id::ShowGrid, Id::SnapToGrid, Id::SnapStep, Id::ToolbarPlace, Id::ToolbarLength, Id::Material, Id::Supports, Id::FilamentPrice] {
            assert_eq!(reset(id, &ctx, &mut live), None);
        }
        assert_eq!(reset(Id::Engine, &ctx, &mut live), Some(Engine::Occt));
        reset(Id::LiveControl, &ctx, &mut live);
        assert_eq!(live.connection.want, Some(false));
        crate::theme::set_touch_mode(&ctx, true);
        reset(Id::TouchMode, &ctx, &mut live);
        assert!(!crate::theme::touch_mode(&ctx));
        reset(Id::PanelOpacity, &ctx, &mut live);
        assert_eq!(crate::theme::panel_opacity(&ctx), crate::theme::DEFAULT_OPACITY);
        assert!(grid && snap.on && snap.step == 1.);
        assert_eq!(shelf.place, Toolbar::default().place);
        assert_eq!(shelf.length, Toolbar::default().length);
        assert_eq!(profile.material, 0);
        assert_eq!(profile.supports, Supports::Off);
        assert_eq!(cost.price_per_kg, CostSettings::default().price_per_kg);
    }
}
