//! When Open CASCADE cannot build a body, the viewport shows a simple stand-in box.
//! Exports must fail instead of writing that box as if it were the real part.
use cad_model::{Body, Curve, Document, Feature, Profile};
use std::{fs, process::Command};

/// A 20 × 10 × 8 block with a boss sketched away from it, which Open CASCADE rejects.
fn stray_boss_scene() -> Document {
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
    Document::from_bodies(vec![body])
}

#[test]
fn export_obj_refuses_a_body_open_cascade_cannot_build() {
    let dir = std::env::temp_dir().join(format!("cad-cli-export-guard-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let scene = dir.join("stray-boss.cadscene");
    let mut text = Vec::new();
    cad_io::encode(&stray_boss_scene(), &mut text).unwrap();
    fs::write(&scene, text).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cad-cli"))
        .arg("export-obj")
        .arg(&scene)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    fs::remove_dir_all(&dir).unwrap();

    assert!(!output.status.success(), "export-obj succeeded: {stderr}");
    assert!(
        stderr.contains("Extrude (step 1) does not touch the body"),
        "{stderr}"
    );
    assert!(
        output.stdout.is_empty(),
        "wrote OBJ anyway:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn check_stl_refuses_disjoint_inward_shell_but_accepts_a_cavity() {
    use cad_model::{BoxKernel, Mesh, Tessellator};
    struct ReversedSmall;
    impl Tessellator for ReversedSmall {
        fn tessellate(&self, body: &Body) -> Mesh {
            let mut mesh = BoxKernel.tessellate(body);
            if body.size() == [1.; 3] {
                for triangle in &mut mesh.triangles { triangle.swap(1, 2); }
            }
            mesh
        }
    }
    let folder = std::env::temp_dir().join(format!("cad-cli-shell-guard-{}-{}",
        std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&folder).unwrap();
    let path = folder.join("shell.stl");
    for (at, valid) in [([20., 0., 0.], false), ([2.; 3], true)] {
        let doc = Document::from_bodies(vec![Body::new([0.; 3], [10.; 3]).unwrap(), Body::new(at, [1.; 3]).unwrap()]);
        let mut bytes = Vec::new();
        // Raw STL intentionally bypasses the checked writer, as an imported file may.
        cad_io::write_stl(&doc, &ReversedSmall, &mut bytes).unwrap();
        fs::write(&path, bytes).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_cad-cli")).arg("check-stl").arg(&path).output().unwrap();
        assert_eq!(output.status.success(), valid, "{:?}", output);
        if !valid {
            assert!(String::from_utf8_lossy(&output.stderr).contains("inward-facing shell"));
        }
    }
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&folder).unwrap();
}
