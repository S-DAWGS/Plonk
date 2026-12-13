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
    DripLip,
    Rectangle,
    SketchRectangle,
    Polygon,
    Pattern,
    Pull,
    Hole,
    Thread,
    Fillet,
    Chamfer,
    Shell,
    Move,
    Center,
    Rotate,
    Combine,
    Measure,
    ViewTop,
    ViewBottom,
    ViewFront,
    ViewBack,
    ViewLeft,
    ViewRight,
    ViewIso,
    Perspective,
    ZoomSelection,
    Section,
    Hide,
    ShowAll,
    Isolate,
    Spline,
    DeleteFace,
    OffsetFace,
    OffsetSolid,
    OffsetOutline,
    Trim,
    Corner,
    Split,
    Draft,
    Grid,
    Snap,
    ResetView,
    Display(crate::display::DisplayMode),
    CycleDisplay,
    AddBlock,
    Delete,
    Duplicate,
    SelectAll,
    Mold,
    Gear,
    BatteryHolder,
    CableClips,
    Text,
    TestKit,
    CustomiseToolbar,
    /// Switch the toolbar to saved layout number n (see `toolbox::Shelf::layout_names`).
    SwitchLayout(u8),
    /// Use the n-th custom colour theme (see `theme::custom::list_in`).
    UserTheme(u8),
    Settings,
    KeyboardShortcuts,
    ExportRender,
    CalmMode,
    DetailSimple,
    DetailFull,
    Snapshot,
    Obj,
    Request(Request),
    /// A command that also lives in the native menu, run the same way the menu runs it.
    Menu(crate::menu_commands::MenuCommand),
}

impl Action {
    /// True for commands that start a modelling tool: Space starts these again.
    pub fn repeatable(self) -> bool {
        matches!(
            self,
            Line | Circle
                | Arc
                | Extrude
                | Revolve
                | Loft
                | Sweep
                | Pipe
                | DripLip
                | Rectangle
                | SketchRectangle
                | Polygon
                | Pattern
                | Pull
                | Hole
                | Fillet
                | Chamfer
                | Shell
                | Move
                | Rotate
                | Combine
                | Measure
                | Spline
                | DeleteFace
                | OffsetFace
                | OffsetSolid
                | OffsetOutline
                | Trim
                | Corner
                | Split
                | Draft
        )
    }

    /// The name shown in the command palette.
    /// The keyboard shortcut, as written in the command list ("" for none).
    pub fn keys(self) -> &'static str {
        COMMANDS.iter().find(|c| c.action == self).map_or("", |c| c.keys)
    }

    pub fn title(self) -> &'static str {
        COMMANDS
            .iter()
            .find(|c| c.action == self)
            .map_or("command", |c| c.title)
    }
}

struct Command {
    action: Action,
    title: &'static str,
    keys: &'static str,
    keywords: &'static str,
}

use crate::modeling::Request as File;
use Action::*;
use crate::menu_commands::MenuCommand as M;

