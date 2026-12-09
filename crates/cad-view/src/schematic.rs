//! The schematic canvas and .cassch file controls.
use crate::diagnostics::{Diagnostics, Event, Operation, Outcome};
use crate::document_save::{self, Revision};
use crate::part_tester::{level_colour, picker};
use cad_sch::{
    sim::{self, Level},
    Point, Schematic, Symbol,
};
use egui::{Color32, Painter, Pos2, Rect, Sense, Stroke, Vec2};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

pub(crate) const INK: Color32 = Color32::from_rgb(219, 232, 244);
pub(crate) const MINT: Color32 = Color32::from_rgb(99, 212, 183);
pub(crate) const AMBER: Color32 = Color32::from_rgb(246, 188, 108);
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

const EMPTY_FRAME: ([f64; 2], [f64; 2]) = ([-34., -23.], [34., 23.]);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Pan,
    Place,
    Wire,
    Label,
    Junction,
    Inspect,
}

pub(crate) struct Editor {
    design: Schematic,
    saved: Schematic,
    path: Option<PathBuf>,
    revision: Option<Revision>,
    diagnostics: Diagnostics,
    undo: Vec<Schematic>,
    selected: Option<usize>,
    placing: String,
    search: String,
    /// The circuit test is showing.
    testing: bool,
    /// Buttons held down in the test.
    pressed: BTreeSet<String>,
    /// The last test and what it was run on.
    test: Option<Tested>,
    tool: Tool,
    label: String,
    wire_from: Option<Point>,
    repeat_placement: bool,
    frame_bounds: ([f64; 2], [f64; 2]),
    zoom: f32,
    pan: Vec2,
    status: String,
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
            path: None,
            revision: None,
            diagnostics: Diagnostics::default(),
            undo: Vec::new(),
            selected: None,
            placing: "R_0805".into(),
            search: String::new(),
            testing: false,
            pressed: BTreeSet::new(),
            test: None,
            tool: Tool::Inspect,
            label: "SIGNAL".into(),
            wire_from: None,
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

    pub(crate) fn design(&self) -> &Schematic {
        &self.design
    }

    pub(crate) fn use_file(&mut self, path: PathBuf) {
        let result = document_save::destination(&path).map_err(|e| e.to_string()).and_then(|path| {
            document_save::open(&path, |path| {
                const MAX_SCHEMATIC_BYTES: u64 = 16 * 1024 * 1024;
                cad_io::read_text_limited(path, MAX_SCHEMATIC_BYTES)
                    .and_then(|data| cad_sch::decode(&data))
            }).map(|(design, revision)| (path, design, revision))
        });
        match result {
            Ok((path, design, revision)) => {
                self.revision = Some(revision);
                self.saved = design.clone();
                self.design = design;
                self.path = Some(path);
                self.undo.clear();
                self.selected = None;
                self.wire_from = None;
                self.tool = Tool::Inspect;
                self.fit_view();
                self.status = "Schematic opened.".into();
            }
            Err(error) => self.status = format!("Could not open schematic. {error}"),
        }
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
        self.status = format!("Saved {}", path.display());
        self.path = Some(path);
        Ok(())
    }

    fn dirty(&self) -> bool {
        self.design != self.saved
    }

