//! Send the current selection to the installed slicer or export a local print file.
use crate::print_profile::PrintProfile;
use cad_model::{Body, BodyId, Document};
use cad_occt::OcctKernel;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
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
        let path = dir.path().join("CasCADe model.stl");
        fs::write(&path, stl).map_err(show)?;
        open_in_cura(&app, &path)?;
        self.previews.push(dir);
        Ok("Opened the model in Cura. Choose your printer and preset there.".into())
    }

    pub fn draw(&mut self, ctx: &egui::Context, count: usize) -> bool {
        if let Some(receiver) = &self.job {
            match receiver.try_recv() {
                Ok(Ok((path, stats))) => {
                    self.message = Some(format!(
                        "Saved {} · {} layers · about {} min",
                        path.file_name()
                            .unwrap_or_else(|| path.as_os_str())
                            .to_string_lossy(),
                        stats.layers,
                        stats.seconds.div_ceil(60)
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
        egui::Window::new("Slice & Export")
            .open(&mut self.open)
            .default_width(380.)
            .collapsible(false)
            .show(ctx, |ui| {
                let units = if count == 1 { "body" } else { "bodies" };
                ui.label(format!(
                    "{count} {units} · CAD orientation · centred on the plate"
                ));
                ui.heading(PROFILE);
                if self.profile.ui(ui) {
                    self.confirmed = false;
                    self.profile.save();
                }
                ui.label(self.profile.summary());
                ui.label("Skirt · no supports. For other printers or presets, use Open in Cura.");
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
            });
        start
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

// A private directory also lets an asynchronous file handoff keep its input
// alive until the desktop session closes.
struct Scratch(PathBuf);

impl Scratch {
    fn new(parent: &Path) -> std::io::Result<Self> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        loop {
            let id = COUNT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".cascade-print-{}-{id}", std::process::id()));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn show(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[derive(Debug)]
struct SliceStats {
    layers: usize,
    seconds: u64,
}

fn slice(
    app: &Path,
    bodies: Vec<Body>,
    path: &Path,
    profile: PrintProfile,
) -> Result<SliceStats, String> {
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
        "support_enable=false",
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
    let (gcode, stats) = check_slice(&gcode, &log)?;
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
        SliceStats { layers, seconds },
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
        };
        let fine = slice(&app, doc.bodies().to_vec(), &path, petg).unwrap();
        let fine_gcode = fs::read_to_string(&path).unwrap();
        assert!(fine_gcode.contains("M109 S235") && fine_gcode.contains("M190 S80"));
        assert_eq!(fine.layers, 1 + ((10. - 0.2) / 0.12_f64).round() as usize);
        eprintln!("PETG fine: {} layers · {} s", fine.layers, fine.seconds);
    }
}
