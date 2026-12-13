//! The tool shelf: your pinned tools, a smart row that changes with what you
//! picked, and an "All tools" menu that holds every tool, grouped, so nothing
//! is ever out of reach. What's pinned, the order, how many fit before the rest
//! move into the menu, the button size and where the shelf sits are yours to
//! set in Customise toolbar, and saved in the app's data folder as
//! `toolbar.txt`.
use crate::commands::Action;
use crate::modeling::Request as File;
use cad_model::{Body, BodyId, Curve, Document, ItemInfo, Profile};
use cad_occt::OcctKernel;

/// Dimensions for a compact row of snap-in cable guides, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CableClipSettings {
    pub cable_diameter: f64,
    pub count: u32,
    pub spacing: f64,
    pub depth: f64,
}

impl Default for CableClipSettings {
    fn default() -> Self {
        Self { cable_diameter: 5., count: 4, spacing: 12., depth: 10. }
    }
}

/// The snap opening is slightly smaller than the nominal cable diameter.
pub fn cable_clip_opening(diameter: f64) -> Result<f64, String> {
    if !diameter.is_finite() || !(2. ..=12.).contains(&diameter) {
        return Err("Cable diameter must be between 2 and 12 mm.".into());
    }
    Ok(diameter * 0.78)
}

fn cable_clip(s: CableClipSettings, index: u32) -> Result<Body, String> {
    let opening = cable_clip_opening(s.cable_diameter)?;
    let width = s.cable_diameter + 2.4;
    if !(1..=8).contains(&s.count) || !s.spacing.is_finite() || s.spacing < width + 1.
        || !s.depth.is_finite() || !(4. ..=30.).contains(&s.depth)
    {
        return Err("Use 1–8 clips, spacing at least the clip width plus 1 mm, and depth 4–30 mm.".into());
    }
    let wall = 1.2;
    let height = s.cable_diameter + 2.;
    let half = width / 2.;
    let lip = opening / 2.;
    let x = cable_clip_centre(s, index);
    let points = [
        [-half, 0.], [half, 0.], [half, height], [lip, height],
        [lip, height - wall], [half - wall, height - wall],
        [half - wall, wall], [-half + wall, wall],
        [-half + wall, height - wall], [-lip, height - wall],
        [-lip, height], [-half, height],
    ];
    let profile = Profile {
        curves: (0..points.len()).map(|i| {
            let a = points[i];
            let b = points[(i + 1) % points.len()];
            Curve::Line { a: [a[0] + x, 0., a[1]], b: [b[0] + x, 0., b[1]] }
        }).collect(),
        normal: [0., -1., 0.],
    };
    Body::extrude_profile(profile, s.depth).map_err(str::to_owned)
}

fn cable_clip_centre(s: CableClipSettings, index: u32) -> f64 {
    (index as f64 - (s.count - 1) as f64 / 2.) * s.spacing
}

/// Build a row of clips, added together as one undoable operation.
pub fn add_cable_clips(
    doc: &mut Document,
    kernel: &OcctKernel,
    s: CableClipSettings,
) -> Result<Vec<BodyId>, String> {
    cable_clip_opening(s.cable_diameter)?;
    if !(1..=8).contains(&s.count) || !s.spacing.is_finite() || s.spacing < s.cable_diameter + 3.4
        || !s.depth.is_finite() || !(4. ..=30.).contains(&s.depth)
    {
        return Err("Use 1–8 clips, spacing at least the clip width plus 1 mm, and depth 4–30 mm.".into());
    }
    let bodies: Vec<_> = (0..s.count).map(|i| cable_clip(s, i)).collect::<Result<_, _>>()?;
    for body in &bodies {
        if !kernel.evaluate(body).as_ref().as_ref().is_ok_and(|solid| solid.facts.valid) {
            return Err("A cable clip came out invalid. Try different dimensions.".into());
        }
    }
    let ids = doc.add_all(bodies);
    for &id in &ids {
        let mut info: ItemInfo = doc.body_info(id);
        info.name = format!("Cable clip Ø{}", s.cable_diameter);
        doc.set_body_info(id, info);
    }
    doc.name_last_step(format!("{} cable clips, {} mm spacing", s.count, s.spacing));
    Ok(ids)
}

#[derive(Default)]
pub struct CableClipPanel {
    pub unfold: bool,
    settings: Option<CableClipSettings>,
    message: Option<Result<String, String>>,
}

impl CableClipPanel {
    pub fn ui(&mut self, ui: &mut egui::Ui, doc: &mut Document, kernel: &OcctKernel) {
        egui::CollapsingHeader::new("Cable clips")
            .id_source("cable-clips-panel")
            .open(std::mem::take(&mut self.unfold).then_some(true))
            .show(ui, |ui| {
                let s = self.settings.get_or_insert_with(CableClipSettings::default);
                ui.add(egui::Slider::new(&mut s.cable_diameter, 2.0..=12.0).text("Cable Ø (mm)"));
                ui.add(egui::Slider::new(&mut s.count, 1..=8).text("Clips"));
                ui.add(egui::DragValue::new(&mut s.spacing).speed(0.2).prefix("Spacing ").suffix(" mm"));
                ui.add(egui::DragValue::new(&mut s.depth).speed(0.2).prefix("Depth ").suffix(" mm"));
                if let Ok(opening) = cable_clip_opening(s.cable_diameter) {
                    ui.weak(format!("Snap opening {opening:.1} mm · row width {:.1} mm", (s.count.saturating_sub(1)) as f64 * s.spacing + s.cable_diameter + 2.4));
                }
                if ui.button("Add cable clips").clicked() {
                    self.message = Some(add_cable_clips(doc, kernel, *s).map(|_| "Added cable clips".into()));
                }
                if let Some(message) = &self.message {
                    match message { Ok(text) => { ui.weak(text); }, Err(error) => { ui.colored_label(ui.visuals().error_fg_color, error); } }
                }
            });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Sketch,
    Solid,
    Edit,
    Arrange,
    Make,
    Check,
    Print,
}

impl Group {
    pub const ALL: [Group; 7] = [
        Group::Sketch,
        Group::Solid,
        Group::Edit,
        Group::Arrange,
        Group::Make,
        Group::Check,
        Group::Print,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::Sketch => "Sketch",
            Group::Solid => "Solid",
            Group::Edit => "Edit",
            Group::Arrange => "Move & copy",
            Group::Make => "Make",
            Group::Check => "Check",
            Group::Print => "Print & export",
        }
    }
}

