//! Scene backups and the recent-file list live in the user's application data.
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub const AUTOSAVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);
const SOURCE_PREFIX: &str = "# Plonk autosave source ";
/// What autosaves from before the app was renamed start with.
const OLD_SOURCE_PREFIX: &str = "# CasCADe autosave source ";
const MAX_RECENT: usize = 10;

pub fn application_data() -> PathBuf {
    let home = std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from);
    #[cfg(target_os = "macos")]
    return home.join("Library/Application Support/Plonk");
    #[cfg(not(target_os = "macos"))]
    std::env::var_os("XDG_DATA_HOME")
        .map_or_else(|| home.join(".local/share"), PathBuf::from)
        .join("Plonk")
}

/// The app used to be called CasCADe. The first time Plonk runs, copy the old
/// data folder (autosaves, recent files, window size, printer calibration)
/// so nothing is lost. The old folder is left as it was.
pub fn carry_over_old_data() {
    let new = application_data();
    let old = new.with_file_name("CasCADe");
    if new.exists() || !old.is_dir() {
        return;
    }
    if let Err(error) = copy_folder(&old, &new) {
        eprintln!("Couldn't copy settings from {}: {error}", old.display());
    }
}

fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn unique_name() -> String {
    use std::time::UNIX_EPOCH;
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}-{time}", std::process::id())
}

/// Protect the last usable file if a process is interrupted during a write.
fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().expect("app support file has a parent");
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".{}.tmp", unique_name()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

// Keep normal UTF-8 paths readable in recent.txt, while preserving literal delimiters.
fn encode_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('%', "%25")
        .replace('\n', "%0A")
        .replace('\r', "%0D")
}

fn decode_path(path: &str) -> PathBuf {
    PathBuf::from(
        path.replace("%0A", "\n")
            .replace("%0D", "\r")
            .replace("%25", "%"),
    )
}

pub struct Recent {
    path: PathBuf,
    list: Vec<PathBuf>,
}

impl Recent {
    pub fn new(root: &Path) -> Self {
        let path = root.join("recent.txt");
        let list = fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.is_empty())
            .take(MAX_RECENT)
            .map(decode_path)
            .collect();
        Self { path, list }
    }

    pub fn list(&self) -> &[PathBuf] {
        &self.list
    }

    pub fn record(&mut self, path: &Path) -> io::Result<()> {
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let mut next = self.list.clone();
        next.retain(|old| *old != path);
        next.insert(0, path);
        next.truncate(MAX_RECENT);
        self.store(next)
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.store(Vec::new())
    }

    fn store(&mut self, next: Vec<PathBuf>) -> io::Result<()> {
        let lines = next
            .iter()
            .map(|path| encode_path(path))
            .collect::<Vec<_>>()
            .join("\n");
        atomic_write(&self.path, lines.as_bytes())?;
        self.list = next;
        Ok(())
    }
}

#[derive(Clone)]
pub struct Backup {
    pub path: PathBuf,
    pub source: Option<PathBuf>,
    modified: SystemTime,
}

impl Backup {
    pub fn write(
        root: &Path,
        existing: Option<&Self>,
        source: Option<&Path>,
        doc: &cad_model::Document,
    ) -> io::Result<Self> {
        let mut scene = Vec::new();
        cad_io::encode(doc, &mut scene)?;
        let stem = source
            .and_then(Path::file_stem)
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled");
        let safe_stem: String = stem
            .chars()
            .take(40)
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = match existing {
            Some(backup) => backup.path.clone(),
            None => root
                .join("autosave")
                .join(format!("{safe_stem}-{}.cadscene", unique_name())),
        };
        if let Some(source) = source {
            // Place source metadata after the version header so ordinary readers ignore it.
            if let Some(header) = scene.iter().position(|&byte| byte == b'\n') {
                let metadata = format!("{SOURCE_PREFIX}{}\n", encode_path(source));
                scene.splice(header + 1..header + 1, metadata.bytes());
            }
        }
        atomic_write(&path, &scene)?;
        Ok(Self {
            path,
            source: source.map(Path::to_owned),
            modified: SystemTime::now(),
        })
    }

    pub fn load(&self) -> Result<cad_model::Document, String> {
        fs::read_to_string(&self.path)
            .map_err(|e| e.to_string())
            .and_then(|s| cad_io::decode(&s))
    }

