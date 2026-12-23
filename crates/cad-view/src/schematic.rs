//! The schematic canvas. The schematic is saved inside the scene file; .cassch
//! files are for import and export.
mod keys;

use crate::diagnostics::{Diagnostics, Event, Operation, Outcome};
use crate::document_save::{self, Revision};
use crate::part_tester::{level_colour, picker, ratings_text, RED};
use cad_pcb::library;
use cad_sch::{
    sim::{self, Level},
    Paint, Point, Schematic, Symbol, WireColour,
};
use keys::{Action, WirePath};
use egui::{Color32, Painter, Pos2, Rect, Sense, Stroke, Vec2};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

pub(crate) const INK: Color32 = Color32::from_rgb(219, 232, 244);
pub(crate) const MINT: Color32 = Color32::from_rgb(99, 212, 183);
pub(crate) const AMBER: Color32 = Color32::from_rgb(246, 188, 108);
/// "Used for" names on the sheet: warm, so they read apart from values.
pub(crate) const PURPOSE: Color32 = Color32::from_rgb(255, 205, 150);
pub(crate) const BG: Color32 = Color32::from_rgb(17, 25, 38);

#[derive(Clone, Copy)]
pub(crate) struct Canvas {
    centre: Pos2,
    world: [f64; 2],
    pub(crate) scale: f32,
}

impl Canvas {
    pub(crate) fn new(
        ui: &egui::Ui,
        response: &egui::Response,
        bounds: ([f64; 2], [f64; 2]),
        zoom: &mut f32,
        pan: &mut Vec2,
    ) -> Self {
        Self::with_min_scale(ui, response, bounds, zoom, pan, 0.05)
    }

    fn with_min_scale(
        ui: &egui::Ui,
        response: &egui::Response,
        bounds: ([f64; 2], [f64; 2]),
        zoom: &mut f32,
        pan: &mut Vec2,
        min_scale: f32,
    ) -> Self {
        let (low, high) = bounds;
        let rect = response.rect;
        let span = [
            (high[0] - low[0]).max(1.) as f32,
            (high[1] - low[1]).max(1.) as f32,
        ];
        let base = (rect.width() * 0.86 / span[0])
            .min(rect.height() * 0.84 / span[1])
            .max(min_scale);
        if response.hovered() {
            let factor =
                ui.input(|input| input.zoom_delta() * (input.smooth_scroll_delta.y * 0.002).exp());
            if factor != 1. {
                let anchor = response.hover_pos().unwrap_or(rect.center()) - rect.center();
                zoom_at(zoom, pan, factor, anchor);
            }
        }
        if response.dragged_by(egui::PointerButton::Secondary)
            || response.dragged_by(egui::PointerButton::Middle)
        {
            *pan += ui.input(|i| i.pointer.delta());
        }
        Self {
            centre: rect.center() + *pan,
            world: std::array::from_fn(|i| (low[i] + high[i]) / 2.),
            scale: base * *zoom,
        }
    }
    pub(crate) fn screen(self, p: [f64; 2]) -> Pos2 {
        self.centre
            + Vec2::new(
                (p[0] - self.world[0]) as f32,
                -(p[1] - self.world[1]) as f32,
            ) * self.scale
    }
    pub(crate) fn world(self, p: Pos2) -> [f64; 2] {
        let d = (p - self.centre) / self.scale;
        [
            self.world[0] + f64::from(d.x),
            self.world[1] - f64::from(d.y),
        ]
    }
    pub(crate) fn center_on(&mut self, at: [f64; 2], centre: Pos2, pan: &mut Vec2) {
        let delta = centre - self.screen(at);
        *pan += delta;
        self.centre += delta;
    }
    /// Center a reported world point without changing the current zoom.
    pub(crate) fn centre_on(&mut self, rect: Rect, point: [f64; 2], pan: &mut Vec2) {
        let delta = rect.center() - self.screen(point);
        if delta.is_finite() && (*pan + delta).is_finite() {
            *pan += delta;
            self.centre += delta;
        }
    }

    pub(crate) fn grid(self, painter: &Painter, rect: Rect) {
        painter.rect_filled(rect, 8., BG);
        let step = [1., 2., 5., 10., 20., 50., 100., 250., 500., 1000., 5000.]
            .into_iter()
            .find(|&step| self.scale * step >= 10.)
            .unwrap_or_else(|| 10_f32.powf((10. / self.scale).log10().ceil()));
        let spacing = self.scale * step;
        let zero = self.screen([0., 0.]);
        let color = Color32::from_rgb(35, 49, 64);
        let mut x = rect.left() + (zero.x - rect.left()).rem_euclid(spacing);
        while x < rect.right() {
            painter.vline(x, rect.y_range(), Stroke::new(0.65, color));
            x += spacing;
        }
        let mut y = rect.top() + (zero.y - rect.top()).rem_euclid(spacing);
        while y < rect.bottom() {
            painter.hline(rect.x_range(), y, Stroke::new(0.65, color));
            y += spacing;
        }
    }
}

fn zoom_at(zoom: &mut f32, pan: &mut Vec2, factor: f32, anchor: Vec2) {
    let old = *zoom;
    *zoom = (*zoom * factor).clamp(0.3, 16.);
    *pan += (anchor - *pan) * (1. - *zoom / old);
}

/// Encode rows as RFC 4180 CSV. Quote only fields that need it, doubling
/// embedded quotes; CRLF keeps the export friendly to spreadsheet apps.
fn bom_csv_rows(rows: &[Vec<String>]) -> String {
    let mut csv = String::new();
    for row in rows {
        csv.push_str(&row.iter().map(|field| cad_io::csv_field(field)).collect::<Vec<_>>().join(","));
        csv.push_str("\r\n");
    }
    csv
}

fn bom_csv(design: &Schematic) -> String {
    let mut rows = vec![vec!["Qty".into(), "Part".into(), "Value".into(), "References".into(), "Used for".into()]];
    rows.extend(design.bom().into_iter().map(|line| vec![
        line.references.len().to_string(),
        if line.title.is_empty() { line.part } else { line.title.to_owned() },
        line.value,
        line.references.join(", "),
        line.uses.join("; "),
    ]));
    bom_csv_rows(&rows)
}

const EMPTY_FRAME: ([f64; 2], [f64; 2]) = ([-34., -23.], [34., 23.]);

fn compact_seconds(seconds: f64) -> String {
    if seconds >= 1. {
        format!("{seconds:.3} s")
    } else if seconds >= 1e-3 {
        format!("{:.3} ms", seconds * 1e3)
    } else if seconds >= 1e-6 {
        format!("{:.3} µs", seconds * 1e6)
    } else {
        format!("{:.3} ns", seconds * 1e9)
    }
}

/// What the schematic asks the electronics workspace to do this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Nothing,
    /// Update the board from the schematic and show it.
    SendToBoard,
    /// Update the board, then go to the 3D Design view to see it built.
    ShowIn3D,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Pan,
    Place,
    Wire,
    Label,
    Junction,
    Inspect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lead {
    Red,
    Black,
}

#[derive(Default)]
struct Multimeter {
    pins: [Option<(String, String)>; 2],
    picking: Option<Lead>,
}