/// One tool on the shelf.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    /// Saved in `toolbar.txt`; never change one.
    pub id: &'static str,
    pub name: &'static str,
    pub tip: &'static str,
    pub group: Group,
    pub action: Action,
}

const fn entry(
    id: &'static str,
    name: &'static str,
    group: Group,
    action: Action,
    tip: &'static str,
) -> Entry {
    Entry { id, name, tip, group, action }
}

use Group::*;

/// Every tool, in menu order.
pub const ENTRIES: &[Entry] = &[
    entry("select", "Select", Check, Action::Select, "Click to select, drag to orbit, scroll to zoom"),
    entry("line", "Line", Sketch, Action::Line, "Draw lines; click the first point to close"),
    entry("sketch-rect", "Rectangle", Sketch, Action::SketchRectangle, "Sketch a rectangle from two corners"),
    entry("polygon", "Polygon", Sketch, Action::Polygon, "Sketch a regular polygon from its centre"),
    entry("circle", "Circle", Sketch, Action::Circle, "Click a centre, then a point on the circle"),
    entry("arc", "Arc", Sketch, Action::Arc, "Centre, start, then end (counter-clockwise)"),
    entry("spline", "Spline", Sketch, Action::Spline, "A smooth curve through the points you click"),
    entry("trim", "Trim", Sketch, Action::Trim, "Cut away a piece of a curve between crossings"),
    entry("round-corner", "Round corner", Sketch, Action::Corner, "Round the corner where two lines meet"),
    entry("offset-outline", "Offset outline", Sketch, Action::OffsetOutline, "A copy of an outline, bigger or smaller"),
    entry("block", "Block", Solid, Action::Rectangle, "Draw a rectangle on the ground, then pull it up"),
    entry("extrude", "Extrude", Solid, Action::Extrude, "Turn a closed sketch into a solid, boss or pocket"),
    entry("revolve", "Revolve", Solid, Action::Revolve, "Spin a closed profile around an axis"),
    entry("loft", "Loft", Solid, Action::Loft, "Join two or more closed profiles into a solid"),
    entry("sweep", "Sweep", Solid, Action::Sweep, "Carry a closed section along a path"),
    entry("pipe", "Pipe", Solid, Action::Pipe, "A round tube along a path, with optional wall"),
    entry("drip-lip", "Drip lip", Solid, Action::DripLip, "Create a dimensioned drip edge profile"),
    entry("pull", "Pull", Edit, Action::Pull, "Drag any flat face out or in"),
    entry("hole", "Hole", Edit, Action::Hole, "Drill a hole, or a heat-set insert hole"),
    entry("fillet", "Fillet", Edit, Action::Fillet, "Round edges"),
    entry("chamfer", "Chamfer", Edit, Action::Chamfer, "Bevel edges with a flat cut"),
    entry("shell", "Shell", Edit, Action::Shell, "Hollow a body, leaving one face open"),
    entry("draft", "Draft", Edit, Action::Draft, "Tilt a side face so a part comes out of a mold"),
    entry("offset-face", "Offset face", Edit, Action::OffsetFace, "Move a face; its neighbours stretch to follow"),
    entry("offset-solid", "Offset Solid", Edit, Action::OffsetSolid, "Grow or shrink every face of a box or cylinder, pulled sides too"),
    entry("delete-face", "Delete face", Edit, Action::DeleteFace, "Remove a face and heal the solid"),
    entry("split", "Split", Edit, Action::Split, "Cut a body in two along a plane"),
    entry("combine", "Combine", Edit, Action::Combine, "Union, subtract or intersect two bodies"),
    entry("move", "Move", Arrange, Action::Move, "Slide a body along X, Y or Z"),
    entry("rotate", "Rotate", Arrange, Action::Rotate, "Turn a body about X, Y or Z"),
    entry("pattern", "Pattern", Arrange, Action::Pattern, "Mirror, or repeat in a row, grid or circle"),
    entry("duplicate", "Duplicate", Arrange, Action::Duplicate, "Copy the selection and move the copy"),
    entry("center", "Centre on origin", Arrange, Action::Center, "Put the body's middle on the XY origin"),
    entry("thread", "Thread", Make, Action::Thread, "Screw threads on a round face"),
    entry("text", "Text", Make, Action::Text, "Raise or cut letters into a side"),
    entry("mold", "Mold", Make, Action::Mold, "A mold around the part, with pour hole and pins"),
    entry("enclosure", "Enclosure", Make, Action::Request(File::Enclosure), "Screw posts, lid lips, vents and cable holes"),
    entry("measure", "Measure", Check, Action::Measure, "Distance between two points"),
    entry("section", "Section", Check, Action::Section, "Cut the view open to see inside"),
    entry("fit-check", "Fit Check", Check, Action::Request(File::FitCheck), "The gap between two parts, and if they'll fit"),
    entry("motion", "Motion Studio", Check, Action::Request(File::MotionStudio), "Move hinges and sliders, find collisions"),
    entry("simulate", "Simulate", Check, Action::Request(File::Simulation), "Stress, airflow and heat"),
    entry("slice", "Slice & Export", Print, Action::Request(File::SlicePrint), "Preview the print: layers, time, grams, cost"),
    entry("test-kit", "Printer test kit", Print, Action::TestKit, "Learn your printer's real gaps"),
    entry("export-3mf", "Export 3MF", Print, Action::Request(File::Export3mf), "For Cura, PrusaSlicer or Bambu Studio"),
    entry("export-stl", "Export STL", Print, Action::Request(File::ExportStl), "A mesh for any slicer"),
    entry("export-step", "Export STEP", Print, Action::Request(File::ExportStep), "Exact solids for other CAD apps"),
    entry("cura", "Open in Cura", Print, Action::Request(File::OpenCura), "Send the part to Cura"),
];

