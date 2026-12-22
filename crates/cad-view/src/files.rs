//! Open, save and export through the standard macOS file dialogs.
use crate::diagnostics::{Diagnostics, Event, Operation, Outcome};
use crate::document_save::{self, SceneRevision};
use crate::recovery::{self, Backup, Recent, AUTOSAVE_INTERVAL};
use cad_model::{Body, BodyId, Curve, Document, ItemInfo, Layer, Workplane};
use cad_occt::OcctKernel;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_DXF_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SVG_BYTES: u64 = 16 * 1024 * 1024;
const MAX_KICAD_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum FaceExport {
    Dxf,
    DrillTemplate,
    HoleCoordinatesCsv,
}

pub struct Files {
    /// The scene file being edited, once it has one.
    pub path: Option<PathBuf>,
    /// Where dialogs start when there is no file yet.
    folder: PathBuf,
    saved: SceneState,
    revision: Option<SceneRevision>,
    diagnostics: Diagnostics,
    recovered: bool,
    root: PathBuf,
    recent: Recent,
    backup: Option<Backup>,
    autosave_at: Option<Instant>,
    autosave_status: AutosaveStatus,
    dxf_choice: Option<DxfChoice>,
}

struct DxfChoice {
    text: String,
    path: PathBuf,
    layers: Vec<String>,
    selected: usize,
    /// Millimetres per drawing unit chosen at the unit-hint prompt (None keeps the file's own).
    scale: Option<f64>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum AutosaveStatus {
    Clean,
    Pending,
    Saved { at: Instant },
    Failed { last_success: Option<Instant>, message: String },
}

impl AutosaveStatus {
    fn last_success(&self) -> Option<Instant> {
        match self {
            Self::Saved { at } => Some(*at),
            Self::Failed { last_success, .. } => *last_success,
            _ => None,
        }
    }

    /// Keep the visible relative timestamp up to date when the app is idle.
    pub(crate) fn next_label_refresh(&self, now: Instant) -> Option<Instant> {
        let at = self.last_success()?;
        let elapsed_minutes = now.saturating_duration_since(at).as_secs() / 60;
        at.checked_add(Duration::from_secs((elapsed_minutes + 1) * 60))
    }
}

#[derive(Default)]
pub(crate) struct RecoveryQueue {
    candidates: Vec<Backup>,
    selected: usize,
}

impl RecoveryQueue {
    pub(crate) fn open(files: &Files) -> Self {
        let mut candidates = files.recovery_candidates();
        if let Some(live) = &files.backup {
            candidates.retain(|backup| backup.path != live.path);
        }
        Self { candidates, selected: 0 }
    }

    /// The recovery dialog with one autosave already picked, from File →
    /// Open Autosave.
    pub(crate) fn open_at(files: &Files, path: &std::path::Path) -> Self {
        let mut queue = Self::open(files);
        queue.selected = queue
            .candidates
            .iter()
            .position(|backup| backup.path == path)
            .unwrap_or(0);
        queue
    }

    #[cfg(test)]
    pub(crate) fn selected_path(&self) -> Option<&std::path::Path> {
        self.candidates.get(self.selected).map(|b| b.path.as_path())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    pub(crate) fn prompt(&mut self, ctx: &egui::Context, error: Option<&str>) -> Option<recovery::Choice> {
        recovery::prompt(ctx, &self.candidates, &mut self.selected, error)
    }

    /// Report whether this action replaced the current scene.
    pub(crate) fn act(
        &mut self,
        choice: recovery::Choice,
        files: &mut Files,
        doc: &mut Document,
    ) -> Result<bool, String> {
        let restore = match choice {
            recovery::Choice::Recover => true,
            recovery::Choice::Discard => false,
            recovery::Choice::Later => {
                *self = Self::default();
                return Ok(false);
            }
        };
        let Some(backup) = self.candidates.get(self.selected).cloned() else {
            return Ok(false);
        };
        let result = if restore {
            files.recover(doc, backup.clone()).map(|()| true)
        } else {
            backup.discard().map(|()| false).map_err(|error| error.to_string())
        };
        if matches!(result, Ok(true)) {
            *self = Self::default();
        } else {
            // Refresh, but never act on the refreshed list until the user chooses again.
            let path = backup.path.clone();
            drop(backup);
            *self = Self::open(files);
            self.selected = self.candidates.iter().position(|backup| backup.path == path).unwrap_or(0);
        }
        result
    }
}

/// Compare the data that cad_io saves, including changes outside the undo stack.
struct SceneState {
    bodies: Vec<Body>,
    curves: Vec<Curve>,
    layers: Vec<Layer>,
    body_info: Vec<ItemInfo>,
    sketches: Vec<(ItemInfo, usize)>,
    workplanes: Vec<Workplane>,
    active_workplane: Option<usize>,
    study: Vec<String>,
    params: Vec<String>,
    animation: cad_model::Animation,
    pcb: Vec<String>,
    schematic: Vec<String>,
}

impl SceneState {
    fn capture(doc: &Document) -> Self {
        Self {
            bodies: doc.bodies().to_vec(),
            curves: doc.curves().to_vec(),
            layers: doc.layers().to_vec(),
            body_info: doc.ids().map(|id| doc.body_info(id)).collect(),
            sketches: Self::sketches(doc).collect(),
            workplanes: doc.workplanes().to_vec(),
            active_workplane: doc.active_workplane_index(),
            study: doc.study().to_vec(),
            params: doc.params().to_vec(),
            animation: doc.animation().clone(),
            pcb: doc.pcb().to_vec(),
            schematic: doc.schematic().to_vec(),
        }
    }

    fn sketches(doc: &Document) -> impl Iterator<Item = (ItemInfo, usize)> + '_ {
        doc.sketches()
            .into_iter()
            .map(|(id, curves)| (doc.sketch_info(id), curves.len()))
    }

    fn matches(&self, doc: &Document) -> bool {
        self.bodies == doc.bodies()
            && self.curves == doc.curves()
            && self.layers == doc.layers()
            && self.workplanes == doc.workplanes()
            && self.active_workplane == doc.active_workplane_index()
            && &self.animation == doc.animation()
            && self.pcb == doc.pcb()
            && self.schematic == doc.schematic()
            && self
                .body_info
                .iter()
                .cloned()
                .eq(doc.ids().map(|id| doc.body_info(id)))
            && self.sketches.iter().cloned().eq(Self::sketches(doc))
            && self.study == doc.study()
            && self.params == doc.params()
    }
}

impl Files {
    pub fn new(opened: Option<(PathBuf, SceneRevision)>, folder: PathBuf, doc: &Document) -> Self {
        let root = recovery::application_data();
        let (path, revision) = match opened {
            Some((path, revision)) => (Some(path), Some(revision)),
            None => (None, None),
        };
        let mut recent = Recent::new(&root);
        if let Some(path) = &path {
            let _ = recent.record(path);
        }
        Self {
            path,
            folder,
            saved: SceneState::capture(doc),
            revision,
            diagnostics: Diagnostics::default(),
            recovered: false,
            recent,
            root,
            backup: None,
            autosave_at: None,
            autosave_status: AutosaveStatus::Clean,
            dxf_choice: None,
        }
    }

    pub(crate) fn use_diagnostics(&mut self, diagnostics: Diagnostics) {
        self.diagnostics = diagnostics;
    }

    pub(crate) fn diagnostics(&self) -> &Diagnostics {
        &self.diagnostics
    }

    pub fn unsaved(&self, doc: &Document) -> bool {
        self.recovered || !self.saved.matches(doc)
    }

    pub fn recent(&self) -> &[PathBuf] {
        self.recent.list()
    }

    pub fn clear_recent(&mut self) -> Option<String> {
        self.recent
            .clear()
            .err()
            .map(|e| format!("Couldn't clear recent files: {e}"))
    }

    pub fn recovery_candidates(&self) -> Vec<Backup> {
        Backup::candidates(&self.root)
    }

    /// Autosaves for File → Open Autosave, newest first: where each is,
    /// and how it reads in the menu ("Box.cadscene · 5 min ago").
    pub fn autosaves(&self) -> Vec<(PathBuf, String)> {
        let live = self.backup.as_ref().map(|b| b.path.clone());
        self.recovery_candidates()
            .into_iter()
            .filter(|b| Some(&b.path) != live.as_ref())
            .map(|b| {
                let label = format!("{} · {}", b.title(), recovery::age(b.modified()));
                (b.path, label)
            })
            .collect()
    }

    pub fn recover(&mut self, doc: &mut Document, backup: Backup) -> Result<(), String> {
        if self.unsaved(doc) {
            return Err("Save the current scene first. Choose Later, save your changes, then open Recovery again.".into());
        }
        let restored = backup.load()?;
        self.path = backup.source.clone();
        self.revision = None;
        self.backup = Some(backup);
        self.autosave_at = None;
        self.autosave_status = AutosaveStatus::Pending;
        self.recovered = true;
        *doc = restored;
        Ok(())
    }

    pub(crate) fn autosave_status(&self) -> &AutosaveStatus {
        &self.autosave_status
    }

    pub fn autosave(&mut self, doc: &Document, dirty: bool, now: Instant) -> (Option<Instant>, Option<String>) {
        if !dirty {
            self.autosave_at = None;
            self.autosave_status = AutosaveStatus::Clean;
            self.discard_backup();
            return (None, None);
        }
        if self.autosave_status == AutosaveStatus::Clean {
            self.autosave_status = AutosaveStatus::Pending;
        }
        let next = self.autosave_at.get_or_insert(now + AUTOSAVE_INTERVAL);
        if now < *next {
            return (Some(*next), None);
        }
        *next = now + AUTOSAVE_INTERVAL;
        let started = Instant::now();
        let result = Backup::write(&self.root, self.backup.as_ref(), self.path.as_deref(), doc);
        self.diagnostics.record(Event::new(Operation::Autosave, if result.is_ok() { Outcome::Ok } else { Outcome::Error })
            .elapsed(started.elapsed()).operation_id(self.diagnostics.next_operation_id()));
        match result {
            Ok(backup) => {
                self.backup = Some(backup);
                self.autosave_status = AutosaveStatus::Saved { at: now };
                (self.autosave_at, None)
            }
            Err(error) => {
                let message = format!("Autosave failed: {error}");
                self.autosave_status = AutosaveStatus::Failed {
                    last_success: self.autosave_status.last_success(),
                    message: message.clone(),
                };
                (self.autosave_at, Some(message))
            }
        }
    }

