//! Open, save and export through the standard macOS file dialogs.
use cad_model::Document;
use cad_occt::OcctKernel;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct Files {
    /// The scene file being edited, once it has one.
    pub path: Option<PathBuf>,
    /// Where dialogs start when there is no file yet.
    folder: PathBuf,
    /// History depth when last opened or saved, to notice unsaved changes.
    saved: usize,
}

impl Files {
    pub fn new(path: Option<PathBuf>, folder: PathBuf) -> Self {
        Self {
            path,
            folder,
            saved: 0,
        }
    }

    pub fn unsaved(&self, doc: &Document) -> bool {
        doc.history_depth() != self.saved
    }

    /// Window title: the file name, with a dot while there are unsaved changes.
    pub fn title(&self, doc: &Document) -> String {
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or("Untitled".into(), |n| n.to_string_lossy().into_owned());
        let dot = if self.unsaved(doc) { " •" } else { "" };
        format!("{name}{dot} — CasCADe")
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
        if self.unsaved(doc) {
            let discard = rfd::MessageDialog::new()
                .set_title("Discard unsaved changes?")
                .set_description(
                    "This model has changes that aren't saved. Open another file anyway?",
                )
                .set_buttons(rfd::MessageButtons::OkCancel)
                .show();
            if discard != rfd::MessageDialogResult::Ok {
                return None;
            }
        }
        let path = rfd::FileDialog::new()
            .set_title("Open a CasCADe scene")
            .set_directory(self.start())
            .add_filter("CasCADe scene", &["cadscene"])
            .pick_file()?;
        let loaded = fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| cad_io::decode(&text));
        Some(match loaded {
            Ok(opened) => {
                *doc = opened;
                self.saved = doc.history_depth();
                let message = format!("Opened {}", path.display());
                self.path = Some(path);
                message
            }
            Err(error) => format!("Couldn't open {}: {error}", path.display()),
        })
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
                    .add_filter("CasCADe scene", &["cadscene"])
                    .save_file()?,
                "cadscene",
            ),
        };
        let mut bytes = Vec::new();
        let written = cad_io::encode(doc, &mut bytes).and_then(|()| fs::write(&path, &bytes));
        Some(match written {
            Ok(()) => {
                self.saved = doc.history_depth();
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

    /// Binary STL of every body, read back and checked against the kernel.
    pub fn export_stl(&self, doc: &Document, kernel: &OcctKernel) -> Option<String> {
        if doc.bodies().is_empty() {
            return Some("Nothing to export: the model is empty.".into());
        }
        let path = self.export_path("Export STL for 3D printing", "STL mesh", &["stl"])?;
        let mut bytes = Vec::new();
        let result = cad_io::write_stl(doc, kernel, &mut bytes)
            .map_err(|e| e.to_string())
            .and_then(|_| fs::write(&path, &bytes).map_err(|e| e.to_string()))
            .and_then(|()| cad_io::read_stl(&bytes));
        Some(match result {
            Ok(triangles) => {
                let check = cad_io::check_stl(&triangles);
                let kernel_volume: f64 = doc
                    .bodies()
                    .iter()
                    .filter_map(|b| {
                        kernel
                            .evaluate(b)
                            .as_ref()
                            .as_ref()
                            .ok()
                            .map(|e| e.facts.volume)
                    })
                    .sum();
                format!(
                    "Exported {} ({} triangles, closed {}, volume {:.3} mm³ vs {:.3} mm³ in the model)",
                    path.display(),
                    check.triangles,
                    if check.closed { "yes" } else { "no" },
                    check.volume,
                    kernel_volume
                )
            }
            Err(error) => format!("STL export failed: {error}"),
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