    pub(crate) fn confirm_close(&mut self, scene: Option<&Path>) -> bool {
        use rfd::{MessageButtons, MessageDialogResult};
        if !self.dirty() {
            return true;
        }
        let choice = rfd::MessageDialog::new()
            .set_title("Save changes to the schematic?")
            .set_description("The schematic is saved separately from your CAD scene.")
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
        !self.dirty()
            || rfd::MessageDialog::new()
                .set_title("Replace the current schematic?")
                .set_description("The schematic has unsaved edits.")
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

    pub(crate) fn show(&mut self, ctx: &egui::Context, scene: Option<&Path>) -> bool {
        let mut send = false;
        egui::TopBottomPanel::top("schematic-tools").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open…").clicked() {
                    self.open(scene);
                }
                if let Some(path) = scene
                    .map(|path| path.with_extension("cassch"))
                    .filter(|p| p.is_file() && Some(p) != self.path.as_ref())
                {
                    if ui.button("Open scene schematic").clicked() && self.can_open() {
                        self.use_file(path);
                    }
                }
                if ui.button("Save").clicked() {
                    self.save(scene, false);
                }
                if ui.button("Save as…").clicked() {
                    self.save(scene, true);
                }
                if ui
                    .add_enabled(!self.undo.is_empty(), egui::Button::new("Undo"))
                    .clicked()
                {
                    self.design = self.undo.pop().unwrap();
                    self.selected = None;
                    self.wire_from = None;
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
                    let response = match tool {
                        Tool::Pan => response.on_hover_text("Drag with the left button to pan."),
                        Tool::Place => response.on_hover_text("Place the selected library part."),
                        _ => response,
                    };
                    if response.changed() {
                        self.wire_from = None;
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
                if ui.button("Fit").on_hover_text("Show the whole schematic").clicked() {
                    self.fit_view();
                }
                ui.separator();
                ui.toggle_value(&mut self.testing, "⚡ Test circuit")
                    .on_hover_text("Work out the voltage on every wire and check each part against its ratings. Shortcut: T");
                ui.separator();
                send = ui.button("Send to board →").clicked();
            });
        });
        let issues = self.design.erc();
        egui::SidePanel::right("schematic-library")
            .default_width(235.)
            .show(ctx, |ui| {
                ui.heading("Schematic");
                ui.weak(
                    self.path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map_or("Untitled schematic".into(), |p| {
                            p.to_string_lossy().into_owned()
                        }),
                );
                if self.design != self.saved {
                    ui.weak("Unsaved edits");
                }
                ui.separator();
                if picker(ui, "schematic", &mut self.search, &["GND", "VCC", "3V3"], &mut self.placing) {
                    self.tool = Tool::Place;
                    self.wire_from = None;
                }
                if self.tool == Tool::Label {
                    ui.label("Net label");
                    ui.text_edit_singleline(&mut self.label);
                }
                if let Some(i) = self.selected {
                    let symbol = &self.design.symbols[i];
                    ui.label(format!("{} · {}", symbol.reference, symbol.part));
                    let mut value = symbol.value.clone();
                    if ui.text_edit_singleline(&mut value).changed() {
                        self.checkpoint();
                        self.design.symbols[i].value = value;
                    }
                    if ui.button("Remove symbol").clicked() {
                        self.checkpoint();
                        self.design.symbols.remove(i);
                        self.selected = None;
                    }
                }
                if self.testing {
                    ui.separator();
                    self.test_panel(ui);
                }
                ui.separator();
                ui.strong(format!("Electrical checks · {}", issues.len()));
                egui::ScrollArea::vertical().id_source("erc").show(ui, |ui| {
                    for issue in &issues {
                        ui.colored_label(AMBER, &issue.detail);
                    }
                });
            });
        egui::TopBottomPanel::bottom("schematic-status").show(ctx, |ui| {
            ui.label(if self.tool == Tool::Pan {
                "Drag to pan. Scroll or pinch to zoom."
            } else if self.testing && self.status.is_empty() {
                "Testing: blue tags are voltages. Click a button symbol to press it."
            } else if self.status.is_empty() {
                match self.tool {
                    Tool::Pan => "Drag to pan. Scroll or pinch to zoom.",
                    Tool::Place if self.repeat_placement => "Click to place copies of the selected symbol.",
                    Tool::Place => "Click once to place the selected symbol.",
                    Tool::Wire => "Drag between pins, or click a start and end. Esc cancels.",
                    Tool::Label => "Click a pin or a wire to assign the label.",
                    Tool::Junction => "Click a wire crossing to connect it.",
                    Tool::Inspect => "Click a symbol to edit its value.",
                }
            } else {
                &self.status
            }).on_hover_text("Right- or middle-drag to pan in any tool. Scroll or pinch to zoom.");
        });
        egui::CentralPanel::default().show(ctx, |ui| self.canvas(ui, &issues));
        send
    }

    /// Run the circuit test again if the design or the held buttons changed.
    fn retest(&mut self) {
        let fresh = self
            .test
            .as_ref()
            .is_some_and(|t| t.design == self.design && t.pressed == self.pressed);
        if fresh {
            return;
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
    }

    fn pin_point(&self, reference: &str, number: &str) -> Option<Point> {
        let symbol = self.design.symbols.iter().find(|s| s.reference == reference)?;
        let pin = symbol.pins().into_iter().find(|p| p.number == number)?;
        Some(symbol.pin_at(&pin))
    }

    fn symbol_at(&self, at: Point) -> Option<usize> {
        self.design
            .symbols
            .iter()
            .enumerate()
            .rev()
            .find(|(_, s)| {
                let half_y = s
                    .pins()
                    .iter()
                    .map(|p| p.offset[1].abs())
                    .max()
                    .unwrap_or(0)
                    + 1;
                (s.at[0] - at[0]).abs() <= 3 && (s.at[1] - at[1]).abs() <= half_y
            })
            .map(|(i, _)| i)
    }

    fn test_panel(&mut self, ui: &mut egui::Ui) {
        self.retest();
        let buttons: Vec<String> = self
            .design
            .symbols
            .iter()
            .filter(|s| s.part == "Button_6mm")
            .map(|s| s.reference.clone())
            .collect();
        self.pressed.retain(|r| buttons.contains(r));
        ui.strong("Circuit test");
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
        match &test.result {
            Err(error) => {
                ui.colored_label(crate::part_tester::RED, error);
            }
            Ok(report) => {
                let bad = report.findings.iter().filter(|f| f.level == Level::Bad).count();
                let warn = report.findings.iter().filter(|f| f.level == Level::Warn).count();
                let (colour, headline) = match report.worst() {
                    Level::Bad => (
                        crate::part_tester::RED,
                        format!("✕ {bad} problem{}", if bad == 1 { "" } else { "s" }),
                    ),
                    Level::Warn => (
                        AMBER,
                        format!("⚠ {warn} thing{} to look at", if warn == 1 { "" } else { "s" }),
                    ),
                    _ => (MINT, "✓ Every part is within its ratings".into()),
                };
                ui.colored_label(colour, egui::RichText::new(headline).strong());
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
        if !ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.wire_from = None;
            if matches!(self.tool, Tool::Place | Tool::Pan) {
                self.tool = Tool::Inspect;
            }
        }
        if self.tool == Tool::Pan && response.dragged_by(egui::PointerButton::Primary) {
            self.pan += ui.input(|i| i.pointer.delta());
        }
        let canvas = Canvas::with_min_scale(
            ui,
            &response,
            self.frame_bounds,
            &mut self.zoom,
            &mut self.pan,
            0.00001,
        );
        canvas.grid(&painter, response.rect);
        let picked = |p: Pos2| {
            let point = canvas
                .world(p)
                .map(|x| x.round().clamp(-100_000., 100_000.) as i32);
            self.design
                .symbols
                .iter()
                .flat_map(|s| s.pins().into_iter().map(move |pin| s.pin_at(&pin)))
                .map(|at| (at, canvas.screen(at.map(f64::from)).distance(p)))
                .filter(|(_, d)| *d < 9.)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(point, |(at, _)| at)
        };
        let cursor = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos())
            .map(picked);
        let down = ui.input(|i| i.pointer.press_origin()).map(picked);
        if !ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::T)) {
            self.testing = !self.testing;
        }
        if self.tool == Tool::Wire && response.drag_started_by(egui::PointerButton::Primary) {
            self.wire_from = down;
        }
        if let Some(at) = cursor.filter(|_| {
            self.tool != Tool::Pan
                && (response.clicked() || response.drag_stopped_by(egui::PointerButton::Primary))
        }) {
            match self.tool {
                Tool::Wire => {
                    if let Some(from) = self.wire_from.take() {
                        if from != at {
                            self.checkpoint();
                            self.design.wire(from, at);
                        }
                    } else if response.clicked() {
                        self.wire_from = Some(at);
                    }
                }
                _ if self.testing
                    && response.clicked()
                    && self
                        .symbol_at(at)
                        .is_some_and(|i| self.design.symbols[i].part == "Button_6mm") =>
                {
                    // While testing, clicking a button presses or releases it.
                    let i = self.symbol_at(at).unwrap();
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
                    self.checkpoint();
                    self.design.labels.insert(at, self.label.trim().into());
                }
                Tool::Junction if response.clicked() => {
                    self.checkpoint();
                    if !self.design.junctions.insert(at) {
                        self.design.junctions.remove(&at);
                    }
                }
                Tool::Inspect if response.clicked() => self.selected = self.symbol_at(at),
                _ => {}
            }
        }
        let pos = |at: Point| canvas.screen(at.map(f64::from));
        for wire in &self.design.wires {
            painter.line_segment(wire.map(pos), Stroke::new(1.8, MINT));
        }
        if let Some((start, end)) = self.wire_from.zip(cursor) {
            painter.add(egui::Shape::line(
                vec![pos(start), pos([end[0], start[1]]), pos(end)],
                Stroke::new(1.5, AMBER),
            ));
        }
        for (&at, label) in &self.design.labels {
            let p = pos(at);
            painter.circle_filled(p, 2.7, MINT);
            painter.text(
                p + Vec2::new(3., -3.),
                egui::Align2::LEFT_BOTTOM,
                label,
                egui::FontId::monospace(12.),
                MINT,
            );
        }
        for (i, s) in self.design.symbols.iter().enumerate() {
            paint_symbol(&painter, canvas, s, self.selected == Some(i));
        }
        for &j in &self.design.junctions {
            painter.circle_filled(pos(j), 3.4, MINT);
        }
        for marker in issues {
            painter.circle_stroke(pos(marker.at), 6., Stroke::new(1.25, AMBER));
        }
        if self.testing {
            self.retest();
            self.paint_test(&painter, canvas);
        }
    }

    /// Voltages on the nets, and each part's readout under it.
    fn paint_test(&self, painter: &Painter, canvas: Canvas) {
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
            let half = s.pins().iter().map(|p| p.offset[1].abs()).max().unwrap_or(0) + 1;
            let colour = level_colour(part.level);
            let below = canvas.screen([f64::from(s.at[0]), f64::from(s.at[1] - half)]);
            painter.text(
                below + Vec2::new(0., 17.),
                egui::Align2::CENTER_TOP,
                &part.summary,
                egui::FontId::proportional(11.),
                colour,
            );
            if part.level >= Level::Warn {
                let rect = Rect::from_two_pos(
                    canvas.screen([f64::from(s.at[0] - 3), f64::from(s.at[1] + half)]),
                    canvas.screen([f64::from(s.at[0] + 3), f64::from(s.at[1] - half)]),
                );
                painter.rect_stroke(rect.expand(3.), 4., Stroke::new(2., colour));
            }
        }
    }
}