    /// Save the scene or a recovery copy before closing the window.
    pub fn save_on_quit(&mut self, doc: &Document) -> Result<Option<String>, String> {
        if !self.unsaved(doc) {
            return Ok(None);
        }
        let failure = match self.path.clone() {
            Some(path) => match self.save_to(doc, &path, "Saved on quit") {
                Ok(warning) => return Ok(Some(match warning {
                    Some(warning) => format!("Saved on quit. {warning}"),
                    None => format!("Saved {} on quit", path.display()),
                })),
                Err(error) => Some(error),
            },
            None => None,
        };
        // A conflict copy is not tied to the original's modification time.
        let source = if failure.as_ref().is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists) {
            None
        } else {
            self.path.as_deref()
        };
        let saved = Backup::write(&self.root, self.backup.as_ref(), source, doc);
        self.diagnostics.record(Event::new(Operation::Recovery, if saved.is_ok() { Outcome::Ok } else { Outcome::Error }));
        match saved {
            Ok(backup) => {
                self.backup = Some(backup);
                Ok(Some(match failure {
                    Some(error) => format!("Couldn't save on quit ({error}); kept a backup"),
                    None => "Kept the untitled scene for Recover".into(),
                }))
            }
            Err(error) => Err(match failure {
                Some(save) => format!("Couldn't save the scene ({save}) or make a recovery copy ({error})."),
                None => format!("Couldn't make a recovery copy ({error})."),
            }),
        }
    }

    pub(crate) fn preserve_electronics(
        &self,
        extension: &str,
        bytes: &[u8],
    ) -> std::io::Result<PathBuf> {
        let folder = self.root.join("Electronics Recovery");
        fs::create_dir_all(&folder)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = folder.join(format!("Recovered-{}-{stamp}.{extension}", std::process::id()));
        recovery::replace_file(&path, bytes)?;
        if recovery::replace_file(&folder.join(".unread"), b"").is_err() {
            self.diagnostics.record(Event::new(Operation::Recovery, Outcome::Error));
        }
        Ok(path)
    }

    pub(crate) fn take_electronics_recovery_notice(&self) -> Option<PathBuf> {
        let folder = self.root.join("Electronics Recovery");
        fs::remove_file(folder.join(".unread")).ok().map(|()| folder)
    }

    pub fn confirm_close(&mut self, doc: &Document) -> bool {
        match self.save_on_quit(doc) {
            Ok(message) => {
                if let Some(message) = message {
                    if self.unsaved(doc) {
                        rfd::MessageDialog::new()
                            .set_title("Plonk kept a recovery copy")
                            .set_description(&message)
                            .show();
                    }
                }
                true
            }
            Err(error) => {
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("Couldn't save before closing")
                    .set_description(format!("{error} Use Save As to save somewhere else."))
                    .show();
                false
            }
        }
    }

    fn discard_backup(&mut self) {
        if let Some(backup) = self.backup.take() {
            let _ = backup.discard();
        }
    }

    /// Window title: the file name, with a dot while there are unsaved changes.
    pub fn title(&self, dirty: bool) -> String {
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or("Untitled".into(), |n| n.to_string_lossy().into_owned());
        let dot = if dirty { " •" } else { "" };
        format!("{name}{dot} — Plonk")
    }