const COMMANDS: &[Command] = &[
    command(Select, "Select / cancel tool", "Esc", "pointer"),
    command(Line, "Line", "I", "sketch"),
    command(Circle, "Circle", "C", "sketch radius"),
    command(Arc, "Arc", "A", "sketch curve"),
    command(Extrude, "Extrude", "E", "push sketch boss pocket"),
    command(Revolve, "Revolve", "V", "turn sketch axis lathe"),
    command(Loft, "Loft", "J", "profiles sections taper"),
    command(Sweep, "Sweep", "", "profile path"),
    command(Pipe, "Pipe", "", "tube path sweep"),
    command(DripLip, "Drip lip", "", "rain shield edge water deflector"),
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
    command(Thread, "Thread", "", "screw bolt nut helix tap"),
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
    command(Spline, "Spline", "⇧S", "sketch curve smooth bezier"),
    command(
        DeleteFace,
        "Delete face",
        "⇧V",
        "remove heal defeature fillet hole boss",
    ),
    command(
        OffsetFace,
        "Offset face",
        "⇧O",
        "move face neighbours follow",
    ),
    command(OffsetSolid, "Offset Solid", "", "expand grow shrink all sides box cylinder"),
    command(
        OffsetOutline,
        "Offset outline",
        "⇧L",
        "sketch expand grow shrink circle profile inset outset wall",
    ),
    command(Trim, "Trim curve", "⇧T", "sketch cut remove piece"),
    command(
        Corner,
        "Round sketch corner",
        "⇧A",
        "sketch fillet corner arc",
    ),
    command(Split, "Split body by plane", "⇧K", "cut knife slice"),
    command(Draft, "Draft face", "⇧D", "tilt angle mould slope"),
    command(ViewTop, "Top view", "5", "camera plan"),
    command(ViewBottom, "Bottom view", "⇧5", "camera underside below flat"),
    command(ViewFront, "Front view", "6", "camera elevation"),
    command(ViewBack, "Back view", "⇧6", "camera rear elevation"),
    command(ViewLeft, "Left view", "⇧7", "camera side"),
    command(ViewRight, "Right view", "7", "camera side"),
    command(ViewIso, "Isometric view", "8", "camera 3d"),
    command(
        Perspective,
        "Perspective / flat view",
        "9",
        "camera orthographic",
    ),
    command(ZoomSelection, "Zoom to selection", ".", "frame focus fit"),
    command(
        Section,
        "Section view (cycles X, Y, Z, off)",
        "⇧X",
        "cut away clip",
    ),
    command(Hide, "Hide selected", "⇧H", "visibility"),
    command(ShowAll, "Show all bodies", "⇧G", "unhide visibility"),
    command(Isolate, "Isolate selected", "⇧F", "solo visibility"),
    command(
        Request(File::ExplodedView),
        "Exploded View",
        "",
        "spread assembly parts separate collapse",
    ),
    command(
        Request(File::Animate),
        "Animate",
        "",
        "keyframe timeline pose playback",
    ),
    command(
        Request(File::Simulation),
        "Simulation preview",
        "",
        "fea cfd stress tension air fluid flow",
    ),
    command(
        Request(File::BenchbrickPlumbing),
        "Benchbrick Plumbing Preview",
        "",
        "film processor water pump rinse bottle tank",
    ),
    command(Grid, "Toggle grid", "G", "ground"),
    command(Snap, "Toggle snap", "", "step"),
    command(
        Display(crate::display::DisplayMode::ShadedEdges),
        "Display: Shaded with edges",
        "",
        "viewport display model",
    ),
    command(
        Display(crate::display::DisplayMode::Shaded),
        "Display: Shaded",
        "",
        "viewport display model",
    ),
    command(
        Display(crate::display::DisplayMode::Wireframe),
        "Display: Wireframe",
        "",
        "viewport display hidden edges",
    ),
    command(
        Display(crate::display::DisplayMode::Xray),
        "Display: X-ray",
        "",
        "viewport display transparent",
    ),
    command(
        Display(crate::display::DisplayMode::Clay),
        "Display: Clay",
        "",
        "viewport display matcap",
    ),
    command(CycleDisplay, "Cycle display mode", "⌥Z", "viewport display"),
    command(ResetView, "Reset view", "F", "fit camera"),
    command(AddBlock, "Add test block", "B", "cube"),
    command(Delete, "Delete selected bodies", "Backspace", "remove"),
    command(Duplicate, "Duplicate", "⌘D", "copy clone paste repeat"),
    command(SelectAll, "Select all", "⌘A", "every body pick everything"),
    command(Mold, "Make a mold", "", "cast casting resin silicone negative cavity two part"),
    command(BatteryHolder, "Battery holder", "", "cell aa aaa 18650 cr2032 coin esp32 robot power pack case"),
    command(Gear, "Spur gear", "", "involute teeth module cog pinion mesh gearbox"),
    command(CableClips, "Cable clips", "", "USB power cord desk cable tidy clips row"),
    command(Text, "Add text", "", "emboss engrave letters label words logo name font"),
    command(ExportRender, "Export render (PNG)…", "", "picture image png logo render screenshot studio"),
    command(CalmMode, "Calm mode: hide or show all panels", "\\", "calm hide panels toolbar status focus clean minimal zen"),
    command(DetailSimple, "Detail: Simple", "", "detail simple basic beginner fewer fields advanced hide"),
    command(DetailFull, "Detail: Full", "", "detail full expert all fields advanced show"),
    command(CustomiseToolbar, "Customise toolbar", "", "toolbar tools shelf pin buttons size position"),
    command(Settings, "Settings", "⌘,", "preferences options theme dark light colour opacity touch grid snap toolbar printer autosave engine folder"),
    command(KeyboardShortcuts, "Keyboard Shortcuts…", "", "keys keyboard bindings hotkeys shortcut customise rebind"),
    command(TestKit, "Printer test kit", "", "calibrate calibration tolerance clearance fit gap insert test print"),
    command(Request(File::Undo), "Undo", "Z", "history"),
    command(Request(File::Redo), "Redo", "Y", "history"),
    command(Request(File::Open), "Open scene…", "⌘O", "load file"),
    command(Request(File::Save), "Save scene", "⌘S", "file"),
    command(Request(File::SaveAs), "Save scene as…", "⇧⌘S", "file"),
    command(
        Request(File::SaveVersion),
        "Save version…",
        "⌥⌘S",
        "history snapshot checkpoint backup restore",
    ),
    command(Snapshot, "Save scene snapshot", "S", "file"),
    command(Obj, "Export OBJ", "O", "file mesh"),
    command(
        Request(File::OpenCura),
        "Open in Cura",
        "",
        "print slicer handoff",
    ),
    command(
        Request(File::SlicePrint),
        "Slice & Export…",
        "",
        "print cura gcode",
    ),
    command(Request(File::ExportStl), "Export STL…", "", "mesh print"),
    command(Request(File::Export3mf), "Export 3MF…", "", "mesh print 3mf slicer cura prusa bambu"),
    command(Request(File::ExportManifest), "Export body name manifest…", "", "csv parts labels manifest"),
    command(
        Request(File::ExportPartsReport),
        "Export Parts Report (CSV)…",
        "",
        "csv spreadsheet bom list weight mass pla volume maker space compare",
    ),
    command(
        Request(File::ExportUsdz),
        "Export USDZ for iPhone AR…",
        "",
        "augmented reality apple quick look 1:1",
    ),
    command(Request(File::ExportStep), "Export STEP…", "⇧E", "CAD solid"),
    command(Request(File::ImportStl), "Import STL…", "", "mesh print"),
    command(Request(File::ImportObj), "Import OBJ…", "", "mesh print"),
    command(Request(File::ImportStep), "Import STEP…", "⇧I", "CAD solid"),
    command(
        Request(File::MotionStudio),
        "Motion Studio",
        "⇧M",
        "hinge slider joint play animate clearance collision lid",
    ),
    command(
        Request(File::Enclosure),
        "Enclosure tools",
        "",
        "screw boss insert standoff lid lip vent slot usb cable hole box case",
    ),
    command(
        Request(File::FitCheck),
        "Fit Check",
        "",
        "clearance gap tolerance measured diameter print fit",
    ),
    command(
        Request(File::ImportDxf),
        "Import DXF as sketch…",
        "",
        "laser drawing 2d outline open",
    ),
    command(
        Request(File::ImportCsv),
        "Import XY CSV as sketch…",
        "",
        "spreadsheet measured hole centres jig coordinates points",
    ),
    command(
        Request(File::ImportSvg),
        "Import SVG as sketch…",
        "",
        "logo laser cut outline vector inkscape 2d open",
    ),
    command(
        Request(File::ImportKicad),
        "Import KiCad board…",
        "",
        "pcb circuit electronics kicad_pcb open",
    ),
    command(
        Request(File::ExportKicad),
        "Export KiCad board…",
        "",
        "pcb circuit electronics kicad_pcb save",
    ),
    command(
        Request(File::ExportFaceDxf),
        "Export face as DXF…",
        "",
        "laser cut drawing flat outline 2d sheet",
    ),
    command(Request(File::ExportSketchSvg), "Export sketch as SVG…", "", "laser cut vector outline 1:1 profile"),
    command(
        Request(File::ExportDrillTemplate),
        "Drill template (SVG)…",
        "",
        "export print drilling holes a4 full scale",
    ),
    command(
        Request(File::ExportHoleCoordinatesCsv),
        "Export hole coordinates as CSV…",
        "",
        "holes centres diameters hand drill",
    ),
    command(Request(File::ExportSketchOutlineSvg), "Export sketch outline as SVG…", "", "laser cut 2d outline millimetres fabrication"),
    command(
        Request(File::PrintWorkspace),
        "3D Print workspace",
        "",
        "slice prepare preview export printer cura bambu prusa",
    ),
    menu(M::ToggleLayers, "Show or hide Layers", "outliner sidebar bodies panel left"),
    menu(M::ToggleInspector, "Show or hide Inspector", "properties panel right sizes"),
    menu(M::ToggleTransparency, "Reduce transparency", "opaque panels accessibility see-through"),
    menu(M::ThemeDark, "Theme: Dark", "colours appearance"),
    menu(M::ThemeLight, "Theme: Light", "colours appearance bright"),
    menu(M::ThemeMidnight, "Theme: Midnight blue", "colours appearance navy"),
    menu(M::ThemeSakura, "Theme: Sakura", "colours appearance pink"),
    menu(M::ThemeMatcha, "Theme: Matcha", "colours appearance green"),
    menu(M::ThemeHighContrast, "Theme: High contrast", "colours appearance accessibility"),
    menu(M::ThemeCustom, "Edit theme…", "theme custom colours appearance edit file save share"),
    menu(M::EngineOcct, "Geometry engine: Open CASCADE", "kernel occt solids"),
    menu(M::EnginePlop, "Geometry engine: Plop (experimental)", "kernel plop own"),
    menu(M::ImportScan, "Import Scan…", "photogrammetry lidar usdz obj object capture iphone"),
    menu(M::ShowSchematic, "Electronics: Schematic", "circuit workspace parts wires"),
    menu(M::ShowBoard, "Electronics: Board editor", "pcb workspace copper routing"),
    menu(M::ShowDesign, "Back to 3D design", "electronics leave workspace model"),
    menu(M::Roadmap, "Roadmap", "plans upcoming features help"),
    menu(M::Orthographic, "Flat (orthographic) view", "camera no perspective"),
    menu(M::Perspective, "Perspective view", "camera depth"),
];

