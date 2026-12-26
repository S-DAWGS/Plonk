//! Send the current selection to the installed slicer or export a local print file.
use crate::engine_setting::Kernel;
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

/// External slicers receive geometry only; the user's own printer and
/// filament presets remain in that slicer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExternalSlicer {
    Anycubic,
    Orca,
}

impl ExternalSlicer {
    const ALL: [Self; 2] = [Self::Anycubic, Self::Orca];

    fn label(self) -> &'static str {
        match self {
            Self::Anycubic => "Anycubic Slicer Next",
            Self::Orca => "OrcaSlicer",
        }
    }

    fn bundle(self) -> &'static str {
        match self {
            Self::Anycubic => "AnycubicSlicerNext.app",
            Self::Orca => "OrcaSlicer.app",
        }
    }

    fn find_in(self, roots: impl IntoIterator<Item = PathBuf>) -> Result<PathBuf, String> {
        roots.into_iter().map(|root| root.join(self.bundle()))
            .find(|app| app.join("Contents/Info.plist").is_file())
            .ok_or_else(|| format!("Install {} in Applications and try again.", self.label()))
    }

    fn app(self) -> Result<PathBuf, String> {
        if !cfg!(target_os = "macos") {
            return Err("Opening an external slicer is supported on macOS.".into());
        }
        let user = std::env::var_os("HOME").map(PathBuf::from).map(|home| home.join("Applications"));
        self.find_in(std::iter::once(PathBuf::from("/Applications")).chain(user))
    }
}

fn external_open_command(app: &Path, file: &Path) -> Command {
    let mut cmd = Command::new("/usr/bin/open");
    cmd.arg("-a").arg(app).arg(file);
    cmd
}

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
    /// Nominal Anycubic Kobra S1 build volume; external slicing only.
    KobraS1,
    /// Any FDM printer: shown and checked here, sliced elsewhere (3MF, STL, Cura).
    Custom { width: f64, depth: f64, height: f64 },
}


