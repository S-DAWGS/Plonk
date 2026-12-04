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

#[derive(Default)]
pub struct Panel {
    pub open: bool,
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
        let (stl, _) = prepared(bodies(doc, selected)?, kernel)?;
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
        let bodies = bodies(doc, selected)?;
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

    /// Lines for the 3D view: layer lines or toolpaths.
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
        let ids: Vec<BodyId> = doc
            .ids()
            .filter(|&id| doc.is_body_shown(id) && (selected.is_empty() || selected.contains(&id)))
            .collect();
        let layer = self.profile.quality().layer_mm;
        self.preview.lines(doc, kernel, &ids, layer, view)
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
                    self.preview.set_toolpath(doc, kernel, ids, path);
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
        egui::Window::new("Slice & Export")
            .open(&mut open)
            .default_width(380.)
            .vscroll(true)
            .collapsible(false)
            .show(ctx, |ui| {
                let units = if count == 1 { "body" } else { "bodies" };
                ui.label(format!(
                    "{count} {units} · CAD orientation · centred on the plate"
                ));
                ui.heading(PROFILE);
                if self.profile.ui(ui) {
                    self.preview_job = None;
                    self.preview_message = None;
                    self.preview.toolpath = None;
                    self.orient = None;
                    self.confirmed = false;
                    self.profile.save();
                }
                ui.label(self.profile.summary());
                ui.label("Skirt around the first layer. For other printers or presets, use Open in Cura.");
                let preset = format!("Use this Ender-3 / {} preset", self.profile.material().name);
                ui.checkbox(&mut self.confirmed, preset);
                if busy {
                    ui.spinner();
                    ui.label("CuraEngine is slicing…");
                }
                if ui
                    .add_enabled(
                        self.confirmed && !busy && count > 0,
                        egui::Button::new("Slice & Save G-code…"),
                    )
                    .clicked()
                {
                    start = true;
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
                ui.separator();
                if crate::calibration::ui(ui) {
                    self.make_kit = true;
                }
                ui.separator();
                self.orient_ui(ui, doc, kernel, selected);
                ui.separator();
                self.preview_ui(ui, &mut preview_now);
            });
        self.open = open;
        if preview_now {
            if let Err(error) = self.start_preview(doc, selected) {
                self.preview_message = Some(error);
            }
        }
        start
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
        let bodies = bodies(doc, selected)?;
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
