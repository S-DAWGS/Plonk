//! Saved versions of a scene, kept in a hidden folder beside it:
//! `Box.cadscene` → `.Box.cadscene.versions/`. Each version is a whole scene
//! file named `<millis>~<a|n>~<name>.cadscene` (`a` automatic, `n` named).
//! Every save keeps an automatic version (the newest 20 are kept); named
//! versions stay until deleted by hand.
use cad_model::Document;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Automatic versions kept per scene.
pub const KEEP_AUTO: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub path: PathBuf,
    pub name: String,
    pub auto: bool,
    pub saved: SystemTime,
}

pub fn folder(scene: &Path) -> PathBuf {
    let name = scene
        .file_name()
        .map_or_else(|| "scene".into(), |n| n.to_string_lossy().into_owned());
    scene
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!(".{name}.versions"))
}

fn parse(path: &Path) -> Option<Version> {
    let stem = path.file_stem()?.to_str()?;
    if path.extension()? != "cadscene" {
        return None;
    }
    let mut parts = stem.splitn(3, '~');
    let millis: u64 = parts.next()?.parse().ok()?;
    let auto = match parts.next()? {
        "a" => true,
        "n" => false,
        _ => return None,
    };
    Some(Version {
        path: path.to_owned(),
        name: parts.next()?.to_owned(),
        auto,
        saved: UNIX_EPOCH.checked_add(Duration::from_millis(millis))?,
    })
}

/// The scene's versions, newest first.
pub fn list(scene: &Path) -> Vec<Version> {
    let mut found: Vec<Version> = fs::read_dir(folder(scene))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| parse(&entry.path()))
        .collect();
    found.sort_by(|a, b| b.saved.cmp(&a.saved).then(b.path.cmp(&a.path)));
    found
}

/// File names can't hold every character: keep it readable and safe.
fn clean(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| if "/\\:~\n\r\t".contains(c) { '-' } else { c })
        .take(80)
        .collect();
    if cleaned.is_empty() {
        "Untitled".into()
    } else {
        cleaned
    }
}

/// Keep `doc` as a version of `scene`. An automatic version that would be the
/// same as the newest one is skipped (returns `Ok(None)`).
pub fn save(
    scene: &Path,
    doc: &Document,
    name: &str,
    auto: bool,
) -> Result<Option<Version>, String> {
    let scene = crate::document_save::destination(scene).map_err(|e| e.to_string())?;
    let _writer = crate::document_save::lock(&scene).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    cad_io::encode(doc, &mut bytes).map_err(|e| e.to_string())?;
    save_bytes(&scene, &bytes, name, auto)
}

/// Archive the bytes already committed by a save. Caller holds the document lock.
pub(crate) fn save_bytes(scene: &Path, bytes: &[u8], name: &str, auto: bool) -> Result<Option<Version>, String> {
    let existing = list(scene);
    if auto
        && existing
            .first()
            .is_some_and(|v| same_bytes(&v.path, bytes).unwrap_or(false))
    {
        return Ok(None);
    }
    let dir = folder(scene);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Never two versions with the same time stamp, so the order is certain.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let newest = existing
        .first()
        .and_then(|v| v.saved.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64);
    let next = newest.checked_add(1).ok_or("History has run out of timestamps.")?;
    let millis = now.max(next);
    if UNIX_EPOCH.checked_add(Duration::from_millis(millis)).is_none() {
        return Err("History has run out of timestamps.".into());
    }
    let path = dir.join(format!(
        "{millis}~{}~{}.cadscene",
        if auto { "a" } else { "n" },
        clean(name)
    ));
    crate::recovery::replace_file(&path, bytes).map_err(|e| e.to_string())?;
    if auto {
        for old in existing.into_iter().filter(|v| v.auto).skip(KEEP_AUTO - 1) {
            let _ = fs::remove_file(old.path);
        }
    }
    Ok(parse(&path))
}

fn same_bytes(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let mut file = fs::File::open(path)?;
    if file.metadata()?.len() != bytes.len() as u64 {
        return Ok(false);
    }
    let mut buffer = [0u8; 16 * 1024];
    for expected in bytes.chunks(buffer.len()) {
        let chunk = &mut buffer[..expected.len()];
        file.read_exact(chunk)?;
        if chunk != expected { return Ok(false); }
    }
    Ok(file.read(&mut buffer[..1])? == 0)
}

pub fn load(version: &Path) -> Result<Document, String> {
    cad_io::read_scene(version)
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn ago(saved: SystemTime) -> String {
    let secs = SystemTime::now()
        .duration_since(saved)
        .unwrap_or_default()
        .as_secs();
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        _ => {
            let days = secs / 86_400;
            format!("{days} day{} ago", if days == 1 { "" } else { "s" })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Body;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cascade-versions-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("Box.cadscene")
    }

    #[test]
    fn versions_round_trip_skip_repeats_and_keep_twenty_automatic() {
        let scene = scratch("round-trip");
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [10., 10., 5.]).unwrap());
        let named = save(&scene, &doc, "before fillets / v2", false)
            .unwrap()
            .unwrap();
        assert_eq!(named.name, "before fillets - v2");
        assert!(!named.auto);
        assert_eq!(folder(&scene).file_name().unwrap(), ".Box.cadscene.versions");
        let back = load(&named.path).unwrap();
        assert_eq!(back.bodies(), doc.bodies());
        // Saving the same scene again keeps nothing new.
        assert!(save(&scene, &doc, "Saved", true).unwrap().is_none());
        for i in 0..25 {
            doc.add(Body::new([i as f64 * 20., 0., 0.], [1.; 3]).unwrap());
            save(&scene, &doc, "Saved", true).unwrap().unwrap();
        }
        let all = list(&scene);
        assert_eq!(all.iter().filter(|v| v.auto).count(), KEEP_AUTO);
        // Named versions are never pruned, and the newest comes first.
        assert!(all.iter().any(|v| v.name == "before fillets - v2"));
        assert_eq!(load(&all[0].path).unwrap().bodies().len(), 26);
        assert_eq!(ago(SystemTime::now()), "just now");
        assert_eq!(ago(SystemTime::now() - Duration::from_secs(7200)), "2 h ago");
        let _ = fs::remove_dir_all(scene.parent().unwrap());
    }

    #[test]
    fn an_exhausted_history_timestamp_does_not_overwrite_a_version() {
        let scene = scratch("end-of-time");
        fs::create_dir_all(folder(&scene)).unwrap();
        let far = folder(&scene).join(format!("{}~n~Saved.cadscene", u64::MAX));
        fs::write(&far, b"last version").unwrap();
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());

        if UNIX_EPOCH.checked_add(Duration::from_millis(u64::MAX)).is_some() {
            assert_eq!(save(&scene, &doc, "Saved", false).unwrap_err(),
                "History has run out of timestamps.");
        } else {
            assert!(save(&scene, &doc, "Saved", false).unwrap().is_some());
        }
        assert_eq!(fs::read(&far).unwrap(), b"last version");
        let _ = fs::remove_dir_all(scene.parent().unwrap());
    }
}