const fn menu(
    command: crate::menu_commands::MenuCommand,
    title: &'static str,
    keywords: &'static str,
) -> Command {
    Command {
        action: Action::Menu(command),
        title,
        keys: "",
        keywords,
    }
}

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

/// How every native menu item is reached from the command palette (⌘K).
/// Items that share an existing palette command point at it; the rest have their own entry.
#[cfg(test)]
fn palette_action_for(command: M) -> Option<Action> {
    Some(match command {
        M::Open => Request(File::Open),
        M::Save => Request(File::Save),
        M::SaveAs => Request(File::SaveAs),
        M::ImportStep => Request(File::ImportStep),
        M::ImportStl => Request(File::ImportStl),
        M::ExportStl => Request(File::ExportStl),
        M::ExportStep => Request(File::ExportStep),
        M::Export3mf => Request(File::Export3mf),
        M::ExportManifest => Request(File::ExportManifest),
        M::ExportUsdz => Request(File::ExportUsdz),
        M::ExportRender => ExportRender,
        M::Undo => Request(File::Undo),
        M::Redo => Request(File::Redo),
        M::ToggleGrid => Grid,
        M::ToggleSnap => Snap,
        M::ResetView => ResetView,
        M::OpenCura => Request(File::OpenCura),
        M::SlicePrint => Request(File::SlicePrint),
        M::MotionStudio => Request(File::MotionStudio),
        M::FitCheck => Request(File::FitCheck),
        M::Enclosure => Request(File::Enclosure),
        M::Animate => Request(File::Animate),
        M::Duplicate => Duplicate,
        M::SaveVersion => Request(File::SaveVersion),
        M::SelectAll => SelectAll,
        M::ShowPrint => Request(File::PrintWorkspace),
        M::CustomiseToolbar => CustomiseToolbar,
        M::ViewTop => ViewTop,
        M::ViewBottom => ViewBottom,
        M::ViewFront => ViewFront,
        M::ViewBack => ViewBack,
        M::ViewLeft => ViewLeft,
        M::ViewRight => ViewRight,
        M::ViewIso => ViewIso,
        M::CalmMode => CalmMode,
        M::DetailSimple => DetailSimple,
        M::DetailFull => DetailFull,
        M::Settings => Settings,
        M::KeyboardShortcuts => KeyboardShortcuts,
        M::ExportPartsReport => Request(File::ExportPartsReport),
        // Menu items with their own ⌘K entry (see `menu(...)` in COMMANDS).
        other => Menu(other),
    })
}