impl Multimeter {
    fn voltage(&self, report: &sim::Report) -> Option<f64> {
        let [red, black] = &self.pins;
        Some(report.pin_voltage(red.as_ref()?)? - report.pin_voltage(black.as_ref()?)?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shelf {
    Library,
    Parts,
    Nets,
}

/// Names can collide with a generated name. A group is identified by both
/// name and the sorted set of real terminal identifiers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct NetGroup {
    name: String,
    members: Vec<(String, String)>,
}

impl NetGroup {
    fn new(name: &str, members: &[(String, String)]) -> Self {
        let mut members = members.to_vec();
        members.sort();
        Self { name: name.to_owned(), members }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NetPinFocus {
    group: NetGroup,
    member: (String, String),
}

impl NetPinFocus {
    fn still_connected(&self, nets: &cad_pcb::Netlist) -> bool {
        nets.nets.iter().any(|(name, members)| {
            *name == self.group.name
                && members.contains(&self.member)
                && NetGroup::new(name, members) == self.group
        })
    }
}

struct NetRow {
    group: NetGroup,
    labels: Vec<String>,
}

/// Only terminals in the current netlist appear here. Search matches a net
/// or any of its actual component/pin names; keep all terminals of a match.
fn net_rows(design: &Schematic, nets: &cad_pcb::Netlist, query: &str) -> Vec<NetRow> {
    let query = query.to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    let pins: std::collections::BTreeMap<_, _> = design.symbols.iter()
        .flat_map(|symbol| symbol.pins().into_iter()
            .map(move |pin| ((symbol.reference.as_str(), pin.number), pin.name)))
        .collect();
    nets.nets.iter().filter_map(|(name, members)| {
        let group = NetGroup::new(name, members);
        let labels: Vec<_> = group.members.iter().map(|(reference, number)| {
            let pin_name = pins.get(&(reference.as_str(), number.clone())).copied().unwrap_or("");
            if pin_name.is_empty() {
                format!("{reference} · pin {number}")
            } else {
                format!("{reference} · pin {number} ({pin_name})")
            }
        }).collect();
        let haystack = format!("{} {}", name, labels.join(" ")).to_lowercase();
        terms.iter().all(|term| haystack.contains(term)).then_some(NetRow { group, labels })
    }).collect()
}

pub(crate) struct Editor {
    design: Schematic,
    saved: Schematic,
    references_repaired: bool,
    path: Option<PathBuf>,
    revision: Option<Revision>,
    diagnostics: Diagnostics,
    undo: Vec<Schematic>,
    redo: Vec<Schematic>,
    selected: Option<usize>,
    /// A selected wire (an index into the design's wires).
    selected_wire: Option<usize>,
    /// A symbol being dragged: which one, where the drag began, and the design before it.
    drag: Option<(usize, Point, Schematic)>,
    /// The "Add part" search, when open.
    quick: Option<Quick>,
    /// A pin to ring on the sheet (symbol, pin number), from the pin list.
    hover_pin: Option<(usize, String)>,
    /// The reported electrical check location explicitly chosen by the user.
    focused_issue: Option<cad_sch::Issue>,
    focused_net_pin: Option<NetPinFocus>,
    locate_pending: bool,
    /// Where the pointer is on the sheet, so A adds a part there.
    last_cursor: Option<(Point, Pos2)>,
    /// The middle of the visible sheet, for the Add part button.
    view_centre: (Point, Pos2),
    shelf: Shelf,
    /// Boards the parts-list cost is worked out for.
    cost_boards: u32,
    placing: String,
    search: String,
    net_search: String,
    /// The circuit test is showing.
    testing: bool,
    /// Buttons held down in the test.
    pressed: BTreeSet<String>,
    /// The last test and what it was run on.
    test: Option<Tested>,
    multimeter: Multimeter,
    /// Battery capacity for the battery-life readout, in mAh.
    battery_mah: f64,
    pack_cell_v: f64,
    pack_cell_mah: f64,
    pack_series: u32,
    pack_parallel: u32,
    /// Battery internal resistance for the voltage-sag estimate, in ohms.
    battery_internal_ohms: f64,
    /// Share of the time the circuit is on, in percent.
    duty_percent: f64,
    rc_resistance_ohms: f64,
    rc_capacitance_farads: f64,
    /// One-way lead length and conductor cross-section for the lead estimate.
    lead_length_m: f64,
    lead_area_mm2: f64,
    tool: Tool,
    label: String,
    /// The wire being drawn, corner by corner.
    wire: Option<WirePath>,
    /// The shortcuts cheat sheet is open.
    show_keys: bool,
    /// How the sheet was last drawn, so tests can aim at a pin.
    #[cfg(test)]
    last_canvas: Option<Canvas>,
    /// The text field being typed in already saved an undo step.
    typing_saved: bool,
    /// LED helper inputs: supply V, current mA, and a forward-voltage override for one LED.
    led_supply: f64,
    led_ma: f64,
    led_vf: Option<(String, f64)>,
    pullup_supply: f64,
    pullup_threshold: f64,
    pullup_leakage_ua: f64,
    pullup_capacitance_pf: f64,
    /// Colour-band reader: 4 or 5 bands, and the colour picked for each.
    band_count: usize,
    band_pick: [cad_sch::bands::Colour; 5],
    divider_supply: f64,
    divider_target: f64,
    divider_top: f64,
    divider_bottom: f64,
    repeat_placement: bool,
    frame_bounds: ([f64; 2], [f64; 2]),
    zoom: f32,
    pan: Vec2,
    status: String,
}

/// The "Add part" search box: what's typed, where the part goes, which result is lit.
struct Quick {
    query: String,
    at: Point,
    screen: Pos2,
    highlight: usize,
    focus: bool,
}

struct Tested {
    design: Schematic,
    pressed: BTreeSet<String>,
    result: Result<sim::Report, String>,
    /// Where to print each net's voltage: its first pin.
    marks: Vec<(Point, f64)>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            design: Schematic::default(),
            saved: Schematic::default(),
            references_repaired: false,
            path: None,
            revision: None,
            diagnostics: Diagnostics::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            selected: None,
            selected_wire: None,
            drag: None,
            quick: None,
            hover_pin: None,
            focused_issue: None,
            focused_net_pin: None,
            locate_pending: false,
            last_cursor: None,
            view_centre: ([0, 0], Pos2::ZERO),
            shelf: Shelf::Library,
            cost_boards: 1,
            placing: "R_0805".into(),
            search: String::new(),
            net_search: String::new(),
            testing: false,
            pressed: BTreeSet::new(),
            test: None,
            multimeter: Multimeter::default(),
            battery_mah: 2000.,
            pack_cell_v: 3.7,
            pack_cell_mah: 2500.,
            pack_series: 1,
            pack_parallel: 1,
            battery_internal_ohms: 0.1,
            duty_percent: 100.,
            rc_resistance_ohms: 10_000.,
            rc_capacitance_farads: 100e-9,
            lead_length_m: 1.,
            lead_area_mm2: 0.5,
            tool: Tool::Inspect,
            label: "SIGNAL".into(),
            wire: None,
            show_keys: false,
            #[cfg(test)]
            last_canvas: None,
            typing_saved: false,
            led_supply: 5.,
            led_ma: 10.,
            led_vf: None,
            pullup_supply: 3.3,
            pullup_threshold: 2.0,
            pullup_leakage_ua: 1.0,
            pullup_capacitance_pf: 100.0,
            band_count: 4,
            band_pick: {
                use cad_sch::bands::Colour::*;
                [Brown, Black, Orange, Gold, Brown]
            },
            divider_supply: 5.,
            divider_target: 2.5,
            divider_top: 10_000.,
            divider_bottom: 10_000.,
            repeat_placement: false,
            frame_bounds: EMPTY_FRAME,
            zoom: 1.,
            pan: Vec2::ZERO,
            status: String::new(),
        }
    }
}

impl Editor {
    pub(crate) fn use_diagnostics(&mut self, diagnostics: Diagnostics) {
        self.diagnostics = diagnostics;
    }

    /// Apply a board decision to the schematic and its undo and redo history.
    pub(crate) fn set_off_board(&mut self, reference: &str, off: bool) {
        self.design.set_off_board(reference, off);
        for snapshot in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            snapshot.set_off_board(reference, off);
        }
    }

    #[cfg(test)]
    pub(crate) fn design_mut(&mut self) -> &mut Schematic {
        &mut self.design
    }

    pub(crate) fn design(&self) -> &Schematic {
        &self.design
    }

    pub(crate) fn use_file(&mut self, path: PathBuf) {
        let result = document_save::destination(&path).map_err(|e| e.to_string()).and_then(|path| {
            document_save::open(&path, |path| {
                const MAX_SCHEMATIC_BYTES: u64 = 16 * 1024 * 1024;
                cad_io::read_text_limited(path, MAX_SCHEMATIC_BYTES)
                    .and_then(|data| cad_sch::decode_with_notice(&data))
            }).map(|((design, notice), revision)| (path, design, notice, revision))
        });
        match result {
            Ok((path, design, notice, revision)) => {
                self.revision = Some(revision);
                self.path = Some(path);
                // Imported into the scene: the scene picks it up on the next frame.
                self.load(design, Schematic::default(), notice, "Schematic imported. Save the scene to keep it.");
            }
            Err(error) => self.status = format!("Could not open schematic. {error}"),
        }
    }

    /// Show the schematic stored in the scene, with a fresh undo history.
    pub(crate) fn use_scene(&mut self, design: Schematic, status: &str) {
        self.path = None;
        self.revision = None;
        self.load(design.clone(), design, None, status);
    }

    fn load(&mut self, design: Schematic, saved: Schematic, notice: Option<String>, status: &str) {
        self.saved = saved;
        self.references_repaired = notice.is_some();
        self.design = design;
        self.multimeter = Multimeter::default();
        self.undo.clear();
        self.redo.clear();
        self.clear_selection();
        self.tool = Tool::Inspect;
        self.fit_view();
        self.status = match notice {
            Some(notice) => format!("{status} {notice}"),
            None => status.into(),
        };
    }

    /// Changes since the scene last took a copy, as the scene's `.cassch`
    /// lines; none when nothing changed.
    pub(crate) fn scene_lines(&self) -> Option<Vec<String>> {
        self.dirty().then(|| scene_lines(&self.design))
    }

    /// The scene now holds the current schematic.
    pub(crate) fn mark_in_scene(&mut self) {
        self.saved = self.design.clone();
        self.references_repaired = false;
    }

    fn fit_view(&mut self) {
        let points = self.design.symbols.iter()
            .flat_map(|symbol| std::iter::once(symbol.at).chain(
                symbol.pins().into_iter().map(|pin| symbol.pin_at(&pin))
            ))
            .chain(self.design.wires.iter().flatten().copied())
            .chain(self.design.labels.keys().copied())
            .chain(self.design.junctions.iter().copied());
        let mut bounds = None;
        for point in points {
            let (low, high) = bounds.get_or_insert((point, point));
            for i in 0..2 {
                low[i] = low[i].min(point[i]);
                high[i] = high[i].max(point[i]);
            }
        }
        self.frame_bounds = bounds.map_or(EMPTY_FRAME, |(low, high)| {
            let extent = |i: usize| {
                let middle = (f64::from(low[i]) + f64::from(high[i])) / 2.;
                let radius = ((f64::from(high[i]) - f64::from(low[i])) / 2. + 5.)
                    .max(EMPTY_FRAME.1[i]);
                (middle - radius, middle + radius)
            };
            let (left, right) = extent(0);
            let (bottom, top) = extent(1);
            ([left, bottom], [right, top])
        });
        self.zoom = 1.;
        self.pan = Vec2::ZERO;
    }

    fn checkpoint(&mut self) {
        self.remember(self.design.clone());
    }

    fn remember(&mut self, design: Schematic) {
        if self.undo.len() == 40 {
            self.undo.remove(0);
        }
        self.undo.push(design);
        self.redo.clear();
    }

    fn clear_selection(&mut self) {
        self.selected = None;
        self.selected_wire = None;
        self.wire = None;
        self.drag = None;
        self.hover_pin = None;
        self.focused_issue = None;
        self.focused_net_pin = None;
        self.locate_pending = false;
    }

    fn undo(&mut self) {
        if let Some(design) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.design, design));
            self.clear_selection();
        }
    }

    fn redo(&mut self) {
        if let Some(design) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.design, design));
            self.clear_selection();
        }
    }

    /// Edit menu commands while the schematic is showing: Undo, Redo, Duplicate.
    pub(crate) fn edit_command(&mut self, tag: i32) {
        match tag {
            7 => self.undo(),
            8 => self.redo(),
            23 => self.duplicate_selected(),
            _ => {}
        }
    }

    /// Add `id` at `at`, select it and say what to do next.
    fn add_part(&mut self, id: &str, at: Point) {
        let before = self.design.clone();
        match self.design.place(id, at) {
            Ok(name) => {
                self.remember(before);
                self.clear_selection();
                self.selected = Some(self.design.symbols.len() - 1);
                self.tool = Tool::Inspect;
                self.status = format!("Added {name}. Drag it to move it; R turns it, F flips it.");
            }
            Err(error) => self.status = error,
        }
    }

    fn duplicate_selected(&mut self) {
        let Some(i) = self.selected.filter(|&i| i < self.design.symbols.len()) else {
            self.status = "Select a part to duplicate it.".into();
            return;
        };
        let (lo, hi) = self.design.symbols[i].extent();
        let at = self.design.symbols[i].at;
        let before = self.design.clone();
        match self.design.duplicate_symbol(i, [at[0] + hi[0] - lo[0] + 4, at[1]]) {
            Ok(copy) => {
                self.remember(before);
                self.clear_selection();
                self.selected = Some(copy);
                self.status = format!(
                    "Duplicated {} as {}.",
                    self.design.symbols[i].reference, self.design.symbols[copy].reference
                );
            }
            Err(error) => self.status = error,
        }
    }

    fn delete_selected(&mut self) {
        if let Some(i) = self.selected.filter(|&i| i < self.design.symbols.len()) {
            self.checkpoint();
            let gone = self.design.remove_symbol(i).map(|s| s.reference).unwrap_or_default();
            self.clear_selection();
            self.status = format!("Removed {gone}. Undo brings it back.");
        } else if let Some(w) = self.selected_wire.filter(|&w| w < self.design.wires.len()) {
            self.checkpoint();
            self.design.remove_wire(w);
            self.clear_selection();
            self.status = "Removed the wire.".into();
        }
    }

    /// Turn the selected part a quarter turn, or flip it.
    fn turn_selected(&mut self, flip: bool) {
        let Some(i) = self.selected.filter(|&i| i < self.design.symbols.len()) else {
            self.status = "Select a part to turn or flip it.".into();
            return;
        };
        let before = self.design.clone();
        let result = if flip {
            self.design.mirror_symbol(i)
        } else {
            self.design.rotate_symbol(i)
        };
        match result {
            Ok(()) if self.design != before => {
                self.remember(before);
                self.status.clear();
            }
            Ok(()) => {}
            Err(error) => self.status = error,
        }
    }

    fn open_quick(&mut self, at: Point, screen: Pos2) {
        self.quick = Some(Quick {
            query: String::new(),
            at,
            screen,
            highlight: 0,
            focus: true,
        });
        self.tool = Tool::Inspect;
        self.wire = None;
    }

    /// The "Add part" search: type, pick with the arrows, Enter adds it.
    fn quick_popup(&mut self, ctx: &egui::Context) {
        let Some(mut quick) = self.quick.take() else {
            return;
        };
        let results = cad_sch::search(&quick.query);
        let (down, up, enter, escape) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        let last = results.len().saturating_sub(1);
        if down {
            quick.highlight = (quick.highlight + 1).min(last);
        }
        if up {
            quick.highlight = quick.highlight.saturating_sub(1);
        }
        quick.highlight = quick.highlight.min(last);
        let mut chosen = enter.then(|| results.get(quick.highlight).map(|m| m.id)).flatten();
        let screen = ctx.screen_rect();
        let pos = quick
            .screen
            .min(screen.max - Vec2::new(380., 460.))
            .max(screen.min + Vec2::splat(8.));
        let area = egui::Area::new(egui::Id::new("schematic-add-part"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(360.);
                    ui.strong("Add a part");
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut quick.query)
                            .hint_text("Name, what it does, or a pin (e.g. SDA)")
                            .desired_width(f32::INFINITY),
                    );
                    if quick.focus {
                        edit.request_focus();
                        quick.focus = false;
                    }
                    if edit.changed() {
                        quick.highlight = 0;
                    }
                    if results.is_empty() {
                        ui.weak("Nothing matches. Try fewer or other words.");
                    }
                    egui::ScrollArea::vertical()
                        .id_source("add-part-results")
                        .max_height(340.)
                        .show(ui, |ui| {
                            for (k, m) in results.iter().enumerate().take(60) {
                                let shelf = m.category.map_or("Power symbol", |c| c.title());
                                let pins = if m.pins == 1 { "1 pin".into() } else { format!("{} pins", m.pins) };
                                let detail = match &m.why {
                                    Some(why) => format!("{shelf} · {pins} · {why}"),
                                    None => format!("{shelf} · {pins}"),
                                };
                                let lit = k == quick.highlight;
                                let r = ui.selectable_label(lit, egui::RichText::new(m.title).strong());
                                ui.label(egui::RichText::new(detail).small().weak());
                                if lit && (up || down) {
                                    r.scroll_to_me(None);
                                }
                                if r.clicked() {
                                    chosen = Some(m.id);
                                }
                            }
                        });
                    ui.separator();
                    ui.weak("↑ ↓ pick  ·  Enter adds  ·  Esc closes");
                });
            });
        let clicked_away = area.response.clicked_elsewhere();
        if let Some(id) = chosen {
            self.add_part(id, quick.at);
        } else if !escape && !clicked_away {
            self.quick = Some(quick);
        }
    }

    /// Everything about the selected part: what it is, its pins and nets.
    fn selection_card(&mut self, ui: &mut egui::Ui, netlist: &mut Option<cad_pcb::Netlist>) {
        self.hover_pin = None;
        if let Some(w) = self.selected_wire.filter(|&w| w < self.design.wires.len()) {
            self.wire_card(ui, w);
            return;
        }
        let Some(i) = self.selected.filter(|&i| i < self.design.symbols.len()) else {
            ui.weak("Click a part to see its pins. Drag a part to move it. Press A to add one.");
            return;
        };
        let symbol = self.design.symbols[i].clone();
        let rail = cad_sch::rail(&symbol.part);
        let info = library::info_for(&symbol.part);
        ui.strong(info.map_or(symbol.part.as_str(), |i| i.title));
        ui.weak(format!(
            "{} · {}",
            symbol.reference,
            info.map_or("Power symbol", |i| i.category.title())
        ));
        if !rail {
            egui::Grid::new("part-names").num_columns(2).show(ui, |ui| {
                ui.label("Used for");
                let mut purpose = symbol.purpose.clone();
                if self.card_text(ui, &mut purpose, "e.g. Fixer pump") {
                    self.design.symbols[i].purpose = purpose;
                }
                ui.end_row();
                ui.label("Value");
                let mut value = symbol.value.clone();
                if self.card_text(ui, &mut value, "e.g. 10k") {
                    self.design.symbols[i].value = value;
                }
                ui.end_row();
            });
            crate::calm::advanced(ui, "part-card", |ui| {
                egui::Grid::new("part-price").num_columns(2).show(ui, |ui| {
                    ui.label("Price (SGD)");
                    let mut price = symbol.price_milli.map(|p| cad_sch::format_price(u64::from(p))).unwrap_or_default();
                    let before = price.clone();
                    if self.card_text(ui, &mut price, "each, e.g. 0.05") && price != before {
                        // An empty box clears it; text that isn't a price is ignored.
                        if price.trim().is_empty() {
                            self.design.symbols[i].price_milli = None;
                        } else if let Some(p) = cad_sch::parse_price(&price) {
                            self.design.symbols[i].price_milli = Some(p);
                        }
                    }
                    ui.end_row();
                });
                let mut on_board = !symbol.off_board;
                if ui
                    .checkbox(&mut on_board, "On the board")
                    .on_hover_text("Untick to keep the part in the schematic but leave it off the circuit board. Send to board then takes it off, and won't put it back until you tick this again.")
                    .changed()
                {
                    self.checkpoint();
                    self.design.symbols[i].off_board = !on_board;
                }
            });
            if let Some(fp) = library::part(&symbol.part, "", [0.; 2], 0.) {
                if let Some((lo, hi)) = fp.courtyard {
                    let mm = |v: f64| format!("{}", (v * 10.).round() / 10.);
                    ui.label(format!(
                        "Size {} × {} × {} mm",
                        mm(hi[0] - lo[0]),
                        mm(hi[1] - lo[1]),
                        mm(fp.height_mm)
                    ));
                }
            }
            if let Some(info) = info.filter(|i| i.ratings != Default::default()) {
                ui.label(ratings_text(info));
            }
            ui.weak(sim::model_scope(&symbol.part));
        }
        if !rail && symbol.part.starts_with("LED") {
            self.led_helper(ui, i, &symbol);
        }
        if !rail && info.is_some_and(|part| matches!(part.category,
            library::Category::Sensors | library::Category::Switches | library::Category::Chips)) {
            self.pullup_helper(ui);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Turn  R").clicked() {
                self.turn_selected(false);
            }
            if ui.button("Flip  F").clicked() {
                self.turn_selected(true);
            }
            if ui.button("Duplicate  ⌘D").clicked() {
                self.duplicate_selected();
                *netlist = None;
            }
            if ui.button("Remove  ⌫").clicked() {
                self.delete_selected();
                *netlist = None;
            }
        });
        if rail {
            return;
        }
        let pins = symbol.pins();
        let nets = netlist.get_or_insert_with(|| self.design.netlist());
        ui.add_space(4.);
        ui.strong(format!("Pins · {}", pins.len()));
        egui::ScrollArea::vertical()
            .id_source("pin-list")
            .max_height(260.)
            .show(ui, |ui| {
                egui::Grid::new("pin-list-grid")
                    .striped(true)
                    .num_columns(3)
                    .show(ui, |ui| {
                        for pin in &pins {
                            let net = nets.nets.iter().find(|(_, members)| {
                                members.iter().any(|(r, n)| *r == symbol.reference && *n == pin.number)
                            });
                            let a = ui.monospace(&pin.number);
                            let b = ui.label(if pin.name.is_empty() { "—" } else { pin.name });
                            let c = match net {
                                Some((name, _)) => ui.colored_label(MINT, name),
                                None => ui.weak("not connected"),
                            };
                            ui.end_row();
                            if a.hovered() || b.hovered() || c.hovered() {
                                self.hover_pin = Some((i, pin.number.clone()));
                            }
                        }
                    });
            });
        // After the pin list so the pins stay visible on a short window.
        if symbol.part.starts_with("R_") {
            self.resistor_bands(ui, i, &symbol);
        }
    }

    /// Colour bands for a resistor's value, and a reader that sets the value
    /// from the bands on a real resistor.
    fn resistor_bands(&mut self, ui: &mut egui::Ui, i: usize, symbol: &Symbol) {
        use cad_sch::{bands::{self, Colour}, led};
        ui.add_space(4.);
        ui.strong("Colour bands");
        match bands::parse_ohms(&symbol.value) {
            None => {
                ui.weak("Type a value like 4k7 or 220 to see its colour bands.");
            }
            Some(ohms) => {
                for count in [4, 5] {
                    match bands::value_to_bands(ohms, count) {
                        Some(found) => {
                            let tolerance = if found.len() == 1 { 0. } else if count == 4 { 5. } else { 1. };
                            ui.weak(format!(
                                "{count}-band: {} = {}",
                                bands::bands_text(&found),
                                bands::value_with_tolerance(ohms, tolerance)
                            ));
                            swatches(ui, &found);
                        }
                        None => {
                            ui.weak(format!("{count}-band: this value can't be shown exactly."));
                        }
                    }
                }
            }
        }
        ui.add_space(2.);
        ui.label("Read colour bands")
            .on_hover_text("Pick the colours on a resistor, first band on the left, to find its value.");
        ui.horizontal(|ui| {
            for count in [4, 5] {
                if ui.selectable_label(self.band_count == count, format!("{count} bands")).clicked() {
                    self.band_count = count;
                }
            }
        });
        let count = self.band_count;
        ui.horizontal_wrapped(|ui| {
            for n in 0..count {
                egui::ComboBox::from_id_source(("band-pick", n))
                    .width(70.)
                    .selected_text(self.band_pick[n].name())
                    .show_ui(ui, |ui| {
                        for colour in Colour::ALL {
                            ui.selectable_value(&mut self.band_pick[n], colour, colour.name());
                        }
                    });
            }
        });
        swatches(ui, &self.band_pick[..count]);
        match bands::bands_to_value(&self.band_pick[..count]) {
            Err(message) => {
                ui.colored_label(Color32::from_rgb(240, 170, 90), message);
            }
            Ok((ohms, tolerance)) => {
                ui.label(bands::value_with_tolerance(ohms, tolerance));
                let value = led::ohms_value(ohms);
                if symbol.value.trim() == value {
                    ui.weak(format!("{} is already {}.", symbol.reference, led::ohms_text(ohms)));
                } else if ui.button("Use this value").clicked() {
                    self.checkpoint();
                    self.design.symbols[i].value = value;
                }
            }
        }
    }

    /// The LED resistor helper: what resistor to put in series with this LED.
    fn led_helper(&mut self, ui: &mut egui::Ui, i: usize, symbol: &Symbol) {
        use cad_sch::led;
        ui.add_space(4.);
        ui.strong("LED resistor");
        let default_vf = led::default_vf(&symbol.value);
        let mut vf = match &self.led_vf {
            Some((r, v)) if *r == symbol.reference => *v,
            _ => default_vf,
        };
        let mut supply = self.led_supply;
        let mut ma = self.led_ma;
        egui::Grid::new("led-helper").num_columns(2).show(ui, |ui| {
            ui.label("Supply");
            ui.add(egui::DragValue::new(&mut supply).speed(0.1).clamp_range(0.0..=60.0).suffix(" V"));
            ui.end_row();
            ui.label("LED drops")
                .on_hover_text("Forward voltage. Starts from the colour in the LED's value: red 2.0, green or yellow 2.1, blue or white 3.0 V.");
            ui.add(egui::DragValue::new(&mut vf).speed(0.05).clamp_range(0.0..=10.0).suffix(" V"));
            ui.end_row();
            ui.label("Current");
            ui.add(egui::DragValue::new(&mut ma).speed(0.5).clamp_range(0.1..=500.0).suffix(" mA"));
            ui.end_row();
        });
        self.led_supply = supply;
        self.led_ma = ma;
        self.led_vf = Some((symbol.reference.clone(), vf));
        match led::led_resistor(supply, vf, ma / 1000.) {
            Err(message) => {
                ui.colored_label(Color32::from_rgb(240, 170, 90), message);
            }
            Ok(r) => {
                ui.label(format!("Use {} (E12)", led::ohms_text(r.ohms)));
                ui.label(format!("Bands: {}", r.bands.join(" ")));
                ui.label(format!("Gives {:.1} mA", r.amps * 1000.));
                ui.label(format!(
                    "Resistor heat {:.0} mW, use a {} part",
                    r.watts * 1000.,
                    r.rating
                ));
                if !r.within_rating {
                    ui.colored_label(
                        Color32::from_rgb(240, 110, 90),
                        format!("Warning: {:.0} mW exceeds the 1/4 W resistor rating. Use a higher-rated part.", r.watts * 1000.),
                    );
                }
                if let Some(ri) = led::series_resistor(&self.design, &symbol.reference) {
                    let name = self.design.symbols[ri].reference.clone();
                    let value = led::ohms_value(r.ohms);
                    if self.design.symbols[ri].value == value {
                        ui.weak(format!("{name} is already {}.", led::ohms_text(r.ohms)));
                    } else if ui.button(format!("Set {name} to {}", led::ohms_text(r.ohms))).clicked() {
                        self.checkpoint();
                        self.design.symbols[ri].value = value;
                    }
                } else {
                    ui.weak("Wire a resistor in series with this LED to set its value from here.");
                }
            }
        }
        let _ = i;
    }

    fn pullup_helper(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.);
        ui.strong("Pull-up estimate");
        ui.weak("For I²C or a long input lead; 30–70% rise estimate.");
        egui::Grid::new("pullup-helper").num_columns(2).show(ui, |ui| {
            ui.label("Supply");
            ui.add(egui::DragValue::new(&mut self.pullup_supply).speed(0.1).suffix(" V"));
            ui.end_row();
            ui.label("Input threshold");
            ui.add(egui::DragValue::new(&mut self.pullup_threshold).speed(0.1).suffix(" V"));
            ui.end_row();
            ui.label("Leakage");
            ui.add(egui::DragValue::new(&mut self.pullup_leakage_ua).speed(0.1).suffix(" µA"));
            ui.end_row();
            ui.label("Bus capacitance");
            ui.add(egui::DragValue::new(&mut self.pullup_capacitance_pf).speed(10.0).suffix(" pF"));
            ui.end_row();
        });
        match cad_sch::pullup::estimate(self.pullup_supply, self.pullup_threshold,
            self.pullup_leakage_ua * 1e-6, self.pullup_capacitance_pf * 1e-12) {
            Ok(e) => {
                ui.label(format!("Try {} pull-up", cad_sch::led::ohms_text(e.suggested_ohms)));
                ui.label(format!("Estimated rise: {:.2} µs", e.rise_seconds * 1e6));
                ui.weak(format!("Leakage limit: {} max. Check sink-current limits too.",
                    cad_sch::led::ohms_text(e.max_ohms)));
            }
            Err(message) => { ui.colored_label(Color32::from_rgb(240, 170, 90), message); }
        }
    }

    /// A selected wire: its net, its colour, and removing it.
    fn wire_card(&mut self, ui: &mut egui::Ui, w: usize) {
        ui.strong("Wire");
        let nets = self.design.wire_nets();
        let joined = nets.iter().filter(|&&n| n == nets[w]).count();
        ui.weak(if joined == 1 {
            "On its own net.".to_owned()
        } else {
            format!("Part of a connection with {joined} wire pieces.")
        });
        let paint = self.design.wire_paint()[w];
        ui.label(match paint {
            Paint::Plain => "Colour: plain".to_owned(),
            Paint::Picked(c) => format!("Colour: {c} (picked)"),
            Paint::Auto(c) => format!("Colour: {c} (auto)"),
        });
        ui.weak("Pick a colour for the whole connection:");
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(4.);
            for colour in WireColour::ALL {
                let chosen = paint == Paint::Picked(colour);
                let swatch = egui::Button::new("")
                    .fill(colour32(colour))
                    .min_size(Vec2::splat(20.))
                    .stroke(if chosen {
                        Stroke::new(2.5, Color32::WHITE)
                    } else {
                        Stroke::new(1., Color32::from_black_alpha(120))
                    });
                if ui.add(swatch).on_hover_text(colour.name()).clicked() {
                    pick = Some(Some(colour));
                }
            }
            if ui
                .add_enabled(matches!(paint, Paint::Picked(_)), egui::Button::new("Clear"))
                .on_hover_text("Back to plain, or the auto colour if that's on.")
                .clicked()
            {
                pick = Some(None);
            }
        });
        if let Some(colour) = pick {
            self.checkpoint();
            self.design.set_net_colour(w, colour);
        }
        ui.add_space(4.);
        if ui.button("Remove wire  ⌫").clicked() {
            self.delete_selected();
        }
    }

    /// A text field on the card that saves one undo step per edit, not one
    /// per letter.
    fn card_text(&mut self, ui: &mut egui::Ui, text: &mut String, hint: &str) -> bool {
        let response = ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(f32::INFINITY));
        if response.changed() && !self.typing_saved {
            self.checkpoint();
            self.typing_saved = true;
        }
        if response.lost_focus() {
            self.typing_saved = false;
        }
        response.changed()
    }

    /// The parts list: how many of each part, ready to copy.
    fn parts_list_panel(&mut self, ui: &mut egui::Ui) {
        let bom = self.design.bom();
        if bom.is_empty() {
            ui.weak("No parts yet. Press A to add one.");
            return;
        }
        let total: usize = bom.iter().map(|l| l.references.len()).sum();
        ui.horizontal(|ui| {
            ui.label(format!("{total} parts · {} kinds", bom.len()));
            if ui
                .button("Copy as text")
                .on_hover_text("Tab-separated, so it pastes into Numbers, Excel or Google Sheets.")
                .clicked()
            {
                ui.output_mut(|o| o.copied_text = self.design.bom_text());
                self.status = "Copied the parts list.".into();
            }
            if ui.button("Save CSV…").on_hover_text("Save the parts list as a CSV file for Numbers and other spreadsheets.").clicked() {
                let Some(path) = rfd::FileDialog::new()
                    .set_title("Save parts list")
                    .set_file_name("Parts list.csv")
                    .add_filter("CSV", &["csv"])
                    .save_file()
                else { return; };
                let path = if path.extension().is_none() { path.with_extension("csv") } else { path };
                match std::fs::write(&path, bom_csv(&self.design)) {
                    Ok(()) => self.status = format!("Saved parts list to {}.", path.display()),
                    Err(error) => self.status = format!("Could not save parts list. {error}"),
                }
            }
        });
        if ui
            .button("Copy wiring table")
            .on_hover_text("Copy connected pins by net, ready to paste into a spreadsheet.")
            .clicked()
        {
            let rows = self.design.wiring_table();
            ui.output_mut(|o| o.copied_text = cad_sch::wiring_table_tsv(&rows));
            let count = rows.len();
            let noun = if count == 1 { "connection" } else { "connections" };
            self.status = format!("Copied {count} {noun}. Paste into a spreadsheet.");
        }
        ui.horizontal(|ui| {
            ui.label("Boards");
            for n in [1, 5, 10] {
                ui.selectable_value(&mut self.cost_boards, n, n.to_string());
            }
            let cost = self.design.cost(self.cost_boards);
            let mut text = format!("Parts cost S${}", cad_sch::format_price(cost.total_milli));
            if cost.unpriced > 0 {
                text.push_str(&format!(" · {} without a price", cost.unpriced));
            }
            ui.strong(text).on_hover_text("Unit prices times boards. Parts left off the board are skipped.");
        });
        let segment_count = self.design.wires.len();
        let path_length = cad_sch::wire_length(&self.design);
        let connections = cad_sch::jumper_connections(&self.design.netlist());
        let metres = connections as f64 * 0.1;
        ui.label(format!(
            "Wires: {segment_count} segments ({path_length} grid units), about {metres:.1} m of jumper wire if built on a breadboard ({connections} connections at 10 cm each)"
        ));
        egui::ScrollArea::vertical()
            .id_source("parts-list")
            .max_height(340.)
            .show(ui, |ui| {
                egui::Grid::new("parts-list-grid")
                    .striped(true)
                    .num_columns(3)
                    .show(ui, |ui| {
                        for line in &bom {
                            ui.strong(format!("{}×", line.references.len()));
                            let title = if line.title.is_empty() { line.part.as_str() } else { line.title };
                            let r = ui
                                .selectable_label(false, title)
                                .on_hover_text(line.references.join(", "));
                            ui.weak(&line.value);
                            ui.end_row();
                            if !line.uses.is_empty() {
                                ui.label("");
                                ui.label(egui::RichText::new(line.uses.join("\n")).small().color(PURPOSE));
                                ui.end_row();
                            }
                            if r.clicked() {
                                let first = &line.references[0];
                                self.clear_selection();
                                self.selected = self.design.symbols.iter().position(|s| s.reference == *first);
                            }
                        }
                    });
            });
    }

    fn nets_panel(&mut self, ui: &mut egui::Ui, nets: &cad_pcb::Netlist) {
        ui.add(egui::TextEdit::singleline(&mut self.net_search)
            .hint_text("Net, reference or pin name")
            .desired_width(f32::INFINITY));
        if nets.nets.is_empty() {
            ui.weak("No connected or named nets yet. Draw a wire or label a pin.");
            return;
        }
        let busy = self.wire.is_some() || self.drag.is_some() || self.quick.is_some();
        ui.weak("Current schematic netlist, including named one-pin nets. Pins without a net appear in ERC. This is not an electrical check.");
        let rows = net_rows(&self.design, nets, &self.net_search);
        ui.weak(format!("{} of {} nets · click a pin to locate", rows.len(), nets.nets.len()));
        if rows.is_empty() {
            ui.weak("No matching nets.");
            return;
        }
        egui::ScrollArea::vertical().id_source("net-navigator").max_height(340.).show(ui, |ui| {
            for row in rows {
                let n = row.group.members.len();
                egui::CollapsingHeader::new(format!("{} · {n} pin{}", row.group.name, if n == 1 { "" } else { "s" }))
                    .id_source(("net-group", &row.group))
                    .show(ui, |ui| {
                        for (member, label) in row.group.members.iter().zip(&row.labels) {
                            let selected = self.focused_net_pin.as_ref().is_some_and(|pin| {
                                pin.member == *member && pin.group == row.group
                            });
                            if ui.add_enabled(
                                !busy,
                                egui::SelectableLabel::new(selected, label),
                            )
                            .on_hover_text("Click to locate this pin on the sheet.")
                            .on_disabled_hover_text("Finish or cancel the current wire, drag or Add part search first.")
                            .clicked() && self.pin_point(&member.0, &member.1).is_some() {
                                self.focused_net_pin = Some(NetPinFocus { group: row.group.clone(), member: member.clone() });
                                self.focused_issue = None;
                                self.locate_pending = true;
                            }
                        }
                    });
            }
        });
    }

    pub(crate) fn save(&mut self, scene: Option<&Path>, ask: bool) -> bool {
        let mut dialog = rfd::FileDialog::new().add_filter("Plonk schematic", &["cassch"]);
        if let Some(suggested) = self
            .path
            .clone()
            .or_else(|| scene.map(|path| path.with_extension("cassch")))
        {
            if let Some(folder) = suggested.parent() {
                dialog = dialog.set_directory(folder);
            }
            if let Some(name) = suggested.file_name() {
                dialog = dialog.set_file_name(name.to_string_lossy());
            }
        }
        let path = if ask || self.path.is_none() {
            dialog.save_file()
        } else {
            self.path.clone()
        };
        let Some(mut path) = path else {
            return false;
        };
        if path.extension().is_none() {
            path.set_extension("cassch");
        }
        let start = std::time::Instant::now();
        let result = self.save_to(path);
        let outcome = match &result {
            Ok(()) => Outcome::Ok,
            Err(error) if matches!(error.kind(), std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::WouldBlock) => Outcome::Conflict,
            Err(_) => Outcome::Error,
        };
        self.diagnostics.record(Event::new(Operation::SchematicSave, outcome)
            .elapsed(start.elapsed()).operation_id(self.diagnostics.next_operation_id()));
        match result {
            Ok(()) => true,
            Err(error) => {
                self.status = format!("Could not save schematic. {error}");
                false
            }
        }
    }

    fn save_to(&mut self, path: PathBuf) -> std::io::Result<()> {
        let path = document_save::destination(&path)?;
        let expected = if self.path.as_deref() == Some(path.as_path()) {
            self.revision.clone()
        } else {
            Revision::at(&path)?
        };
        let _writer = document_save::lock(&path)?;
        document_save::verify(&path, expected.as_ref())?;
        let encoded = cad_sch::encode(&self.design);
        document_save::verify(&path, expected.as_ref())?;
        crate::recovery::replace_file(&path, encoded.as_bytes())?;
        self.revision = Revision::at(&path).ok().flatten();
        self.saved = self.design.clone();
        self.references_repaired = false;
        self.status = format!("Saved {}", path.display());
        self.path = Some(path);
        Ok(())
    }

    fn export_netlist_csv(&mut self, scene: Option<&Path>) {
        let mut dialog = rfd::FileDialog::new().add_filter("CSV netlist", &["csv"]);
        if let Some(path) = self.path.as_deref().or(scene) {
            if let Some(folder) = path.parent() { dialog = dialog.set_directory(folder); }
            if let Some(stem) = path.file_stem() {
                dialog = dialog.set_file_name(format!("{}-netlist.csv", stem.to_string_lossy()));
            }
        }
        let Some(mut path) = dialog.save_file() else { return; };
        if path.extension().is_none() { path.set_extension("csv"); }
        let result = std::fs::write(&path, cad_sch::netlist_csv(&self.design.netlist()));
        self.status = match result {
            Ok(()) => format!("Exported netlist to {}", path.display()),
            Err(error) => format!("Could not export netlist. {error}"),
        };
    }

    fn dirty(&self) -> bool {
        self.references_repaired || self.design != self.saved
    }

    pub(crate) fn confirm_close(&mut self, scene: Option<&Path>) -> bool {
        use rfd::{MessageButtons, MessageDialogResult};
        if !self.dirty() {
            return true;
        }
        let choice = rfd::MessageDialog::new()
            .set_title("Save changes to the schematic?")
            .set_description("The schematic could not be copied into the scene.")
            .set_buttons(MessageButtons::YesNoCancelCustom(
                "Save".into(),
                "Discard".into(),
                "Keep Editing".into(),
            ))
            .show();
        match choice {
            MessageDialogResult::No => return true,
            MessageDialogResult::Custom(ref label) if label == "Discard" => return true,
            MessageDialogResult::Yes => {}
            MessageDialogResult::Custom(ref label) if label == "Save" => {}
            _ => return false,
        }
        self.status.clear();
        let saved = self.save(scene, false);
        if !saved && !self.status.is_empty() {
            rfd::MessageDialog::new()
                .set_title("Couldn't save the schematic")
                .set_description(&self.status)
                .show();
        }
        saved
    }

    pub(crate) fn recovery_contents(&self) -> Option<String> {
        self.dirty().then(|| cad_sch::encode(&self.design))
    }

    fn can_open(&self) -> bool {
        self.design == Schematic::default()
            || rfd::MessageDialog::new()
                .set_title("Replace the schematic in this scene?")
                .set_description("The imported file takes the place of the schematic you have now.")
                .set_buttons(rfd::MessageButtons::OkCancel)
                .show()
                == rfd::MessageDialogResult::Ok
    }

    pub(crate) fn open(&mut self, scene: Option<&Path>) {
        if !self.can_open() {
            return;
        }
        let mut dialog = rfd::FileDialog::new().add_filter("Plonk schematic", &["cassch"]);
        if let Some(parent) = scene.and_then(Path::parent) {
            dialog = dialog.set_directory(parent);
        }
        if let Some(path) = dialog.pick_file() {
            self.use_file(path);
        }
    }

    fn erc_issue_button(&mut self, ui: &mut egui::Ui, issue: &cad_sch::Issue, busy: bool) {
        let text = if issue.rule == cad_sch::Rule::UnconnectedPin {
            egui::RichText::new(&issue.detail).weak()
        } else {
            egui::RichText::new(&issue.detail).color(AMBER)
        };
        if ui.add_enabled(
            !busy,
            egui::SelectableLabel::new(self.focused_issue.as_ref() == Some(issue), text),
        )
        .on_hover_text("Click to locate the reported pin on the sheet.")
        .on_disabled_hover_text("Finish or cancel the current wire, drag or Add part search first.")
        .clicked() {
            self.focused_issue = Some(issue.clone());
            self.focused_net_pin = None;
            self.locate_pending = true;
        }
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context, scene: Option<&Path>) -> Request {
        let mut request = Request::Nothing;
        egui::TopBottomPanel::top("schematic-tools").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Import…").on_hover_text("Bring in a .cassch schematic file").clicked() {
                    self.open(scene);
                }
                if ui.button("Export…").on_hover_text("Save the schematic on its own as a .cassch file. ⌘S saves it inside the scene.").clicked() {
                    self.save(scene, true);
                }
                if ui.button("Export netlist CSV…").clicked() {
                    self.export_netlist_csv(scene);
                }
                if ui
                    .add_enabled(!self.undo.is_empty(), egui::Button::new("Undo"))
                    .on_hover_text("⌘Z")
                    .clicked()
                {
                    self.undo();
                }
                if ui
                    .add_enabled(!self.redo.is_empty(), egui::Button::new("Redo"))
                    .on_hover_text("⇧⌘Z")
                    .clicked()
                {
                    self.redo();
                }
                ui.separator();
                if ui
                    .button(egui::RichText::new("+ Add part").strong())
                    .on_hover_text("Search every part by name, use or pin. Shortcut: A")
                    .clicked()
                {
                    let (at, screen) = self.view_centre;
                    self.open_quick(at, screen);
                }
                ui.separator();
                for (tool, name) in [
                    (Tool::Inspect, "Select"),
                    (Tool::Pan, "Pan"),
                    (Tool::Place, "Place"),
                    (Tool::Wire, "Wire"),
                    (Tool::Label, "Label"),
                    (Tool::Junction, "Junction"),
                ] {
                    let response = ui.selectable_value(&mut self.tool, tool, name);
                    let what = match tool {
                        Tool::Pan => "Drag with the left button to pan.",
                        Tool::Place => "Place the selected library part.",
                        Tool::Wire => "Click to start, click to bend, click a pin to finish.",
                        Tool::Label => "Click a pin or wire to name its net.",
                        Tool::Junction => "Click where wires cross to join them.",
                        Tool::Inspect => "Click a wire to trace its net. Drag a part to move it.",
                    };
                    let key = keys::label_for(Action::Use(tool)).unwrap_or_default();
                    let response = response.on_hover_text(format!("{what} Shortcut: {key}"));
                    if response.changed() {
                        self.wire = None;
                    }
                }
                ui.toggle_value(&mut self.repeat_placement, "Repeat placement")
                    .on_hover_text("Keep placing the same part after each click.");
                ui.separator();
                if ui.button("−").on_hover_text("Zoom out").clicked() {
                    zoom_at(&mut self.zoom, &mut self.pan, 1. / 1.25, Vec2::ZERO);
                }
                if ui.button("+").on_hover_text("Zoom in").clicked() {
                    zoom_at(&mut self.zoom, &mut self.pan, 1.25, Vec2::ZERO);
                }
                if ui.button("Fit").on_hover_text("Show the whole schematic. Shortcut: 0").clicked() {
                    self.fit_view();
                }
                ui.separator();
                let mut auto = self.design.auto_colour;
                if ui
                    .toggle_value(&mut auto, "Auto colours")
                    .on_hover_text("Ground grey, power red and orange, each signal its own colour. Colours you pick win. Shortcut: C")
                    .changed()
                {
                    self.set_auto_colour(auto);
                }
                ui.menu_button("Tidy", |ui| {
                    if ui.button("Spread out").on_hover_text("Roomy rows, connected parts side by side, wires redrawn.").clicked() {
                        self.tidy(cad_sch::Spacing::Spread);
                        ui.close_menu();
                    }
                    if ui.button("Compact").on_hover_text("Pack the parts close, wires redrawn.").clicked() {
                        self.tidy(cad_sch::Spacing::Compact);
                        ui.close_menu();
                    }
                });
                if ui.button("?").on_hover_text("Keyboard shortcuts").clicked() {
                    self.show_keys = !self.show_keys;
                }
                ui.separator();
                ui.toggle_value(&mut self.testing, "⚡ Test circuit")
                    .on_hover_text("Work out the voltage on every wire and check each part against its ratings. Shortcut: T");
                ui.separator();
                if ui
                    .button("Send to board →")
                    .on_hover_text("Put every part on the circuit board and wire up the pads.")
                    .clicked()
                {
                    request = Request::SendToBoard;
                }
                if ui
                    .button("Show in 3D")
                    .on_hover_text("Send to the board, then build it in the 3D Design view with every part at its real size.")
                    .clicked()
                {
                    request = Request::ShowIn3D;
                }
            });
        });
        let mut issues = self.design.erc();
        issues.extend(cad_sch::check_connector_power_ground(&self.design));
        if self.focused_issue.as_ref().is_some_and(|issue| !issues.contains(issue)) {
            self.focused_issue = None;
            self.locate_pending = false;
        }
        egui::SidePanel::right("schematic-library")
            .resizable(true)
            .default_width(300.)
            .width_range(240.0..=560.)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().id_source("schematic-side").show(ui, |ui| {
                    crate::units::section_header(ui, "Schematic");
                    ui.weak(
                        self.path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map_or("Untitled schematic".into(), |p| {
                                p.to_string_lossy().into_owned()
                            }),
                    );
                    if self.dirty() {
                        ui.weak("Unsaved edits");
                    }
                    if ui
                        .add_sized(
                            [ui.available_width(), 30.],
                            egui::Button::new(egui::RichText::new("+ Add part    (A)").strong()),
                        )
                        .clicked()
                    {
                        let (at, screen) = self.view_centre;
                        self.open_quick(at, screen);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.shelf, Shelf::Library, "Library");
                        let count = self
                            .design
                            .symbols
                            .iter()
                            .filter(|s| !cad_sch::rail(&s.part))
                            .count();
                        ui.selectable_value(&mut self.shelf, Shelf::Parts, format!("Parts list ({count})"));
                        ui.selectable_value(&mut self.shelf, Shelf::Nets, "Nets");
                    });
                    // Reuse the netlist between the Nets shelf, the selected
                    // part card and focus validation; unrelated frames don't
                    // incur another connectivity pass.
                    let mut nets = None;
                    match self.shelf {
                        Shelf::Parts => self.parts_list_panel(ui),
                        Shelf::Nets => {
                            nets = Some(self.design.netlist());
                            self.nets_panel(ui, nets.as_ref().unwrap());
                        }
                        Shelf::Library => {
                            if picker(ui, "schematic", &mut self.search, &["GND", "VCC", "3V3"], &mut self.placing) {
                                self.tool = Tool::Place;
                                self.wire = None;
                            }
                        }
                    }
                    if self.tool == Tool::Label {
                        ui.label("Net label");
                        ui.text_edit_singleline(&mut self.label);
                    }
                    ui.separator();
                    self.selection_card(ui, &mut nets);
                    if let Some(pin) = &self.focused_net_pin {
                        let current = nets.get_or_insert_with(|| self.design.netlist());
                        if !pin.still_connected(current) {
                            self.focused_net_pin = None;
                            self.locate_pending = false;
                        }
                    }
                    ui.separator();
                    self.divider_helper(ui);
                    if self.testing {
                        ui.separator();
                        self.test_panel(ui);
                    }
                    ui.separator();
                    // Unwired pins are normal while drawing: keep one
                    // summary per part, expandable to locate each actual pin.
                    let mut unwired = std::collections::BTreeMap::<&str, Vec<&cad_sch::Issue>>::new();
                    let mut problems = Vec::new();
                    for issue in &issues {
                        if issue.rule == cad_sch::Rule::UnconnectedPin {
                            let part = issue.detail.split(' ').next().unwrap_or("");
                            unwired.entry(part).or_default().push(issue);
                        } else {
                            problems.push(issue);
                        }
                    }
                    ui.strong(format!("Electrical checks · {}", problems.len()));
                    if !issues.is_empty() {
                        ui.weak("Click a check to locate its pin.");
                    }
                    let busy = self.wire.is_some() || self.drag.is_some() || self.quick.is_some();
                    egui::ScrollArea::vertical().id_source("erc").max_height(200.).show(ui, |ui| {
                        for issue in problems {
                            self.erc_issue_button(ui, issue, busy);
                        }
                        for (part, pins) in &unwired {
                            let n = pins.len();
                            egui::CollapsingHeader::new(egui::RichText::new(format!(
                                "{part}: {n} pin{} not wired yet",
                                if n == 1 { "" } else { "s" }
                            )).weak())
                            .id_source(("erc-unwired", part))
                            .show(ui, |ui| {
                                for issue in pins {
                                    self.erc_issue_button(ui, issue, busy);
                                }
                            });
                        }
                    });
                });
            });
        egui::TopBottomPanel::bottom("schematic-status").show(ctx, |ui| {
            ui.label(if self.tool == Tool::Pan && self.status.is_empty() {
                "Drag to pan. Scroll or pinch to zoom."
            } else if self.testing && self.status.is_empty() {
                "Testing: blue tags are voltages. Click a button symbol to press it."
            } else if self.status.is_empty() {
                match self.tool {
                    Tool::Pan => "Drag to pan. Scroll or pinch to zoom.",
                    Tool::Place if self.repeat_placement => "Click to place copies of the selected symbol.",
                    Tool::Place => "Click once to place the selected symbol.",
                    Tool::Wire if self.wire.is_some() => "Click to bend · Space swaps the corner · ⌫ takes back a bend · Enter, double-click or a pin finishes · Esc cancels",
                    Tool::Wire => "Click to start a wire (or drag from pin to pin). Press ? for all shortcuts.",
                    Tool::Label => "Click a pin or a wire to assign the label.",
                    Tool::Junction => "Click a wire crossing to connect it.",
                    Tool::Inspect => "A adds a part · W draws a wire · drag to move · R turns · F flips · ⌫ deletes · ? shows every key",
                }
            } else {
                &self.status
            }).on_hover_text("Right- or middle-drag to pan in any tool. Scroll or pinch to zoom.");
        });
        egui::CentralPanel::default().show(ctx, |ui| self.canvas(ui, &issues));
        self.keys_window(ctx);
        request
    }

    /// Check a two-resistor divider and show nearby E12 pairs.
    fn divider_helper(&mut self, ui: &mut egui::Ui) {
        use cad_sch::led;
        ui.strong("Voltage divider");
        ui.weak("Rtop from supply, Rbottom to ground");
        egui::Grid::new("divider-helper").num_columns(2).show(ui, |ui| {
            ui.label("Supply");
            ui.add(egui::DragValue::new(&mut self.divider_supply).speed(0.1).clamp_range(0.01..=60.0).suffix(" V"));
            ui.end_row();
            ui.label("Target output");
            ui.add(egui::DragValue::new(&mut self.divider_target).speed(0.1).clamp_range(0.0..=60.0).suffix(" V"));
            ui.end_row();
            ui.label("Rtop");
            ui.add(egui::DragValue::new(&mut self.divider_top).speed(100.0).clamp_range(1.0..=10_000_000.0).suffix(" Ω"));
            ui.end_row();
            ui.label("Rbottom");
            ui.add(egui::DragValue::new(&mut self.divider_bottom).speed(100.0).clamp_range(1.0..=10_000_000.0).suffix(" Ω"));
            ui.end_row();
        });
        match led::divider_output(self.divider_supply, self.divider_top, self.divider_bottom) {
            Some(output) => ui.label(format!("Calculated output: {output:.3} V")),
            None => ui.colored_label(Color32::from_rgb(240, 170, 90), "Enter positive resistor values and a finite supply."),
        };
        match led::divider_picks(self.divider_supply, self.divider_target, 3) {
            Err(message) => { ui.colored_label(Color32::from_rgb(240, 170, 90), message); }
            Ok(picks) => {
                for (index, pick) in picks.iter().enumerate() {
                    ui.label(format!(
                        "{}{}: {} / {} → {:.3} V",
                        if index == 0 { "Closest · " } else { "" },
                        index + 1,
                        led::ohms_text(pick.top_ohms),
                        led::ohms_text(pick.bottom_ohms),
                        pick.output_v
                    ));
                }
                ui.weak("E12 picks; unloaded output, before circuit load.");
            }
        }
    }

    /// Lay the symbols out neatly and redraw the wires, as one undo step.
    pub(crate) fn tidy(&mut self, spacing: cad_sch::Spacing) {
        let before = self.design.clone();
        match self.design.tidy(spacing) {
            Ok(_) if self.design == before => self.status = "Already tidy.".into(),
            Ok(moved) => {
                self.remember(before);
                self.clear_selection();
                self.fit_view();
                self.status = format!("Tidied {moved} parts. Every connection is the same. Undo puts them back.");
            }
            Err(error) => self.status = error,
        }
    }

    fn set_auto_colour(&mut self, on: bool) {
        if self.design.auto_colour != on {
            self.checkpoint();
            self.design.auto_colour = on;
            self.status = if on {
                "Auto colours on: ground grey, power red and orange, signals each their own colour.".into()
            } else {
                "Auto colours off. Colours you picked stay.".into()
            };
        }
    }

    /// The cheat sheet, built from the same table the keys run from.
    fn keys_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_keys;
        egui::Window::new("Keyboard shortcuts")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.screen_rect().center() - Vec2::new(180., 200.))
            .show(ctx, |ui| {
                let section = |ui: &mut egui::Ui, id: &str, rows: &mut dyn Iterator<Item = (&str, &str)>| {
                    egui::Grid::new(id).num_columns(2).spacing([18., 4.]).show(ui, |ui| {
                        for (key, what) in rows {
                            ui.monospace(egui::RichText::new(key).strong());
                            ui.label(what);
                            ui.end_row();
                        }
                    });
                };
                ui.strong("On the sheet");
                section(
                    ui,
                    "keys-sheet",
                    &mut keys::SHORTCUTS
                        .iter()
                        .filter(|k| !k.label.is_empty())
                        .map(|k| (k.label, k.what)),
                );
                ui.add_space(6.);
                ui.strong("While drawing a wire");
                section(ui, "keys-wire", &mut keys::WIRE_KEYS.iter().copied());
                ui.add_space(6.);
                ui.strong("Menu");
                section(ui, "keys-menu", &mut keys::MENU_KEYS.iter().copied());
            });
        self.show_keys = open;
    }

    /// Run one shortcut. `pointer` is where the mouse is on the sheet.
    fn run(&mut self, action: Action, shift: bool, pointer: (Point, Pos2)) {
        match action {
            Action::AddPart => self.open_quick(pointer.0, pointer.1),
            Action::Use(tool) => {
                self.tool = tool;
                self.wire = None;
                self.status.clear();
            }
            Action::Delete => self.delete_selected(),
            Action::Turn => self.turn_selected(false),
            Action::Flip => self.turn_selected(true),
            Action::Nudge(dx, dy) => {
                let step = if shift { 5 } else { 1 };
                if let Some(i) = self.selected.filter(|&i| i < self.design.symbols.len()) {
                    let before = self.design.clone();
                    match self.design.move_symbol_preserving(i, [dx * step, dy * step]) {
                        Ok(()) => {
                            if self.design != before { self.remember(before); }
                            self.status.clear();
                        }
                        Err(error) => self.status = error,
                    }
                } else {
                    // Nothing selected: the arrows pan the sheet instead.
                    self.pan += Vec2::new(-dx as f32, dy as f32) * 40. * step as f32;
                }
            }
            Action::Test => self.testing = !self.testing,
            Action::AutoColour => self.set_auto_colour(!self.design.auto_colour),
            Action::ZoomIn => zoom_at(&mut self.zoom, &mut self.pan, 1.25, Vec2::ZERO),
            Action::ZoomOut => zoom_at(&mut self.zoom, &mut self.pan, 1. / 1.25, Vec2::ZERO),
            Action::Fit => self.fit_view(),
            Action::Help => self.show_keys = !self.show_keys,
            Action::Escape => {
                if self.show_keys {
                    self.show_keys = false;
                } else if self.testing && self.multimeter.picking.is_some() {
                    self.multimeter.picking = None;
                } else if self.wire.take().is_some() {
                    self.status = "Wire cancelled.".into();
                } else if matches!(self.tool, Tool::Place | Tool::Pan | Tool::Label | Tool::Junction | Tool::Wire) {
                    self.tool = Tool::Inspect;
                } else {
                    self.clear_selection();
                }
            }
        }
    }

    /// Commit the wire being drawn, if it goes anywhere.
    fn finish_wire(&mut self) {
        let Some(path) = self.wire.take() else {
            return;
        };
        if path.points.len() < 2 {
            return;
        }
        let before = self.design.clone();
        match self.design.add_path(&path.points) {
            Ok(()) => {
                self.remember(before);
                self.status = match path.bends() {
                    0 | 1 => "Wire added.".into(),
                    n => format!("Wire added with {n} clicks."),
                };
            }
            Err(error) => self.status = error,
        }
    }

    /// Keys for the wire being drawn. They come before the usual shortcuts,
    /// so ⌫ takes back a bend instead of deleting a part.
    fn wire_keys(&mut self, input: &mut egui::InputState) {
        let Some(path) = self.wire.as_mut() else {
            return;
        };
        if keys::take(input, egui::Key::Space).is_some() {
            path.vertical_first = !path.vertical_first;
        }
        let back = keys::take(input, egui::Key::Backspace).is_some()
            || keys::take(input, egui::Key::Delete).is_some();
        if back && !path.back() {
            self.wire = None;
            self.status = "Wire cancelled.".into();
            return;
        }
        if keys::take(input, egui::Key::Enter).is_some() {
            self.finish_wire();
        }
    }

    /// Run the circuit test again if the design or the held buttons changed.
    fn retest(&mut self) -> bool {
        let fresh = self
            .test
            .as_ref()
            .is_some_and(|t| t.design == self.design && t.pressed == self.pressed);
        if fresh {
            return false;
        }
        let result = sim::test(&self.design, &self.pressed);
        let mut marks = Vec::new();
        if let Ok(report) = &result {
            for (name, members) in self.design.netlist().nets {
                let Some(volts) = report.volts.get(&name) else {
                    continue;
                };
                if let Some((reference, number)) = members.first() {
                    if let Some(at) = self.pin_point(reference, number) {
                        marks.push((at, *volts));
                    }
                }
            }
        }
        self.test = Some(Tested {
            design: self.design.clone(),
            pressed: self.pressed.clone(),
            result,
            marks,
        });
        true
    }

    fn pin_point(&self, reference: &str, number: &str) -> Option<Point> {
        let symbol = self.design.symbols.iter().find(|s| s.reference == reference)?;
        let pin = symbol.pins().into_iter().find(|p| p.number == number)?;
        Some(symbol.pin_at(&pin))
    }

    fn test_panel(&mut self, ui: &mut egui::Ui) {
        let buttons: Vec<String> = self
            .design
            .symbols
            .iter()
            .filter(|s| s.part == "Button_6mm")
            .map(|s| s.reference.clone())
            .collect();
        self.pressed.retain(|r| buttons.contains(r));
        ui.strong("Circuit test");
        let setup = crate::sim_setup::circuit(&self.design);
        if let Some(crate::sim_setup::Fix::SetPartValue(reference, value)) =
            crate::sim_setup::show(ui, &setup)
        {
            if let Some(symbol) = self.design.symbols.iter_mut().find(|s| s.reference == reference) {
                symbol.value = value;
            }
        }
        crate::sim_trust::assumes_line(ui, crate::sim_trust::Sim::Circuit);
        ui.weak("Simplified DC estimates only. No timing or firmware validation.");
        for b in buttons {
            let mut held = self.pressed.contains(&b);
            if ui.checkbox(&mut held, format!("Hold {b} down")).changed() {
                if held {
                    self.pressed.insert(b);
                } else {
                    self.pressed.remove(&b);
                }
            }
        }
        self.retest();
        let Some(test) = &self.test else {
            return;
        };
        ui.separator();
        ui.strong("Multimeter");
        ui.horizontal(|ui| {
            for (lead, label) in [(Lead::Red, "Red probe"), (Lead::Black, "Black probe")] {
                if ui.selectable_label(self.multimeter.picking == Some(lead), label).clicked() {
                    self.multimeter.picking = if self.multimeter.picking == Some(lead) {
                        None
                    } else {
                        Some(lead)
                    };
                }
            }
            if ui.button("Clear probes").clicked() {
                self.multimeter = Multimeter::default();
            }
        });
        if let Some(lead) = self.multimeter.picking {
            ui.weak(match lead {
                Lead::Red => "Click a pin for the red probe.",
                Lead::Black => "Click a pin for the black probe.",
            });
        }
        for (pin, label) in self.multimeter.pins.iter().zip(["Red", "Black"]) {
            if let Some((reference, number)) = pin {
                ui.weak(format!("{label} on {reference} pin {number}"));
            }
        }
        let voltage = test.result.as_ref().ok().and_then(|report| self.multimeter.voltage(report));
        ui.strong(voltage.map_or_else(|| "No reading".into(), sim::volts_text));
        ui.separator();
        match &test.result {
            Err(error) => {
                ui.colored_label(RED, error);
            }
            Ok(report) => {
                let bad = report.findings.iter().filter(|f| f.level == Level::Bad).count();
                let warn = report.findings.iter().filter(|f| f.level == Level::Warn).count();
                let (colour, headline) = match report.worst() {
                    Level::Bad => (
                        RED,
                        format!("✕ {bad} problem{}", if bad == 1 { "" } else { "s" }),
                    ),
                    Level::Warn => (
                        AMBER,
                        format!("⚠ {warn} thing{} to look at", if warn == 1 { "" } else { "s" }),
                    ),
                    _ if report.parts.is_empty() => (INK, "No modeled component results".into()),
                    _ if !report.has_supply => (AMBER, "No modeled supply".into()),
                    Level::Note => (INK, "No ratings warnings in modeled results · see notes".into()),
                    Level::Good => (MINT, "No ratings warnings in modeled results".into()),
                };
                ui.colored_label(colour, egui::RichText::new(headline).strong());
                let supply = sim::supply_amps(&self.design, report);
                let nominal = self.design.symbols.iter().find_map(|s| {
                    matches!(s.part.as_str(), "USB_C_Power" | "BarrelJack" | "JST_PH_2" | "TerminalBlock_2" | "LRS-200-12")
                        .then(|| sim::parse_volts(&s.value))
                        .flatten()
                });
                ui.horizontal(|ui| {
                    ui.label(format!("Supply current: {}", sim::amps_text(supply)));
                    ui.label("Internal resistance");
                    ui.add(
                        egui::DragValue::new(&mut self.battery_internal_ohms)
                            .clamp_range(0.0..=100.0)
                            .speed(0.01)
                            .suffix(" Ω"),
                    );
                });
                if let Some(nominal) = nominal {
                    let loaded = sim::voltage_after_sag(nominal, supply, self.battery_internal_ohms);
                    ui.label(format!(
                        "Voltage sag: {} · estimated loaded voltage: {}",
                        sim::volts_text(nominal - loaded),
                        sim::volts_text(loaded)
                    ));
                } else {
                    ui.weak("Set the supply symbol's voltage to see estimated loaded voltage");
                }
                ui.horizontal(|ui| {
                    ui.label("Battery");
                    ui.add(
                        egui::DragValue::new(&mut self.battery_mah)
                            .clamp_range(1.0..=1_000_000.0)
                            .suffix(" mAh"),
                    );
                    ui.label("On");
                    ui.add(
                        egui::DragValue::new(&mut self.duty_percent)
                            .clamp_range(0.0..=100.0)
                            .suffix(" %"),
                    );
                });
                ui.label(sim::battery_life(supply, self.battery_mah, self.duty_percent));
                ui.separator();
                ui.strong("Battery pack sizer");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.pack_cell_v).speed(0.1).clamp_range(0.0..=1000.0).suffix(" V/cell"));
                    ui.add(egui::DragValue::new(&mut self.pack_cell_mah).speed(10.0).clamp_range(0.0..=1_000_000.0).suffix(" mAh/cell"));
                });
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.pack_series).clamp_range(0..=1000).prefix("S "));
                    ui.add(egui::DragValue::new(&mut self.pack_parallel).clamp_range(0..=1000).prefix("P "));
                });
                if let Some((v, ah, wh)) = crate::board_editor::battery_pack_size(self.pack_cell_v, self.pack_cell_mah, self.pack_series, self.pack_parallel) {
                    ui.label(format!("{v:.2} V · {ah:.2} Ah · {wh:.2} Wh (nominal)"));
                } else {
                    ui.weak("Series and parallel counts must be above zero.");
                }
                ui.separator();
                ui.strong("RC step response");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.rc_resistance_ohms)
                        .speed(100.)
                        .clamp_range(0.001..=1e12)
                        .suffix(" Ω"));
                    ui.label("×");
                    ui.add(egui::DragValue::new(&mut self.rc_capacitance_farads)
                        .speed(1e-9)
                        .clamp_range(1e-15..=1.)
                        .suffix(" F"));
                });
                match sim::rc_step_response(self.rc_resistance_ohms, self.rc_capacitance_farads) {
                    Ok(response) => ui.label(format!(
                        "τ {} · to 1% {}",
                        compact_seconds(response.time_constant_seconds),
                        compact_seconds(response.settling_seconds),
                    )),
                    Err(error) => ui.colored_label(AMBER, error),
                };
                for load in sim::net_loads(&self.design, report) {
                    let mut line = format!("{} load: {}", load.net, sim::amps_text(load.amps));
                    if let Some(max) = load.supply_rating_amps {
                        line.push_str(&format!(" / {} supply rating", sim::amps_text(max)));
                        if load.amps > max {
                            ui.colored_label(RED, format!("⚠ {line} (over rating)"));
                            continue;
                        }
                    }
                    if !load.unrated_parts.is_empty() {
                        line.push_str(&format!(" · current rating unknown for {}", load.unrated_parts.join(", ")));
                    }
                    ui.weak(line);
                }
                ui.horizontal(|ui| {
                    ui.label("Lead pair");
                    ui.add(egui::DragValue::new(&mut self.lead_length_m).speed(0.1).suffix(" m one way"));
                    ui.add(egui::DragValue::new(&mut self.lead_area_mm2).speed(0.1).suffix(" mm²"));
                });
                match sim::copper_lead_drop(supply, self.lead_length_m, self.lead_area_mm2) {
                    Some((ohms, drop)) => ui.label(format!("Copper lead drop: {:.0} mV at {} ({:.3} Ω round trip)", drop * 1000., sim::amps_text(supply), ohms)),
                    None => ui.label("Enter positive lead length and wire area to estimate voltage drop."),
                };
                egui::ScrollArea::vertical()
                    .id_source("circuit-test")
                    .max_height(260.)
                    .show(ui, |ui| {
                        for f in &report.findings {
                            ui.colored_label(level_colour(f.level), &f.text);
                        }
                        if !report.parts.is_empty() {
                            ui.add_space(4.);
                            egui::Grid::new("test-parts").striped(true).show(ui, |ui| {
                                for part in &report.parts {
                                    ui.colored_label(level_colour(part.level), &part.reference);
                                    ui.label(&part.summary);
                                    ui.end_row();
                                }
                            });
                        }
                    });
            }
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui, issues: &[cad_sch::Issue]) {
        let (response, painter) = ui.allocate_painter(
            ui.available_size().max(Vec2::splat(2.)),
            Sense::click_and_drag(),
        );
        // Clicking the sheet takes the keyboard back from any text field, so
        // the shortcuts work again straight away.
        if response.clicked() || response.drag_started() {
            ui.memory_mut(|m| m.stop_text_input());
        }
        if self.tool == Tool::Pan && response.dragged_by(egui::PointerButton::Primary) {
            self.pan += ui.input(|i| i.pointer.delta());
        }
        let mut canvas = Canvas::with_min_scale(
            ui,
            &response,
            self.frame_bounds,
            &mut self.zoom,
            &mut self.pan,
            0.00001,
        );
        if std::mem::take(&mut self.locate_pending) {
            let at = self.focused_issue.as_ref().map(|issue| issue.at).or_else(|| {
                self.focused_net_pin.as_ref().and_then(|pin| self.pin_point(&pin.member.0, &pin.member.1))
            });
            if let Some(at) = at {
                canvas.centre_on(response.rect, at.map(f64::from), &mut self.pan);
            }
        }
        canvas.grid(&painter, response.rect);
        #[cfg(test)]
        {
            self.last_canvas = Some(canvas);
        }
        let raw = |p: Pos2| canvas.world(p).map(|x| x.round().clamp(-100_000., 100_000.) as i32);
        self.view_centre = (raw(response.rect.center()), response.rect.center());
        if let Some(p) = response.hover_pos() {
            self.last_cursor = Some((raw(p), p));
        }
        let typing = ui.ctx().wants_keyboard_input() || self.quick.is_some();
        if !typing {
            let pointer = response
                .hover_pos()
                .map(|p| (raw(p), p))
                .unwrap_or(self.view_centre);
            let actions = ui.input_mut(|input| {
                self.wire_keys(input);
                keys::pressed(input)
            });
            for (action, shift) in actions {
                self.run(action, shift, pointer);
            }
        }
        // Drag a part to move it; its wires follow.
        if self.tool == Tool::Inspect && !self.testing && response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(start) = ui.input(|i| i.pointer.press_origin()).map(raw) {
                if let Some(i) = self.design.symbol_at(start) {
                    self.drag = Some((i, start, self.design.clone()));
                    self.selected = Some(i);
                    self.selected_wire = None;
                }
            }
        }
        if let Some((i, start, before)) = &self.drag {
            if let Some(now) = response.interact_pointer_pos().map(raw) {
                let mut moved = before.clone();
                match moved.move_symbol_preserving(*i, [now[0] - start[0], now[1] - start[1]]) {
                    Ok(()) => {
                        self.design = moved;
                        self.status.clear();
                    }
                    Err(error) => {
                        // An invalid drop restores the start of this drag,
                        // rather than committing an earlier preview position.
                        self.design = before.clone();
                        self.status = error;
                    }
                }
            }
            if !response.dragged() {
                let (_, _, before) = self.drag.take().unwrap();
                if self.design != before {
                    self.remember(before);
                }
            }
        }
        let pin_near = |p: Pos2| {
            self.design
                .symbols
                .iter()
                .flat_map(|s| s.pins().into_iter().map(move |pin| (s, pin)))
                .map(|(s, pin)| {
                    let at = s.pin_at(&pin);
                    (s, pin.number, at, canvas.screen(at.map(f64::from)).distance(p))
                })
                .filter(|(_, _, _, d)| *d < 9.)
                .min_by(|a, b| a.3.total_cmp(&b.3))
        };
        let pointer = response.hover_pos().or_else(|| response.interact_pointer_pos());
        let pin = pointer.and_then(pin_near);
        let cursor = pointer.map(|p| pin.as_ref().map_or_else(|| raw(p), |&(_, _, at, _)| at));
        let picking = self.multimeter.picking.filter(|_| self.testing);
        if let Some(lead) = picking {
            if response.clicked() {
                if let Some((s, number, _, _)) = pin {
                    self.multimeter.pins[lead as usize] = Some((s.reference.clone(), number));
                    self.multimeter.picking = None;
                    ui.ctx().request_repaint();
                }
            }
        } else if self.tool == Tool::Wire
            && self.wire.is_none()
            && response.drag_started_by(egui::PointerButton::Primary)
        {
            if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
                let start = pin_near(p).map_or_else(|| raw(p), |(_, _, at, _)| at);
                self.wire = Some(WirePath::dragged_from(start));
            }
        }
        if let Some(at) = cursor.filter(|_| {
            picking.is_none() && self.tool != Tool::Pan
                && (response.clicked() || response.drag_stopped_by(egui::PointerButton::Primary))
        }) {
            match self.tool {
                Tool::Wire => {
                    let dragged = response.drag_stopped_by(egui::PointerButton::Primary);
                    match self.wire.as_mut() {
                        None => {
                            if response.clicked() {
                                self.wire = Some(WirePath::start(at));
                            }
                        }
                        // Pressed on a pin and let go on another: one wire, done.
                        Some(path) if dragged && path.dragging => {
                            path.dragging = false;
                            if at != path.last() {
                                path.extend(at);
                                self.finish_wire();
                            }
                        }
                        Some(path) => {
                            path.dragging = false;
                            let added = at != path.last();
                            if added {
                                path.extend(at);
                            }
                            let start = path.points[0];
                            let reached = added && at != start && self.design.connects_at(at);
                            // A double-click finishes only on the spot it was
                            // clicked; two quick clicks apart are two bends.
                            if reached || (!added && response.double_clicked()) {
                                self.finish_wire();
                            }
                        }
                    }
                }
                _ if self.testing
                    && response.clicked()
                    && self
                        .design
                        .symbol_at(at)
                        .is_some_and(|i| self.design.symbols[i].part == "Button_6mm") =>
                {
                    // While testing, clicking a button presses or releases it.
                    let i = self.design.symbol_at(at).unwrap();
                    let reference = self.design.symbols[i].reference.clone();
                    if !self.pressed.remove(&reference) {
                        self.pressed.insert(reference);
                    }
                }
                Tool::Place if response.clicked() => {
                    let before = self.design.clone();
                    match self.design.place(&self.placing, at) {
                        Ok(_) => {
                            let index = before.symbols.len();
                            self.remember(before);
                            self.status.clear();
                            if !self.repeat_placement {
                                self.tool = Tool::Inspect;
                                self.selected = Some(index);
                            }
                        }
                        Err(error) => self.status = error,
                    }
                }
                Tool::Label if response.clicked() && !self.label.trim().is_empty() => {
                    if self.design.unjoined_crossing_at(at) {
                        self.status = "Add a junction at the crossing before labeling it.".into();
                    } else {
                        let label = self.label.trim().to_owned();
                        if self.design.labels.get(&at) != Some(&label) {
                            self.checkpoint();
                            self.design.labels.insert(at, label);
                        }
                        self.status.clear();
                    }
                }
                Tool::Junction if response.clicked() => {
                    self.checkpoint();
                    if !self.design.junctions.insert(at) {
                        self.design.junctions.remove(&at);
                    }
                }
                Tool::Inspect if response.clicked() => {
                    self.selected = self.design.symbol_at(at);
                    self.selected_wire = match self.selected {
                        Some(_) => None,
                        None => self.design.wire_at(at),
                    };
                }
                _ => {}
            }
        }
        let pos = |at: Point| canvas.screen(at.map(f64::from));
        let hovered_pin = self.hover_pin.as_ref().and_then(|(i, number)| {
            let symbol = self.design.symbols.get(*i)?;
            let pin = symbol.pins().into_iter().find(|p| p.number == *number)?;
            Some(symbol.pin_at(&pin))
        });
        let trace = self
            .selected_wire
            .and_then(|i| self.design.wires.get(i))
            .map(|wire| wire[0])
            .or(hovered_pin)
            .map_or_else(BTreeSet::new, |at| self.design.trace_net(at));
        let paint = self.design.wire_paint();
        let crossings = self.design.crossings();
        let colour_of = |k: usize| paint.get(k).copied().and_then(Paint::colour).map_or(MINT, colour32);
        // The hop's size on screen: big enough to see, never past the grid.
        let hop = (canvas.screen([1., 0.]).x - canvas.screen([0., 0.]).x).clamp(2., 7.) * 0.8;
        for (k, wire) in self.design.wires.iter().enumerate() {
            let traced = trace.contains(&wire[0]);
            let highlight = Stroke::new(5.4, AMBER);
            let stroke = Stroke::new(1.8, colour_of(k));
            let hops: Vec<Pos2> = crossings.iter().filter(|c| c.over == k).map(|c| pos(c.at)).collect();
            let ends = wire.map(pos);
            if hops.is_empty() {
                if traced {
                    painter.line_segment(ends, highlight);
                }
                painter.line_segment(ends, stroke);
            } else {
                let path = bridged(ends[0], ends[1], hops, hop);
                if traced {
                    painter.add(egui::Shape::line(path.clone(), highlight));
                }
                painter.add(egui::Shape::line(path, stroke));
            }
        }
        if let Some(path) = &self.wire {
            let points: Vec<Pos2> = path.preview(cursor).into_iter().map(pos).collect();
            painter.add(egui::Shape::line(points, Stroke::new(1.6, AMBER)));
            for &corner in &path.points {
                painter.circle_filled(pos(corner), 2.4, AMBER);
            }
        }
        for (&at, label) in &self.design.labels {
            let p = pos(at);
            let colour = if trace.contains(&at) { AMBER } else { MINT };
            painter.circle_filled(p, 2.7, colour);
            // Sized to the pin pitch (two grid steps), so labels on
            // neighbouring pins never touch.
            let font = egui::FontId::monospace((canvas.scale * 2. * 0.8).clamp(7., 12.));
            // The one wire that ends here, if any: the text goes the other
            // way, in line with it, clear of the part.
            let mut away = self
                .design
                .wires
                .iter()
                .filter_map(|w| {
                    let other = if w[0] == at { w[1] } else if w[1] == at { w[0] } else { return None };
                    Some([(at[0] - other[0]).signum(), (at[1] - other[1]).signum()])
                })
                .collect::<Vec<_>>();
            away.dedup();
            match away.as_slice() {
                [[dx, 0]] if *dx != 0 => {
                    let (anchor, shift) = if *dx > 0 {
                        (egui::Align2::LEFT_CENTER, 5.)
                    } else {
                        (egui::Align2::RIGHT_CENTER, -5.)
                    };
                    painter.text(p + Vec2::new(shift, 0.), anchor, label, font, colour);
                }
                [[0, dy]] if *dy != 0 => {
                    // Pins run along the top or bottom: stand the text up.
                    let galley = painter.layout_no_wrap(label.clone(), font, colour);
                    let size = galley.size();
                    let shape = if *dy > 0 {
                        // World up is screen up: text reads upwards.
                        egui::epaint::TextShape::new(Pos2::new(p.x - size.y / 2., p.y - 5.), galley, colour)
                            .with_angle(-std::f32::consts::FRAC_PI_2)
                    } else {
                        egui::epaint::TextShape::new(Pos2::new(p.x + size.y / 2., p.y + 5.), galley, colour)
                            .with_angle(std::f32::consts::FRAC_PI_2)
                    };
                    painter.add(shape);
                }
                _ => {
                    painter.text(p + Vec2::new(3., -3.), egui::Align2::LEFT_BOTTOM, label, font, colour);
                }
            }
        }
        for (i, s) in self.design.symbols.iter().enumerate() {
            paint_symbol(&painter, canvas, s, self.selected == Some(i));
        }
        for j in self.design.connection_dots() {
            let colour = if trace.contains(&j) {
                AMBER
            } else {
                self.design
                    .wires
                    .iter()
                    .position(|w| (0..2).all(|i| (w[0][i].min(w[1][i])..=w[0][i].max(w[1][i])).contains(&j[i])))
                    .map_or(MINT, colour_of)
            };
            painter.circle_filled(pos(j), 3.4, colour);
        }
        for marker in issues {
            let selected = self.focused_issue.as_ref() == Some(marker);
            painter.circle_stroke(
                pos(marker.at),
                if selected { 10. } else { 6. },
                Stroke::new(if selected { 2.5 } else { 1.25 }, AMBER),
            );
        }
        if let Some(at) = self.focused_net_pin.as_ref().and_then(|pin| self.pin_point(&pin.member.0, &pin.member.1)) {
            painter.circle_stroke(pos(at), 10., Stroke::new(2.5, MINT));
        }
        if !trace.is_empty() {
            for symbol in &self.design.symbols {
                for pin in symbol.pins() {
                    let at = symbol.pin_at(&pin);
                    if trace.contains(&at) {
                        painter.circle_stroke(pos(at), 6., Stroke::new(1.5, AMBER));
                    }
                }
            }
        }
        if let Some(at) = hovered_pin {
            painter.circle_stroke(pos(at), 9., Stroke::new(1., AMBER));
        }
        if self.testing {
            if self.retest() {
                ui.ctx().request_repaint();
            }
            self.paint_test(&painter, canvas);
        }
        self.quick_popup(ui.ctx());
    }

    /// Voltages on the nets, and each part's readout under it.
    fn paint_test(&self, painter: &Painter, canvas: Canvas) {
        for (pin, radius, colour) in [
            (&self.multimeter.pins[Lead::Red as usize], 7., RED),
            (&self.multimeter.pins[Lead::Black as usize], 10., Color32::BLACK),
        ] {
            if let Some((reference, number)) = pin {
                if let Some(at) = self.pin_point(reference, number) {
                    let at = canvas.screen(at.map(f64::from));
                    painter.circle_stroke(at, radius, Stroke::new(3.5, INK));
                    painter.circle_stroke(at, radius, Stroke::new(2., colour));
                }
            }
        }
        let Some(Tested {
            result: Ok(report),
            marks,
            ..
        }) = &self.test
        else {
            return;
        };
        let font = egui::FontId::monospace(10.);
        for &(at, volts) in marks {
            let p = canvas.screen(at.map(f64::from)) + Vec2::new(0., 9.);
            let text = sim::volts_text(volts);
            let galley = painter.layout_no_wrap(text, font.clone(), BG);
            let rect = Rect::from_center_size(p, galley.size() + Vec2::new(6., 2.));
            painter.rect_filled(rect, 3., Color32::from_rgb(120, 190, 255));
            painter.galley(rect.min + Vec2::new(3., 1.), galley, BG);
        }
        for s in &self.design.symbols {
            let Some(part) = report.part(&s.reference) else {
                continue;
            };
            let (lo, hi) = s.extent();
            let colour = level_colour(part.level);
            let middle = f64::from(lo[0] + hi[0]) / 2.;
            let below = canvas.screen([middle, f64::from(lo[1])]);
            painter.text(
                below + Vec2::new(0., 17.),
                egui::Align2::CENTER_TOP,
                &part.summary,
                egui::FontId::proportional(11.),
                colour,
            );
            if part.level >= Level::Warn {
                let rect = Rect::from_two_pos(
                    canvas.screen([f64::from(lo[0]), f64::from(hi[1])]),
                    canvas.screen([f64::from(hi[0]), f64::from(lo[1])]),
                );
                painter.rect_stroke(rect.expand(3.), 4., Stroke::new(2., colour));
            }
        }
    }
}