/// The drawn icon for each tool.
fn icon(id: &str) -> Option<crate::theme::Icon> {
    use crate::theme::Icon;
    Some(match id {
        "select" => Icon::Select,
        "line" => Icon::Line,
        "sketch-rect" => Icon::SketchRectangle,
        "polygon" => Icon::Polygon,
        "circle" => Icon::Circle,
        "arc" => Icon::Arc,
        "spline" => Icon::Spline,
        "trim" => Icon::Trim,
        "round-corner" => Icon::RoundCorner,
        "offset-outline" => Icon::OffsetOutline,
        "block" => Icon::Block,
        "extrude" => Icon::Extrude,
        "revolve" => Icon::Revolve,
        "loft" => Icon::Loft,
        "sweep" => Icon::Sweep,
        "pipe" => Icon::Pipe,
        "drip-lip" => Icon::DripLip,
        "pull" => Icon::Pull,
        "hole" => Icon::Hole,
        "fillet" => Icon::Fillet,
        "chamfer" => Icon::Chamfer,
        "shell" => Icon::Shell,
        "draft" => Icon::Draft,
        "offset-face" => Icon::OffsetFace,
        "offset-solid" => Icon::OffsetSolid,
        "delete-face" => Icon::DeleteFace,
        "split" => Icon::Split,
        "combine" => Icon::Combine,
        "move" => Icon::Move,
        "rotate" => Icon::Rotate,
        "pattern" => Icon::Pattern,
        "duplicate" => Icon::Duplicate,
        "center" => Icon::Centre,
        "thread" => Icon::Thread,
        "text" => Icon::Text,
        "mold" => Icon::Mold,
        "enclosure" => Icon::Enclosure,
        "measure" => Icon::Measure,
        "section" => Icon::Section,
        "fit-check" => Icon::FitCheck,
        "motion" => Icon::Motion,
        "simulate" => Icon::Simulate,
        "slice" => Icon::Slice,
        "test-kit" => Icon::TestKit,
        "export-3mf" => Icon::Export3mf,
        "export-stl" => Icon::ExportStl,
        "export-step" => Icon::ExportStep,
        "cura" => Icon::Cura,
        _ => return None,
    })
}

pub fn find(id: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.id == id)
}

#[cfg(test)]
pub fn for_action(action: Action) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.action == action)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Small,
    Medium,
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Top,
    Left,
    Bottom,
}

/// How each tool shows on the shelf.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Labels {
    /// Just the drawing; the name shows on hover.
    Icons,
    /// The drawing with the name under it.
    Both,
    /// Just the name.
    Names,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Pinned tools, in order.
    pub pinned: Vec<&'static str>,
    pub size: Size,
    pub place: Place,
    /// How many pinned tools show before the rest move into the menu.
    pub length: usize,
    /// Show tools that fit what's picked.
    pub smart: bool,
    pub labels: Labels,
    /// Show tool names and hints on hover.
    pub tooltips: bool,
}

pub const DEFAULT_PINNED: [&str; 9] =
    ["select", "block", "extrude", "pull", "hole", "fillet", "chamfer", "move", "measure"];

impl Default for Settings {
    fn default() -> Self {
        Self {
            pinned: DEFAULT_PINNED.to_vec(),
            size: Size::Medium,
            place: Place::Top,
            length: 9,
            smart: true,
            labels: Labels::Icons,
            tooltips: true,
        }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Self {
        let mut s = Settings::default();
        for line in text.lines() {
            let Some((key, value)) = line.trim().split_once(' ') else { continue };
            let value = value.trim();
            match key {
                "pinned" => {
                    s.pinned = value.split(',').filter_map(|id| find(id.trim()).map(|e| e.id)).collect();
                }
                "size" => {
                    s.size = match value {
                        "small" => Size::Small,
                        "large" => Size::Large,
                        _ => Size::Medium,
                    }
                }
                "place" => {
                    s.place = match value {
                        "left" => Place::Left,
                        "bottom" => Place::Bottom,
                        _ => Place::Top,
                    }
                }
                "length" => {
                    if let Ok(n) = value.parse::<usize>() {
                        s.length = n.clamp(1, ENTRIES.len());
                    }
                }
                "smart" => s.smart = value != "off",
                "tooltips" => match value {
                    "on" => s.tooltips = true,
                    "off" => s.tooltips = false,
                    _ => {}
                },
                "labels" => {
                    s.labels = match value {
                        "both" => Labels::Both,
                        "names" => Labels::Names,
                        _ => Labels::Icons,
                    }
                }
                _ => {}
            }
        }
        s
    }

    pub fn format(&self) -> String {
        format!(
            "pinned {}\nsize {}\nplace {}\nlength {}\nsmart {}\nlabels {}\ntooltips {}\n",
            self.pinned.join(","),
            match self.size {
                Size::Small => "small",
                Size::Medium => "medium",
                Size::Large => "large",
            },
            match self.place {
                Place::Top => "top",
                Place::Left => "left",
                Place::Bottom => "bottom",
            },
            self.length,
            if self.smart { "on" } else { "off" },
            match self.labels {
                Labels::Icons => "icons",
                Labels::Both => "both",
                Labels::Names => "names",
            },
            if self.tooltips { "on" } else { "off" }
        )
    }

    fn file() -> std::path::PathBuf {
        crate::recovery::application_data().join("toolbar.txt")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::file()).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, self.format());
    }

    fn button_height(&self) -> f32 {
        match self.size {
            Size::Small => 24.,
            Size::Medium => 30.,
            Size::Large => 40.,
        }
    }

    /// How much bigger than 16 points the icons are drawn.
    fn icon_scale(&self) -> f32 {
        match self.size {
            Size::Small => 0.85,
            Size::Medium => 1.,
            Size::Large => 1.4,
        }
    }

    /// A tool button's size: icon-only buttons are square, and names sit
    /// under the icon. Names-only buttons size to their text.
    fn icon_button(&self) -> egui::Vec2 {
        let icon = 16. * self.icon_scale();
        match self.labels {
            Labels::Both => egui::vec2((icon + 30.).max(52.), icon + 22.),
            _ => egui::vec2(icon + 12., icon + 12.),
        }
    }

    /// Room one button takes along the shelf, to work out how many fit.
    fn slot(&self, vertical: bool) -> f32 {
        let gap = 4.;
        match (self.labels, vertical) {
            (Labels::Names, true) => self.button_height() + 6.,
            (Labels::Names, false) => self.button_height() * 2.6,
            (_, true) => self.icon_button().y + gap,
            (_, false) => self.icon_button().x + gap,
        }
    }
}