    pub fn discard(&self) -> io::Result<()> {
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub fn candidates(root: &Path) -> Vec<Self> {
        let Ok(entries) = fs::read_dir(root.join("autosave")) else {
            return Vec::new();
        };
        let mut backups: Vec<_> = entries
            .flatten()
            .filter_map(|entry| {
                use std::io::BufRead as _;
                let path = entry.path();
                if path.extension()?.to_str()? != "cadscene" {
                    return None;
                }
                let modified = entry.metadata().ok()?.modified().ok()?;
                let mut lines = io::BufReader::new(fs::File::open(&path).ok()?).lines();
                if !lines.next()?.ok()?.starts_with("cadscene ") {
                    return None;
                }
                let source = lines
                    .next()
                    .and_then(Result::ok)
                    .and_then(|line| {
                        line.strip_prefix(SOURCE_PREFIX)
                            .or_else(|| line.strip_prefix(OLD_SOURCE_PREFIX))
                            .map(decode_path)
                    });
                if let Some(saved) = source
                    .as_ref()
                    .and_then(|path| fs::metadata(path).ok())
                    .and_then(|metadata| metadata.modified().ok())
                {
                    if modified <= saved {
                        return None;
                    }
                }
                Some(Self {
                    path,
                    source,
                    modified,
                })
            })
            .collect();
        backups.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
        backups
    }

    pub fn title(&self) -> String {
        self.source
            .as_ref()
            .and_then(|path| path.file_name())
            .map_or_else(
                || "Untitled".to_owned(),
                |filename| filename.to_string_lossy().into_owned(),
            )
    }
}

pub enum Choice {
    Recover,
    Discard,
}

pub fn prompt(ctx: &egui::Context, candidate: &Backup, error: Option<&str>) -> Option<Choice> {
    let mut choice = None;
    egui::Window::new("Recover unsaved work?")
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.set_min_width(300.);
            ui.label(candidate.title());
            ui.weak("Plonk found an autosave from a previous session.");
            if let Some(error) = error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
            ui.horizontal(|ui| {
                if ui.button("Recover").clicked() {
                    choice = Some(Choice::Recover);
                }
                if ui.button("Discard").clicked() {
                    choice = Some(Choice::Discard);
                }
            });
        });
    choice
}

#[cfg(test)]
mod tests {
    #[test]
    fn old_settings_are_copied_folders_and_all() {
        let root = std::env::temp_dir().join(format!("plonk-carry-{}", std::process::id()));
        let (old, new) = (root.join("CasCADe"), root.join("Plonk"));
        fs::create_dir_all(old.join("autosave")).unwrap();
        fs::write(old.join("window.txt"), "1 2 3 4 0\n").unwrap();
        fs::write(old.join("autosave/a.cadscene"), "cadscene 18 mm\n").unwrap();
        copy_folder(&old, &new).unwrap();
        assert_eq!(fs::read_to_string(new.join("window.txt")).unwrap(), "1 2 3 4 0\n");
        assert!(new.join("autosave/a.cadscene").is_file());
        assert!(old.join("window.txt").is_file(), "the old folder stays");
        let _ = fs::remove_dir_all(root);
    }

    use super::*;

    #[test]
    fn recent_list_keeps_ten_and_moves_reopened_file_to_front() {
        let root = std::env::temp_dir().join(unique_name());
        let mut recent = Recent::new(&root);
        for index in 0..12 {
            recent
                .record(&root.join(format!("{index}.cadscene")))
                .unwrap();
        }
        let chosen = root.join("3.cadscene");
        recent.record(&chosen).unwrap();
        let mut loaded = Recent::new(&root);
        assert_eq!(loaded.list()[0], chosen);
        assert_eq!(loaded.list().len(), 10);
        loaded.clear().unwrap();
        assert!(Recent::new(&root).list().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovery_preserves_named_and_untitled_scenes() {
        let root = std::env::temp_dir().join(unique_name());
        let original = root.join("project.cadscene");
        atomic_write(&original, b"cadscene 1 mm\n").unwrap();
        let mut doc = cad_model::Document::default();
        doc.add(cad_model::Body::new([0.; 3], [3., 4., 5.]).unwrap());
        // Distinguish the source timestamp even on filesystems with a coarse clock.
        fs::File::open(&original)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
        let named = Backup::write(&root, None, Some(&original), &doc).unwrap();
        let untitled = Backup::write(&root, None, None, &doc).unwrap();
        let candidates = Backup::candidates(&root);
        assert_eq!(candidates.len(), 2);
        assert_eq!(
            candidates
                .iter()
                .find(|b| b.path == named.path)
                .unwrap()
                .source,
            Some(original)
        );
        assert_eq!(untitled.load().unwrap().bodies(), doc.bodies());
        assert_eq!(named.load().unwrap().bodies(), doc.bodies());
        named.discard().unwrap();
        assert_eq!(Backup::candidates(&root).len(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