fn paint_symbol(p: &Painter, canvas: Canvas, s: &Symbol, selected: bool) {
    let xy = |x: f64, y: f64| canvas.screen([f64::from(s.at[0]) + x, f64::from(s.at[1]) + y]);
    let point = |x: i32, y: i32| xy(f64::from(x), f64::from(y));
    let pins = s.pins();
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
    p.text(
        point(0, half) + Vec2::new(0., -4.),
        egui::Align2::CENTER_BOTTOM,
        &s.reference,
        egui::FontId::proportional(13.),
        theme,
    );
    p.text(
        point(0, -half) + Vec2::new(0., 3.),
        egui::Align2::CENTER_TOP,
        &s.value,
        egui::FontId::proportional(11.),
        theme,
    );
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
            p.text(
                point(if left { -3 } else { 3 }, y) + Vec2::new(0., -3.),
                egui::Align2::CENTER_BOTTOM,
                title,
                egui::FontId::monospace(8.),
                theme,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use super::*;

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
        editor.design.labels.insert([0, 0], "SIGNAL".into());
        assert!(editor.save_to(path.clone()).is_err());
        assert!(editor.dirty());
        assert!(editor.recovery_contents().is_some());
        assert_eq!(fs::read(&path).unwrap(), previous);

        let new_path = scratch.path().join("New circuit.cassch");
        editor.save_to(new_path.clone()).unwrap();
        assert!(!editor.dirty());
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
        assert_eq!(other.save_to(path.clone()).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert!(other.dirty());
        assert_eq!(cad_sch::decode(&fs::read_to_string(path).unwrap()).unwrap(), first.design);
    }

    fn editor_frame(
        ctx: &egui::Context,
        editor: &mut Editor,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 700.))),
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
}