/// What's picked right now, for the smart row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    pub body: bool,
    pub face: bool,
    pub edge: bool,
    pub curve: bool,
    pub round_face: bool,
}

/// Tools that fit what's picked, most useful first.
pub fn suggestions(picked: Picked) -> Vec<&'static str> {
    if picked.curve {
        vec!["extrude", "revolve", "offset-outline", "trim", "round-corner"]
    } else if picked.edge {
        vec!["fillet", "chamfer"]
    } else if picked.face {
        let mut out = vec!["pull", "hole", "text", "offset-face", "draft"];
        if picked.round_face {
            out.insert(1, "thread");
        }
        out
    } else if picked.body {
        vec!["move", "rotate", "pattern", "duplicate", "shell", "combine"]
    } else {
        vec!["block", "line", "circle", "sketch-rect"]
    }
}

/// The shelf and its Customise window.
pub struct Shelf {
    pub settings: Settings,
    pub customising: bool,
}

impl Default for Shelf {
    fn default() -> Self {
        Self { settings: Settings::load(), customising: false }
    }
}

impl Shelf {
    /// Draw the shelf in `viewport`. `active` is the tool running now.
    /// Returns the tool clicked.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        viewport: egui::Rect,
        active: Option<Action>,
        picked: Picked,
    ) -> Option<Action> {
        let s = &self.settings;
        let mut chosen = None;
        let vertical = s.place == Place::Left;
        let height = s.button_height();
        // Room along the shelf, and roughly how many buttons fit in it.
        let room = if vertical { viewport.height() - 120. } else { viewport.width() - 40. };
        let fits = ((room / s.slot(vertical)).floor() as usize).saturating_sub(3).max(2);
        let shown = s.length.min(fits);
        let pinned: Vec<&Entry> = s.pinned.iter().filter_map(|id| find(id)).collect();
        let (on_shelf, overflow) = pinned.split_at(shown.min(pinned.len()));
        let smart: Vec<&Entry> = if s.smart {
            suggestions(picked)
                .into_iter()
                .filter(|id| !on_shelf.iter().any(|e| e.id == *id))
                .filter_map(find)
                .take(4)
                .collect()
        } else {
            Vec::new()
        };
        let (anchor, at) = match s.place {
            Place::Top => (egui::Align2::CENTER_TOP, egui::pos2(viewport.center().x, viewport.top() + 12.)),
            Place::Bottom => (egui::Align2::CENTER_BOTTOM, egui::pos2(viewport.center().x, viewport.bottom() - 64.)),
            Place::Left => (egui::Align2::LEFT_TOP, egui::pos2(viewport.left() + 12., viewport.top() + 60.)),
        };
        let text = match s.size {
            Size::Small => 12.,
            Size::Medium => 13.5,
            Size::Large => 16.,
        };
        let (labels, scale, size) = (s.labels, s.icon_scale(), s.icon_button());
        let mut customise = false;
        egui::Area::new(egui::Id::new("tool-shelf"))
            .order(egui::Order::Middle)
            .pivot(anchor)
            .fixed_pos(at)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(5.).rounding(12.).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4., 4.);
                    let button = |ui: &mut egui::Ui, e: &Entry, highlight: bool| -> bool {
                        let tip = || {
                            let keys = e.action.keys();
                            if keys.is_empty() {
                                format!("{}\n{}", e.name, e.tip)
                            } else {
                                format!("{} · {}\n{}", e.name, crate::commands::shortcut_label(keys), e.tip)
                            }
                        };
                        let selected = active == Some(e.action);
                        if let (Some(icon), false) = (icon(e.id), labels == Labels::Names) {
                            let response = icon_button(ui, icon, e.name, selected, highlight, labels, scale, size);
                            return tool_hover(response, s.tooltips, tip).clicked();
                        }
                        let label = egui::RichText::new(e.name).size(text).color(if selected {
                            ui.visuals().selection.stroke.color
                        } else {
                            shelf_foreground(ui.visuals())
                        });
                        let button = egui::Button::new(label)
                            .selected(selected)
                            .min_size(egui::vec2(0., height));
                        let button = if selected {
                            button.rounding(ui.visuals().widgets.inactive.rounding)
                        } else if highlight {
                            button.stroke(egui::Stroke::new(1., ui.visuals().selection.bg_fill.gamma_multiply(0.42)))
                        } else {
                            button
                        };
                        tool_hover(ui.add(button), s.tooltips, tip).clicked()
                    };
                    let separator = |ui: &mut egui::Ui| {
                        if vertical {
                            // A horizontal divider otherwise takes the remaining canvas width.
                            let width = ui.min_rect().width();
                            ui.scope(|ui| {
                                ui.set_max_width(width);
                                ui.separator();
                            });
                        } else {
                            ui.separator();
                        }
                    };
                    let mut body = |ui: &mut egui::Ui| {
                        for e in on_shelf {
                            if button(ui, e, false) {
                                chosen = Some(e.action);
                            }
                        }
                        if !smart.is_empty() {
                            separator(ui);
                            for e in &smart {
                                if button(ui, e, true) {
                                    chosen = Some(e.action);
                                }
                            }
                        }
                        separator(ui);
                        all_tools_button(ui, labels, text, scale, size, s.tooltips, |ui| {
                            ui.set_min_width(200.);
                            if !overflow.is_empty() {
                                ui.label(egui::RichText::new("Pinned").small().weak());
                                for e in overflow {
                                    if menu_item(ui, e, active, s.tooltips) {
                                        chosen = Some(e.action);
                                        ui.close_menu();
                                    }
                                }
                                ui.separator();
                            }
                            for group in Group::ALL {
                                ui.menu_button(group.label(), |ui| {
                                    ui.set_min_width(190.);
                                    for e in ENTRIES.iter().filter(|e| e.group == group) {
                                        if menu_item(ui, e, active, s.tooltips) {
                                            chosen = Some(e.action);
                                            ui.close_menu();
                                        }
                                    }
                                });
                            }
                            ui.separator();
                            if ui.button("Customise toolbar…").clicked() {
                                customise = true;
                                ui.close_menu();
                            }
                        });
                    };
                    if vertical {
                        ui.vertical(|ui| body(ui));
                    } else {
                        ui.horizontal(|ui| body(ui));
                    }
                });
            });
        if customise {
            self.customising = true;
        }
        self.customise_window(ctx);
        chosen
    }

    fn customise_window(&mut self, ctx: &egui::Context) {
        if !self.customising {
            return;
        }
        let mut open = true;
        let before = self.settings.clone();
        egui::Window::new("Customise toolbar")
            .open(&mut open)
            .default_width(380.)
            .collapsible(false)
            .show(ctx, |ui| {
                let s = &mut self.settings;
                ui.horizontal(|ui| {
                    ui.label("Where");
                    ui.selectable_value(&mut s.place, Place::Top, "Top");
                    ui.selectable_value(&mut s.place, Place::Left, "Left");
                    ui.selectable_value(&mut s.place, Place::Bottom, "Bottom");
                });
                ui.horizontal(|ui| {
                    ui.label("Button size");
                    ui.selectable_value(&mut s.size, Size::Small, "Small");
                    ui.selectable_value(&mut s.size, Size::Medium, "Medium");
                    ui.selectable_value(&mut s.size, Size::Large, "Large");
                });
                ui.horizontal(|ui| {
                    ui.label("Length");
                    ui.add(egui::Slider::new(&mut s.length, 1..=20).suffix(" tools"))
                        .on_hover_text("How many pinned tools show; the rest go into All tools");
                });
                ui.horizontal(|ui| {
                    ui.label("Show tools as");
                    ui.selectable_value(&mut s.labels, Labels::Icons, "Icons");
                    ui.selectable_value(&mut s.labels, Labels::Both, "Icons and names");
                    ui.selectable_value(&mut s.labels, Labels::Names, "Names");
                });
                ui.checkbox(&mut s.smart, "Smart tools: show what fits what I picked");
                ui.checkbox(&mut s.tooltips, "Show tooltips");
                ui.separator();
                ui.strong("On the toolbar (in order)");
                let mut swap = None;
                let mut drop = None;
                let count = s.pinned.len();
                for (k, id) in s.pinned.iter().enumerate() {
                    let Some(e) = find(id) else { continue };
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(k > 0, |ui| {
                            if ui.small_button("▲").on_hover_text("Move left / up").clicked() {
                                swap = Some((k, k - 1));
                            }
                        });
                        ui.add_enabled_ui(k + 1 < count, |ui| {
                            if ui.small_button("▼").on_hover_text("Move right / down").clicked() {
                                swap = Some((k, k + 1));
                            }
                        });
                        ui.label(e.name);
                        if k >= s.length {
                            ui.weak("(in All tools)");
                        }
                        if ui.small_button("Remove").clicked() {
                            drop = Some(k);
                        }
                    });
                }
                if let Some((a, b)) = swap {
                    s.pinned.swap(a, b);
                }
                if let Some(k) = drop {
                    s.pinned.remove(k);
                }
                ui.separator();
                ui.strong("Add a tool");
                egui::ScrollArea::vertical().max_height(220.).show(ui, |ui| {
                    for group in Group::ALL {
                        let free: Vec<&Entry> = ENTRIES
                            .iter()
                            .filter(|e| e.group == group && !s.pinned.contains(&e.id))
                            .collect();
                        if free.is_empty() {
                            continue;
                        }
                        ui.label(egui::RichText::new(group.label()).small().weak());
                        ui.horizontal_wrapped(|ui| {
                            for e in free {
                                if ui.small_button(format!("+ {}", e.name)).on_hover_text(e.tip).clicked() {
                                    s.pinned.push(e.id);
                                }
                            }
                        });
                    }
                });
                ui.separator();
                if ui.button("Reset to default").clicked() {
                    *s = Settings::default();
                }
            });
        if self.settings != before {
            self.settings.save();
        }
        self.customising = open;
    }
}

