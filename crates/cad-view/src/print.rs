//! Send the current selection to the installed slicer or export a local print file.
use crate::diagnostics::{Diagnostics, Event, Operation, Outcome};
use crate::print_preview::{duration, grams, Kind, Toolpath};
use crate::print_profile::PrintProfile;
use crate::scratch::Scratch;
use cad_model::{Body, BodyId, Document, Tessellator};
use cad_occt::OcctKernel;
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    io::{Read, Write},
    process::{Child, Command, ExitStatus, Output, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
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
const CUSTOM_BED_RANGE: std::ops::RangeInclusive<f64> = 20. ..=2000.;
const ENDER3_BED_LABEL: &str = "Ender-3 (preset)";
const NEW_BED_LABEL: &str = "New custom bed…";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DryMaterial { #[default] Petg, Nylon }

/// A practical reminder window, not a moisture-content model. Higher RH
/// shortens the suggested time; values are clamped to keep the UI predictable.
fn dry_reminder_hours(material: DryMaterial, humidity_percent: f64) -> Option<u32> {
    if !humidity_percent.is_finite() { return None; }
    let humidity = humidity_percent.clamp(0., 100.);
    let base_hours = match material { DryMaterial::Petg => 24., DryMaterial::Nylon => 8. };
    Some((base_hours * 60. / (humidity + 20.)).round().max(1.) as u32)
}

fn dry_reminder_text(material: DryMaterial, humidity_percent: f64) -> Option<String> {
    let hours = dry_reminder_hours(material, humidity_percent)?;
    Some(format!("At {:.0}% RH, consider drying {} after about {hours} hours exposed. Heuristic reminder only; it does not measure filament moisture.", humidity_percent.clamp(0., 100.), match material { DryMaterial::Petg => "PETG", DryMaterial::Nylon => "nylon" }))
}

/// Clearance from an XY part bounding box to a bed whose lower-left corner is
/// (0, 0), ordered [left, right, front, back]. Negative values mean outside.
pub fn bed_margins(bounds: ([f64; 2], [f64; 2]), bed: [f64; 2]) -> Option<[f64; 4]> {
    let ([x0, y0], [x1, y1]) = bounds;
    if ![x0, y0, x1, y1, bed[0], bed[1]].iter().all(|v| v.is_finite())
        || x0 > x1 || y0 > y1 || bed[0] <= 0. || bed[1] <= 0.
    {
        return None;
    }
    Some([x0, bed[0] - x1, y0, bed[1] - y1])
}

/// The printer bed the parts are set out on.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Bed {
    /// The tested Creality Ender-3 / Ender-3 v2: the only one Plonk makes G-code for.
    #[default]
    Ender3,
    /// Any FDM printer: shown and checked here, sliced elsewhere (3MF, STL, Cura).
    Custom { width: f64, depth: f64, height: f64 },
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

#[derive(Clone, Default)]
struct BedSettings {
    custom: Vec<(String, Bed)>,
    selected: Option<usize>,
}

impl BedSettings {
    fn file() -> PathBuf {
        crate::recovery::application_data().join("print-beds.txt")
    }

    fn load(file: &Path) -> Self {
        let Ok(text) = fs::read_to_string(file) else { return Self::default() };
        let mut settings = Self::default();
        let mut lines = text.lines();
        let selected = lines.next().unwrap_or_default();
        for line in lines {
            let fields: Vec<_> = line.split('\t').collect();
            let [name, width, depth, height] = fields.as_slice() else { continue };
            let (Ok(width), Ok(depth), Ok(height)) = (width.parse(), depth.parse(), height.parse()) else {
                continue;
            };
            let _ = settings.remember(name, Bed::Custom { width, depth, height });
        }
        settings.selected = settings.custom.iter().position(|(name, _)| name == selected);
        settings
    }

    fn save(&self, file: &Path) -> std::io::Result<()> {
        let mut text = format!("{}\n", self.selection().0);
        for (name, bed) in &self.custom {
            let [width, depth, height] = bed.envelope();
            text.push_str(&format!("{name}\t{width}\t{depth}\t{height}\n"));
        }
        let folder = file.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder)?;
        let scratch = Scratch::new(folder)?;
        let staged = scratch.path().join("beds.txt");
        fs::write(&staged, text)?;
        fs::rename(staged, file)
    }

    fn remember(&mut self, name: &str, bed: Bed) -> Result<(), &'static str> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Give this bed a name first.");
        }
        if name.chars().any(char::is_control) || [ENDER3_BED_LABEL, NEW_BED_LABEL].contains(&name) {
            return Err("Choose a different name for this bed.");
        }
        if bed == Bed::Ender3 || !bed.envelope().iter().all(|mm| CUSTOM_BED_RANGE.contains(mm)) {
            return Err("Enter bed dimensions between 20 and 2000 mm.");
        }
        if let Some(index) = self.custom.iter().position(|(saved, _)| saved == name) {
            self.custom[index].1 = bed;
            self.selected = Some(index);
        } else {
            self.selected = Some(self.custom.len());
            self.custom.push((name.into(), bed));
        }
        Ok(())
    }

    fn selection(&self) -> (&str, Bed) {
        self.selected
            .map(|index| {
                let (name, bed) = &self.custom[index];
                (name.as_str(), *bed)
            })
            .unwrap_or(("", Bed::Ender3))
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
    let motion = tilt_motion(bodies, tilt).ok_or("Nothing to print")?;
    bodies.iter().map(|b| b.moved(&motion).map_err(str::to_owned)).collect()
}

