//! Detect stale document saves and serialize competing local writers.
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions, TryLockError},
    hash::{BuildHasher, Hasher, RandomState},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Revision {
    device: u64,
    inode: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Revision {
    pub(crate) fn at(path: &Path) -> io::Result<Option<Self>> {
        let meta = match fs::metadata(path) {
            Ok(meta) if meta.is_file() => meta,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Choose a regular file.",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(Some(Self::from_metadata(&meta)))
    }

    fn from_metadata(meta: &fs::Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

/// A CAD scene can gain Finder metadata without changing its contents. Keep the
/// strict Revision separately for recovery copies and standalone schematics.
#[derive(Clone, Debug)]
pub(crate) struct SceneRevision {
    stat: Revision,
    fingerprint: [u64; 2],
}

impl SceneRevision {
    pub(crate) fn at(path: &Path) -> io::Result<Option<Self>> {
        Revision::at(path)?.map(|stat| Self::read(path, stat)).transpose()
    }

    fn read(path: &Path, stat: Revision) -> io::Result<Self> {
        let file = File::open(path)?;
        let before = file.metadata()?;
        if !before.is_file() || Revision::from_metadata(&before) != stat {
            return Err(conflict());
        }
        let fingerprint = fingerprint(&file, stat.len)?;
        if Revision::from_metadata(&file.metadata()?) != stat
            || Revision::at(path)?.as_ref() != Some(&stat)
        {
            return Err(conflict());
        }
        Ok(Self { stat, fingerprint })
    }

    /// Do not associate our saved document with subsequently replaced bytes.
    pub(crate) fn after_save(path: &Path, encoded: &[u8]) -> io::Result<Self> {
        let expected = fingerprint(encoded, encoded.len() as u64)?;
        let actual = Self::at(path)?.ok_or_else(conflict)?;
        if actual.fingerprint != expected || actual.stat.len != encoded.len() as u64 {
            return Err(conflict());
        }
        Ok(actual)
    }
}

fn fingerprint(mut input: impl Read, size: u64) -> io::Result<[u64; 2]> {
    if size > cad_io::MAX_SCENE_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The scene exceeds Plonk's 256 MiB limit."));
    }
    // These keys are only used to compare revisions within this process, never
    // stored or shared. Fixed chunks compare the same for a file or a byte slice.
    static KEYS: OnceLock<[RandomState; 2]> = OnceLock::new();
    let mut hashes = KEYS
        .get_or_init(|| [RandomState::new(), RandomState::new()])
        .each_ref()
        .map(BuildHasher::build_hasher);
    let mut remaining = size as usize;
    let mut buffer = [0; 32 * 1024];
    while remaining != 0 {
        let count = remaining.min(buffer.len());
        input.read_exact(&mut buffer[..count])?;
        for hash in &mut hashes {
            hash.write(&buffer[..count]);
        }
        remaining -= count;
    }
    match input.read_exact(&mut [0]) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(hashes.map(|hash| hash.finish())),
        Err(error) => Err(error),
        Ok(()) => Err(conflict()),
    }
}

pub(crate) fn open_scene(path: &Path) -> Result<(cad_model::Document, SceneRevision), String> {
    open_scene_with(path, cad_io::decode)
}

fn open_scene_with<T>(
    path: &Path,
    decode: impl FnOnce(&str) -> Result<T, String>,
) -> Result<(T, SceneRevision), String> {
    let changed = || "The file changed while it was opening. Open it again.".to_owned();
    let before = Revision::at(path).map_err(|e| e.to_string())?;
    let text = cad_io::read_text_limited(path, cad_io::MAX_SCENE_BYTES)?;
    let stat = before.ok_or_else(changed)?;
    if stat.len != text.len() as u64 || Revision::at(path).map_err(|e| e.to_string())?.as_ref() != Some(&stat) {
        return Err(changed());
    }
    let fingerprint = fingerprint(text.as_bytes(), stat.len).map_err(|e| e.to_string())?;
    let loaded = decode(&text)?;
    if Revision::at(path).map_err(|e| e.to_string())?.as_ref() != Some(&stat) {
        return Err(changed());
    }
    Ok((loaded, SceneRevision { stat, fingerprint }))
}

pub(crate) fn verify_scene(path: &Path, expected: Option<&SceneRevision>) -> io::Result<()> {
    match (Revision::at(path)?, expected) {
        (None, None) => Ok(()),
        (Some(stat), Some(expected)) if stat == expected.stat => Ok(()),
        (Some(stat), Some(expected))
            if stat.device == expected.stat.device
                && stat.inode == expected.stat.inode
                && stat.len == expected.stat.len
                && stat.modified == expected.stat.modified =>
        {
            if SceneRevision::read(path, stat)?.fingerprint == expected.fingerprint {
                Ok(())
            } else {
                Err(conflict())
            }
        }
        _ => Err(conflict()),
    }
}

/// Resolve aliases through the parent even when saving a new document.
pub(crate) fn destination(path: &Path) -> io::Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let name = path.file_name().ok_or(error)?;
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok(fs::canonicalize(parent)?.join(name))
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn open<T>(
    path: &Path,
    load: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<(T, Revision), String> {
    let before = Revision::at(path).map_err(|e| e.to_string())?;
    let loaded = load(path)?;
    let after = Revision::at(path).map_err(|e| e.to_string())?;
    match (before, after) {
        (Some(before), Some(after)) if before == after => Ok((loaded, after)),
        _ => Err("The file changed while it was opening. Open it again.".into()),
    }
}

/// Release the writer's advisory lock even when a forked child inherited the
/// file descriptor. Closing only our descriptor does not release such a lock.
#[derive(Debug)]
pub(crate) struct WriterGuard(File);

impl Drop for WriterGuard {
    fn drop(&mut self) {
        // The handle was exclusively acquired by `lock`. No other writer can
        // hold this lock until we release it; do not retry contention elsewhere.
        let _ = self.0.unlock();
    }
}

/// Hold this across the comparison, replacement, and optional archive write.
/// Keep the lock file in place: removing it can let a writer lock another inode.
pub(crate) fn lock(path: &Path) -> io::Result<WriterGuard> {
    let mut name = OsString::from(".");
    name.push(path.file_name().ok_or_else(conflict)?);
    name.push(".plonk-lock");
    let lock_path = path.with_file_name(name);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(lock_path)?;
    match file.try_lock() {
        Ok(()) => Ok(WriterGuard(file)),
        Err(TryLockError::WouldBlock) => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "Another Plonk window is saving this file. Try again or use Save As.",
        )),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

pub(crate) fn verify(path: &Path, expected: Option<&Revision>) -> io::Result<()> {
    if Revision::at(path)?.as_ref() == expected {
        Ok(())
    } else {
        Err(conflict())
    }
}

pub(crate) fn conflict() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "This file changed on disk. Use Save As to keep your edits in another file.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn writer_release_is_not_delayed_by_a_forked_child_inheriting_the_fd() {
        // This child holds the inherited descriptor until the parent signals.
        // Call only low-level async-signal-safe operations in the child, with a
        // bounded wait; no Rust allocation/locking or application work after fork.
        #[repr(C)]
        struct PollFd { fd: i32, events: i16, revents: i16 }
        unsafe extern "C" {
            fn pipe(fds: *mut i32) -> i32;
            fn fork() -> i32;
            fn poll(fds: *mut PollFd, count: u32, timeout: i32) -> i32;
            fn write(fd: i32, data: *const u8, count: usize) -> isize;
            fn close(fd: i32) -> i32;
            fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
            fn _exit(status: i32) -> !;
        }
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Forked.cadscene");
        fs::write(&path, b"original").unwrap();
        let writer = lock(&path).unwrap();
        let mut fds = [0; 2];
        assert_eq!(unsafe { pipe(fds.as_mut_ptr()) }, 0);
        let pid = unsafe { fork() };
        if pid == 0 {
            unsafe {
                close(fds[1]);
                let mut ready = PollFd { fd: fds[0], events: 1, revents: 0 }; // POLLIN
                let result = poll(&mut ready, 1, 10_000);
                _exit(if result > 0 { 0 } else { 1 });
            }
        }
        if pid < 0 {
            unsafe { close(fds[0]); close(fds[1]); }
            panic!("fork failed");
        }
        let blocked = lock(&path).err().map(|error| error.kind());
        drop(writer);
        // The child is still alive here, retaining its copy of the old FD.
        let released = lock(&path);
        let mut status = 0;
        unsafe {
            write(fds[1], [1u8].as_ptr(), 1);
            close(fds[0]);
            close(fds[1]);
            waitpid(pid, &mut status, 0);
        }
        assert_eq!(status, 0, "child did not complete its bounded wait");
        assert_eq!(blocked, Some(io::ErrorKind::WouldBlock));
        assert!(released.is_ok(), "old owner release should unlock: {released:?}");
        assert_eq!(fs::read(&path).unwrap(), b"original");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn document_save_allows_macos_xattr_changes_without_byte_changes() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Open twice.cadscene");
        let original = b"same scene bytes";
        fs::write(&path, original).unwrap();
        let before = fs::metadata(&path).unwrap();
        let (_, first) = open_scene_with(&path, |text| Ok(text.to_owned())).unwrap();
        let output = std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "local.plonk.revision-test", "metadata only"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let (_, second) = open_scene_with(&path, |text| Ok(text.to_owned())).unwrap();
        let after = fs::metadata(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(before.ino(), after.ino(), "fixture must keep the same inode");
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
        assert_ne!((before.ctime(), before.ctime_nsec()), (after.ctime(), after.ctime_nsec()));
        let _writer = lock(&path).unwrap();
        assert!(verify_scene(&path, Some(&second)).is_ok(), "the second opener sees the current file");
        verify_scene(&path, Some(&first)).expect("identical scene bytes must not cause a save conflict");
    }

    #[test]
    fn document_save_refuses_same_size_new_bytes_even_with_restored_mtime() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("Shared.cadscene");
        fs::write(&path, b"old scene").unwrap();
        let before = fs::metadata(&path).unwrap();
        let (_, revision) = open_scene_with(&path, |text| Ok(text.to_owned())).unwrap();
        fs::write(&path, b"new scene").unwrap();
        let file = OpenOptions::new().write(true).open(&path).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(before.modified().unwrap())).unwrap();
        let after = file.metadata().unwrap();
        assert_eq!(before.ino(), after.ino());
        assert_eq!(before.len(), after.len());
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
        let _writer = lock(&path).unwrap();
        assert_eq!(verify_scene(&path, Some(&revision)).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"new scene");
    }
}