/// Keep idle glyphs neutral: white in dark themes, readable ink in light themes.
fn shelf_foreground(visuals: &egui::Visuals) -> egui::Color32 {
    if visuals.dark_mode { egui::Color32::WHITE } else { visuals.text_color() }
}

fn tool_hover<T: Into<egui::WidgetText>>(
    response: egui::Response,
    show: bool,
    text: impl FnOnce() -> T,
) -> egui::Response {
    if show { response.on_hover_text(text()) } else { response }
}

fn all_tools_button<R>(
    ui: &mut egui::Ui,
    labels: Labels,
    text: f32,
    scale: f32,
    size: egui::Vec2,
    tooltips: bool,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    if labels == Labels::Names {
        let menu = ui.menu_button(egui::RichText::new("All tools ▾").size(text), contents);
        return egui::InnerResponse::new(menu.inner, tool_hover(menu.response, tooltips, || "Every tool, by group"));
    }
    // Use the same menu state and dismissal behavior as the name-only
    // control. This variant paints a grid instead of the button title.
    let (interact_size, button_padding) = (ui.spacing().interact_size, ui.spacing().button_padding);
    ui.spacing_mut().interact_size = size;
    // This egui version uses interact_size only for a button's height.
    // Horizontal padding gives this blank native menu button the full tile width.
    ui.spacing_mut().button_padding = egui::vec2(size.x / 2., 0.);
    let menu = ui.menu_button("", contents);
    ui.spacing_mut().interact_size = interact_size;
    ui.spacing_mut().button_padding = button_padding;
    let response = menu.response;
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, "All tools"));
    let rect = response.rect;
    let top = if labels == Labels::Both { rect.top() + 5. } else { rect.center().y - 8. * scale };
    let origin = egui::pos2(rect.center().x - 8. * scale, top);
    let colour = shelf_foreground(ui.visuals());
    for y in [2., 9.] {
        for x in [2., 9.] {
            let corner = origin + egui::vec2(x, y) * scale;
            let cell = egui::Rect::from_min_size(corner, egui::Vec2::splat(5. * scale));
            ui.painter().rect_filled(cell, scale, colour);
        }
    }
    if labels == Labels::Both {
        ui.painter().text(
            egui::pos2(rect.center().x, rect.bottom() - 4.),
            egui::Align2::CENTER_BOTTOM,
            "All tools",
            egui::FontId::proportional(11.),
            colour,
        );
    }
    egui::InnerResponse::new(menu.inner, tool_hover(response, tooltips, || "All tools · Every tool, by group"))
}

