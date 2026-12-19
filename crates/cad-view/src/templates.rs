use std::path::{Path, PathBuf};

/// A template scene and the details shown in the gallery.
pub struct Entry {
    pub path: PathBuf,
    pub title: String,
    pub description: String,
}

/// Read, decode, and sort the template scenes in a folder.
pub fn list(dir: &Path) -> Vec<Entry> {
    let Ok(items) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = items
        .flatten()
        .map(|item| item.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "cadscene"))
        .collect();
    paths.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    paths.into_iter().filter_map(|path| {
        let text = std::fs::read_to_string(&path).ok()?;
        let doc = cad_io::decode(&text).ok()?;
        let info = crate::params::Params::read(&doc).template?;
        Some(Entry {
            path,
            title: info.title,
            description: info.description,
        })
    }).collect()
}

/// Find the bundled templates folder or a development folder.
pub fn folder() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let bundle = executable.parent()?.parent()?.join("Resources/templates");
    [
        bundle,
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../templates")),
        PathBuf::from("./templates"),
    ]
        .into_iter().find(|path| path.is_dir())
}

/// The template picker and its available scenes.
#[derive(Default)]
pub struct Gallery {
    open: bool,
    entries: Vec<Entry>,
}

impl Gallery {
    /// Refresh the available templates and open the picker.
    pub fn open(&mut self) {
        self.entries = folder().map(|dir| list(&dir)).unwrap_or_default();
        self.open = true;
    }

    /// Draw the picker and return the selected scene path.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<PathBuf> {
        let mut selected = None;
        egui::Window::new("New from Template").open(&mut self.open).show(ctx, |ui| {
            if self.entries.is_empty() {
                ui.label("No templates found in templates/");
            }
            for entry in &self.entries {
                ui.group(|ui| {
                    ui.heading(&entry.title);
                    ui.label(&entry.description);
                    if ui.button("Open").clicked() {
                        selected = Some(entry.path.clone());
                    }
                });
            }
        });
        if selected.is_some() { self.open = false; }
        selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::{Body, Document};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!(
            "plonk-templates-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn list_filters_decodes_and_sorts_templates() {
        let dir = temp();
        std::fs::create_dir(&dir).unwrap();
        for (name, title) in [("z.cadscene", "Zed"), ("a.cadscene", "Alpha")] {
            let mut doc = Document::default();
            doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
            doc.set_params(vec![format!("template | {title} | Description {title}")]);
            let mut bytes = Vec::new(); cad_io::encode(&doc, &mut bytes).unwrap();
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        let mut plain = Document::default();
        plain.add(Body::new([0.; 3], [1.; 3]).unwrap());
        let mut bytes = Vec::new(); cad_io::encode(&plain, &mut bytes).unwrap();
        std::fs::write(dir.join("plain.cadscene"), bytes).unwrap();
        std::fs::write(dir.join("broken.cadscene"), "broken").unwrap();
        std::fs::write(dir.join("notes.txt"), "text").unwrap();
        let entries = list(&dir);
        assert_eq!(entries.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Alpha", "Zed"]);
        assert_eq!(entries[0].description, "Description Alpha");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn empty_or_missing_folder_returns_nothing() {
        let dir = temp();
        std::fs::create_dir(&dir).unwrap();
        assert!(list(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(list(&dir).is_empty());
    }
}