impl Bed {
    /// The plate's width and depth, mm.
    pub fn plate(self) -> [f64; 2] {
        match self {
            Bed::Ender3 => BED_MM,
            Bed::KobraS1 => [250., 250.],
            Bed::Custom { width, depth, .. } => [width, depth],
        }
    }
    /// The space a print must fit in, mm.
    pub fn envelope(self) -> [f64; 3] {
        match self {
            Bed::Ender3 => ENDER3_ENVELOPE,
            Bed::KobraS1 => [250.; 3],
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

/// Print orientation in degrees about X, then Y, then Z (on the plate),
/// turning about their common middle. The model isn't changed.
pub type Tilt = [f64; 3];

/// The parts as they'll print: `bodies` turned by `tilt` about the middle of
/// them all. Returns the originals when there's no tilt.
pub fn tilted(bodies: &[Body], tilt: Tilt) -> Result<Vec<Body>, String> {
    if tilt.iter().all(|t| t.abs() < 1e-9) {
        return Ok(bodies.to_vec());
    }
    let motion = tilt_motion(bodies, tilt).ok_or("Nothing to print")?;
    bodies.iter().map(|b| b.moved(&motion).map_err(str::to_owned)).collect()
}

/// The turn a print tilt makes, about the middle of the parts. The same
/// pivot is used by export and the viewport, even if some of the printed
/// parts have been replaced by their toolpath preview.
fn tilt_motion<'a>(bodies: impl IntoIterator<Item = &'a Body>, tilt: Tilt) -> Option<cad_model::Motion> {
    if tilt.iter().all(|t| t.abs() < 1e-9) {
        return None;
    }
    let (low, high) = span(bodies)?;
    let pivot: [f64; 3] = std::array::from_fn(|i| 0.5 * (low[i] + high[i]));
    Some(cad_model::Motion::rotation(0, tilt[0], pivot)
        .then(&cad_model::Motion::rotation(1, tilt[1], pivot))
        .then(&cad_model::Motion::rotation(2, tilt[2], pivot)))
}

fn span<'a>(bodies: impl IntoIterator<Item = &'a Body>) -> Option<([f64; 3], [f64; 3])> {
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

type PrintBounds = ([f64; 3], [f64; 3]);

/// Actual print mesh bounds (even an open mesh may have a size), plus
/// checked solid volume only for valid closed geometry. Reuse the same
/// evaluated result: never measure the viewport's fallback box.
fn print_part_facts(body: &Body, kernel: &Kernel) -> (Option<PrintBounds>, Option<f64>) {
    let evaluated = kernel.evaluate(body);
    let Ok(actual) = evaluated.as_ref() else { return (None, None); };
    let mesh = &actual.mesh.mesh;
    if mesh.triangles.is_empty() || mesh.vertices.is_empty() {
        return (None, None);
    }
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in &mesh.vertices {
        if !p.iter().all(|v| v.is_finite()) {
            return (None, None);
        }
        for k in 0..3 {
            low[k] = low[k].min(p[k]);
            high[k] = high[k].max(p[k]);
        }
    }
    let volume = (actual.facts.valid
        && actual.facts.volume.is_finite() && actual.facts.volume > 0.
        && actual.mesh.checked_print_triangles().is_some_and(|t| !t.is_empty() && t.iter().flatten().all(|&i| i < mesh.vertices.len())))
        .then_some(actual.facts.volume);
    (Some((low, high)), volume)
}

fn combined_bounds(parts: &[Option<PrintBounds>]) -> Option<PrintBounds> {
    let (mut low, mut high) = (*parts.first()?)?;
    for part in &parts[1..] {
        let (l, h) = (*part)?;
        for k in 0..3 {
            low[k] = low[k].min(l[k]);
            high[k] = high[k].max(h[k]);
        }
    }
    Some((low, high))
}

#[cfg(test)]
fn solid_bounds(bodies: &[Body], kernel: &Kernel) -> Option<PrintBounds> {
    combined_bounds(&bodies.iter().map(|body| print_part_facts(body, kernel).0).collect::<Vec<_>>())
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
    /// The exact print mesh's individual and combined extents, cached together.
    layout: Option<LayoutBounds>,
}

struct LayoutBounds {
    engine: cad_plop::Engine,
    tolerance: crate::engine_setting::Tolerance,
    parts: Vec<Option<PrintBounds>>,
    volumes_mm3: Vec<Option<f64>>,
    combined: Option<PrintBounds>,
}

#[derive(Debug)]
struct PartLayout {
    id: BodyId,
    size: Option<[f64; 3]>,
    over: Vec<&'static str>,
    /// Gap above the lowest mesh point of this layout, when all bounds are known.
    raised: Option<f64>,
    volume_mm3: Option<f64>,
}

/// CSV names can contain punctuation and user-supplied spreadsheet expressions.
fn csv_part_name(name: &str) -> String {
    let formula = name.trim_start().starts_with(['=', '+', '-', '@'])
        || name.starts_with(['\t', '\r', '\n']);
    let prefix = if formula { "'" } else { "" };
    format!("\"{prefix}{}\"", name.replace('"', "\"\""))
}

fn size_fit_status(size_known: bool, axes: &[&str]) -> String {
    if !size_known {
        "unknown".into()
    } else if axes.is_empty() {
        "fits by size".into()
    } else {
        format!("too big in {}", axes.join(" and "))
    }
}

/// Imported facets and STEP text are immutable shared data. A matching
/// pointer plus the placement/recipe is sufficient; a different source is a
/// cache miss even if its bounds happen to match. Don't scan the whole mesh
/// on every frame just to decide if the already turned part can be reused.
fn same_print_recipe(a: &Body, b: &Body) -> bool {
    match (a, b) {
        (Body::ImportedMesh { block: ab, facets: af, placement: ap },
         Body::ImportedMesh { block: bb, facets: bf, placement: bp }) =>
            ab == bb && ap == bp && Arc::ptr_eq(af, bf),
        (Body::Imported { block: ab, step: af, placement: ap, features: ar },
         Body::Imported { block: bb, step: bf, placement: bp, features: br }) =>
            ab == bb && ap == bp && ar == br && Arc::ptr_eq(af, bf),
        _ => a == b,
    }
}

fn same_print_parts(parts: &[(BodyId, Body)], doc: &Document, selected: &[BodyId]) -> bool {
    let mut current = print_parts(doc, selected);
    parts.iter().all(|(id, body)| {
        current.next().is_some_and(|(now_id, now)| *id == now_id && same_print_recipe(body, now))
    }) && current.next().is_none()
}

/// A plate-angle search message belongs only to the exact print setup
/// which was checked. Geometry/selection/bed/angle/engine edits expire it.
struct ZFitNotice {
    parts: Vec<(BodyId, Body)>,
    tilt: Tilt,
    bed: Bed,
    engine: cad_plop::Engine,
    tolerance: crate::engine_setting::Tolerance,
    message: String,
    error: bool,
}

impl ZFitNotice {
    fn matches(&self, panel: &Panel, doc: &Document, kernel: &Kernel, selected: &[BodyId]) -> bool {
        self.tilt == panel.active_tilt() && self.bed == panel.bed
            && self.engine == kernel.engine() && self.tolerance == kernel.tolerance()
            && same_print_parts(&self.parts, doc, selected)
    }
}

impl PrintPrep {
    fn matches(&self, doc: &Document, selected: &[BodyId], tilt: Tilt) -> bool {
        self.tilt == tilt && same_print_parts(&self.parts, doc, selected)
    }

    fn layout_bounds(&mut self, kernel: &Kernel) -> &LayoutBounds {
        if self.layout.as_ref().is_none_or(|layout| {
            layout.engine != kernel.engine() || layout.tolerance != kernel.tolerance()
        }) {
            let (parts, volumes_mm3): (Vec<_>, Vec<_>) = self.set.bodies().iter().map(|body| print_part_facts(body, kernel)).unzip();
            let combined = combined_bounds(&parts);
            self.layout = Some(LayoutBounds { engine: kernel.engine(), tolerance: kernel.tolerance(), parts, volumes_mm3, combined });
        }
        self.layout.as_ref().unwrap()
    }
}

/// The current model and print setup behind a six-way estimate. Body IDs
/// survive geometry edits, and engine/tolerance changes can change meshes.
struct OrientationInput {
    id: BodyId,
    body: Body,
    engine: cad_plop::Engine,
    tolerance: crate::engine_setting::Tolerance,
    supports: crate::print_profile::Supports,
    bed: Bed,
    tilt: Tilt,
    workspace: bool,
}

struct OrientationAnalysis {
    input: OrientationInput,
    result: Result<Vec<crate::orient::Choice>, String>,
}

impl OrientationInput {
    fn matches(&self, id: BodyId, body: &Body, kernel: &Kernel, panel: &Panel) -> bool {
        self.id == id && &self.body == body
            && self.engine == kernel.engine() && self.tolerance == kernel.tolerance()
            && self.supports == panel.profile.supports
            && self.bed == panel.bed && self.tilt == panel.active_tilt()
            && self.workspace == panel.workspace
    }
}

/// Orientation scoring is a print estimate, not a viewport preview. Refuse
/// build failures, open/non-manifold meshes and invalid geometry instead of
/// evaluating the analytic stand-in that the viewport can show on errors.
fn orientation_choices(
    body: &Body, kernel: &Kernel, pivot: [f64; 3], supports: crate::print_profile::Supports,
) -> Result<Vec<crate::orient::Choice>, String> {
    let evaluated = kernel.evaluate(body);
    let actual = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
    if !actual.facts.valid || !actual.facts.volume.is_finite() || actual.facts.volume <= 0. {
        return Err("A valid closed solid or printable closed mesh is required.".into());
    }
    let triangles = actual.mesh.checked_print_triangles().ok_or("A valid closed solid or printable closed mesh is required.")?;
    let mesh = &actual.mesh.mesh;
    if triangles.is_empty() || mesh.vertices.is_empty()
        || !mesh.vertices.iter().flatten().all(|v| v.is_finite())
        || !pivot.iter().all(|v| v.is_finite())
        || triangles.iter().flatten().any(|&i| i >= mesh.vertices.len()) {
        return Err("The evaluated geometry has no usable print mesh.".into());
    }
    let tris: Vec<crate::orient::Tri> = triangles.iter().map(|t| t.map(|i| mesh.vertices[i])).collect();
    let choices = crate::orient::choices(&tris, pivot, supports);
    if choices.iter().any(|choice| ![choice.overhang_mm2, choice.support_mm3, choice.height, choice.contact_mm2, choice.score].iter().all(|v| v.is_finite())) {
        return Err("The orientation estimate is outside the usable numeric range.".into());
    }
    Ok(choices)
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
    z_fit_notice: Option<ZFitNotice>,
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
    /// A direct export already authorized for a now-replaced scene.
    job_previous_scene: bool,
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
    /// Geometry-only mass/cost estimates for printers sliced elsewhere.
    /// These session preferences never become a direct slicing preset.
    external_density_g_cm3: Option<f64>,
    external_spool_sgd: Option<f64>,
    /// Opt-in comparison of the fully solid material, not sliced print mass.
    show_solid_equivalent: bool,
    /// The ways up worked out for one body, best first.
    orient: Option<OrientationAnalysis>,
    orient_needs_refresh: bool,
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


    /// Invalidate scene-owned print intents and calculations, not the user's
    /// machine/material preferences or a direct export already writing its
    /// original file. Dropping the preview job requests cancellation; keep
    /// its worker handle so a second preview cannot start while it stops.
    pub fn reset_scene(&mut self) {
        self.turn = None;
        self.make_kit = false;
        self.request = None;
        self.tilt = [0.; 3];
        self.step = Step::Prepare;
        self.confirmed = false;
        self.prep = None;
        self.orient = None;
        self.z_fit_notice = None;
        self.orient_needs_refresh = false;
        self.preview_job = None;
        self.preview_input = None;
        self.preview_message = None;
        let mut preview = crate::print_preview::Preview::default();
        preview.layer_lines = self.preview.layer_lines;
        preview.supports = self.preview.supports;
        preview.hidden = std::mem::take(&mut self.preview.hidden);
        self.preview = preview;
        self.last = None;
        self.message = None;
        self.job_previous_scene = self.job.is_some();
    }

    /// The tilt in use: only inside the 3D Print workspace.
    fn active_tilt(&self) -> Tilt {
        if self.workspace { self.tilt } else { [0.; 3] }
    }

    /// The parts as they'll print (shown or selected ones, tilted in the
    /// workspace), as their own document so nothing touches the real one.
    pub fn print_set(&self, doc: &Document, selected: &[BodyId]) -> Result<Document, String> {
        self.print_set_at(doc, selected, self.active_tilt())
    }

    fn print_set_at(&self, doc: &Document, selected: &[BodyId], tilt: Tilt) -> Result<Document, String> {
        let mut set = Document::from_bodies(tilted(&bodies(doc, selected)?, tilt)?);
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

    /// Search a bounded set of Z angles only on explicit request. Sample
    /// exact current mesh points (not bounding-box corners or CAD stand-ins),
    /// then verify a prospective fit by rebuilding the actual print set.
    /// Fit here is by size only; there is no packing or support check.
    fn find_z_fit(&self, doc: &Document, selected: &[BodyId], kernel: &Kernel) -> Result<Option<f64>, String> {
        const MAX_POINTS: usize = 500_000;
        const MAX_VERIFY: usize = 3;
        let tilt = self.active_tilt();
        if !self.workspace || !tilt.iter().all(|v| v.is_finite()) || !self.bed.envelope().iter().all(|v| v.is_finite() && *v > 0.) {
            return Err("Choose a valid print bed and orientation first.".into());
        }
        let (low, high) = span(print_bodies(doc, selected)).ok_or("Show or select a solid body first.")?;
        let pivot: [f64; 3] = std::array::from_fn(|i| 0.5 * (low[i] + high[i]));
        if !pivot.iter().all(|v| v.is_finite()) { return Err("Could not calculate the print group pivot.".into()); }
        let set = self.print_set(doc, selected)?;
        let mut points = Vec::new();
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for body in set.bodies() {
            let evaluated = kernel.evaluate(body);
            let actual = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
            let mesh = &actual.mesh.mesh;
            if !actual.facts.valid || !actual.facts.volume.is_finite() || actual.facts.volume <= 0.
                || mesh.vertices.is_empty()
                || !actual.mesh.checked_print_triangles().is_some_and(|t| !t.is_empty() && t.iter().flatten().all(|&i| i < mesh.vertices.len())) {
                return Err("Every selected body must be a valid closed solid or printable closed mesh.".into());
            }
            if points.len().saturating_add(mesh.vertices.len()) > MAX_POINTS {
                return Err("Too many mesh points for the angle search (limit 500,000). Adjust Z manually.".into());
            }
            for p in &mesh.vertices {
                if !p.iter().all(|v| v.is_finite()) { return Err("The print mesh has unusable coordinates.".into()); }
                for i in 0..3 { low[i] = low[i].min(p[i]); high[i] = high[i].max(p[i]); }
                let xy = [p[0] - pivot[0], p[1] - pivot[1]];
                if !xy.iter().all(|v| v.is_finite()) { return Err("The print mesh is outside the usable coordinate range.".into()); }
                points.push(xy);
            }
        }
        if points.is_empty() { return Err("Show or select a solid body first.".into()); }
        let (_, _, over) = fit_bounds(Some((low, high)), self.bed);
        if over.is_empty() { return Ok(None); }
        if over.contains(&"height") {
            return Err("Too tall at this X/Y tilt. Turning on the plate cannot reduce height.".into());
        }
        // Footprints are symmetric after a half-turn. Sort the absolute
        // 5° grid (including 0°) by change from the present angle and test
        // each unique footprint once, at most 36 candidates.
        let mut candidates: Vec<i32> = (-36..=36).collect();
        candidates.sort_by(|a, b| ((*a as f64 * 5. - tilt[2]).abs()).total_cmp(&((*b as f64 * 5. - tilt[2]).abs())));
        let mut seen = [false; 36];
        let mut verified = 0;
        for step in candidates {
            let key = step.rem_euclid(36) as usize;
            if seen[key] { continue; }
            seen[key] = true;
            let angle = step as f64 * 5.;
            let (sin, cos) = (angle - tilt[2]).to_radians().sin_cos();
            let (mut lo, mut hi) = ([f64::INFINITY, f64::INFINITY, low[2]], [f64::NEG_INFINITY, f64::NEG_INFINITY, high[2]]);
            for &[x, y] in &points {
                let p = [cos * x - sin * y, sin * x + cos * y];
                for i in 0..2 { lo[i] = lo[i].min(p[i]); hi[i] = hi[i].max(p[i]); }
            }
            if !fit_bounds(Some((lo, hi)), self.bed).2.is_empty() { continue; }
            if verified == MAX_VERIFY {
                return Err("Could not verify the first three candidate angles. Adjust Z manually.".into());
            }
            verified += 1;
            // Re-evaluation catches any discrepancy from mesh sampling or
            // a transformed recipe that the engine cannot actually build.
            let Ok(candidate) = self.print_set_at(doc, selected, [tilt[0], tilt[1], angle]) else { continue; };
            let (bounds, volumes): (Vec<_>, Vec<_>) = candidate.bodies().iter().map(|body| print_part_facts(body, kernel)).unzip();
            if volumes.iter().any(Option::is_none) { continue; }
            if let Some(bounds) = combined_bounds(&bounds) {
                if fit_bounds(Some(bounds), self.bed).2.is_empty() { return Ok(Some(angle)); }
            }
        }
        if verified > 0 {
            Err("Could not verify a sampled Z fit with the rebuilt geometry. Adjust Z manually.".into())
        } else {
            Err("No sampled 5° Z angle fits by size. Try a different X/Y tilt or rearrange parts in the slicer.".into())
        }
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
    pub fn displayed(&mut self, shown: Vec<(BodyId, Body)>, doc: &Document, selected: &[BodyId]) -> Vec<(BodyId, Body)> {
        let tilt = self.active_tilt();
        if tilt.iter().all(|t| t.abs() < 1e-9) || shown.is_empty() {
            return shown;
        }
        // Use the same selected visible parts and pivot as print_set, not
        // whichever parts happen to remain in the rendered scene.
        let Some(motion) = tilt_motion(print_bodies(doc, selected), tilt) else {
            return shown;
        };
        let ids: std::collections::HashSet<_> = print_parts(doc, selected).map(|(id, _)| id).collect();
        self.refresh_prep(doc, selected);
        let cached: std::collections::HashMap<_, _> = self.prep.as_ref().into_iter()
            .flat_map(|prep| prep.parts.iter().zip(prep.set.bodies()))
            .map(|((id, source), turned)| (*id, (source, turned))).collect();
        let turned: Result<Vec<_>, _> = shown.iter().map(|(id, body)| {
            if ids.contains(id) {
                // A live inspector/modeling candidate may differ from the
                // committed source despite the same ID. Keep turning it
                // exactly as before, using the common committed pivot.
                if let Some(&(source, turned)) = cached.get(id) {
                    if same_print_recipe(source, body) { return Ok((*id, turned.clone())); }
                }
                body.moved(&motion).map(|b| (*id, b))
            } else {
                Ok((*id, body.clone()))
            }
        }).collect();
        turned.unwrap_or(shown)
    }

    fn direct_slicing_available(&self) -> bool {
        !self.workspace || matches!(self.bed, Bed::Ender3)
    }

    fn geometry_density_kg_m3(&self) -> f64 {
        let profile = self.profile.material().density_kg_m3;
        if self.direct_slicing_available() { return profile; }
        self.external_density_g_cm3
            .filter(|v| (0.1..=5.).contains(v))
            .map(|v| v * 1000.)
            .unwrap_or(profile)
    }

    fn geometry_spool_sgd(&self) -> f64 {
        let price = if self.direct_slicing_available() { Some(self.cost.price_per_kg) } else { self.external_spool_sgd };
        price.filter(|v| (0.01..=500.).contains(v)).unwrap_or(25.)
    }

    /// Density and price only affect geometry-based material estimates. They
    /// are independent of the verified Ender-3 material/quality settings,
    /// Fit Check allowance, and the user's actual filament in their slicer.
    fn external_estimate_ui(&mut self, ui: &mut egui::Ui) {
        if self.direct_slicing_available() { return; }
        ui.strong("Estimate density & cost");
        ui.weak("For geometry estimates only, not sliced print mass or printer settings. Use the density on your filament’s datasheet.");
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(self.external_density_g_cm3.is_none(), "Follow PLA/PETG selection").clicked() {
                self.external_density_g_cm3 = None;
            }
            for (label, density) in [("PLA 1.24", 1.24), ("PETG 1.27", 1.27), ("PP 0.90", 0.90)] {
                if ui.selectable_label(self.external_density_g_cm3 == Some(density), label)
                    .on_hover_text("Approximate density in g/cm³ only. Not a print profile.")
                    .clicked() {
                    self.external_density_g_cm3 = Some(density);
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Density");
            let mut density = self.geometry_density_kg_m3() / 1000.;
            if ui.add(egui::DragValue::new(&mut density).speed(0.01).fixed_decimals(3)
                .clamp_range(0.1..=5.).suffix(" g/cm³")).changed() && (0.1..=5.).contains(&density) {
                self.external_density_g_cm3 = Some(density);
            }
            ui.label("Spool price");
            let mut price = self.geometry_spool_sgd();
            if ui.add(egui::DragValue::new(&mut price).speed(0.25).fixed_decimals(2)
                .clamp_range(0.01..=500.).prefix("S$").suffix(" / kg")).changed() && (0.01..=500.).contains(&price) {
                self.external_spool_sgd = Some(price);
            }
        });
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

    /// Hand off named geometry, not G-code or a printer profile, and keep
    /// the temporary file alive for asynchronous opening by the slicer.
    fn external_handoff(
        &mut self,
        doc: &Document,
        selected: &[BodyId],
        kernel: &OcctKernel,
        temp: &Path,
        launch: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let set = self.print_set(doc, selected)?;
        for (id, body) in set.ids().zip(set.bodies()) {
            kernel.evaluate(body).as_ref().as_ref()
                .map_err(|error| format!("{}: {error}", set.body_info(id).name))?;
        }
        let file = cad_io::write_3mf(&set, kernel)?;
        let scratch = Scratch::new(temp).map_err(show)?;
        let path = scratch.path().join("Plonk model.3mf");
        fs::write(&path, file.bytes).map_err(show)?;
        launch(&path)?;
        self.previews.push(scratch);
        Ok(())
    }

    fn open_in_external_slicer(
        &mut self, slicer: ExternalSlicer, doc: &Document, selected: &[BodyId], kernel: &Kernel,
    ) -> Result<String, String> {
        let app = slicer.app()?;
        self.external_handoff(doc, selected, kernel, &std::env::temp_dir(), |file| {
            let output = external_open_command(&app, file).output().map_err(show)?;
            if output.status.success() {
                Ok(())
            } else {
                Err(format!("Could not open {}: {}", slicer.label(), String::from_utf8_lossy(&output.stderr).trim()))
            }
        })?;
        Ok(format!("Opened named 3MF geometry in {}. Choose your printer and preset there.", slicer.label()))
    }

    /// Slice in the background just to look at the toolpaths.
    fn start_preview(&mut self, doc: &Document, selected: &[BodyId]) -> Result<(), String> {
        if !self.direct_slicing_available() {
            return Err(if self.bed == Bed::KobraS1 {
                "The Kobra S1 uses external slicing. Preview its toolpaths in Anycubic Slicer Next or OrcaSlicer."
            } else {
                "The toolpath preview slices with the tested Ender-3 settings, so it's off for a custom bed."
            }.into());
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
            layout: None,
        });
        self.prep.is_some()
    }

    /// The extent of the parts as they'll print, kept with them.
    fn print_bounds(&mut self, doc: &Document, selected: &[BodyId], kernel: &OcctKernel) -> Option<([f64; 3], [f64; 3])> {
        if !self.refresh_prep(doc, selected) {
            return None;
        }
        self.prep.as_mut()?.layout_bounds(kernel).combined
    }

    fn part_layout(&mut self, doc: &Document, selected: &[BodyId], kernel: &Kernel) -> Vec<PartLayout> {
        if !self.refresh_prep(doc, selected) {
            return Vec::new();
        }
        let prep = self.prep.as_mut().unwrap();
        prep.layout_bounds(kernel);
        let layout = prep.layout.as_ref().unwrap();
        let base = layout.combined.map(|bounds| bounds.0[2]);
        prep.parts.iter().zip(&layout.parts).zip(&layout.volumes_mm3).map(|(((id, _), bounds), volume)| {
            let (size, _, over) = fit_bounds(*bounds, self.bed);
            PartLayout {
                id: *id,
                size: bounds.map(|_| size),
                over,
                raised: base.zip(*bounds).map(|(z, (low, _))| (low[2] - z).max(0.)),
                volume_mm3: *volume,
            }
        }).collect()
    }

    /// The fully solid equivalent of a checked model volume, for comparing
    /// designs without slicing. It is not the actual extrusion mass.
    fn solid_equivalent(&self, volume_mm3: f64) -> Option<(f64, f64)> {
        let grams = volume_mm3 * self.geometry_density_kg_m3() * 1e-6;
        let cost = grams * self.geometry_spool_sgd() / 1000.;
        (grams.is_finite() && grams > 0. && cost.is_finite() && cost >= 0.).then_some((grams, cost))
    }

    fn solid_equivalent_ui(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &Kernel, selected: &[BodyId]) {
        let count = body_count(doc, selected);
        if count == 0 { return; }
        ui.checkbox(&mut self.show_solid_equivalent, "Show 100% solid-equivalent material")
            .on_hover_text("Compare model volumes, weight and cost before slicing.");
        if !self.show_solid_equivalent { return; }
        self.refresh_prep(doc, selected);
        let (known, total) = self.prep.as_mut().map(|prep| {
            prep.layout_bounds(kernel).volumes_mm3.iter().flatten()
                .fold((0, 0.), |(count, total), volume| (count + 1, total + volume))
        }).unwrap_or((0, 0.));
        if let Some((grams, cost)) = self.solid_equivalent(total) {
            let text = format!("{:.2} cm³ · {grams:.2} g · S${cost:.2}", total / 1000.);
            if known == count {
                ui.label(format!("100% solid equivalent: {text}"));
            } else {
                ui.colored_label(egui::Color32::LIGHT_RED,
                    format!("Partial solid equivalent ({known}/{count} bodies known): {text}"));
            }
        } else {
            ui.colored_label(egui::Color32::LIGHT_RED, "Solid equivalent unavailable: no usable closed volume.");
        }
        ui.weak(format!("At {:.3} g/cm³ and S${:.2}/kg. Sum of separate bodies; overlaps counted separately. Not sliced mass: infill, walls, supports and waste are not accounted for.",
            self.geometry_density_kg_m3() / 1000., self.geometry_spool_sgd()));
    }

    /// Snapshot of actual selected visible print geometry, not a model BOM.
    /// All numeric dimensions are in mm, with unknown measurements left blank.
    fn part_list_csv(&mut self, doc: &Document, selected: &[BodyId], kernel: &Kernel) -> String {
        let rows = self.part_layout(doc, selected, kernel);
        let combined = self.print_bounds(doc, selected, kernel);
        let (_, _, over) = fit_bounds(combined, self.bed);
        let group_status = size_fit_status(combined.is_some(), &over);
        let [w, d, h] = self.bed.envelope();
        let [tx, ty, tz] = self.active_tilt();
        let mut csv = String::from("body_id,part,width_mm,depth_mm,height_mm,raised_z_mm,individual_size_fit,layout_size_fit,bed_width_mm,bed_depth_mm,bed_height_mm,tilt_x_deg,tilt_y_deg,tilt_z_deg,solid_volume_mm3,solid_equivalent_mass_g,solid_equivalent_cost_sgd,estimate_density_g_cm3,estimate_spool_sgd_per_kg\r\n");
        for row in rows {
            let name = csv_part_name(&doc.body_info(row.id).name);
            let sizes = row.size.map(|[x,y,z]| format!("{x:.6},{y:.6},{z:.6}")).unwrap_or_else(|| ",,".into());
            let raised = row.raised.map(|z| format!("{z:.6}")).unwrap_or_default();
            let fit = size_fit_status(row.size.is_some(), &row.over);
            let volume = row.volume_mm3.map(|v| format!("{v:.6}")).unwrap_or_default();
            let (mass, cost) = row.volume_mm3.and_then(|v| self.solid_equivalent(v))
                .map(|(g, cost)| (format!("{g:.6}"), format!("{cost:.6}"))).unwrap_or_default();
            let density = self.geometry_density_kg_m3() / 1000.;
            let price = self.geometry_spool_sgd();
            csv.push_str(&format!("{},{name},{sizes},{raised},{fit},{group_status},{w:.6},{d:.6},{h:.6},{tx:.6},{ty:.6},{tz:.6},{volume},{mass},{cost},{density:.6},{price:.6}\r\n", row.id.number()));
        }
        csv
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
                    let previous = std::mem::take(&mut self.job_previous_scene);
                    let location = if previous { path.as_os_str() } else {
                        path.file_name().unwrap_or_else(|| path.as_os_str())
                    };
                    self.message = Some(format!(
                        "{} {} · {} layers · about {} min\nPart {:.2} g (S${:.2}) · Support {:.2} g (S${:.2})",
                        if previous { "Previous scene: saved" } else { "Saved" },
                        location.to_string_lossy(),
                        stats.layers,
                        stats.seconds.div_ceil(60), stats.part_g, stats.part_g * per_gram, stats.support_g, stats.support_g * per_gram
                    ) + &format!("\n{}", total.summary()));
                    self.last = Some((path, stats.total_g));
                    self.job = None;
                }
                Ok(Err(error)) => {
                    let previous = std::mem::take(&mut self.job_previous_scene);
                    self.message = Some(format!("{}Slicing failed: {error}", if previous { "Previous scene: " } else { "" }));
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    let previous = std::mem::take(&mut self.job_previous_scene);
                    self.message = Some(format!("{}The slicing worker stopped before finishing.", if previous { "Previous scene: " } else { "" }));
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
                    } else if self.bed == Bed::KobraS1 {
                        "Kobra S1 · export to your slicer"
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
                            Step::Preview => self.preview_ui(ui, doc, kernel, selected, count, &mut preview_now),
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
                    self.preview_ui(ui, doc, kernel, selected, count, &mut preview_now);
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
                self.invalidate_orientation();
                self.confirmed = false;
                self.profile.save();
            }
            if self.direct_slicing_available() {
                ui.weak(self.profile.summary());
                if let Some(note) = crate::print_profile::ambient_bed_note(30.0) {
                    ui.weak(note);
                }
            } else {
                self.external_estimate_ui(ui);
            }
            if self.workspace {
                self.solid_equivalent_ui(ui, doc, kernel, selected);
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
        } else if self.bed == Bed::KobraS1 {
            "Kobra S1"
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
            if ui.selectable_label(self.bed == Bed::KobraS1, "Kobra S1")
                .on_hover_text("250 × 250 × 250 mm nominal build volume. Check fit here; slice in Anycubic Slicer Next or OrcaSlicer.").clicked() {
                self.bed = Bed::KobraS1;
                self.bed_name.clear();
                self.bed_message = None;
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
        if self.bed == Bed::KobraS1 {
            ui.weak("Nominal build volume only. Check skirt, supports and restricted areas in your slicer.");
        }
        ui.add_space(4.);
        ui.strong("Orientation for printing");
        let before = self.tilt;
        ui.horizontal(|ui| {
            if ui.selectable_label(self.tilt[..2] == [0., 0.], "Flat").clicked() {
                [self.tilt[0], self.tilt[1]] = [0., 0.];
            }
            if ui.selectable_label(self.tilt[..2] == [90., 0.], "On its side").on_hover_text("Turned 90° about X").clicked() {
                [self.tilt[0], self.tilt[1]] = [90., 0.];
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
        ui.horizontal_wrapped(|ui| {
            ui.label("Z (on plate)");
            ui.add(egui::DragValue::new(&mut self.tilt[2]).speed(1.).clamp_range(-180. ..=180.).suffix("°").custom_parser(crate::params::parse));
            for (angle, label) in [(0., "Z 0°"), (45., "Z 45°"), (90., "Z 90°")] {
                if ui.selectable_label(self.tilt[2] == angle, label).clicked() {
                    self.tilt[2] = angle;
                }
            }
        });
        if self.tilt != before {
            // The old toolpath was sliced the other way up.
            self.preview.toolpath = None;
            self.invalidate_orientation();
            self.confirmed = false;
        }
        if self.z_fit_notice.as_ref().is_some_and(|notice| !notice.matches(self, doc, kernel, selected)) {
            self.z_fit_notice = None;
        }
        if ui.add_enabled(body_count(doc, selected) > 0, egui::Button::new("Find a Z fit"))
            .on_hover_text("Sample on-plate angles every 5° and verify actual geometry. Keeps X/Y and relative part placement.")
            .clicked()
        {
            let (message, error) = match self.find_z_fit(doc, selected, kernel) {
                Ok(Some(angle)) => {
                    self.tilt[2] = angle;
                    self.preview.toolpath = None;
                    self.preview_message = None;
                    self.invalidate_orientation();
                    self.confirmed = false;
                    (format!("Z {angle:.0}° fits by size. Check supports and actual sliced placement separately."), false)
                }
                Ok(None) => ("Current Z angle already fits by size.".into(), false),
                Err(error) => (error, true),
            };
            self.z_fit_notice = Some(ZFitNotice {
                parts: print_parts(doc, selected).map(|(id, body)| (id, body.clone())).collect(),
                tilt: self.active_tilt(), bed: self.bed, engine: kernel.engine(), tolerance: kernel.tolerance(),
                message, error,
            });
        }
        if let Some(notice) = &self.z_fit_notice {
            if notice.error { ui.colored_label(egui::Color32::LIGHT_RED, &notice.message); }
            else { ui.weak(&notice.message); }
        }
        ui.weak("X and Y tip the part, then Z turns it on the plate. For printing only: your model isn't changed.");
        let mut group_too_large = false;
        if let Some(bounds) = self.print_bounds(doc, selected, kernel) {
            let (size, margin, over) = fit_bounds(Some(bounds), self.bed);
            group_too_large = !over.is_empty();
            let room = self.bed.envelope();
            let text = format!(
                "Print size {:.1} × {:.1} × {:.1} mm (room {:.0} × {:.0} × {:.0}; smallest edge margin {:.1} mm)",
                size[0], size[1], size[2], room[0], room[1], room[2], margin.unwrap_or_default()
            );
            if over.is_empty() {
                ui.label(egui::RichText::new(format!("{text} · fits by size ✓")).weak());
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
        if body_count(doc, selected) > 1 {
            let layout = self.part_layout(doc, selected, kernel);
            let fits = layout.iter().filter(|p| p.size.is_some() && p.over.is_empty()).count();
            let unknown = layout.iter().filter(|p| p.size.is_none()).count();
            let raised = layout.iter().filter(|p| p.raised.is_some_and(|z| z > 0.05)).count();
            if group_too_large && fits == layout.len() {
                ui.weak("Every part fits individually by size at this tilt. Rearrange in the slicer or export separately.");
            }
            if raised > 0 {
                ui.colored_label(egui::Color32::from_rgb(240, 190, 100), format!("{raised} part(s) start above the layout's lowest point. Check placement in the slicer."));
            }
            ui.collapsing(format!("Parts · {fits}/{} fit by size", layout.len()), |ui| {
                ui.weak("Current tilt, mesh bounds only. Supports, collisions and bed adhesion are not checked.");
                if unknown > 0 {
                    ui.colored_label(egui::Color32::LIGHT_RED, format!("{unknown} part(s) could not be measured."));
                }
                egui::ScrollArea::vertical().id_source("print-part-layout").max_height(150.).show(ui, |ui| {
                    for part in &layout {
                        let name = doc.body_info(part.id).name;
                        match part.size {
                            Some(size) => {
                                let mut text = format!("{name}: {:.1} × {:.1} × {:.1} mm", size[0], size[1], size[2]);
                                if let Some(z) = part.raised.filter(|z| *z > 0.05) {
                                    text.push_str(&format!(" · raised {z:.1} mm"));
                                }
                                if part.over.is_empty() {
                                    ui.label(text);
                                } else {
                                    ui.colored_label(egui::Color32::LIGHT_RED, format!("{text} · too big in {}", part.over.join(" and ")));
                                }
                            }
                            None => { ui.colored_label(egui::Color32::LIGHT_RED, format!("{name}: size unknown")); }
                        }
                    }
                });
            });
        }
        if body_count(doc, selected) > 0 {
            if ui.small_button("Copy print part list (CSV)")
                .on_hover_text("Selected visible parts at the current tilt: mesh sizes, raised Z, size fit, bed dimensions, and 100% solid-equivalent volume/mass/cost. Not sliced mass or a printability check.")
                .clicked()
            {
                let csv = self.part_list_csv(doc, selected, kernel);
                ui.output_mut(|output| output.copied_text = csv);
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
            let turned = if tilt == [0.; 3] { String::new() } else { format!(", turned X {}° Y {}° Z {}°", tilt[0], tilt[1], tilt[2]) };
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
            if self.tilt != [0.; 3] {
                ui.weak(format!("These export the parts turned X {}° Y {}° Z {}°, as on the bed.", self.tilt[0], self.tilt[1], self.tilt[2]));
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
                for slicer in ExternalSlicer::ALL {
                    if ui.add_enabled(count > 0, egui::Button::new(format!("Open in {}", slicer.label())))
                        .on_hover_text("Open named 3MF geometry. Choose the printer and filament settings in the slicer.")
                        .clicked()
                    {
                        self.message = Some(match self.open_in_external_slicer(slicer, doc, selected, kernel) {
                            Ok(message) => message,
                            Err(error) => format!("Slicer handoff failed: {error}"),
                        });
                    }
                }
            });
        }
    }

    fn invalidate_orientation(&mut self) {
        if self.orient.take().is_some() {
            self.orient_needs_refresh = true;
        }
    }

    /// "Best way up": score the six ways the part can sit on the bed.
    fn orient_ui(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &OcctKernel, selected: &[BodyId]) {
        ui.strong("Best way up");
        let shown: Vec<BodyId> = doc
            .ids()
            .filter(|&id| doc.is_body_shown(id) && (selected.is_empty() || selected.contains(&id)))
            .collect();
        let [id] = shown[..] else {
            self.invalidate_orientation();
            ui.weak("Select one part to find its best way up.");
            return;
        };
        let Some(index) = doc.index_of(id) else { return };
        let body = &doc.bodies()[index];
        if self.orient.as_ref().is_some_and(|analysis| !analysis.input.matches(id, body, kernel, self)) {
            self.invalidate_orientation();
        }
        if ui
            .button("Find the best way up")
            .on_hover_text("Tries all six sides on the bed: supports, print height and how much touches the bed")
            .clicked() && self.orient.is_none()
        {
            let result = crate::orient::pivot(doc, id).ok_or_else(|| "The selected part is missing.".to_owned())
                .and_then(|pivot| orientation_choices(body, kernel, pivot, self.profile.supports));
            let input = OrientationInput {
                id, body: body.clone(), engine: kernel.engine(), tolerance: kernel.tolerance(),
                supports: self.profile.supports, bed: self.bed, tilt: self.active_tilt(), workspace: self.workspace,
            };
            self.orient = Some(OrientationAnalysis { input, result });
            self.orient_needs_refresh = false;
        }
        let Some(analysis) = &self.orient else {
            if self.orient_needs_refresh {
                ui.weak("Part or print setup changed. Find the best way up again.");
            }
            return;
        };
        let choices = match &analysis.result {
            Ok(choices) => choices,
            Err(error) => {
                ui.colored_label(egui::Color32::LIGHT_RED, format!("Could not estimate orientation: {error}"));
                return;
            }
        };
        ui.weak("Geometry estimate only. Check bed size and sliced layers separately.");
        if self.workspace {
            ui.weak("Six sides of the original CAD orientation, keeping your Z turn on the plate.");
        }
        let choice_name = |c: &crate::orient::Choice| {
            if self.workspace && c.degrees == 0. { "Original CAD orientation" } else { c.name }
        };
        let density = self.geometry_density_kg_m3();
        if self.profile.supports == crate::print_profile::Supports::Off {
            ui.weak("Supports are off. Ranked by estimated steep overhang area, then height and bed contact.");
            if let Some(best) = choices.first() {
                ui.label(format!("Best geometry estimate: {}. Check bridge and overhang layers in your slicer.", choice_name(best)));
            }
        } else if let Some(best) = choices.first() {
            ui.label(format!(
                "Least estimated support ({}): {}",
                self.profile.supports.label(),
                choice_name(best)
            ));
        }
        let mut chosen = None;
        for (rank, c) in choices.iter().take(3).enumerate() {
            ui.horizontal_wrapped(|ui| {
                let title = if rank == 0 { format!("★ {}", choice_name(c)) } else { choice_name(c).to_owned() };
                ui.strong(title);
                let support = crate::orient::support_grams(c.support_mm3, density);
                let mut notes = c.notes.join(" · ");
                if support > 0.05 {
                    notes.push_str(&format!(" · ≈{} of support", crate::units::grams(support)));
                }
                ui.label(egui::RichText::new(notes).weak());
                let action = if c.degrees != 0. {
                    Some("Turn it this way")
                } else if self.workspace && self.tilt[..2] != [0., 0.] {
                    Some("Reset X/Y to original")
                } else {
                    None
                };
                if action.is_some_and(|label| ui.small_button(label).clicked()) {
                    chosen = Some(c.clone());
                }
            });
        }
        if let (Some(c), true) = (&chosen, self.workspace) {
            // In 3D Print: tilt for printing; the model stays as it is.
            [self.tilt[0], self.tilt[1]] = match c.axis {
                0 => [c.degrees, 0.],
                1 => [0., c.degrees],
                _ => [0., 0.],
            };
            self.preview.toolpath = None;
            self.orient = None;
            self.orient_needs_refresh = false;
            self.confirmed = false;
            return;
        }
        if let (Some(c), Some(pivot)) = (chosen, crate::orient::pivot(doc, id)) {
            let motion = cad_model::Motion::rotation(c.axis, c.degrees, pivot);
            self.turn = Some((id, motion, format!("Turned to print {}", c.name.to_lowercase())));
            self.orient = None;
            self.orient_needs_refresh = false;
        }
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &Kernel, selected: &[BodyId], count: usize, preview_now: &mut bool) {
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
            self.external_estimate_ui(ui);
        }
        if self.preview.supports || self.preview.layer_lines {
            if self.preview.toolpath.is_some() {
                ui.weak("Hide toolpaths to see geometry estimates.");
            } else {
                if self.refresh_prep(doc, selected) {
                    let prep = self.prep.as_ref().unwrap();
                    let ids: Vec<_> = prep.set.ids().collect();
                    self.preview.refresh_estimate(&prep.set, kernel, &ids, self.profile.quality().layer_mm);
                }
                match self.preview.estimate() {
                    Some(Ok(estimate)) => {
                        if self.preview.supports {
                            let g = crate::orient::support_grams(estimate.support_mm3, self.geometry_density_kg_m3());
                            if g < 0.05 {
                                ui.weak("Little estimated support volume. Check the sliced layers; this is not a printability guarantee.");
                            } else {
                                ui.weak(format!(
                                    "Supports would add about {g:.1} g (≈ S${:.2}). Slice for the actual amount.",
                                    g / 1000. * self.geometry_spool_sgd()
                                ));
                            }
                        }
                        if self.preview.layer_lines && estimate.overhang_mm2 > 0.5 {
                            ui.colored_label(egui::Color32::from_rgb(250, 120, 110),
                                format!("{:.0} mm² of overhang past 45° (in red). Try turning the part or adding supports.", estimate.overhang_mm2));
                        }
                    }
                    unavailable => {
                        let reason = unavailable.and_then(Result::err).unwrap_or("Show or select a solid body first.");
                        ui.colored_label(egui::Color32::LIGHT_RED, format!("Geometry estimate unavailable: {reason}"));
                    }
                }
            }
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
            let [x, y, z] = baseline.input.tilt;
            ui.strong("Pinned slice");
            ui.weak(format!("{} · {} · Supports {} · Tilt X {} / Y {} / Z {}",
                profile.material().name, profile.quality().name, profile.supports.label(), crate::units::deg(x), crate::units::deg(y), crate::units::deg(z)));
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
        self.job_previous_scene = false;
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
        panel.tilt = [90., 0., 0.];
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
    fn scene_replacement_resets_print_preview_and_keeps_authorized_export() {
        let doc = block_doc();
        let kernel = Kernel::default();
        let id = doc.id_at(0).unwrap();
        let mut panel = Panel {
            open: true, workspace: true, step: Step::Preview,
            bed: Bed::KobraS1, tilt: [10., 20., 30.], cost: crate::print_cost::CostSettings { price_per_kg: 21., ..Default::default() },
            ..Panel::default()
        };
        panel.profile.material = 1;
        let profile = panel.profile;
        panel.preview.layer_lines = true;
        panel.preview.supports = true;
        panel.preview.hidden = vec![crate::print_preview::Kind::Support];
        panel.last = Some((PathBuf::from("/Scratch/older-export.gcode"), 1.));
        panel.preview.toolpath = Some(Default::default());
        panel.preview.bodies = vec![id];
        panel.preview.playing = true;
        panel.preview_input = Some(panel.preview_input(&doc, &[]));
        panel.confirmed = true;
        assert!(panel.refresh_prep(&doc, &[]));
        let (_preview_sender, stop) = running_preview(&mut panel, &doc, &[]);
        let (release_worker, worker_wait) = mpsc::channel::<()>();
        panel.preview_worker = Some(std::thread::spawn(move || {
            let _ = worker_wait.recv_timeout(Duration::from_secs(10));
        }));
        // An export already authorised for the previous model's file must
        // finish independently. No external slicer is run by this test.
        let (export_sender, export_receiver) = mpsc::channel();
        panel.job = Some(export_receiver);
        let mut start_slice = true;

        crate::reset_print_scene_if_replaced(false, &mut panel, &mut start_slice);
        assert!(!stop.load(Ordering::Relaxed) && panel.preview.toolpath.is_some() && panel.busy());
        assert!(start_slice);
        crate::reset_print_scene_if_replaced(true, &mut panel, &mut start_slice);
        assert!(stop.load(Ordering::Relaxed), "old preview worker was not cancelled");
        assert!(panel.preview_job.is_none() && panel.preview_input.is_none());
        assert!(panel.preview_worker.is_some(), "stopping worker guard must remain in place");
        assert!(panel.preview.toolpath.is_none() && panel.preview.bodies.is_empty() && !panel.preview.playing);
        assert!(panel.prep.is_none() && panel.orient.is_none() && !panel.confirmed);
        assert!(!start_slice);
        assert_eq!(panel.tilt, [0.; 3]);
        assert_eq!(panel.step, Step::Prepare);
        assert_eq!(panel.bed, Bed::KobraS1);
        assert_eq!(panel.profile, profile);
        assert_eq!(panel.cost.price_per_kg, 21.);
        assert!(panel.open && panel.workspace && panel.preview.layer_lines && panel.preview.supports);
        assert_eq!(panel.preview.hidden, vec![crate::print_preview::Kind::Support]);
        assert!(panel.last.is_none());
        assert!(panel.busy(), "already authorized export must still finish");
        assert!(panel.job_previous_scene);
        release_worker.send(()).unwrap();
        panel.preview_worker.take().unwrap().join().unwrap();
        let old_path = PathBuf::from("/Scratch/original-scene.gcode");
        export_sender.send(Ok((old_path.clone(), SliceStats {
            layers: 1, seconds: 30, part_g: 1., support_g: 0., total_g: 1.,
        }))).unwrap();
        draw_once(&mut panel, &doc, &kernel);
        assert!(!panel.busy() && !panel.job_previous_scene);
        assert_eq!(panel.last, Some((old_path.clone(), 1.)));
        let message = panel.message.as_ref().unwrap();
        assert!(message.contains("Previous scene") && message.contains(&*old_path.to_string_lossy()), "{message}");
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
        panel.tilt = [90., 0., 0.];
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
    fn part_layout_distinguishes_individual_fit_group_size_and_unknown_geometry() {
        let kernel = Kernel::default();
        let mut doc = Document::from_bodies(vec![
            Body::new([0.; 3], [150., 80., 10.]).unwrap(),
            Body::new([180., 0., 15.], [140., 70., 10.]).unwrap(),
            Body::new([0., 200., 0.], [260., 10., 20.]).unwrap(),
        ]);
        let ids: Vec<_> = doc.ids().collect();
        let mut panel = Panel { workspace: true, bed: Bed::Custom { width: 250., depth: 250., height: 250. }, ..Panel::default() };
        let selected = &ids[..2];
        let rows = panel.part_layout(&doc, selected, &kernel);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].size, Some([150., 80., 10.]));
        assert_eq!(rows[1].size, Some([140., 70., 10.]));
        assert!(rows.iter().all(|row| row.over.is_empty()));
        assert_eq!((rows[0].raised, rows[1].raised), (Some(0.), Some(15.)));
        assert_eq!(fit_bounds(panel.print_bounds(&doc, selected, &kernel), panel.bed).2, vec!["width"]);
        let cached = panel.prep.as_ref().unwrap().layout.as_ref().unwrap().parts.as_ptr();
        assert_eq!(panel.part_layout(&doc, selected, &kernel).len(), 2);
        assert_eq!(cached, panel.prep.as_ref().unwrap().layout.as_ref().unwrap().parts.as_ptr());
        // An oversized unselected part doesn't affect the selected layout.
        let over = panel.part_layout(&doc, &ids[2..], &kernel);
        assert_eq!(over[0].id, ids[2]);
        assert_eq!(over[0].over, ["width"]);
        panel.tilt = [0., 90., 0.];
        let tilted = panel.part_layout(&doc, &ids[2..], &kernel);
        assert_eq!(tilted[0].over, ["height"]);
        assert!((tilted[0].size.unwrap()[2] - 260.).abs() < 1e-6);
        doc.resize(ids[2], [240., 10., 20.]).unwrap();
        assert!(panel.part_layout(&doc, &ids[2..], &kernel)[0].over.is_empty());
        let mut info = doc.body_info(ids[2]);
        info.visible = false;
        doc.set_body_info(ids[2], info);
        assert!(panel.part_layout(&doc, &ids[2..], &kernel).is_empty());
        assert!(panel.prep.is_none());

        let z = [0., 0., 1.];
        let bad = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap().with_feature(cad_model::Feature::Extrude {
            profile: cad_model::Profile { normal: z, curves: vec![cad_model::Curve::Circle { centre: [50., 50., 8.], normal: z, radius: 2. }] },
            distance: 5.,
        }).unwrap();
        assert!(cad_plop::Plop::mesh(&kernel, &bad).is_err());
        doc.add(bad);
        panel.tilt = [0.; 3];
        let rows = panel.part_layout(&doc, &[], &kernel);
        assert_eq!(rows.len(), 3); // two good, one invalid; hidden third excluded.
        assert_eq!(rows[2].size, None);
        assert!(rows.iter().all(|row| row.raised.is_none()));
        assert!(panel.print_bounds(&doc, &[], &kernel).is_none());
        let plop = Kernel::with_engine(cad_plop::Engine::Plop);
        let _ = panel.part_layout(&doc, &[], &plop);
        assert_eq!(panel.prep.as_ref().unwrap().layout.as_ref().unwrap().engine, cad_plop::Engine::Plop);
    }

    #[test]
    fn existing_gridhaus_export_surface_supports_print_estimates_without_masking_raw_seams() {
        let mut failures = Vec::new();
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut template = crate::gridhaus::template();
            for stack_ports in [false, true] {
                if stack_ports {
                    let mut params = crate::params::Params::read(&template);
                    params.set_ui("stack_ports", 1.);
                    params.commit(&mut template, &kernel, "Stack ports").unwrap();
                }
                let body = &template.bodies()[0];
                let shape = kernel.evaluate(body);
                let actual = shape.as_ref().as_ref().unwrap();
                assert!(actual.facts.valid && !actual.mesh.manifold);
                let corners = actual.solid().unwrap().corners(kernel.tolerance()).unwrap();
                let raw = crate::engine_setting::weld_with(&corners, engine).unwrap();
                assert_eq!(raw.triangles, actual.mesh.mesh.triangles);
                let mut exact_repeat = 0;
                let mut zero_area = 0;
                let mut repeated = 0;
                let mut used = vec![false; raw.vertices.len()];
                for (tri, &source) in raw.triangles.iter().zip(&raw.source) {
                    if tri[0] != tri[1] && tri[1] != tri[2] && tri[2] != tri[0] {
                        for &index in tri { used[index] = true; }
                        continue;
                    }
                    repeated += 1;
                    let points = &corners[source * 9..source * 9 + 9];
                    let a = glam::DVec3::from_array([points[0], points[1], points[2]]);
                    let b = glam::DVec3::from_array([points[3], points[4], points[5]]);
                    let c = glam::DVec3::from_array([points[6], points[7], points[8]]);
                    if a == b || b == c || c == a { exact_repeat += 1; }
                    if (b - a).cross(c - a) == glam::DVec3::ZERO { zero_area += 1; }
                    eprintln!("{engine:?} stack={stack_ports} collapsed source {source}: {points:?}, area={:.16e}", (b-a).cross(c-a).length()/2.);
                }
                let isolated = used.iter().filter(|&&used| !used).count();
                let doc = Document::from_bodies(vec![body.clone()]);
                let (stl, check) = cad_io::prepare_stl(&doc, &kernel).unwrap();
                let mf = cad_io::write_3mf(&doc, &kernel).unwrap();
                assert_eq!(check.triangles, raw.triangles.len() - repeated);
                assert_eq!(mf.triangles, check.triangles);
                assert_eq!((repeated, exact_repeat, zero_area, isolated), (4,4,4,0));
                let retained: Vec<_> = raw.triangles.iter().copied().filter(|&[a,b,c]| a != b && b != c && c != a).collect();
                let checked = actual.mesh.checked_print_triangles().unwrap();
                assert_eq!(checked, retained.as_slice());
                let again = kernel.evaluate(body);
                assert!(std::rc::Rc::ptr_eq(&shape, &again));
                assert_eq!(again.as_ref().as_ref().unwrap().mesh.checked_print_triangles().unwrap().as_ptr(), checked.as_ptr());
                let moved = kernel.translated(body, [7., -3., 5.]).unwrap();
                let placed = kernel.evaluate(&moved);
                let placed = placed.as_ref().as_ref().unwrap();
                assert_eq!(placed.mesh.checked_print_triangles().unwrap().as_ptr(), checked.as_ptr());
                let cold = Kernel::with_engine(engine);
                let rebuilt = cold.evaluate(&moved);
                let rebuilt = rebuilt.as_ref().as_ref().unwrap();
                assert_eq!(rebuilt.mesh.checked_print_triangles().unwrap().len(), checked.len());
                assert!((rebuilt.facts.volume - placed.facts.volume).abs() < 1e-6);
                let moved_doc = Document::from_bodies(vec![moved]);
                assert_eq!(cad_io::prepare_stl(&moved_doc, &kernel).unwrap().1.triangles, cad_io::prepare_stl(&moved_doc, &cold).unwrap().1.triangles);
                let (size, volume) = print_part_facts(body, &kernel);
                assert!(size.is_some());
                eprintln!("{engine:?} stack={stack_ports}: raw repeated={repeated}, exact source repeat={exact_repeat}, exact zero area={zero_area}, isolated vertices={isolated}, checked export tris={}, print volume={volume:?}", check.triangles);
                let mut panel = Panel { workspace: true, bed: Bed::KobraS1, ..Default::default() };
                let fit = panel.find_z_fit(&doc, &[], &kernel);
                let orientations = orientation_choices(body, &kernel, [60., 100., 40.], panel.profile.supports);
                panel.preview.supports = true;
                panel.preview.layer_lines = true;
                let ids = doc.ids().collect::<Vec<_>>();
                panel.preview.refresh_estimate(&doc, &kernel, &ids, 0.2);
                let preview = panel.preview.estimate().unwrap();
                if volume != Some(actual.facts.volume) || fit != Ok(None) || orientations.is_err() || preview.is_err() {
                    failures.push(format!("{engine:?} stack={stack_ports}: volume={volume:?}, fit={fit:?}, orient_ok={}, preview_ok={}", orientations.is_ok(), preview.is_ok()));
                } else {
                    assert!(preview.unwrap().overhang_mm2.is_finite());
                    let view = crate::camera::View::new(doc.bodies(), &crate::camera::Camera::default(), 1.5);
                    assert!(!panel.preview.lines(&doc, &kernel, &ids, 0.2, view).is_empty());
                }
                // The analysis must not change an actual exported model.
                assert_eq!(cad_io::prepare_stl(&doc, &kernel).unwrap().0, stl);
                assert_eq!(cad_io::write_3mf(&doc, &kernel).unwrap().bytes, mf.bytes);
            }
        }
        assert!(failures.is_empty(), "export-compatible geometry unavailable to print analysis: {failures:?}");
    }

    #[test]
    fn imported_shell_validity_matches_export_and_print_estimates() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let cube = |origin, size| {
                let doc = Document::from_bodies(vec![Body::new(origin, [size; 3]).unwrap()]);
                let (bytes, _) = cad_io::prepare_stl(&doc, &kernel).unwrap();
                cad_io::read_stl(&bytes).unwrap()
            };
            let outer = cube([0.; 3], 20.);
            let inner = cube([30., 0., 0.], 10.);
            let inward = outer.iter().copied().chain(inner.iter().copied().map(|mut tri| { tri.swap(1, 2); tri })).collect::<Vec<_>>();
            let inspection = cad_io::check_stl(&inward);
            assert!((inspection.volume - 7000.).abs() < 1e-6 && inspection.closed && inspection.oriented);
            assert!(inspection.shell_issue.unwrap().contains("inward-facing shell"));
            let body = Body::imported_mesh(inward).unwrap();
            let doc = Document::from_bodies(vec![body.clone()]);
            assert!(cad_io::prepare_stl(&doc, &kernel).unwrap_err().contains("inward-facing shell"));
            assert!(cad_io::write_3mf(&doc, &kernel).unwrap_err().contains("inward-facing shell"));
            let (bounds, volume) = print_part_facts(&body, &kernel);
            assert_eq!(bounds, Some(([0.; 3], [40., 20., 20.])));
            assert_eq!(volume, None, "{engine:?}: exporter refuses this inward shell, but the print estimate returns a solid volume");
            let evaluated = kernel.evaluate(&body);
            assert!(!evaluated.as_ref().as_ref().unwrap().facts.valid);
            assert!(crate::inspector::solid_summary(&body, &kernel).iter().any(|s| s.contains("Repair this mesh")));
            let mut panel = Panel { workspace: true, bed: Bed::KobraS1, ..Default::default() };
            assert!(panel.find_z_fit(&doc, &[], &kernel).unwrap_err().contains("valid closed"));
            assert!(orientation_choices(&body, &kernel, [0.; 3], panel.profile.supports).is_err());
            assert!(panel.sliceable_set(&doc, &[]).is_err());
            panel.preview.layer_lines = true;
            panel.preview.supports = true;
            let ids: Vec<_> = doc.ids().collect();
            panel.preview.refresh_estimate(&doc, &kernel, &ids, 0.2);
            assert!(panel.preview.estimate().unwrap().is_err());
            let repaired = Body::imported_mesh(outer.iter().copied().chain(inner.iter().copied())).unwrap();
            let cavity = Body::imported_mesh(outer.iter().copied().chain(cube([5.; 3], 10.).into_iter().map(|mut tri| { tri.swap(1, 2); tri }))).unwrap();
            for (valid, expected) in [(repaired, 9000.), (cavity, 7000.)] {
                let valid_doc = Document::from_bodies(vec![valid.clone()]);
                assert!(kernel.evaluate(&valid).as_ref().as_ref().unwrap().facts.valid);
                assert!((print_part_facts(&valid, &kernel).1.unwrap() - expected).abs() < 1e-6);
                assert!((cad_io::prepare_stl(&valid_doc, &kernel).unwrap().1.volume - expected).abs() < 1e-6);
                assert!(cad_io::write_3mf(&valid_doc, &kernel).is_ok());
                assert_eq!(panel.find_z_fit(&valid_doc, &[], &kernel).unwrap(), None);
                let valid_ids: Vec<_> = valid_doc.ids().collect();
                panel.preview.refresh_estimate(&valid_doc, &kernel, &valid_ids, 0.2);
                assert!(panel.preview.estimate().unwrap().is_ok());
            }
            let moved = body.moved(&cad_model::Motion::rotation(2, 45., [0.; 3])).unwrap();
            if let (Body::ImportedMesh { facets: original, .. }, Body::ImportedMesh { facets: transformed, .. }) = (&body, &moved) {
                assert!(std::sync::Arc::ptr_eq(original, transformed), "rigid placement must keep cached shell identity");
            } else { panic!("expected imported mesh"); }
            assert_eq!(print_part_facts(&moved, &kernel).1, None);
            let open = Body::imported_mesh([[[0., 0., 0.], [20., 0., 0.], [20., 20., 0.]]]).unwrap();
            assert_eq!(print_part_facts(&open, &kernel), (Some(([0.; 3], [20., 20., 0.])), None));
            assert_eq!(doc.history_depth(), 0);
        }
    }

    #[test]
    fn solid_equivalent_material_uses_checked_volumes_including_cavities_and_reports_partial() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let block = Body::new([0.; 3], [20., 10., 8.]).unwrap();
            let drilled = block.subtract(cad_model::Cylinder::new([10., 5., -1.], 2., 10.).unwrap()).unwrap();
            let cavity = Body::new([30., 0., 0.], [20.; 3]).unwrap().drawn().with_feature(cad_model::Feature::Boolean {
                op: cad_model::BooleanOp::Subtract,
                body: Box::new(Body::new([35., 5., 5.], [10.; 3]).unwrap()),
            }).unwrap();
            let imported_doc = Document::from_bodies(vec![Body::new([60., 0., 0.], [5.; 3]).unwrap()]);
            let (bytes, _) = cad_io::prepare_stl(&imported_doc, &kernel).unwrap();
            let imported = Body::imported_mesh(cad_io::read_stl(&bytes).unwrap()).unwrap();
            let open = Body::imported_mesh([[[0., 0., 0.], [20., 0., 0.], [20., 20., 0.]]]).unwrap();
            let z = [0., 0., 1.];
            let bad = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap().with_feature(cad_model::Feature::Extrude {
                profile: cad_model::Profile { normal: z, curves: vec![cad_model::Curve::Circle { centre: [100., 100., 8.], normal: z, radius: 2. }] },
                distance: 5.,
            }).unwrap();
            let doc = Document::from_bodies(vec![block, drilled, cavity, imported, open, bad]);
            let ids: Vec<_> = doc.ids().collect();
            let before = (doc.bodies().to_vec(), doc.history_depth());
            let mut panel = Panel {
                workspace: true, bed: Bed::KobraS1,
                external_density_g_cm3: Some(0.90), external_spool_sgd: Some(3.75),
                ..Panel::default()
            };
            assert!(!panel.direct_slicing_available());
            let initial_3mf = cad_io::write_3mf(&panel.print_set(&doc, &ids[..4]).unwrap(), &kernel).unwrap().bytes;
            let known = &ids[..4];
            let expected = [1600., 1600. - 32. * std::f64::consts::PI, 7000., 125.];
            let total: f64 = expected.iter().sum();
            let rows = panel.part_layout(&doc, known, &kernel);
            for (row, wanted) in rows.iter().zip(expected) {
                assert!((row.volume_mm3.unwrap() - wanted).abs() < 1e-6, "{engine:?}: {row:?}, expected {wanted}");
            }
            let pointer = panel.prep.as_ref().unwrap().layout.as_ref().unwrap().volumes_mm3.as_ptr();
            assert_eq!(panel.part_layout(&doc, known, &kernel).len(), 4);
            assert_eq!(panel.prep.as_ref().unwrap().layout.as_ref().unwrap().volumes_mm3.as_ptr(), pointer);
            let csv = panel.part_list_csv(&doc, known, &kernel);
            let values: Vec<_> = csv.lines().nth(1).unwrap().split(',').collect();
            assert_eq!(&values[14..], ["1600.000000", "1.440000", "0.005400", "0.900000", "3.750000"]);
            panel.external_density_g_cm3 = Some(1.27);
            assert!(panel.part_list_csv(&doc, known, &kernel).contains(",1600.000000,2.032000,0.007620,1.270000,3.750000"));
            assert_eq!(panel.prep.as_ref().unwrap().layout.as_ref().unwrap().volumes_mm3.as_ptr(), pointer);
            panel.external_density_g_cm3 = Some(0.90);
            assert_eq!(cad_io::write_3mf(&panel.print_set(&doc, known).unwrap(), &kernel).unwrap().bytes, initial_3mf);
            panel.tilt = [27., 43., 15.];
            for (row, wanted) in panel.part_layout(&doc, known, &kernel).iter().zip(expected) {
                assert!((row.volume_mm3.unwrap() - wanted).abs() < 1e-6, "{engine:?}: rigid volume changed: {row:?}");
            }
            // Real headless UI: opt-in, exact total, then clearly partial
            // after selecting invalid/open geometry too. Two overlapping
            // separate CAD parts are counted independently, as labeled.
            let ctx = egui::Context::default();
            let frame = |panel: &mut Panel, selected: &[BodyId], events: Vec<egui::Event>| {
                ctx.run(
                    egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 800.))), events, ..Default::default() },
                    |ctx| egui::CentralPanel::default().show(ctx, |ui| panel.solid_equivalent_ui(ui, &doc, &kernel, selected)).inner,
                )
            };
            let out = frame(&mut panel, known, vec![]);
            assert!(!orientation_text(&out).iter().any(|t| t.starts_with("100% solid equivalent:")));
            fn find(shape: &egui::Shape) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.job.text == "Show 100% solid-equivalent material" => Some(t.pos + t.galley.size() / 2.),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
                    _ => None,
                }
            }
            let pos = out.shapes.iter().find_map(|s| find(&s.shape)).unwrap();
            let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(&mut panel, known, vec![egui::Event::PointerMoved(pos), press(true)]);
            let out = frame(&mut panel, known, vec![press(false)]);
            assert!(panel.show_solid_equivalent);
            let (g, cost) = panel.solid_equivalent(total).unwrap();
            let amount = format!("{:.2} cm³ · {g:.2} g · S${cost:.2}", total / 1000.);
            let text = orientation_text(&out);
            assert!(text.contains(&format!("100% solid equivalent: {amount}")), "{text:?}");
            assert!(text.iter().any(|t| t.contains("overlaps counted separately") && t.contains("Not sliced mass")));
            let out = frame(&mut panel, &[], vec![]);
            let text = orientation_text(&out);
            assert!(text.contains(&format!("Partial solid equivalent (4/6 bodies known): {amount}")), "{text:?}");
            let rows = panel.part_layout(&doc, &[], &kernel);
            assert!(rows[4].size.is_some(), "open mesh still has measured size");
            assert_eq!(rows[4].volume_mm3, None);
            assert_eq!(rows[5].size, None);
            assert_eq!(rows[5].volume_mm3, None);
            let csv = panel.part_list_csv(&doc, &[], &kernel);
            let rows: Vec<_> = csv.lines().collect();
            for line in &rows[5..] {
                let values: Vec<_> = line.split(',').collect();
                assert_eq!(&values[14..], ["", "", "", "0.900000", "3.750000"]);
            }
            let out = frame(&mut panel, &ids[4..], vec![]);
            assert!(orientation_text(&out).iter().any(|t| t.contains("Solid equivalent unavailable")));
            assert_eq!((doc.bodies().to_vec(), doc.history_depth()), before);
        }
    }

    #[test]
    fn pattern_copies_report_meaningful_live_names_in_part_list_csv() {
        let kernel = Kernel::default();
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [20.,10.,8.]).unwrap()]);
        let source = doc.id_at(0).unwrap();
        let mut info = doc.body_info(source);
        info.name = "Magnet socket".into();
        doc.set_body_info(source, info);
        let mut model = crate::modeling::Modeling::default();
        model.pattern(&doc, Some(source), &kernel);
        // Default mirror produces one real independent CAD body on Apply.
        model.commit(&mut doc, &kernel);
        assert_eq!(doc.bodies().len(), 2);
        let copy = doc.id_at(1).unwrap();
        let mut panel = Panel { workspace: true, ..Panel::default() };
        let csv = panel.part_list_csv(&doc, &[copy], &kernel);
        println!("Pattern copy CSV: {csv}");
        assert_eq!(csv.lines().count(), 2);
        assert!(csv.contains("\"Magnet socket copy 1\""));
        assert!(!csv.contains("\"Magnet socket\""));
    }

    #[test]
    fn csv_part_list_reports_live_names_and_current_transformed_print_set() {
        let kernel = Kernel::default();
        let mut doc = Document::from_bodies(vec![
            Body::new([0.; 3], [150., 80., 10.]).unwrap(),
            Body::new([180., 0., 15.], [140., 70., 10.]).unwrap(),
            Body::new([0., 200., 0.], [260., 10., 20.]).unwrap(),
        ]);
        let ids: Vec<_> = doc.ids().collect();
        let mut panel = Panel { workspace: true, bed: Bed::Custom { width: 250., depth: 250., height: 250. }, ..Panel::default() };
        for (id, name) in ids.iter().zip(["Drawer, \"front\"", "=formula()", "Hidden or unselected"]) {
            let mut info = doc.body_info(*id);
            info.name = name.into();
            doc.set_body_info(*id, info);
        }
        let csv = panel.part_list_csv(&doc, &ids[..2], &kernel);
        assert_eq!(csv.lines().count(), 3);
        assert!(csv.contains("\"Drawer, \"\"front\"\"\",150.000000,80.000000,10.000000,0.000000,fits by size,too big in width"));
        assert!(csv.contains("\"'=formula()\",140.000000,70.000000,10.000000,15.000000,fits by size,too big in width"));
        assert!(!csv.contains("Hidden or unselected"));
        let mut info = doc.body_info(ids[0]);
        info.name = "Renamed".into();
        doc.set_body_info(ids[0], info);
        assert!(panel.part_list_csv(&doc, &ids[..2], &kernel).contains("\"Renamed\""));
        panel.tilt = [0., 90., 0.];
        let csv = panel.part_list_csv(&doc, &ids[2..], &kernel);
        assert!(csv.contains("20.000000,10.000000,260.000000,0.000000,too big in height,too big in height,250.000000,250.000000,250.000000,0.000000,90.000000"));
        let mut info = doc.body_info(ids[2]);
        info.visible = false;
        doc.set_body_info(ids[2], info);
        assert_eq!(panel.part_list_csv(&doc, &ids[2..], &kernel).lines().count(), 1);
        let z = [0., 0., 1.];
        let bad = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap().with_feature(cad_model::Feature::Extrude {
            profile: cad_model::Profile { normal: z, curves: vec![cad_model::Curve::Circle { centre: [50., 50., 8.], normal: z, radius: 2. }] },
            distance: 5.,
        }).unwrap();
        let id = doc.next_body_id();
        doc.add(bad);
        let mut info = doc.body_info(id);
        info.name = "Invalid".into();
        doc.set_body_info(id, info);
        panel.tilt = [0.; 3];
        let csv = panel.part_list_csv(&doc, &[], &kernel);
        assert_eq!(csv.lines().count(), 4);
        assert!(csv.contains("\"Invalid\",,,,,unknown,unknown"));
        assert!(csv.contains("150.000000,80.000000,10.000000,,fits by size,unknown"));
        assert_eq!(csv_part_name(" +1"), "\"' +1\"");
        assert_eq!(csv_part_name("Line\nBreak"), "\"Line\nBreak\"");
    }

    #[test]
    fn a_preview_stays_only_while_its_setup_matches() {
        let mut doc = block_doc();
        doc.add(Body::new([0.; 3], [5.; 3]).unwrap());
        let ids: Vec<_> = doc.ids().collect();
        let chosen = &ids[..1];
        let mut panel = Panel { open: true, workspace: true, ..Panel::default() };
        for change in 0..8 {
            panel.workspace = true;
            panel.bed = Bed::Ender3;
            panel.tilt = [0.; 3];
            panel.profile = PrintProfile::default();
            panel.preview_input = Some(panel.preview_input(&doc, chosen));
            panel.preview.toolpath = Some(Default::default());
            panel.check_preview(&doc, chosen);
            assert!(panel.preview.toolpath.is_some(), "unchanged setup must keep the preview");
            let mut selection = chosen;
            match change {
                0 => panel.tilt = [90., 0., 0.],
                1 => panel.bed = Bed::Custom { width: 200., depth: 200., height: 200. },
                2 => panel.profile.material = 1,
                3 => panel.profile.quality = 0,
                4 => selection = &ids[1..],
                5 => doc.resize(ids[0], [20., 20., 20.]).unwrap(),
                6 => panel.tilt = [0., 0., 45.],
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
        panel.tilt = [90., 0., 0.];
        panel.check_preview(&doc, chosen);
        assert!(panel.preview.toolpath.is_none());
        assert_eq!(panel.preview_baseline.as_ref().unwrap().input.tilt, [0.; 3]);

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
    fn external_slicer_handoff_uses_the_selected_tilted_named_geometry() {
        let doc = Document::from_bodies(vec![
            Body::new([0., 0., 0.], [5., 8., 12.]).unwrap(),
            Body::new([30., 40., 5.], [20., 10., 8.]).unwrap(),
        ]);
        let kernel = Kernel::default();
        let ids: Vec<_> = doc.ids().collect();
        let mut panel = Panel { workspace: true, tilt: [90., 0., 0.], ..Panel::default() };
        let folder = Scratch::new(&std::env::temp_dir()).unwrap();
        let expected = cad_io::write_3mf(&panel.print_set(&doc, &ids[1..]).unwrap(), &kernel).unwrap();
        let mut handed = None;
        panel.external_handoff(&doc, &ids[1..], &kernel, folder.path(), |path| {
            assert_eq!(path.extension().unwrap(), "3mf");
            assert_eq!(fs::read(path).unwrap(), expected.bytes);
            handed = Some(path.to_owned());
            Ok(())
        }).unwrap();
        let handed = handed.unwrap();
        assert!(handed.is_file(), "slicer may open its input asynchronously");
        let text = String::from_utf8_lossy(&expected.bytes);
        assert!(text.contains("name=\"Body 2\"") && !text.contains("name=\"Body 1\""));
        let mut failed_path = None;
        let err = panel.external_handoff(&doc, &ids[1..], &kernel, folder.path(), |path| {
            failed_path = Some(path.to_owned());
            Err("launch failed".into())
        }).unwrap_err();
        assert_eq!(err, "launch failed");
        assert!(!failed_path.unwrap().exists());
        drop(panel);
        assert!(!handed.exists());
    }

    #[test]
    fn external_slicer_does_not_prepare_or_launch_invalid_models() {
        let open = Body::imported_mesh([[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]]).unwrap();
        let doc = Document::from_bodies(vec![Body::new([0.; 3], [5.; 3]).unwrap(), open]);
        let kernel = Kernel::default();
        let mut panel = Panel { workspace: true, ..Panel::default() };
        let folder = Scratch::new(&std::env::temp_dir()).unwrap();
        let result = panel.external_handoff(&doc, &[], &kernel, folder.path(), |_| panic!("invalid mesh must not launch slicer"));
        assert!(result.unwrap_err().contains("Body 2"));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn external_slicer_bundles_are_discovered_and_opened_explicitly() {
        let folder = Scratch::new(&std::env::temp_dir()).unwrap();
        let apps = folder.path().to_owned();
        for slicer in ExternalSlicer::ALL {
            assert!(slicer.find_in([apps.clone()]).is_err());
            let bundle = apps.join(slicer.bundle());
            fs::create_dir_all(bundle.join("Contents")).unwrap();
            fs::write(bundle.join("Contents/Info.plist"), b"test").unwrap();
            assert_eq!(slicer.find_in([apps.clone()]).unwrap(), bundle);
            let file = folder.path().join("A file.3mf");
            let cmd = external_open_command(&bundle, &file);
            assert_eq!(cmd.get_program(), "/usr/bin/open");
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), vec![std::ffi::OsStr::new("-a"), bundle.as_os_str(), file.as_os_str()]);
        }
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
        let panel = Panel { workspace: true, tilt: [90., 0., 0.], ..Panel::default() };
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
    fn turn_on_plate_fits_a_long_part_diagonally_and_exports_the_same_geometry() {
        let bed = Bed::Custom { width: 250., depth: 250., height: 250. };
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut doc = Document::from_bodies(vec![
                Body::new([0.; 3], [300., 30., 10.]).unwrap(),
                Body::new([0., 100., 0.], [20.; 3]).unwrap(),
            ]);
            let ids: Vec<_> = doc.ids().collect();
            let mut info = doc.body_info(ids[0]);
            info.name = "Long beam".into();
            doc.set_body_info(ids[0], info);
            let before = (doc.bodies().to_vec(), doc.history_depth());
            let selected = &ids[..1];
            let mut panel = Panel { workspace: true, bed, ..Panel::default() };
            assert_eq!(fit_bounds(panel.print_bounds(&doc, selected, &kernel), bed).2, ["width"]);
            let original = panel.print_bounds(&doc, selected, &kernel).unwrap();
            assert_eq!(original, ([0.; 3], [300., 30., 10.]));
            panel.tilt = [0., 0., 45.];
            let set = panel.print_set(&doc, selected).unwrap();
            let (size, _, over) = fit_bounds(panel.print_bounds(&doc, selected, &kernel), bed);
            let diagonal = 330. / 2_f64.sqrt();
            assert!(over.is_empty());
            assert!((size[0] - diagonal).abs() < 1e-6 && (size[1] - diagonal).abs() < 1e-6);
            assert!((size[2] - 10.).abs() < 1e-6);
            assert_eq!(panel.prep.as_ref().unwrap().tilt, [0., 0., 45.]);
            assert_eq!(panel.prep.as_ref().unwrap().set.bodies(), set.bodies());
            let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
            let displayed = panel.displayed(shown.clone(), &doc, selected);
            assert_eq!(displayed[0].0, ids[0]);
            assert_eq!(&displayed[0].1, &set.bodies()[0]);
            assert_eq!(displayed[1], shown[1]);
            assert_eq!(set.body_info(set.id_at(0).unwrap()).name, "Long beam");
            assert!(!panel.direct_slicing_available(), "custom printer must still hand off only");

            let csv = panel.part_list_csv(&doc, selected, &kernel);
            assert!(csv.lines().next().unwrap().contains("tilt_x_deg,tilt_y_deg,tilt_z_deg,solid_volume_mm3"));
            assert!(csv.lines().nth(1).unwrap().contains("0.000000,0.000000,45.000000,90000.000000"));
            assert!(csv.contains("fits by size,fits by size"));

            // Actual local named STL export retains the orientation and is
            // still a closed part. No file dialog or slicer is launched.
            let folder = Scratch::new(&std::env::temp_dir()).unwrap();
            assert_eq!(panel.export_each_body(&doc, &kernel, selected, folder.path()).unwrap(), 1);
            let bytes = fs::read(folder.path().join("Long beam.stl")).unwrap();
            let stl = cad_io::check_stl(&cad_io::read_stl(&bytes).unwrap());
            assert!(stl.closed && stl.oriented && (stl.volume - 90_000.).abs() < 0.2);
            let stl_size: [f64; 3] = std::array::from_fn(|i| f64::from(stl.high[i]) - f64::from(stl.low[i]));
            assert!(stl_size.iter().zip(size).all(|(a,b)| (*a-b).abs() < 0.001));
            let expected = cad_io::write_3mf(&set, &kernel).unwrap();
            panel.external_handoff(&doc, selected, &kernel, folder.path(), |path| {
                assert_eq!(fs::read(path).unwrap(), expected.bytes);
                let xml = String::from_utf8_lossy(&expected.bytes);
                assert!(xml.contains("name=\"Long beam\"") && !xml.contains("name=\"Body 2\""));
                // The 3MF uses stored XML: independently read the exported
                // vertex coordinates, not just the same writer's byte result.
                let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                let mut vertices = 0;
                for tag in xml.split("<vertex ").skip(1) {
                    let attr = tag.split_once("/>").unwrap().0;
                    for (i, key) in ["x=\"", "y=\"", "z=\""].iter().enumerate() {
                        let value: f64 = attr.split_once(key).unwrap().1.split('"').next().unwrap().parse().unwrap();
                        lo[i] = lo[i].min(value);
                        hi[i] = hi[i].max(value);
                    }
                    vertices += 1;
                }
                assert!(vertices >= 8);
                assert!((0..3).all(|i| (hi[i] - lo[i] - size[i]).abs() < 0.0001));
                Ok(())
            }).unwrap();
            // X, then Y, then Z use the same original common pivot. This is
            // not a separate model operation and has no history entry.
            panel.tilt = [30., -20., 45.];
            let pivot = [150., 15., 5.];
            let motion = cad_model::Motion::rotation(0, 30., pivot)
                .then(&cad_model::Motion::rotation(1, -20., pivot))
                .then(&cad_model::Motion::rotation(2, 45., pivot));
            assert_eq!(panel.print_set(&doc, selected).unwrap().bodies()[0], doc.bodies()[0].moved(&motion).unwrap());
            panel.workspace = false;
            assert_eq!(panel.displayed(shown.clone(), &doc, selected), shown);
            assert_eq!(panel.print_set(&doc, selected).unwrap().bodies(), &doc.bodies()[..1]);
            assert_eq!((doc.bodies().to_vec(), doc.history_depth()), before);
        }
    }

    #[test]
    fn find_z_fit_click_verifies_selected_geometry_and_preserves_xy_and_cad() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut doc = Document::from_bodies(vec![
                Body::new([0.; 3], [300., 30., 10.]).unwrap(),
                Body::new([400., 0., 0.], [300., 50., 260.]).unwrap(),
            ]);
            let ids: Vec<_> = doc.ids().collect();
            let mut info = doc.body_info(ids[0]);
            info.name = "Long beam".into();
            doc.set_body_info(ids[0], info);
            let before = (doc.bodies().to_vec(), doc.history_depth());
            let mut panel = Panel { workspace: true, bed: Bed::KobraS1,
                tilt: [90., 0., 0.], ..Panel::default() };
            assert!(!panel.direct_slicing_available());
            let selected = &ids[..1];
            assert_eq!(fit_bounds(panel.print_bounds(&doc, selected, &kernel), panel.bed).2, ["width"]);
            let ctx = egui::Context::default();
            let frame = |panel: &mut Panel, doc: &Document, events: Vec<egui::Event>| {
                ctx.run(
                    egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 800.))), events, ..Default::default() },
                    |ctx| egui::CentralPanel::default().show(ctx, |ui| panel.setup_ui(ui, doc, &kernel, selected)).inner,
                )
            };
            fn find(shape: &egui::Shape) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.job.text == "Find a Z fit" => Some(t.pos + t.galley.size() / 2.),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
                    _ => None,
                }
            }
            let click = |panel: &mut Panel, doc: &Document| {
                let out = frame(panel, doc, vec![]);
                let pos = out.shapes.iter().find_map(|s| find(&s.shape)).unwrap();
                let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
                frame(panel, doc, vec![egui::Event::PointerMoved(pos), press(true)]);
                frame(panel, doc, vec![press(false)])
            };
            panel.confirmed = true;
            panel.preview.toolpath = Some(Default::default());
            let out = click(&mut panel, &doc);
            assert_eq!(panel.tilt[..2], [90., 0.]);
            assert_eq!(panel.tilt[2].abs(), 40.);
            assert!(!panel.confirmed && panel.preview.toolpath.is_none());
            assert!(orientation_text(&out).iter().any(|t| t.contains("fits by size. Check supports")), "{:?}", orientation_text(&out));
            let (size, _, over) = fit_bounds(panel.print_bounds(&doc, selected, &kernel), panel.bed);
            assert!(over.is_empty() && (size[2] - 30.).abs() < 1e-6, "{size:?}");
            let set = panel.print_set(&doc, selected).unwrap();
            assert_eq!(set.body_info(set.id_at(0).unwrap()).name, "Long beam");
            let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
            let drawn = panel.displayed(shown.clone(), &doc, selected);
            assert_eq!(drawn[0].1, set.bodies()[0]);
            assert_eq!(drawn[1], shown[1]);
            assert!(cad_io::write_3mf(&set, &kernel).is_ok());
            assert_eq!((doc.bodies().to_vec(), doc.history_depth()), before);
            // A confirmed current fit needs no new orientation or toolpath reset.
            panel.confirmed = true;
            panel.preview.toolpath = Some(Default::default());
            let angle = panel.tilt;
            let out = click(&mut panel, &doc);
            assert!(orientation_text(&out).iter().any(|t| t.contains("Current Z angle already fits")));
            assert_eq!(panel.tilt, angle);
            assert!(panel.confirmed && panel.preview.toolpath.is_some());
            // Same-ID resize expires the old fit notice.
            doc.resize(ids[0], [400., 30., 10.]).unwrap();
            let out = frame(&mut panel, &doc, vec![]);
            assert!(panel.z_fit_notice.is_none());
            assert!(!orientation_text(&out).iter().any(|t| t.contains("Current Z angle already fits")));
            let out = click(&mut panel, &doc);
            assert!(orientation_text(&out).iter().any(|t| t.contains("No sampled 5° Z angle fits")), "{:?}", orientation_text(&out));
            assert_eq!(panel.tilt, angle);
            // A replacement with identical IDs, geometry, bed and neutral
            // tilt must not inherit the prior scene's transient fit notice.
            doc.resize(ids[0], [30., 30., 10.]).unwrap();
            panel.tilt = [0.; 3];
            let out = click(&mut panel, &doc);
            assert!(panel.z_fit_notice.is_some());
            assert!(orientation_text(&out).iter().any(|t| t.contains("Current Z angle already fits")));
            panel.reset_scene();
            assert!(panel.z_fit_notice.is_none());
            assert_eq!(panel.bed, Bed::KobraS1);
            assert_eq!(panel.tilt, [0.; 3]);
            let out = frame(&mut panel, &doc, vec![]);
            assert!(!orientation_text(&out).iter().any(|t| t.contains("Current Z angle already fits")));
        }
    }

    #[test]
    fn find_z_fit_handles_rectangular_bed_neutral_and_refuses_invalid_or_tall_mesh() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut panel = Panel { workspace: true, bed: Bed::Custom { width: 200., depth: 180., height: 250. }, ..Panel::default() };
            let doc = Document::from_bodies(vec![Body::new([0.; 3], [230., 30., 10.]).unwrap()]);
            let angle = panel.find_z_fit(&doc, &[], &kernel).unwrap().unwrap();
            assert_eq!(angle.abs(), 40.);
            let actual = panel.print_set_at(&doc, &[], [0., 0., angle]).unwrap();
            assert!(fit(actual.bodies(), &kernel, panel.bed).1.is_empty());
            assert_eq!(panel.tilt, [0.; 3], "search alone does not apply changes");
            // The exact neutral sample matters when the old angle isn't on
            // the 5° grid: only 0° fits this narrow bed.
            panel.bed = Bed::Custom { width: 250., depth: 20., height: 250. };
            panel.tilt = [0., 0., 2.5];
            let narrow = Document::from_bodies(vec![Body::new([0.; 3], [250., 20., 10.]).unwrap()]);
            assert_eq!(panel.find_z_fit(&narrow, &[], &kernel).unwrap(), Some(0.));
            assert_eq!(panel.tilt[2], 2.5);
            panel.bed = Bed::Custom { width: 250., depth: 250., height: 250. };
            panel.tilt = [0.; 3];
            let tall = Document::from_bodies(vec![Body::new([0.; 3], [10., 20., 260.]).unwrap()]);
            assert!(panel.find_z_fit(&tall, &[], &kernel).unwrap_err().contains("Too tall"));
            let open = Document::from_bodies(vec![Body::imported_mesh([[[0., 0., 0.], [20., 0., 0.], [20., 20., 0.]]]).unwrap()]);
            assert!(panel.find_z_fit(&open, &[], &kernel).unwrap_err().contains("valid closed"));
            let z = [0., 0., 1.];
            let bad = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap().with_feature(cad_model::Feature::Extrude {
                profile: cad_model::Profile { normal: z, curves: vec![cad_model::Curve::Circle { centre: [50., 50., 8.], normal: z, radius: 2. }] },
                distance: 5.,
            }).unwrap();
            let bad = Document::from_bodies(vec![bad]);
            assert!(panel.find_z_fit(&bad, &[], &kernel).is_err());
            assert!(panel.find_z_fit(&Document::default(), &[], &kernel).is_err());
            assert_eq!(panel.tilt, [0.; 3]);
        }
    }

    #[test]
    fn z_turn_controls_keep_tip_and_invalidate_prepared_print_confirmation() {
        let kernel = Kernel::default();
        let doc = block_doc();
        let before = (doc.bodies().to_vec(), doc.history_depth());
        let mut panel = Panel { workspace: true, tilt: [90., 0., 0.], ..Panel::default() };
        let ctx = egui::Context::default();
        let frame = |panel: &mut Panel, events| {
            ctx.run(
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 800.))), events, ..Default::default() },
                |ctx| { egui::CentralPanel::default().show(ctx, |ui| panel.setup_ui(ui, &doc, &kernel, &[])); },
            )
        };
        let click = |panel: &mut Panel, label: &str| {
            fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                    _ => None,
                }
            }
            let output = frame(panel, vec![]);
            let pos = output.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap();
            let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(panel, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(panel, vec![press(false)]);
        };
        frame(&mut panel, vec![]);
        panel.confirmed = true;
        panel.preview.toolpath = Some(Default::default());
        click(&mut panel, "Z 45°");
        assert_eq!(panel.tilt, [90., 0., 45.]);
        assert!(!panel.confirmed && panel.preview.toolpath.is_none());
        assert_eq!(panel.prep.as_ref().unwrap().tilt, panel.tilt);
        click(&mut panel, "Z 90°");
        assert_eq!(panel.tilt, [90., 0., 90.]);
        click(&mut panel, "Flat");
        assert_eq!(panel.tilt, [0., 0., 90.]);
        click(&mut panel, "Z 0°");
        assert_eq!(panel.tilt, [0.; 3]);
        assert_eq!((doc.bodies().to_vec(), doc.history_depth()), before);
    }

    fn orientation_frame(ctx: &egui::Context, panel: &mut Panel, doc: &Document, kernel: &Kernel,
        events: Vec<egui::Event>) -> egui::FullOutput {
        ctx.run(
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 800.))), events, ..Default::default() },
            |ctx| { egui::CentralPanel::default().show(ctx, |ui| panel.orient_ui(ui, doc, kernel, &[])); },
        )
    }

    fn orientation_text(output: &egui::FullOutput) -> Vec<String> {
        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.job.text.clone()),
                egui::Shape::Vec(shapes) => { for s in shapes { collect(s, out); } }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for s in &output.shapes { collect(&s.shape, &mut out); }
        out
    }

    fn orientation_click(ctx: &egui::Context, panel: &mut Panel, doc: &Document, kernel: &Kernel, label: &str) -> egui::FullOutput {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        let output = orientation_frame(ctx, panel, doc, kernel, vec![]);
        let pos = output.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap();
        let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
        orientation_frame(ctx, panel, doc, kernel, vec![egui::Event::PointerMoved(pos), press(true)]);
        orientation_frame(ctx, panel, doc, kernel, vec![press(false)])
    }

    fn find_orientation(ctx: &egui::Context, panel: &mut Panel, doc: &Document, kernel: &Kernel) -> egui::FullOutput {
        orientation_click(ctx, panel, doc, kernel, "Find the best way up")
    }

    #[test]
    fn orientation_recommendation_does_not_survive_a_same_id_shape_change() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let ctx = egui::Context::default();
            let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [80., 20., 5.]).unwrap()]);
            let id = doc.id_at(0).unwrap();
            let mut panel = Panel { workspace: true, bed: Bed::Custom { width: 250., depth: 250., height: 250. }, tilt: [0., 0., 45.], ..Panel::default() };
            panel.profile.supports = crate::print_profile::Supports::Off;
            let output = find_orientation(&ctx, &mut panel, &doc, &kernel);
            assert!(orientation_text(&output).iter().any(|t| t.contains("Best geometry estimate: Original CAD orientation")));
            let choices = panel.orient.as_ref().unwrap().result.as_ref().unwrap().as_ptr();
            let cache = kernel.cached_shapes();
            find_orientation(&ctx, &mut panel, &doc, &kernel);
            assert_eq!(panel.orient.as_ref().unwrap().result.as_ref().unwrap().as_ptr(), choices);
            assert_eq!(kernel.cached_shapes(), cache);
            doc.resize(id, [5., 20., 80.]).unwrap();
            let before = (doc.bodies().to_vec(), doc.history_depth(), panel.tilt, panel.bed);
            let output = orientation_frame(&ctx, &mut panel, &doc, &kernel, vec![]);
            assert_eq!(kernel.cached_shapes(), cache, "invalidating stale choices must not rebuild during editing");
            assert!(panel.orient.is_none());
            assert!(orientation_text(&output).iter().any(|t| t.contains("Find the best way up again")));
            let stale = orientation_text(&output).iter().any(|t| t.contains("Best geometry estimate: Original CAD orientation"));
            if stale { println!("{engine:?}: old flat-shape orientation remains after same-ID change to 80 mm tall"); }
            assert!(!stale, "stale orientation must not be shown for changed geometry");
            let output = find_orientation(&ctx, &mut panel, &doc, &kernel);
            let text = orientation_text(&output);
            assert!(text.iter().any(|t| t.contains("Best geometry estimate: On its left side") || t.contains("Best geometry estimate: On its right side")), "{text:?}");
            assert!((doc.bodies().to_vec(), doc.history_depth(), panel.tilt, panel.bed) == before);
            panel.confirmed = true;
            orientation_click(&ctx, &mut panel, &doc, &kernel, "Turn it this way");
            assert_eq!(panel.tilt[2], 45., "a way-up tip preserves the on-plate turn");
            assert!(panel.tilt[1].abs() == 90. && panel.tilt[0] == 0.);
            assert!(!panel.confirmed && panel.turn.is_none(), "print orientation does not request a CAD edit");
            assert_eq!((doc.bodies().to_vec(), doc.history_depth(), panel.bed), (before.0, before.1, before.3));
        }
    }

    #[test]
    fn original_cad_orientation_can_be_applied_after_manual_tipping() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let ctx = egui::Context::default();
            let doc = Document::from_bodies(vec![Body::new([0.; 3], [80., 20., 5.]).unwrap()]);
            let mut panel = Panel { workspace: true, tilt: [90., 0., 45.], ..Panel::default() };
            panel.profile.supports = crate::print_profile::Supports::Off;
            let before = (doc.bodies().to_vec(), doc.history_depth(), panel.bed);
            let (low, high) = panel.print_bounds(&doc, &[], &kernel).unwrap();
            assert!((high[2] - low[2] - 20.).abs() < 1e-6);
            let out = find_orientation(&ctx, &mut panel, &doc, &kernel);
            let best = &panel.orient.as_ref().unwrap().result.as_ref().unwrap()[0];
            assert_eq!(best.degrees, 0.);
            assert!((best.height - 5.).abs() < 1e-6);
            let text = orientation_text(&out);
            println!("{engine:?}: manual X90 height 20 mm, recommended original 5 mm: {text:?}");
            assert!(text.iter().any(|t| t.contains("Reset X/Y to original")), "{text:?}");
            assert!(text.iter().any(|t| t.contains("Original CAD orientation")), "{text:?}");
            panel.confirmed = true;
            orientation_click(&ctx, &mut panel, &doc, &kernel, "Reset X/Y to original");
            assert_eq!(panel.tilt, [0., 0., 45.]);
            assert!(!panel.confirmed && panel.turn.is_none());
            let (low, high) = panel.print_bounds(&doc, &[], &kernel).unwrap();
            assert!((high[2] - low[2] - 5.).abs() < 1e-6);
            assert_eq!((doc.bodies().to_vec(), doc.history_depth(), panel.bed), before);
            let out = find_orientation(&ctx, &mut panel, &doc, &kernel);
            assert!(!orientation_text(&out).iter().any(|t| t.contains("Reset X/Y to original")));
        }
    }

    #[test]
    fn orientation_cache_respects_setup_and_requires_a_valid_closed_mesh() {
        let kernel = Kernel::default();
        let plop = Kernel::with_engine(cad_plop::Engine::Plop);
        let tolerance = Kernel::with_tolerance(crate::engine_setting::Tolerance { linear: 0.02, angular: 0.2 });
        let ctx = egui::Context::default();
        let doc = block_doc();
        let mut panel = Panel { workspace: true, ..Panel::default() };
        for change in 0..5 {
            panel.profile.supports = crate::print_profile::Supports::Off;
            panel.bed = Bed::Ender3;
            panel.tilt = [0.; 3];
            panel.workspace = true;
            find_orientation(&ctx, &mut panel, &doc, &kernel);
            let changed_kernel = match change {
                0 => { panel.profile.supports = crate::print_profile::Supports::Smart; &kernel }
                1 => { panel.bed = Bed::Custom { width: 250., depth: 250., height: 250. }; &kernel }
                2 => { panel.tilt[2] = 45.; &kernel }
                3 => &plop,
                _ => &tolerance,
            };
            let output = orientation_frame(&ctx, &mut panel, &doc, changed_kernel, vec![]);
            assert!(panel.orient.is_none(), "stale setup {change} retained");
            assert!(orientation_text(&output).iter().any(|t| t.contains("Find the best way up again")));
            find_orientation(&ctx, &mut panel, &doc, changed_kernel);
            assert!(panel.orient.as_ref().unwrap().result.is_ok());
        }

        // A printable imported STL is genuine processable geometry; an open
        // triangulated surface is not. No fallback should stand in for it.
        let (bytes, _) = cad_io::prepare_stl(&doc, &kernel).unwrap();
        let closed = Body::imported_mesh(cad_io::read_stl(&bytes).unwrap()).unwrap();
        let open = Body::imported_mesh([[[0., 0., 0.], [20., 0., 0.], [20., 20., 0.]]]).unwrap();
        for current in [&kernel, &plop] {
            let doc = Document::from_bodies(vec![closed.clone()]);
            let output = find_orientation(&ctx, &mut panel, &doc, current);
            assert!(panel.orient.as_ref().unwrap().result.is_ok());
            assert!(orientation_text(&output).iter().any(|t| t.contains("Best geometry estimate")));
            let doc = Document::from_bodies(vec![open.clone()]);
            let output = find_orientation(&ctx, &mut panel, &doc, current);
            assert!(panel.orient.as_ref().unwrap().result.is_err());
            assert!(orientation_text(&output).iter().any(|t| t.contains("valid closed solid")));
            let text = orientation_text(&output);
            assert!(!text.iter().any(|t| t.contains("Turn it this way")));
        }
    }

    #[test]
    fn orientation_refuses_unbuildable_geometry_instead_of_scoring_analytic_placeholder() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let ctx = egui::Context::default();
            let z = [0., 0., 1.];
            let bad = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap().with_feature(cad_model::Feature::Extrude {
                profile: cad_model::Profile { normal: z, curves: vec![cad_model::Curve::Circle { centre: [50., 50., 8.], normal: z, radius: 2. }] },
                distance: 5.,
            }).unwrap();
            assert!(cad_plop::Plop::mesh(&kernel, &bad).is_err());
            let doc = Document::from_bodies(vec![bad]);
            let mut panel = Panel { workspace: true, ..Panel::default() };
            panel.profile.supports = crate::print_profile::Supports::Off;
            let output = find_orientation(&ctx, &mut panel, &doc, &kernel);
            let text = orientation_text(&output);
            if text.iter().any(|t| t.contains("Best geometry estimate")) {
                println!("{engine:?}: invalid solid still displays analytic placeholder recommendation {text:?}");
            }
            assert!(!text.iter().any(|t| t.contains("Best geometry estimate") || t.contains("Turn it this way")));
            assert!(text.iter().any(|t| t.contains("Could not estimate orientation")), "{text:?}");
        }
    }

    #[test]
    fn external_estimate_controls_change_support_mass_and_cost_without_slicing() {
        let kernel = Kernel::default();
        let doc = Document::from_bodies(vec![
            Body::new([0.; 3], [100., 100., 2.]).unwrap(),
            Body::new([110., 0., 30.], [100., 100., 2.]).unwrap(),
        ]);
        let mut panel = Panel {
            workspace: true,
            bed: Bed::Custom { width: 250., depth: 250., height: 250. },
            cost: crate::print_cost::CostSettings { price_per_kg: 12., ..Default::default() },
            ..Panel::default()
        };
        panel.profile.material = 1;
        panel.preview.supports = true;
        let direct = (panel.profile.settings(), panel.profile.to_text(), panel.profile.summary(), panel.profile.allowance());
        let before_3mf = cad_io::write_3mf(&panel.print_set(&doc, &[]).unwrap(), &kernel).unwrap().bytes;
        let ctx = egui::Context::default();
        let frame = |panel: &mut Panel, events: Vec<egui::Event>| {
            ctx.run(
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 800.))), events, ..Default::default() },
                |ctx| egui::CentralPanel::default().show(ctx, |ui| {
                    let mut slice = false;
                    panel.preview_ui(ui, &doc, &kernel, &[], 2, &mut slice);
                    assert!(!slice);
                }).inner,
            )
        };
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        let click = |panel: &mut Panel, label: &str| {
            let out = frame(panel, vec![]);
            let pos = out.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap_or_else(|| panic!("missing {label:?}: {:?}", orientation_text(&out)));
            let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            frame(panel, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(panel, vec![press(false)]);
        };
        let edit = |panel: &mut Panel, label: &str, new: &str| {
            click(panel, label);
            frame(panel, vec![
                egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND },
                egui::Event::Text(new.into()),
            ]);
            frame(panel, vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        };
        let out = frame(&mut panel, vec![]);
        let vol = panel.preview.estimate().unwrap().unwrap().support_mm3;
        assert!(vol > 10_000.);
        let expected = |density, price| {
            let g = crate::orient::support_grams(vol, density);
            format!("Supports would add about {g:.1} g (≈ S${:.2}). Slice for the actual amount.", g / 1000. * price)
        };
        assert!(orientation_text(&out).contains(&expected(1270., 25.)));
        click(&mut panel, "PP 0.90");
        assert_eq!(panel.external_density_g_cm3, Some(0.90));
        let out = frame(&mut panel, vec![]);
        assert!(orientation_text(&out).contains(&expected(900., 25.)));
        edit(&mut panel, "S$25.00 / kg", "3.75");
        assert_eq!(panel.external_spool_sgd, Some(3.75));
        let out = frame(&mut panel, vec![]);
        assert!(orientation_text(&out).contains(&expected(900., 3.75)));
        edit(&mut panel, "0.900 g/cm³", "1.05");
        assert_eq!(panel.external_density_g_cm3, Some(1.05));
        assert!(orientation_text(&frame(&mut panel, vec![])).contains(&expected(1050., 3.75)));
        click(&mut panel, "Follow PLA/PETG selection");
        assert_eq!(panel.external_density_g_cm3, None);
        assert!(orientation_text(&frame(&mut panel, vec![])).contains(&expected(1270., 3.75)));
        click(&mut panel, "PP 0.90");
        assert_eq!(panel.preview.estimate().unwrap().unwrap().support_mm3, vol);
        assert_eq!(cad_io::write_3mf(&panel.print_set(&doc, &[]).unwrap(), &kernel).unwrap().bytes, before_3mf);
        assert_eq!((panel.profile.settings(), panel.profile.to_text(), panel.profile.summary(), panel.profile.allowance()), direct);
        panel.bed = Bed::Ender3;
        let text = orientation_text(&frame(&mut panel, vec![]));
        assert!(!text.iter().any(|t| t.contains("PP 0.90")));
        assert!(text.contains(&expected(1270., 12.)));
        assert_eq!(panel.external_density_g_cm3, Some(0.9));
        assert_eq!(panel.external_spool_sgd, Some(3.75));
        panel.bed = Bed::Custom { width: 250., depth: 250., height: 250. };
        assert!(orientation_text(&frame(&mut panel, vec![])).contains(&expected(900., 3.75)));

        // The named Kobra S1 bed is also external slicing only. Its PP and
        // price estimates must not expose a direct G-code preset or modify
        // the verified Ender-3 profile / Fit Check allowances / model data.
        panel.bed = Bed::KobraS1;
        assert!(!panel.direct_slicing_available());
        let text = orientation_text(&frame(&mut panel, vec![]));
        assert!(text.iter().any(|label| label.contains("PP 0.90")));
        assert!(text.contains(&expected(900., 3.75)));
        assert_eq!(panel.external_density_g_cm3, Some(0.9));
        assert_eq!(panel.external_spool_sgd, Some(3.75));
        assert_eq!((panel.profile.settings(), panel.profile.to_text(), panel.profile.summary(), panel.profile.allowance()), direct);
        assert_eq!(cad_io::write_3mf(&panel.print_set(&doc, &[]).unwrap(), &kernel).unwrap().bytes, before_3mf);
        panel.step = Step::Export;
        panel.open = true;
        let export_ctx = egui::Context::default();
        let out = export_ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 800.))),
            ..Default::default()
        }, |ctx| assert!(!panel.draw(ctx, &doc, &kernel, &[])));
        let text = orientation_text(&out);
        assert!(text.iter().any(|t| t.contains("Kobra S1") && t.contains("export to your slicer")), "{text:?}");
        assert!(!text.iter().any(|t| t.contains("Slice & Save G-code")), "{text:?}");
        panel.reset_scene();
        assert_eq!(panel.bed, Bed::KobraS1);
        assert_eq!(panel.geometry_density_kg_m3(), 900.);
        assert_eq!(panel.geometry_spool_sgd(), 3.75);
        assert_eq!((panel.profile.settings(), panel.profile.to_text(), panel.profile.summary(), panel.profile.allowance()), direct);

        // Invalid external metadata must not produce a false cost/mass.
        for bad in [0., f64::NAN, f64::INFINITY, -1., 501.] {
            panel.external_density_g_cm3 = Some(bad);
            panel.external_spool_sgd = Some(bad);
            assert_eq!(panel.geometry_density_kg_m3(), 1270.);
            assert_eq!(panel.geometry_spool_sgd(), 25.);
        }
    }

    #[test]
    fn external_estimate_density_changes_orientation_mass_not_geometry_rank() {
        let kernel = Kernel::default();
        let doc = Document::from_bodies(vec![
            Body::new([0.; 3], [20.; 3]).unwrap(),
            Body::new([50.; 3], [20.; 3]).unwrap(),
        ]);
        let (bytes, _) = cad_io::prepare_stl(&doc, &kernel).unwrap();
        let doc = Document::from_bodies(vec![Body::imported_mesh(cad_io::read_stl(&bytes).unwrap()).unwrap()]);
        let mut panel = Panel { workspace: true, bed: Bed::Custom { width: 250., depth: 250., height: 250. }, ..Panel::default() };
        panel.profile.material = 1;
        panel.profile.supports = crate::print_profile::Supports::Smart;
        let ctx = egui::Context::default();
        let out = find_orientation(&ctx, &mut panel, &doc, &kernel);
        let cached = panel.orient.as_ref().unwrap().result.as_ref().unwrap();
        let vol = cached[0].support_mm3;
        assert!(vol > 0.);
        let rows = cached.clone();
        let pointer = cached.as_ptr();
        let mass = |density| format!("≈{} of support", crate::units::grams(crate::orient::support_grams(vol, density)));
        assert!(orientation_text(&out).iter().any(|t| t.contains(&mass(1270.))));
        panel.external_density_g_cm3 = Some(0.90);
        let out = orientation_frame(&ctx, &mut panel, &doc, &kernel, vec![]);
        let cached = panel.orient.as_ref().unwrap().result.as_ref().unwrap();
        assert_eq!(cached.as_ptr(), pointer);
        assert_eq!(cached, &rows);
        assert!(orientation_text(&out).iter().any(|t| t.contains(&mass(900.))));
    }

    #[test]
    fn preview_estimates_do_not_show_stale_or_placeholder_support_guidance() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let doc = block_doc();
            let mut panel = Panel { open: true, workspace: true, step: Step::Preview, ..Panel::default() };
            panel.preview.supports = true;
            panel.preview.layer_lines = true;
            let ctx = egui::Context::default();
            let camera = crate::camera::Camera::default();
            let view = crate::camera::View::new(doc.bodies(), &camera, 1.);
            let lines = panel.preview_lines(&doc, &kernel, &[], view);
            assert!(!lines.is_empty());
            let out = ctx.run(Default::default(), |ctx| { panel.draw(ctx, &doc, &kernel, &[]); });
            assert!(orientation_text(&out).iter().any(|t| t.contains("Little estimated support volume")));

            let z = [0., 0., 1.];
            let bad = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap().with_feature(cad_model::Feature::Extrude {
                profile: cad_model::Profile { normal: z, curves: vec![cad_model::Curve::Circle { centre: [50., 50., 8.], normal: z, radius: 2. }] },
                distance: 5.,
            }).unwrap();
            assert!(cad_plop::Plop::mesh(&kernel, &bad).is_err());
            let invalid = Document::from_bodies(vec![bad]);
            let out = ctx.run(Default::default(), |ctx| { panel.draw(ctx, &invalid, &kernel, &[]); });
            let text = orientation_text(&out);
            let invalid_lines = panel.preview_lines(&invalid, &kernel, &[], view);
            println!("{engine:?}: invalid preview text={text:?}; lines={}", invalid_lines.len());
            assert!(invalid_lines.is_empty(), "unbuildable solid displayed placeholder layer lines");
            assert!(!text.iter().any(|t| t.contains("Little estimated support volume") || t.contains("Supports would add")));
            assert!(text.iter().any(|t| t.contains("Geometry estimate unavailable")), "{text:?}");
        }
    }

    #[test]
    fn support_preview_updates_before_drawing_and_keeps_toolpaths_separate() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let doc = Document::from_bodies(vec![
                Body::new([0.; 3], [20., 20., 2.]).unwrap(),
                Body::new([40., 0., 20.], [20., 20., 4.]).unwrap(),
            ]);
            let ids: Vec<_> = doc.ids().collect();
            let mut panel = Panel { open: true, workspace: true, step: Step::Preview, ..Panel::default() };
            panel.preview.supports = true;
            panel.preview.layer_lines = true;
            let ctx = egui::Context::default();
            let camera = crate::camera::Camera::default();
            let view = crate::camera::View::new(doc.bodies(), &camera, 1.);
            let history = doc.history_depth();
            let out = ctx.run(Default::default(), |ctx| { panel.draw(ctx, &doc, &kernel, &[]); });
            let text = orientation_text(&out);
            assert!(text.iter().any(|t| t.contains("Supports would add")), "{text:?}");
            assert!(text.iter().any(|t| t.contains("400 mm² of overhang")), "{text:?}");
            assert!(panel.preview_lines(&doc, &kernel, &[], view).iter().any(|l| l.color == [0.98, 0.72, 0.30]));
            // Switch to the grounded body; stale old support warning should
            // disappear before the first geometry render on that selection.
            let out = ctx.run(Default::default(), |ctx| { panel.draw(ctx, &doc, &kernel, &ids[..1]); });
            let text = orientation_text(&out);
            assert!(text.iter().any(|t| t.contains("Little estimated support volume")), "{text:?}");
            assert!(!text.iter().any(|t| t.contains("Supports would add") || t.contains("mm² of overhang")));
            assert!(panel.preview_lines(&doc, &kernel, &ids[..1], view).iter().all(|l| l.color != [0.98, 0.72, 0.30]));
            assert_eq!(doc.history_depth(), history);
            let (send, _) = running_preview(&mut panel, &doc, &ids[..1]);
            send.send(Ok(crate::print_preview::prepare(ONE_WALL, None))).unwrap();
            let out = ctx.run(Default::default(), |ctx| { panel.draw(ctx, &doc, &kernel, &ids[..1]); });
            let text = orientation_text(&out);
            assert!(text.iter().any(|t| t.contains("Hide toolpaths to see geometry estimates")), "{text:?}");
            assert!(!text.iter().any(|t| t.contains("Little estimated support volume") || t.contains("Supports would add")));
            assert_eq!(panel.preview.toolpath.as_ref().unwrap().layers.len(), 1);
            assert!(panel.preview_lines(&doc, &kernel, &ids[..1], view).iter().any(|l| l.color == crate::print_preview::Kind::OuterWall.colour()));
        }
    }

    /// A closed, consistently oriented dense cube, with exact matching
    /// seams (integer coordinates). Exercises the real imported-mesh path.
    fn dense_print_mesh(n: usize) -> Body {
        let mut triangles = Vec::new();
        for a in 0..3 {
            for upper in [false, true] {
                let b = (a + 1) % 3;
                let c = (a + 2) % 3;
                let point = |x: usize, y: usize| {
                    let mut p = [0.; 3];
                    p[a] = if upper { n as f32 } else { 0. };
                    p[b] = x as f32;
                    p[c] = y as f32;
                    p
                };
                for x in 0..n {
                    for y in 0..n {
                        let p = point(x, y);
                        let q = point(x + 1, y);
                        let r = point(x + 1, y + 1);
                        let t = point(x, y + 1);
                        let pair = if upper { [[p, q, r], [p, r, t]] } else { [[p, r, q], [p, t, r]] };
                        triangles.extend(pair);
                    }
                }
            }
        }
        let body = Body::imported_mesh(triangles).unwrap();
        if let Body::ImportedMesh { facets, .. } = &body {
            assert_eq!(facets.triangles().len(), 12 * n * n);
            assert!(facets.printable(), "fixture must be closed and oriented");
        } else { unreachable!() }
        body
    }

    #[test]
    #[ignore = "actual CPU microbenchmark, run explicitly"]
    fn benchmark_dense_import_shell_check() {
        let source = dense_print_mesh(100);
        let Body::ImportedMesh { facets, .. } = source else { unreachable!() };
        let triangles: Vec<_> = facets.triangles().iter().map(|t| t.map(|i| facets.points()[i].map(|v| v as f32))).collect();
        let mut times = Vec::new();
        for _ in 0..9 {
            let start = Instant::now();
            let imported = Body::imported_mesh(triangles.iter().copied()).unwrap();
            times.push(start.elapsed().as_secs_f64() * 1000.);
            let Body::ImportedMesh { facets, .. } = imported else { unreachable!() };
            assert!(facets.printable() && facets.triangles().len() == 120000);
        }
        times.sort_by(f64::total_cmp);
        println!("Cold imported Facets build, 120000 closed triangles median {:.3} ms", times[4]);
    }

    #[test]
    #[ignore = "actual CPU microbenchmark, run explicitly"]
    fn benchmark_cold_dense_z_fit_search() {
        let source = dense_print_mesh(100);
        let Body::ImportedMesh { facets, .. } = source else { unreachable!() };
        for (length, fits) in [(300., true), (400., false)] {
            let points = facets.points();
            let beam = Body::imported_mesh(facets.triangles().iter().map(|t|
                t.map(|i| [(points[i][0] * length / 100.) as f32, (points[i][1] * 0.3) as f32, (points[i][2] * 0.1) as f32]))).unwrap();
            let doc = Document::from_bodies(vec![beam]);
            let panel = Panel { workspace: true, bed: Bed::Custom { width: 250., depth: 250., height: 250. }, ..Panel::default() };
            let mut times = Vec::new();
            for _ in 0..5 {
                let kernel = Kernel::default();
                let start = Instant::now();
                let result = panel.find_z_fit(&doc, &[], &kernel);
                times.push(start.elapsed().as_secs_f64() * 1000.);
                if fits { assert!(result.unwrap().is_some()); }
                else { assert!(result.unwrap_err().contains("No sampled 5° Z angle fits")); }
            }
            times.sort_by(f64::total_cmp);
            println!("Cold actual Z-fit search CPU: dense 120000 triangles, {length}×30×10 mm, fits={fits}, median {:.3} ms", times[2]);
        }
    }

    #[test]
    #[ignore = "actual CPU microbenchmark, run explicitly"]
    fn benchmark_warm_print_display_dense_closed_meshes() {
        let mesh = dense_print_mesh(100);
        let doc = Document::from_bodies(vec![
            mesh.clone(),
            mesh.moved(&cad_model::Motion::translation([120., 0., 0.])).unwrap(),
            mesh.moved(&cad_model::Motion::translation([0., 120., 0.])).unwrap(),
        ]);
        let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let mut panel = Panel { workspace: true, tilt: [27., 43., 15.], ..Panel::default() };
        assert!(panel.refresh_prep(&doc, &[]));
        let expected = panel.print_set(&doc, &[]).unwrap().bodies().to_vec();
        for _ in 0..5 {
            let actual = panel.displayed(shown.clone(), &doc, &[]);
            assert_eq!(actual.iter().map(|(_, body)| body).collect::<Vec<_>>(), expected.iter().collect::<Vec<_>>());
        }
        let mut times = Vec::new();
        for _ in 0..100 {
            let start = Instant::now();
            let actual = std::hint::black_box(panel.displayed(std::hint::black_box(shown.clone()), &doc, &[]));
            times.push(start.elapsed().as_secs_f64() * 1000.);
            std::hint::black_box(actual);
        }
        times.sort_by(f64::total_cmp);
        println!("Warm print display CPU, 3 × 120000 closed triangles, tilt X27 Y43 Z15, 100 iterations: median {:.6} ms, p90 {:.6} ms", times[50], times[90]);
    }

    #[test]
    #[ignore = "actual CPU microbenchmark, run explicitly"]
    fn benchmark_dense_print_layer_intersections() {
        let source = dense_print_mesh(100);
        let doc = Document::from_bodies(vec![source]);
        let panel = Panel { workspace: true, tilt: [27., 43., 15.], ..Panel::default() };
        let set = panel.print_set(&doc, &[]).unwrap();
        let kernel = Kernel::default();
        let result = kernel.evaluate(&set.bodies()[0]);
        let actual = result.as_ref().as_ref().unwrap();
        assert!(actual.mesh.manifold && actual.facts.valid);
        let mesh = &actual.mesh.mesh;
        assert_eq!(mesh.triangles.len(), 120000);
        let triangles: Vec<_> = mesh.triangles.iter().map(|t| t.map(|i| mesh.vertices[i])).collect();
        let expected = crate::print_preview::reference_layer_lines(&triangles, 0.2, 600);
        let mut times = Vec::new();
        let mut output = None;
        for _ in 0..5 {
            let start = Instant::now();
            let current = std::hint::black_box(crate::print_preview::layer_lines(std::hint::black_box(&triangles), 0.2, 600));
            times.push(start.elapsed().as_secs_f64() * 1000.);
            assert_eq!(current, expected, "dense actual mesh output must be identical to the old scan");
            let stats = (current.0.len(), current.1);
            assert!(stats.0 > 0 && stats.1 > 0);
            if let Some(previous) = output { assert_eq!(previous, stats); }
            output = Some(stats);
            std::hint::black_box(current);
        }
        times.sort_by(f64::total_cmp);
        let (segments, stride) = output.unwrap();
        println!("Cold layer intersection CPU, actual 120000 closed tilted mesh triangles, 0.2 mm layers cap600: median {:.3} ms, {} segments, sampling stride {}", times[2], segments, stride);
    }

    #[test]
    #[ignore = "actual CPU microbenchmark, run explicitly"]
    fn benchmark_cold_support_only_print_preview() {
        let source = dense_print_mesh(100);
        let doc = Document::from_bodies(vec![source]);
        let panel = Panel { workspace: true, tilt: [15., 20., 15.], ..Panel::default() };
        let set = panel.print_set(&doc, &[]).unwrap();
        let ids: Vec<_> = set.ids().collect();
        let view = crate::camera::View::new(set.bodies(), &crate::camera::Camera::default(), 1.);
        let warm_kernel = Kernel::default();
        assert!(warm_kernel.evaluate(&set.bodies()[0]).as_ref().as_ref().unwrap().mesh.manifold);
        let mut expected = None;
        for cold_mesh in [false, true] {
            let mut times = Vec::new();
            for _ in 0..5 {
                let cold_kernel = Kernel::default();
                let kernel = if cold_mesh { &cold_kernel } else { &warm_kernel };
                let mut preview = crate::print_preview::Preview::default();
                preview.supports = true;
                let start = Instant::now();
                preview.refresh_estimate(&set, kernel, &ids, 0.2);
                times.push(start.elapsed().as_secs_f64() * 1000.);
                let estimate = preview.estimate().unwrap().unwrap();
                let stats = (estimate.support_mm3, estimate.overhang_mm2);
                assert!(stats.0 > 0. && stats.1 > 0.);
                let lines = preview.lines(&set, kernel, &ids, 0.2, view);
                assert!(!lines.is_empty());
                let sample = (stats, lines.iter().map(|l| (l.a, l.b, l.color, l.width, l.bias)).collect::<Vec<_>>());
                if let Some(previous) = &expected { assert_eq!(previous, &sample); }
                else { expected = Some(sample); }
            }
            times.sort_by(f64::total_cmp);
            let (stats, lines) = expected.as_ref().unwrap();
            println!("Support-only cold preview CPU, actual 120000 closed tilted triangles, {} mesh cache: median {:.3} ms, support {:.8} mm³, overhang {:.8} mm², {} pillars", if cold_mesh { "cold" } else { "warm" }, times[2], stats.0, stats.1, lines.len());
        }
    }

    #[test]
    fn cached_print_display_matches_export_and_exact_live_candidates() {
        let source = dense_print_mesh(4);
        let mut doc = Document::from_bodies(vec![
            source.clone(), Body::new([20., 0., 0.], [10., 20., 5.]).unwrap(),
            Body::new([40., 0., 5.], [3., 4., 5.]).unwrap(),
        ]);
        let ids: Vec<_> = doc.ids().collect();
        let mut panel = Panel { workspace: true, tilt: [27., 43., 15.], ..Panel::default() };
        let shown = |doc: &Document| doc.ids().zip(doc.bodies().iter().cloned()).collect::<Vec<_>>();
        let chosen = &ids[..2];
        let exported = panel.print_set(&doc, chosen).unwrap();
        let original = shown(&doc);
        let actual = panel.displayed(original.clone(), &doc, chosen);
        assert_eq!(&actual[0].1, &exported.bodies()[0]);
        assert_eq!(&actual[1].1, &exported.bodies()[1]);
        assert_eq!(actual[2], original[2]);
        let cached = panel.prep.as_ref().unwrap().set.bodies().as_ptr();
        assert_eq!(panel.displayed(original.clone(), &doc, chosen), actual);
        assert_eq!(panel.prep.as_ref().unwrap().set.bodies().as_ptr(), cached);
        // Real draft geometry with a same-ID different placement must not
        // borrow the committed transformed body; keep the committed pivot.
        let mut draft = original.clone();
        draft[0].1 = source.moved(&cad_model::Motion::translation([5., 0., 0.])).unwrap();
        let pivot = tilt_motion(print_bodies(&doc, chosen), panel.tilt).unwrap();
        let expected = draft[0].1.moved(&pivot).unwrap();
        let drawn = panel.displayed(draft.clone(), &doc, chosen);
        assert_eq!(drawn[0].1, expected);
        assert_ne!(drawn[0].1, actual[0].1);
        assert_eq!(drawn[1..], actual[1..]);
        assert_eq!(panel.prep.as_ref().unwrap().set.bodies().as_ptr(), cached);
        // Omitting a printed body's render entry (toolpath hiding) cannot
        // change the original group pivot or reintroduce that body.
        let subset = panel.displayed(vec![original[1].clone(), original[2].clone()], &doc, chosen);
        assert_eq!(subset, actual[1..]);
        // Same ID with a newly imported mesh, even a visually similar shape,
        // must invalidate the cache instead of returning the old recipe.
        doc.modify(ids[0], dense_print_mesh(5)).unwrap();
        let history = doc.history_depth();
        let now = panel.displayed(shown(&doc), &doc, chosen);
        let exported = panel.print_set(&doc, chosen).unwrap();
        assert_eq!(now[0].1, exported.bodies()[0]);
        assert_eq!(now[1].1, exported.bodies()[1]);
        assert_ne!(now[0].1, actual[0].1);
        assert_eq!(doc.history_depth(), history);
        // A live draft outside the valid rotated mesh placement domain
        // still returns the entire unturned render set as before.
        panel.tilt = [0., 0., 45.];
        let mut unsupported = shown(&doc);
        unsupported[0].1 = source.moved(&cad_model::Motion::translation([9e8, 9e8, 0.])).unwrap();
        let motion = tilt_motion(print_bodies(&doc, chosen), panel.tilt).unwrap();
        assert!(unsupported[0].1.moved(&motion).is_err());
        assert_eq!(panel.displayed(unsupported.clone(), &doc, chosen), unsupported);
        assert_eq!(doc.history_depth(), history);
    }

    #[test]
    fn tilt_is_for_printing_only_and_never_changes_the_model() {
        let kernel = crate::test_engine::kernel();
        let doc = block_doc();
        let before = (doc.bodies().to_vec(), doc.history_depth());
        let mut panel = Panel { workspace: true, tilt: [90., 0., 0.], ..Panel::default() };
        let set = panel.print_set(&doc, &[]).unwrap();
        // On its side: 30 wide, 5 deep, 20 tall.
        let (size, over) = fit(set.bodies(), &kernel, Bed::Ender3);
        assert!((size[0] - 30.).abs() < 1e-6 && (size[1] - 5.).abs() < 1e-6 && (size[2] - 20.).abs() < 1e-6, "{size:?}");
        assert!(over.is_empty());
        // The viewport shows it turned in the workspace, under the same id.
        let shown: Vec<(BodyId, Body)> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let drawn = panel.displayed(shown.clone(), &doc, &[]);
        assert_eq!(drawn[0].0, shown[0].0);
        assert_ne!(drawn[0].1, shown[0].1);
        // Leaving the workspace: everything is as it was.
        panel.workspace = false;
        assert_eq!(panel.displayed(shown.clone(), &doc, &[]), shown);
        assert_eq!(panel.print_set(&doc, &[]).unwrap().bodies(), doc.bodies());
        assert_eq!((doc.bodies().to_vec(), doc.history_depth()), before);
    }

    #[test]
    fn selected_print_tilt_matches_export_and_keeps_other_bodies_in_place() {
        let doc = Document::from_bodies(vec![
            Body::new([0., 0., 0.], [5., 8., 12.]).unwrap(),
            Body::new([30., 40., 5.], [20., 10., 8.]).unwrap(),
            Body::new([60., 80., 20.], [6., 9., 12.]).unwrap(),
        ]);
        let ids: Vec<_> = doc.ids().collect();
        let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let mut panel = Panel { workspace: true, tilt: [90., 0., 0.], ..Panel::default() };
        let selected = &ids[1..];
        let set = panel.print_set(&doc, selected).unwrap();
        let drawn = panel.displayed(shown.clone(), &doc, selected);
        assert_eq!(drawn[0], shown[0]);
        assert_eq!(&drawn[1].1, &set.bodies()[0]);
        assert_eq!(&drawn[2].1, &set.bodies()[1]);
        // The toolpath can replace a rendered part without changing pivot.
        let remaining = vec![shown[0].clone(), shown[2].clone()];
        let drawn = panel.displayed(remaining, &doc, selected);
        assert_eq!(drawn[0], shown[0]);
        assert_eq!(&drawn[1].1, &set.bodies()[1]);
        let single = panel.print_set(&doc, &ids[1..2]).unwrap();
        let drawn = panel.displayed(shown.clone(), &doc, &ids[1..2]);
        assert_eq!(&drawn[1].1, &single.bodies()[0]);
        assert_eq!(drawn[2], shown[2]);
        let all = panel.print_set(&doc, &[]).unwrap();
        let drawn = panel.displayed(shown, &doc, &[]);
        assert!(drawn.iter().map(|(_, b)| b).eq(all.bodies()));
    }

    #[test]
    fn exported_mesh_is_the_tilted_part() {
        let kernel = crate::test_engine::kernel();
        let doc = block_doc();
        let panel = Panel { workspace: true, tilt: [0., 90., 0.], ..Panel::default() };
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
        let panel = Panel { workspace: true, tilt: [90., 0., 0.], ..Panel::default() };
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
    fn kobra_s1_preset_checks_nominal_fit_and_refuses_direct_slicing() {
        let bed = Bed::KobraS1;
        assert_eq!(bed.plate(), [250., 250.]);
        assert_eq!(bed.envelope(), [250.; 3]);
        assert!(fit_bounds(Some(([0.; 3], [250.; 3])), bed).2.is_empty());
        assert_eq!(
            fit_bounds(Some(([0.; 3], [251., 252., 253.])), bed).2,
            vec!["width", "depth", "height"]
        );
        let kernel = Kernel::default();
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 240., 20., 5.).unwrap());
        assert_eq!(fit(doc.bodies(), &kernel, Bed::Ender3).1, vec!["width"]);
        assert!(fit(doc.bodies(), &kernel, bed).1.is_empty());
        let mut panel = Panel { open: true, workspace: true, ..Panel::default() };
        panel.preview_input = Some(panel.preview_input(&doc, &[]));
        panel.preview.toolpath = Some(Default::default());
        panel.preview.playing = true;
        let (_send, stop) = running_preview(&mut panel, &doc, &[]);
        panel.bed = bed;
        panel.check_preview(&doc, &[]);
        assert!(stop.load(Ordering::Relaxed) && panel.preview_job.is_none());
        assert!(panel.preview.toolpath.is_none() && !panel.preview.playing);
        assert!(!panel.direct_slicing_available());
        assert!(panel.start_preview(&doc, &[]).unwrap_err().contains("Kobra S1"));
        let gcode = panel.start(&doc, &[], std::env::temp_dir().join("never-kobra.gcode"));
        assert!(gcode.unwrap_err().contains("only makes G-code for the tested Ender-3"));
        assert!(!panel.busy());
    }

    #[test]
    #[ignore = "requires CuraEngine 5.13 or 5.14 on macOS"]
    fn a_tilted_part_slices_the_way_it_shows() {
        let doc = block_doc();
        let app = cura_app().unwrap();
        let panel = Panel { workspace: true, tilt: [90., 0., 0.], ..Panel::default() };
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