/// A shelf button that shows a tool's icon, with its name under it for
/// `Labels::Both`. Smart-row suggestions get a quieter version of the accent outline.
#[allow(clippy::too_many_arguments)]
fn icon_button(
    ui: &mut egui::Ui,
    icon: crate::theme::Icon,
    name: &str,
    selected: bool,
    highlight: bool,
    labels: Labels,
    scale: f32,
    size: egui::Vec2,
) -> egui::Response {
    let mut button = egui::Button::new("").min_size(size).selected(selected);
    if selected {
        // egui's selected state defaults to square corners, unlike the idle tile.
        button = button.rounding(ui.visuals().widgets.inactive.rounding);
    } else if highlight {
        let accent = ui.visuals().selection.bg_fill.gamma_multiply(0.42);
        button = button.stroke(egui::Stroke::new(1., accent));
    }
    let response = ui.add(button);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, selected, name));
    let (colour, accent) = crate::theme::Icon::colours(ui, selected);
    let colour = if selected || !ui.is_enabled() { colour } else { shelf_foreground(ui.visuals()) };
    let accent = accent.then(|| icon.accent(crate::theme::colours::active().light())).flatten();
    let rect = response.rect;
    let side = 16. * scale;
    let top = if labels == Labels::Both { rect.top() + 5. } else { rect.center().y - side / 2. };
    icon.paint(ui.painter(), egui::pos2(rect.center().x - side / 2., top), scale, colour, accent);
    if labels == Labels::Both {
        ui.painter().text(
            egui::pos2(rect.center().x, rect.bottom() - 4.),
            egui::Align2::CENTER_BOTTOM,
            name,
            egui::FontId::proportional(11.),
            colour,
        );
    }
    response
}

