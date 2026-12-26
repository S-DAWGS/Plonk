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

/// The one display name for a command: its palette title without the trailing
/// "…" that marks "opens a dialog". The toolbox reads names from here.
pub fn display_name(action: Action) -> &'static str {
    action.title().trim_end_matches('…')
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
    command(Select, "Select", "Esc", "pointer cancel escape tool"),
    command(Line, "Line", "I", "sketch"),
    command(Circle, "Circle", "C", "sketch radius"),
    command(Arc, "Arc", "A", "sketch curve"),
    command(Extrude, "Extrude", "E", "push sketch boss pocket"),
    command(Revolve, "Revolve", "V", "turn sketch axis lathe"),
    command(Loft, "Loft", "J", "profiles sections taper"),
    command(Sweep, "Sweep", "", "profile path"),
    command(Pipe, "Pipe", "", "tube path sweep plumbing round pipe elbow route"),
    command(DripLip, "Drip Lip", "", "rain shield edge water deflector"),
    command(Rectangle, "Block", "R", "box rectangle cube solid ground"),
    command(SketchRectangle, "Sketch Rectangle", "⇧R", "outline rectangle"),
    command(Polygon, "Sketch Polygon", "⇧P", "outline polygon"),
    command(
        Pattern,
        "Pattern",
        "N",
        "repeat array linear radial mirror",
    ),
    command(Pull, "Pull", "P", "resize press face"),
    command(Hole, "Hole", "H", "drill bore blind hole flat bottom"),
    command(Thread, "Thread", "", "screw bolt nut helix tap"),
    command(Fillet, "Fillet", "L", "round edge"),
    command(Chamfer, "Chamfer", "K", "bevel edge"),
    command(Shell, "Shell", "W", "hollow thickness"),
    command(Move, "Move", "M", "translate"),
    command(
        Center,
        "Centre on Origin",
        "⇧C",
        "align move centre translate center xy origin",
    ),
    command(Rotate, "Rotate", "T", "turn angle"),
    command(Combine, "Combine", "U", "boolean union subtract intersect"),
    command(Measure, "Measure", "D", "distance"),
    command(Spline, "Spline", "⇧S", "sketch curve smooth bezier"),
    command(
        DeleteFace,
        "Delete Face",
        "⇧V",
        "remove heal defeature fillet hole boss",
    ),
    command(
        OffsetFace,
        "Offset Face",
        "⇧O",
        "move face neighbours follow",
    ),
    command(OffsetSolid, "Offset Solid", "", "expand grow shrink all sides box cylinder"),
    command(
        OffsetOutline,
        "Offset Outline",
        "⇧L",
        "sketch expand grow shrink circle profile inset outset wall",
    ),
    command(Trim, "Trim", "⇧T", "sketch cut remove piece curve"),
    command(
        Corner,
        "Round Corner",
        "⇧A",
        "sketch fillet corner arc round sketch corner",
    ),
    command(Split, "Split", "⇧K", "cut knife slice body by plane split pin dowel retaining spring pin"),
    command(Draft, "Draft", "⇧D", "tilt angle mould slope face"),
    command(ViewTop, "Top View", "5", "camera plan"),
    command(ViewBottom, "Bottom View", "⇧5", "camera underside below flat"),
    command(ViewFront, "Front View", "6", "camera elevation"),
    command(ViewBack, "Back View", "⇧6", "camera rear elevation"),
    command(ViewLeft, "Left View", "⇧7", "camera side"),
    command(ViewRight, "Right View", "7", "camera side"),
    command(ViewIso, "Isometric View", "8", "camera 3d"),
    command(
        Perspective,
        "Perspective / Flat View",
        "9",
        "camera orthographic",
    ),
    command(ZoomSelection, "Zoom to Selection", ".", "frame focus fit"),
    command(
        Section,
        "Section",
        "⇧X",
        "cut away clip view cycles x y z off",
    ),
    command(Hide, "Hide Selected", "⇧H", "visibility"),
    command(ShowAll, "Show All Bodies", "⇧G", "unhide visibility"),
    command(Isolate, "Isolate Selected", "⇧F", "solo visibility"),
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
        "Simulate",
        "",
        "fea cfd stress tension air fluid flow heat thermal temperature simulation preview",
    ),
    command(
        Request(File::BenchbrickPlumbing),
        "Benchbrick Plumbing Preview",
        "",
        "film processor water pump rinse bottle tank",
    ),
    command(Grid, "Show Grid", "G", "ground toggle"),
    command(Snap, "Snap to Grid", "", "step toggle"),
    command(
        Display(crate::display::DisplayMode::ShadedEdges),
        "Display: Shaded with Edges",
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
        "Display: X-Ray",
        "",
        "viewport display transparent",
    ),
    command(
        Display(crate::display::DisplayMode::Clay),
        "Display: Clay",
        "",
        "viewport display matcap",
    ),
    command(CycleDisplay, "Cycle Display Mode", "⌥Z", "viewport display"),
    command(ResetView, "Reset View", "F", "fit camera"),
    command(AddBlock, "Add Test Block", "B", "cube"),
    command(Delete, "Delete Selected Bodies", "Backspace", "remove"),
    command(Duplicate, "Duplicate", "⌘D", "copy clone paste repeat"),
    command(SelectAll, "Select All", "⌘A", "every body pick everything"),
    command(Mold, "Mold", "", "cast casting resin silicone negative cavity two part make"),
    command(BatteryHolder, "Battery Holder", "", "cell aa aaa 18650 cr2032 coin esp32 robot power pack case"),
    command(Gear, "Spur Gear", "", "involute teeth module cog pinion mesh gearbox"),
    command(CableClips, "Cable Clips", "", "USB power cord desk cable tidy clips row"),
    command(Text, "Text", "", "emboss engrave letters label words logo name font add"),
    command(ExportRender, "Export Render (PNG)…", "", "picture image png logo render screenshot studio"),
    command(CalmMode, "Calm Mode", "\\", "calm hide panels toolbar status focus clean minimal zen hide show all panels"),
    command(DetailSimple, "Detail: Simple", "", "detail simple basic beginner fewer fields advanced hide"),
    command(DetailFull, "Detail: Full", "", "detail full expert all fields advanced show"),
    command(CustomiseToolbar, "Customise Toolbar…", "", "toolbar tools shelf pin buttons size position"),
    command(Settings, "Settings…", "⌘,", "preferences options theme dark light colour opacity touch grid snap toolbar printer autosave engine folder"),
    command(KeyboardShortcuts, "Keyboard Shortcuts…", "", "keys keyboard bindings hotkeys shortcut customise rebind"),
    command(TestKit, "Printer Test Kit", "", "calibrate calibration tolerance clearance fit gap insert test print texture test pieces surface finish fuzzy skin"),
    command(Request(File::Undo), "Undo", "Z", "history"),
    command(Request(File::Redo), "Redo", "Y", "history"),
    command(Request(File::Open), "Open…", "⌘O", "load file scene"),
    command(Request(File::ClearRecentFiles), "Clear Recent Files", "", "remove history recent opened files menu"),
    command(Request(File::NewFromTemplate), "New from Template…", "", "new starter template gallery blank example begin mounting plate open box create project"),
    command(Request(File::Save), "Save", "⌘S", "file scene"),
    command(Request(File::SaveAs), "Save As…", "⇧⌘S", "file scene"),
    command(
        Request(File::SaveVersion),
        "Save Version…",
        "⌥⌘S",
        "history snapshot checkpoint backup restore",
    ),
    command(Snapshot, "Save Scene Snapshot", "S", "file"),
    command(Obj, "Export OBJ", "O", "file mesh"),
    command(
        Request(File::OpenCura),
        "Open in Cura",
        "",
        "print slicer handoff external",
    ),
    command(
        Request(File::SlicePrint),
        "Slice & Export…",
        "",
        "print cura gcode",
    ),
    command(Request(File::ExportStl), "Export STL…", "", "mesh print"),
    command(Request(File::Export3mf), "Export 3MF…", "", "mesh print 3mf slicer cura prusa bambu"),
    command(Request(File::ExportManifest), "Export Body Name Manifest…", "", "csv parts labels manifest"),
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
        "Enclosure Tools",
        "",
        "screw boss insert standoff lid lip vent slot usb cable hole box case",
    ),
    command(
        Request(File::FitCheck),
        "Fit Check",
        "",
        "clearance gap tolerance measured diameter print fit test",
    ),
    command(
        Request(File::ImportDxf),
        "Import DXF as Sketch…",
        "",
        "laser drawing 2d outline open",
    ),
    command(
        Request(File::ImportCsv),
        "Import XY CSV as Sketch…",
        "",
        "spreadsheet measured hole centres jig coordinates points",
    ),
    command(
        Request(File::ImportSvg),
        "Import SVG as Sketch…",
        "",
        "logo laser cut outline vector inkscape 2d open",
    ),
    command(
        Request(File::ImportKicad),
        "Import KiCad Board…",
        "",
        "pcb circuit electronics kicad_pcb open",
    ),
    command(
        Request(File::ExportKicad),
        "Export KiCad Board…",
        "",
        "pcb circuit electronics kicad_pcb save",
    ),
    command(
        Request(File::ExportFaceDxf),
        "Export Face as DXF…",
        "",
        "laser cut drawing flat outline 2d sheet",
    ),
    command(Request(File::ExportSketchSvg), "Export Sketch as SVG…", "", "laser cut vector outline 1:1 profile"),
    command(
        Request(File::ExportDrillTemplate),
        "Export Drill Template (SVG)…",
        "",
        "export print drilling holes a4 full scale drill template",
    ),
    command(
        Request(File::ExportHoleCoordinatesCsv),
        "Export Hole Coordinates as CSV…",
        "",
        "holes centres diameters hand drill",
    ),
    command(Request(File::ExportSketchOutlineSvg), "Export Sketch Outline as SVG…", "", "laser cut 2d outline millimetres fabrication"),
    command(
        Request(File::PrintWorkspace),
        "3D Print",
        "",
        "slice prepare preview export printer cura bambu prusa workspace kobra s1 anycubic orca orcaslicer open in slicer",
    ),
    command(
        Request(File::SurfaceTexture),
        "Surface Texture…",
        "",
        "fuzzy skin knurl knurling grip pattern bumps ribs leather honeycomb print finish surface texture test pieces",
    ),
    menu(M::ToggleLayers, "Layers", "outliner sidebar bodies panel left show hide toggle"),
    menu(M::ResetPanels, "Reset Panel Layout", "panels dock float hide layers inspector sidebar left right restore default"),
    menu(M::ToggleInspector, "Inspector", "properties panel right sizes show hide toggle"),
    menu(M::ToggleTransparency, "Reduce Transparency", "opaque panels accessibility see-through"),
    menu(M::ThemeDark, "Theme: Dark", "colours appearance"),
    menu(M::ThemeLight, "Theme: Light", "colours appearance bright"),
    menu(M::ThemeMidnight, "Theme: Midnight Blue", "colours appearance navy"),
    menu(M::ThemeSakura, "Theme: Sakura", "colours appearance pink"),
    menu(M::ThemeMatcha, "Theme: Matcha", "colours appearance green"),
    menu(M::ThemeHighContrast, "Theme: High Contrast", "colours appearance accessibility"),
    menu(M::ThemeCustom, "Edit Theme…", "theme custom colours appearance edit file save share"),
    menu(M::EngineOcct, "Geometry Engine: Open CASCADE for CAD Solids", "kernel occt solids"),
    menu(M::EnginePlop, "Geometry Engine: Plop (Experimental)", "kernel plop own"),
    menu(M::ImportScan, "Import Scan…", "photogrammetry lidar usdz obj object capture iphone"),
    menu(M::ShowSchematic, "Electronics: Schematic", "circuit workspace parts wires"),
    menu(M::ShowBoard, "Electronics: Board Editor", "pcb workspace copper routing"),
    menu(M::ShowDesign, "Back to 3D Design", "electronics leave workspace model"),
    menu(M::Roadmap, "Roadmap", "plans upcoming features help"),
    menu(M::WhatsNew, "What's New", "new features changes release notes help tour latest"),
    menu(M::Orthographic, "Flat (Orthographic) View", "camera no perspective"),
    menu(M::Perspective, "Perspective View", "camera depth"),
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
        M::SurfaceTexture => Request(File::SurfaceTexture),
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
    fn runtime_file_commands_have_palette_entries() {
        use crate::recent_menu::FileCommand as F;
        let entries = [
            ("New from Template…", Request(File::NewFromTemplate)),
            ("Clear Recent Files", Request(File::ClearRecentFiles)),
            ("Export Face as DXF…", Request(File::ExportFaceDxf)),
            ("Export Sketch as SVG…", Request(File::ExportSketchSvg)),
            ("Export Drill Template (SVG)…", Request(File::ExportDrillTemplate)),
            ("Export Sketch Outline as SVG…", Request(File::ExportSketchOutlineSvg)),
            ("Import DXF as Sketch…", Request(File::ImportDxf)),
            ("Import XY CSV as Sketch…", Request(File::ImportCsv)),
            ("Import SVG as Sketch…", Request(File::ImportSvg)),
            ("Import KiCad Board…", Request(File::ImportKicad)),
            ("Export KiCad Board…", Request(File::ExportKicad)),
        ];
        for (title, action) in entries {
            assert!(COMMANDS.iter().any(|c| c.title == title && c.action == action), "{title}");
        }
        // Every FileCommand variant has a palette action; recent paths and autosave indices
        // are runtime data, so those entries resolve to the Open command.
        let runtime = [
            (F::ExportDxf, Request(File::ExportFaceDxf)),
            (F::ExportSketchSvg, Request(File::ExportSketchSvg)),
            (F::ExportDrillTemplate, Request(File::ExportDrillTemplate)),
            (F::ExportSketchOutlineSvg, Request(File::ExportSketchOutlineSvg)),
            (F::ImportDxf, Request(File::ImportDxf)),
            (F::ImportCsv, Request(File::ImportCsv)),
            (F::ImportSvg, Request(File::ImportSvg)),
            (F::ImportKicad, Request(File::ImportKicad)),
            (F::ExportKicad, Request(File::ExportKicad)),
            (F::Recent(0), Request(File::Open)),
            (F::ClearRecent, Request(File::ClearRecentFiles)),
            (F::Autosave(0), Request(File::Open)),
            (F::NewFromTemplate, Request(File::NewFromTemplate)),
        ];
        for (file_command, action) in runtime {
            assert!(COMMANDS.iter().any(|c| c.action == action), "{file_command:?}");
        }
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

    // ---- naming: one name for one thing, everywhere ----

    /// Menu items in `mac_menu.m` as (parent submenu title, item title, MenuCommand name).
    fn native_menu_items() -> Vec<(String, String, String)> {
        let source = include_str!("mac_menu.m");
        let first_title = |line: &str| -> Option<String> {
            let start = line.find("@\"")? + 2;
            let end = start + line[start..].find('"')?;
            Some(line[start..end].to_string())
        };
        let mut parents = std::collections::HashMap::new();
        let mut items = Vec::new();
        for line in source.lines().map(str::trim) {
            if let Some(rest) = line.strip_prefix("NSMenu *") {
                let var = rest.split_whitespace().next().unwrap_or("");
                if let Some(title) = first_title(line) {
                    parents.insert(var.to_string(), title);
                }
            }
            for call in ["command(", "= command("] {
                let Some(at) = line.find(call) else { continue };
                if line.starts_with("static") {
                    continue;
                }
                let args = &line[at + call.len()..];
                let var = args.split(',').next().unwrap_or("").trim();
                let (Some(title), Some(tag)) = (first_title(args), args.rsplit("PlonkMenu").next()) else { continue };
                let tag = tag.trim_end_matches(");").trim();
                if !args.contains("PlonkMenu") {
                    continue;
                }
                items.push((parents.get(var).cloned().unwrap_or_default(), title, tag.to_string()));
                break;
            }
        }
        items
    }

    /// The titles a palette entry may have for a native menu item: the same words, plus the
    /// submenu name where the submenu only makes sense with it ("Import" + "STEP…").
    fn accepted_palette_titles(parent: &str, title: &str) -> Vec<String> {
        vec![
            title.to_string(),
            format!("{parent} {title}"),
            format!("{parent}: {title}"),
            format!("{title} View"),
        ]
    }

    #[test]
    fn menu_palette_and_toolbox_agree_on_names() {
        let items = native_menu_items();
        assert!(items.len() > 40, "mac_menu.m parsing found only {} items", items.len());
        let mut bad = Vec::new();
        for (parent, title, tag) in &items {
            let Some(&(_, number)) = M::TAGS.iter().find(|(name, _)| name == tag) else {
                // Tags from the menu file that are named differently in Rust are
                // covered by the tag-table test in menu_commands.rs.
                continue;
            };
            let command = M::from_tag(number).unwrap();
            if NOT_ON_PALETTE.iter().any(|(skip, _)| *skip == command) {
                continue;
            }
            let palette = palette_action_for(command).unwrap().title();
            if !accepted_palette_titles(parent, title).iter().any(|t| t == palette) {
                bad.push(format!("menu {parent} > {title:?} vs palette {palette:?}"));
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
        assert_eq!(Request(File::NewFromTemplate).title(), "New from Template…");
    }

    #[test]
    fn file_menu_tables_use_palette_names() {
        use crate::menu_commands::{EXPORTS, IMPORTS};
        for (verb, table) in [("Import", IMPORTS), ("Export", EXPORTS)] {
            for &(label, request) in table {
                let palette = Request(request).title();
                assert!(
                    palette == label || palette == format!("{verb} {label}"),
                    "{verb} menu says {label:?}, palette says {palette:?}"
                );
            }
        }
    }

    #[test]
    fn toolbox_names_come_from_the_command_list() {
        let mut seen = std::collections::HashSet::new();
        for e in crate::toolbox::ENTRIES {
            assert!(COMMANDS.iter().any(|c| c.action == e.action), "{} is not in the palette", e.id);
            assert_eq!(e.name(), display_name(e.action));
            assert_eq!(e.name(), e.action.title().trim_end_matches('…'));
            assert!(seen.insert(e.name()), "two tools called {:?}", e.name());
        }
    }

    #[test]
    fn two_commands_never_share_a_title() {
        let mut seen = std::collections::HashMap::new();
        for c in COMMANDS {
            if let Some(other) = seen.insert(c.title, c.action) {
                panic!("{:?} and {:?} are both called {:?}", other, c.action, c.title);
            }
        }
    }

    #[test]
    fn titles_are_title_case() {
        const SMALL: &[&str] = &["a", "an", "and", "as", "at", "by", "for", "from", "in", "of", "on", "or", "the", "to", "with"];
        for c in COMMANDS {
            for (i, word) in c.title.split_whitespace().enumerate() {
                let word = word.trim_matches(|ch: char| !ch.is_alphanumeric());
                let Some(first) = word.chars().next() else { continue };
                if i > 0 && SMALL.contains(&word) {
                    continue;
                }
                assert!(!first.is_lowercase() || word == "iPhone", "{:?}: capitalise {word:?}", c.title);
            }
        }
    }

    #[test]
    fn old_names_still_find_the_tool() {
        let find = |q: &str| COMMANDS.iter().filter(|c| matches(c, q)).map(|c| c.action).collect::<Vec<_>>();
        assert!(find("rectangle").contains(&Rectangle));
        assert!(find("rectangle").contains(&SketchRectangle));
        assert!(find("pull face").contains(&Pull));
        assert!(find("round sketch corner").contains(&Corner));
        assert!(find("split body by plane").contains(&Split));
        assert!(find("simulation preview").contains(&Request(File::Simulation)));
        assert!(find("make a mold").contains(&Mold));
        assert!(find("center on xy origin").contains(&Center));
        assert!(find("open scene").contains(&Request(File::Open)));
        assert!(find("fit test").contains(&Request(File::FitCheck)));
    }

    /// True if `text` holds the American spelling as a whole word.
    fn has_american(text: &str) -> bool {
        const WORDS: &[&str] = &["center", "centers", "centered", "centering", "color", "colors", "colored", "coloring"];
        text.split(|ch: char| !ch.is_alphabetic())
            .any(|word| WORDS.contains(&word.to_lowercase().as_str()))
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs" || e == "m") {
                out.push(path);
            }
        }
    }

    #[test]
    fn user_facing_text_uses_british_spelling() {
        assert!(has_american("Center on origin") && has_american("Colors") && !has_american("Centre") && !has_american("Colour"));
        let mut bad = Vec::new();
        for c in COMMANDS {
            if has_american(c.title) {
                bad.push(format!("palette title {:?}", c.title));
            }
        }
        for e in crate::toolbox::ENTRIES {
            if has_american(e.tip) {
                bad.push(format!("toolbox tip {:?}", e.tip));
            }
        }
        // Every quoted string in the app's source that is shown to people.
        // Code identifiers (Color32, egui colours) are not in quotes, so they pass.
        // A search-keyword string that also has the British spelling is fine, as are
        // saved-file keys (exactly "center" / "color").
        let mut files = Vec::new();
        rust_files(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        for path in files {
            let source = std::fs::read_to_string(&path).unwrap();
            if path.file_name().is_some_and(|n| n == "commands.rs") {
                continue; // this file quotes the American spellings on purpose
            }
            for (number, line) in source.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") || code.starts_with("assert") {
                    continue;
                }
                for (i, literal) in line.split('"').enumerate() {
                    if i % 2 == 0 || !has_american(literal) {
                        continue;
                    }
                    let lower = literal.to_lowercase();
                    let key = matches!(lower.as_str(), "center" | "color" | "colors" | "centers");
                    let keywords = lower.contains("centre") || lower.contains("colour");
                    let setting = literal.contains('_') || literal.contains('=');
                    let shader = setting || literal.contains("@fragment") || literal.contains("input.color") || literal.contains("vec4");
                    if !key && !keywords && !shader {
                        bad.push(format!("{}:{}: {literal:?}", path.display(), number + 1));
                    }
                }
            }
        }
        let guide = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/USER_GUIDE.md")).unwrap();
        for (number, line) in guide.lines().enumerate() {
            if has_american(line) {
                bad.push(format!("USER_GUIDE.md:{}", number + 1));
            }
        }
        assert!(bad.is_empty(), "use Centre / Colour in text people read:\n{}", bad.join("\n"));
    }
}
