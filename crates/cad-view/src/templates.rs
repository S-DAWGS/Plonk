use std::{path::{Path, PathBuf}, sync::mpsc::{self, Receiver, TryRecvError}};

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
        let doc = cad_io::read_scene(&path).ok()?;
        let info = crate::params::Params::read(&doc).template?;
        Some(Entry {
            path,
            title: info.title,
            description: info.description,
        })
    }).collect()
}

fn matches_query(entry: &Entry, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    entry.title.to_lowercase().contains(&query) || entry.description.to_lowercase().contains(&query)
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
    scan: Option<Receiver<Vec<Entry>>>,
    query: String,
}

impl Gallery {
    /// Refresh the available templates without decoding scenes on the window thread.
    pub fn open(&mut self) {
        self.open_in(folder());
    }

    fn open_in(&mut self, dir: Option<PathBuf>) {
        self.open = true;
        self.entries.clear();
        self.query.clear();
        self.scan = dir.map(|dir| {
            let (send, receive) = mpsc::channel();
            std::thread::spawn(move || { let _ = send.send(list(&dir)); });
            receive
        });
    }

    fn poll_scan(&mut self) {
        let Some(scan) = &self.scan else { return };
        match scan.try_recv() {
            Ok(entries) => {
                self.entries = entries;
                self.scan = None;
            }
            Err(TryRecvError::Disconnected) => self.scan = None,
            Err(TryRecvError::Empty) => {}
        }
    }

    /// Draw the picker and return the selected scene path.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<PathBuf> {
        if !self.open { return None; }
        self.poll_scan();
        if self.scan.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        let mut selected = None;
        egui::Window::new("New from Template").open(&mut self.open).show(ctx, |ui| {
            if self.scan.is_some() {
                ui.spinner();
                ui.label("Looking for templates…");
            } else if self.entries.is_empty() {
                ui.label("No templates found in templates/");
            }
            if !self.entries.is_empty() {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Search templates"));
                    if ui.small_button("Clear").clicked() { self.query.clear(); }
                });
                let mut matches = 0;
                egui::ScrollArea::vertical().max_height(400.).show(ui, |ui| {
                    for entry in self.entries.iter().filter(|entry| matches_query(entry, &self.query)) {
                        matches += 1;
                        ui.group(|ui| {
                            ui.heading(&entry.title);
                            ui.label(&entry.description);
                            if ui.button("Open").clicked() {
                                selected = Some(entry.path.clone());
                            }
                        });
                    }
                });
                if matches == 0 { ui.label("No templates match your search."); }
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
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    fn temp() -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        std::env::temp_dir().join(format!(
            "plonk-templates-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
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
    fn search_matches_title_and_description_without_case_sensitivity() {
        let entry = Entry { path: "door.cadscene".into(), title: "Hinged door".into(),
            description: "A swinging panel".into() };
        assert!(matches_query(&entry, " DOOR "));
        assert!(matches_query(&entry, "SWING"));
        assert!(matches_query(&entry, ""));
        assert!(!matches_query(&entry, "drawer"));
    }

    #[test]
    fn gallery_scans_in_background_and_handles_missing_folder() {
        let dir = temp();
        std::fs::create_dir(&dir).unwrap();
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
        doc.set_params(vec!["template | Sample | A sample".into()]);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        std::fs::write(dir.join("sample.cadscene"), bytes).unwrap();
        let mut gallery = Gallery::default();
        gallery.open_in(Some(dir.clone()));
        let entries = gallery.scan.take().unwrap().recv().unwrap();
        assert_eq!(entries[0].title, "Sample");
        gallery.open_in(Some(dir.join("missing")));
        let entries = gallery.scan.take().unwrap().recv().unwrap();
        assert!(entries.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn gallery_skips_special_and_oversized_scene_files() {
        let dir = temp();
        std::fs::create_dir(&dir).unwrap();
        let oversized = dir.join("a-too-large.cadscene");
        std::fs::File::create(&oversized).unwrap()
            .set_len(cad_io::MAX_SCENE_BYTES + 1).unwrap();
        let fifo = dir.join("b-pipe.cadscene");
        assert!(std::process::Command::new("mkfifo").arg(&fifo)
            .status().unwrap().success());
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
        doc.set_params(vec!["template | Sample | A sample".into()]);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        std::fs::write(dir.join("z-sample.cadscene"), bytes).unwrap();
        let mut gallery = Gallery::default();
        gallery.open_in(Some(dir.clone()));
        // A named pipe must not hold up the background scan indefinitely.
        let entries = gallery.scan.take().unwrap()
            .recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Sample");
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