fn menu_item(ui: &mut egui::Ui, e: &Entry, active: Option<Action>, tooltips: bool) -> bool {
    let selected = active == Some(e.action);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(16., 16.), egui::Sense::hover());
        if let Some(icon) = icon(e.id) {
            let (colour, accent) = crate::theme::Icon::colours(ui, false);
            let accent = accent.then(|| icon.accent(crate::theme::colours::active().light())).flatten();
            icon.paint(ui.painter(), rect.min, 1., colour, accent);
        }
        let response = ui.add(
            egui::Button::new(e.name)
                .selected(selected)
                .shortcut_text(crate::commands::shortcut_label(e.action.keys())),
        );
        tool_hover(response, tooltips, || e.tip).clicked()
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cable_clip_row_checks_opening_spacing_and_undoes_as_one_step() {
        assert!((cable_clip_opening(5.).unwrap() - 3.9).abs() < 1e-9);
        assert!(cable_clip_opening(1.99).is_err());
        assert!(cable_clip_opening(f64::NAN).is_err());

        let mut doc = Document::default();
        let kernel = OcctKernel::default();
        let settings = CableClipSettings { count: 4, spacing: 12., ..Default::default() };
        let ids = add_cable_clips(&mut doc, &kernel, settings).unwrap();
        assert_eq!(ids.len(), 4);
        assert_eq!(doc.history_depth(), 1);
        let centres: Vec<_> = (0..settings.count).map(|i| cable_clip_centre(settings, i)).collect();
        assert!((centres[0] + centres[3]).abs() < 1e-9);
        assert!(centres.windows(2).all(|pair| (pair[1] - pair[0] - settings.spacing).abs() < 1e-9));
        let xs: Vec<_> = doc.bodies().iter().map(|body| body.size()[0]).collect();
        assert!(xs.iter().all(|width| (*width - 7.4).abs() < 1e-6));
        assert!(add_cable_clips(&mut Document::default(), &kernel, CableClipSettings { spacing: 8., ..settings }).is_err());
        assert!(add_cable_clips(&mut Document::default(), &kernel, CableClipSettings { count: 0, ..settings }).is_err());
        assert!(add_cable_clips(&mut Document::default(), &kernel, CableClipSettings { depth: f64::INFINITY, ..settings }).is_err());
        assert!(doc.undo());
        assert!(doc.bodies().is_empty());
        assert!(!doc.undo());
    }

    #[test]
    fn every_tool_is_reachable_and_ids_are_unique() {
        let mut ids: Vec<&str> = ENTRIES.iter().map(|e| e.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ENTRIES.len());
        // Every modelling tool in the command list has a place on the shelf.
        for action in [
            Action::Line, Action::Circle, Action::Arc, Action::Extrude, Action::Revolve,
            Action::Loft, Action::Sweep, Action::Pipe, Action::DripLip, Action::Rectangle, Action::SketchRectangle,
            Action::Polygon, Action::Pattern, Action::Pull, Action::Hole, Action::Thread,
            Action::Fillet, Action::Chamfer, Action::Shell, Action::Move, Action::Rotate,
            Action::Combine, Action::Measure, Action::Spline, Action::DeleteFace,
            Action::OffsetFace, Action::OffsetSolid, Action::OffsetOutline, Action::Trim, Action::Corner,
            Action::Split, Action::Draft, Action::Text, Action::Mold,
        ] {
            assert!(for_action(action).is_some(), "{action:?} isn't on the shelf");
        }
        for id in DEFAULT_PINNED {
            assert!(find(id).is_some(), "{id}");
        }
    }

    #[test]
    fn settings_round_trip_and_skip_unknown_tools() {
        let s = Settings {
            pinned: vec!["hole", "text", "select"],
            size: Size::Large,
            place: Place::Left,
            length: 5,
            smart: false,
            labels: Labels::Names,
            tooltips: false,
        };
        assert_eq!(Settings::parse(&s.format()), s);
        let odd = Settings::parse("pinned hole,laser-cannon,move\nlength 999\nsize huge\n");
        assert_eq!(odd.pinned, vec!["hole", "move"]);
        assert_eq!(odd.length, ENTRIES.len());
        assert_eq!(odd.size, Size::Medium);
    }

    #[test]
    fn left_shelf_stays_compact_on_a_wide_canvas() {
        let ctx = egui::Context::default();
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400., 800.));
        let mut shelf = Shelf {
            settings: Settings { place: Place::Left, ..Settings::default() },
            customising: false,
        };
        for frame in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(viewport),
                time: Some(f64::from(frame) / 60.),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                shelf.show(ctx, viewport, Some(Action::Hole), Picked::default());
            });
        }
        let rect = ctx.memory(|memory| memory.area_rect(egui::Id::new("tool-shelf"))).unwrap();
        assert!(rect.width() < rect.height(), "left shelf spans the canvas: {rect:?}");
    }

    #[test]
    fn all_tools_fits_an_icon_shelf_but_names_remain_available() {
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 800.));
        for labels in [Labels::Icons, Labels::Both, Labels::Names] {
            let ctx = egui::Context::default();
            let settings = Settings { place: Place::Left, labels, ..Settings::default() };
            let tile_width = settings.icon_button().x;
            let mut shelf = Shelf { settings, customising: false };
            for frame in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(viewport),
                    time: Some(f64::from(frame) / 60.),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    shelf.show(ctx, viewport, Some(Action::Hole), Picked::default());
                });
            }
            let rect = ctx.memory(|memory| memory.area_rect(egui::Id::new("tool-shelf"))).unwrap();
            if labels == Labels::Names {
                assert!(rect.width() > tile_width + 14., "names mode collapsed: {rect:?}");
            } else {
                assert!(rect.width() <= tile_width + 14., "{labels:?} shelf stretched: {rect:?}");
            }
        }
    }

    #[test]
    fn icon_opens_all_tools_menu_with_a_primary_click() {
        let ctx = egui::Context::default();
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500., 400.));
        let mut button = egui::Rect::NOTHING;
        let mut clicked = false;
        let mut opened = false;
        for frame in 0..6 {
            let position = button.center();
            let mut events = Vec::new();
            if frame == 2 {
                events.push(egui::Event::PointerMoved(position));
            }
            if frame == 3 || frame == 4 {
                events.push(egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: frame == 3,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let input = egui::RawInput {
                screen_rect: Some(viewport),
                time: Some(f64::from(frame) / 60.),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let menu = all_tools_button(ui, Labels::Icons, 13.5, 1., egui::Vec2::splat(28.), true, |ui| {
                        opened = true;
                        ui.label("Customise toolbar…");
                    });
                    button = menu.response.rect;
                    clicked |= menu.response.clicked();
                });
            });
        }
        assert!((button.width() - 28.).abs() < 0.01, "grid hit area does not match its tool tile: {button:?}");
        assert!(clicked, "the icon did not receive the primary click: {button:?}");
        assert!(opened, "the icon did not open the tool menu");
    }

    #[test]
    fn tooltips_preference_round_trips_and_defaults_to_on() {
        assert!(Settings::parse("place left").format().lines().any(|line| line == "tooltips on"));
        let off = Settings::parse("tooltips off");
        assert!(off.format().lines().any(|line| line == "tooltips off"));
        assert_eq!(Settings::parse(&off.format()), off);
    }

    #[test]
    fn hovering_a_toolbar_icon_shows_its_name_only_when_tooltips_are_on() {
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600., 500.));
        for enabled in [true, false] {
            let ctx = egui::Context::default();
            let state = if enabled { "on" } else { "off" };
            let mut shelf = Shelf {
                settings: Settings::parse(&format!("place left\npinned extrude\nsmart off\ntooltips {state}")),
                customising: false,
            };
            let mut visible = false;
            for (frame, time) in [0., 0.1, 0.2, 0.6, 1.0, 1.4].into_iter().enumerate() {
                let events = if frame == 2 {
                    let rect = ctx.memory(|m| m.area_rect(egui::Id::new("tool-shelf"))).unwrap();
                    let centre = rect.min + egui::vec2(5., 5.) + shelf.settings.icon_button() / 2.;
                    vec![egui::Event::PointerMoved(centre)]
                } else {
                    Vec::new()
                };
                let input = egui::RawInput { screen_rect: Some(viewport), time: Some(time), events, ..Default::default() };
                let out = ctx.run(input, |ctx| { shelf.show(ctx, viewport, None, Picked::default()); });
                visible |= out.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().starts_with("Extrude"))
                });
            }
            assert_eq!(visible, enabled, "hovered Extrude tooltip with tooltips {state}");
        }
    }

    fn painted_icon_tile(
        mut visuals: egui::Visuals,
        selected: bool,
        highlight: bool,
        labels: Labels,
    ) -> egui::epaint::RectShape {
        visuals.widgets.inactive.rounding = egui::Rounding::same(7.);
        visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
        let idle_dark = visuals.dark_mode && !selected;
        let ctx = egui::Context::default();
        ctx.set_visuals(visuals);
        let mut tile = egui::Rect::NOTHING;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360., 200.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    tile = icon_button(
                        ui, crate::theme::Icon::Select, "Select", selected, highlight, labels, 1.,
                        egui::vec2(36., 42.),
                    ).rect;
                });
            },
        );
        if idle_dark {
            assert!(output.shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Path(path) if path.stroke.color == egui::Color32::WHITE)
            }), "the idle icon did not paint a white glyph");
        }
        output.shapes.into_iter().find_map(|clipped| {
            let egui::Shape::Rect(shape) = clipped.shape else { return None };
            (shape.rect.center().distance(tile.center()) < 0.01
                && (shape.rect.width() - tile.width()).abs() < 4.
                && (shape.rect.height() - tile.height()).abs() < 4.)
                .then_some(shape)
        }).expect("the tile's background rectangle was not painted")
    }

    #[test]
    fn selected_icon_tiles_paint_the_same_rounded_corners_as_idle_tiles() {
        for visuals in [egui::Visuals::light(), egui::Visuals::dark()] {
            let accent = visuals.selection.bg_fill;
            for labels in [Labels::Icons, Labels::Both] {
                let idle = painted_icon_tile(visuals.clone(), false, false, labels);
                let active = painted_icon_tile(visuals.clone(), true, false, labels);
                assert_ne!(active.rounding, egui::Rounding::ZERO, "active {labels:?} tile painted square corners");
                assert_eq!(active.rounding, idle.rounding, "active and idle tile radii should match");
                assert_eq!(active.fill, accent, "the current tool lost its selection fill");
            }
        }
    }

    #[test]
    fn smart_icon_tiles_keep_a_visible_border_weaker_than_the_active_accent() {
        for visuals in [egui::Visuals::light(), egui::Visuals::dark()] {
            let accent = visuals.selection.bg_fill;
            for labels in [Labels::Icons, Labels::Both] {
                let pinned = painted_icon_tile(visuals.clone(), false, false, labels);
                let smart = painted_icon_tile(visuals.clone(), false, true, labels);
                assert_ne!(smart.stroke, pinned.stroke, "the Smart tile is indistinguishable from a pinned tile");
                assert!(smart.stroke.width > 0. && smart.stroke.color.a() > 0, "the Smart border disappeared");
                assert!(smart.stroke.color.a() < accent.a(), "Smart {labels:?} border uses the full active accent");
                assert_ne!(smart.fill, accent, "the suggestion looks like the selected tool");
            }
        }
    }

    #[test]
    fn every_tool_has_its_own_icon() {
        let mut seen = Vec::new();
        for e in ENTRIES {
            let drawn = icon(e.id).unwrap_or_else(|| panic!("{} has no icon", e.id));
            assert!(!seen.contains(&drawn), "{} shares {drawn:?}", e.id);
            seen.push(drawn);
        }
    }

    #[test]
    fn tool_labels_are_saved_and_old_files_still_load() {
        for labels in [Labels::Icons, Labels::Both, Labels::Names] {
            let s = Settings { labels, ..Settings::default() };
            assert_eq!(Settings::parse(&s.format()), s);
        }
        assert_eq!(Settings::default().labels, Labels::Icons);
        // A toolbar.txt from before this setting keeps everything and shows icons.
        let old = Settings::parse("pinned hole,move\nsize large\nplace left\nlength 5\nsmart off\n");
        assert_eq!(old.pinned, vec!["hole", "move"]);
        assert_eq!((old.size, old.place, old.length, old.smart), (Size::Large, Place::Left, 5, false));
        assert_eq!(old.labels, Labels::Icons);
        assert_eq!(Settings::parse("labels sideways\n").labels, Labels::Icons);
    }

    #[test]
    fn wider_buttons_leave_fewer_on_the_shelf() {
        let fits = |labels, size| Settings { labels, size, ..Settings::default() }.slot(false);
        for size in [Size::Small, Size::Medium, Size::Large] {
            assert!(fits(Labels::Icons, size) < fits(Labels::Both, size));
            assert!(fits(Labels::Icons, size) < fits(Labels::Names, size));
        }
        assert!(fits(Labels::Icons, Size::Small) < fits(Labels::Icons, Size::Large));
    }

    #[test]
    fn the_smart_row_fits_what_is_picked() {
        assert_eq!(suggestions(Picked { edge: true, ..Default::default() }), vec!["fillet", "chamfer"]);
        let round = suggestions(Picked { face: true, round_face: true, ..Default::default() });
        assert_eq!(&round[..2], &["pull", "thread"]);
        assert_eq!(suggestions(Picked { curve: true, ..Default::default() })[0], "extrude");
        assert!(suggestions(Picked::default()).contains(&"block"));
        for list in [
            suggestions(Picked { body: true, ..Default::default() }),
            suggestions(Picked { face: true, ..Default::default() }),
        ] {
            assert!(list.iter().all(|id| find(id).is_some()));
        }
    }
}
