//! Scene backups and the recent-file list live in the user's application data.
use crate::document_save::Revision;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::SystemTime,
};

pub const AUTOSAVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);
const SOURCE_PREFIX: &str = "# Plonk autosave source ";
/// What autosaves from before the app was renamed start with.
const OLD_SOURCE_PREFIX: &str = "# CasCADe autosave source ";
const MAX_RECENT: usize = 10;

/// Tests get a folder of their own, so running them never touches the
/// real recent files, autosaves, theme or toolbar.
#[cfg(test)]
pub fn application_data() -> PathBuf {
    std::env::temp_dir().join(format!("plonk-test-data-{}", std::process::id()))
}

#[cfg(not(test))]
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
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::UNIX_EPOCH;
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    format!("{}-{time}-{count}", std::process::id())
}

/// Protect the last usable file if a process is interrupted during a write.
fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(parent_dir(path))?;
    replace_file(path, bytes)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// Replace an export only after its new contents have been written.
pub(crate) fn write_export(path: &Path, bytes: &[u8], scene: Option<&Path>) -> io::Result<()> {
    let path = crate::document_save::destination(path)?;
    if scene.is_some_and(|scene| scene == path || fs::canonicalize(scene).is_ok_and(|p| p == path)) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "That is the scene you are editing. Choose another name.",
        ));
    }
    if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_symlink()) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "The export link has no target."));
    }
    replace_file(&path, bytes)
}

pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace_with(path, |file| file.write_all(bytes))
}

fn replace_with(path: &Path, write: impl FnOnce(&mut fs::File) -> io::Result<()>) -> io::Result<()> {
    let temporary = parent_dir(path).join(format!(".{}.tmp", unique_name()));
    replace_with_temp(path, &temporary, write)
}

