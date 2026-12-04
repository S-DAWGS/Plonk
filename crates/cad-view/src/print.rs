//! Send the current selection to the installed slicer or export a local print file.
use crate::print_profile::PrintProfile;
use crate::scratch::Scratch;
use cad_model::{Body, BodyId, Document};
use cad_occt::OcctKernel;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const CURA: &str = "/Applications/UltiMaker Cura.app";
const PROFILE: &str = "Creality Ender-3 / Ender-3 v2";
const END_CODE: &str =
    "G91\nG1 E-2 F2700\nG1 Z5 F600\nG90\nG1 X0 Y200 F3000\nM106 S0\nM104 S0\nM140 S0\nM84";

/// The 3D Print workspace's steps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Step {
    /// Printer, material, quality, and which way up.
    #[default]
    Prepare,
    /// Slice and look through the real toolpaths, layer by layer.
    Preview,
    /// Save G-code, or hand the part to another slicer.
    Export,
}

impl Step {
    pub const ALL: [Step; 3] = [Step::Prepare, Step::Preview, Step::Export];
    pub fn label(self) -> &'static str {
        match self {
            Step::Prepare => "Prepare",
            Step::Preview => "Preview",
            Step::Export => "Export",
        }
    }
    pub fn next(self) -> Option<Step> {
        match self {
            Step::Prepare => Some(Step::Preview),
            Step::Preview => Some(Step::Export),
            Step::Export => None,
        }
    }
}

/// The 3D Print workspace's own look on the default Dark theme: warm
/// charcoal, terracotta clay accent, cream text. Other themes keep theirs.
pub struct PrintLook {
    pub panel: egui::Color32,
    pub accent: egui::Color32,
    pub text: Option<egui::Color32>,
}

pub fn print_look(fallback_panel: egui::Color32, fallback_accent: egui::Color32) -> PrintLook {
    if crate::theme::colours::active().is_default_dark() {
        PrintLook {
            panel: egui::Color32::from_rgb(38, 33, 30),
            accent: egui::Color32::from_rgb(209, 112, 80),
            text: Some(egui::Color32::from_rgb(240, 229, 212)),
        }
    } else {
        PrintLook { panel: fallback_panel, accent: fallback_accent, text: None }
    }
}

/// The Ender-3's bed, mm.
pub const BED_MM: [f64; 2] = [220., 220.];
/// What the tested Ender-3 preset fits on the plate (it keeps a margin).
pub const ENDER3_ENVELOPE: [f64; 3] = [196., 196., 240.];

/// The printer bed the parts are set out on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bed {
    /// The tested Creality Ender-3 / Ender-3 v2: the only one Plonk makes G-code for.
    Ender3,
    /// Any FDM printer: shown and checked here, sliced elsewhere (3MF, STL, Cura).
    Custom { width: f64, depth: f64, height: f64 },
}

impl Default for Bed {
    fn default() -> Self {
        Bed::Ender3
    }
}

impl Bed {
    /// The plate's width and depth, mm.
    pub fn plate(self) -> [f64; 2] {
        match self {
            Bed::Ender3 => BED_MM,
            Bed::Custom { width, depth, .. } => [width, depth],
        }
    }
    /// The space a print must fit in, mm.
    pub fn envelope(self) -> [f64; 3] {
        match self {
            Bed::Ender3 => ENDER3_ENVELOPE,
            Bed::Custom { width, depth, height } => [width, depth, height],
        }
    }
}

/// How the parts are tilted for printing: degrees about X, then about Y,
/// turning about their middle. Only for printing: the model isn't changed.
pub type Tilt = [f64; 2];

/// The parts as they'll print: `bodies` turned by `tilt` about the middle of
/// them all. Returns the originals when there's no tilt.
pub fn tilted(bodies: &[Body], tilt: Tilt) -> Result<Vec<Body>, String> {
    if tilt.iter().all(|t| t.abs() < 1e-9) {
        return Ok(bodies.to_vec());
    }
    let (low, high) = span(bodies).ok_or("Nothing to print")?;
    let pivot: [f64; 3] = std::array::from_fn(|i| 0.5 * (low[i] + high[i]));
    let motion = cad_model::Motion::rotation(0, tilt[0], pivot).then(&cad_model::Motion::rotation(1, tilt[1], pivot));
    bodies.iter().map(|b| b.moved(&motion).map_err(str::to_owned)).collect()
}

fn span(bodies: &[Body]) -> Option<([f64; 3], [f64; 3])> {
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for b in bodies {
        let (l, h) = b.bounds();
        for k in 0..3 {
            low[k] = low[k].min(l[k]);
            high[k] = high[k].max(h[k]);
        }
    }
    low[0].is_finite().then_some((low, high))
}

/// How the parts sit against the bed's space: the size they take up, and
/// which way they don't fit (empty if they do).
pub fn fit(bodies: &[Body], kernel: &OcctKernel, bed: Bed) -> ([f64; 3], Vec<&'static str>) {
    // The real solid's bounds, not the recipe box (a turned body's box is loose).
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for b in bodies {
        if let Ok((l, h)) = crate::mold::bounds(kernel, b) {
            for k in 0..3 {
                low[k] = low[k].min(l[k]);
                high[k] = high[k].max(h[k]);
            }
        }
    }
    if !low[0].is_finite() {
        return ([0.; 3], Vec::new());
    }
    let size: [f64; 3] = std::array::from_fn(|k| high[k] - low[k]);
    let room = bed.envelope();
    let over = ["width", "depth", "height"]
        .into_iter()
        .enumerate()
        .filter(|(k, _)| size[*k] > room[*k] + 1e-6)
        .map(|(_, name)| name)
        .collect();
    (size, over)
}

