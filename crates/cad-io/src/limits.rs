//! Size limits for opening scene files.
//!
//! A scene is read whole, and its embedded STEP text and Boolean steps are later
//! handed to native geometry code, so oversized or deeply nested input is
//! refused before any of that work starts. The defaults sit far above any real
//! scene: the largest example is under 20 KB and nests Booleans three deep.

use cad_model::Document;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Largest scene file Plonk opens: 256 MiB.
pub const MAX_SCENE_BYTES: u64 = 256 * 1024 * 1024;
/// Most STEP text all `import` bodies in one scene may hold together: 128 MiB.
pub const MAX_STEP_BYTES: usize = 128 * 1024 * 1024;
/// Deepest `begin` … `end` Boolean nesting in a scene.
pub const MAX_BOOLEAN_DEPTH: usize = 64;

/// The budgets [`crate::decode_with`] and [`read_scene_with`] enforce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of scene text, the file as a whole.
    pub scene_bytes: u64,
    /// Bytes of STEP text summed over every imported body.
    pub step_bytes: usize,
    /// Open `begin` blocks at once.
    pub boolean_depth: usize,
}

impl Limits {
    pub const DEFAULT: Self = Self {
        scene_bytes: MAX_SCENE_BYTES,
        step_bytes: MAX_STEP_BYTES,
        boolean_depth: MAX_BOOLEAN_DEPTH,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Read a UTF-8 text file of at most `max_bytes`, without buffering more than one byte past the limit
/// even if the file grows while it is read.
pub fn read_text_limited(path: &Path, max_bytes: u64) -> Result<String, String> {
    let name = path.display();
    let read_limit = max_bytes
        .checked_add(1)
        .ok_or_else(|| "Invalid file size limit".to_owned())?;
    let check = |info: std::fs::Metadata| {
        if !info.is_file() {
            return Err(format!("{name}: choose a regular file"));
        }
        if info.len() > max_bytes {
            return Err(too_big(&name.to_string(), info.len(), max_bytes));
        }
        Ok(())
    };
    check(std::fs::metadata(path).map_err(|e| format!("{name}: {e}"))?)?;
    let file = File::open(path).map_err(|e| format!("{name}: {e}"))?;
    check(file.metadata().map_err(|e| format!("{name}: {e}"))?)?;
    let mut bytes = Vec::new();
    file.take(read_limit)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{name}: {e}"))?;
    if bytes.len() as u64 > max_bytes {
        return Err(too_big(&name.to_string(), bytes.len() as u64, max_bytes));
    }
    String::from_utf8(bytes).map_err(|_| format!("{name} is not UTF-8 text"))
}

/// Open a scene file within the default [`Limits`].
pub fn read_scene(path: &Path) -> Result<Document, String> {
    read_scene_with(path, &Limits::DEFAULT)
}

/// Open a scene file within `limits`.
pub fn read_scene_with(path: &Path, limits: &Limits) -> Result<Document, String> {
    let text = read_text_limited(path, limits.scene_bytes)?;
    crate::decode_with(&text, limits)
}

pub(crate) fn too_big(what: &str, bytes: u64, max: u64) -> String {
    format!(
        "{what} is {}, larger than the {} Plonk opens",
        size(bytes),
        size(max)
    )
}

fn size(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        format!("{:.1} MB", bytes as f64 / MIB as f64)
    } else {
        format!("{bytes} bytes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode, decode_with, encode};
    use cad_model::{Body, BooleanOp, Feature};
    use std::path::PathBuf;

    const IMPORT: &str = "import 0 0 0 1 1 1 1 0 0 0 1 0 0 0 1 5 0 0\n| ISO-10303-21;\n| DATA;\n| END-ISO-10303-21;\n";
    /// STEP bytes one `IMPORT` holds: its three lines, each with its newline.
    const IMPORT_STEP_BYTES: usize = 14 + 6 + 18;

    fn examples() -> Vec<PathBuf> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut scenes = Vec::new();
        let mut dirs = vec![root];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "cadscene") {
                    scenes.push(path);
                }
            }
        }
        scenes.sort();
        scenes
    }

    fn with(limits: impl FnOnce(&mut Limits)) -> Limits {
        let mut l = Limits::DEFAULT;
        limits(&mut l);
        l
    }

    #[test]
    fn every_example_opens_within_the_default_limits() {
        let scenes = examples();
        assert!(scenes.len() > 20, "{scenes:?}");
        for path in scenes {
            let read = read_scene(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let text = std::fs::read_to_string(&path).unwrap();
            assert_eq!(read.bodies(), decode(&text).unwrap().bodies(), "{}", path.display());
        }
    }

    #[test]
    fn scene_bytes_are_capped_at_the_exact_size() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/threads/m8-fit.cadscene");
        let len = std::fs::metadata(&path).unwrap().len();
        assert!(read_scene_with(&path, &with(|l| l.scene_bytes = len)).is_ok());
        let error = read_scene_with(&path, &with(|l| l.scene_bytes = len - 1)).unwrap_err();
        assert!(error.contains("larger than the"), "{error}");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(decode_with(&text, &with(|l| l.scene_bytes = len)).is_ok());
        assert!(decode_with(&text, &with(|l| l.scene_bytes = len - 1)).is_err());
        assert!(read_text_limited(&path, len - 1).is_err());
        assert_eq!(read_text_limited(&path, len).unwrap(), text);
    }

    #[test]
    fn step_text_is_capped_across_all_imported_bodies() {
        let one = format!("cadscene 9 mm\n{IMPORT}");
        let two = format!("cadscene 9 mm\n{IMPORT}{IMPORT}");
        let exact = with(|l| l.step_bytes = IMPORT_STEP_BYTES);
        assert_eq!(decode_with(&one, &exact).unwrap().bodies().len(), 1);
        assert!(decode_with(&one, &with(|l| l.step_bytes = IMPORT_STEP_BYTES - 1)).is_err());
        // Each import fits on its own; together they don't.
        let error = decode_with(&two, &exact).unwrap_err();
        assert!(error.starts_with("line 7:") && error.contains("STEP"), "{error}");
        let both = with(|l| l.step_bytes = 2 * IMPORT_STEP_BYTES);
        assert_eq!(decode_with(&two, &both).unwrap().bodies().len(), 2);
    }

    /// A block with `depth` Booleans nested inside each other, written by the encoder.
    fn nested_scene(depth: usize) -> String {
        let mut body = Body::new([0.; 3], [2.; 3]).unwrap();
        for level in 1..=depth {
            let size = 2. + 2. * level as f64;
            body = Body::new([0.; 3], [size; 3])
                .unwrap()
                .drawn()
                .with_feature(Feature::Boolean { op: BooleanOp::Union, body: Box::new(body) })
                .unwrap();
        }
        let mut doc = cad_model::Document::default();
        doc.add(body);
        let mut bytes = Vec::new();
        encode(&doc, &mut bytes).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn boolean_nesting_is_capped() {
        let three = nested_scene(3);
        assert_eq!(three.lines().filter(|l| l.trim_start().starts_with("begin ")).count(), 3, "{three}");
        let doc = decode_with(&three, &with(|l| l.boolean_depth = 3)).unwrap();
        assert_eq!(doc.bodies(), decode(&three).unwrap().bodies());
        let error = decode_with(&three, &with(|l| l.boolean_depth = 2)).unwrap_err();
        assert!(error.contains("nest more than 2 deep"), "{error}");
        // A real fixture with one Boolean.
        let jaw = include_str!("../../../examples/parts/keyed-vise-jaw.cadscene");
        assert!(decode_with(jaw, &with(|l| l.boolean_depth = 1)).is_ok());
        assert!(decode_with(jaw, &with(|l| l.boolean_depth = 0)).is_err());
    }
}