    fn start(&self) -> PathBuf {
        self.path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| self.folder.clone())
    }

    /// The scene's file name without its extension, for default names of saved results.
    pub fn scene_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map_or("Untitled".into(), |s| s.to_string_lossy().into_owned())
    }

    fn stem(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map_or("part".into(), |s| s.to_string_lossy().into_owned())
    }

    /// Report whether the scene was replaced, separately from the status text.
    pub fn open(&mut self, doc: &mut Document) -> (bool, Option<String>) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Open a Plonk scene")
            .set_directory(self.start())
            .add_filter("Plonk scene", &["cadscene"])
            .pick_file()
        else {
            return (false, None);
        };
        self.open_path(doc, path)
    }

    pub fn open_path(&mut self, doc: &mut Document, path: PathBuf) -> (bool, Option<String>) {
        if self.unsaved(doc) {
            let discard = rfd::MessageDialog::new()
                .set_title("Discard unsaved changes?")
                .set_description(
                    "This model has changes that aren't saved. Open another file anyway?",
                )
                .set_buttons(rfd::MessageButtons::OkCancel)
                .show();
            if discard != rfd::MessageDialogResult::Ok {
                return (false, None);
            }
        }
        let path = fs::canonicalize(&path).unwrap_or(path);
        let started = Instant::now();
        let loaded = document_save::open_scene(&path);
        self.diagnostics.record(Event::new(Operation::SceneOpen, if loaded.is_ok() { Outcome::Ok } else { Outcome::Error })
            .elapsed(started.elapsed()).operation_id(self.diagnostics.next_operation_id()));
        match loaded {
            Ok((opened, revision)) => {
                *doc = opened;
                self.revision = Some(revision);
                self.saved = SceneState::capture(doc);
                self.recovered = false;
                self.autosave_at = None;
                self.autosave_status = AutosaveStatus::Clean;
                self.discard_backup();
                let _ = self.recent.record(&path);
                let message = format!("Opened {}", path.display());
                self.path = Some(path);
                (true, Some(message))
            }
            Err(error) => (
                false,
                Some(format!("Couldn't open {}: {error}", path.display())),
            ),
        }
    }

    #[cfg(test)]
    pub fn open_copy(&mut self, doc: &mut Document, path: &Path) -> (bool, Option<String>) {
        match document_save::open_scene(path) {
            Ok((opened, _)) => self.open_prepared_copy(doc, path, opened),
            Err(error) => (false, Some(format!("Couldn't open {}: {error}", path.display()))),
        }
    }

    /// Open the same scene that was used to prepare the preview meshes.
    pub fn open_prepared_copy(&mut self, doc: &mut Document, path: &Path, opened: Document) -> (bool, Option<String>) {
        if self.unsaved(doc) {
            let discard = rfd::MessageDialog::new()
                .set_title("Discard unsaved changes?")
                .set_description("This model has changes that aren't saved. Open another file anyway?")
                .set_buttons(rfd::MessageButtons::OkCancel)
                .show();
            if discard != rfd::MessageDialogResult::Ok {
                return (false, None);
            }
        }
        let title = crate::params::Params::read(&opened)
            .template.map(|info| info.title)
            .or_else(|| path.file_name().map(|name| name.to_string_lossy().into_owned()))
            .unwrap_or_else(|| path.display().to_string());
        *doc = opened;
        self.path = None;
        self.revision = None;
        self.saved = SceneState::capture(&Document::default());
        self.recovered = false;
        self.autosave_at = None;
        self.autosave_status = AutosaveStatus::Clean;
        self.discard_backup();
        (true, Some(format!("New from template: {title}")))
    }

    /// Save to the current file, or ask where when there is none (or `ask` is set).
    pub fn save(&mut self, doc: &Document, ask: bool) -> Option<String> {
        let path = match (&self.path, ask) {
            (Some(path), false) => path.clone(),
            _ => with_extension(
                rfd::FileDialog::new()
                    .set_title("Save the scene")
                    .set_directory(self.start())
                    .set_file_name(format!("{}.cadscene", self.stem()))
                    .add_filter("Plonk scene", &["cadscene"])
                    .save_file()?,
                "cadscene",
            ),
        };
        Some(match self.save_to(doc, &path, "Saved") {
            Ok(Some(warning)) => format!("Saved {}. {warning}", path.display()),
            Ok(None) => format!("Saved {}", path.display()),
            Err(error) => format!("Save failed: {error}"),
        })
    }

    fn save_to(&mut self, doc: &Document, path: &Path, version_name: &str) -> std::io::Result<Option<String>> {
        let started = Instant::now();
        let op = self.diagnostics.next_operation_id();
        self.write_and_archive(doc, path, version_name, started, op).inspect_err(|error| {
            let outcome = match error.kind() {
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::WouldBlock => Outcome::Conflict,
                _ => Outcome::Error,
            };
            self.diagnostics.record(Event::new(Operation::SceneSave, outcome)
                .elapsed(started.elapsed()).operation_id(op).bodies(doc.bodies().len() as u64));
        })
    }

    fn write_and_archive(
        &mut self, doc: &Document, path: &Path, version_name: &str, started: Instant, op: u64,
    ) -> std::io::Result<Option<String>> {
        let path = document_save::destination(path)?;
        let expected = if self.path.as_deref() == Some(path.as_path())
            || self.path.as_deref().and_then(|p| fs::canonicalize(p).ok()).as_ref() == Some(&path)
        {
            if self.recovered {
                return Err(document_save::conflict());
            }
            self.revision.clone()
        } else {
            // The user deliberately selected a different name in Save As.
            SceneRevision::at(&path)?
        };
        let _writer = document_save::lock(&path)?;
        document_save::verify_scene(&path, expected.as_ref())?;
        let mut bytes = Vec::new();
        cad_io::encode(doc, &mut bytes)?;
        document_save::verify_scene(&path, expected.as_ref())?;
        recovery::replace_file(&path, &bytes)?;
        self.diagnostics.record(Event::new(Operation::SceneSave, Outcome::Ok)
            .elapsed(started.elapsed()).operation_id(op).bytes(bytes.len() as u64).bodies(doc.bodies().len() as u64));
        // After replacement, never treat an unreadable revision as permission to overwrite.
        self.revision = SceneRevision::after_save(&path, &bytes).ok();
        self.saved = SceneState::capture(doc);
        self.recovered = false;
        self.autosave_at = None;
        self.autosave_status = AutosaveStatus::Clean;
        self.discard_backup();
        let _ = self.recent.record(&path);
        let started = Instant::now();
        let archived = crate::versions::save_bytes(&path, &bytes, version_name, true);
        self.diagnostics.record(Event::new(Operation::VersionWrite, if archived.is_ok() { Outcome::Ok } else { Outcome::Error })
            .elapsed(started.elapsed()).operation_id(op));
        let warning = archived.err().map(|_| "Couldn't keep a History version.".to_string());
        self.path = Some(path);
        Ok(warning)
    }

    fn write_export(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        recovery::write_export(path, bytes, self.path.as_deref())
    }

    fn export_path(&self, title: &str, kind: &str, extensions: &[&str]) -> Option<PathBuf> {
        let path = rfd::FileDialog::new()
            .set_title(title)
            .set_directory(self.start())
            .set_file_name(format!("{}.{}", self.stem(), extensions[0]))
            .add_filter(kind, extensions)
            .save_file()?;
        Some(with_extension(path, extensions[0]))
    }

    pub fn export_usdz(
        &self,
        doc: &Document,
        kernel: &OcctKernel,
        selection: &[cad_model::BodyId],
    ) -> Option<String> {
        let path = self.export_path("Export USDZ for iPhone AR", "USDZ model", &["usdz"])?;
        Some(
            match crate::ar_export::export(doc, selection, kernel, &path) {
                Ok(count) => format!(
                    "Exported {count} {} at actual size to {}",
                    if count == 1 { "body" } else { "bodies" },
                    path.display()
                ),
                Err(error) => format!("USDZ export failed: {error}"),
            },
        )
    }

    pub fn print_path(&self) -> Option<PathBuf> {
        self.export_path("Save sliced G-code", "G-code", &["gcode"])
    }

    /// Binary STL of visible bodies, read back and checked against the kernel.
    pub fn export_stl(&self, doc: &Document, kernel: &OcctKernel) -> Option<String> {
        let (bytes, check, kernel_volume) = match prepare_visible_stl(doc, kernel) {
            Ok(result) => result,
            Err(error) => return Some(format!("STL export failed: {error}")),
        };
        let path = self.export_path("Export visible bodies as STL", "STL mesh", &["stl"])?;
        Some(match self.write_export(&path, &bytes) {
            Ok(()) => {
                format!(
                "Exported {} ({} triangles, closed, volume {:.3} mm³ vs {:.3} mm³ in the model)",
                path.display(), check.triangles, check.volume, kernel_volume
            )
            }
            Err(error) => format!("STL export failed: {error}"),
        })
    }

    /// Every shown body as its own object in a 3MF file.
    pub fn export_3mf(&self, doc: &Document, kernel: &OcctKernel) -> Option<String> {
        let file = match prepare_visible_3mf(doc, kernel) {
            Ok(file) => file,
            Err(error) => return Some(format!("3MF export failed: {error}")),
        };
        let path = self.export_path("Export 3MF for 3D printing", "3MF", &["3mf"])?;
        Some(match self.write_export(&path, &file.bytes) {
            Ok(()) => format!(
                "Exported {} ({} part{}, {} triangles, in mm)",
                path.display(),
                file.objects,
                if file.objects == 1 { "" } else { "s" },
                file.triangles
            ),
            Err(error) => format!("3MF export failed: {error}"),
        })
    }

    /// CSV names for the visible bodies, for labelling separately printed parts.
    pub fn export_manifest(&self, doc: &Document) -> Option<String> {
        let mut bytes = Vec::new();
        if let Err(error) = cad_io::write_body_manifest(&mut bytes, doc) {
            return Some(format!("Manifest export failed: {error}"));
        }
        let path = self.export_path("Export body name manifest", "CSV manifest", &["csv"])?;
        Some(match self.write_export(&path, &bytes) {
            Ok(()) => format!("Exported body name manifest to {}", path.display()),
            Err(error) => format!("Manifest export failed: {error}"),
        })
    }

    /// One CSV row per body (hidden ones too), with a TOTAL row.
    pub fn export_parts_report(&self, doc: &Document, kernel: &OcctKernel) -> Option<String> {
        let rows = match parts_report_rows(doc, kernel) {
            Ok(rows) => rows,
            Err(error) => return Some(format!("Parts report failed: {error}")),
        };
        let text = cad_io::write_parts_report(&rows);
        let path = self.export_path("Export Parts Report", "CSV spreadsheet", &["csv"])?;
        Some(match self.write_export(&path, text.as_bytes()) {
            Ok(()) => format!(
                "Exported a parts report ({} part{}) to {}",
                rows.len(),
                if rows.len() == 1 { "" } else { "s" },
                path.display()
            ),
            Err(error) => format!("Parts report failed: {error}"),
        })
    }

    /// Choose STL meshes for the shared import path.
    pub fn choose_stl(&self) -> Option<Vec<PathBuf>> {
        rfd::FileDialog::new()
            .set_title("Import STL")
            .set_directory(self.start())
            .add_filter("STL mesh", &["stl", "STL"])
            .pick_files()
    }

    /// Ask for an OBJ's units before adding its mesh to the scene.
    pub fn import_obj(&self, doc: &mut Document, camera: &mut crate::camera::Camera) -> Option<String> {
        let path = rfd::FileDialog::new()
            .set_title("Import OBJ mesh")
            .set_directory(self.start())
            .add_filter("OBJ mesh", &["obj", "OBJ"])
            .pick_file()?;
        let choice = rfd::MessageDialog::new()
            .set_title("Choose OBJ units")
            .set_description("OBJ has no reliable unit declaration. Choose the units for its coordinates before adding it to the scene.")
            .set_buttons(rfd::MessageButtons::YesNoCancelCustom(
                "Millimetres".into(), "Inches".into(), "Cancel".into(),
            ))
            .show();
        let units = match choice {
            rfd::MessageDialogResult::Custom(ref value) if value == "Millimetres" => crate::mesh_import::ObjUnits::Millimetres,
            rfd::MessageDialogResult::Custom(ref value) if value == "Inches" => crate::mesh_import::ObjUnits::Inches,
            _ => return Some("OBJ import cancelled.".into()),
        };
        Some(match crate::mesh_import::load_obj(&path, units) {
            Ok(body) => {
                let (low, high) = body.bounds();
                *camera = crate::camera::Camera {
                    focus: Some((std::array::from_fn(|i| (low[i] + high[i]) * 0.5), (0..3).map(|i| high[i] - low[i]).fold(1., f64::max) * 0.7)),
                    ..Default::default()
                };
                doc.add(body);
                format!("Imported OBJ in {}", if units == crate::mesh_import::ObjUnits::Inches { "inches converted to mm" } else { "mm" })
            }
            Err(error) => format!("Couldn't import OBJ: {error}"),
        })
    }

    /// Add every solid of a chosen STEP file as a body, as one undo step.
    pub fn import_step(&self, doc: &mut Document, kernel: &OcctKernel) -> Option<String> {
        let path = rfd::FileDialog::new()
            .set_title("Import a STEP part")
            .set_directory(self.start())
            .add_filter("STEP", &["step", "stp", "STEP", "STP"])
            .pick_file()?;
        let started = Instant::now();
        let result = kernel.import_step(&path);
        self.diagnostics.record(Event::new(Operation::StepImport, if result.is_ok() { Outcome::Ok } else { Outcome::Error })
            .elapsed(started.elapsed()).operation_id(self.diagnostics.next_operation_id()));
        Some(match result {
            Ok(bodies) => {
                let count = bodies.len();
                doc.add_all(bodies);
                format!(
                    "Imported {count} bod{} from {}",
                    if count == 1 { "y" } else { "ies" },
                    path.display()
                )
            }
            Err(error) => format!("STEP import failed: {error}"),
        })
    }

    /// A KiCad board, in 3D: the board with its holes and a block per part,
    /// centred on the origin. Its file is kept with the scene.
    pub fn import_kicad(&self, doc: &mut Document, kernel: &OcctKernel) -> Option<String> {
        let path = rfd::FileDialog::new()
            .set_title("Import a KiCad board")
            .set_directory(self.start())
            .add_filter("KiCad board", &["kicad_pcb"])
            .pick_file()?;
        let name = path
            .file_name()
            .map_or("board".into(), |n| n.to_string_lossy().to_string());
        Some(
            match cad_io::read_text_limited(&path, MAX_KICAD_BYTES)
                .and_then(|text| crate::board::import(doc, kernel, &text, &name))
            {
                Ok(message) => message,
                Err(error) => format!("KiCad import failed: {error}"),
            },
        )
    }

    /// The scene's board, as a `.kicad_pcb` file for KiCad.
    pub fn export_kicad(&self, doc: &Document) -> Option<String> {
        let Some(text) = crate::board::export_text(doc) else {
            return Some(
                "This scene has no circuit board. Import one first (File → Import KiCad Board…)."
                    .into(),
            );
        };
        let path = self.export_path("Export KiCad board", "KiCad board", &["kicad_pcb"])?;
        Some(match self.write_export(&path, text.as_bytes()) {
            Ok(()) => format!("Exported the board to {}", path.display()),
            Err(error) => format!("KiCad export failed: {error}"),
        })
    }

    /// Export the closed profiles belonging to the selected sketch curve as 1:1 SVG.
    pub fn export_sketch_svg(&self, doc: &Document, selected_curve: Option<usize>) -> Option<String> {
        let Some(index) = selected_curve else { return Some("Select a curve in the sketch first, then choose Export sketch as SVG.".into()); };
        let Some(sketch) = doc.curve_sketch(index) else { return Some("That sketch curve is no longer available. Select it again.".into()); };
        let curves: Vec<_> = doc.sketches().into_iter().find(|(id, _)| *id == sketch)
            .map(|(_, indices)| indices.into_iter().filter_map(|i| doc.curves().get(i).copied()).collect()).unwrap_or_default();
        let Some(selected) = doc.curves().get(index).copied() else { return Some("That sketch curve is no longer available. Select it again.".into()); };
        let profiles = cad_model::closed_loops(&curves);
        let Some(profile) = profiles.into_iter().find(|profile| profile.curves.iter().any(|curve| *curve == selected || curve.reversed() == selected)) else {
            return Some("The selected curve is not part of a closed sketch profile.".into());
        };
        let (svg, summary) = match cad_io::write_profile_svg(&[profile.curves], profile.normal) {
            Ok(result) => result,
            Err(error) => return Some(error),
        };
        let name = doc.sketch_info(sketch).name;
        let path = rfd::FileDialog::new().set_title("Export sketch as SVG")
            .set_directory(self.start()).set_file_name(format!("{name}.svg"))
            .add_filter("SVG drawing", &["svg"]).save_file()?;
        let path = with_extension(path, "svg");
        Some(match self.write_export(&path, svg.as_bytes()) {
            Ok(()) => format!("Exported {} closed profile{} at 1:1, {} × {} mm, to {}", summary.paths,
                if summary.paths == 1 { "" } else { "s" }, round3(summary.width), round3(summary.height), path.display()),
            Err(error) => format!("SVG export failed: {error}"),
        })
    }

    /// Export the sketch containing the currently selected curve as a 1:1 SVG.
    pub fn export_sketch_outline_svg(&self, doc: &Document, selected_curve: Option<usize>) -> Option<String> {
        let Some(index) = selected_curve else {
            return Some("Select a curve in the sketch to export its outline as SVG.".into());
        };
        let Some(id) = doc.curve_sketch(index) else {
            return Some("The selected sketch curve is no longer available.".into());
        };
        let Some((_, members)) = doc.sketches().into_iter().find(|(sketch, _)| *sketch == id) else {
            return Some("The selected sketch is empty.".into());
        };
        let curves: Vec<Curve> = members.into_iter().filter_map(|i| doc.curves().get(i).copied()).collect();
        let name = doc.sketch_info(id).name;
        let svg = match cad_io::write_sketch_svg(&curves, &name) {
            Ok(svg) => svg,
            Err(error) => return Some(format!("SVG export failed: {error}")),
        };
        let path = self.export_path("Export sketch outline as SVG", "SVG drawing", &["svg"])?;
        Some(match self.write_export(&path, svg.as_bytes()) {
            Ok(()) => format!("Exported the sketch outline at 1:1 in millimetres to {}", path.display()),
            Err(error) => format!("SVG export failed: {error}"),
        })
    }

    /// A DXF drawing as one sketch on the ground (XY) plane, in millimetres.
    pub fn import_dxf(&mut self, _doc: &mut Document) -> Option<String> {
        let path = rfd::FileDialog::new()
            .set_title("Import a DXF drawing as a sketch")
            .set_directory(self.start())
            .add_filter("DXF", &["dxf", "DXF"])
            .pick_file()?;
        let text = match cad_io::read_text_limited(&path, MAX_DXF_BYTES) {
            Ok(text) => text,
            Err(error) => return Some(format!("DXF import failed: {error}")),
        };
        let scale = match cad_io::read_dxf(&text).ok().and_then(|read| read.unit_hint.map(|hint| (hint, read.scale))) {
            Some((hint, scale)) if scale != 1. => {
                let choice = rfd::MessageDialog::new()
                    .set_title("DXF unit hint")
                    .set_description(format!("This drawing declares {}. Scale it by ×{} to millimetres? Choose No to keep its coordinates as millimetres.", hint.label(), scale))
                    .set_buttons(rfd::MessageButtons::YesNo)
                    .show();
                if choice != rfd::MessageDialogResult::Yes { Some(1.) } else { None }
            }
            _ => None,
        };
        match cad_io::read_dxf_with_scale(&text, scale) {
            Ok(read) => {
                self.dxf_choice = Some(DxfChoice { text, path, layers: read.layers, selected: 0, scale });
                None
            }
            Err(error) => Some(format!("DXF import failed: {error}")),
        }
    }

    /// Import spreadsheet X,Y coordinates as small circular sketch markers on XY.
    pub fn import_xy_csv(&self, doc: &mut Document) -> Option<String> {
        let path = rfd::FileDialog::new()
            .set_title("Import X,Y coordinates as a sketch")
            .set_directory(self.start())
            .add_filter("CSV coordinates", &["csv", "CSV"])
            .pick_file()?;
        let result = cad_io::read_text_limited(&path, cad_io::MAX_XY_CSV_BYTES as u64)
            .and_then(|text| cad_io::read_xy_csv(&text));
        Some(match result {
            Ok(points) => {
                let count = points.len();
                let curves = points.into_iter().map(|centre| Curve::Circle {
                    centre,
                    normal: [0., 0., 1.],
                    radius: 0.5,
                }).collect();
                match doc.sketch(curves) {
                    Ok(()) => format!("Imported {count} coordinate marker{} from {} (1 mm diameter)", if count == 1 { "" } else { "s" }, path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into())),
                    Err(error) => format!("CSV import failed: {error}"),
                }
            }
            Err(error) => format!("CSV import failed: {error}"),
        })
    }

    /// A simple SVG as one sketch on the ground (XY) plane, in millimetres.
    pub fn import_svg(&self, doc: &mut Document) -> Option<String> {
        let path = rfd::FileDialog::new()
            .set_title("Import an SVG as a sketch")
            .set_directory(self.start())
            .add_filter("SVG", &["svg", "SVG"])
            .pick_file()?;
        Some(import_svg_text(
            doc,
            &cad_io::read_text_limited(&path, MAX_SVG_BYTES),
            &path,
        ))
    }

    /// Show the compact layer picker and import the selected layer when confirmed.
    pub(crate) fn show_dxf_layer_picker(&mut self, ctx: &egui::Context, doc: &mut Document) -> Option<String> {
        let choice = self.dxf_choice.as_mut()?;
        let mut result = None;
        let mut close = false;
        let mut open = true;
        egui::Window::new("Import DXF layer")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("Choose which layer becomes an editable sketch.");
                egui::ComboBox::from_id_source("dxf-import-layer")
                    .selected_text(choice.layers.get(choice.selected).map_or("(none)", String::as_str))
                    .show_ui(ui, |ui| {
                        for (index, layer) in choice.layers.iter().enumerate() {
                            ui.selectable_value(&mut choice.selected, index, layer);
                        }
                    });
                ui.horizontal(|ui| {
                    if ui.button("Import layer").clicked() {
                        let layer = choice.layers.get(choice.selected).cloned().unwrap_or_else(|| "0".into());
                        result = Some(import_dxf_layer_text(doc, &choice.text, &choice.path, &layer, choice.scale));
                        close = true;
                    }
                    if ui.button("Cancel").clicked() { close = true; }
                });
            });
        if !open { close = true; }
        if close { self.dxf_choice = None; }
        result
    }

    /// Export the exact outline and return any edges that need highlighting.
    pub fn export_face(
        &self,
        doc: &Document,
        kernel: &OcctKernel,
        selected: Option<(cad_model::BodyId, cad_model::FaceId)>,
        format: FaceExport,
    ) -> (Option<String>, Vec<Vec<cad_model::Point>>) {
        let (pick_face, curved_face, drawing) = match format {
            FaceExport::Dxf => (
                "Click a flat face first (Face selection, key 3), then Export face as DXF.",
                "That face is curved. A DXF drawing needs a flat face; pick one of those.",
                "A DXF of lines, arcs and circles",
            ),
            FaceExport::DrillTemplate => (
                "Select one flat face first (Face selection, key 3).",
                "That face is curved. Select a flat face for the drill template.",
                "This drill template",
            ),
            FaceExport::HoleCoordinatesCsv => (
                "Select one flat face first (Face selection, key 3).",
                "That face is curved. Select a flat face for hole coordinates.",
                "This hole coordinate CSV",
            ),
        };
        let Some((id, face)) = selected else {
            return (Some(pick_face.into()), Vec::new());
        };
        let Some(index) = doc.index_of(id) else {
            return (None, Vec::new());
        };
        let body = &doc.bodies()[index];
        let evaluated = kernel.evaluate(body);
        let Ok(evaluated) = evaluated.as_ref() else {
            return (
                Some("This body can't be built, so it can't be exported.".into()),
                Vec::new(),
            );
        };
        let Some(plane) = evaluated.mesh.planes.get(face.0).copied().flatten() else {
            return (Some(curved_face.into()), Vec::new());
        };
        let boundary = match evaluated.solid().and_then(|s| s.face_boundary(face.0)) {
            Ok(boundary) => boundary,
            Err(error) => return (Some(format!("Couldn't read the face: {error}")), Vec::new()),
        };
        let Some(loops) = boundary.exact_loops() else {
            let bad = boundary.unsupported();
            let mut kinds: Vec<&str> = bad.iter().map(|(_, kind, _)| *kind).collect();
            kinds.dedup();
            // Draw each bad edge along its real shape (the kernel's sampled edge).
            let near = |a: cad_model::Point, b: cad_model::Point| {
                (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt() < 1e-6
            };
            let paths = bad
                .iter()
                .map(|(_, _, [start, middle, end])| {
                    evaluated
                        .edges
                        .iter()
                        .find(|e| {
                            let (a, b) = (e.points[0], e.points[e.points.len() - 1]);
                            ((near(a, *start) && near(b, *end))
                                || (near(a, *end) && near(b, *start)))
                                && e.points.iter().any(|p| {
                                    (0..3)
                                        .map(|i| (p[i] - middle[i]).powi(2))
                                        .sum::<f64>()
                                        .sqrt()
                                        < 0.5
                                })
                        })
                        .map_or_else(|| vec![*start, *middle, *end], |e| e.points.clone())
                })
                .collect();
            return (
                Some(format!(
                    "Not exported: {} edge{} of this face {} {} (shown in red). {drawing} can't hold {} exactly, so no file was written.",
                    bad.len(),
                    if bad.len() == 1 { "" } else { "s" },
                    if bad.len() == 1 { "is a" } else { "are" },
                    kinds
                        .iter()
                        .map(|k| if bad.len() == 1 { (*k).to_string() } else { format!("{k}s") })
                        .collect::<Vec<_>>()
                        .join(" / "),
                    if bad.len() == 1 { "it" } else { "them" },
                )),
                paths,
            );
        };
        let name = doc.body_info(id).name;
        if let FaceExport::DrillTemplate = format {
            let title = format!("{name} · Face {}", face.0 + 1);
            let svg = match cad_io::write_drill_template_svg(&loops, plane.normal, &title) {
                Ok(svg) => svg,
                Err(error) => return (Some(error), Vec::new()),
            };
            let Some(path) = rfd::FileDialog::new()
                .set_title("Save drill template (SVG)")
                .set_directory(self.start())
                .set_file_name(format!("{name} drill template.svg"))
                .add_filter("SVG drawing", &["svg"])
                .save_file()
            else {
                return (None, Vec::new());
            };
            let path = with_extension(path, "svg");
            let message = match fs::write(&path, svg) {
                Ok(()) => format!(
                    "Saved the drill template to {}. Print on A4 at 100%.",
                    path.display()
                ),
                Err(error) => format!("Couldn't save the drill template: {error}"),
            };
            return (Some(message), Vec::new());
        }
        if let FaceExport::HoleCoordinatesCsv = format {
            let csv = match cad_io::write_hole_coordinates_csv(&loops, plane.normal) {
                Ok(csv) => csv,
                Err(error) => return (Some(error), Vec::new()),
            };
            let Some(path) = rfd::FileDialog::new()
                .set_title("Export hole coordinates (CSV)")
                .set_directory(self.start())
                .set_file_name(format!("{name} hole coordinates.csv"))
                .add_filter("CSV", &["csv"])
                .save_file()
            else { return (None, Vec::new()); };
            let path = with_extension(path, "csv");
            let message = match self.write_export(&path, csv.as_bytes()) {
                Ok(()) => format!("Exported hole coordinates to {}", path.display()),
                Err(error) => format!("Hole coordinate CSV export failed: {error}"),
            };
            return (Some(message), Vec::new());
        }
        let Some(path) = rfd::FileDialog::new()
            .set_title("Export face as DXF")
            .set_directory(self.start())
            .set_file_name(format!("{name} face.dxf"))
            .add_filter("DXF drawing", &["dxf"])
            .save_file()
        else {
            return (None, Vec::new());
        };
        let path = with_extension(path, "dxf");
        let (text, s) = cad_io::write_face_dxf(&loops, plane.normal);
        let message = match self.write_export(&path, text.as_bytes()) {
            Ok(()) => format!(
                "Exported the face, {} × {} mm with {} hole{} ({} lines, {} arcs, {} circles), to {}",
                round3(s.width),
                round3(s.height),
                s.holes,
                if s.holes == 1 { "" } else { "s" },
                s.lines,
                s.arcs,
                s.circles,
                path.display()
            ),
            Err(error) => format!("DXF export failed: {error}"),
        };
        (Some(message), Vec::new())
    }

    /// Exact STEP solids of the visible bodies, for other CAD programs.
    pub fn export_step(&self, doc: &Document, kernel: &OcctKernel) -> Option<String> {
        let (solids, skipped) = match visible_step_solids(doc) {
            Ok(selection) => selection,
            Err(message) => return Some(message.into()),
        };
        let path = self.export_path("Export STEP for other CAD apps", "STEP", &["step", "stp"])?;
        Some(match kernel.write_step(solids, &path) {
            Ok(count) => {
                let mut message = format!(
                    "Exported {count} CAD solid{} to {}",
                    if count == 1 { "" } else { "s" },
                    path.display()
                );
                if skipped != 0 {
                    message.push_str(&format!(
                        ". Skipped {skipped} STL {} (STEP exports CAD solids only).",
                        if skipped == 1 { "mesh" } else { "meshes" }
                    ));
                }
                message
            }
            Err(error) => format!("STEP export failed: {error}"),
        })
    }
}