/// The print bed under the parts, as lines: the edge and a 10 mm grid, centred
/// under them (slicing centres the parts on the plate) at their lowest point.
pub fn bed_lines(low: [f64; 3], high: [f64; 3], plate: [f64; 2], view: crate::camera::View, edge: [f32; 3], grid: [f32; 3]) -> Vec<crate::camera::Line> {
    let centre = [0.5 * (low[0] + high[0]), 0.5 * (low[1] + high[1])];
    let z = low[2] - 0.05;
    let (hx, hy) = (plate[0] / 2., plate[1] / 2.);
    let line = |a: [f64; 2], b: [f64; 2], color: [f32; 3], width: f32| crate::camera::Line {
        a: view.project([centre[0] + a[0], centre[1] + a[1], z]),
        b: view.project([centre[0] + b[0], centre[1] + b[1], z]),
        color,
        width,
        bias: 0.,
    };
    let mut out = Vec::new();
    let mut k = -hx + 10.;
    while k < hx - 1e-9 {
        out.push(line([k, -hy], [k, hy], grid, 1.));
        k += 10.;
    }
    let mut k = -hy + 10.;
    while k < hy - 1e-9 {
        out.push(line([-hx, k], [hx, k], grid, 1.));
        k += 10.;
    }
    for (a, b) in [([-hx, -hy], [hx, -hy]), ([hx, -hy], [hx, hy]), ([hx, hy], [-hx, hy]), ([-hx, hy], [-hx, -hy])] {
        out.push(line(a, b, edge, 2.));
    }
    out
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    /// Shown as the 3D Print workspace (a side panel with steps) rather than
    /// the Slice & Export window.
    pub workspace: bool,
    pub step: Step,
    /// Something to hand to the app: STL or 3MF export.
    pub request: Option<crate::modeling::Request>,
    /// The 3D Print workspace's bed and tilt. Print setup only: the model
    /// itself never changes.
    pub bed: Bed,
    pub tilt: Tilt,
    /// What the toolpath and layer lines were worked out for, to redo them
    /// when the tilt or the parts change.
    print_key: u64,
    /// Material and quality for direct slicing; its fit allowance feeds Fit Check.
    pub profile: PrintProfile,
    confirmed: bool,
    last: Option<PathBuf>,
    previews: Vec<Scratch>,
    job: Option<mpsc::Receiver<Result<(PathBuf, SliceStats), String>>>,
    message: Option<String>,
    /// Layer lines and the toolpath preview.
    pub preview: crate::print_preview::Preview,
    preview_job: Option<(Vec<BodyId>, mpsc::Receiver<Result<String, String>>)>,
    preview_message: Option<String>,
    /// What a 1 kg spool costs (SGD), for the cost estimate.
    spool_sgd: f64,
    /// The ways up worked out for one body, best first.
    orient: Option<(BodyId, Vec<crate::orient::Choice>)>,
    /// A turn the user chose, for the app to apply to the document.
    pub turn: Option<(BodyId, cad_model::Motion, String)>,
    /// "Make printer test kit" was pressed: the app adds it to the document.
    pub make_kit: bool,
}

impl Panel {
    /// The tilt in use: only inside the 3D Print workspace.
    fn active_tilt(&self) -> Tilt {
        if self.workspace { self.tilt } else { [0.; 2] }
    }

    /// The parts as they'll print (shown or selected ones, tilted in the
    /// workspace), as their own document so nothing touches the real one.
    pub fn print_set(&self, doc: &Document, selected: &[BodyId]) -> Result<Document, String> {
        Ok(Document::from_bodies(tilted(&bodies(doc, selected)?, self.active_tilt())?))
    }

