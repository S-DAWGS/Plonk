use crate::modeling::Request;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Select,
    Line,
    Circle,
    Arc,
    Extrude,
    Revolve,
    Loft,
    Sweep,
    Pipe,
    Rectangle,
    SketchRectangle,
    Polygon,
    Pattern,
    Pull,
    Hole,
    Fillet,
    Chamfer,
    Shell,
    Move,
    Center,
    Rotate,
    Combine,
    Measure,
    Grid,
    Snap,
    ResetView,
    AddBlock,
    Delete,
    Snapshot,
    Obj,
    Request(Request),
}

struct Command {
    action: Action,
    title: &'static str,
    keys: &'static str,
    keywords: &'static str,
}

use crate::modeling::Request as File;
use Action::*;

const COMMANDS: &[Command] = &[
    command(Select, "Select / cancel tool", "Esc", "pointer"),
    command(Line, "Line", "I", "sketch"),
    command(Circle, "Circle", "C", "sketch radius"),
    command(Arc, "Arc", "A", "sketch curve"),
    command(Extrude, "Extrude", "X", "push sketch boss pocket"),
    command(Revolve, "Revolve", "V", "turn sketch axis lathe"),
    command(Loft, "Loft", "J", "profiles sections taper"),
    command(Sweep, "Sweep", "", "profile path"),
    command(Pipe, "Pipe", "", "tube path sweep"),
    command(Rectangle, "Rectangle", "R", "box"),
    command(SketchRectangle, "Sketch rectangle", "⇧R", "outline"),
    command(Polygon, "Sketch polygon", "⇧P", "outline"),
    command(
        Pattern,
        "Pattern / mirror",
        "N",
        "repeat array linear radial",
    ),
    command(Pull, "Pull face", "P", "resize press"),
    command(Hole, "Hole", "H", "drill bore"),
    command(Fillet, "Fillet", "L", "round edge"),
    command(Chamfer, "Chamfer", "K", "bevel edge"),
    command(Shell, "Shell", "W", "hollow thickness"),
    command(Move, "Move", "M", "translate"),
    command(
        Center,
        "Center on XY origin",
        "⇧C",
        "align move centre translate",
    ),
    command(Rotate, "Rotate", "T", "turn angle"),
    command(Combine, "Combine", "U", "boolean union subtract intersect"),
    command(Measure, "Measure", "D", "distance"),
    command(
        Request(File::Simulation),
        "Simulation preview",
        "",
        "fea cfd stress tension air fluid flow",
    ),
    command(Grid, "Toggle grid", "G", "ground"),
    command(Snap, "Toggle snap", "", "step"),
    command(ResetView, "Reset view", "F", "fit camera"),
    command(AddBlock, "Add test block", "B", "cube"),
    command(Delete, "Delete selected body", "Backspace", "remove"),
    command(Request(File::Undo), "Undo", "Z", "history"),
    command(Request(File::Redo), "Redo", "Y", "history"),
    command(Request(File::Open), "Open scene…", "⌘O", "load file"),
    command(Request(File::Save), "Save scene", "⌘S", "file"),
    command(Request(File::SaveAs), "Save scene as…", "⇧⌘S", "file"),
    command(Snapshot, "Save scene snapshot", "S", "file"),
    command(Obj, "Export OBJ", "O", "file mesh"),
    command(Request(File::ExportStl), "Export STL…", "E", "mesh print"),
    command(Request(File::ExportStep), "Export STEP…", "⇧E", "CAD solid"),
    command(Request(File::ImportStep), "Import STEP…", "⇧I", "CAD solid"),
];

const fn command(
    action: Action,
    title: &'static str,
    keys: &'static str,
    keywords: &'static str,
) -> Command {
    Command {
        action,
        title,
        keys,
        keywords,
    }
}

/// The bundled UI font has no Shift glyph. Key matching keeps the compact token.
pub fn shortcut_label(keys: &str) -> String {
    keys.replace('⇧', "Shift+")
}

pub fn shortcut(key: &str, command: bool, shift: bool) -> Option<Action> {
    let key = key.to_ascii_uppercase();
    match (key.as_str(), command, shift) {
        ("Q", false, false) => return Some(Polygon),
        ("Z", true, false) => return Some(Request(File::Undo)),
        ("Z", true, true) => return Some(Request(File::Redo)),
        _ => {}
    }
    let modifier = match (command, shift, key.as_str()) {
        (true, true, _) => "⇧⌘",
        (true, false, _) => "⌘",
        (false, true, "C" | "E" | "I" | "R" | "P") => "⇧",
        _ => "",
    };
    let keys = format!("{modifier}{key}");
    COMMANDS
        .iter()
        .find(|cmd| cmd.keys.eq_ignore_ascii_case(&keys))
        .map(|cmd| cmd.action)
}