fn replace_with_temp(path: &Path, temporary: &Path, write: impl FnOnce(&mut fs::File) -> io::Result<()>) -> io::Result<()> {
    let permissions = match fs::metadata(path) {
        Ok(meta) if !meta.is_file() || meta.permissions().readonly() =>
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "The destination is not a writable file")),
        Ok(meta) => Some(meta.permissions()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    // Only remove a temporary file that this write actually created.
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(temporary)?;
    let result = (|| {
        let mut file = file;
        write(&mut file)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        fs::rename(temporary, path)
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

/// The system's temporary folder, as written and with links resolved
/// (/var/folders and /private/var/folders on a Mac).
fn temporary_folders() -> Vec<PathBuf> {
    let temp = std::env::temp_dir();
    let resolved = fs::canonicalize(&temp).unwrap_or_else(|_| temp.clone());
    let mut folders = vec![temp, resolved];
    folders.dedup();
    folders
}

/// Older builds let test runs record their throwaway scenes in the real
/// recent list. Anything in the temporary folder is left out, unless the
/// list itself lives there (as in tests).
fn worth_listing(path: &Path, root: &Path, temp: &[PathBuf]) -> bool {
    let scratch = |p: &Path| temp.iter().any(|t| p.starts_with(t));
    scratch(root) || !scratch(path)
}

pub struct Recent {
    path: PathBuf,
    list: Vec<PathBuf>,
}

impl Recent {
    pub fn new(root: &Path) -> Self {
        let path = root.join("recent.txt");
        // Older builds let test runs record their throwaway scenes here.
        // Skip anything in the temporary folder, unless this list lives
        // there too.
        let temp = temporary_folders();
        let list = fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.is_empty())
            .map(decode_path)
            .filter(|p| worth_listing(p, root, &temp))
            .take(MAX_RECENT)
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
    lease: Arc<Mutex<Access>>,
}

#[derive(Default)]
struct Access {
    /// Held while this window autosaves here or has recovered it.
    lease: Option<Lease>,
    /// The revision inspected when this copy was listed for recovery.
    listed_revision: Option<Revision>,
}

/// A lock on `<autosave>.lock` while a running Plonk owns that autosave, so
/// another Plonk window never offers to recover (or discard) live work. The
/// system lets go when the app quits or crashes, so a crashed session's
/// autosave is offered next time. Autosaves without a lock file (from before
/// leases) are offered as they always were.
struct Lease {
    _lock: crate::document_save::FileLock,
    path: PathBuf,
}

const ELSEWHERE: &str = "This autosave is open in another Plonk window.";

fn lock_path(backup: &Path) -> PathBuf {
    let mut name = backup.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

/// Lock files this process holds. A second lock from the same process would
/// clash with its own, and this window's autosaves are its own anyway.
fn held_here() -> MutexGuard<'static, Vec<PathBuf>> {
    static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Lease {
    /// Lock `backup` for this process: `None` if another one holds it.
    fn take(backup: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(parent_dir(backup))?;
        let path = lock_path(backup);
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(&path)?;
        let Some(lock) = crate::document_save::FileLock::try_take(file)? else {
            return Ok(None);
        };
        held_here().push(path.clone());
        Ok(Some(Self { _lock: lock, path }))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // A subprocess may have inherited the open descriptor. Release the
        // lock explicitly before removing the same-process lease record.
        let mut held = held_here();
        self._lock.release();
        held.retain(|path| *path != self.path);
    }
}

/// Another running Plonk holds `backup`. False for autosaves with no lock
/// file, a released one, or one that can't be checked: those are offered.
fn held_elsewhere(backup: &Path) -> bool {
    let path = lock_path(backup);
    if held_here().contains(&path) {
        return false;
    }
    let Ok(file) = OpenOptions::new().write(true).open(&path) else {
        return false;
    };
    matches!(crate::document_save::FileLock::try_take(file), Ok(None))
}

/// Hold the lease before checking or changing this backup. A failed check
/// must not keep a new lease and block the window that has the current copy.
fn claim(access: &Mutex<Access>, backup: &Path, check_listed: bool) -> io::Result<()> {
    let mut access = access.lock().unwrap_or_else(PoisonError::into_inner);
    let taken = if access.lease.is_some() || held_here().contains(&lock_path(backup)) {
        None
    } else {
        Some(Lease::take(backup)?.ok_or_else(|| io::Error::new(io::ErrorKind::ResourceBusy, ELSEWHERE))?)
    };
    if check_listed {
        if let Some(listed) = access.listed_revision.as_ref() {
            if Revision::at(backup)?.as_ref() != Some(listed) {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "This autosave changed or is no longer available. No recovery copy was changed.",
                ));
            }
        }
    }
    if let Some(taken) = taken {
        access.lease = Some(taken);
    }
    Ok(())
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
        let (path, access) = match existing {
            Some(backup) => (backup.path.clone(), backup.lease.clone()),
            None => (
                root.join("autosave")
                    .join(format!("{safe_stem}-{}.cadscene", unique_name())),
                Arc::default(),
            ),
        };
        // Before the file exists, so no other window ever sees it unheld.
        claim(&access, &path, false)?;
        if let Some(source) = source {
            // Place source metadata after the version header so ordinary readers ignore it.
            if let Some(header) = scene.iter().position(|&byte| byte == b'\n') {
                let metadata = format!("{SOURCE_PREFIX}{}\n", encode_path(source));
                scene.splice(header + 1..header + 1, metadata.bytes());
            }
        }
        atomic_write(&path, &scene)?;
        // The active writer now owns this copy, not the earlier listing.
        access.lock().unwrap_or_else(PoisonError::into_inner).listed_revision = None;
        Ok(Self {
            path,
            source: source.map(Path::to_owned),
            modified: SystemTime::now(),
            lease: access,
        })
    }

    /// Read the autosave, and hold it for this window from now on.
    pub fn load(&self) -> Result<cad_model::Document, String> {
        claim(&self.lease, &self.path, true).map_err(|error| error.to_string())?;
        cad_io::read_scene(&self.path)
    }

    pub fn discard(&self) -> io::Result<()> {
        // Do not just probe the lease: another process could acquire it between
        // a probe and the deletion. Hold it until after the backup is removed.
        claim(&self.lease, &self.path, true)?;
        let remove = |path: &Path| match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
        remove(&self.path)?;
        remove(&lock_path(&self.path))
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
                if path.extension()?.to_str()? != "cadscene" || held_elsewhere(&path) {
                    return None;
                }
                let listed_revision = Revision::at(&path).ok()??;
                let file = fs::File::open(&path).ok()?;
                let modified = file.metadata().ok()?.modified().ok()?;
                let mut lines = io::BufReader::new(file).lines();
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
                if Revision::at(&path).ok()?.as_ref() != Some(&listed_revision) {
                    return None;
                }
                // A newer save could belong to another window. Only the
                // owning window can decide that its backup is obsolete.
                Some(Self {
                    path,
                    source,
                    modified,
                    lease: Arc::new(Mutex::new(Access {
                        lease: None,
                        listed_revision: Some(listed_revision),
                    })),
                })
            })
            .collect();
        backups.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
        backups
    }

    fn source_saved_at_or_after_backup(&self) -> bool {
        self.source.as_ref()
            .and_then(|path| fs::metadata(path).ok())
            .and_then(|metadata| metadata.modified().ok())
            .is_some_and(|saved| saved >= self.modified)
    }

    pub fn modified(&self) -> SystemTime {
        self.modified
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

/// "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn age(at: SystemTime) -> String {
    let seconds = SystemTime::now()
        .duration_since(at)
        .map_or(0, |d| d.as_secs());
    match seconds {
        0..=59 => "just now".into(),
        60..=3_599 => format!("{} min ago", seconds / 60),
        3_600..=86_399 => format!("{} h ago", seconds / 3_600),
        _ => match seconds / 86_400 {
            1 => "1 day ago".into(),
            days => format!("{days} days ago"),
        },
    }
}