    /// What the viewport draws in the 3D Print workspace: the shown parts
    /// tilted as they'll print. Outside it, unchanged.
    pub fn displayed(&self, shown: Vec<(BodyId, Body)>) -> Vec<(BodyId, Body)> {
        let tilt = self.active_tilt();
        if tilt.iter().all(|t| t.abs() < 1e-9) {
            return shown;
        }
        let bodies: Vec<Body> = shown.iter().map(|(_, b)| b.clone()).collect();
        match tilted(&bodies, tilt) {
            Ok(turned) => shown.into_iter().map(|(id, _)| id).zip(turned).collect(),
            Err(_) => shown,
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn open_in_cura(
        &mut self,
        doc: &Document,
        selected: &[BodyId],
        kernel: &OcctKernel,
    ) -> Result<String, String> {
        let app = cura_app()?;
        let set = self.print_set(doc, selected)?;
        let (stl, _) = prepared(set.bodies().to_vec(), kernel)?;
        let dir = Scratch::new(&std::env::temp_dir()).map_err(show)?;
        let path = dir.path().join("Plonk model.stl");
        fs::write(&path, stl).map_err(show)?;
        open_in_cura(&app, &path)?;
        self.previews.push(dir);
        Ok("Opened the model in Cura. Choose your printer and preset there.".into())
    }

    /// Slice in the background just to look at the toolpaths.
    fn start_preview(&mut self, doc: &Document, selected: &[BodyId]) -> Result<(), String> {
        let ids: Vec<BodyId> = doc
            .ids()
            .filter(|&id| doc.is_body_shown(id) && (selected.is_empty() || selected.contains(&id)))
            .collect();
        if matches!(self.bed, Bed::Custom { .. }) && self.workspace {
            return Err("The toolpath preview slices with the tested Ender-3 settings, so it's off for a custom bed.".into());
        }
        let bodies = self.print_set(doc, selected)?.bodies().to_vec();
        let app = cura_app()?;
        let profile = self.profile;
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("cura-preview".into())
            .spawn(move || {
                let _ = send.send(slice_gcode(&app, bodies, profile).map(|(gcode, _)| gcode));
            })
            .map_err(show)?;
        self.preview_job = Some((ids, receive));
        self.preview_message = None;
        Ok(())
    }

    /// Lines for the 3D view: layer lines or toolpaths, and the bed in the
    /// workspace. All for the parts as they'll print.
    pub fn preview_lines(
        &mut self,
        doc: &Document,
        kernel: &OcctKernel,
        selected: &[BodyId],
        view: crate::camera::View,
    ) -> Vec<crate::camera::Line> {
        if !self.open {
            return Vec::new();
        }
        let Ok(set) = self.print_set(doc, selected) else {
            return Vec::new();
        };
        // Redo the layer lines when the parts or the tilt change.
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for b in set.bodies() {
                format!("{b:?}").hash(&mut h);
            }
            h.finish()
        };
        if key != self.print_key {
            self.print_key = key;
            self.preview.forget();
        }
        let ids: Vec<BodyId> = set.ids().collect();
        let layer = self.profile.quality().layer_mm;
        let mut lines = self.preview.lines(&set, kernel, &ids, layer, view);
        if self.workspace {
            let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for b in set.bodies() {
                if let Ok((l, h)) = crate::mold::bounds(kernel, b) {
                    for k in 0..3 {
                        low[k] = low[k].min(l[k]);
                        high[k] = high[k].max(h[k]);
                    }
                }
            }
            if low[0].is_finite() {
                let palette = crate::theme::colours::active();
                let accent = print_look(egui::Color32::BLACK, palette.accent()).accent;
                let to_f = |c: egui::Color32| [c.r(), c.g(), c.b()].map(|v| {
                    let x = v as f32 / 255.;
                    if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
                });
                let edge = to_f(accent);
                let grid = edge.map(|v| v * 0.45);
                lines.extend(bed_lines(low, high, self.bed.plate(), view, edge, grid));
            }
        }
        lines
    }

    pub fn draw(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        kernel: &OcctKernel,
        selected: &[BodyId],
    ) -> bool {
        let count = body_count(doc, selected);
        if let Some((ids, receiver)) = &self.preview_job {
            match receiver.try_recv() {
                Ok(Ok(gcode)) => {
                    let path = crate::print_preview::parse(&gcode);
                    let ids = ids.clone();
                    // Line the toolpath up with the parts as they print (tilted
                    // in the workspace), and hide the real ones while it shows.
                    match self.print_set(doc, selected) {
                        Ok(set) => {
                            let set_ids: Vec<BodyId> = set.ids().collect();
                            self.preview.set_toolpath(&set, kernel, set_ids, path);
                            self.preview.bodies = ids;
                        }
                        Err(e) => self.preview_message = Some(e),
                    }
                    self.preview_job = None;
                }
                Ok(Err(error)) => {
                    self.preview_message = Some(format!("Couldn't slice: {error}"));
                    self.preview_job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.preview_job = None,
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(200)),
            }
        }
        if self.preview.playing {
            self.preview.tick();
            ctx.request_repaint_after(Duration::from_millis(60));
        }
        if !self.open {
            // Closing the panel clears the preview from the model.
            self.preview.toolpath = None;
        }
        let mut preview_now = false;
        if let Some(receiver) = &self.job {
            match receiver.try_recv() {
                Ok(Ok((path, stats))) => {
                    let per_gram = (if self.spool_sgd > 0. {
                        self.spool_sgd
                    } else {
                        25.
                    }) / 1000.;
                    self.message = Some(format!(
                        "Saved {} · {} layers · about {} min\nPart {:.2} g (S${:.2}) · Support {:.2} g (S${:.2})",
                        path.file_name()
                            .unwrap_or_else(|| path.as_os_str())
                            .to_string_lossy(),
                        stats.layers,
                        stats.seconds.div_ceil(60), stats.part_g, stats.part_g * per_gram, stats.support_g, stats.support_g * per_gram
                    ));
                    self.last = Some(path);
                    self.job = None;
                }
                Ok(Err(error)) => {
                    self.message = Some(format!("Slicing failed: {error}"));
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.message = Some("The slicing worker stopped before finishing.".into());
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut start = false;
        let busy = self.busy();
        let mut open = self.open;
        if self.workspace {
            self.open = true;
            let frame = crate::theme::sidebar_frame(ctx);
            let look = print_look(frame.fill, ctx.style().visuals.selection.bg_fill);
            egui::SidePanel::right("print-workspace")
                .default_width(290.)
                .width_range(250. ..=380.)
                .resizable(true)
                .show_separator_line(false)
                .frame(frame.fill(look.panel))
                .show(ctx, |ui| {
                    ui.style_mut().wrap = Some(true);
                    if let Some(text) = look.text {
                        ui.visuals_mut().override_text_color = Some(text);
                        ui.visuals_mut().selection.bg_fill = look.accent;
                        ui.visuals_mut().widgets.active.bg_fill = look.accent;
                    }
                    let accent = look.accent;
                    ui.horizontal(|ui| {
                        ui.heading("3D Print");
                    });
                    ui.label(egui::RichText::new(PROFILE).weak());
                    // Prepare → Preview → Export.
                    ui.horizontal(|ui| {
                        for (k, step) in Step::ALL.into_iter().enumerate() {
                            if k > 0 {
                                ui.weak("›");
                            }
                            let here = self.step == step;
                            let text = egui::RichText::new(format!("{} {}", k + 1, step.label()));
                            // White or near-black on the accent, whichever reads in this theme.
                            let on_accent = {
                                let [r, g, b, _] = accent.to_array();
                                let light = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
                                if light > 150. { egui::Color32::from_rgb(28, 28, 30) } else { egui::Color32::WHITE }
                            };
                            let text = if here { text.strong().color(on_accent) } else { text };
                            let button = egui::Button::new(text).fill(if here { accent } else { egui::Color32::TRANSPARENT });
                            if ui.add(button).clicked() {
                                self.step = step;
                            }
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                        match self.step {
                            Step::Prepare => {
                                self.prepare_ui(ui, doc, kernel, selected, count);
                            }
                            Step::Preview => self.preview_ui(ui, &mut preview_now),
                            Step::Export => self.export_ui(ui, doc, kernel, selected, count, busy, &mut start),
                        }
                        if let Some(next) = self.step.next() {
                            ui.add_space(8.);
                            if ui.button(format!("Next: {} ›", next.label())).clicked() {
                                self.step = next;
                            }
                        }
                    });
                });
            open = true;
        } else {
            egui::Window::new("Slice & Export")
                .open(&mut open)
                .default_width(380.)
                .vscroll(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    self.prepare_ui(ui, doc, kernel, selected, count);
                    ui.separator();
                    self.export_ui(ui, doc, kernel, selected, count, busy, &mut start);
                    ui.separator();
                    self.preview_ui(ui, &mut preview_now);
                });
        }
        self.open = open;
        if preview_now {
            if let Err(error) = self.start_preview(doc, selected) {
                self.preview_message = Some(error);
            }
        }
        start
    }

    /// Printer, material and quality, which way up, and the printer test kit.
    fn prepare_ui(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &OcctKernel, selected: &[BodyId], count: usize) {
        let units = if count == 1 { "body" } else { "bodies" };
        ui.label(format!("{count} {units} · centred on the plate"));
        if !self.workspace {
            ui.heading(PROFILE);
        }
        if self.profile.ui(ui) {
            self.preview_job = None;
            self.preview_message = None;
            self.preview.toolpath = None;
            self.orient = None;
            self.confirmed = false;
            self.profile.save();
        }
        ui.label(egui::RichText::new(self.profile.summary()).weak());
        if self.workspace {
            ui.separator();
            self.setup_ui(ui, doc, kernel, selected);
        }
        ui.separator();
        self.orient_ui(ui, doc, kernel, selected);
        ui.separator();
        if crate::calibration::ui(ui) {
            self.make_kit = true;
        }
    }

    /// The bed and the print-only tilt (3D Print workspace).
    fn setup_ui(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &OcctKernel, selected: &[BodyId]) {
        ui.strong("Bed");
        ui.horizontal(|ui| {
            let custom = matches!(self.bed, Bed::Custom { .. });
            if ui.selectable_label(!custom, "Ender-3").on_hover_text("220 × 220 mm plate. The tested printer: Plonk makes its G-code").clicked() {
                self.bed = Bed::Ender3;
            }
            if ui.selectable_label(custom, "Custom FDM").on_hover_text("Any printer: check the fit here, slice in its own slicer").clicked() && !custom {
                self.bed = Bed::Custom { width: 256., depth: 256., height: 256. };
            }
        });
        if let Bed::Custom { width, depth, height } = &mut self.bed {
            ui.horizontal(|ui| {
                for (label, v) in [("W", width), ("D", depth), ("H", height)] {
                    ui.label(label);
                    ui.add(egui::DragValue::new(v).speed(1.).clamp_range(20. ..=2000.).suffix(" mm").custom_parser(crate::params::parse));
                }
            });
            ui.weak("Plonk shows and checks the fit; slice it with the printer's own slicer (Export step).");
        }
        ui.strong("Tilt for printing");
        let before = self.tilt;
        ui.horizontal(|ui| {
            if ui.selectable_label(self.tilt == [0., 0.], "Flat").clicked() {
                self.tilt = [0., 0.];
            }
            if ui.selectable_label(self.tilt == [90., 0.], "On its side").on_hover_text("Turned 90° about X").clicked() {
                self.tilt = [90., 0.];
            }
        });
        ui.horizontal(|ui| {
            ui.label("X");
            ui.add(egui::DragValue::new(&mut self.tilt[0]).speed(1.).clamp_range(-180. ..=180.).suffix("°").custom_parser(crate::params::parse));
            ui.label("Y");
            ui.add(egui::DragValue::new(&mut self.tilt[1]).speed(1.).clamp_range(-180. ..=180.).suffix("°").custom_parser(crate::params::parse));
        });
        if self.tilt != before {
            // The old toolpath was sliced the other way up.
            self.preview.toolpath = None;
            self.orient = None;
        }
        ui.weak("For printing only: your model isn't turned or changed.");
        if let Ok(set) = self.print_set(doc, selected) {
            let (size, over) = fit(set.bodies(), kernel, self.bed);
            let room = self.bed.envelope();
            let text = format!(
                "Print size {:.1} × {:.1} × {:.1} mm (room {:.0} × {:.0} × {:.0})",
                size[0], size[1], size[2], room[0], room[1], room[2]
            );
            if over.is_empty() {
                ui.label(egui::RichText::new(format!("{text} ✓")).weak());
            } else {
                ui.colored_label(egui::Color32::from_rgb(240, 110, 100), format!("Too big in {}: {text}", over.join(" and ")));
            }
        }
    }

    /// The parts as they'll print, saved as 3MF or STL (in the workspace,
    /// with the tilt; the model itself isn't changed).
    fn export_mesh(&mut self, doc: &Document, kernel: &OcctKernel, selected: &[BodyId], three_mf: bool) {
        let result = (|| -> Result<Option<String>, String> {
            let set = self.print_set(doc, selected)?;
            for b in set.bodies() {
                kernel.evaluate(b).as_ref().as_ref().map_err(Clone::clone)?;
            }
            let (bytes, what) = if three_mf {
                let f = cad_io::write_3mf(&set, kernel)?;
                (f.bytes, format!("{} part{}", f.objects, if f.objects == 1 { "" } else { "s" }))
            } else {
                let (bytes, check) = cad_io::prepare_stl(&set, kernel)?;
                (bytes, format!("{} triangles", check.triangles))
            };
            let ext = if three_mf { "3mf" } else { "stl" };
            let Some(path) = rfd::FileDialog::new()
                .set_title("Export for printing")
                .set_file_name(format!("Plonk print.{ext}"))
                .add_filter(ext.to_uppercase(), &[ext])
                .save_file()
            else {
                return Ok(None);
            };
            fs::write(&path, bytes).map_err(show)?;
            let tilt = self.active_tilt();
            let turned = if tilt == [0., 0.] { String::new() } else { format!(", tilted X {}° Y {}°", tilt[0], tilt[1]) };
            Ok(Some(format!("Saved {} ({what}{turned})", path.display())))
        })();
        match result {
            Ok(Some(m)) => self.message = Some(m),
            Ok(None) => {}
            Err(e) => self.message = Some(format!("Couldn't export: {e}")),
        }
    }

    /// Save G-code with the tested preset, or hand the part to another slicer.
    fn export_ui(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &OcctKernel, selected: &[BodyId], count: usize, busy: bool, start: &mut bool) {
        let custom = self.workspace && matches!(self.bed, Bed::Custom { .. });
        if custom {
            ui.colored_label(
                egui::Color32::from_rgb(240, 160, 90),
                "G-code is only for the tested Ender-3. For this custom bed, export a 3MF or STL and slice it with the printer's own slicer.",
            );
        }
        ui.label("Skirt around the first layer. For other printers or presets, use Open in Cura or export a 3MF.");
        let preset = format!("Use this Ender-3 / {} preset", self.profile.material().name);
        ui.checkbox(&mut self.confirmed, preset);
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("CuraEngine is slicing…");
            });
        }
        if ui
            .add_enabled(self.confirmed && !busy && count > 0 && !custom, egui::Button::new("Slice & Save G-code…"))
            .clicked()
        {
            *start = true;
        }
        if let Some(message) = &self.message {
            ui.label(message);
        }
        if let Some(path) = &self.last {
            if ui.button("Preview saved G-code in Cura").clicked() {
                if let Err(error) = cura_app().and_then(|app| open_in_cura(&app, path)) {
                    self.message = Some(error);
                }
            }
        }
        if self.workspace {
            ui.separator();
            ui.strong("Other slicers");
            if self.tilt != [0., 0.] {
                ui.weak(format!("These export the parts tilted X {}° Y {}°, as on the bed.", self.tilt[0], self.tilt[1]));
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Export 3MF…").on_hover_text("Each part as its own object, in mm: Cura, PrusaSlicer, Bambu Studio").clicked() {
                    self.export_mesh(doc, kernel, selected, true);
                }
                if ui.button("Export STL…").on_hover_text("A mesh for any slicer").clicked() {
                    self.export_mesh(doc, kernel, selected, false);
                }
                if ui.button("Open in Cura").on_hover_text("Choose any printer and preset there").clicked() {
                    self.request = Some(crate::modeling::Request::OpenCura);
                }
            });
        }
    }

    /// "Best way up": score the six ways the part can sit on the bed.
    fn orient_ui(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &OcctKernel, selected: &[BodyId]) {
        use cad_model::Tessellator;
        ui.strong("Best way up");
        let shown: Vec<BodyId> = doc
            .ids()
            .filter(|&id| doc.is_body_shown(id) && (selected.is_empty() || selected.contains(&id)))
            .collect();
        let [id] = shown[..] else {
            ui.weak("Select one part to find its best way up.");
            return;
        };
        if self.orient.as_ref().is_some_and(|(o, _)| *o != id) {
            self.orient = None;
        }
        if ui
            .button("Find the best way up")
            .on_hover_text("Tries all six sides on the bed: supports, print height and how much touches the bed")
            .clicked()
        {
            let Some(index) = doc.index_of(id) else { return };
            let mesh = kernel.shared_mesh(&doc.bodies()[index]);
            let tris: Vec<crate::orient::Tri> =
                mesh.triangles.iter().map(|t| t.map(|i| mesh.vertices[i])).collect();
            if let Some(pivot) = crate::orient::pivot(doc, id) {
                self.orient = Some((id, crate::orient::choices(&tris, pivot, self.profile.supports)));
            }
        }
        let Some((_, choices)) = &self.orient else { return };
        let density = self.profile.material().density_kg_m3;
        if self.profile.supports == crate::print_profile::Supports::Off {
            ui.weak("Supports are off in every orientation.");
        } else if let Some(best) = choices.first() {
            ui.label(format!(
                "Least estimated support ({}): {}",
                self.profile.supports.label(),
                best.name
            ));
        }
        let mut chosen = None;
        for (rank, c) in choices.iter().take(3).enumerate() {
            ui.horizontal_wrapped(|ui| {
                let title = if rank == 0 { format!("★ {}", c.name) } else { c.name.to_owned() };
                ui.strong(title);
                let support = crate::orient::support_grams(c.support_mm3, density);
                let mut notes = c.notes.join(" · ");
                if support > 0.05 {
                    notes.push_str(&format!(" · ≈{support:.1} g of support"));
                }
                ui.label(egui::RichText::new(notes).weak());
                if c.degrees != 0. && ui.small_button("Turn it this way").clicked() {
                    chosen = Some(c.clone());
                }
            });
        }
        if let (Some(c), true) = (&chosen, self.workspace) {
            // In 3D Print: tilt for printing; the model stays as it is.
            self.tilt = match c.axis {
                0 => [c.degrees, 0.],
                1 => [0., c.degrees],
                _ => [0., 0.],
            };
            self.preview.toolpath = None;
            self.orient = None;
            return;
        }
        if let (Some(c), Some(pivot)) = (chosen, crate::orient::pivot(doc, id)) {
            let motion = cad_model::Motion::rotation(c.axis, c.degrees, pivot);
            self.turn = Some((id, motion, format!("Turned to print {}", c.name.to_lowercase())));
            self.orient = None;
        }
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui, preview_now: &mut bool) {
        use crate::print_preview::{duration, grams, Kind};
        ui.strong("Preview");
        ui.checkbox(&mut self.preview.layer_lines, "Show layer lines on the model")
            .on_hover_text("Every layer at this quality's height. Red lines are overhangs past 45°, before slicing.");
        ui.checkbox(&mut self.preview.supports, "Show where supports would go")
            .on_hover_text("Orange pillars from each overhang down to the bed");
        if self.preview.supports {
            let g = crate::orient::support_grams(self.preview.support_mm3, self.profile.material().density_kg_m3);
            if g < 0.05 {
                ui.weak("No supports needed this way up.");
            } else {
                ui.weak(format!(
                    "Supports would add about {g:.1} g (≈ S${:.2}). Slice for the actual amount.",
                    g / 1000. * if self.spool_sgd > 0. { self.spool_sgd } else { 25. }
                ));
            }
        }
        if self.preview.layer_lines && self.preview.overhang_mm2 > 0.5 {
            ui.colored_label(
                egui::Color32::from_rgb(250, 120, 110),
                format!(
                    "{:.0} mm² of overhang past 45° (in red). Try turning the part or adding supports.",
                    self.preview.overhang_mm2
                ),
            );
        }
        ui.horizontal(|ui| {
            if self.preview_job.is_some() {
                ui.spinner();
                ui.label("Slicing for the preview…");
            } else if ui
                .button(if self.preview.toolpath.is_some() { "Slice again" } else { "Slice preview" })
                .on_hover_text("Slice with CuraEngine and show the real toolpaths on the model")
                .clicked()
            {
                *preview_now = true;
            }
            if self.preview.toolpath.is_some() && ui.button("Hide toolpaths").clicked() {
                self.preview.toolpath = None;
            }
        });
        if let Some(message) = &self.preview_message {
            ui.colored_label(egui::Color32::LIGHT_RED, message);
        }
        let material = self.profile.material();
        let Some(path) = &self.preview.toolpath else {
            return;
        };
        let layers = path.layers.len();
        let weight = grams(path.filament_mm, material.density_kg_m3);
        if self.spool_sgd <= 0. {
            self.spool_sgd = 25.;
        }
        ui.label(format!(
            "{} · {:.1} g of {} · {:.2} m of filament",
            duration(path.seconds),
            weight,
            material.name,
            path.filament_mm / 1000.
        ));
        for (label, mm) in [
            ("Part", path.part_mm),
            ("Support", path.support_mm),
            (
                "Skirt",
                (path.filament_mm - path.part_mm - path.support_mm).max(0.),
            ),
        ] {
            let g = grams(mm, material.density_kg_m3);
            ui.label(format!(
                "{label} · {g:.2} g · S${:.2}",
                g * self.spool_sgd / 1000.
            ));
        }
        ui.horizontal(|ui| {
            ui.label(format!("≈ S${:.2}", weight / 1000. * self.spool_sgd));
            ui.label("at");
            ui.add(egui::DragValue::new(&mut self.spool_sgd).prefix("S$").suffix(" / kg").speed(0.5).clamp_range(1. ..=500.));
        });
        ui.horizontal(|ui| {
            let play = if self.preview.playing { "Pause" } else { "Play" };
            if ui.button(play).clicked() {
                if !self.preview.playing && self.preview.layer >= layers {
                    self.preview.layer = 1;
                }
                self.preview.playing = !self.preview.playing;
            }
            ui.add(egui::Slider::new(&mut self.preview.layer, 1..=layers.max(1)).text(format!("of {layers}")))
                .on_hover_text("Layers shown: drag to see inside the print");
        });
        ui.horizontal_wrapped(|ui| {
            for kind in Kind::SHOWN {
                let mut on = !self.preview.hidden.contains(&kind);
                let [r, g, b] = kind.colour().map(|c| (c * 255.) as u8);
                if ui
                    .checkbox(&mut on, egui::RichText::new(kind.label()).color(egui::Color32::from_rgb(r, g, b)))
                    .changed()
                {
                    if on {
                        self.preview.hidden.retain(|k| *k != kind);
                    } else {
                        self.preview.hidden.push(kind);
                    }
                }
            }
        });
    }

    pub fn start(
        &mut self,
        doc: &Document,
        selected: &[BodyId],
        path: PathBuf,
    ) -> Result<(), String> {
        if matches!(self.bed, Bed::Custom { .. }) && self.workspace {
            return Err("Plonk only makes G-code for the tested Ender-3. Export a 3MF or STL for this printer.".into());
        }
        let bodies = self.print_set(doc, selected)?.bodies().to_vec();
        let app = cura_app()?;
        let profile = self.profile;
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("cura-slice".into())
            .spawn(move || {
                let result = slice(&app, bodies, &path, profile).map(|stats| (path, stats));
                let _ = send.send(result);
            })
            .map_err(show)?;
        self.job = Some(receive);
        self.message = None;
        Ok(())
    }

    pub fn report(&mut self, message: String) {
        self.message = Some(message);
    }
}