/// Menu items that deliberately have no ⌘K entry, with the reason.
#[cfg(test)]
const NOT_ON_PALETTE: &[(M, &str)] = &[
    (M::CommandPalette, "it is the command palette itself (Help > Search Commands, ⌘K)"),
    (M::Quit, "Quit stays on ⌘Q so it cannot be run by a stray Enter"),
];

/// The bundled UI font has no Shift glyph. Key matching keeps the compact token.
/// One command as the shortcut list sees it.
#[derive(Clone, Copy, Debug)]
pub struct Info {
    pub action: Action,
    pub title: &'static str,
    pub keys: &'static str,
    pub keywords: &'static str,
}

/// Every command in the palette, in palette order.
pub fn all() -> Vec<Info> {
    COMMANDS
        .iter()
        .map(|c| Info { action: c.action, title: c.title, keys: c.keys, keywords: c.keywords })
        .collect()
}

pub fn shortcut_label(keys: &str) -> String {
    keys.replace('⇧', "Shift+")
}

pub fn shortcut(key: &str, command: bool, shift: bool) -> Option<Action> {
    // Shift turns the number keys into symbols: read them as the digit.
    let digit = shift
        .then(|| "!@#$%^&*()".find(key).map(|i| ((i + 1) % 10).to_string()))
        .flatten();
    let key = digit.unwrap_or_else(|| key.to_ascii_uppercase());
    match (key.as_str(), command, shift) {
        ("Q", false, false) => return Some(Polygon),
        ("X", false, false) => return Some(Extrude),
        ("Z", true, false) => return Some(Request(File::Undo)),
        ("Z", true, true) => return Some(Request(File::Redo)),
        _ => {}
    }
    let modifier = match (command, shift, key.as_str()) {
        (true, true, _) => "⇧⌘",
        (true, false, _) => "⌘",
        (false, true, _) => "⇧",
        _ => "",
    };
    let keys = format!("{modifier}{key}");
    COMMANDS
        .iter()
        .find(|cmd| !cmd.keys.is_empty() && cmd.keys.eq_ignore_ascii_case(&keys))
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

/// "Layout: Printing" rows for the palette.
pub fn layout_commands<'a>(names: &[String], query: &str) -> Vec<(String, &'a str, Action)> {
    names
        .iter()
        .enumerate()
        .map(|(k, n)| (format!("Layout: {n}"), "", Action::SwitchLayout(k.min(255) as u8)))
        .filter(|(title, _, _)| {
            let searchable = format!("{} toolbar shelf layout preset", title.to_lowercase());
            query.split_whitespace().all(|w| searchable.contains(w))
        })
        .collect()
}

