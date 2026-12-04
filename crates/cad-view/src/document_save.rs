//! Detect stale document saves and serialize competing local writers.
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions, TryLockError},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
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
        Ok(Some(Self {
            device: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }))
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

/// Hold this across the comparison, replacement, and optional archive write.
/// Keep the lock file in place: removing it can let a writer lock another inode.
pub(crate) fn lock(path: &Path) -> io::Result<File> {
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
        Ok(()) => Ok(file),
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
