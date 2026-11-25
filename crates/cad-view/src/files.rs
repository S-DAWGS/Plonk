//! Open, save and export through the standard macOS file dialogs.
use crate::recovery::{self, Backup, Recent, AUTOSAVE_INTERVAL};
use cad_model::{Body, Curve, Document, ItemInfo, Layer, Workplane};
use cad_occt::OcctKernel;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

pub struct Files {
    /// The scene file being edited, once it has one.
    pub path: Option<PathBuf>,
    /// Where dialogs start when there is no file yet.
    folder: PathBuf,
    saved: SceneState,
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
    pub fn new(path: Option<PathBuf>, folder: PathBuf, doc: &Document) -> Self {
        let root = recovery::application_data();
        let path = path.map(|path| fs::canonicalize(&path).unwrap_or(path));
        let mut recent = Recent::new(&root);
        if let Some(path) = &path {
            let _ = recent.record(path);
        }
        Self {
            path,
            folder,
            saved: SceneState::capture(doc),
            recovered: false,
            recent,
            root,
            backup: None,
            autosave_at: None,
        }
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
        self.backup = Some(backup);
        self.autosave_at = None;
        self.recovered = true;
        *doc = restored;
        Ok(())
    }

    pub fn autosave(&mut self, doc: &Document, now: Instant) -> (Option<Instant>, Option<String>) {
        if !self.unsaved(doc) {
            self.autosave_at = None;
            self.discard_backup();
            return (None, None);
        }
        let next = self.autosave_at.get_or_insert(now + AUTOSAVE_INTERVAL);
        if now < *next {
            return (Some(*next), None);
        }
        *next = now + AUTOSAVE_INTERVAL;
        let result = Backup::write(&self.root, self.backup.as_ref(), self.path.as_deref(), doc);
        match result {
            Ok(backup) => {
                self.backup = Some(backup);
                (self.autosave_at, None)
            }
            Err(error) => (self.autosave_at, Some(format!("Autosave failed: {error}"))),
        }
    }

    /// Quitting: keep unsaved work without asking. A scene with a file is
    /// saved to it (and kept as a version); an untitled one is kept as a
    /// backup, offered by Recover next launch. Returns what was done.
    pub fn save_on_quit(&mut self, doc: &Document) -> Option<String> {
        if !self.unsaved(doc) {
            return None;
        }
        let Some(path) = self.path.clone() else {
            let backup =
                Backup::write(&self.root, self.backup.as_ref(), self.path.as_deref(), doc);
            return Some(match backup {
                Ok(backup) => {
                    self.backup = Some(backup);
                    "Kept the untitled scene for Recover".into()
                }
                Err(error) => format!("Couldn't keep the untitled scene: {error}"),
            });
        };
        let mut bytes = Vec::new();
        let written = cad_io::encode(doc, &mut bytes).and_then(|()| fs::write(&path, &bytes));
        Some(match written {
            Ok(()) => {
                self.saved = SceneState::capture(doc);
                self.recovered = false;
                self.discard_backup();
                let _ = crate::versions::save(&path, doc, "Saved on quit", true);
                format!("Saved {} on quit", path.display())
            }
            Err(error) => {
                // The file couldn't be written: keep a backup instead.
                let _ = Backup::write(&self.root, self.backup.as_ref(), Some(&path), doc);
                format!("Couldn't save on quit ({error}); kept a backup")
            }
        })
    }

    fn discard_backup(&mut self) {
        if let Some(backup) = self.backup.take() {
            let _ = backup.discard();
        }
    }

