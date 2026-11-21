use cad_model::{Document, Tessellator};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Allocate a fresh snapshot name. Concurrent saves cannot replace an earlier file.
pub fn save(
    doc: &Document,
    kernel: &impl Tessellator,
    obj: bool,
    dir: &Path,
) -> io::Result<PathBuf> {
    let mut bytes = Vec::new();
    let ext = if obj {
        cad_io::write_obj(doc, kernel, &mut bytes)?;
        "obj"
    } else {
        cad_io::encode(doc, &mut bytes)?;
        "cadscene"
    };
    write_fresh(dir, ext, &bytes)
}

/// Write a binary STL of every body, then read the file back and measure it.
pub fn export_stl(
    doc: &Document,
    kernel: &impl Tessellator,
    dir: &Path,
) -> io::Result<(PathBuf, cad_io::StlCheck)> {
    let mut bytes = Vec::new();
    cad_io::write_stl(doc, kernel, &mut bytes)?;
    let path = write_fresh(dir, "stl", &bytes)?;
    let triangles = cad_io::read_stl(&fs::read(&path)?).map_err(io::Error::other)?;
    Ok((path, cad_io::check_stl(&triangles)))
}

fn write_fresh(dir: &Path, ext: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    for number in 1..=u32::MAX {
        let path = dir.join(format!("workbench-{number}.{ext}"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
                    drop(file);
                    fs::remove_file(&path)?;
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("snapshot names exhausted"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_reopens_and_preserves_existing_output() {
        let dir = std::env::temp_dir().join(format!(
            "cad-snapshot-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("workbench-1.cadscene"), "existing").unwrap();
        let doc = cad_io::decode(cad_io::DEMO).unwrap();
        let path = save(&doc, &cad_model::BoxKernel, false, &dir).unwrap();
        assert_eq!(
            cad_io::decode(&fs::read_to_string(path).unwrap())
                .unwrap()
                .bodies(),
            doc.bodies()
        );
        assert_eq!(
            fs::read_to_string(dir.join("workbench-1.cadscene")).unwrap(),
            "existing"
        );
        assert!(
            fs::read_to_string(save(&doc, &cad_model::BoxKernel, true, &dir).unwrap())
                .unwrap()
                .contains("o Body_2")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