fn colour32(colour: WireColour) -> Color32 {
    let [r, g, b] = colour.rgb();
    Color32::from_rgb(r, g, b)
}

/// A wire from `a` to `b` (across the sheet) that hops over each point in
/// `hops` with a little half-circle bridge.
fn bridged(a: Pos2, b: Pos2, mut hops: Vec<Pos2>, radius: f32) -> Vec<Pos2> {
    let (a, b) = if a.x <= b.x { (a, b) } else { (b, a) };
    hops.sort_by(|p, q| p.x.total_cmp(&q.x));
    let mut points = vec![a];
    for hop in hops {
        // Leave room at the ends so a hop never runs past its wire.
        if hop.x - radius <= a.x || hop.x + radius >= b.x {
            continue;
        }
        const STEPS: usize = 8;
        for step in 0..=STEPS {
            let angle = std::f32::consts::PI * (1. - step as f32 / STEPS as f32);
            points.push(Pos2::new(hop.x + radius * angle.cos(), a.y - radius * angle.sin()));
        }
    }
    points.push(b);
    points
}

/// A row of small colour swatches, one per band.
fn swatches(ui: &mut egui::Ui, bands: &[cad_sch::bands::Colour]) {
    ui.horizontal(|ui| {
        for colour in bands {
            let (rect, response) = ui.allocate_exact_size(Vec2::new(18., 18.), Sense::hover());
            let [r, g, b] = colour.rgb();
            ui.painter().rect_filled(rect, 3., Color32::from_rgb(r, g, b));
            ui.painter().rect_stroke(rect, 3., Stroke::new(1., Color32::from_gray(110)));
            response.on_hover_text(colour.name());
        }
    });
}