    /// Window title: the file name, with a dot while there are unsaved changes.
    pub fn title(&self, doc: &Document) -> String {
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or("Untitled".into(), |n| n.to_string_lossy().into_owned());
        let dot = if self.unsaved(doc) { " •" } else { "" };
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

    /// Ask for a scene file and load it into `doc`. `None` when cancelled.
    pub fn open(&mut self, doc: &mut Document) -> Option<String> {
        let path = rfd::FileDialog::new()
            .set_title("Open a Plonk scene")
            .set_directory(self.start())
            .add_filter("Plonk scene", &["cadscene"])
            .pick_file()?;
        self.open_path(doc, path).1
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
        let loaded = fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| cad_io::decode(&text));
        match loaded {
            Ok(opened) => {
                *doc = opened;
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
        let mut bytes = Vec::new();
        let written = cad_io::encode(doc, &mut bytes).and_then(|()| fs::write(&path, &bytes));
        Some(match written {
            Ok(()) => {
                self.saved = SceneState::capture(doc);
                self.recovered = false;
                self.autosave_at = None;
                self.discard_backup();
                let _ = self.recent.record(&path);
                let message = format!("Saved {}", path.display());
                self.path = Some(path);
                message
            }
            Err(error) => format!("Save failed: {error}"),
        })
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

    /// Binary STL of every body, read back and checked against the kernel.
    pub fn export_stl(&self, doc: &Document, kernel: &OcctKernel) -> Option<String> {
        if doc.bodies().is_empty() {
            return Some("Nothing to export: the model is empty.".into());
        }
        let mut kernel_volume = 0.;
        for (index, body) in doc.bodies().iter().enumerate() {
            let evaluated = kernel.evaluate(body);
            match evaluated.as_ref() {
                Ok(solid) => kernel_volume += solid.facts.volume,
                Err(error) => {
                    return Some(format!("STL export failed on body {}: {error}", index + 1))
                }
            }
        }
        let (bytes, check) = match cad_io::prepare_stl(doc, kernel) {
            Ok(result) => result,
            Err(error) => return Some(format!("STL export failed: {error}")),
        };
        let path = self.export_path("Export STL for 3D printing", "STL mesh", &["stl"])?;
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
        for (index, body) in doc.bodies().iter().enumerate() {
            if let Err(error) = kernel.evaluate(body).as_ref() {
                return Some(format!("3MF export failed on body {}: {error}", index + 1));
            }
        }
        let file = match cad_io::write_3mf(doc, kernel) {
            Ok(file) => file,
            Err(error) => return Some(error),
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

    /// Add every solid of a chosen STEP file as a body, as one undo step.
    pub fn import_step(&self, doc: &mut Document, kernel: &OcctKernel) -> Option<String> {
        let path = rfd::FileDialog::new()
            .set_title("Import a STEP part")
            .set_directory(self.start())
            .add_filter("STEP", &["step", "stp", "STEP", "STP"])
            .pick_file()?;
        Some(match kernel.import_step(&path) {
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
            match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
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
            &std::fs::read_to_string(&path).map_err(|e| e.to_string()),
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
        let boundary = match evaluated.solid.face_boundary(face.0) {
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
        let shown: Vec<_> = doc
            .ids()
            .zip(doc.bodies())
            .filter(|(id, _)| doc.is_body_shown(*id))
            .map(|(_, body)| body)
            .collect();
        if shown.is_empty() {
            return Some("Nothing to export: no visible bodies.".into());
        }
        let path = self.export_path("Export STEP for other CAD apps", "STEP", &["step", "stp"])?;
        Some(match kernel.write_step(shown, &path) {
            Ok(count) => format!(
                "Exported {count} bod{} to {}",
                if count == 1 { "y" } else { "ies" },
                path.display()
            ),
            Err(error) => format!("STEP export failed: {error}"),
        })
    }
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
        files.path = Some(scene.clone());
        assert_eq!(files.save_on_quit(&doc), None, "nothing to save");
        doc.add(cad_model::Body::new([0.; 3], [5.; 3]).unwrap());
        assert!(files.save_on_quit(&doc).unwrap().contains("on quit"));
        let saved = cad_io::decode(&fs::read_to_string(&scene).unwrap()).unwrap();
        assert_eq!(saved.bodies().len(), 1);
        assert!(!files.unsaved(&doc));
        let scene = fs::canonicalize(&scene).unwrap();
        assert_eq!(crate::versions::list(&scene)[0].name, "Saved on quit");

        // Untitled: a backup that Recover will offer.
        let mut untitled = Files::new(None, dir.clone(), &Document::default());
        untitled.root = dir.join("app-data");
        assert!(untitled.save_on_quit(&doc).unwrap().contains("Recover"));
        assert_eq!(untitled.recovery_candidates().len(), 1);
        let _ = fs::remove_dir_all(&dir);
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