fn matches(command: &Command, query: &str) -> bool {
    let searchable = format!(
        "{} {} {}",
        command.title.to_lowercase(),
        command.keys.to_lowercase(),
        command.keywords
    );
    query
        .split_whitespace()
        .all(|word| searchable.contains(word))
}

#[derive(Default)]
pub struct Palette {
    open: bool,
    first_frame: bool,
    query: String,
    choice: usize,
}

impl Palette {
    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.query.clear();
            self.choice = 0;
            self.first_frame = true;
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        if !self.open {
            return None;
        }
        let (escape, up, down, enter) = ctx.input_mut(|input| {
            let mut pressed = |key| input.consume_key(egui::Modifiers::NONE, key);
            (
                pressed(egui::Key::Escape),
                pressed(egui::Key::ArrowUp),
                pressed(egui::Key::ArrowDown),
                pressed(egui::Key::Enter),
            )
        });
        if escape {
            self.open = false;
            return None;
        }

        // Draw a foreground scrim that captures clicks away from the search box.
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("command-palette-scrim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (response, painter) = ui.allocate_painter(screen.size(), egui::Sense::click());
                painter.rect_filled(screen, 0., egui::Color32::from_black_alpha(110));
                if response.clicked() {
                    self.open = false;
                }
            });
        let mut run = None;
        let width = (screen.width() - 44.).clamp(160., 440.);
        egui::Area::new(egui::Id::new("command-palette"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(
                screen.center().x - width * 0.5,
                screen.top() + 70.,
            ))
            .show(ctx, |ui| {
                egui::Frame::popup(&ctx.style()).show(ui, |ui| {
                    ui.set_width(width - 20.);
                    let search = ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .hint_text("Search commands…")
                            .desired_width(f32::INFINITY),
                    );
                    if self.first_frame {
                        search.request_focus();
                        self.first_frame = false;
                    }
                    if search.changed() {
                        self.choice = 0;
                    }
                    let query = self.query.to_lowercase();
                    let results: Vec<_> = COMMANDS
                        .iter()
                        .filter(|command| matches(command, &query))
                        .collect();
                    if results.is_empty() {
                        ui.weak("No matching commands");
                        return;
                    }
                    let last = results.len() - 1;
                    self.choice = self.choice.min(last);
                    if up {
                        self.choice = self.choice.checked_sub(1).unwrap_or(last);
                    }
                    if down {
                        self.choice = (self.choice + 1) % results.len();
                    }
                    if enter {
                        run = Some(results[self.choice].action);
                    }
                    egui::ScrollArea::vertical()
                        .max_height((screen.height() - 150.).clamp(80., 280.))
                        .show(ui, |ui| {
                            for (index, command) in results.into_iter().enumerate() {
                                let row = ui.selectable_label(
                                    index == self.choice,
                                    format!(
                                        "{}    {}",
                                        command.title,
                                        shortcut_label(command.keys)
                                    ),
                                );
                                if (up || down || search.changed()) && index == self.choice {
                                    row.scroll_to_me(None);
                                }
                                if row.clicked() {
                                    run = Some(command.action);
                                }
                            }
                        });
                });
            });
        if run.is_some() {
            self.open = false;
        }
        run
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_and_shortcut_resolve_the_same_actions() {
        let find = |query| {
            COMMANDS
                .iter()
                .filter(|command| matches(command, query))
                .map(|command| command.action)
                .collect::<Vec<_>>()
        };
        assert_eq!(find("step export"), [Request(File::ExportStep)]);
        assert_eq!(find("step import"), [Request(File::ImportStep)]);
        assert_eq!(find("lathe"), [Revolve]);
        assert_eq!(find("taper"), [Loft]);
        assert_eq!(shortcut_label("⇧P"), "Shift+P");
        assert_eq!(shortcut("p", false, false), Some(Pull));
        assert_eq!(shortcut("p", false, true), Some(Polygon));
        assert_eq!(shortcut("c", false, false), Some(Circle));
        assert_eq!(shortcut("c", false, true), Some(Center));
        assert_eq!(shortcut("q", false, false), Some(Polygon));
        assert_eq!(shortcut("v", false, false), Some(Revolve));
        assert_eq!(shortcut("j", false, false), Some(Loft));
        assert_eq!(shortcut("e", false, true), Some(Request(File::ExportStep)));
        assert_eq!(shortcut("z", true, true), Some(Request(File::Redo)));
        assert_eq!(shortcut("s", true, true), Some(Request(File::SaveAs)));
        assert_eq!(shortcut("backspace", false, false), Some(Delete));
    }
}
