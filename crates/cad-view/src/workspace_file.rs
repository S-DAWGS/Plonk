//! Import and export the app's plain-text settings as one shareable file.
use std::path::{Path, PathBuf};

// live-control.txt is left out on purpose: a file from someone else must never
// let programs into the document.
const SETTINGS: &[&str] = &[
    "toolbar.txt", "panels.txt", "ui.txt", "inspector.txt", "shortcuts.txt", "theme.txt",
    "panel-opacity.txt", "touch-mode.txt", "engine.txt", "print-profile.txt", "print-cost.txt",
    "print-beds.txt", "calibration.txt", "window.txt",
];

pub fn encode(files: &[(String, String)]) -> String {
    let mut out = String::new();
    for (name, contents) in files {
        out.push_str(&format!("[{name}]\n"));
        out.push_str(contents);
        if !contents.is_empty() && !contents.ends_with('\n') { out.push('\n'); }
    }
    out
}

pub fn decode(text: &str, known: impl Fn(&str) -> bool) -> Result<(Vec<(String, String)>, Vec<String>), String> {
    let mut files = Vec::new();
    let mut unknown = Vec::new();
    let mut current: Option<String> = None;
    let mut body = String::new();
    let mut has_section = false;
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if let Some(old) = current.take() {
                if known(&old) { files.push((old, std::mem::take(&mut body))); }
                else { unknown.push(old); body.clear(); }
            }
            if name.is_empty() || name.contains('/') && !name.starts_with("themes/") || name.split('/').any(|p| p == "..") {
                return Err("Workspace file has an invalid section name".into());
            }
            current = Some(name.to_string());
            has_section = true;
        } else if current.is_some() {
            body.push_str(line);
            body.push('\n');
        }
    }
    if let Some(name) = current {
        if known(&name) { files.push((name, body)); } else { unknown.push(name); }
    }
    if !has_section || files.is_empty() { return Err("No known settings sections found in this workspace file".into()); }
    Ok((files, unknown))
}

fn known(_root: &Path, name: &str) -> bool {
    SETTINGS.contains(&name)
        || ["themes/", "layouts/"].iter().any(|prefix| name.strip_prefix(prefix).is_some_and(|n| !n.is_empty() && Path::new(n).components().count() == 1 && n.ends_with(".txt")))
}

pub fn export(root: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    for name in SETTINGS {
        let path = root.join(name);
        if path.is_file() { files.push(((*name).to_string(), std::fs::read_to_string(path).map_err(|e| e.to_string())?)); }
    }
    for folder in ["themes", "layouts"] {
        if let Ok(entries) = std::fs::read_dir(root.join(folder)) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() && p.extension().is_some_and(|e| e == "txt") {
                    if let (Some(name), Ok(text)) = (p.file_name().and_then(|n| n.to_str()), std::fs::read_to_string(&p)) {
                        files.push((format!("{folder}/{name}"), text));
                    }
                }
            }
        }
    }
    if files.is_empty() { return Err("There are no saved settings to export yet".into()); }
    Ok(encode(&files))
}

fn backup(root: &Path, names: &[String]) -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let dir = root.join("backups").join(format!("workspace-{stamp}"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for name in names {
        let src = root.join(name);
        if src.is_file() {
            let dst = dir.join(name);
            if let Some(parent) = dst.parent() { std::fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
            std::fs::copy(src, dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(dir)
}

pub fn import(root: &Path, text: &str) -> Result<(Vec<String>, PathBuf), String> {
    let (files, unknown) = decode(text, |n| known(root, n))?;
    let names: Vec<_> = files.iter().map(|(n, _)| n.clone()).collect();
    let saved = backup(root, &names)?;
    for (name, content) in files {
        let path = root.join(name);
        if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
        std::fs::write(path, content).map_err(|e| e.to_string())?;
    }
    Ok((unknown, saved))
}

pub fn reset(root: &Path) -> Result<PathBuf, String> {
    let mut names: Vec<String> = SETTINGS.iter().map(|s| (*s).into()).collect();
    for folder in ["themes", "layouts"] {
        if let Ok(entries) = std::fs::read_dir(root.join(folder)) {
            names.extend(entries.flatten().filter_map(|e| {
                let p = e.path();
                if p.is_file() && p.extension().is_some_and(|x| x == "txt") { Some(format!("{folder}/{}", p.file_name()?.to_string_lossy())) } else { None }
            }));
        }
    }
    let dir = backup(root, &names)?;
    for name in names { let _ = std::fs::remove_file(root.join(name)); }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dir() -> PathBuf { let p = std::env::temp_dir().join(format!("plonk-workspace-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())); std::fs::create_dir_all(&p).unwrap(); p }
    #[test] fn section_round_trip_preserves_file_lines() { let items = vec![("toolbar.txt".into(), "pin select\nsize medium\n".into()), ("ui.txt".into(), "calm off\n".into())]; let back = decode(&encode(&items), |n| SETTINGS.contains(&n)).unwrap().0; assert_eq!(back, items); }
    #[test] fn unknown_sections_are_skipped_and_reported() { let (files, unknown) = decode("[toolbar.txt]\na\n[mystery.txt]\nb\n", |n| n == "toolbar.txt").unwrap(); assert_eq!(files, vec![("toolbar.txt".into(), "a\n".into())]); assert_eq!(unknown, vec!["mystery.txt"]); }
    #[test] fn backup_is_written_before_replace() { let d = dir(); std::fs::write(d.join("toolbar.txt"), "old\n").unwrap(); let (_, saved) = import(&d, "[toolbar.txt]\nnew\n").unwrap(); assert_eq!(std::fs::read_to_string(saved.join("toolbar.txt")).unwrap(), "old\n"); assert_eq!(std::fs::read_to_string(d.join("toolbar.txt")).unwrap(), "new\n"); let _ = std::fs::remove_dir_all(d); }
    #[test] fn file_without_sections_is_refused_clearly() { assert_eq!(decode("plain text\n", |_| true).unwrap_err(), "No known settings sections found in this workspace file"); }
}