fn paint_symbol(p: &Painter, canvas: Canvas, s: &Symbol, selected: bool) {
    // Draw in the symbol's own frame (pins left and right), turned and flipped
    // the way it sits on the sheet.
    let xy = |x: f64, y: f64| {
        let mut q = [if s.mirrored { -x } else { x }, y];
        for _ in 0..s.rotation % 4 {
            q = [-q[1], q[0]];
        }
        canvas.screen([f64::from(s.at[0]) + q[0], f64::from(s.at[1]) + q[1]])
    };
    let point = |x: i32, y: i32| xy(f64::from(x), f64::from(y));
    let pins = s.local_pins();
    let sideways = s.rotation % 2 == 1;
    let theme = if selected { AMBER } else { INK };
    if matches!(s.part.as_str(), "GND" | "VCC" | "3V3") {
        p.line_segment([point(0, 0), point(0, 1)], Stroke::new(1.4, theme));
        if s.part == "GND" {
            p.line_segment([point(-1, 1), point(1, 1)], Stroke::new(1.4, theme));
        } else {
            p.line_segment([point(-1, 1), point(0, 2)], Stroke::new(1.4, theme));
            p.line_segment([point(0, 2), point(1, 1)], Stroke::new(1.4, theme));
        }
        p.text(
            point(0, 2),
            egui::Align2::CENTER_BOTTOM,
            &s.part,
            egui::FontId::monospace(12.),
            MINT,
        );
        p.circle_stroke(point(0, 0), 2.4, Stroke::new(1.2, theme));
        return;
    }
    let half = pins
        .iter()
        .map(|pin| pin.offset[1].abs())
        .max()
        .unwrap_or(0)
        + 1;
    let stroke = Stroke::new(1.4, theme);
    let fill = Color32::from_rgb(30, 47, 63);
    let lead = match s.part.as_str() {
        "R_0805" => {
            p.rect(
                Rect::from_two_pos(xy(-2., -0.6), xy(2., 0.6)),
                1.,
                fill,
                stroke,
            );
            2.
        }
        "C_0805" => {
            for x in [-0.55, 0.55] {
                p.line_segment([xy(x, -1.), xy(x, 1.)], stroke);
            }
            0.55
        }
        "LED_0805" => {
            p.add(egui::Shape::convex_polygon(
                vec![xy(1., 1.), xy(-1., 0.), xy(1., -1.)],
                fill,
                stroke,
            ));
            p.line_segment([xy(-1., -1.), xy(-1., 1.)], stroke);
            for x in [-0.4, 0.5] {
                let tip = xy(x - 0.6, 1.9);
                p.line_segment([xy(x, 1.25), tip], stroke);
                p.line_segment([tip, xy(x - 0.22, 1.8)], stroke);
            }
            // Pin 1 is the cathode. Keep this mark in the symbol's local
            // frame so it follows rotations and mirroring with the diode.
            p.text(
                canvas.screen([
                    f64::from(s.at[0] + led_cathode_marker(s).unwrap()[0]),
                    f64::from(s.at[1] + led_cathode_marker(s).unwrap()[1]),
                ]),
                egui::Align2::CENTER_CENTER,
                "−",
                egui::FontId::monospace(11.),
                MINT,
            );
            1.
        }
        _ => {
            p.rect(
                Rect::from_two_pos(point(-2, -half), point(2, half)),
                3.,
                fill,
                stroke,
            );
            2.
        }
    };
    let (lo, hi) = s.extent();
    let middle = f64::from(lo[0] + hi[0]) / 2.;
    if sideways {
        // Pins run up and down, so the names go beside the part.
        let right = canvas.screen([f64::from(hi[0]), f64::from(s.at[1])]) + Vec2::new(8., 0.);
        p.text(right, egui::Align2::LEFT_BOTTOM, &s.reference, egui::FontId::proportional(13.), theme);
        p.text(right + Vec2::new(0., 2.), egui::Align2::LEFT_TOP, &s.value, egui::FontId::proportional(11.), theme);
        if !s.purpose.is_empty() {
            p.text(right + Vec2::new(0., 16.), egui::Align2::LEFT_TOP, &s.purpose, egui::FontId::proportional(11.), PURPOSE);
        }
    } else {
    p.text(
        canvas.screen([middle, f64::from(hi[1])]) + Vec2::new(0., -4.),
        egui::Align2::CENTER_BOTTOM,
        &s.reference,
        egui::FontId::proportional(13.),
        theme,
    );
    p.text(
        canvas.screen([middle, f64::from(lo[1])]) + Vec2::new(0., 3.),
        egui::Align2::CENTER_TOP,
        &s.value,
        egui::FontId::proportional(11.),
        theme,
    );
    if !s.purpose.is_empty() {
        p.text(
            canvas.screen([middle, f64::from(lo[1])]) + Vec2::new(0., 17.),
            egui::Align2::CENTER_TOP,
            &s.purpose,
            egui::FontId::proportional(11.),
            PURPOSE,
        );
    }
    }
    for pin in pins {
        let [x, y] = pin.offset;
        let left = x < 0;
        p.line_segment(
            [
                point(x, y),
                xy(if left { -lead } else { lead }, f64::from(y)),
            ],
            Stroke::new(1.3, theme),
        );
        p.circle_stroke(point(x, y), 2.4, Stroke::new(1.3, theme));
        if canvas.scale >= 7. {
            let title = if pin.name.is_empty() {
                pin.number
            } else {
                format!("{} {}", pin.number, pin.name)
            };
            // Start at the body's edge and run outward along the lead, so
            // long names never cover the body.
            let edge = xy(if left { -2.3 } else { 2.3 }, f64::from(y));
            let out = xy(if left { -4. } else { 4. }, f64::from(y)) - edge;
            if sideways {
                // Up or down the lead, reading bottom to top.
                let galley = p.layout_no_wrap(title, egui::FontId::monospace(8.), theme);
                let size = galley.size();
                let y = if out.y < 0. { edge.y - 1. } else { edge.y + size.x + 1. };
                p.add(
                    egui::epaint::TextShape::new(Pos2::new(edge.x - size.y - 1., y), galley, theme)
                        .with_angle(-std::f32::consts::FRAC_PI_2),
                );
            } else {
                let (anchor, nudge) = if out.x < 0. {
                    (egui::Align2::RIGHT_BOTTOM, Vec2::new(-1., -2.))
                } else {
                    (egui::Align2::LEFT_BOTTOM, Vec2::new(1., -2.))
                };
                p.text(edge + nudge, anchor, title, egui::FontId::monospace(8.), theme);
            }
        }
    }
}

