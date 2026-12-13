use cad_model::Document;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Allocate a fresh snapshot name. Concurrent saves cannot replace an earlier file.
/// An OBJ snapshot fails, writing nothing, if Open CASCADE cannot build a body:
/// its mesh would be the viewport's stand-in box, not the part.
pub fn save(doc: &Document, kernel: &dyn cad_plop::Plop, obj: bool, dir: &Path) -> io::Result<PathBuf> {
    let mut bytes = Vec::new();
    let ext = if obj {
        for (id, body) in doc.ids().zip(doc.bodies()) {
            if let Err(error) = kernel.check(body) {
                let name = doc.body_info(id).name;
                return Err(io::Error::other(format!("{name}: {error}")));
            }
        }
        cad_io::write_obj(doc, &cad_plop::Shown(kernel), &mut bytes)?;
        "obj"
    } else {
        cad_io::encode(doc, &mut bytes)?;
        "cadscene"
    };
    write_fresh(dir, ext, &bytes)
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
    use cad_occt::OcctKernel;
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
        let path = save(&doc, &OcctKernel::default(), false, &dir).unwrap();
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
            fs::read_to_string(save(&doc, &OcctKernel::default(), true, &dir).unwrap())
                .unwrap()
                .contains("o Body_2")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    /// Open CASCADE can't build this body, so the viewport shows a stand-in box.
    /// An OBJ snapshot must fail rather than save that box as the part.
    #[test]
    fn obj_snapshot_refuses_a_body_open_cascade_cannot_build() {
        use cad_model::{Body, Curve, Feature, Profile};
        let z = [0., 0., 1.];
        let far = Profile {
            curves: vec![Curve::Circle {
                centre: [50., 50., 8.],
                normal: z,
                radius: 2.,
            }],
            normal: z,
        };
        let body = Body::extrude_rectangle([0.; 3], 20., 10., 8.)
            .unwrap()
            .with_feature(Feature::Extrude {
                profile: far,
                distance: 5.,
            })
            .unwrap();
        let doc = Document::from_bodies(vec![body]);
        let dir = std::env::temp_dir().join(format!(
            "cad-snapshot-guard-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let result = save(&doc, &OcctKernel::default(), true, &dir);
        let written = fs::read_dir(&dir).unwrap().count();
        fs::remove_dir_all(&dir).unwrap();
        let error = result
            .expect_err("OBJ snapshot saved a stand-in box")
            .to_string();
        assert!(
            error.contains("Extrude (step 1) does not touch the body"),
            "{error}"
        );
        assert_eq!(written, 0, "a file was written");
    }
}