fn visible_export_bodies(doc: &Document) -> impl Iterator<Item = (BodyId, &Body)> {
    doc.ids()
        .zip(doc.bodies())
        .filter(|(id, _)| doc.is_body_shown(*id))
}

fn visible_step_solids(doc: &Document) -> Result<(Vec<&Body>, usize), &'static str> {
    let mut solids = Vec::new();
    let mut skipped = 0;
    for (_, body) in visible_export_bodies(doc) {
        if body.is_mesh() {
            skipped += 1;
        } else {
            // Pass every non-mesh body to the STEP writer. An invalid CAD
            // solid must still stop the export instead of being dropped.
            solids.push(body);
        }
    }
    if solids.is_empty() {
        Err("Nothing to export: no visible CAD solids. STEP cannot include imported STL meshes.")
    } else {
        Ok((solids, skipped))
    }
}

fn visible_export_volume(doc: &Document, kernel: &OcctKernel) -> Result<f64, String> {
    let mut total = 0.;
    let mut count = 0;
    for (id, body) in visible_export_bodies(doc) {
        let evaluated = kernel.evaluate(body);
        let solid = evaluated
            .as_ref()
            .as_ref()
            .map_err(|error| format!("{}: {error}", doc.body_info(id).name))?;
        total += solid.facts.volume;
        count += 1;
    }
    if count == 0 {
        Err("Show at least one body to export.".into())
    } else {
        Ok(total)
    }
}