fn led_cathode_marker(symbol: &Symbol) -> Option<[i32; 2]> {
    matches!(symbol.part.as_str(), "LED_0805" | "LED_0603" | "LED_5mm")
        .then(|| symbol.orient([-3, 0]))
}

/// A schematic as the scene stores it: its `.cassch` lines. An emptied
/// schematic still writes its header line, so the scene keeps saying "my
/// schematic is empty" and an old `.cassch` next to it is not brought back.
pub(crate) fn scene_lines(design: &Schematic) -> Vec<String> {
    cad_sch::encode(design).lines().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use super::*;

    #[test]
    fn led_polarity_marker_stays_at_the_cathode_when_turned_or_flipped() {
        let mut symbol = cad_sch::Symbol::new("LED_0805", "D1", "LED red", [10, 20]);
        assert_eq!(led_cathode_marker(&symbol), Some([-3, 0]));
        symbol.rotation = 1;
        assert_eq!(led_cathode_marker(&symbol), Some([0, -3]));
        symbol.rotation = 0;
        symbol.mirrored = true;
        assert_eq!(led_cathode_marker(&symbol), Some([3, 0]));
        symbol.part = "R_0805".into();
        assert_eq!(led_cathode_marker(&symbol), None);
    }

    #[test]
    fn opening_a_repaired_schematic_reports_renames_and_needs_save() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Circuit.cassch");
        let text = "cassch 1\nsymbol R_0805 R? 0 0 10k\n";
        fs::write(&path, text).unwrap();
        let mut editor = Editor::default();
        editor.use_file(path.clone());
        assert_eq!(editor.status, "Schematic imported. Save the scene to keep it. Renamed references: R? → R1.");
        assert_eq!(editor.design.symbols[0].reference, "R1");
        assert!(editor.dirty());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);

        editor.save_to(path.clone()).unwrap();
        assert!(!editor.dirty());
        editor.use_file(path);
        assert_eq!(editor.status, "Schematic imported. Save the scene to keep it.");
        assert_eq!(editor.design.symbols[0].reference, "R1");
    }

    #[test]
    fn schematic_dirty_state_only_clears_after_a_successful_save() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Circuit.cassch");
        let mut editor = Editor::default();
        fs::write(&path, cad_sch::encode(&editor.design)).unwrap();
        let previous = fs::read(&path).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        assert!(!editor.dirty());
        editor.design.labels.insert([0, 0], "SIGNAL".into());
        assert!(editor.dirty());
        assert!(editor.save_to(path.clone()).is_err());
        assert!(editor.dirty());
        assert!(editor.recovery_contents().is_some());
        assert_eq!(fs::read(&path).unwrap(), previous);

        let new_path = scratch.path().join("New circuit.cassch");
        editor.save_to(new_path.clone()).unwrap();
        assert!(!editor.dirty());
        assert!(editor.path.as_ref().is_some_and(|p| p.ends_with("New circuit.cassch")), "an export remembers its file");
        assert_eq!(
            cad_sch::decode(&fs::read_to_string(new_path).unwrap()).unwrap(),
            editor.design
        );
    }

    #[test]
    fn an_external_schematic_save_does_not_clear_local_edits() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Shared.cassch");
        let mut first = Editor::default();
        first.save_to(path.clone()).unwrap();
        let mut other = Editor::default();
        other.use_file(path.clone());
        assert!(other.path.is_some());
        first.design.labels.insert([0, 0], "FIRST".into());
        first.save_to(path.clone()).unwrap();
        other.design.labels.insert([0, 0], "SECOND".into());
        let expected = fs::read(&path).unwrap();
        let local = other.design.clone();
        // A simultaneous writer must refuse to save without clearing edits.
        let writer = document_save::lock(&path).unwrap();
        assert_eq!(other.save_to(path.clone()).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert!(other.dirty());
        assert_eq!(other.design, local);
        assert_eq!(fs::read(&path).unwrap(), expected);
        drop(writer);

        // Under parallel tests, a transient lock can outlive close briefly
        // while another test spawns a process. Still require the exact stale
        // revision rejection once the lock is gone, never a successful save.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        loop {
            let error = other.save_to(path.clone()).unwrap_err();
            assert!(other.dirty());
            assert_eq!(other.design, local);
            assert_eq!(fs::read(&path).unwrap(), expected);
            if error.kind() == std::io::ErrorKind::WouldBlock {
                assert!(std::time::Instant::now() < deadline, "schematic writer lock did not release");
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }
            assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
            break;
        }
        assert_eq!(cad_sch::decode(&fs::read_to_string(path).unwrap()).unwrap(), first.design);
    }

    fn editor_frame(
        ctx: &egui::Context,
        editor: &mut Editor,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 3000.))),
                events,
                ..Default::default()
            },
            |ctx| { editor.show(ctx, None); },
        )
    }

    fn canvas_rect(output: &egui::FullOutput) -> Rect {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.fill == BG => Some(rect.rect),
            _ => None,
        }).unwrap()
    }

    fn primary_button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn click_canvas(ctx: &egui::Context, editor: &mut Editor, pos: Pos2) {
        editor_frame(ctx, editor, vec![egui::Event::PointerMoved(pos), primary_button(pos, true)]);
        editor_frame(ctx, editor, vec![primary_button(pos, false)]);
    }

    #[test]
    fn placing_once_returns_to_select_and_does_not_place_again() {
        let ctx = egui::Context::default();
        let mut editor = Editor { tool: Tool::Place, ..Editor::default() };
        editor_frame(&ctx, &mut editor, Vec::new());
        let rect = canvas_rect(&editor_frame(&ctx, &mut editor, Vec::new()));
        click_canvas(&ctx, &mut editor, rect.center());
        assert_eq!(editor.design.symbols.len(), 1);
        assert!(editor.tool == Tool::Inspect);
        click_canvas(&ctx, &mut editor, rect.center() + Vec2::new(100., 40.));
        assert_eq!(editor.design.symbols.len(), 1);
        assert_eq!(editor.undo.len(), 1);
    }

    fn toolbar_label(output: &egui::FullOutput, label: &str) -> Pos2 {
        fn find(shape: &egui::Shape, label: &str) -> Option<Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.pos + text.galley.size() / 2.)
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                _ => None,
            }
        }
        output.shapes.iter().find_map(|shape| find(&shape.shape, label)).unwrap()
    }

    #[test]
    fn resistor_colour_bands_show_and_set_the_value_in_one_undo_step() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor.design.place("R_0805", [0, 0]).unwrap();
        editor.design.symbols[0].value = "4k7".into();
        editor.selected = Some(0);
        // A tall screen so the whole side panel is on show.
        let tall = |ctx: &egui::Context, editor: &mut Editor, events: Vec<egui::Event>| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 3000.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    editor.show(ctx, None);
                },
            )
        };
        tall(&ctx, &mut editor, Vec::new());
        let output = tall(&ctx, &mut editor, Vec::new());
        let _ = toolbar_label(&output, "4-band: yellow violet red gold = 4.7 kΩ ±5%");
        let _ = toolbar_label(&output, "5-band: yellow violet black brown brown = 4.7 kΩ ±1%");
        // Brown black orange gold is 10 kΩ.
        let at = toolbar_label(&output, "Use this value");
        tall(&ctx, &mut editor, vec![egui::Event::PointerMoved(at)]);
        tall(&ctx, &mut editor, vec![primary_button(at, true)]);
        tall(&ctx, &mut editor, vec![primary_button(at, false)]);
        assert_eq!(editor.design.symbols[0].value, "10k");
        editor.undo();
        assert_eq!(editor.design.symbols[0].value, "4k7");
    }

    #[test]
    fn electrical_checks_locate_actual_pins_without_editing_the_sheet() {
        let ctx = egui::Context::default();
        let mut editor = Editor { shelf: Shelf::Parts, ..Editor::default() };
        editor.design.place("R_0805", [0, 0]).unwrap();
        editor.design.place("R_0805", [35, 20]).unwrap();
        let labelled = pin_of(&editor, 0, "1");
        editor.design.labels.insert(labelled, "LONELY".into());
        editor.saved = editor.design.clone();
        editor.fit_view();
        editor.zoom = 2.5;
        editor.pan = Vec2::new(120., -70.);
        editor.selected = Some(0);
        let before = editor.design.clone();
        let issues = before.erc();
        let warning = issues.iter().find(|i| i.rule == cad_sch::Rule::SinglePinNet).unwrap().clone();
        assert_eq!(warning.at, labelled);
        let mut pins: Vec<_> = issues.iter().filter(|i| {
            i.rule == cad_sch::Rule::UnconnectedPin && i.detail.starts_with("R2 pin ")
        }).cloned().collect();
        pins.sort_by_key(|i| i.detail.clone());
        assert_eq!(pins.len(), 2);
        assert_ne!(pins[0].at, pins[1].at);

        let frame = |editor: &mut Editor, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400., 1100.))),
                    events, ..Default::default()
                },
                |ctx| { editor.show(ctx, None); },
            )
        };
        let click = |editor: &mut Editor, label: &str| {
            let output = frame(editor, vec![]);
            let pos = toolbar_label(&output, label);
            frame(editor, vec![egui::Event::PointerMoved(pos), primary_button(pos, true)]);
            frame(editor, vec![primary_button(pos, false)])
        };
        fn marker(output: &egui::FullOutput) -> Option<Pos2> {
            fn find(shape: &egui::Shape) -> Option<Pos2> {
                match shape {
                    egui::Shape::Circle(c) if c.radius == 10. && c.stroke.color == AMBER => Some(c.center),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
                    _ => None,
                }
            }
            output.shapes.iter().find_map(|s| find(&s.shape))
        }
        frame(&mut editor, vec![]);
        let initial = frame(&mut editor, vec![]);
        assert!(marker(&initial).is_none());

        // Clicking a report during an active wire is disabled, and the
        // draft, selection, sheet and current tool stay intact.
        editor.tool = Tool::Wire;
        editor.wire = Some(WirePath::start(labelled));
        let busy = click(&mut editor, &warning.detail);
        assert!(marker(&busy).is_none());
        assert!(editor.wire.is_some() && editor.tool == Tool::Wire);
        assert_eq!(editor.design, before);
        assert_eq!(editor.selected, Some(0));
        editor.wire = None;

        // The Add part popup has its ordinary click-away behavior, but
        // clicking a check during the popup must not relocate the canvas.
        editor.open_quick([0, 0], Pos2::new(10., 100.));
        let pan = editor.pan;
        let busy = click(&mut editor, &warning.detail);
        assert!(marker(&busy).is_none() && editor.focused_issue.is_none());
        assert_eq!(editor.pan, pan);
        assert_eq!(editor.design, before);
        assert!(editor.undo.is_empty());
        editor.quick = None;
        editor.tool = Tool::Wire;

        let located = click(&mut editor, &warning.detail);
        assert_eq!(editor.focused_issue.as_ref(), Some(&warning));
        assert!(marker(&located).unwrap().distance(canvas_rect(&located).center()) < 0.01);
        assert!(on_screen(&editor, warning.at).distance(canvas_rect(&located).center()) < 0.01);
        assert_eq!(editor.zoom, 2.5);
        assert!(editor.tool == Tool::Wire && editor.wire.is_none());

        // The two unwired R2 pins remain grouped, but each is individually
        // reachable and centers its own known pin location.
        click(&mut editor, "R2: 2 pins not wired yet");
        for pin in &pins {
            let located = click(&mut editor, &pin.detail);
            assert_eq!(editor.focused_issue.as_ref(), Some(pin));
            assert!(marker(&located).unwrap().distance(canvas_rect(&located).center()) < 0.01);
            assert!(on_screen(&editor, pin.at).distance(canvas_rect(&located).center()) < 0.01);
            assert_eq!(editor.zoom, 2.5);
            assert_eq!(editor.selected, Some(0));
            assert!(editor.tool == Tool::Wire && editor.wire.is_none());
            assert_eq!(editor.design, before);
            assert!(editor.undo.is_empty() && editor.redo.is_empty() && !editor.dirty());
        }

        // Adding a label resolves the last unconnected-pin check. The
        // now-stale focus clears on recompute without changing the camera.
        let last = pins.last().unwrap();
        editor.design.labels.insert(last.at, "FIXED".into());
        let pan = editor.pan;
        let refreshed = frame(&mut editor, vec![]);
        assert!(editor.focused_issue.is_none() && marker(&refreshed).is_none());
        assert_eq!(editor.pan, pan);
    }

    fn net_fixture() -> Editor {
        let mut editor = Editor::default();
        for (part, at) in [
            ("ESP32_DevKitC", [0, 0]),
            ("R_0805", [40, 35]),
            ("R_0805", [80, 0]),
            ("R_0805", [110, 0]),
        ] {
            editor.design.place(part, at).unwrap();
        }
        let mcu = pin_of(&editor, 0, "25");
        assert_eq!(editor.design.symbols[0].pins().into_iter().find(|p| p.number == "25").unwrap().name, "IO21");
        let resistor = pin_of(&editor, 1, "1");
        editor.design.labels.insert(mcu, "PUMP_ENABLE".into());
        editor.design.labels.insert(resistor, "PUMP_ENABLE".into());
        editor.design.wire(pin_of(&editor, 2, "2"), pin_of(&editor, 3, "1"));
        editor
    }

    #[test]
    fn net_search_uses_actual_connected_members_and_distinguishes_name_collisions() {
        let mut editor = net_fixture();
        let nets = editor.design.netlist();
        assert_eq!(nets.nets.len(), 2);
        for query in ["pump_enable", "pUmP", "IO21", "u1 25", "R1", "u1 r1"] {
            let rows = net_rows(&editor.design, &nets, query);
            assert_eq!(rows.len(), 1, "query={query}");
            assert_eq!(rows[0].group.name, "PUMP_ENABLE");
            assert_eq!(rows[0].labels, ["R1 · pin 1", "U1 · pin 25 (IO21)"]);
        }
        assert!(net_rows(&editor.design, &nets, "IO36").is_empty(), "unconnected input is not a net");
        let auto = nets.nets.iter().find(|(name, _)| name.starts_with("N$")).unwrap().0.clone();
        let rows = net_rows(&editor.design, &nets, &auto.to_lowercase());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].labels, ["R2 · pin 2", "R3 · pin 1"]);
        // A real user label equal to a generated name is still a different
        // group; focus identity cannot confuse the two member sets.
        editor.design.labels.insert(pin_of(&editor, 1, "2"), auto.clone());
        let nets = editor.design.netlist();
        let rows = net_rows(&editor.design, &nets, &auto);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].group.name, rows[1].group.name);
        assert_ne!(rows[0].group, rows[1].group);
        let focus = NetPinFocus { group: rows[0].group.clone(), member: rows[0].group.members[0].clone() };
        assert!(focus.still_connected(&nets));
        let only_other = cad_pcb::Netlist { nets: vec![(rows[1].group.name.clone(), rows[1].group.members.clone())] };
        assert!(!focus.still_connected(&only_other));
    }

    #[test]
    fn nets_tab_search_and_peer_pin_click_locate_without_mutating_the_schematic() {
        let ctx = egui::Context::default();
        let mut editor = net_fixture();
        editor.design.labels.insert(pin_of(&editor, 1, "2"), "LONELY".into());
        let warning = editor.design.erc().into_iter().find(|i| i.rule == cad_sch::Rule::SinglePinNet).unwrap();
        editor.saved = editor.design.clone();
        editor.fit_view();
        editor.zoom = 2.;
        editor.selected = Some(0);
        let before = editor.design.clone();
        let frame = |editor: &mut Editor, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1500., 3000.))),
                    events, ..Default::default()
                },
                |ctx| { editor.show(ctx, None); },
            )
        };
        let click = |editor: &mut Editor, label: &str| {
            let pos = toolbar_label(&frame(editor, vec![]), label);
            frame(editor, vec![egui::Event::PointerMoved(pos), primary_button(pos, true)]);
            frame(editor, vec![primary_button(pos, false)])
        };
        fn ring(output: &egui::FullOutput) -> Option<Pos2> {
            fn find(shape: &egui::Shape) -> Option<Pos2> {
                match shape {
                    egui::Shape::Circle(c) if c.radius == 10. && c.stroke.color == MINT => Some(c.center),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
                    _ => None,
                }
            }
            output.shapes.iter().find_map(|s| find(&s.shape))
        }

        frame(&mut editor, vec![]);
        click(&mut editor, "Nets");
        assert_eq!(editor.shelf, Shelf::Nets);
        click(&mut editor, "Net, reference or pin name");
        frame(&mut editor, vec![egui::Event::Text("iO21".into())]);
        assert_eq!(editor.net_search, "iO21");
        click(&mut editor, "PUMP_ENABLE · 2 pins");
        // One whole matching net, including the peer that did not match
        // the search, must be reachable in the visible list.
        let pos = toolbar_label(&frame(&mut editor, vec![]), "R1 · pin 1");
        assert!(pos.x.is_finite());
        editor.tool = Tool::Wire;
        editor.wire = Some(WirePath::start(pin_of(&editor, 0, "25")));
        let blocked = click(&mut editor, "R1 · pin 1");
        assert!(ring(&blocked).is_none());
        assert!(editor.wire.is_some());
        assert_eq!(editor.design, before);
        editor.wire = None;

        let located = click(&mut editor, "R1 · pin 1");
        let focus = editor.focused_net_pin.as_ref().unwrap();
        assert_eq!(focus.member, ("R1".into(), "1".into()));
        assert_eq!(focus.group.name, "PUMP_ENABLE");
        assert!(ring(&located).unwrap().distance(canvas_rect(&located).center()) < 0.01);
        assert!(on_screen(&editor, pin_of(&editor, 1, "1")).distance(canvas_rect(&located).center()) < 0.01);
        assert_eq!(editor.zoom, 2.);
        assert!(editor.tool == Tool::Wire && editor.wire.is_none());
        assert_eq!(editor.selected, Some(0));
        assert!(!editor.dirty() && editor.undo.is_empty() && editor.redo.is_empty());
        assert_eq!(editor.design, before);

        // Only one explicit location can stay highlighted: the prior net
        // pin focus clears on clicking a real ERC warning, and vice versa.
        let checked = click(&mut editor, &warning.detail);
        assert!(editor.focused_net_pin.is_none() && ring(&checked).is_none());
        assert_eq!(editor.focused_issue.as_ref(), Some(&warning));
        let located = click(&mut editor, "R1 · pin 1");
        assert!(editor.focused_issue.is_none() && ring(&located).is_some());
        assert_eq!(editor.design, before);

        // Moving a terminal while keeping the same net makes its highlight
        // follow the new actual pin location, without recentering the view.
        editor.design.move_symbol_preserving(1, [8, 0]).unwrap();
        let pan = editor.pan;
        let shifted = frame(&mut editor, vec![]);
        assert_eq!(editor.pan, pan);
        assert!(ring(&shifted).unwrap().distance(on_screen(&editor, pin_of(&editor, 1, "1"))) < 0.01);
        // Rename the group: the old selected net/pin identity is now stale.
        for label in editor.design.labels.values_mut() {
            if label == "PUMP_ENABLE" { *label = "RENAMED".into(); }
        }
        let renamed = frame(&mut editor, vec![]);
        assert!(editor.focused_net_pin.is_none() && ring(&renamed).is_none());
        assert_eq!(editor.pan, pan);
    }

    #[test]
    fn circuit_test_does_not_claim_unsupported_devices_or_unpowered_parts_passed() {
        fn text_present(output: &egui::FullOutput, text: &str) -> bool {
            fn present(shape: &egui::Shape, text: &str) -> bool {
                match shape {
                    egui::Shape::Text(t) => t.galley.job.text.contains(text),
                    egui::Shape::Vec(shapes) => shapes.iter().any(|s| present(s, text)),
                    _ => false,
                }
            }
            output.shapes.iter().any(|s| present(&s.shape, text))
        }
        let ctx = egui::Context::default();
        let frame = |editor: &mut Editor| {
            ctx.run(
                egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1600., 3000.))), ..Default::default() },
                |ctx| { editor.show(ctx, None); },
            )
        };
        let mut editor = Editor { testing: true, shelf: Shelf::Parts, selected: Some(0), ..Editor::default() };
        for (part, x) in [("ESP32_DevKitC", 0), ("Pump_R385", 40), ("PinHeader_1x04", 80), ("Fuse_Inline", 120)] {
            editor.design.place(part, [x, 0]).unwrap();
        }
        for (number, label) in [("19", "5V"), ("20", "GND"), ("1", "3V3_BUS")] {
            editor.design.labels.insert(pin_of(&editor, 0, number), label.into());
        }
        frame(&mut editor);
        let output = frame(&mut editor);
        let report = editor.test.as_ref().unwrap().result.as_ref().unwrap();
        assert_eq!(report.worst(), Level::Note);
        assert!((report.volts["3V3_BUS"] - 3.3).abs() < 1e-6);
        assert!(report.part("M1").is_none() && report.part("F1").is_none());
        if text_present(&output, "Every part is within its ratings") {
            println!("Circuit panel declares every part within ratings while Pump and Fuse have no PartResult: {:?}", report.parts);
        }
        assert!(!text_present(&output, "Every part is within its ratings"), "partial simulation cannot claim an entire circuit passed");
        assert!(text_present(&output, "No ratings warnings in modeled results"));
        assert!(text_present(&output, "Simplified DC estimates"));
        assert!(text_present(&output, "GPIO and firmware"));
        assert!(report.part("U1").unwrap().summary.starts_with("power model"));
        assert!(report.findings.iter().any(|f| f.reference == "M1" && f.text.contains("isn't simulated")));
        assert!(report.findings.iter().any(|f| f.reference == "F1" && f.text.contains("tripping")));
        assert!(report.findings.iter().any(|f| f.reference == "J1" && f.text.contains("isn't simulated")));

        // A resistor with no supply must not claim a safe operating point.
        editor = Editor { testing: true, shelf: Shelf::Parts, ..Editor::default() };
        editor.design.place("R_0805", [0, 0]).unwrap();
        editor.design.symbols[0].value = "1k".into();
        frame(&mut editor);
        let output = frame(&mut editor);
        assert!(text_present(&output, "No modeled supply"));
        assert!(!text_present(&output, "Every part is within its ratings"));
        assert!(text_present(&output, "Nothing powers this circuit"));

        editor = Editor { testing: true, shelf: Shelf::Parts, ..Editor::default() };
        editor.design.place("Pump_R385", [0, 0]).unwrap();
        frame(&mut editor);
        let output = frame(&mut editor);
        assert!(text_present(&output, "No modeled component results"));
        assert!(!text_present(&output, "Every part is within its ratings"));
    }

    #[test]
    fn repeat_placement_is_opt_in_and_can_be_turned_off() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor_frame(&ctx, &mut editor, Vec::new());
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        let rect = canvas_rect(&output);
        let repeat = toolbar_label(&output, "Repeat placement");
        click_canvas(&ctx, &mut editor, rect.center());
        assert!(editor.design.symbols.is_empty());
        click_canvas(&ctx, &mut editor, repeat);
        click_canvas(&ctx, &mut editor, toolbar_label(&output, "Place"));
        let centre = rect.center();
        click_canvas(&ctx, &mut editor, centre);
        click_canvas(&ctx, &mut editor, centre + Vec2::new(80., 0.));
        assert_eq!(editor.design.symbols.len(), 2);
        assert!(editor.tool == Tool::Place);
        click_canvas(&ctx, &mut editor, repeat);
        click_canvas(&ctx, &mut editor, centre + Vec2::new(160., 0.));
        assert_eq!(editor.design.symbols.len(), 3);
        assert!(editor.tool == Tool::Inspect);
    }

    #[test]
    fn pan_and_fit_in_the_toolbar_do_not_edit_the_schematic() {
        let ctx = egui::Context::default();
        let mut editor = Editor { testing: true, ..Editor::default() };
        editor.design.place("Button_6mm", [0, 0]).unwrap();
        editor.design.labels.insert([85_000, -40_000], "FAR".into());
        editor.saved = editor.design.clone();
        editor_frame(&ctx, &mut editor, Vec::new());
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        let rect = canvas_rect(&output);
        click_canvas(&ctx, &mut editor, toolbar_label(&output, "Pan"));
        let a = rect.center();
        let delta = Vec2::new(90., 30.);
        click_canvas(&ctx, &mut editor, a);
        assert!(editor.pressed.is_empty());
        editor_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(a), primary_button(a, true)]);
        editor_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(a + delta)]);
        editor_frame(&ctx, &mut editor, vec![primary_button(a + delta, false)]);
        assert_eq!(editor.pan, delta);
        click_canvas(&ctx, &mut editor, toolbar_label(&output, "+"));
        assert!(editor.zoom > 1.);
        let fit = toolbar_label(&output, "Fit");
        editor_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(fit), primary_button(fit, true)]);
        let output = editor_frame(&ctx, &mut editor, vec![primary_button(fit, false)]);
        assert_eq!(editor.pan, Vec2::ZERO);
        assert_eq!(editor.zoom, 1.);
        assert!(rect.contains(toolbar_label(&output, "FAR")));
        assert!(!editor.dirty());
        assert!(editor.undo.is_empty());
    }

    #[test]
    fn dragging_between_pins_creates_a_net() {
        let ctx = egui::Context::default();
        let mut editor = Editor {
            tool: Tool::Wire,
            ..Editor::default()
        };
        editor.design.place("R_0805", [-12, 0]).unwrap();
        editor.design.place("R_0805", [12, 0]).unwrap();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 700.));
        let mut frame = |events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    editor.show(ctx, None);
                },
            )
        };
        frame(Vec::new());
        let output = frame(Vec::new());
        let rect = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == BG => Some(rect.rect),
                _ => None,
            })
            .unwrap();
        let scale = (rect.width() * 0.86 / 68.).min(rect.height() * 0.84 / 46.);
        let a = rect.center() - Vec2::new(8. * scale, 0.);
        let b = rect.center() + Vec2::new(8. * scale, 0.);
        let pointer = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(a), pointer(a, true)]);
        frame(vec![egui::Event::PointerMoved(b)]);
        frame(vec![pointer(b, false)]);
        assert_eq!(
            editor.design.netlist().nets[0].1,
            vec![("R1".into(), "2".into()), ("R2".into(), "1".into())]
        );
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn a_opens_search_and_enter_adds_the_part_under_the_pointer() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor_frame(&ctx, &mut editor, Vec::new());
        let rect = canvas_rect(&editor_frame(&ctx, &mut editor, Vec::new()));
        let spot = rect.center() + Vec2::new(60., -30.);
        editor_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(spot), key(egui::Key::A)]);
        assert!(editor.quick.is_some());
        let at = editor.quick.as_ref().unwrap().at;
        // The search box takes focus, then gets typed into.
        editor_frame(&ctx, &mut editor, Vec::new());
        editor_frame(&ctx, &mut editor, vec![egui::Event::Text("thermometer".into())]);
        assert_eq!(editor.quick.as_ref().unwrap().query, "thermometer");
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::Enter)]);
        assert!(editor.quick.is_none());
        assert_eq!(editor.design.symbols.len(), 1);
        assert_eq!(editor.design.symbols[0].part, "DS18B20_Probe");
        assert_eq!(editor.design.symbols[0].at, at);
        assert_eq!(editor.selected, Some(0));
        // Esc closes it without adding anything.
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::A)]);
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::Escape)]);
        assert!(editor.quick.is_none());
        assert_eq!(editor.design.symbols.len(), 1);
    }

    #[test]
    fn drag_moves_a_part_and_keys_turn_delete_undo_and_redo() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor_frame(&ctx, &mut editor, Vec::new());
        let rect = canvas_rect(&editor_frame(&ctx, &mut editor, Vec::new()));
        let at = editor.view_centre.0;
        editor.design.place("ESP32_DevKitC", at).unwrap();
        let start = rect.center();
        let end = start + Vec2::new(80., 40.);
        editor_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(start), primary_button(start, true)]);
        for k in 1..=8 {
            let p = start + (end - start) * (k as f32 / 8.);
            editor_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(p)]);
        }
        editor_frame(&ctx, &mut editor, vec![primary_button(end, false)]);
        editor_frame(&ctx, &mut editor, Vec::new());
        let moved = editor.design.symbols[0].at;
        assert_ne!(moved, at, "the part should follow the drag");
        assert!(moved[0] > at[0] && moved[1] < at[1], "{moved:?} from {at:?}");
        assert_eq!(editor.selected, Some(0));
        assert_eq!(editor.undo.len(), 1);
        // R turns the selected part.
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::R)]);
        assert_eq!(editor.design.symbols[0].rotation, 1);
        // ⌘D (from the Edit menu) duplicates it.
        editor.edit_command(23);
        assert_eq!(editor.design.symbols.len(), 2);
        assert_eq!(editor.design.symbols[1].rotation, 1);
        // Delete removes the selected copy; Undo and Redo walk it back and forth.
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::Delete)]);
        assert_eq!(editor.design.symbols.len(), 1);
        editor.edit_command(7);
        assert_eq!(editor.design.symbols.len(), 2);
        editor.edit_command(8);
        assert_eq!(editor.design.symbols.len(), 1);
    }

    #[test]
    fn nudge_cannot_accidentally_join_pins_or_add_an_undo_step() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor.design.place("R_0805", [0, 0]).unwrap();
        let a = pin_of(&editor, 0, "2");
        let b = pin_of(&editor, 0, "1");
        editor.design.place("R_0805", [a[0] - b[0] + 1, a[1] - b[1]]).unwrap();
        editor.selected = Some(0);
        editor.saved = editor.design.clone();
        let before = editor.design.clone();
        editor_frame(&ctx, &mut editor, Vec::new());
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::ArrowRight)]);
        assert_eq!(editor.design, before);
        assert!(editor.undo.is_empty());
        assert!(!editor.dirty());
        assert!(editor.status.contains("connections"), "{}", editor.status);
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::ArrowLeft)]);
        assert_ne!(editor.design, before);
        assert_eq!(editor.design.netlist(), before.netlist());
        assert_eq!(editor.undo.len(), 1);
        editor.undo();
        assert_eq!(editor.design, before);
    }

    #[test]
    fn nudge_cannot_join_anonymous_wire_or_dirty_the_sheet() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor.design.place("R_0805", [0, 0]).unwrap();
        let a = pin_of(&editor, 0, "2");
        editor.design.wire(a, [a[0] + 10, a[1]]);
        editor.design.wire([a[0] + 1, a[1] - 4], [a[0] + 1, a[1] + 4]);
        assert_ne!(editor.design.wire_nets()[0], editor.design.wire_nets()[1]);
        editor.selected = Some(0);
        editor.saved = editor.design.clone();
        let before = editor.design.clone();
        editor_frame(&ctx, &mut editor, Vec::new());
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::ArrowRight)]);
        assert_eq!(editor.design, before);
        assert!(editor.undo.is_empty());
        assert!(!editor.dirty());
        assert!(editor.status.contains("connections"), "{}", editor.status);
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::ArrowLeft)]);
        assert_ne!(editor.design, before);
        assert_eq!(editor.design.netlist(), before.netlist());
        assert_eq!(editor.undo.len(), 1);
        editor.undo();
        assert_eq!(editor.design, before);
    }

    #[test]
    fn clicking_a_wire_selects_it_and_backspace_removes_it() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor_frame(&ctx, &mut editor, Vec::new());
        let rect = canvas_rect(&editor_frame(&ctx, &mut editor, Vec::new()));
        let c = editor.view_centre.0;
        editor.design.wire([c[0] - 10, c[1]], [c[0] + 10, c[1]]);
        click_canvas(&ctx, &mut editor, rect.center());
        assert_eq!(editor.selected_wire, Some(0));
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::Backspace)]);
        assert!(editor.design.wires.is_empty());
    }

    #[test]
    fn the_side_panel_draws_a_card_for_every_part_and_the_parts_list() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        for (k, info) in library::PARTS.iter().enumerate() {
            editor.design.place(info.id, [k as i32 * 40, 0]).unwrap();
        }
        for i in 0..editor.design.symbols.len() {
            editor.selected = Some(i);
            editor_frame(&ctx, &mut editor, Vec::new());
        }
        editor.shelf = Shelf::Parts;
        editor_frame(&ctx, &mut editor, Vec::new());
        editor.design.rotate_symbol(0).unwrap();
        editor.design.mirror_symbol(1).unwrap();
        editor_frame(&ctx, &mut editor, Vec::new());
    }

    #[test]
    fn parts_list_button_copies_wiring_table_and_shows_status() {
        let ctx = egui::Context::default();
        let mut editor = Editor {
            tool: Tool::Pan,
            design: cad_sch::decode(include_str!("../../../examples/usb-led-board.cassch")).unwrap(),
            ..Editor::default()
        };
        editor.saved = editor.design.clone();
        editor_frame(&ctx, &mut editor, Vec::new());
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        click_canvas(&ctx, &mut editor, toolbar_label(&output, "Parts list (6)"));
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        let button = toolbar_label(&output, "Copy wiring table");
        editor_frame(
            &ctx,
            &mut editor,
            vec![egui::Event::PointerMoved(button), primary_button(button, true)],
        );
        let output = editor_frame(&ctx, &mut editor, vec![primary_button(button, false)]);

        assert_eq!(
            output.platform_output.copied_text,
            cad_sch::wiring_table_tsv(&editor.design.wiring_table())
        );
        toolbar_label(&output, "Copied 19 connections. Paste into a spreadsheet.");
        assert!(!editor.dirty());
    }

    #[test]
    fn parts_list_csv_quotes_special_fields_and_keeps_empty_fields() {
        let rows = vec![
            vec!["Qty".into(), "Part".into(), "Value".into(), "References".into(), "Used for".into()],
            vec!["2".into(), "Widget, deluxe".into(), "say \"hi\"".into(), "R1, R2".into(), "line one\nline two".into()],
            vec!["1".into(), "Plain".into(), "".into(), "U1".into(), "".into()],
        ];
        assert_eq!(
            bom_csv_rows(&rows),
            "Qty,Part,Value,References,Used for\r\n2,\"Widget, deluxe\",\"say \"\"hi\"\"\",\"R1, R2\",\"line one\nline two\"\r\n1,Plain,,U1,\r\n"
        );
    }

    /// Where a sheet point is on screen, as last drawn.
    fn on_screen(editor: &Editor, at: Point) -> Pos2 {
        editor.last_canvas.unwrap().screen(at.map(f64::from))
    }

    fn click_sheet(ctx: &egui::Context, editor: &mut Editor, at: Point) {
        let pos = on_screen(editor, at);
        click_canvas(ctx, editor, pos);
    }

    fn pin_of(editor: &Editor, i: usize, number: &str) -> Point {
        let s = &editor.design.symbols[i];
        s.pin_at(&s.pins().into_iter().find(|p| p.number == number).unwrap())
    }

    #[test]
    fn multimeter_reads_signed_voltage_and_needs_two_known_pins() {
        let mut editor = Editor::default();
        editor.design.place("R_0805", [0, 0]).unwrap();
        editor.design.place("R_0805", [30, 0]).unwrap();
        let supply = pin_of(&editor, 0, "1");
        let ground = pin_of(&editor, 0, "2");
        editor.design.labels.insert(supply, "5V".into());
        editor.design.labels.insert(ground, "GND".into());
        let report = sim::test(&editor.design, &BTreeSet::new()).unwrap();
        let mut meter = Multimeter::default();
        meter.pins[Lead::Red as usize] = Some(("R1".into(), "1".into()));
        assert_eq!(meter.voltage(&report), None);
        meter.pins[Lead::Black as usize] = Some(("R1".into(), "2".into()));
        assert!((meter.voltage(&report).unwrap() - 5.).abs() < 1e-6);
        meter.pins.swap(0, 1);
        assert!((meter.voltage(&report).unwrap() + 5.).abs() < 1e-6);
        meter.pins[Lead::Red as usize] = Some(("R2".into(), "1".into()));
        assert_eq!(meter.voltage(&report), None);
    }

    #[test]
    fn multimeter_probes_follow_pins_and_read_the_button_state() {
        let ctx = egui::Context::default();
        let mut editor = Editor { testing: true, shelf: Shelf::Parts, ..Editor::default() };
        editor.design.place("Button_6mm", [-18, 0]).unwrap();
        editor.design.place("R_0805", [18, 0]).unwrap();
        editor.design.place("R_0805", [0, -12]).unwrap();
        let supply = pin_of(&editor, 0, "1");
        let switched = pin_of(&editor, 0, "3");
        let red = pin_of(&editor, 1, "1");
        let black = pin_of(&editor, 1, "2");
        for (at, net) in [(supply, "5V"), (switched, "LOAD"), (red, "LOAD"), (black, "GND")] {
            editor.design.labels.insert(at, net.into());
        }
        editor.design.symbols[1].value = "10".into();
        editor.saved = editor.design.clone();
        editor_frame(&ctx, &mut editor, Vec::new());
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        let pick_red = toolbar_label(&output, "Red probe");
        let pick_black = toolbar_label(&output, "Black probe");
        let _ = toolbar_label(&output, "No reading");
        click_canvas(&ctx, &mut editor, pick_red);
        click_sheet(&ctx, &mut editor, red);
        click_canvas(&ctx, &mut editor, pick_black);
        click_sheet(&ctx, &mut editor, black);
        assert_eq!(
            editor.multimeter.pins,
            [Some(("R1".into(), "1".into())), Some(("R1".into(), "2".into()))]
        );
        let voltage = |editor: &Editor| {
            editor.multimeter.voltage(editor.test.as_ref().unwrap().result.as_ref().unwrap()).unwrap()
        };
        assert!(voltage(&editor).abs() < 1e-6);
        click_sheet(&ctx, &mut editor, [-18, 0]);
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        assert!((voltage(&editor) - 4.99).abs() < 1e-4);
        assert!(toolbar_label(&output, "4.99 V").x > canvas_rect(&output).right());
        click_sheet(&ctx, &mut editor, [-18, 0]);
        assert!(voltage(&editor).abs() < 1e-6);
        assert!(!editor.dirty());
        assert!(editor.undo.is_empty());

        editor.design.move_symbol(1, [0, 8]).unwrap();
        editor.design.symbols.swap(0, 1);
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        let moved = on_screen(&editor, pin_of(&editor, 0, "1"));
        assert_ne!(on_screen(&editor, red), moved);
        assert!(output.shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Circle(circle) => circle.center == moved && circle.stroke.color == RED,
            _ => false,
        }));
        click_canvas(&ctx, &mut editor, toolbar_label(&output, "Red probe"));
        let floating = pin_of(&editor, 2, "1");
        click_sheet(&ctx, &mut editor, floating);
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        assert_eq!(editor.multimeter.pins[Lead::Red as usize], Some(("R2".into(), "1".into())));
        let _ = toolbar_label(&output, "No reading");
        click_canvas(&ctx, &mut editor, toolbar_label(&output, "Clear probes"));
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        assert_eq!(editor.multimeter.pins, [None, None]);
        let _ = toolbar_label(&output, "No reading");
    }

    #[test]
    fn wires_bend_where_you_click_and_finish_on_a_pin() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor.design.place("R_0805", [-20, 0]).unwrap();
        editor.design.place("R_0805", [20, 12]).unwrap();
        editor_frame(&ctx, &mut editor, Vec::new());
        editor_frame(&ctx, &mut editor, Vec::new());
        // W picks the wire tool.
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::W)]);
        assert_eq!(editor.tool, Tool::Wire);
        let start = pin_of(&editor, 0, "2");
        let end = pin_of(&editor, 1, "1");
        click_sheet(&ctx, &mut editor, start);
        // A click on open sheet is a bend; Space then sends the next leg up first.
        click_sheet(&ctx, &mut editor, [start[0] + 6, start[1] + 4]);
        assert_eq!(editor.wire.as_ref().map(|w| w.points.len()), Some(3));
        // ⌫ takes the bend back instead of deleting anything.
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::Backspace)]);
        assert_eq!(editor.wire.as_ref().map(|w| w.points.len()), Some(1));
        click_sheet(&ctx, &mut editor, [start[0] + 6, start[1]]);
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::Space)]);
        assert!(editor.wire.as_ref().unwrap().vertical_first);
        // Clicking the other part's pin finishes the wire.
        click_sheet(&ctx, &mut editor, end);
        assert!(editor.wire.is_none(), "the pin finished it");
        assert_eq!(
            editor.design.netlist().nets[0].1,
            vec![("R1".into(), "2".into()), ("R2".into(), "1".into())]
        );
        assert_eq!(editor.undo.len(), 1, "one wire, one undo step");
        // Esc cancels a wire in progress and changes nothing.
        let before = editor.design.clone();
        click_sheet(&ctx, &mut editor, [0, -20]);
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::Escape)]);
        assert!(editor.wire.is_none());
        assert_eq!(editor.design, before);
    }

    #[test]
    fn shortcuts_pick_tools_colour_nudge_and_open_the_cheat_sheet() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor_frame(&ctx, &mut editor, Vec::new());
        for (k, tool) in [
            (egui::Key::L, Tool::Label),
            (egui::Key::J, Tool::Junction),
            (egui::Key::H, Tool::Pan),
            (egui::Key::P, Tool::Place),
            (egui::Key::V, Tool::Inspect),
        ] {
            editor_frame(&ctx, &mut editor, vec![key(k)]);
            assert_eq!(editor.tool, tool, "{k:?}");
        }
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::C)]);
        assert!(editor.design.auto_colour);
        editor.edit_command(7);
        assert!(!editor.design.auto_colour, "auto colour is undoable");
        editor.design.place("Servo_MG90S", [0, 0]).unwrap();
        editor.selected = Some(0);
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::ArrowRight)]);
        assert_eq!(editor.design.symbols[0].at, [1, 0]);
        editor_frame(
            &ctx,
            &mut editor,
            vec![egui::Event::Key {
                key: egui::Key::ArrowUp,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            }],
        );
        assert_eq!(editor.design.symbols[0].at, [1, 5], "Shift moves 5");
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::Questionmark)]);
        assert!(editor.show_keys);
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        assert!(format!("{:?}", output.shapes).contains("Keyboard shortcuts"));
        editor_frame(&ctx, &mut editor, vec![key(egui::Key::Escape)]);
        assert!(!editor.show_keys);
        // ⌘-keys belong to the menu: ⌘W doesn't switch tools.
        editor_frame(
            &ctx,
            &mut editor,
            vec![egui::Event::Key {
                key: egui::Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
        );
        assert_eq!(editor.tool, Tool::Inspect);
    }

    #[test]
    fn labeling_an_unjoined_crossing_requires_an_explicit_undoable_junction() {
        let ctx = egui::Context::default();
        let mut editor = Editor { tool: Tool::Label, label: "SUPPLY".into(), ..Editor::default() };
        editor.design.wire([-10, 0], [10, 0]);
        editor.design.wire([0, -10], [0, 10]);
        editor.saved = editor.design.clone();
        let before = editor.design.clone();
        editor_frame(&ctx, &mut editor, Vec::new());
        editor_frame(&ctx, &mut editor, Vec::new());
        assert_ne!(editor.design.wire_nets()[0], editor.design.wire_nets()[1]);
        click_sheet(&ctx, &mut editor, [0, 0]);
        assert_eq!(editor.design, before);
        assert!(editor.undo.is_empty());
        assert!(!editor.dirty());
        assert!(editor.status.contains("junction"));
        editor.tool = Tool::Junction;
        click_sheet(&ctx, &mut editor, [0, 0]);
        assert_eq!(editor.design.wire_nets()[0], editor.design.wire_nets()[1]);
        assert!(editor.design.crossings().is_empty());
        assert!(editor.design.connection_dots().contains(&[0, 0]));
        editor.tool = Tool::Label;
        click_sheet(&ctx, &mut editor, [0, 0]);
        assert_eq!(editor.design.labels.get(&[0, 0]).map(String::as_str), Some("SUPPLY"));
        assert_eq!(editor.undo.len(), 2);
        click_sheet(&ctx, &mut editor, [0, 0]);
        assert_eq!(editor.undo.len(), 2, "reapplying an unchanged label is a no-op");
        editor.undo();
        assert!(editor.design.labels.is_empty());
        assert_eq!(editor.design.wire_nets()[0], editor.design.wire_nets()[1]);
        editor.undo();
        assert_eq!(editor.design, before);
        assert!(!editor.dirty());
        editor.redo();
        editor.redo();
        assert!(editor.design.labels.contains_key(&[0, 0]));
    }

    #[test]
    fn crossing_coloured_wires_draw_a_bridge() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor.design.add_path(&[[-10, 0], [10, 0]]).unwrap();
        editor.design.add_path(&[[0, -10], [0, 10]]).unwrap();
        editor.design.set_net_colour(0, Some(WireColour::Blue));
        editor_frame(&ctx, &mut editor, Vec::new());
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        let blue = colour32(WireColour::Blue);
        let hop = output.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Path(path) if path.stroke.color == blue && path.points.len() > 4)
        });
        assert!(hop, "the blue wire hops over the other one");
        let points = bridged(Pos2::new(0., 0.), Pos2::new(100., 0.), vec![Pos2::new(50., 0.)], 5.);
        assert!(points.iter().all(|p| p.y <= 1e-3 && (0. ..=100.).contains(&p.x)));
        assert!(points.iter().any(|p| p.y < -4.), "it rises over the crossing");
    }

    #[test]
    fn wire_selection_and_pin_hover_trace_the_same_net() {
        let ctx = egui::Context::default();
        let mut editor = Editor {
            shelf: Shelf::Parts,
            ..Editor::default()
        };
        editor.design.place("R_0805", [24, 12]).unwrap();
        editor.design.wire([-25, 0], [-5, 0]);
        editor.design.wire([0, 12], [20, 12]);
        editor.design.wire([0, -12], [20, -12]);
        editor.design.labels.insert([-5, 0], "RETURN".into());
        editor.design.labels.insert([0, 12], "RETURN".into());
        editor.design.set_net_colour(1, Some(WireColour::Blue));
        editor.saved = editor.design.clone();
        editor_frame(&ctx, &mut editor, Vec::new());
        editor_frame(&ctx, &mut editor, Vec::new());
        let canvas = editor.last_canvas.unwrap();

        click_canvas(&ctx, &mut editor, canvas.screen([-15., 0.]));
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        let wire_colours = |output: &egui::FullOutput, endpoints: [[f64; 2]; 2]| {
            let endpoints = endpoints.map(|p| canvas.screen(p));
            output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::LineSegment { points, stroke } if *points == endpoints => {
                        Some(stroke.color)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let remote = [[0., 12.], [20., 12.]];
        let blue = colour32(WireColour::Blue);
        assert_eq!(wire_colours(&output, remote), vec![AMBER, blue]);
        assert_eq!(wire_colours(&output, [[0., -12.], [20., -12.]]), vec![MINT]);
        assert!(output.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Circle(circle)
                if circle.center == canvas.screen([20., 12.])
                    && circle.radius == 6. && circle.stroke.color == AMBER)
        }));

        click_canvas(&ctx, &mut editor, canvas.screen([-15., 12.]));
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        assert_eq!(wire_colours(&output, remote), vec![blue]);

        click_canvas(&ctx, &mut editor, canvas.screen([24., 12.]));
        editor_frame(&ctx, &mut editor, Vec::new());
        let output = editor_frame(&ctx, &mut editor, Vec::new());
        assert_eq!(editor.selected, Some(0));
        let sheet_right = canvas_rect(&output).right();
        let pin_row = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(text)
                    if text.pos.x > sheet_right && text.galley.job.text == "RETURN" =>
                {
                    Some(text.pos + text.galley.size() / 2.)
                }
                _ => None,
            })
            .expect("the part card lists the pin's net");
        let output = editor_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(pin_row)]);
        assert_eq!(wire_colours(&output, [[-25., 0.], [-5., 0.]]), vec![AMBER, blue]);
        let output = editor_frame(
            &ctx,
            &mut editor,
            vec![egui::Event::PointerMoved(canvas.screen([24., 12.]))],
        );
        assert_eq!(wire_colours(&output, remote), vec![blue]);

        assert!(!editor.dirty());
        assert!(editor.undo.is_empty());
    }

    #[test]
    fn tidy_keeps_the_circuit_and_undoes_in_one_step() {
        let mut editor = Editor::default();
        for (part, at) in [("R_0805", [0, 0]), ("LED_0805", [37, 19]), ("GND", [-23, 31])] {
            editor.design.place(part, at).unwrap();
        }
        let pin = |e: &Editor, i: usize, k: usize| {
            let s = &e.design.symbols[i];
            s.pin_at(&s.pins()[k])
        };
        let (a, b) = (pin(&editor, 0, 1), pin(&editor, 1, 0));
        editor.design.wire(a, b);
        let (a, b) = (pin(&editor, 1, 1), pin(&editor, 2, 0));
        editor.design.wire(a, b);
        let messy = editor.design.clone();
        editor.tidy(cad_sch::Spacing::Spread);
        assert_ne!(editor.design, messy);
        assert_eq!(editor.design.netlist(), messy.netlist());
        assert!(editor.status.starts_with("Tidied"), "{}", editor.status);
        editor.undo();
        assert_eq!(editor.design, messy);
        editor.redo();
        editor.tidy(cad_sch::Spacing::Spread);
        assert_eq!(editor.status, "Already tidy.");
    }
}