pub enum Choice {
    Recover,
    Discard,
    Later,
}

pub(crate) fn prompt(
    ctx: &egui::Context,
    candidates: &[Backup],
    selected: &mut usize,
    error: Option<&str>,
) -> Option<Choice> {
    candidates.get(*selected)?;
    let mut choice = None;
    egui::Window::new("Recover unsaved work?")
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.set_min_width(300.);
            if candidates.len() > 1 {
                let label = |index: usize| format!("{}. {}", index + 1, candidates[index].title());
                egui::ComboBox::from_id_source("recovery_copy")
                    .selected_text(label(*selected))
                    .show_ui(ui, |ui| {
                        for index in 0..candidates.len() {
                            ui.selectable_value(selected, index, label(index));
                        }
                    });
                ui.weak("Recovery copies, newest first.");
            } else {
                ui.label(candidates[*selected].title());
                ui.weak("Plonk kept this local recovery copy.");
            }
            if candidates[*selected].source_saved_at_or_after_backup() {
                ui.weak("The original was saved at or after this autosave. Recovery keeps both; use Save As.");
            }
            if let Some(error) = error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
            ui.horizontal(|ui| {
                if ui.button("Recover").clicked() {
                    choice = Some(Choice::Recover);
                }
                if ui.button("Later").on_hover_text("Close Recovery without removing any copies.").clicked() {
                    choice = Some(Choice::Later);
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
    fn a_partial_write_leaves_the_last_saved_file_intact() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Part.cadscene");
        std::fs::write(&path, b"last good scene").unwrap();
        let result = super::replace_with(&path, |file| {
            std::io::Write::write_all(file, b"only part of the new scene")?;
            Err(std::io::Error::other("simulated write failure"))
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"last good scene");
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
    }

    #[test]
    fn exports_replace_a_writable_target_and_preserve_links_and_old_bytes_on_error() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let target = scratch.path().join("Part.stl");
        let link = scratch.path().join("Link.stl");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(super::write_export(&link, b"new export", None).is_err());
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());

        fs::write(&target, b"old export").unwrap();
        super::write_export(&link, b"new export", None).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&target).unwrap(), b"new export");

        let original = fs::metadata(&target).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&target, readonly).unwrap();
        let result = super::write_export(&link, b"another export", None);
        fs::set_permissions(&target, original).unwrap();
        assert!(result.is_err());
        assert_eq!(fs::read(&target).unwrap(), b"new export");
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 2);
    }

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
    fn concurrent_recovery_names_do_not_clash() {
        let names: Vec<String> = (0..8)
            .map(|_| std::thread::spawn(|| (0..500).map(|_| unique_name()).collect::<Vec<_>>()))
            .collect::<Vec<_>>()
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect();
        let distinct: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(distinct.len(), names.len());
    }

    #[test]
    fn a_released_lock_is_available_while_a_duplicate_handle_is_open() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("copy.cadscene");
        let raw = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(lock_path(&path))
            .unwrap();
        let duplicate = raw.try_clone().unwrap();
        let lock = crate::document_save::FileLock::try_take(raw).unwrap().unwrap();
        assert!(held_elsewhere(&path));

        drop(lock);
        assert!(!held_elsewhere(&path));
        drop(duplicate);
    }

    #[test]
    fn throwaway_scenes_from_old_test_runs_drop_out_of_the_recent_list() {
        let temp = [PathBuf::from("/var/folders/x/T"), PathBuf::from("/private/var/folders/x/T")];
        let real = Path::new("/Users/someone/Library/Application Support/Plonk");
        let quit = Path::new("/private/var/folders/x/T/cascade-quit-1/Box.cadscene");
        let export = Path::new("/var/folders/x/T/.cascade-export-1-5/Board.cadscene");
        let mine = Path::new("/Users/someone/Documents/Film developer.cadscene");
        assert!(!worth_listing(quit, real, &temp));
        assert!(!worth_listing(export, real, &temp));
        assert!(worth_listing(mine, real, &temp));
        // A list that itself lives in the temporary folder keeps everything.
        assert!(worth_listing(quit, Path::new("/var/folders/x/T/run"), &temp));
        // And tests never write to the real data folder.
        assert!(application_data().starts_with(std::env::temp_dir()));
    }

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

    fn one_body() -> cad_model::Document {
        let mut doc = cad_model::Document::default();
        doc.add(cad_model::Body::new([0.; 3], [3., 4., 5.]).unwrap());
        doc
    }

    fn newer_copy(root: &Path) -> (Backup, PathBuf, Vec<u8>) {
        let original = Backup::write(root, None, None, &one_body()).unwrap();
        let path = original.path.clone();
        drop(original);
        let stale = Backup::candidates(root).remove(0);

        let current = Backup::candidates(root).remove(0);
        let mut edited = one_body();
        edited.add(cad_model::Body::new([5., 0., 0.], [2., 2., 2.]).unwrap());
        let updated = Backup::write(root, Some(&current), None, &edited).unwrap();
        drop(updated);
        drop(current);
        let newer_bytes = fs::read(&path).unwrap();
        (stale, path, newer_bytes)
    }

    #[test]
    fn a_listed_autosave_cannot_recover_a_newer_replacement_without_refreshing() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let (stale, path, newer_bytes) = newer_copy(scratch.path());

        let result = stale.load();
        assert_eq!(fs::read(&path).unwrap(), newer_bytes);
        assert!(result.is_err(), "a stale prompt loaded a newer autosave");
    }

    #[test]
    fn a_listed_autosave_cannot_discard_a_newer_replacement() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let (stale, path, newer_bytes) = newer_copy(scratch.path());

        let result = stale.discard();
        assert!(result.is_err(), "a stale prompt discarded a newer autosave");
        assert_eq!(fs::read(&path).unwrap(), newer_bytes);
    }

    #[test]
    fn a_listed_autosave_cannot_discard_a_copy_that_has_disappeared() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let original = Backup::write(scratch.path(), None, None, &one_body()).unwrap();
        let path = original.path.clone();
        drop(original);
        let stale = Backup::candidates(scratch.path()).remove(0);
        let current = Backup::candidates(scratch.path()).remove(0);
        current.discard().unwrap();
        drop(current);

        assert!(!path.exists());
        let result = stale.discard();
        assert!(result.is_err(), "a stale prompt reported discarding a missing autosave");
        assert!(!path.exists());
    }

    /// Another process's lock on `backup`, the way a second Plonk holds it.
    #[cfg(target_os = "macos")]
    fn other_window(backup: &Path) -> std::process::Child {
        let child = std::process::Command::new("/usr/bin/lockf")
            .arg("-k")
            .arg(lock_path(backup))
            .args(["/bin/sleep", "30"])
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while !held_elsewhere(backup) {
            assert!(start.elapsed().as_secs() < 10, "the other process never took the lock");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        child
    }

    #[test]
    fn colliding_temporary_file_is_not_removed_or_overwritten() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let destination = scratch.path().join("scene.cadscene");
        let temporary = scratch.path().join(".other-writer.tmp");
        fs::write(&destination, b"last good scene").unwrap();
        fs::write(&temporary, b"other writer data").unwrap();
        let error = replace_with_temp(&destination, &temporary, |_| {
            panic!("a collision must not start writing")
        }).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&destination).unwrap(), b"last good scene");
        assert_eq!(fs::read(&temporary).unwrap(), b"other writer data");
    }

    #[test]
    fn concurrent_recovery_writers_get_unique_names() {
        let workers = 8;
        let gate = Arc::new(std::sync::Barrier::new(workers));
        let mut threads = Vec::new();
        for _ in 0..workers {
            let gate = gate.clone();
            threads.push(std::thread::spawn(move || {
                gate.wait();
                (0..2048).map(|_| unique_name()).collect::<Vec<_>>()
            }));
        }
        let mut names = std::collections::HashSet::new();
        for thread in threads {
            for name in thread.join().unwrap() {
                assert!(names.insert(name), "concurrent recovery names collided");
            }
        }
        assert_eq!(names.len(), workers * 2048);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn another_windows_live_autosave_is_offered_only_after_it_quits_or_crashes() {
        let root = std::env::temp_dir().join(unique_name());
        let doc = one_body();
        let original = root.join("project.cadscene");
        atomic_write(&original, b"cadscene 1 mm\n").unwrap();
        let written = Backup::write(&root, None, Some(&original), &doc).unwrap();
        let path = written.path.clone();
        // Make the ordering deterministic even on a filesystem with coarse times.
        fs::File::open(&path).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
        assert!(lock_path(&path).is_file());
        drop(written); // this window closed: its lock is gone, its file stays
        assert_eq!(Backup::candidates(&root).len(), 1);

        let mut other = other_window(&path);
        assert!(Backup::candidates(&root).is_empty(), "live work in another window was offered");
        let stale = Backup { path: path.clone(), source: None, modified: SystemTime::now(), lease: Arc::default() };
        assert!(stale.load().unwrap_err().contains("another Plonk window"));
        assert_eq!(stale.discard().unwrap_err().kind(), io::ErrorKind::ResourceBusy);
        let Err(error) = Backup::write(&root, Some(&stale), None, &doc) else { panic!("wrote over a live autosave") };
        assert_eq!(error.kind(), io::ErrorKind::ResourceBusy);
        assert!(path.is_file(), "nothing touched the other window's autosave");

        other.kill().unwrap(); // a crash: the system drops its lock
        other.wait().unwrap();
        let offered = Backup::candidates(&root);
        assert_eq!(offered.len(), 1, "a newer original must not hide the crashed window's edits");
        assert!(offered[0].source_saved_at_or_after_backup());
        assert_eq!(offered[0].load().unwrap().bodies(), doc.bodies());
        offered[0].discard().unwrap();
        assert!(!path.exists() && !lock_path(&path).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_autosave_from_before_leases_is_still_offered() {
        let root = std::env::temp_dir().join(unique_name());
        let mut scene = Vec::new();
        cad_io::encode(&one_body(), &mut scene).unwrap();
        let path = root.join("autosave/Untitled-1-2.cadscene");
        atomic_write(&path, &scene).unwrap();
        let offered = Backup::candidates(&root);
        assert_eq!(offered.len(), 1);
        assert!(!lock_path(&path).exists());
        // Recovering it holds it for this window from then on.
        assert_eq!(offered[0].load().unwrap().bodies(), one_body().bodies());
        let raw = OpenOptions::new().write(true).open(lock_path(&path)).unwrap();
        assert!(matches!(raw.try_lock(), Err(fs::TryLockError::WouldBlock)));
        drop(raw);
        offered[0].discard().unwrap();
        assert!(!path.exists() && !lock_path(&path).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn released_autosave_lease_is_not_held_by_a_forked_child() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Forked.cadscene");
        fs::write(&path, b"original").unwrap();
        let lease = Lease::take(&path).unwrap().unwrap();
        let (blocked, elsewhere, released) = crate::scratch::with_inherited_fds(|| {
            let blocked = Lease::take(&path).unwrap().is_none();
            drop(lease);
            let elsewhere = held_elsewhere(&path);
            let released = Lease::take(&path).unwrap();
            (blocked, elsewhere, released)
        });
        assert!(blocked, "another writer must not get a live lease");
        assert!(!elsewhere, "released autosave must be available for recovery while inherited descriptor is alive");
        assert!(released.is_some(), "a new lease must be available after release");
        assert_eq!(fs::read(&path).unwrap(), b"original");
    }

    #[test]
    fn the_lease_lasts_while_the_window_keeps_its_backup() {
        let root = std::env::temp_dir().join(unique_name());
        let doc = one_body();
        let locked = |path: &Path| {
            let raw = OpenOptions::new().write(true).open(lock_path(path)).unwrap();
            matches!(raw.try_lock(), Err(fs::TryLockError::WouldBlock))
        };
        let first = Backup::write(&root, None, None, &doc).unwrap();
        let again = Backup::write(&root, Some(&first), None, &doc).unwrap();
        assert_eq!(again.path, first.path);
        let path = first.path.clone();
        drop(first);
        assert!(locked(&path), "the next autosave still holds it");
        // This window still lists its own autosave, as before leases.
        assert_eq!(Backup::candidates(&root).len(), 1);
        drop(again);
        assert!(!locked(&path));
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