#[derive(Default)]
pub struct Palette {
    /// Names of the toolbar layouts, listed as `Layout: <name>`.
    pub layouts: Vec<String>,
    /// Names of the user's own colour themes, listed as `Theme: <name>`.
    pub themes: Vec<String>,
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
                    let mut results: Vec<(String, &str, Action)> = COMMANDS
                        .iter()
                        .filter(|command| matches(command, &query))
                        .map(|c| (c.title.to_string(), c.keys, c.action))
                        .collect();
                    results.extend(layout_commands(&self.layouts, &query));
                    results.extend(
                        crate::theme::custom::theme_commands(&self.themes, &query)
                            .into_iter()
                            .map(|(title, k)| (title, "", Action::UserTheme(k.min(255) as u8))),
                    );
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
                        run = Some(results[self.choice].2);
                    }
                    egui::ScrollArea::vertical()
                        .max_height((screen.height() - 150.).clamp(80., 280.))
                        .show(ui, |ui| {
                            for (index, command) in results.into_iter().enumerate() {
                                let row = ui.selectable_label(
                                    index == self.choice,
                                    format!(
                                        "{}    {}",
                                        command.0,
                                        shortcut_label(command.1)
                                    ),
                                );
                                if (up || down || search.changed()) && index == self.choice {
                                    row.scroll_to_me(None);
                                }
                                if row.clicked() {
                                    run = Some(command.2);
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
    fn every_menu_command_is_on_the_palette() {
        let mut missing = Vec::new();
        for &(name, tag) in M::TAGS {
            let command = M::from_tag(tag).unwrap();
            if NOT_ON_PALETTE.iter().any(|(skip, _)| *skip == command) {
                continue;
            }
            let action = palette_action_for(command).unwrap();
            if !COMMANDS.iter().any(|c| c.action == action) {
                missing.push(name);
            }
        }
        assert!(missing.is_empty(), "menu items with no ⌘K command: {missing:?}");
        for (command, reason) in NOT_ON_PALETTE {
            assert!(!reason.is_empty(), "{command:?}");
        }
        assert!(COMMANDS.iter().any(|c| c.action == Request(File::PrintWorkspace)));
    }

    #[test]
    fn search_and_shortcut_resolve_the_same_actions() {
        let find = |query| {
            COMMANDS
                .iter()
                .filter(|command| matches(command, query))
                .map(|command| command.action)
                .collect::<Vec<_>>()
        };
        assert_eq!(find("benchbrick plumbing"), [Request(File::BenchbrickPlumbing)]);
        assert_eq!(find("film processor"), [Request(File::BenchbrickPlumbing)]);
        assert_eq!(find("exploded view"), [Request(File::ExplodedView)]);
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
        assert_eq!(shortcut("e", false, false), Some(Extrude));
        assert_eq!(shortcut("x", false, false), Some(Extrude));
        assert_eq!(find("stl export"), [Request(File::ExportStl)]);
        assert_eq!(find("drill template"), [Request(File::ExportDrillTemplate)]);
        assert_eq!(shortcut("e", false, true), Some(Request(File::ExportStep)));
        assert_eq!(shortcut("z", true, true), Some(Request(File::Redo)));
        assert_eq!(shortcut("s", true, true), Some(Request(File::SaveAs)));
        assert_eq!(shortcut("backspace", false, false), Some(Delete));
    }
}