pub fn body_count(doc: &Document, selected: &[BodyId]) -> usize {
    print_bodies(doc, selected).count()
}

fn print_bodies<'a>(doc: &'a Document, selected: &'a [BodyId]) -> impl Iterator<Item = &'a Body> {
    doc.ids().zip(doc.bodies()).filter_map(move |(id, body)| {
        (doc.is_body_shown(id) && (selected.is_empty() || selected.contains(&id))).then_some(body)
    })
}

fn bodies(doc: &Document, selected: &[BodyId]) -> Result<Vec<Body>, String> {
    let bodies: Vec<_> = print_bodies(doc, selected).cloned().collect();
    if bodies.is_empty() {
        return Err(
            "Select a visible solid, or clear the selection to use all visible solids.".into(),
        );
    }
    Ok(bodies)
}

fn prepared(bodies: Vec<Body>, kernel: &OcctKernel) -> Result<(Vec<u8>, cad_io::StlCheck), String> {
    for body in &bodies {
        kernel
            .evaluate(body)
            .as_ref()
            .as_ref()
            .map_err(Clone::clone)?;
    }
    cad_io::prepare_stl(&Document::from_bodies(bodies), kernel)
}

fn cura_app() -> Result<PathBuf, String> {
    let name = "UltiMaker Cura.app";
    let user_apps = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join("Applications").join(name));
    if !cfg!(target_os = "macos") {
        return Err("Cura handoff and direct slicing are currently supported on macOS.".into());
    }
    std::iter::once(PathBuf::from(CURA))
        .chain(user_apps)
        .find(|app| app.join("Contents/Info.plist").is_file())
        .ok_or_else(|| format!("Install {name} in Applications and try again."))
}