/// Measure every body, shown or hidden. Surface area is the sum of the
/// triangles of the display mesh, so curved faces are a close estimate.
fn parts_report_rows(doc: &Document, kernel: &OcctKernel) -> Result<Vec<cad_io::PartRow>, String> {
    let mut rows = Vec::new();
    for (id, body) in doc.ids().zip(doc.bodies()) {
        let info = doc.body_info(id);
        let evaluated = kernel.evaluate(body);
        let solid = evaluated
            .as_ref()
            .as_ref()
            .map_err(|error| format!("{}: {error}", info.name))?;
        let mesh = &solid.mesh.mesh;
        let surface_mm2: f64 = mesh
            .triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| mesh.vertices[i]);
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let cross = [
                    u[1] * v[2] - u[2] * v[1],
                    u[2] * v[0] - u[0] * v[2],
                    u[0] * v[1] - u[1] * v[0],
                ];
                0.5 * (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt()
            })
            .sum();
        let (low, high) = (solid.facts.lower, solid.facts.upper);
        let layer = doc
            .layers()
            .get(info.layer)
            .or_else(|| doc.layers().first())
            .map_or(String::new(), |l| l.name.clone());
        rows.push(cad_io::PartRow {
            name: info.name,
            layer,
            width_mm: (high[0] - low[0]).max(0.),
            depth_mm: (high[1] - low[1]).max(0.),
            height_mm: (high[2] - low[2]).max(0.),
            volume_mm3: solid.facts.volume,
            surface_mm2,
            hidden: !doc.is_body_shown(id),
        });
    }
    Ok(rows)
}

pub(crate) fn prepare_visible_stl(
    doc: &Document,
    kernel: &OcctKernel,
) -> Result<(Vec<u8>, cad_io::StlCheck, f64), String> {
    let volume = visible_export_volume(doc, kernel)?;
    let visible: Vec<_> = visible_export_bodies(doc).collect();
    let mut set = Document::from_bodies(visible.iter().map(|(_, body)| (*body).clone()).collect());
    for (i, &(source_id, _)) in visible.iter().enumerate() {
        let id = set.id_at(i).expect("one ID per exported body");
        let mut info = set.body_info(id);
        info.name = doc.body_info(source_id).name;
        set.set_body_info(id, info);
        set.set_texture(id, doc.texture(source_id).cloned());
    }
    let (bytes, check) = cad_io::prepare_stl_checked(&set, kernel).map_err(|error| match error {
        cad_io::StlPrepareError::CombinedSurface if visible.len() > 1 => {
            // An imported mesh cannot be unioned with other CAD bodies.
            if visible.iter().any(|(_, body)| body.is_mesh()) {
                "The visible bodies cannot be exported as one closed STL. Use File → Export 3MF to keep the bodies separate.".to_owned()
            } else {
                format!("{error} Use File → Export 3MF to keep the bodies separate.")
            }
        }
        error => error.to_string(),
    })?;
    Ok((bytes, check, volume))
}

fn prepare_visible_3mf(doc: &Document, kernel: &OcctKernel) -> Result<cad_io::ThreeMf, String> {
    visible_export_volume(doc, kernel)?;
    cad_io::write_3mf(doc, kernel)
}

/// Add the extension when the name typed in the dialog has none.
fn with_extension(path: PathBuf, extension: &str) -> PathBuf {
    if path.extension().is_some() {
        path
    } else {
        path.with_extension(extension)
    }
}

/// A length to the micrometre, without trailing zeros.
fn round3(v: f64) -> String {
    let text = format!("{v:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Add the curves of a DXF file's text as one sketch; the message says what came in.
#[cfg(test)]
fn import_dxf_text(
    doc: &mut Document,
    text: &Result<String, String>,
    path: &std::path::Path,
) -> String {
    import_dxf_text_with_scale(doc, text, path, None)
}

#[cfg(test)]
fn import_dxf_text_with_scale(
    doc: &mut Document,
    text: &Result<String, String>,
    path: &std::path::Path,
    scale_override: Option<f64>,
) -> String {
    let read = text
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|t| cad_io::read_dxf_with_scale(t, scale_override));
    let read = match read {
        Ok(read) => read,
        Err(e) => return format!("DXF import failed: {e}"),
    };
    import_dxf_read(doc, read, path)
}

fn import_dxf_layer_text(doc: &mut Document, text: &str, path: &Path, layer: &str, scale: Option<f64>) -> String {
    match cad_io::read_dxf_layer_with_scale(text, layer, scale) {
        Ok(read) => import_dxf_read(doc, read, path),
        Err(error) => format!("DXF import failed: {error}"),
    }
}

fn import_dxf_read(doc: &mut Document, read: cad_io::DxfImport, path: &Path) -> String {
    let closed = cad_model::closed_loops(&read.curves).len();
    let count = read.curves.len();
    if let Err(e) = doc.sketch(read.curves) {
        return format!("DXF import failed: {e}");
    }
    let mut message = format!(
        "Imported {count} curve{} ({closed} closed shape{}) from {}",
        if count == 1 { "" } else { "s" },
        if closed == 1 { "" } else { "s" },
        path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into()
        ),
    );
    if read.scale != 1. {
        message += &format!(", scaled ×{} to mm", read.scale);
    }
    if !read.skipped.is_empty() {
        let skipped: Vec<String> = read
            .skipped
            .iter()
            .map(|(k, n)| format!("{n} {k}"))
            .collect();
        message += &format!("; skipped {}", skipped.join(", "));
    }
    message
}