/// The turn a print tilt makes, about the middle of the parts.
fn tilt_motion(bodies: &[Body], tilt: Tilt) -> Option<cad_model::Motion> {
    if tilt.iter().all(|t| t.abs() < 1e-9) {
        return None;
    }
    let (low, high) = span(bodies)?;
    let pivot: [f64; 3] = std::array::from_fn(|i| 0.5 * (low[i] + high[i]));
    Some(cad_model::Motion::rotation(0, tilt[0], pivot).then(&cad_model::Motion::rotation(1, tilt[1], pivot)))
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

/// Estimate the largest downward-facing facet angle across the parts to print.
fn steepest_overhang(doc: &Document, kernel: &dyn cad_plop::Plop, selected: &[BodyId]) -> Option<f64> {
    print_parts(doc, selected).filter_map(|(_, body)| {
        let mesh = cad_plop::Shown(kernel).shared_mesh(body);
        crate::display_mesh::steepest_overhang_angle(&mesh.vertices, &mesh.triangles)
    }).reduce(f64::max)
}

/// How the parts sit against the bed's space: the size they take up, and
/// which way they don't fit (empty if they do).
#[cfg(test)]
pub fn fit(bodies: &[Body], kernel: &OcctKernel, bed: Bed) -> ([f64; 3], Vec<&'static str>) {
    let (size, _, over) = fit_bounds(solid_bounds(bodies, kernel), bed);
    (size, over)
}

/// The real solids' extent, not the recipe box (a turned body's box is loose).
fn solid_bounds(bodies: &[Body], kernel: &OcctKernel) -> Option<([f64; 3], [f64; 3])> {
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for b in bodies {
        let (l, h) = crate::mold::bounds(kernel, b).ok()?;
        for k in 0..3 {
            low[k] = low[k].min(l[k]);
            high[k] = high[k].max(h[k]);
        }
    }
    low[0].is_finite().then_some((low, high))
}

/// Check a calculated extent against the printer bed.
fn fit_bounds(bounds: Option<([f64; 3], [f64; 3])>, bed: Bed) -> ([f64; 3], Option<f64>, Vec<&'static str>) {
    let Some((low, high)) = bounds else {
        return ([0.; 3], None, Vec::new());
    };
    let size: [f64; 3] = std::array::from_fn(|k| high[k] - low[k]);
    let room = bed.envelope();
    // Slicing centres the parts on the plate, so the tightest edge clearance
    // is half the remaining room on the tightest bed axis.
    let margin = (0..3).map(|k| (room[k] - size[k]) / 2.).fold(f64::INFINITY, f64::min);
    let over = ["width", "depth", "height"]
        .into_iter()
        .enumerate()
        .filter(|(k, _)| size[*k] > room[*k] + 1e-6)
        .map(|(_, name)| name)
        .collect();
    (size, Some(margin), over)
}

/// Perimeter of the rectangular XY outline used for the quick brim estimate.
fn bed_outline_perimeter(bounds: ([f64; 3], [f64; 3])) -> f64 {
    let (low, high) = bounds;
    2. * ((high[0] - low[0]).max(0.) + (high[1] - low[1]).max(0.))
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

#[derive(Clone, Default)]
struct PreviewInput {
    parts: Vec<(BodyId, Body)>,
    profile: PrintProfile,
    bed: Bed,
    tilt: Tilt,
    workspace: bool,
}

impl PreviewInput {
    fn matches(&self, panel: &Panel, doc: &Document, selected: &[BodyId]) -> bool {
        self.profile == panel.profile
            && self.bed == panel.bed
            && self.tilt == panel.active_tilt()
            && self.workspace == panel.workspace
            && self.matches_parts(doc, selected)
    }

    fn matches_parts(&self, doc: &Document, selected: &[BodyId]) -> bool {
        self.parts.iter().map(|(id, body)| (*id, body)).eq(print_parts(doc, selected))
    }
}

#[derive(Clone, Copy)]
struct PreviewSummary {
    seconds: u64,
    filament_g: f64,
    support_g: f64,
}

impl PreviewSummary {
    fn from_toolpath(path: &Toolpath, profile: PrintProfile) -> Self {
        let density = profile.material().density_kg_m3;
        Self {
            seconds: path.seconds,
            filament_g: grams(path.filament_mm, density),
            support_g: grams(path.support_mm, density),
        }
    }

    fn difference(self, baseline: Self) -> (f64, f64, f64) {
        (
            (self.seconds as f64 - baseline.seconds as f64) / 60.,
            self.filament_g - baseline.filament_g,
            self.support_g - baseline.support_g,
        )
    }
}

struct PreviewBaseline {
    input: PreviewInput,
    summary: PreviewSummary,
}

/// A preview slice running in the background. Dropping it (the setup
/// changed, the panel closed, or a new preview started) stops CuraEngine, and
/// whatever the thread still finds is never shown.
struct PreviewJob {
    input: PreviewInput,
    receiver: mpsc::Receiver<Result<crate::print_preview::Prepared, String>>,
    stop: Arc<AtomicBool>,
}

impl Drop for PreviewJob {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The parts as they'll print, worked out once for as long as the parts, what
/// is shown or selected, and the tilt stay the same.
struct PrintPrep {
    parts: Vec<(BodyId, Body)>,
    tilt: Tilt,
    set: Document,
    /// The set's extent, for the bed. Worked out when first needed.
    bounds: Option<Option<([f64; 3], [f64; 3])>>,
}

impl PrintPrep {
    fn matches(&self, doc: &Document, selected: &[BodyId], tilt: Tilt) -> bool {
        self.tilt == tilt
            && self.parts.iter().map(|(id, body)| (*id, body)).eq(print_parts(doc, selected))
    }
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
    beds: BedSettings,
    bed_name: String,
    bed_message: Option<String>,
    pub tilt: Tilt,
    /// What the layer lines and bed were worked out for, to redo them when
    /// the tilt or the parts change.
    prep: Option<PrintPrep>,
    /// Material and quality for direct slicing; its fit allowance feeds Fit Check.
    pub profile: PrintProfile,
    brim_disabled: bool,
    brim_width_mm: f64,
    confirmed: bool,
    last: Option<(PathBuf, f64)>,
    previews: Vec<Scratch>,
    job: Option<mpsc::Receiver<Result<(PathBuf, SliceStats), String>>>,
    message: Option<String>,
    /// Layer lines and the toolpath preview.
    pub preview: crate::print_preview::Preview,
    preview_job: Option<PreviewJob>,
    preview_worker: Option<std::thread::JoinHandle<()>>,
    diagnostics: Diagnostics,
    preview_input: Option<PreviewInput>,
    preview_baseline: Option<PreviewBaseline>,
    preview_message: Option<String>,
    dry_material: DryMaterial,
    dry_humidity: Option<f64>,
    spool_remaining: String,
    /// Filament and electricity prices (SGD) for the cost estimate.
    pub cost: crate::print_cost::CostSettings,
    /// "Start at" choice for the done-by time.
    finish: crate::print_finish::FinishSettings,
    /// Number of copies in the batch estimate.
    copies: String,
    /// The ways up worked out for one body, best first.
    orient: Option<(BodyId, Vec<crate::orient::Choice>)>,
    /// A turn the user chose, for the app to apply to the document.
    pub turn: Option<(BodyId, cad_model::Motion, String)>,
    /// "Make printer test kit" was pressed: the app adds it to the document.
    pub make_kit: bool,
}

impl Panel {
    pub fn load_beds(&mut self) {
        self.apply_bed_settings(BedSettings::load(&BedSettings::file()));
    }

    fn apply_bed_settings(&mut self, settings: BedSettings) {
        let (name, bed) = settings.selection();
        self.bed_name = name.into();
        self.bed = bed;
        self.beds = settings;
    }

    fn save_bed_settings(&mut self, settings: BedSettings) {
        match settings.save(&BedSettings::file()) {
            Ok(()) => {
                self.apply_bed_settings(settings);
                self.bed_message = None;
            }
            Err(error) => self.bed_message = Some(format!("Couldn't save your bed settings: {error}")),
        }
    }

    pub(crate) fn use_diagnostics(&mut self, diagnostics: Diagnostics) {
        self.diagnostics = diagnostics;
    }


    /// The tilt in use: only inside the 3D Print workspace.
    fn active_tilt(&self) -> Tilt {
        if self.workspace { self.tilt } else { [0.; 2] }
    }

    /// The parts as they'll print (shown or selected ones, tilted in the
    /// workspace), as their own document so nothing touches the real one.
    pub fn print_set(&self, doc: &Document, selected: &[BodyId]) -> Result<Document, String> {
        let mut set = Document::from_bodies(tilted(&bodies(doc, selected)?, self.active_tilt())?);
        let export_ids: Vec<_> = set.ids().collect();
        for (export_id, (source_id, _)) in export_ids.into_iter().zip(print_parts(doc, selected)) {
            let mut info = set.body_info(export_id);
            info.name = doc.body_info(source_id).name;
            set.set_body_info(export_id, info);
            set.set_texture(export_id, doc.texture(source_id).cloned());
        }
        set.set_print_frame(tilt_motion(&bodies(doc, selected)?, self.active_tilt()));
        Ok(set)
    }

    /// The print set for slicing. Slicing hands bare bodies to CuraEngine,
    /// so name an open STL mesh here, while the names are still known.
    fn sliceable_set(&self, doc: &Document, selected: &[BodyId]) -> Result<Document, String> {
        let set = self.print_set(doc, selected)?;
        match cad_io::open_mesh_name(&set) {
            Some(name) => Err(cad_io::StlPrepareError::ImportedMesh(name).to_string()),
            None => Ok(set),
        }
    }

    /// How the print workspace has turned the parts from the model.
    pub fn turn(&self, doc: &Document, selected: &[BodyId]) -> Option<cad_model::Motion> {
        tilt_motion(&bodies(doc, selected).ok()?, self.active_tilt())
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

    fn direct_slicing_available(&self) -> bool {
        !self.workspace || matches!(self.bed, Bed::Ender3)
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
        let set = self.sliceable_set(doc, selected)?;
        let (stl, _) = prepared(&set, kernel)?;
        let dir = Scratch::new(&std::env::temp_dir()).map_err(show)?;
        let path = dir.path().join("Plonk model.stl");
        fs::write(&path, stl).map_err(show)?;
        open_in_cura(&app, &path)?;
        self.previews.push(dir);
        Ok("Opened the model in Cura. Choose your printer and preset there.".into())
    }

    /// Slice in the background just to look at the toolpaths.
    fn start_preview(&mut self, doc: &Document, selected: &[BodyId]) -> Result<(), String> {
        if !self.direct_slicing_available() {
            return Err("The toolpath preview slices with the tested Ender-3 settings, so it's off for a custom bed.".into());
        }
        if self.preview_worker.as_ref().is_some_and(|worker| !worker.is_finished()) {
            let state = if self.preview_job.is_some() { "running" } else { "stopping" };
            return Err(format!("The previous preview is still {state}. Try again in a moment."));
        }
        self.preview_worker = None;
        let set = self.sliceable_set(doc, selected)?;
        let app = cura_app()?;
        let profile = self.profile;
        // Only one preview slices at a time: an older one stops here.
        self.preview_job = None;
        let (send, receive) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let diagnostics = self.diagnostics.clone();
        let op = diagnostics.next_operation_id();
        let started = Instant::now();
        let worker = std::thread::Builder::new()
            .name("cura-preview".into())
            .spawn(move || {
                // Read and line up the toolpath here, not on the UI thread.
                let result = slice_gcode_until(&app, set, profile, &stopped)
                    .and_then(|sliced| {
                        check_cancelled(&stopped)?;
                        Ok(crate::print_preview::prepare(&sliced.gcode, Some(sliced.model)))
                    });
                let cancelled = stopped.load(Ordering::Relaxed);
                let outcome = if cancelled { Outcome::Cancelled } else if result.is_ok() { Outcome::Ok } else { Outcome::Error };
                diagnostics.record(Event::new(Operation::CuraPreview, outcome)
                    .elapsed(started.elapsed()).operation_id(op));
                if !cancelled {
                    let _ = send.send(result);
                }
            })
            .map_err(show)?;
        self.preview_worker = Some(worker);
        self.preview_job = Some(PreviewJob {
            input: self.preview_input(doc, selected),
            receiver: receive,
            stop,
        });
        self.preview_message = None;
        Ok(())
    }

    fn preview_input(&self, doc: &Document, selected: &[BodyId]) -> PreviewInput {
        PreviewInput {
            parts: print_parts(doc, selected).map(|(id, body)| (id, body.clone())).collect(),
            profile: self.profile,
            bed: self.bed,
            tilt: self.active_tilt(),
            workspace: self.workspace,
        }
    }

    pub fn check_preview(&mut self, doc: &Document, selected: &[BodyId]) {
        let closed = !self.open && !self.workspace;
        if self.preview_baseline.as_ref().is_some_and(|baseline| closed || !baseline.input.matches_parts(doc, selected)) {
            self.preview_baseline = None;
        }
        if self.preview_job.as_ref().is_some_and(|job| closed || !job.input.matches(self, doc, selected)) {
            self.preview_job = None;
            self.preview_message = None;
        }
        if self.preview_input.as_ref().is_some_and(|input| closed || !input.matches(self, doc, selected)) {
            self.preview_input = None;
            self.preview.toolpath = None;
            self.preview.playing = false;
        }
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
        if !self.refresh_prep(doc, selected) {
            return Vec::new();
        }
        let Some(prep) = self.prep.as_ref() else {
            return Vec::new();
        };
        let ids: Vec<BodyId> = prep.set.ids().collect();
        let layer = self.profile.quality().layer_mm;
        let mut lines = self.preview.lines(&prep.set, kernel, &ids, layer, view);
        if self.workspace {
            if let Some((low, high)) = self.print_bounds(doc, selected, kernel) {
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

    /// Keep the parts as they'll print, working them out again (and the
    /// layer lines with them) only when the parts, what is shown or
    /// selected, or the tilt change. False when they can't be worked out.
    fn refresh_prep(&mut self, doc: &Document, selected: &[BodyId]) -> bool {
        let tilt = self.active_tilt();
        if self.prep.as_ref().is_some_and(|prep| prep.matches(doc, selected, tilt)) {
            return true;
        }
        self.preview.forget();
        self.prep = self.print_set(doc, selected).ok().map(|set| PrintPrep {
            parts: print_parts(doc, selected).map(|(id, body)| (id, body.clone())).collect(),
            tilt,
            set,
            bounds: None,
        });
        self.prep.is_some()
    }

    /// The extent of the parts as they'll print, kept with them.
    fn print_bounds(&mut self, doc: &Document, selected: &[BodyId], kernel: &OcctKernel) -> Option<([f64; 3], [f64; 3])> {
        if !self.refresh_prep(doc, selected) {
            return None;
        }
        let PrintPrep { set, bounds, .. } = self.prep.as_mut()?;
        *bounds.get_or_insert_with(|| solid_bounds(set.bodies(), kernel))
    }

    pub fn draw(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        kernel: &OcctKernel,
        selected: &[BodyId],
    ) -> bool {
        let count = body_count(doc, selected);
        self.check_preview(doc, selected);
        if let Some(job) = &self.preview_job {
            match job.receiver.try_recv() {
                Ok(Ok(prepared)) => {
                    // Read and lined up on the slicing thread, for the parts as
                    // they print; check_preview above dropped it if they changed.
                    // Hide the real parts while it shows.
                    let Some(mut job) = self.preview_job.take() else { unreachable!() };
                    let ids = job.input.parts.iter().map(|(id, _)| *id).collect();
                    self.preview.show(ids, prepared);
                    self.preview_input = Some(std::mem::take(&mut job.input));
                }
                Ok(Err(error)) => {
                    self.preview_message = Some(format!("Couldn't slice: {error}"));
                    self.preview_job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.preview_message = Some("The preview slice stopped before finishing.".into());
                    self.preview_job = None;
                }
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
                    let per_gram = self.cost.price_per_kg / 1000.;
                    let total = crate::print_cost::estimate(stats.part_g + stats.support_g, stats.seconds, &self.cost);
                    self.message = Some(format!(
                        "Saved {} · {} layers · about {} min\nPart {:.2} g (S${:.2}) · Support {:.2} g (S${:.2})",
                        path.file_name()
                            .unwrap_or_else(|| path.as_os_str())
                            .to_string_lossy(),
                        stats.layers,
                        stats.seconds.div_ceil(60), stats.part_g, stats.part_g * per_gram, stats.support_g, stats.support_g * per_gram
                    ) + &format!("\n{}", total.summary()));
                    self.last = Some((path, stats.total_g));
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
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(200)),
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
                    ui.heading("3D Print");
                    ui.weak(if self.direct_slicing_available() {
                        "Ender-3 · slice in Plonk"
                    } else {
                        "Custom printer · export to your slicer"
                    });
                    ui.add_space(6.);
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
                            Step::Preview => self.preview_ui(ui, kernel, count, &mut preview_now),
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
                    self.preview_ui(ui, kernel, count, &mut preview_now);
                });
        }
        self.open = open;
        // Changing the bed, tilt or profile in this frame invalidates its preview
        // before the viewport draws, not one frame after the controls change.
        self.check_preview(doc, selected);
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
        if let Some(angle) = steepest_overhang(doc, kernel, selected) {
            if angle > 45. {
                ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ Steepest overhang: {angle:.0}° from vertical (above 45° may need supports)."));
            } else {
                ui.weak(format!("Steepest overhang: {angle:.0}° from vertical."));
            }
        }
        if !self.workspace {
            ui.heading(PROFILE);
        }
        if self.workspace {
            ui.group(|ui| self.setup_ui(ui, doc, kernel, selected));
            ui.add_space(6.);
        }
        ui.group(|ui| {
            ui.strong(if self.direct_slicing_available() {
                "Filament, quality, supports & material note"
            } else {
                "Estimates in Plonk"
            });
            if !self.direct_slicing_available() {
                ui.weak("Choose the actual filament and support settings in your printer’s slicer.");
            }
            if self.profile.ui(ui) {
                self.check_preview(doc, selected);
                self.preview_message = None;
                self.orient = None;
                self.confirmed = false;
                self.profile.save();
            }
            if self.direct_slicing_available() {
                ui.weak(self.profile.summary());
                if let Some(note) = crate::print_profile::ambient_bed_note(30.0) {
                    ui.weak(note);
                }
            }
        });
        ui.add_space(6.);
        ui.group(|ui| self.orient_ui(ui, doc, kernel, selected));
        ui.add_space(4.);
        crate::calm::advanced(ui, "print-calibration", |ui| {
            ui.collapsing("Printer calibration", |ui| {
                if crate::calibration::ui(ui) {
                    self.make_kit = true;
                }
            });
        });
    }

    fn bed_ui(&mut self, ui: &mut egui::Ui) {
        let (saved_name, saved_bed) = self.beds.selection();
        let using_saved = self.bed == saved_bed && self.bed_name == saved_name;
        let label = if self.bed == Bed::Ender3 {
            ENDER3_BED_LABEL
        } else if using_saved {
            saved_name
        } else {
            "Custom bed"
        };
        let mut choose = None;
        egui::ComboBox::from_id_source("print-bed").selected_text(label).show_ui(ui, |ui| {
            if ui.selectable_label(label == ENDER3_BED_LABEL, ENDER3_BED_LABEL).clicked() {
                choose = Some(None);
            }
            for (index, (name, _)) in self.beds.custom.iter().enumerate() {
                if ui.selectable_label(using_saved && self.beds.selected == Some(index), name).clicked() {
                    choose = Some(Some(index));
                }
            }
            if ui.selectable_label(false, NEW_BED_LABEL).clicked() {
                self.bed = Bed::Custom { width: 256., depth: 256., height: 256. };
                self.bed_name.clear();
                self.bed_message = None;
            }
        });
        if let Some(selected) = choose {
            let mut settings = self.beds.clone();
            if settings.selected == selected {
                self.apply_bed_settings(settings);
                self.bed_message = None;
            } else {
                settings.selected = selected;
                self.save_bed_settings(settings);
            }
        }
        if let Bed::Custom { width, depth, height } = &mut self.bed {
            ui.horizontal(|ui| {
                for (label, v) in [("W", width), ("D", depth), ("H", height)] {
                    ui.label(label);
                    ui.add(egui::DragValue::new(v).speed(1.).clamp_range(CUSTOM_BED_RANGE).suffix(" mm").custom_parser(crate::params::parse));
                }
            });
            crate::calm::advanced(ui, "print-bed-name", |ui| { ui.horizontal(|ui| {
                ui.label("Bed name");
                ui.add(egui::TextEdit::singleline(&mut self.bed_name).desired_width(115.));
                let exists = self.beds.custom.iter().any(|(name, _)| name == self.bed_name.trim());
                if ui.button(if exists { "Update bed" } else { "Save bed" }).clicked() {
                    let mut settings = self.beds.clone();
                    match settings.remember(&self.bed_name, self.bed) {
                        Ok(()) => self.save_bed_settings(settings),
                        Err(error) => self.bed_message = Some(error.into()),
                    }
                }
            }); });
        }
        if let Some(message) = &self.bed_message {
            ui.label(message);
        }
    }

    /// The bed and the print-only tilt (3D Print workspace).
    fn setup_ui(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &OcctKernel, selected: &[BodyId]) {
        if self.brim_width_mm <= 0. {
            self.brim_width_mm = 5.;
        }
        ui.strong("Printer & bed");
        let previous_bed = self.bed;
        self.bed_ui(ui);
        if self.bed != previous_bed {
            self.confirmed = false;
            self.preview_message = None;
        }
        ui.add_space(4.);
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
        crate::calm::advanced(ui, "print-tilt-xy", |ui| {
            ui.horizontal(|ui| {
                ui.label("X");
                ui.add(egui::DragValue::new(&mut self.tilt[0]).speed(1.).clamp_range(-180. ..=180.).suffix("°").custom_parser(crate::params::parse));
                ui.label("Y");
                ui.add(egui::DragValue::new(&mut self.tilt[1]).speed(1.).clamp_range(-180. ..=180.).suffix("°").custom_parser(crate::params::parse));
            });
        });
        if self.tilt != before {
            // The old toolpath was sliced the other way up.
            self.preview.toolpath = None;
            self.orient = None;
        }
        ui.weak("For printing only: your model isn't turned or changed.");
        if let Some(bounds) = self.print_bounds(doc, selected, kernel) {
            let (size, margin, over) = fit_bounds(Some(bounds), self.bed);
            let room = self.bed.envelope();
            let text = format!(
                "Print size {:.1} × {:.1} × {:.1} mm (room {:.0} × {:.0} × {:.0}; smallest edge margin {:.1} mm)",
                size[0], size[1], size[2], room[0], room[1], room[2], margin.unwrap_or_default()
            );
            if over.is_empty() {
                ui.label(egui::RichText::new(format!("{text} ✓")).weak());
            } else {
                ui.colored_label(egui::Color32::from_rgb(240, 110, 100), format!("Too big in {}: {text}", over.join(" and ")));
            }
            let [width, depth] = self.bed.plate();
            crate::print_preview::show_bed_margins(ui, [
                (width - size[0]) / 2., (width - size[0]) / 2.,
                (depth - size[1]) / 2., (depth - size[1]) / 2.,
            ]);
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.brim_disabled, "Brim disabled");
                if !self.brim_disabled {
                    ui.add(egui::DragValue::new(&mut self.brim_width_mm).speed(0.2).clamp_range(0.5..=20.).suffix(" mm wide"));
                }
            });
            let perimeter = bed_outline_perimeter(bounds);
            let filament_mm = crate::print_preview::brim_filament_mm(perimeter, self.brim_width_mm, 0.4, !self.brim_disabled);
            let filament_g = crate::print_preview::grams(filament_mm, self.profile.material().density_kg_m3);
            ui.weak(format!("Approx. brim: {filament_g:.2} g · {:.0} cm of 1.75 mm filament (rectangular outline)", filament_mm / 10.));
        } else if body_count(doc, selected) > 0 {
            ui.weak("Couldn’t check print size. Check the selected bodies before exporting.");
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

    fn export_each_body(&self, doc: &Document, kernel: &OcctKernel, selected: &[BodyId], folder: &Path) -> Result<usize, String> {
        let set = self.print_set(doc, selected)?;
        let files = set.ids().zip(set.bodies()).filter(|(_, body)| printable_body(body))
            .map(|(id, _)| {
                let name = set.body_info(id).name;
                let part = set.single(id).ok_or("A part went missing.")?;
                let (bytes, _) = prepared(&part, kernel)
                    .map_err(|error| format!("‘{name}’: {error}"))?;
                Ok((name, bytes))
            })
            .collect::<Result<Vec<_>, String>>()?;
        if files.is_empty() {
            return Err("Select a visible solid, or clear the selection to use all visible solids.".into());
        }
        let existing = fs::read_dir(folder).map_err(show)?
            .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<Result<Vec<_>, _>>().map_err(show)?;
        let names = stl_file_names(files.iter().map(|(name, _)| name.as_str()), existing);
        for (written, (name, (_, bytes))) in names.into_iter().zip(&files).enumerate() {
            let path = folder.join(&name);
            let error = |error| format!("Couldn't save ‘{name}’ after saving {written} of {} STL files: {error}", files.len());
            let mut file = OpenOptions::new().write(true).create_new(true).open(&path).map_err(error)?;
            if let Err(failure) = file.write_all(bytes) {
                drop(file);
                let _ = fs::remove_file(&path);
                return Err(error(failure));
            }
        }
        Ok(files.len())
    }

    /// Save G-code with the tested preset, or hand the part to another slicer.
    #[allow(clippy::too_many_arguments)] // plain UI plumbing; a struct would add noise
    fn export_ui(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &OcctKernel, selected: &[BodyId], count: usize, busy: bool, start: &mut bool) {
        let direct = self.direct_slicing_available();
        if direct {
            ui.strong("Save printer G-code");
            ui.weak("Ender-3 preset · one filament · skirt on the first layer");
            let preset = format!("Use the Ender-3 / {} preset", self.profile.material().name);
            ui.checkbox(&mut self.confirmed, preset);
        }
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("CuraEngine is slicing…");
            });
        }
        if direct
            && ui
                .add_enabled(self.confirmed && !busy && count > 0, egui::Button::new("Slice & Save G-code…"))
                .clicked()
        {
            *start = true;
        }
        if let Some(message) = &self.message {
            ui.label(message);
        }
        if let Some((path, weight)) = &self.last {
            let weight = *weight;
            if ui.button("Preview saved G-code in Cura").clicked() {
                if let Err(error) = cura_app().and_then(|app| open_in_cura(&app, path)) {
                    self.message = Some(error);
                }
            }
            if direct && !busy {
                ui.label(format!("Last saved G-code · {} of filament", crate::units::grams(weight)));
                self.filament_ui(ui, weight);
            }
        }
        if self.workspace {
            if direct { ui.separator(); }
            ui.strong("Export to another slicer");
            ui.weak("For multiple filaments, use 3MF to keep bodies separate. Assign body and support filaments in your printer’s slicer.");
            if self.tilt != [0., 0.] {
                ui.weak(format!("These export the parts tilted X {}° Y {}°, as on the bed.", self.tilt[0], self.tilt[1]));
            }
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(count > 0, egui::Button::new("Export 3MF…")).on_hover_text("Each part as its own object, in mm: Cura, PrusaSlicer, Bambu Studio").clicked() {
                    self.export_mesh(doc, kernel, selected, true);
                }
                if ui.add_enabled(count > 0, egui::Button::new("Export STL…")).on_hover_text("A mesh for any slicer").clicked() {
                    self.export_mesh(doc, kernel, selected, false);
                }
                let has_printable = print_bodies(doc, selected).any(printable_body);
                if ui.add_enabled(has_printable, egui::Button::new("Export each body…"))
                    .on_hover_text("Save one STL per selected visible solid. Clear the selection to export all visible solids.")
                    .clicked()
                {
                    if let Some(folder) = rfd::FileDialog::new().set_title("Choose a folder for the STL files").pick_folder() {
                        self.message = Some(match self.export_each_body(doc, kernel, selected, &folder) {
                            Ok(count) => format!("Saved {count} STL {} in {}", if count == 1 { "file" } else { "files" }, folder.display()),
                            Err(error) => format!("Couldn't export: {error}"),
                        });
                    }
                }
                if ui.add_enabled(count > 0, egui::Button::new("Open in Cura")).on_hover_text("Choose any printer and preset there").clicked() {
                    self.request = Some(crate::modeling::Request::OpenCura);
                }
                if ui.button("Surface texture…").on_hover_text("Fuzzy skin, knurling and more, baked into the exported mesh").clicked() {
                    self.request = Some(crate::modeling::Request::SurfaceTexture);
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
                    notes.push_str(&format!(" · ≈{} of support", crate::units::grams(support)));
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

    fn preview_ui(&mut self, ui: &mut egui::Ui, kernel: &OcctKernel, count: usize, preview_now: &mut bool) {
        ui.strong("Before slicing");
        ui.weak("Geometry estimates, not the printer’s toolpaths.");
        ui.checkbox(&mut self.preview.layer_lines, "Show layer lines on the model")
            .on_hover_text("Every layer at this quality's height. Red lines are overhangs past 45°, before slicing.");
        ui.checkbox(&mut self.preview.overhangs, "Show overhangs")
            .on_hover_text("Green is fine, yellow is borderline, red needs support. Faces on the bed don't count.");
        if self.preview.overhangs {
            if self.preview.overhang_limit < 1. {
                self.preview.overhang_limit = crate::overhang::DEFAULT_THRESHOLD;
            }
            ui.horizontal(|ui| {
                ui.label("Limit");
                ui.add(egui::Slider::new(&mut self.preview.overhang_limit, 20. ..=70.).suffix("°"))
                    .on_hover_text("How far a face can lean from vertical before it needs support (default 45°)");
            });
            let s = self.preview.overhang_summary;
            let colour = if s.needs_mm2 < 0.5 { egui::Color32::from_rgb(110, 200, 130) } else { egui::Color32::from_rgb(250, 120, 110) };
            ui.colored_label(colour, s.sentence());
        }
        ui.checkbox(&mut self.preview.supports, "Show where supports would go")
            .on_hover_text("Orange pillars from each overhang down to the bed");
        if self.preview.supports {
            let g = crate::orient::support_grams(self.preview.support_mm3, self.profile.material().density_kg_m3);
            if g < 0.05 {
                ui.weak("No supports needed this way up.");
            } else {
                ui.weak(format!(
                    "Supports would add about {g:.1} g (≈ S${:.2}). Slice for the actual amount.",
                    g / 1000. * self.cost.price_per_kg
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
        ui.separator();
        ui.strong("Sliced toolpaths");
        if !self.direct_slicing_available() {
            ui.weak("For a custom printer, export a 3MF and open its layer preview in your printer’s slicer.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if self.preview_job.is_some() {
                ui.spinner();
                ui.label("Slicing for the preview…");
                if ui.button("Cancel").clicked() {
                    self.preview_job = None;
                }
            } else if ui
                .add_enabled(count > 0, egui::Button::new(if self.preview.toolpath.is_some() { "Slice again" } else { "Slice preview" }))
                .on_hover_text("Slice with CuraEngine and show the real toolpaths on the model")
                .clicked()
            {
                *preview_now = true;
            }
            if self.preview.toolpath.is_some() && ui.button("Hide toolpaths").clicked() {
                self.preview.toolpath = None;
                self.preview.playing = false;
            }
        });
        if count == 0 {
            ui.weak("Show or select a solid body first.");
        }
        if let Some(message) = &self.preview_message {
            ui.colored_label(egui::Color32::LIGHT_RED, message);
        }
        let slice = self.preview_input.as_ref().zip(self.preview.toolpath.as_ref())
            .map(|(input, path)| (input, path, PreviewSummary::from_toolpath(path, input.profile)));
        if let Some(baseline) = &self.preview_baseline {
            let profile = baseline.input.profile;
            let [x, y] = baseline.input.tilt;
            ui.strong("Pinned slice");
            ui.weak(format!("{} · {} · Supports {} · Tilt X {} / Y {}",
                profile.material().name, profile.quality().name, profile.supports.label(), crate::units::deg(x), crate::units::deg(y)));
            ui.label(format!("{} · {:.2} g total · {:.2} g support",
                duration(baseline.summary.seconds), baseline.summary.filament_g, baseline.summary.support_g));
            if let Some((_, _, summary)) = slice {
                let (minutes, filament, support) = summary.difference(baseline.summary);
                ui.label(format!("Change from pinned · {minutes:+.1} min · {filament:+.2} g total · {support:+.2} g support"))
                    .on_hover_text("Negative numbers mean the current slice uses less.");
            } else {
                ui.weak("Slice the current setup to compare.");
            }
            if ui.button("Clear pinned slice").clicked() {
                self.preview_baseline = None;
                ui.ctx().request_repaint();
            }
        } else if let Some((input, _, summary)) = slice {
            if ui.button("Pin slice").on_hover_text("Keep this slice to compare with another setup").clicked() {
                self.preview_baseline = Some(PreviewBaseline { input: input.clone(), summary });
                ui.ctx().request_repaint();
            }
        }
        let Some((input, path, summary)) = slice else {
            return;
        };
        crate::print_preview::bed_margin_readout(ui, path, self.bed.plate());
        let material = input.profile.material();
        let layers = path.layers.len();
        let weight = summary.filament_g;
        let copies = crate::print_cost::copy_count(&self.copies);
        ui.label(format!(
            "{} · {:.1} g of {} · {:.2} m of filament",
            duration(summary.seconds),
            weight,
            material.name,
            path.filament_mm / 1000.
        ));
        ui.label(format!(
            "Batch · {copies} copies · {:.1} g total filament · {} total print time",
            weight * copies as f64,
            duration(path.seconds.saturating_mul(copies as u64))
        ));
        for (label, g) in [
            ("Part", grams(path.part_mm, material.density_kg_m3)),
            ("Support", summary.support_g),
            (
                "Skirt",
                grams((path.filament_mm - path.part_mm - path.support_mm).max(0.), material.density_kg_m3),
            ),
        ] {
            ui.label(format!(
                "Per print · {label} · {g:.2} g · S${:.2}",
                g * self.cost.price_per_kg / 1000.
            ));
        }
        ui.horizontal(|ui| {
            ui.label("Copies");
            ui.add(egui::TextEdit::singleline(&mut self.copies).desired_width(48.).hint_text("1"));
            ui.label(crate::print_cost::estimate_batch(weight, path.seconds, copies, &self.cost).summary());
        });
        self.finish.ui(ui, path.seconds);
        if !input.parts.is_empty() {
            let volumes: Vec<f64> = input.parts.iter().map(|(_, body)| {
                kernel.evaluate(body).as_ref().as_ref().map_or(0., |evaluated| evaluated.facts.volume.max(0.))
            }).collect();
            let volume_total: f64 = volumes.iter().sum();
            let part_weights: Vec<f64> = if volume_total > 0. {
                volumes.iter().map(|v| weight * v / volume_total).collect()
            } else {
                vec![0.; volumes.len()]
            };
            let part_costs = crate::print_cost::part_filament_costs(&part_weights, &self.cost);
            ui.weak("Estimated filament cost by part (allocated by solid volume)");
            for (i, (_, cost)) in input.parts.iter().zip(part_costs).enumerate() {
                ui.label(format!("Part {} · {:.1} g · S${cost:.2}", i + 1, part_weights[i]));
            }
        }
        if self.cost.ui(ui) {
            self.cost.save();
        }
        self.filament_ui(ui, weight);
        self.drying_reminder_ui(ui);
        if layers == 0 {
            ui.weak("No layers to preview.");
            return;
        }
        ui.horizontal(|ui| {
            let play = if self.preview.playing { "Pause" } else { "Play" };
            if ui.button(play).clicked() {
                if !self.preview.playing && self.preview.layer >= layers {
                    self.preview.layer = 1;
                }
                self.preview.playing = !self.preview.playing;
            }
            ui.add(egui::Slider::new(&mut self.preview.layer, 1..=layers).text(format!("of {layers}")))
                .on_hover_text("Drag to choose a layer");
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("First layer").clicked() {
                self.preview.first_layer();
            }
            ui.checkbox(&mut self.preview.solo_layer, "This layer only");
            if let Some(z) = self.preview.layer_z() {
                ui.label(format!("Print Z: {z} mm"));
            } else {
                ui.weak("No extrusion on this layer.");
            }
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

    fn filament_ui(&mut self, ui: &mut egui::Ui, weight: f64) {
        ui.horizontal(|ui| {
            ui.label("Filament left on spool (g)");
            ui.add(egui::TextEdit::singleline(&mut self.spool_remaining).hint_text("Optional").desired_width(65.));
        });
        let amber = if ui.visuals().dark_mode {
            egui::Color32::from_rgb(245, 176, 62)
        } else {
            egui::Color32::from_rgb(145, 86, 0)
        };
        match crate::print_cost::remaining_filament(&self.spool_remaining, weight) {
            Ok(Some(estimate)) => {
                if !estimate.fits {
                    ui.colored_label(amber, format!("Doesn’t fit: about {} short.", crate::units::grams(-estimate.remaining_g)));
                } else if estimate.below_reserve {
                    ui.colored_label(amber, format!("Fits, with about {} left. That’s below the {} reserve.", crate::units::grams(estimate.remaining_g), crate::units::grams(crate::print_cost::FILAMENT_RESERVE_G)));
                } else {
                    ui.label(format!("Fits, with about {} left.", crate::units::grams(estimate.remaining_g)));
                }
            }
            Ok(None) => {}
            Err(error) => { ui.colored_label(amber, error); }
        }
    }

    fn drying_reminder_ui(&mut self, ui: &mut egui::Ui) {
        self.dry_humidity.get_or_insert(80.);
        ui.separator();
        ui.label("Spool exposure reminder");
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_source("dry_reminder_material")
                .selected_text(match self.dry_material { DryMaterial::Petg => "PETG", DryMaterial::Nylon => "Nylon" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.dry_material, DryMaterial::Petg, "PETG");
                    ui.selectable_value(&mut self.dry_material, DryMaterial::Nylon, "Nylon");
                });
            ui.add(egui::Slider::new(self.dry_humidity.as_mut().unwrap(), 0. ..=100.).suffix("% RH").text("Humidity"));
        });
        if let Some(text) = dry_reminder_text(self.dry_material, self.dry_humidity.unwrap()) { ui.weak(text); }
    }

    pub fn start(
        &mut self,
        doc: &Document,
        selected: &[BodyId],
        path: PathBuf,
    ) -> Result<(), String> {
        if !self.direct_slicing_available() {
            return Err("Plonk only makes G-code for the tested Ender-3. Export a 3MF or STL for this printer.".into());
        }
        let set = self.sliceable_set(doc, selected)?;
        let app = cura_app()?;
        let profile = self.profile;
        let (send, receive) = mpsc::channel();
        let diagnostics = self.diagnostics.clone();
        let op = diagnostics.next_operation_id();
        let started = Instant::now();
        std::thread::Builder::new()
            .name("cura-slice".into())
            .spawn(move || {
                let result = slice(&app, set, &path, profile).map(|stats| (path, stats));
                diagnostics.record(Event::new(Operation::CuraSlice, if result.is_ok() { Outcome::Ok } else { Outcome::Error })
                    .elapsed(started.elapsed()).operation_id(op));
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

fn print_parts<'a>(doc: &'a Document, selected: &'a [BodyId]) -> impl Iterator<Item = (BodyId, &'a Body)> {
    doc.ids().zip(doc.bodies()).filter(move |(id, _)| {
        doc.is_body_shown(*id) && (selected.is_empty() || selected.contains(id))
    })
}

fn print_bodies<'a>(doc: &'a Document, selected: &'a [BodyId]) -> impl Iterator<Item = &'a Body> {
    print_parts(doc, selected).map(|(_, body)| body)
}

fn printable_body(body: &Body) -> bool {
    match body {
        Body::ImportedMesh { facets, .. } => facets.printable(),
        _ => true,
    }
}

fn stl_file_names<'a>(names: impl IntoIterator<Item = &'a str>, existing: Vec<String>) -> Vec<String> {
    let mut used: HashSet<_> = existing.into_iter().map(|name| name.to_lowercase()).collect();
    names.into_iter().map(|name| {
        let mut clean = String::new();
        for c in name.trim().chars() {
            let c = if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c };
            // Leave room for the extension and any duplicate number.
            if clean.len() + c.len_utf8() > 180 {
                break;
            }
            clean.push(c);
        }
        let base = clean.trim_matches([' ', '.']);
        let device = base.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || device.strip_prefix("COM").or_else(|| device.strip_prefix("LPT"))
                .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
        let base = if base.is_empty() { "Body".into() } else if reserved { format!("_{base}") } else { base.to_owned() };
        let mut file = format!("{base}.stl");
        for number in 2.. {
            if used.insert(file.to_lowercase()) {
                break;
            }
            file = format!("{base} {number}.stl");
        }
        file
    }).collect()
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

fn prepared(set: &Document, kernel: &OcctKernel) -> Result<(Vec<u8>, cad_io::StlCheck), String> {
    for body in set.bodies() {
        kernel
            .evaluate(body)
            .as_ref()
            .as_ref()
            .map_err(Clone::clone)?;
    }
    cad_io::prepare_stl(set, kernel)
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
    total_g: f64,
}

fn slice(
    app: &Path,
    set: Document,
    path: &Path,
    profile: PrintProfile,
) -> Result<SliceStats, String> {
    let (gcode, mut stats) = slice_gcode(app, set, profile)?;
    (stats.part_g, stats.support_g, stats.total_g) =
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
    set: Document,
    profile: PrintProfile,
) -> Result<(String, SliceStats), String> {
    slice_gcode_until(app, set, profile, &AtomicBool::new(false))
        .map(|sliced| (sliced.gcode, sliced.stats))
}

/// Checked G-code, with the extent of the model it was sliced from.
struct Sliced {
    gcode: String,
    stats: SliceStats,
    /// The parts' extent in model space, before Cura centres them on the bed.
    model: ([f64; 3], [f64; 3]),
}

const SLICE_STOPPED: &str = "The slice was stopped.";

fn check_cancelled(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Relaxed) { Err(SLICE_STOPPED.into()) } else { Ok(()) }
}

/// [`slice_gcode`], giving up (and ending CuraEngine) once `stop` is set.
fn slice_gcode_until(
    app: &Path,
    set: Document,
    profile: PrintProfile,
    stop: &AtomicBool,
) -> Result<Sliced, String> {
    let stopped = || check_cancelled(stop);
    let resources = app.join("Contents/Resources");
    let engine = resources.join("CuraEngine");
    let mut probe = Command::new(&engine);
    probe.arg("help");
    let version = output_within(probe, ENGINE_PROBE_LIMIT, stopped)
        .map_err(|error| format!("Couldn't check the CuraEngine version: {error}"))?;
    let Some(series) = engine_series(&version) else {
        return Err("This preset supports CuraEngine 5.13 and 5.14. Use Open in Cura for another version.".into());
    };
    let definitions = resources.join("share/cura/resources/definitions");
    let extruders = resources.join("share/cura/resources/extruders");
    let machine = definitions.join("creality_ender3.def.json");
    let extruder = extruders.join("creality_base_extruder_0.def.json");
    if !machine.is_file() || !extruder.is_file() {
        return Err("The installed Cura is missing the Ender-3 definitions.".into());
    }
    stopped()?;
    let (mesh, check) = prepared(&set, &OcctKernel::default())?;
    stopped()?;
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
    if series == EngineSeries::V5_14 && profile.supports != crate::print_profile::Supports::Off {
        // The standalone engine needs a support extruder picked explicitly.
        cmd.args(["-s", "support_extruder_nr=0"]);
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
    stopped()?;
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
    let status = wait_while(&mut child, SLICE_LIMIT, stopped)?
        .ok_or("CuraEngine did not finish within two minutes.")?;
    stopped()?;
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
    stopped()?;
    let gcode = fs::read_to_string(raw).map_err(show)?;
    stopped()?;
    let (gcode, stats) = check_slice(&gcode, &log, series)?;
    let model = (check.low.map(f64::from), check.high.map(f64::from));
    Ok(Sliced { gcode, stats, model })
}

/// How long CuraEngine may take to print its version.
const ENGINE_PROBE_LIMIT: Duration = Duration::from_secs(15);
/// How long CuraEngine may take to slice.
const SLICE_LIMIT: Duration = Duration::from_secs(120);
/// Most output kept from each stream of a short command.
const PROBE_OUTPUT_BYTES: u64 = 1024 * 1024;

fn terminate(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
fn wait_within(child: &mut Child, limit: Duration) -> Result<Option<ExitStatus>, String> {
    wait_while(child, limit, || Ok(()))
}

fn wait_while(
    child: &mut Child,
    limit: Duration,
    check: impl Fn() -> Result<(), String>,
) -> Result<Option<ExitStatus>, String> {
    let start = Instant::now();
    loop {
        if let Err(error) = check() {
            terminate(child);
            return Err(error);
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) => {}
            Err(error) => {
                terminate(child);
                return Err(show(error));
            }
        }
        if start.elapsed() >= limit {
            terminate(child);
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Capture into files so a helper that inherits output cannot hold up the
/// caller after the child exits. Check the budget while the child is running.
fn output_within(
    mut cmd: Command, limit: Duration, check: impl Fn() -> Result<(), String>,
) -> Result<Output, String> {
    check()?;
    let scratch = Scratch::new(&std::env::temp_dir()).map_err(show)?;
    let stdout = scratch.path().join("stdout");
    let stderr = scratch.path().join("stderr");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(File::create(&stdout).map_err(show)?)
        .stderr(File::create(&stderr).map_err(show)?)
        .spawn()
        .map_err(show)?;
    let Some(status) = wait_while(&mut child, limit, || {
        check()?;
        for path in [&stdout, &stderr] {
            if fs::metadata(path).map_err(show)?.len() > PROBE_OUTPUT_BYTES {
                return Err("Version check produced too much output.".into());
            }
        }
        Ok(())
    })? else {
        return Err(format!("it didn't finish within {} s", limit.as_secs_f32()));
    };
    let read = |path: &Path| -> Result<Vec<u8>, String> {
        check()?;
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(show)?
            .take(PROBE_OUTPUT_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(show)?;
        if bytes.len() as u64 > PROBE_OUTPUT_BYTES {
            return Err("Version check produced too much output.".into());
        }
        Ok(bytes)
    };
    Ok(Output { status, stdout: read(&stdout)?, stderr: read(&stderr)? })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EngineSeries {
    V5_13,
    V5_14,
}

fn engine_series(output: &Output) -> Option<EngineSeries> {
    [&output.stdout, &output.stderr].into_iter().find_map(|bytes| {
        String::from_utf8_lossy(bytes)
            .lines()
            .filter_map(|line| line.trim().strip_prefix("Cura_SteamEngine version "))
            .filter_map(|version| version.rsplit_once('.'))
            .filter(|(_, patch)| !patch.is_empty() && patch.bytes().all(|digit| digit.is_ascii_digit()))
            .find_map(|(series, _)| match series {
                "5.13" => Some(EngineSeries::V5_13),
                "5.14" => Some(EngineSeries::V5_14),
                _ => None,
            })
    })
}

fn check_slice(gcode: &str, log: &str, series: EngineSeries) -> Result<(String, SliceStats), String> {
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
    const TARGET: &str = ";TARGET_MACHINE.NAME:Creality Ender-3";
    let (gcode, seconds) = match series {
        EngineSeries::V5_13 => {
            // 5.13 logs the real header and leaves a placeholder in the file.
            let seconds = log.lines()
                .find_map(|line| line.split_once("Print time (s): "))
                .and_then(|(_, time)| time.parse().ok())
                .ok_or_else(incomplete)?;
            let (_, measured) = log.rsplit_once(";FLAVOR:Marlin\n").ok_or_else(incomplete)?;
            let (header, _) = measured.split_once("\n\n").ok_or_else(incomplete)?;
            let (_, toolpath) = gcode.split_once("\n\n").ok_or_else(incomplete)?;
            (format!(";FLAVOR:Marlin\n{header}\n\n{toolpath}"), seconds)
        }
        EngineSeries::V5_14 => {
            // 5.14 puts the measured header directly in the file.
            let seconds = gcode.lines().take_while(|line| line.starts_with(';'))
                .find_map(|line| line.strip_prefix(";TIME:"))
                .and_then(|time| time.parse().ok())
                .ok_or_else(incomplete)?;
            (gcode.to_owned(), seconds)
        }
    };
    if !gcode.starts_with(";FLAVOR:Marlin\n")
        || !gcode.lines().take_while(|line| line.starts_with(';')).any(|line| line == TARGET)
    {
        return Err(incomplete());
    }
    Ok((
        gcode,
        SliceStats {
            layers,
            seconds,
            part_g: 0.,
            support_g: 0.,
            total_g: 0.,
        },
    ))
}

#[cfg(test)]
mod tests {
    // Signal 0 checks for a live or unreaped process without starting ps.
    fn assert_process_reaped(pid: u32) {
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        let result = unsafe { kill(i32::try_from(pid).unwrap(), 0) };
        let error = std::io::Error::last_os_error();
        assert!(result == -1 && error.raw_os_error() == Some(3),
            "Process {pid} still exists or could not be checked: {error}");
    }


    use super::*;

    #[test]
    fn bed_margins_report_centered_and_off_center_parts() {
        assert_eq!(bed_margins(([40., 30.], [60., 70.]), [100., 100.]), Some([40., 40., 30., 30.]));
        assert_eq!(bed_margins(([10., 25.], [30., 65.]), [100., 100.]), Some([10., 70., 25., 35.]));
    }

    #[test]
    fn bed_margins_allow_exact_edges_and_report_overhang() {
        assert_eq!(bed_margins(([0., 0.], [100., 80.]), [100., 80.]), Some([0., 0., 0., 0.]));
        assert_eq!(bed_margins(([-2., 4.], [105., 82.]), [100., 80.]), Some([-2., -5., 4., -2.]));
        assert_eq!(bed_margins(([2., 0.], [1., 5.]), [100., 80.]), None);
    }

    #[test]
    fn bed_outline_perimeter_uses_the_xy_bounds() {
        assert_eq!(bed_outline_perimeter(([2., 3., 0.], [12., 8., 4.])), 30.);
        assert_eq!(bed_outline_perimeter(([0.; 3], [0.; 3])), 0.);
    }

    #[test]
    fn overhang_angle_handles_horizontal_vertical_sloped_and_empty_facets() {
        let horizontal_down = [[0., 0., 0.], [0., 1., 0.], [1., 0., 0.]];
        let vertical = [[0., 0., 0.], [0., 0., 1.], [0., 1., 0.]];
        let sloped_45 = [[0., 0., 0.], [0., 1., 0.], [1., 0., 1.]];
        let angle = |triangle: [[f64; 3]; 3]| {
            crate::display_mesh::steepest_overhang_angle(&triangle, &[[0, 1, 2]])
        };
        assert!((angle(horizontal_down).unwrap() - 90.).abs() < 1e-9);
        assert!(angle(vertical).unwrap().abs() < 1e-9);
        assert!((angle(sloped_45).unwrap() - 45.).abs() < 1e-9);
        assert_eq!(crate::display_mesh::steepest_overhang_angle(&[], &[]), None);
        let horizontal_up = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
        assert_eq!(angle(horizontal_up), None);
        let degenerate = [[0., 0., 0.], [1., 0., 0.], [2., 0., 0.]];
        assert_eq!(angle(degenerate), None);
    }

    #[test]
    fn an_active_preview_worker_prevents_a_second_launch() {
        let mut panel = Panel::default();
        let (send, receive) = mpsc::channel::<()>();
        let worker = std::thread::spawn(move || { let _ = receive.recv(); });
        panel.preview_worker = Some(worker);
        let error = panel.start_preview(&Document::default(), &[]).unwrap_err();
        assert!(error.contains("still stopping"));
        panel.preview_job = Some(PreviewJob {
            input: PreviewInput::default(),
            receiver: mpsc::channel().1,
            stop: Arc::default(),
        });
        assert!(panel.start_preview(&Document::default(), &[]).unwrap_err().contains("still running"));
        send.send(()).unwrap();
        panel.preview_worker.take().unwrap().join().unwrap();
    }

    #[test]
    fn cancelling_a_version_probe_kills_and_reaps_it() {
        let dir = Scratch::new(&std::env::temp_dir()).unwrap();
        let pid_file = dir.path().join("pid");
        let mut probe = Command::new("/bin/sh");
        probe.args(["-c", r#"echo $$ > "$1"; exec /bin/sleep 30"#, "sh"]).arg(&pid_file);
        let error = output_within(probe, Duration::from_secs(5), || {
            if fs::read_to_string(&pid_file).is_ok_and(|pid| !pid.trim().is_empty()) {
                Err(SLICE_STOPPED.into())
            } else {
                Ok(())
            }
        }).unwrap_err();
        assert_eq!(error, SLICE_STOPPED);
        let pid = fs::read_to_string(&pid_file).unwrap();
        assert_process_reaped(pid.trim().parse().unwrap());
    }

    #[test]
    fn custom_printers_do_not_use_the_ender3_engine() {
        let mut panel = Panel {
            workspace: true,
            bed: Bed::Custom { width: 260., depth: 260., height: 260. },
            ..Panel::default()
        };
        let doc = Document::default();
        assert!(!panel.direct_slicing_available());
        assert!(panel.start_preview(&doc, &[]).unwrap_err().contains("custom bed"));
        assert!(panel.start(&doc, &[], "not-written.gcode".into()).unwrap_err().contains("only makes G-code"));
        panel.bed = Bed::Ender3;
        assert!(panel.direct_slicing_available());
    }

    #[test]
    fn a_short_command_returns_its_output_in_time() {
        let mut echo = Command::new("/bin/echo");
        echo.arg("Cura_SteamEngine version 5.13.0");
        let output = output_within(echo, Duration::from_secs(10), || Ok(())).unwrap();
        assert!(output.status.success());
        assert_eq!(engine_series(&output), Some(EngineSeries::V5_13));
        let mut other = Command::new("/bin/sh");
        other.args(["-c", "echo Cura_SteamEngine version 5.12.0 1>&2; exit 3"]);
        let output = output_within(other, Duration::from_secs(10), || Ok(())).unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(String::from_utf8_lossy(&output.stderr).trim(), "Cura_SteamEngine version 5.12.0");
        assert_eq!(engine_series(&output), None);
    }

    #[test]
    fn only_the_supported_cura_series_are_accepted() {
        let output = Command::new("/usr/bin/true").output().unwrap();
        for (version, expected) in [
            ("5.13.2", Some(EngineSeries::V5_13)),
            ("5.14.0", Some(EngineSeries::V5_14)),
            ("5.14.12", Some(EngineSeries::V5_14)),
            ("5.14", None),
            ("5.14.0-beta", None),
            ("5.140.0", None),
            ("5.15.0", None),
            ("6.14.0", None),
        ] {
            let output = Output {
                status: output.status,
                stdout: vec![],
                stderr: format!("Cura_SteamEngine version {version}\n").into_bytes(),
            };
            assert_eq!(engine_series(&output), expected, "{version}");
        }
    }

    #[test]
    fn a_command_past_its_deadline_is_killed_and_reaped() {
        let dir = Scratch::new(&std::env::temp_dir()).unwrap();
        let pid_file = dir.path().join("pid");
        let mut slow = Command::new("/bin/sh");
        slow.arg("-c")
            .arg(r#"echo $$ > "$1"; exec /bin/sleep 30"#)
            .arg("sh")
            .arg(&pid_file);
        let start = Instant::now();
        let error = output_within(slow, Duration::from_millis(300), || Ok(())).unwrap_err();
        assert!(error.contains("didn't finish"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        let pid = fs::read_to_string(&pid_file).unwrap();
        // Reaped: no process left with that id, not even a zombie.
        assert_process_reaped(pid.trim().parse().unwrap());
        let mut done = Command::new("/usr/bin/true").spawn().unwrap();
        assert!(wait_within(&mut done, Duration::from_secs(10)).unwrap().unwrap().success());
    }

    fn block_doc() -> Document {
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([10., 20., 0.], 30., 20., 5.).unwrap());
        doc
    }

    const ONE_WALL: &str = ";LAYER:0\n;TYPE:WALL-OUTER\nG0 X80 Y90 Z0.2\nG1 X100 Y90 E1\n";

    type PreviewSender = mpsc::Sender<Result<crate::print_preview::Prepared, String>>;

    /// A preview job for the panel's current setup, as if a slice were running.
    fn running_preview(panel: &mut Panel, doc: &Document, selected: &[BodyId]) -> (PreviewSender, Arc<AtomicBool>) {
        let (send, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        panel.preview_job = Some(PreviewJob { input: panel.preview_input(doc, selected), receiver, stop: stop.clone() });
        (send, stop)
    }

    fn draw_once(panel: &mut Panel, doc: &Document, kernel: &crate::test_engine::TestKernel) {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| { panel.draw(ctx, doc, kernel, &[]); });
    }

    #[test]
    fn changing_tilt_discards_a_completed_preview_before_it_is_drawn() {
        let doc = block_doc();
        let kernel = crate::test_engine::kernel();
        let mut panel = Panel { open: true, workspace: true, step: Step::Preview, ..Panel::default() };
        let (send, stop) = running_preview(&mut panel, &doc, &[]);
        send.send(Ok(crate::print_preview::prepare(ONE_WALL, None))).unwrap();
        panel.tilt = [90., 0.];
        draw_once(&mut panel, &doc, &kernel);
        assert!(panel.preview.toolpath.is_none());
        assert!(panel.preview_job.is_none());
        assert!(stop.load(Ordering::Relaxed), "the stale slice was told to stop");
    }

    #[test]
    fn a_finished_preview_is_shown_as_the_slicing_thread_prepared_it() {
        let doc = block_doc();
        let kernel = crate::test_engine::kernel();
        let mut panel = Panel { open: true, workspace: true, step: Step::Preview, ..Panel::default() };
        let (send, _) = running_preview(&mut panel, &doc, &[]);
        let prepared = crate::print_preview::prepare(ONE_WALL, Some(([10., 20., 0.], [40., 40., 5.])));
        send.send(Ok(prepared.clone())).unwrap();
        draw_once(&mut panel, &doc, &kernel);
        assert!(panel.preview_job.is_none());
        assert_eq!(panel.preview.toolpath.as_ref(), Some(&prepared.toolpath));
        assert_eq!(panel.preview.layer, 1);
        let id = doc.ids().next().unwrap();
        assert!(panel.preview.hides(id), "the real part hides under its toolpath");
        assert!(panel.preview_message.is_none());
        // The same setup keeps it on the next frame.
        draw_once(&mut panel, &doc, &kernel);
        assert!(panel.preview.toolpath.is_some());
    }

    #[test]
    fn preview_errors_and_a_lost_worker_are_shown() {
        let doc = block_doc();
        let kernel = crate::test_engine::kernel();
        let mut panel = Panel { open: true, workspace: true, step: Step::Preview, ..Panel::default() };
        let (send, _) = running_preview(&mut panel, &doc, &[]);
        send.send(Err("CuraEngine did not finish within two minutes.".into())).unwrap();
        draw_once(&mut panel, &doc, &kernel);
        let message = panel.preview_message.take().unwrap();
        assert!(message.contains("within two minutes"), "{message}");
        assert!(panel.preview_job.is_none());
        let (send, _) = running_preview(&mut panel, &doc, &[]);
        drop(send);
        draw_once(&mut panel, &doc, &kernel);
        assert!(panel.preview_message.as_deref().is_some_and(|m| m.contains("stopped before finishing")));
        assert!(panel.preview_job.is_none());
        assert!(panel.preview.toolpath.is_none());
    }

    #[test]
    fn a_running_preview_stops_when_its_setup_changes_or_the_panel_closes() {
        let mut doc = block_doc();
        let ids: Vec<_> = doc.ids().collect();
        let mut panel = Panel { open: true, workspace: true, ..Panel::default() };
        let (_send, stop) = running_preview(&mut panel, &doc, &[]);
        panel.check_preview(&doc, &[]);
        assert!(!stop.load(Ordering::Relaxed), "an unchanged setup keeps slicing");
        doc.resize(ids[0], [20., 20., 20.]).unwrap();
        panel.check_preview(&doc, &[]);
        assert!(stop.load(Ordering::Relaxed) && panel.preview_job.is_none());
        let (_send, stop) = running_preview(&mut panel, &doc, &[]);
        panel.workspace = false;
        panel.open = false;
        panel.check_preview(&doc, &[]);
        assert!(stop.load(Ordering::Relaxed) && panel.preview_job.is_none());
    }

    #[test]
    fn a_stopped_slice_ends_its_engine_promptly() {
        let stop = Arc::new(AtomicBool::new(false));
        let mut slow = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = slow.id();
        let flag = stop.clone();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            flag.store(true, Ordering::Relaxed);
        });
        let start = Instant::now();
        let error = wait_while(&mut slow, SLICE_LIMIT, || {
            if stop.load(Ordering::Relaxed) { Err(SLICE_STOPPED.to_owned()) } else { Ok(()) }
        })
        .unwrap_err();
        stopper.join().unwrap();
        assert_eq!(error, SLICE_STOPPED);
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        assert_process_reaped(pid);
    }

    #[test]
    fn the_print_set_is_kept_until_the_parts_or_tilt_change() {
        let kernel = crate::test_engine::kernel();
        let mut doc = block_doc();
        doc.add(Body::new([50., 0., 0.], [5.; 3]).unwrap());
        let ids: Vec<_> = doc.ids().collect();
        let mut panel = Panel { open: true, workspace: true, ..Panel::default() };
        let address = |panel: &Panel| panel.prep.as_ref().unwrap().set.bodies().as_ptr();
        let first = panel.print_bounds(&doc, &[], &kernel).unwrap();
        assert!((first.0[0] - 10.).abs() < 1e-6 && (first.1[0] - 55.).abs() < 1e-6, "{first:?}");
        let kept = address(&panel);
        assert_eq!(panel.print_bounds(&doc, &[], &kernel), Some(first));
        assert_eq!(address(&panel), kept, "an unchanged frame reuses the set");
        // The same answer as working it out afresh, for every change that matters.
        let check = |panel: &mut Panel, doc: &Document, selected: &[BodyId], what: &str| {
            let cached = panel.print_bounds(doc, selected, &kernel);
            let fresh = solid_bounds(panel.print_set(doc, selected).unwrap().bodies(), &kernel);
            assert_eq!(cached, fresh, "{what}");
            assert_eq!(panel.prep.as_ref().unwrap().set.bodies(), panel.print_set(doc, selected).unwrap().bodies(), "{what}");
        };
        panel.tilt = [90., 0.];
        check(&mut panel, &doc, &[], "tilt");
        check(&mut panel, &doc, &ids[1..], "selection");
        doc.resize(ids[1], [8.; 3]).unwrap();
        check(&mut panel, &doc, &ids[1..], "edited part");
        let mut info = doc.body_info(ids[1]);
        info.visible = false;
        doc.set_body_info(ids[1], info);
        // Only a hidden part chosen: nothing to print, and nothing kept.
        assert_eq!(panel.print_bounds(&doc, &ids[1..], &kernel), None);
        assert!(panel.prep.is_none());
        check(&mut panel, &doc, &[], "hidden part");
        panel.workspace = false;
        check(&mut panel, &doc, &[], "left the workspace (no tilt)");
    }

    #[test]
    fn a_preview_stays_only_while_its_setup_matches() {
        let mut doc = block_doc();
        doc.add(Body::new([0.; 3], [5.; 3]).unwrap());
        let ids: Vec<_> = doc.ids().collect();
        let chosen = &ids[..1];
        let mut panel = Panel { open: true, workspace: true, ..Panel::default() };
        for change in 0..7 {
            panel.workspace = true;
            panel.bed = Bed::Ender3;
            panel.tilt = [0.; 2];
            panel.profile = PrintProfile::default();
            panel.preview_input = Some(panel.preview_input(&doc, chosen));
            panel.preview.toolpath = Some(Default::default());
            panel.check_preview(&doc, chosen);
            assert!(panel.preview.toolpath.is_some(), "unchanged setup must keep the preview");
            let mut selection = chosen;
            match change {
                0 => panel.tilt = [90., 0.],
                1 => panel.bed = Bed::Custom { width: 200., depth: 200., height: 200. },
                2 => panel.profile.material = 1,
                3 => panel.profile.quality = 0,
                4 => selection = &ids[1..],
                5 => doc.resize(ids[0], [20., 20., 20.]).unwrap(),
                _ => panel.workspace = false,
            }
            panel.check_preview(&doc, selection);
            assert!(panel.preview.toolpath.is_none(), "stale input {change} was accepted");
        }
    }

    #[test]
    fn preview_differences_are_signed_and_include_total_filament_and_support() {
        let a = PreviewSummary { seconds: 600, filament_g: 24., support_g: 5. };
        let b = PreviewSummary { seconds: 450, filament_g: 25.5, support_g: 2. };
        assert_eq!(b.difference(a), (-2.5, 1.5, -3.));
        assert_eq!(a.difference(b), (2.5, -1.5, 3.));
        assert_eq!(a.difference(a), (0., 0., 0.));
    }

    #[test]
    fn preview_summary_uses_the_sliced_material_and_all_filament() {
        let path = Toolpath { seconds: 600, filament_mm: 1000., part_mm: 700., support_mm: 200., ..Toolpath::default() };
        let profile = PrintProfile { material: 1, ..PrintProfile::default() };
        let summary = PreviewSummary::from_toolpath(&path, profile);
        let density = profile.material().density_kg_m3;
        assert_eq!(summary.seconds, 600);
        assert_eq!(summary.filament_g, grams(1000., density));
        assert_eq!(summary.support_g, grams(200., density));
    }

    #[test]
    fn drying_reminder_lookup_handles_materials_and_humidity_boundaries() {
        assert_eq!(dry_reminder_hours(DryMaterial::Petg, 40.), Some(24));
        assert_eq!(dry_reminder_hours(DryMaterial::Nylon, 40.), Some(8));
        assert_eq!(dry_reminder_hours(DryMaterial::Petg, 0.), Some(72));
        assert_eq!(dry_reminder_hours(DryMaterial::Petg, 100.), Some(12));
        assert_eq!(dry_reminder_hours(DryMaterial::Petg, -20.), Some(72));
        assert_eq!(dry_reminder_hours(DryMaterial::Petg, 150.), Some(12));
        assert_eq!(dry_reminder_hours(DryMaterial::Petg, f64::NAN), None);
        assert_eq!(dry_reminder_hours(DryMaterial::Petg, f64::INFINITY), None);
    }

    #[test]
    fn drying_reminder_displays_a_fixed_humidity_reminder_and_limit() {
        let text = dry_reminder_text(DryMaterial::Nylon, 80.).unwrap();
        assert!(text.contains("At 80% RH"));
        assert!(text.contains("nylon after about 5 hours"));
        assert!(text.contains("does not measure filament moisture"));
    }

    #[test]
    fn a_pinned_slice_survives_setup_changes_until_the_bodies_change_or_the_panel_closes() {
        let mut doc = block_doc();
        doc.add(Body::new([50., 0., 0.], [5.; 3]).unwrap());
        let ids: Vec<_> = doc.ids().collect();
        let chosen = &ids[..1];
        let mut panel = Panel { open: true, workspace: true, ..Panel::default() };
        let pin = |panel: &mut Panel, doc: &Document| {
            let input = panel.preview_input(doc, chosen);
            let summary = PreviewSummary::from_toolpath(&Toolpath::default(), input.profile);
            panel.preview_baseline = Some(PreviewBaseline { input, summary });
        };

        pin(&mut panel, &doc);
        panel.preview_input = Some(panel.preview_input(&doc, chosen));
        panel.preview.toolpath = Some(Toolpath::default());
        panel.tilt = [90., 0.];
        panel.check_preview(&doc, chosen);
        assert!(panel.preview.toolpath.is_none());
        assert_eq!(panel.preview_baseline.as_ref().unwrap().input.tilt, [0.; 2]);

        panel.profile.material = 1;
        panel.profile.quality = 0;
        panel.profile.supports = crate::print_profile::Supports::Smart;
        panel.bed = Bed::Custom { width: 200., depth: 200., height: 200. };
        panel.check_preview(&doc, chosen);
        let pinned = &panel.preview_baseline.as_ref().unwrap().input;
        assert_eq!(pinned.profile, PrintProfile::default());
        assert_eq!(pinned.bed, Bed::Ender3);

        panel.check_preview(&doc, &ids[1..]);
        assert!(panel.preview_baseline.is_none());

        pin(&mut panel, &doc);
        doc.resize(ids[0], [20., 20., 20.]).unwrap();
        panel.check_preview(&doc, chosen);
        assert!(panel.preview_baseline.is_none());

        pin(&mut panel, &doc);
        panel.open = false;
        panel.workspace = false;
        panel.check_preview(&doc, chosen);
        assert!(panel.preview_baseline.is_none());
    }

    #[test]
    fn a_multi_body_handoff_exports_named_objects() {
        let mut doc = block_doc();
        doc.add(Body::new([21., 0., 0.], [25., 5., 5.]).unwrap());
        let ids: Vec<_> = doc.ids().collect();
        for (id, name) in ids.into_iter().zip(["Switch housing", "Snap insert"]) {
            let mut info = doc.body_info(id);
            info.name = name.into();
            doc.set_body_info(id, info);
        }
        let panel = Panel { workspace: true, tilt: [90., 0.], ..Panel::default() };
        let set = panel.print_set(&doc, &[]).unwrap();
        let output = cad_io::write_3mf(&set, &crate::test_engine::kernel()).unwrap();
        assert_eq!(output.objects, 2);
        for name in ["Switch housing", "Snap insert"] {
            assert!(output.bytes.windows(name.len()).any(|w| w == name.as_bytes()));
        }
    }

    #[test]
    fn slicing_names_an_open_stl_mesh_and_skips_it_when_hidden() {
        let open = Body::imported_mesh([[[10., 0., 0.], [11., 0., 0.], [10., 1., 0.]]]).unwrap();
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [5.; 3]).unwrap(), open]);
        let id = doc.id_at(1).unwrap();
        let mut info = doc.body_info(id);
        info.name = "Lid".into();
        doc.set_body_info(id, info.clone());
        let panel = Panel::default();
        let error = panel.sliceable_set(&doc, &[]).unwrap_err();
        assert!(error.contains("‘Lid’") && error.contains("hide it"), "{error}");
        info.visible = false;
        doc.set_body_info(id, info);
        assert_eq!(panel.sliceable_set(&doc, &[]).unwrap().bodies().len(), 1);
    }

    #[test]
    fn tilt_is_for_printing_only_and_never_changes_the_model() {
        let kernel = crate::test_engine::kernel();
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
        let kernel = crate::test_engine::kernel();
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
    fn stl_names_are_safe_and_unique() {
        assert_eq!(
            stl_file_names(
                [" ../Top\\Side:*?\"<>|\n. ", "..", "NUL.txt", "Lid", "Lid", "Lid 2", "lid"],
                vec!["LID.STL".into()],
            ),
            ["_Top_Side________.stl", "Body.stl", "_NUL.txt.stl", "Lid 2.stl", "Lid 3.stl", "Lid 2 2.stl", "lid 4.stl"],
        );
        let long = "界".repeat(100);
        let names = stl_file_names([long.as_str(), long.as_str()], vec![]);
        assert_eq!(names, [format!("{}.stl", "界".repeat(60)), format!("{} 2.stl", "界".repeat(60))]);
    }

    #[test]
    fn exports_each_visible_solid_as_its_own_tilted_stl() {
        let mut doc = block_doc();
        doc.add(Body::new([50., 20., 0.], [12., 8., 4.]).unwrap());
        doc.add(Body::new([10., 40., 0.], [3.; 3]).unwrap());
        doc.add(Body::imported_mesh([[[1., 0., 0.], [2., 0., 0.], [1., 1., 0.]]]).unwrap());
        let ids: Vec<_> = doc.ids().collect();
        for (index, &id) in ids.iter().enumerate() {
            let mut info = doc.body_info(id);
            if index < 2 {
                info.name = "Bracket".into();
            }
            info.visible = index != 2;
            doc.set_body_info(id, info);
        }
        let panel = Panel { workspace: true, tilt: [90., 0.], ..Panel::default() };
        let kernel = crate::test_engine::kernel();
        let root = std::env::temp_dir();
        let folder = Scratch::new(&root).unwrap();
        assert_eq!(panel.export_each_body(&doc, &kernel, &[], folder.path()).unwrap(), 2);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
        for (name, expected) in [("Bracket.stl", [30., 5., 20.]), ("Bracket 2.stl", [12., 4., 8.])] {
            let bytes = fs::read(folder.path().join(name)).unwrap();
            let check = cad_io::check_stl(&cad_io::read_stl(&bytes).unwrap());
            let size = std::array::from_fn(|i| check.high[i] - check.low[i]);
            assert!(check.closed && check.oriented && check.volume > 0., "{name}: {check:?}");
            assert_eq!(bytes.len(), 84 + 12 * 50, "{name}");
            assert_eq!(size, expected, "{name}");
        }

        let original = fs::read(folder.path().join("Bracket.stl")).unwrap();
        assert_eq!(panel.export_each_body(&doc, &kernel, &ids[1..], folder.path()).unwrap(), 1);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 3);
        assert!(folder.path().join("Bracket 3.stl").is_file());
        assert_eq!(fs::read(folder.path().join("Bracket.stl")).unwrap(), original);
        assert!(panel.export_each_body(&doc, &kernel, &ids[2..], folder.path()).is_err());
    }

    #[test]
    fn custom_beds_check_the_fit_but_never_make_g_code() {
        let kernel = crate::test_engine::kernel();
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
    fn named_beds_reload_and_change_the_fit_of_a_190_mm_part() {
        let small = Bed::Custom { width: 180., depth: 180., height: 180. };
        let large = Bed::Custom { width: 256., depth: 256., height: 256. };
        let folder = Scratch::new(&std::env::temp_dir()).unwrap();
        let file = folder.path().join("settings/print-beds.txt");
        let mut settings = BedSettings::load(&file);
        assert_eq!(settings.selection(), ("", Bed::Ender3));
        settings.remember("Home", small).unwrap();
        settings.save(&file).unwrap();
        settings.remember("Makerspace", large).unwrap();
        settings.save(&file).unwrap();
        let mut settings = BedSettings::load(&file);
        assert_eq!(settings.custom, vec![("Home".into(), small), ("Makerspace".into(), large)]);
        assert_eq!(settings.selection(), ("Makerspace", large));

        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 190., 20., 5.).unwrap());
        let kernel = crate::test_engine::kernel();
        let mut panel = Panel { workspace: true, ..Panel::default() };
        panel.apply_bed_settings(settings.clone());
        let bounds = panel.print_bounds(&doc, &[], &kernel);
        assert!(fit_bounds(bounds, panel.bed).2.is_empty());
        settings.selected = Some(0);
        settings.save(&file).unwrap();
        panel.apply_bed_settings(BedSettings::load(&file));
        assert_eq!(panel.bed_name, "Home");
        assert_eq!(fit_bounds(bounds, panel.bed).2, vec!["width"]);
        assert!(!panel.direct_slicing_available());
    }

    #[test]
    fn fit_reports_smallest_centered_edge_margin() {
        let bed = Bed::Custom { width: 200., depth: 180., height: 250. };
        let (size, margin, over) = fit_bounds(Some(([0., 0., 0.], [100., 80., 20.])), bed);
        assert_eq!(size, [100., 80., 20.]);
        assert_eq!(margin, Some(50.));
        assert!(over.is_empty());

        let (_, margin, over) = fit_bounds(Some(([0., 0., 0.], [200., 50., 20.])), bed);
        assert_eq!(margin, Some(0.));
        assert!(over.is_empty());

        let (_, margin, over) = fit_bounds(Some(([0., 0., 0.], [210., 50., 20.])), bed);
        assert_eq!(margin, Some(-5.));
        assert_eq!(over, vec!["width"]);
    }

    #[test]
    fn bed_settings_skip_invalid_rows_and_update_duplicate_names() {
        let folder = Scratch::new(&std::env::temp_dir()).unwrap();
        let file = folder.path().join("print-beds.txt");
        fs::write(&file, "Missing\nHome\t200\t220\t250\nBroken\tNaN\t220\t250\nHome\t220\t220\t250\n").unwrap();
        let mut settings = BedSettings::load(&file);
        assert_eq!(settings.selection(), ("", Bed::Ender3));
        assert_eq!(settings.custom.len(), 1);
        assert_eq!(settings.custom[0].1.envelope(), [220., 220., 250.]);
        assert!(settings.remember(" ", settings.custom[0].1).is_err());
    }

    #[test]
    #[ignore = "requires CuraEngine 5.13 or 5.14 on macOS"]
    fn a_tilted_part_slices_the_way_it_shows() {
        let doc = block_doc();
        let app = cura_app().unwrap();
        let panel = Panel { workspace: true, tilt: [90., 0.], ..Panel::default() };
        let set = panel.print_set(&doc, &[]).unwrap();
        let (gcode, _) = slice_gcode(&app, set, PrintProfile::default()).unwrap();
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
        let check = |gcode: &str| check_slice(gcode, log, EngineSeries::V5_13);
        let (result, stats) = check(sample).unwrap();
        assert!(result.contains(";TIME:12"));
        assert_eq!((stats.layers, stats.seconds), (1, 12));
        assert!(check(&sample.replace("X1", "X{value}")).is_err());
        assert!(check(&sample.replace("COUNT:1", "COUNT:2")).is_err());
        assert!(check(&sample.replace(" E1", "")).is_err());
    }

    #[test]
    fn cura_514_keeps_the_file_header_and_checks_the_toolpath() {
        let sample = ";FLAVOR:Marlin\n;TIME:12\n;TARGET_MACHINE.NAME:Creality Ender-3\nM190 S60\n;LAYER_COUNT:1\n;LAYER:0\nG1 X1 E1\n;End of Gcode";
        let check = |gcode: &str| check_slice(gcode, "", EngineSeries::V5_14);
        let (result, stats) = check(sample).unwrap();
        assert_eq!(result, sample);
        assert_eq!((stats.layers, stats.seconds), (1, 12));
        assert!(check(&sample.replace("Ender-3", "Other")).is_err());
        assert!(check(&sample.replace(";TIME:12", ";TIME:unknown")).is_err());
        assert!(check(&sample.replace("X1", "X{value}")).is_err());
        assert!(check(&sample.replace("COUNT:1", "COUNT:2")).is_err());
    }

    #[test]
    #[ignore = "requires CuraEngine 5.13 or 5.14 on macOS"]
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
                Document::from_bodies(vec![body.clone()]),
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
    #[ignore = "requires CuraEngine 5.13 or 5.14 on macOS"]
    fn slice_a_fit_coupon_with_installed_cura() {
        // The switch enclosure's knob-in-slot check, as a printable coupon.
        let kernel = crate::test_engine::kernel();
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
            Document::from_bodies(coupon.bodies),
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
    #[ignore = "requires CuraEngine 5.13 or 5.14 on macOS"]
    fn slice_drilled_block_with_installed_cura() {
        let fixture = include_str!("../../../examples/drilled-block.cadscene");
        let mut doc = cad_io::decode(fixture).unwrap();
        let folder = Scratch::new(&std::env::temp_dir()).unwrap();
        let path = folder.path().join("drilled block.gcode");
        let app = cura_app().unwrap();
        let stats = slice(&app, Document::from_bodies(doc.bodies().to_vec()), &path, PrintProfile::default()).unwrap();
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
        let revised = slice(&app, Document::from_bodies(doc.bodies().to_vec()), &path, PrintProfile::default()).unwrap();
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
        let fine = slice(&app, Document::from_bodies(doc.bodies().to_vec()), &path, petg).unwrap();
        let fine_gcode = fs::read_to_string(&path).unwrap();
        assert!(fine_gcode.contains("M109 S235") && fine_gcode.contains("M190 S80"));
        assert_eq!(fine.layers, 1 + ((10. - 0.2) / 0.12_f64).round() as usize);
        eprintln!("PETG fine: {} layers · {} s", fine.layers, fine.seconds);
    }
}