fn open_in_cura(app: &Path, file: &Path) -> Result<(), String> {
    let output = Command::new("/usr/bin/open")
        .arg("-a")
        .arg(app)
        .arg(file)
        .output()
        .map_err(show)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Could not open Cura: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn show(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[derive(Debug)]
struct SliceStats {
    layers: usize,
    seconds: u64,
    part_g: f64,
    support_g: f64,
}

fn slice(
    app: &Path,
    bodies: Vec<Body>,
    path: &Path,
    profile: PrintProfile,
) -> Result<SliceStats, String> {
    let (gcode, mut stats) = slice_gcode(app, bodies, profile)?;
    (stats.part_g, stats.support_g) =
        crate::print_preview::weights(&gcode, profile.material().density_kg_m3);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staged = Scratch::new(parent).map_err(show)?;
    let file = staged.path().join("sliced.gcode");
    fs::write(&file, gcode).map_err(show)?;
    fs::rename(file, path).map_err(show)?;
    Ok(stats)
}

/// Slice with the installed CuraEngine and return the checked G-code.
fn slice_gcode(
    app: &Path,
    bodies: Vec<Body>,
    profile: PrintProfile,
) -> Result<(String, SliceStats), String> {
    let resources = app.join("Contents/Resources");
    let engine = resources.join("CuraEngine");
    let version = Command::new(&engine).arg("help").output().map_err(show)?;
    if !engine_supported(&version) {
        return Err("This preset was verified with CuraEngine 5.13.0. Use Open in Cura for another version.".into());
    }
    let definitions = resources.join("share/cura/resources/definitions");
    let extruders = resources.join("share/cura/resources/extruders");
    let machine = definitions.join("creality_ender3.def.json");
    let extruder = extruders.join("creality_base_extruder_0.def.json");
    if !machine.is_file() || !extruder.is_file() {
        return Err("The installed Cura is missing the Ender-3 definitions.".into());
    }
    let (mesh, check) = prepared(bodies, &OcctKernel::default())?;
    let size = [0, 1, 2].map(|i| check.high[i] - check.low[i]);
    // Keep a margin for the skirt and end-code lift, inside the physical bed.
    if size
        .into_iter()
        .zip([196., 196., 240.])
        .any(|(size, limit)| !(0.0..=limit).contains(&size))
    {
        return Err(
            "The centred print exceeds this preset's 196 × 196 × 240 mm model envelope.".into(),
        );
    }
    let dir = Scratch::new(&std::env::temp_dir()).map_err(show)?;
    let input = dir.path().join("model.stl");
    let raw = dir.path().join("toolpath.gcode");
    let log = dir.path().join("engine.log");
    fs::write(&input, mesh).map_err(show)?;
    let log_file = File::create(&log).map_err(show)?;
    let mut cmd = Command::new(engine);
    cmd.env(
        "CURA_ENGINE_SEARCH_PATH",
        std::env::join_paths([definitions, extruders]).map_err(show)?,
    )
    .args(["slice", "-m2", "-j"])
    .arg(machine);
    let (machine_settings, extruder_settings) = profile.settings();
    let fixed = [
        "infill_sparse_density=20",
        "infill_line_distance=2",
        "adhesion_type=skirt",
        "roofing_layer_count=0",
        "flooring_layer_count=0",
        "center_object=true",
        &format!("machine_end_gcode={END_CODE}"),
    ];
    for setting in fixed
        .iter()
        .copied()
        .chain(machine_settings.iter().map(String::as_str))
    {
        cmd.args(["-s", setting]);
    }
    cmd.args(["-e0", "-j"]).arg(extruder);
    let nozzle = ["machine_nozzle_size=0.4", "material_diameter=1.75"];
    for setting in nozzle
        .iter()
        .copied()
        .chain(extruder_settings.iter().map(String::as_str))
    {
        cmd.args(["-s", setting]);
    }
    let mut child = cmd
        .arg("-o")
        .arg(&raw)
        .arg("-l")
        .arg(&input)
        .stdin(Stdio::null())
        .stdout(log_file.try_clone().map_err(show)?)
        .stderr(log_file)
        .spawn()
        .map_err(show)?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(show)? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(120) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("CuraEngine did not finish within two minutes.".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let log = fs::read_to_string(log).map_err(show)?;
    let failures: Vec<_> = log
        .lines()
        .filter(|line| line.contains("[error]"))
        .collect();
    if !status.success() || !failures.is_empty() {
        return Err(failures.last().map_or_else(
            || format!("CuraEngine exited with {status}."),
            |line| (*line).to_owned(),
        ));
    }
    let gcode = fs::read_to_string(raw).map_err(show)?;
    check_slice(&gcode, &log)
}

fn engine_supported(output: &Output) -> bool {
    [&output.stdout, &output.stderr].into_iter().any(|bytes| {
        String::from_utf8_lossy(bytes)
            .lines()
            .any(|line| line.trim() == "Cura_SteamEngine version 5.13.0")
    })
}

fn check_slice(gcode: &str, log: &str) -> Result<(String, SliceStats), String> {
    let incomplete = || "CuraEngine did not produce a complete Ender-3 toolpath.".to_owned();
    let listed = gcode
        .lines()
        .find_map(|line| line.strip_prefix(";LAYER_COUNT:"))
        .and_then(|count| count.parse::<usize>().ok())
        .ok_or_else(incomplete)?;
    let mut layers = 0;
    let mut extrusion = false;
    for line in gcode.lines() {
        if line.starts_with(";LAYER:") {
            layers += 1;
        }
        let code = line.split(';').next().unwrap_or_default();
        if code.contains(['{', '}']) {
            return Err("CuraEngine left a machine command unresolved.".into());
        }
        extrusion |= layers > 0
            && code.starts_with("G1 ")
            && code
                .split_ascii_whitespace()
                .any(|word| word.starts_with('E'))
            && code
                .split_ascii_whitespace()
                .any(|word| word.starts_with(['X', 'Y']));
    }
    if layers == 0 || listed != layers || !extrusion || !gcode.trim_end().ends_with(";End of Gcode")
    {
        return Err(incomplete());
    }
    let seconds = log
        .lines()
        .find_map(|line| line.split_once("Print time (s): "))
        .and_then(|(_, time)| time.parse().ok())
        .ok_or_else(incomplete)?;
    // CuraEngine writes a placeholder header to the file and prints the real summary to its log.
    let (_, measured) = log.rsplit_once(";FLAVOR:Marlin\n").ok_or_else(incomplete)?;
    let (header, _) = measured.split_once("\n\n").ok_or_else(incomplete)?;
    let (_, toolpath) = gcode.split_once("\n\n").ok_or_else(incomplete)?;
    if !header.contains(";TARGET_MACHINE.NAME:Creality Ender-3") {
        return Err(incomplete());
    }
    Ok((
        format!(";FLAVOR:Marlin\n{header}\n\n{toolpath}"),
        SliceStats {
            layers,
            seconds,
            part_g: 0.,
            support_g: 0.,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block_doc() -> Document {
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([10., 20., 0.], 30., 20., 5.).unwrap());
        doc
    }

    #[test]
    fn tilt_is_for_printing_only_and_never_changes_the_model() {
        let kernel = OcctKernel::default();
        let doc = block_doc();
        let before = (doc.bodies().to_vec(), doc.history_depth());
        let mut panel = Panel { workspace: true, tilt: [90., 0.], ..Panel::default() };
        let set = panel.print_set(&doc, &[]).unwrap();
        // On its side: 30 wide, 5 deep, 20 tall.
        let (size, over) = fit(set.bodies(), &kernel, Bed::Ender3);
        assert!((size[0] - 30.).abs() < 1e-6 && (size[1] - 5.).abs() < 1e-6 && (size[2] - 20.).abs() < 1e-6, "{size:?}");
        assert!(over.is_empty());
        // The viewport shows it turned in the workspace, under the same id.
        let shown: Vec<(BodyId, Body)> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let drawn = panel.displayed(shown.clone());
        assert_eq!(drawn[0].0, shown[0].0);
        assert_ne!(drawn[0].1, shown[0].1);
        // Leaving the workspace: everything is as it was.
        panel.workspace = false;
        assert_eq!(panel.displayed(shown.clone()), shown);
        assert_eq!(panel.print_set(&doc, &[]).unwrap().bodies(), doc.bodies());
        assert_eq!((doc.bodies().to_vec(), doc.history_depth()), before);
    }

    #[test]
    fn exported_mesh_is_the_tilted_part() {
        let kernel = OcctKernel::default();
        let doc = block_doc();
        let panel = Panel { workspace: true, tilt: [0., 90.], ..Panel::default() };
        let set = panel.print_set(&doc, &[]).unwrap();
        let (bytes, _) = cad_io::prepare_stl(&set, &kernel).unwrap();
        let mesh = cad_io::read_stl(&bytes).unwrap();
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for t in &mesh {
            for p in t {
                for k in 0..3 {
                    lo[k] = lo[k].min(f64::from(p[k]));
                    hi[k] = hi[k].max(f64::from(p[k]));
                }
            }
        }
        let size: Vec<f64> = (0..3).map(|k| hi[k] - lo[k]).collect();
        // Turned 90° about Y: 5 wide, 20 deep, 30 tall.
        assert!((size[0] - 5.).abs() < 1e-3 && (size[1] - 20.).abs() < 1e-3 && (size[2] - 30.).abs() < 1e-3, "{size:?}");
    }

    #[test]
    fn custom_beds_check_the_fit_but_never_make_g_code() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 300., 20., 5.).unwrap());
        // Too wide for the Ender-3, fine on a 350 mm custom bed.
        let (_, over) = fit(doc.bodies(), &kernel, Bed::Ender3);
        assert_eq!(over, vec!["width"]);
        let big = Bed::Custom { width: 350., depth: 350., height: 400. };
        assert!(fit(doc.bodies(), &kernel, big).1.is_empty());
        let mut panel = Panel { workspace: true, bed: big, ..Panel::default() };
        let gcode = panel.start(&doc, &[], std::env::temp_dir().join("never.gcode"));
        assert!(gcode.unwrap_err().contains("only makes G-code for the tested Ender-3"));
        assert!(panel.start_preview(&doc, &[]).is_err());
        assert!(!panel.busy(), "nothing was started");
        assert_eq!(big.plate(), [350., 350.]);
        assert_eq!(Bed::Ender3.envelope(), ENDER3_ENVELOPE);
    }

    #[test]
    #[ignore = "requires an installed CuraEngine 5.13.0 on macOS"]
    fn a_tilted_part_slices_the_way_it_shows() {
        let doc = block_doc();
        let app = cura_app().unwrap();
        let panel = Panel { workspace: true, tilt: [90., 0.], ..Panel::default() };
        let set = panel.print_set(&doc, &[]).unwrap();
        let (gcode, _) = slice_gcode(&app, set.bodies().to_vec(), PrintProfile::default()).unwrap();
        let path = crate::print_preview::parse(&gcode);
        // 20 mm tall at 0.2 mm layers: about 100 layers, not the flat 25.
        assert!((95..=105).contains(&path.layers.len()), "{} layers", path.layers.len());
    }

    #[test]
    fn the_steps_go_prepare_preview_export() {
        assert_eq!(Step::default(), Step::Prepare);
        assert_eq!(Step::Prepare.next(), Some(Step::Preview));
        assert_eq!(Step::Preview.next(), Some(Step::Export));
        assert_eq!(Step::Export.next(), None);
    }

    #[test]
    fn the_bed_is_220_square_centred_under_the_part_with_a_10mm_grid() {
        let camera = crate::camera::Camera::default();
        let part = Body::new([30., 40., 5.], [20., 10., 8.]).unwrap();
        let view = crate::camera::View::new(&[part], &camera, 1.);
        let lines = bed_lines([30., 40., 5.], [50., 50., 13.], BED_MM, view, [1., 0., 0.], [0.5, 0., 0.]);
        // 21 grid lines each way inside the edge, plus the 4 edges.
        assert_eq!(lines.len(), 21 * 2 + 4);
        assert_eq!(lines.iter().filter(|l| l.width == 2.).count(), 4);
        // The edge's corners sit 110 mm either side of the part's centre (40, 45).
        let corner = view.project([40. - 110., 45. - 110., 4.95]);
        let near = |a: [f32; 3]| (a[0] - corner[0]).abs() < 1e-4 && (a[1] - corner[1]).abs() < 1e-4;
        assert!(lines.iter().any(|l| near(l.a) || near(l.b)));
    }

    #[test]
    fn incomplete_or_unresolved_output_is_rejected() {
        let log =
            ";FLAVOR:Marlin\n;TIME:12\n;TARGET_MACHINE.NAME:Creality Ender-3\n\nPrint time (s): 12";
        let sample =
            ";FLAVOR:Marlin\n;TIME:6666\n\n;LAYER_COUNT:1\n;LAYER:0\nG1 X1 E1\n;End of Gcode";
        let (result, stats) = check_slice(sample, log).unwrap();
        assert!(result.contains(";TIME:12"));
        assert_eq!((stats.layers, stats.seconds), (1, 12));
        assert!(check_slice(&sample.replace("X1", "X{value}"), log).is_err());
        assert!(check_slice(&sample.replace("COUNT:1", "COUNT:2"), log).is_err());
        assert!(check_slice(&sample.replace(" E1", ""), log).is_err());
    }

    #[test]
    #[ignore = "requires an installed CuraEngine 5.13.0 on macOS"]
    fn slice_t_supports_with_installed_cura() {
        use crate::print_profile::Supports;
        use cad_model::{Curve, Profile};
        let pts = [
            [0., 30.],
            [40., 30.],
            [40., 22.],
            [24., 22.],
            [24., 0.],
            [16., 0.],
            [16., 22.],
            [0., 22.],
        ];
        let point = |i: usize| [pts[i % 8][0], 0., pts[i % 8][1]];
        let body = Body::extrude_profile(
            Profile {
                curves: (0..8)
                    .map(|i| Curve::Line {
                        a: point(i),
                        b: point(i + 1),
                    })
                    .collect(),
                normal: [0., 1., 0.],
            },
            10.,
        )
        .unwrap();
        let app = cura_app().unwrap();
        for supports in Supports::ALL {
            let (code, _) = slice_gcode(
                &app,
                vec![body.clone()],
                PrintProfile {
                    supports,
                    ..Default::default()
                },
            )
            .unwrap();
            let toolpath = crate::print_preview::parse(&code);
            let paths = toolpath
                .layers
                .iter()
                .flatten()
                .filter(|s| s.kind == crate::print_preview::Kind::Support)
                .count();
            eprintln!(
                "{supports:?}: {paths} support moves, {:.2} mm support filament",
                toolpath.support_mm
            );
            assert_eq!(paths > 0, supports != Supports::Off);
            assert_eq!(toolpath.support_mm > 0., supports != Supports::Off);
            assert!(toolpath.part_mm > 0.);
        }
    }

    #[test]
    #[ignore = "requires an installed CuraEngine 5.13.0 on macOS"]
    fn slice_a_fit_coupon_with_installed_cura() {
        // The switch enclosure's knob-in-slot check, as a printable coupon.
        let kernel = OcctKernel::default();
        let (doc, study) = cad_fit::demo::switch_enclosure();
        let fit = &study.fits[0];
        let part = |i: usize| {
            let body = &doc.bodies()[doc.index_of(fit.features[i].body).unwrap()];
            cad_fit::Part::new(
                fit.features[i].body,
                &cad_model::Tessellator::shared_mesh(&kernel, body),
            )
        };
        let report = fit.evaluate([&part(0), &part(1)]).unwrap();
        let coupon = cad_fit::coupon::coupon(&report, [0.; 3]).unwrap();
        let folder = Scratch::new(&std::env::temp_dir()).unwrap();
        let path = folder.path().join("coupon.gcode");
        let stats = slice(
            &cura_app().unwrap(),
            coupon.bodies,
            &path,
            PrintProfile::default(),
        )
        .unwrap();
        // Plate 4 mm, bar 3 mm plus 8 mm tabs: 11 mm at 0.2 mm layers.
        assert_eq!(stats.layers, 55);
        eprintln!(
            "Coupon: {} layers · about {} min",
            stats.layers,
            stats.seconds.div_ceil(60)
        );
    }

    #[test]
    #[ignore = "requires an installed CuraEngine 5.13.0 on macOS"]
    fn slice_drilled_block_with_installed_cura() {
        let fixture = include_str!("../../../examples/drilled-block.cadscene");
        let mut doc = cad_io::decode(fixture).unwrap();
        let folder = Scratch::new(&std::env::temp_dir()).unwrap();
        let path = folder.path().join("drilled block.gcode");
        let app = cura_app().unwrap();
        let stats = slice(&app, doc.bodies().to_vec(), &path, PrintProfile::default()).unwrap();
        let gcode = fs::read_to_string(&path).unwrap();
        assert_eq!(stats.layers, 40);
        assert!(gcode.contains(";MAXZ:8"));
        assert!(gcode.contains("M109 S205"));
        assert!(gcode.contains("M190 S60"));
        eprintln!(
            "{} layers · {} s · {} bytes",
            stats.layers,
            stats.seconds,
            gcode.len()
        );
        if let Some(copy) = std::env::var_os("CASCADE_SLICE_TEST_OUTPUT") {
            fs::copy(&path, copy).unwrap();
        }

        let id = doc.ids().next().unwrap();
        doc.resize(id, [20., 10., 10.]).unwrap();
        let revised = slice(&app, doc.bodies().to_vec(), &path, PrintProfile::default()).unwrap();
        let revised_gcode = fs::read_to_string(&path).unwrap();
        assert_eq!(revised.layers, 50);
        assert!(revised_gcode.contains(";MAXZ:10"));
        assert!(revised_gcode.contains("M109 S205"));
        assert!(revised_gcode.contains("M190 S60"));
        eprintln!("Edited height re-sliced to {} layers", revised.layers);

        // PETG at fine quality: hotter, and 0.12 mm layers above a 0.2 mm first one.
        let petg = PrintProfile {
            material: 1,
            quality: 0,
            ..Default::default()
        };
        let fine = slice(&app, doc.bodies().to_vec(), &path, petg).unwrap();
        let fine_gcode = fs::read_to_string(&path).unwrap();
        assert!(fine_gcode.contains("M109 S235") && fine_gcode.contains("M190 S80"));
        assert_eq!(fine.layers, 1 + ((10. - 0.2) / 0.12_f64).round() as usize);
        eprintln!("PETG fine: {} layers · {} s", fine.layers, fine.seconds);
    }
}
