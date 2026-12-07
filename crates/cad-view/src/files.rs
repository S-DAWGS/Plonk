//! Open, save and export through the standard macOS file dialogs.
use crate::diagnostics::{Diagnostics, Event, Operation, Outcome};
use crate::document_save::{self, Revision};
use crate::recovery::{self, Backup, Recent, AUTOSAVE_INTERVAL};
use cad_model::{Body, BodyId, Curve, Document, ItemInfo, Layer, Workplane};
use cad_occt::OcctKernel;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

const MAX_DXF_BYTES: u64 = 16 * 1024 * 1024;
const MAX_KICAD_BYTES: u64 = 32 * 1024 * 1024;

pub struct Files {
    /// The scene file being edited, once it has one.
    pub path: Option<PathBuf>,
    /// Where dialogs start when there is no file yet.
    folder: PathBuf,
    saved: SceneState,
    revision: Option<Revision>,
    diagnostics: Diagnostics,
    recovered: bool,
    root: PathBuf,
    recent: Recent,
    backup: Option<Backup>,
    autosave_at: Option<Instant>,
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
    pub fn new(opened: Option<(PathBuf, Revision)>, folder: PathBuf, doc: &Document) -> Self {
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

    pub fn recover(&mut self, doc: &mut Document, backup: Backup) -> Result<(), String> {
        let restored = backup.load()?;
        self.path = backup.source.clone();
        self.revision = None;
        self.backup = Some(backup);
        self.autosave_at = None;
        self.recovered = true;
        *doc = restored;
        Ok(())
    }

    pub fn autosave(&mut self, doc: &Document, dirty: bool, now: Instant) -> (Option<Instant>, Option<String>) {
        if !dirty {
            self.autosave_at = None;
            self.discard_backup();
            return (None, None);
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
                (self.autosave_at, None)
            }
            Err(error) => (self.autosave_at, Some(format!("Autosave failed: {error}"))),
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
        let loaded = document_save::open(&path, cad_io::read_scene);
        self.diagnostics.record(Event::new(Operation::SceneOpen, if loaded.is_ok() { Outcome::Ok } else { Outcome::Error })
            .elapsed(started.elapsed()).operation_id(self.diagnostics.next_operation_id()));
        match loaded {
            Ok((opened, revision)) => {
                *doc = opened;
                self.revision = Some(revision);
                self.saved = SceneState::capture(doc);
                self.recovered = false;
                self.autosave_at = None;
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
            Revision::at(&path)?
        };
        let _writer = document_save::lock(&path)?;
        document_save::verify(&path, expected.as_ref())?;
        let mut bytes = Vec::new();
        cad_io::encode(doc, &mut bytes)?;
        document_save::verify(&path, expected.as_ref())?;
        recovery::replace_file(&path, &bytes)?;
        self.diagnostics.record(Event::new(Operation::SceneSave, Outcome::Ok)
            .elapsed(started.elapsed()).operation_id(op).bytes(bytes.len() as u64).bodies(doc.bodies().len() as u64));
        // After replacement, never treat an unreadable revision as permission to overwrite.
        self.revision = Revision::at(&path).ok().flatten();
        self.saved = SceneState::capture(doc);
        self.recovered = false;
        self.autosave_at = None;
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
        Some(match fs::write(&path, bytes) {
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
        Some(match fs::write(&path, &file.bytes) {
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

    /// Choose STL meshes for the shared import path.
    pub fn choose_stl(&self) -> Option<Vec<PathBuf>> {
        rfd::FileDialog::new()
            .set_title("Import STL")
            .set_directory(self.start())
            .add_filter("STL mesh", &["stl", "STL"])
            .pick_files()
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
        Some(match std::fs::write(&path, text) {
            Ok(()) => format!("Exported the board to {}", path.display()),
            Err(error) => format!("KiCad export failed: {error}"),
        })
    }

    /// A DXF drawing as one sketch on the ground (XY) plane, in millimetres.
    pub fn import_dxf(&self, doc: &mut Document) -> Option<String> {
        let path = rfd::FileDialog::new()
            .set_title("Import a DXF drawing as a sketch")
            .set_directory(self.start())
            .add_filter("DXF", &["dxf", "DXF"])
            .pick_file()?;
        Some(import_dxf_text(
            doc,
            &cad_io::read_text_limited(&path, MAX_DXF_BYTES),
            &path,
        ))
    }

    /// The selected flat face's outline and holes as a 1:1 DXF in millimetres, read
    /// exactly from the B-rep. When an edge isn't a line, arc or circle nothing is
    /// written: the message says why and the returned paths are those edges, to
    /// highlight.
    pub fn export_face_dxf(
        &self,
        doc: &Document,
        kernel: &OcctKernel,
        selected: Option<(cad_model::BodyId, cad_model::FaceId)>,
    ) -> (Option<String>, Vec<Vec<cad_model::Point>>) {
        let Some((id, face)) = selected else {
            return (
                Some(
                    "Click a flat face first (Face selection, key 3), then Export face as DXF."
                        .into(),
                ),
                Vec::new(),
            );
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
            return (
                Some(
                    "That face is curved. A DXF drawing needs a flat face; pick one of those."
                        .into(),
                ),
                Vec::new(),
            );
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
                    "Not exported: {} edge{} of this face {} {} (shown in red). A DXF of lines, arcs and circles can't hold {} exactly, so no file was written.",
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
        let message = match std::fs::write(&path, text) {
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

fn prepare_visible_stl(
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
fn import_dxf_text(
    doc: &mut Document,
    text: &Result<String, String>,
    path: &std::path::Path,
) -> String {
    let read = text
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|t| cad_io::read_dxf(t));
    let read = match read {
        Ok(read) => read,
        Err(e) => return format!("DXF import failed: {e}"),
    };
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

#[cfg(test)]
mod dxf_import_tests {
    use super::*;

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
        let kernel = OcctKernel::default();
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
        let kernel = OcctKernel::default();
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
        let kernel = OcctKernel::default();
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
        let kernel = OcctKernel::default();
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
        files.revision = Revision::at(&path).unwrap();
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
        files.revision = Revision::at(&scene).unwrap();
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
    fn the_plate_dxf_becomes_one_sketch_with_five_shapes() {
        let mut doc = Document::default();
        let text = Ok(include_str!("../../../docs/face-dxf/mounting-plate-top.dxf").to_string());
        let message = import_dxf_text(&mut doc, &text, std::path::Path::new("plate.dxf"));
        assert!(message.contains("8 curves (5 closed shapes)"), "{message}");
        assert_eq!(cad_model::closed_loops(&doc.visible_curves()).len(), 5);
        let bad = import_dxf_text(&mut doc, &Ok("junk".into()), std::path::Path::new("x.dxf"));
        assert!(bad.starts_with("DXF import failed"), "{bad}");
    }
}