/// Add the shapes of an SVG file's text as one sketch; the message says what came in.
fn import_svg_text(
    doc: &mut Document,
    text: &Result<String, String>,
    path: &std::path::Path,
) -> String {
    let read = text
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|t| cad_io::read_svg(t));
    let read = match read {
        Ok(read) => read,
        Err(e) => return format!("SVG import failed: {e}"),
    };
    let closed = cad_model::closed_loops(&read.curves).len();
    let count = read.curves.len();
    let note = read.skipped_note();
    if let Err(e) = doc.sketch(read.curves) {
        return format!("SVG import failed: {e}");
    }
    let mut message = format!(
        "Imported {count} curve{} ({closed} closed shape{}) from {}",
        if count == 1 { "" } else { "s" },
        if closed == 1 { "" } else { "s" },
        path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into()
        ),
    );
    if !note.is_empty() {
        message += &format!("; {note}");
    }
    message
}

#[cfg(test)]
mod dxf_import_tests {
    use super::*;

    #[test]
    fn opening_a_template_makes_an_untitled_copy_without_changing_the_file() {
        let dir = std::env::temp_dir().join(format!("template-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("template.cadscene");
        let mut template = Document::default();
        template.add(Body::new([0.; 3], [5.; 3]).unwrap());
        template.set_params(vec![
            "template | Test plate | A test template".into(),
            "value width 50".into(),
            "ui width 2 10 1 mm 5 | Width".into(),
        ]);
        let mut bytes = Vec::new();
        cad_io::encode(&template, &mut bytes).unwrap();
        fs::write(&path, &bytes).unwrap();

        let original_bytes = fs::read(&path).unwrap();
        let mut doc = Document::default();
        let mut files = Files::new(None, dir.clone(), &doc);
        files.root = dir.join("app-data");
        let (opened, status) = files.open_copy(&mut doc, &path);

        assert!(opened, "{status:?}");
        assert_eq!(files.path, None);
        assert!(files.unsaved(&doc));
        assert_eq!(crate::params::Params::read(&doc).values, [("width".into(), 50.)]);
        assert_eq!(fs::read(&path).unwrap(), original_bytes);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_mesh_exports_exclude_hidden_and_hidden_layer_bodies() {
        let body = Body::new([0.; 3], [2., 3., 4.]).unwrap();
        // If included, coincident copies make one combined STL fail its edge check.
        let mut doc = Document::from_bodies(vec![body; 3]);
        let ids: Vec<_> = doc.ids().collect();
        let layer = doc.add_layer("Alternatives");
        doc.layer_mut(layer).unwrap().visible = false;
        for (id, hidden_layer) in [(ids[1], false), (ids[2], true)] {
            let mut info = doc.body_info(id);
            if hidden_layer {
                info.layer = layer;
            } else {
                info.visible = false;
            }
            doc.set_body_info(id, info);
        }
        let kernel = crate::test_engine::kernel();
        let (_, mesh, volume) = prepare_visible_stl(&doc, &kernel).unwrap();
        assert_eq!(mesh.triangles, 12);
        assert!((mesh.volume - 24.).abs() < 1e-8 && (volume - 24.).abs() < 1e-8);
        assert_eq!(prepare_visible_3mf(&doc, &kernel).unwrap().objects, 1);

        let mut hidden = doc.body_info(ids[0]);
        hidden.visible = false;
        doc.set_body_info(ids[0], hidden);
        assert!(prepare_visible_stl(&doc, &kernel).unwrap_err().contains("Show at least one"));
        assert!(prepare_visible_3mf(&doc, &kernel).unwrap_err().contains("Show at least one"));
    }

    fn open_triangle() -> Body {
        Body::imported_mesh([[[10., 0., 0.], [11., 0., 0.], [10., 1., 0.]]]).unwrap()
    }

    #[test]
    fn file_step_exports_solids_and_counts_only_visible_meshes_as_skipped() {
        let solid = Body::new([0.; 3], [2., 3., 4.]).unwrap();
        let mut doc = Document::from_bodies(vec![solid.clone(), open_triangle(), open_triangle()]);
        let hidden_mesh_id = doc.id_at(2).unwrap();
        let mut hidden_mesh = doc.body_info(hidden_mesh_id);
        hidden_mesh.visible = false;
        doc.set_body_info(hidden_mesh_id, hidden_mesh);

        let (solids, skipped) = visible_step_solids(&doc).unwrap();
        assert_eq!(solids, [&solid]);
        assert_eq!(skipped, 1);

        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("mixed.step");
        let kernel = crate::test_engine::kernel();
        assert_eq!(kernel.write_step(solids, &path).unwrap(), 1);
        assert_eq!(kernel.import_step(&path).unwrap().len(), 1);
        assert!(visible_step_solids(&Document::from_bodies(vec![open_triangle()]))
            .unwrap_err()
            .contains("no visible CAD solids"));
    }

    #[test]
    fn file_print_exports_name_invalid_mesh_and_work_when_it_is_hidden() {
        let solid = Body::new([0.; 3], [2., 3., 4.]).unwrap();
        let mut doc = Document::from_bodies(vec![solid, open_triangle()]);
        let id = doc.id_at(1).unwrap();
        let mut item = doc.body_info(id);
        item.name = "Open cover".into();
        doc.set_body_info(id, item.clone());
        let kernel = crate::test_engine::kernel();
        for message in [
            prepare_visible_stl(&doc, &kernel).unwrap_err(),
            prepare_visible_3mf(&doc, &kernel).unwrap_err(),
        ] {
            assert!(message.contains("Open cover") && message.contains("hide it"), "{message}");
            assert!(message.contains("mesh editor") && !message.contains("Union"), "{message}");
        }
        item.visible = false;
        doc.set_body_info(id, item);
        assert_eq!(prepare_visible_stl(&doc, &kernel).unwrap().1.triangles, 12);
        assert_eq!(prepare_visible_3mf(&doc, &kernel).unwrap().objects, 1);
    }

    #[test]
    fn file_combined_stl_surface_failure_offers_separate_bodies_in_3mf() {
        let solid = Body::new([0.; 3], [2., 3., 4.]).unwrap();
        let doc = Document::from_bodies(vec![solid; 2]);
        let kernel = crate::test_engine::kernel();
        let message = prepare_visible_stl(&doc, &kernel).unwrap_err();
        assert!(message.contains("Export 3MF") && message.contains("separate"), "{message}");
        assert_eq!(prepare_visible_3mf(&doc, &kernel).unwrap().objects, 2);
    }

    #[test]
    fn an_over_budget_mesh_scene_cannot_replace_the_last_good_save() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Scene.cadscene");
        let original = Document::from_bodies(vec![Body::new([0.; 3], [2.; 3]).unwrap()]);
        let mut files = Files::new(None, scratch.path().to_owned(), &original);
        files.root = scratch.path().join("app-data");
        files.recent = Recent::new(&files.root);
        files.save_to(&original, &path, "Saved").unwrap();
        let last_good = fs::read(&path).unwrap();

        let oversized = Document::from_bodies(vec![crate::mesh_budget_fixture(); 6]);
        let error = files.save_to(&oversized, &path, "Saved").unwrap_err();
        assert!(error.to_string().contains("500,000 STL triangles"));
        assert_eq!(fs::read(&path).unwrap(), last_good);
        assert_eq!(cad_io::read_scene(&path).unwrap().bodies(), original.bodies());
        assert!(files.unsaved(&oversized));
    }

    #[test]
    fn electronics_recovery_notifies_once_and_keeps_the_copy() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let doc = Document::default();
        let mut files = Files::new(None, scratch.path().to_owned(), &doc);
        files.root = scratch.path().join("app-data");
        let bytes = cad_sch::encode(&cad_sch::Schematic::default());
        let path = files.preserve_electronics("cassch", bytes.as_bytes()).unwrap();
        assert_eq!(files.take_electronics_recovery_notice().as_deref(), path.parent());
        assert!(files.take_electronics_recovery_notice().is_none());
        assert_eq!(fs::read_to_string(path).unwrap(), bytes);
    }

    fn files_for_autosave(root: &Path, doc: &Document) -> Files {
        let mut files = Files::new(None, root.to_owned(), doc);
        files.root = root.to_owned();
        files.recent = Recent::new(root);
        files
    }

    #[test]
    fn autosave_status_reports_clean_pending_and_last_success() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let mut doc = Document::default();
        let mut files = files_for_autosave(scratch.path(), &doc);
        let now = Instant::now();
        let due = now + AUTOSAVE_INTERVAL;

        assert!(matches!(files.autosave_status(), AutosaveStatus::Clean));
        assert_eq!(files.autosave(&doc, false, now), (None, None));
        doc.add(Body::new([0.; 3], [2.; 3]).unwrap());

        assert_eq!(files.autosave(&doc, files.unsaved(&doc), now), (Some(due), None));
        assert!(matches!(files.autosave_status(), AutosaveStatus::Pending));
        assert_eq!(files.autosave(&doc, true, now + (AUTOSAVE_INTERVAL - Duration::from_secs(1))), (Some(due), None));
        assert!(files.backup.is_none());

        assert_eq!(files.autosave(&doc, true, due), (Some(due + AUTOSAVE_INTERVAL), None));
        assert!(matches!(files.autosave_status(), AutosaveStatus::Saved { at } if *at == due));
        assert_eq!(files.backup.as_ref().unwrap().load().unwrap().bodies(), doc.bodies());
        assert!(files.unsaved(&doc), "a recovery copy is not a manual save");
    }

    #[test]
    fn failed_autosave_keeps_previous_copy_and_timestamp_until_successful_retry() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let mut doc = Document::default();
        let mut files = files_for_autosave(scratch.path(), &doc);
        let now = Instant::now();
        let first_due = now + AUTOSAVE_INTERVAL;
        let failed_due = first_due + AUTOSAVE_INTERVAL;
        let retry_due = failed_due + AUTOSAVE_INTERVAL;
        doc.add(Body::new([0.; 3], [2.; 3]).unwrap());
        files.autosave(&doc, true, now);
        assert_eq!(files.autosave(&doc, true, first_due).1, None);
        let path = files.backup.as_ref().unwrap().path.clone();
        let saved_bytes = fs::read(&path).unwrap();

        let original_perms = fs::metadata(&path).unwrap().permissions();
        let mut readonly = original_perms.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&path, readonly).unwrap();
        doc.add(Body::new([4., 0., 0.], [2.; 3]).unwrap());
        let (deadline, error) = files.autosave(&doc, true, failed_due);
        fs::set_permissions(&path, original_perms).unwrap();

        assert_eq!(deadline, Some(retry_due));
        assert!(error.is_some());
        assert_eq!(fs::read(&path).unwrap(), saved_bytes);
        assert!(matches!(files.autosave_status(), AutosaveStatus::Failed { last_success: Some(at), .. } if *at == first_due));
        assert_eq!(files.autosave(&doc, true, failed_due + (AUTOSAVE_INTERVAL - Duration::from_secs(1))).1, None);
        assert!(matches!(files.autosave_status(), AutosaveStatus::Failed { last_success: Some(at), .. } if *at == first_due));
        assert_eq!(files.autosave(&doc, true, retry_due), (Some(retry_due + AUTOSAVE_INTERVAL), None));
        assert!(matches!(files.autosave_status(), AutosaveStatus::Saved { at } if *at == retry_due));
        assert_ne!(fs::read(&path).unwrap(), saved_bytes);
        assert_eq!(cad_io::read_scene(&path).unwrap().bodies(), doc.bodies());
    }

    #[test]
    fn undo_to_the_saved_scene_resets_autosave_status_and_schedule() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let mut doc = Document::default();
        let mut files = files_for_autosave(scratch.path(), &doc);
        let now = Instant::now();
        let due = now + AUTOSAVE_INTERVAL;
        doc.add(Body::new([0.; 3], [2.; 3]).unwrap());
        files.autosave(&doc, true, now);
        files.autosave(&doc, true, due);
        let path = files.backup.as_ref().unwrap().path.clone();

        assert!(doc.undo());
        assert!(!files.unsaved(&doc));
        assert_eq!(files.autosave(&doc, false, due), (None, None));
        assert!(matches!(files.autosave_status(), AutosaveStatus::Clean));
        assert!(!path.exists());

        assert!(doc.redo());
        let next_edit = due + std::time::Duration::from_secs(1);
        assert_eq!(files.autosave(&doc, files.unsaved(&doc), next_edit), (Some(next_edit + AUTOSAVE_INTERVAL), None));
        assert!(matches!(files.autosave_status(), AutosaveStatus::Pending));
    }

    #[test]
    fn open_autosave_lists_autosaves_apart_and_picks_the_chosen_one() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let doc = Document::default();
        let files = files_for_autosave(scratch.path(), &doc);
        let backup_doc = Document::from_bodies(vec![Body::new([0.; 3], [3.; 3]).unwrap()]);
        let source = scratch.path().join("Film developer.cadscene");
        let named = Backup::write(scratch.path(), None, Some(&source), &backup_doc).unwrap();
        let untitled = Backup::write(scratch.path(), None, None, &backup_doc).unwrap();
        let (named_path, untitled_path) = (named.path.clone(), untitled.path.clone());
        drop(named);
        drop(untitled);
        let autosaves = files.autosaves();
        assert_eq!(autosaves.len(), 2);
        assert!(autosaves.iter().any(|(p, label)| *p == named_path && label.starts_with("Film developer.cadscene · ")));
        assert!(autosaves.iter().any(|(_, label)| label.starts_with("Untitled · ")));
        // Autosaves never show up as recent files.
        assert!(files.recent().iter().all(|p| *p != named_path && *p != untitled_path));
        for path in [&named_path, &untitled_path] {
            let queue = RecoveryQueue::open_at(&files, path);
            assert_eq!(queue.selected_path(), Some(path.as_path()));
        }
    }

    #[test]
    fn later_dismisses_all_prompts_and_recovery_reopens_both_copies() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let mut doc = Document::default();
        let mut files = files_for_autosave(scratch.path(), &doc);
        let backup_doc = Document::from_bodies(vec![Body::new([0.; 3], [3.; 3]).unwrap()]);
        let named_source = scratch.path().join("Door button.cadscene");
        let named = Backup::write(scratch.path(), None, Some(&named_source), &backup_doc).unwrap();
        let untitled = Backup::write(scratch.path(), None, None, &backup_doc).unwrap();
        let kept = [named.path.clone(), untitled.path.clone()]
            .map(|path| (fs::read(&path).unwrap(), path));
        drop(named);
        drop(untitled);

        let mut queue = RecoveryQueue::open(&files);
        assert_eq!(queue.candidates.len(), 2);
        assert!(!queue.act(recovery::Choice::Later, &mut files, &mut doc).unwrap());
        assert!(queue.is_empty(), "Later must dismiss all startup prompts");
        assert!(doc.bodies().is_empty());

        let reopened = RecoveryQueue::open(&files);
        assert_eq!(reopened.candidates.len(), 2);
        assert!(reopened.candidates.iter().any(|backup| backup.source.as_ref() == Some(&named_source)));
        assert!(reopened.candidates.iter().any(|backup| backup.source.is_none()));
        for (before, path) in kept {
            assert_eq!(fs::read(path).unwrap(), before);
        }
    }

    #[test]
    fn recovery_list_excludes_this_windows_live_backup_without_deleting_it() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let mut doc = Document::default();
        let mut files = files_for_autosave(scratch.path(), &doc);
        let now = Instant::now();
        let old = Backup::write(scratch.path(), None, None, &doc).unwrap();
        let old_path = old.path.clone();
        drop(old);
        doc.add(Body::new([0.; 3], [2.; 3]).unwrap());
        files.autosave(&doc, true, now);
        assert_eq!(files.autosave(&doc, true, now + AUTOSAVE_INTERVAL).1, None);
        let live = &files.backup.as_ref().unwrap().path;

        let queue = RecoveryQueue::open(&files);
        assert_eq!(queue.candidates.len(), 1);
        assert_eq!(queue.candidates[0].path, old_path);
        assert!(live.is_file());
    }

    #[test]
    fn recovery_refuses_to_replace_a_dirty_scene_and_keeps_the_copy() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let mut doc = Document::default();
        let mut files = files_for_autosave(scratch.path(), &doc);
        let saved = Document::from_bodies(vec![Body::new([0.; 3], [2.; 3]).unwrap()]);
        let backup = Backup::write(scratch.path(), None, None, &saved).unwrap();
        let path = backup.path.clone();
        let bytes = fs::read(&path).unwrap();
        drop(backup);
        doc.add(Body::new([10., 0., 0.], [7.; 3]).unwrap());
        let current = doc.bodies().to_vec();

        let mut queue = RecoveryQueue::open(&files);
        assert!(queue.act(recovery::Choice::Recover, &mut files, &mut doc).is_err());
        assert_eq!(doc.bodies(), current);
        assert!(doc.can_undo());
        assert!(files.unsaved(&doc));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(queue.candidates.len(), 1);
    }

    #[test]
    fn recovery_refreshes_a_stale_discard_without_touching_the_newer_copy() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let mut doc = Document::default();
        let mut files = files_for_autosave(scratch.path(), &doc);
        let older = Document::from_bodies(vec![Body::new([0.; 3], [2.; 3]).unwrap()]);
        let original = Backup::write(scratch.path(), None, None, &older).unwrap();
        let path = original.path.clone();
        drop(original);
        let mut queue = RecoveryQueue::open(&files);

        let candidate = Backup::candidates(scratch.path()).remove(0);
        let newer = Document::from_bodies(vec![Body::new([1., 0., 0.], [5.; 3]).unwrap()]);
        let updated = Backup::write(scratch.path(), Some(&candidate), None, &newer).unwrap();
        let newer_bytes = fs::read(&path).unwrap();
        drop(updated);
        drop(candidate);

        assert!(queue.act(recovery::Choice::Discard, &mut files, &mut doc).is_err());
        assert_eq!(fs::read(&path).unwrap(), newer_bytes);
        assert!(doc.bodies().is_empty());
        assert_eq!(queue.candidates.len(), 1);
        assert!(queue.act(recovery::Choice::Recover, &mut files, &mut doc).unwrap());
        assert_eq!(doc.bodies(), newer.bodies());
        assert_eq!(fs::read(path).unwrap(), newer_bytes);
    }

    #[test]
    fn stale_editor_keeps_its_edits_without_overwriting_a_newer_save() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Shared.cadscene");
        let original = Document::default();
        let mut first = Files::new(None, scratch.path().to_owned(), &original);
        first.root = scratch.path().join("first");
        first.recent = Recent::new(&first.root);
        first.save_to(&original, &path, "Saved").unwrap();
        let mut other = Files::new(None, scratch.path().to_owned(), &original);
        other.root = scratch.path().join("other");
        other.recent = Recent::new(&other.root);
        other.path = first.path.clone();
        other.revision = first.revision.clone();

        let mut newest = Document::default();
        newest.add(Body::new([0.; 3], [7.; 3]).unwrap());
        first.save_to(&newest, &path, "Saved").unwrap();
        let committed = fs::read(&path).unwrap();
        let archive = crate::versions::list(&path).remove(0);
        assert_eq!(committed, fs::read(&archive.path).unwrap());

        let mut stale = Document::default();
        stale.add(Body::new([0.; 3], [6.; 3]).unwrap());
        assert_eq!(
            other.save_to(&stale, &path, "Saved").unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists,
        );
        assert!(other.unsaved(&stale));
        assert_eq!(fs::read(&path).unwrap(), committed);

        assert!(other.save_on_quit(&stale).unwrap().unwrap().contains("kept a backup"));
        assert_eq!(other.backup.as_ref().unwrap().load().unwrap().bodies(), stale.bodies());
        let copy = scratch.path().join("Separate copy.cadscene");
        other.save_to(&stale, &copy, "Saved").unwrap();
        assert!(!other.unsaved(&stale));
        assert_eq!(cad_io::read_scene(&copy).unwrap().bodies(), stale.bodies());
        assert_eq!(fs::read(&path).unwrap(), committed);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn two_scene_editors_save_after_xattr_and_preserve_the_stale_edit_in_a_copy() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let shared = scratch.path().join("Shared.cadscene");
        let copy = scratch.path().join("Second editor.cadscene");
        let original = Document::from_bodies(vec![Body::new([0.; 3], [3.; 3]).unwrap()]);
        let mut original_bytes = Vec::new();
        cad_io::encode(&original, &mut original_bytes).unwrap();
        fs::write(&shared, &original_bytes).unwrap();

        let mut first_doc = Document::default();
        let mut second_doc = Document::default();
        let mut first = files_for_autosave(&scratch.path().join("first"), &first_doc);
        let mut second = files_for_autosave(&scratch.path().join("second"), &second_doc);
        let (opened, message) = first.open_path(&mut first_doc, shared.clone());
        assert!(opened, "{message:?}");
        let (opened, message) = second.open_path(&mut second_doc, shared.clone());
        assert!(opened, "{message:?}");
        assert_eq!(first_doc.bodies(), original.bodies());
        assert_eq!(second_doc.bodies(), original.bodies());
        assert!(!first.unsaved(&first_doc) && !second.unsaved(&second_doc));

        let output = std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "local.plonk.files-revision-test", "metadata only"])
            .arg(&shared)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(fs::read(&shared).unwrap(), original_bytes);

        first_doc.add(Body::new([10., 0., 0.], [4., 5., 6.]).unwrap());
        first.save_to(&first_doc, &shared, "Saved").unwrap();
        assert!(!first.unsaved(&first_doc));
        let first_bytes = fs::read(&shared).unwrap();
        assert_ne!(first_bytes, original_bytes);

        second_doc.add(Body::new([0., 10., 0.], [7., 8., 9.]).unwrap());
        assert_eq!(
            second.save_to(&second_doc, &shared, "Saved").unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists,
        );
        assert!(second.unsaved(&second_doc));
        assert_eq!(fs::read(&shared).unwrap(), first_bytes);

        second.save_to(&second_doc, &copy, "Saved").unwrap();
        assert!(!second.unsaved(&second_doc));
        assert_eq!(fs::read(&shared).unwrap(), first_bytes);
        let reopened_first = cad_io::read_scene(&shared).unwrap();
        let reopened_second = cad_io::read_scene(&copy).unwrap();
        assert_eq!(reopened_first.bodies(), first_doc.bodies());
        assert_eq!(reopened_second.bodies(), second_doc.bodies());
        assert_ne!(reopened_first.bodies(), reopened_second.bodies());
    }

    #[test]
    fn same_document_lock_excludes_another_writer() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Shared.cadscene");
        let writer = document_save::lock(&path).unwrap();
        assert_eq!(document_save::lock(&path).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        drop(writer);
        assert!(document_save::lock(&path).is_ok());
    }

    #[test]
    fn a_schematic_alone_is_saved_inside_the_scene_on_close() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Circuit box.cadscene");
        let mut doc = Document::default();
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        fs::write(&path, bytes).unwrap();
        let mut files = Files::new(None, scratch.path().to_owned(), &doc);
        files.root = scratch.path().join("app-data");
        files.path = Some(fs::canonicalize(&path).unwrap());
        files.revision = SceneRevision::at(&path).unwrap();
        assert!(!files.unsaved(&doc));

        doc.set_schematic(vec!["cassch 1".into(), "symbol R_0805 R1 0 0 10k".into()]);
        assert!(files.unsaved(&doc), "a schematic edit shows as an unsaved scene change");
        assert!(files.save_on_quit(&doc).unwrap().is_some());
        let reopened = cad_io::decode(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(reopened.schematic(), doc.schematic());
        assert!(!scratch.path().join("Circuit box.cassch").exists(), "no second file");
    }

    #[test]
    fn board_metadata_alone_is_saved_on_close() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Board.cadscene");
        let mut doc = Document::default();
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        fs::write(&path, bytes).unwrap();
        let mut files = Files::new(None, scratch.path().to_owned(), &doc);
        files.root = scratch.path().join("app-data");
        files.path = Some(fs::canonicalize(&path).unwrap());
        files.revision = SceneRevision::at(&path).unwrap();
        assert!(!files.unsaved(&doc));

        let board = cad_pcb::Pcb::rectangle(40., 30.);
        doc.set_pcb(cad_pcb::kicad::write(&board).lines().map(str::to_owned).collect());
        assert!(doc.bodies().is_empty());
        assert!(files.unsaved(&doc));
        assert!(files.save_on_quit(&doc).unwrap().is_some());
        let reopened = cad_io::decode(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(reopened.pcb(), doc.pcb());
    }

    #[test]
    fn quitting_saves_to_the_file_or_keeps_a_backup() {
        let dir = std::env::temp_dir().join(format!("cascade-quit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let scene = dir.join("Box.cadscene");
        let mut doc = Document::default();
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        fs::write(&scene, &bytes).unwrap();
        // Never touch the real app data: its backups feed the Recover prompt
        // and its recent list is the File menu's. So no path in `new`.
        let mut files = Files::new(None, dir.clone(), &doc);
        files.root = dir.join("app-data");
        files.path = Some(fs::canonicalize(&scene).unwrap());
        files.revision = SceneRevision::at(&scene).unwrap();
        assert_eq!(files.save_on_quit(&doc).unwrap(), None, "nothing to save");
        doc.add(cad_model::Body::new([0.; 3], [5.; 3]).unwrap());
        assert!(files.save_on_quit(&doc).unwrap().unwrap().contains("on quit"));
        let saved = cad_io::decode(&fs::read_to_string(&scene).unwrap()).unwrap();
        assert_eq!(saved.bodies().len(), 1);
        assert!(!files.unsaved(&doc));
        let scene = fs::canonicalize(&scene).unwrap();
        assert_eq!(crate::versions::list(&scene)[0].name, "Saved on quit");

        // Untitled: a backup that Recover will offer.
        let mut untitled = Files::new(None, dir.clone(), &Document::default());
        untitled.root = dir.join("app-data");
        assert!(untitled.save_on_quit(&doc).unwrap().unwrap().contains("Recover"));
        assert_eq!(untitled.recovery_candidates().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_close_only_reports_recovery_if_it_wrote_a_copy() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let not_a_folder = scratch.path().join("file");
        fs::write(&not_a_folder, b"untouched").unwrap();
        let mut doc = Document::default();
        let mut files = Files::new(None, scratch.path().to_owned(), &doc);
        files.path = Some(not_a_folder.join("Part.cadscene"));
        files.root = not_a_folder.clone();
        doc.add(cad_model::Body::new([0.; 3], [5.; 3]).unwrap());
        let error = files.save_on_quit(&doc).unwrap_err();
        assert!(error.contains("or make a recovery copy"), "{error}");
        assert!(files.unsaved(&doc));
        assert!(files.recovery_candidates().is_empty());
        assert_eq!(fs::read(&not_a_folder).unwrap(), b"untouched");
        files.root = scratch.path().join("recovery");
        let result = files.save_on_quit(&doc).unwrap().unwrap();
        assert!(result.contains("kept a backup"), "{result}");
        assert_eq!(files.recovery_candidates()[0].load().unwrap().bodies(), doc.bodies());
    }

    #[test]
    fn an_svg_becomes_one_sketch_and_junk_is_refused() {
        let mut doc = Document::default();
        let text = Ok(r#"<svg width="50mm" height="50mm" viewBox="0 0 50 50"><rect width="10" height="10"/><rect width="5" height="5" transform="rotate(10)"/></svg>"#.to_string());
        let message = import_svg_text(&mut doc, &text, std::path::Path::new("logo.svg"));
        assert!(message.starts_with("Imported 4 curves (1 closed shape) from logo.svg"), "{message}");
        assert!(message.contains("skipped 1 shape with rotation"), "{message}");
        let bad = import_svg_text(&mut doc, &Ok("junk".into()), std::path::Path::new("x.svg"));
        assert!(bad.starts_with("SVG import failed"), "{bad}");
    }

    #[test]
    fn the_plate_dxf_becomes_one_sketch_with_five_shapes() {
        let mut doc = Document::default();
        let text = Ok(include_str!("../../../docs/face-dxf/mounting-plate-top.dxf").to_string());
        let message = import_dxf_text(&mut doc, &text, std::path::Path::new("plate.dxf"));
        assert!(message.contains("8 curves (5 closed shapes)"), "{message}");
        assert_eq!(cad_model::closed_loops(&doc.visible_curves()).len(), 5);
        let bad = import_dxf_text(&mut doc, &Ok("junk".into()), std::path::Path::new("x.dxf"));
        assert!(bad.starts_with("DXF import failed"), "{bad}");
    }

    #[test]
    fn chosen_dxf_layer_imports_only_its_geometry_and_layer_zero_is_safe() {
        let text = "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nCUT\n10\n1\n20\n2\n11\n4\n21\n6\n0\nCIRCLE\n8\nNOTES\n10\n20\n20\n30\n40\n5\n0\nENDSEC\n0\nEOF\n";
        let mut doc = Document::default();
        let message = import_dxf_layer_text(&mut doc, text, Path::new("panel.dxf"), "CUT", None);
        assert!(message.contains("Imported 1 curve"), "{message}");
        assert_eq!(doc.visible_curves(), vec![Curve::Line { a: [1., 2., 0.], b: [4., 6., 0.] }]);

        let unnamed = "0\nSECTION\n2\nENTITIES\n0\nLINE\n10\n0\n20\n0\n11\n3\n21\n4\n0\nENDSEC\n0\nEOF\n";
        let message = import_dxf_layer_text(&mut doc, unnamed, Path::new("plain.dxf"), "0", None);
        assert!(message.contains("Imported 1 curve"), "{message}");
        assert_eq!(doc.visible_curves().len(), 2);
    }

    #[test]
    fn exporting_to_the_open_scene_or_its_alias_is_refused() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let mut doc = Document::default();
        let mut files = files_for_autosave(&scratch.path().join("data"), &doc);
        let scene = scratch.path().join("Part.cadscene");
        doc.add(Body::new([0.; 3], [3.; 3]).unwrap());
        files.save_to(&doc, &scene, "Saved").unwrap();
        let saved = fs::read(&scene).unwrap();

        let link = scratch.path().join("Link.stl");
        std::os::unix::fs::symlink(&scene, &link).unwrap();
        for destination in [&scene, &link] {
            let error = files.write_export(destination, b"solid stl").unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        }
        assert_eq!(fs::read(&scene).unwrap(), saved);
        assert_eq!(cad_io::read_scene(&scene).unwrap().bodies(), doc.bodies());
    }
}
