use cad_model::Document;
use cad_occt::OcctKernel;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const VOLUME_TOLERANCE_MM3: f64 = 1e-6;
const STL_RELATIVE_TOLERANCE: f64 = 0.005;

fn scenes_in(directory: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("read fixture directory {}: {error}", directory.display()));
    let mut scenes: Vec<_> = entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "cadscene") && path.is_file())
        .collect();
    scenes.sort();
    assert!(
        !scenes.is_empty(),
        "{} has no .cadscene fixtures",
        directory.display()
    );
    scenes
}

fn examples() -> impl Iterator<Item = PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    scenes_in(&root)
        .into_iter()
        .chain(scenes_in(&root.join("parts")))
        .chain(scenes_in(&root.join("profile-tools")))
        .chain(scenes_in(&root.join("threads")))
        .chain(scenes_in(&root.join("logo")))
}

fn read_scene(path: &Path) -> (String, Document) {
    let text =
        fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let document =
        cad_io::decode(&text).unwrap_or_else(|error| panic!("decode {}: {error}", path.display()));
    assert!(
        !document.bodies().is_empty(),
        "{} has no bodies",
        path.display()
    );
    (text, document)
}

fn expected_volume(text: &str, path: &Path) -> Option<f64> {
    let value = text.lines().find_map(|line| {
        line.trim_start()
            .strip_prefix('#')?
            .trim_start()
            .split_once("Expected volume: ")?
            .1
            .split_once(" mm³")
            .map(|(value, _)| value)
    });
    let volume = value.map(|value| {
        let parsed: f64 = value.parse().unwrap_or_else(|error| {
            panic!(
                "{} has invalid expected volume {value:?}: {error}",
                path.display()
            )
        });
        assert!(
            parsed.is_finite() && parsed > 0.,
            "{} has invalid expected volume {parsed}",
            path.display()
        );
        parsed
    });
    if path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "parts" || name == "profile-tools")
    {
        assert!(
            volume.is_some(),
            "{} is missing its expected volume comment",
            path.display()
        );
    }
    volume
}

#[test]
fn scene_round_trip_preserves_model_and_outliner() {
    for path in examples() {
        let (_, document) = read_scene(&path);
        let path = path.display();
        let mut bytes = Vec::new();
        cad_io::encode(&document, &mut bytes)
            .unwrap_or_else(|error| panic!("encode {path}: {error}"));
        let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap())
            .unwrap_or_else(|error| panic!("decode normalized {path}: {error}"));

        assert_eq!(reopened.bodies(), document.bodies(), "{path}: bodies");
        assert_eq!(reopened.layers(), document.layers(), "{path}: layers");
        assert_eq!(
            reopened.curves(),
            document.curves(),
            "{path}: sketch curves"
        );
        for (before, after) in document.ids().zip(reopened.ids()) {
            assert_eq!(
                document.body_info(before),
                reopened.body_info(after),
                "{path}: body metadata"
            );
        }
        assert_eq!(
            document.sketches().len(),
            reopened.sketches().len(),
            "{path}: sketch count"
        );
        for ((before, before_members), (after, after_members)) in
            document.sketches().into_iter().zip(reopened.sketches())
        {
            assert_eq!(before_members, after_members, "{path}: sketch grouping");
            assert_eq!(
                document.sketch_info(before),
                reopened.sketch_info(after),
                "{path}: sketch metadata"
            );
        }
    }
}

fn export_and_check(doc: &Document, kernel: &OcctKernel, label: &str) -> cad_io::StlCheck {
    let mut bytes = Vec::new();
    let count = cad_io::write_stl(doc, kernel, &mut bytes)
        .unwrap_or_else(|error| panic!("export STL for {label}: {error}"));
    let triangles =
        cad_io::read_stl(&bytes).unwrap_or_else(|error| panic!("read STL for {label}: {error}"));
    assert!(count > 0, "{label}: empty STL");
    assert_eq!(
        triangles.len(),
        count as usize,
        "{label}: STL triangle count"
    );
    cad_io::check_stl(&triangles)
}

fn check_mesh_volume(stl: &cad_io::StlCheck, volume: f64, label: &str) {
    let error = (stl.volume - volume).abs();
    assert!(
        stl.volume > 0. && error <= volume * STL_RELATIVE_TOLERANCE,
        "{label}: STL volume {:.9} mm³ differs from OCCT {volume:.9} mm³ by {error:.9} mm³",
        stl.volume
    );
}

#[test]
fn examples_evaluate_and_export_closed_stl() {
    for path in examples() {
        let (text, document) = read_scene(&path);
        let expected = expected_volume(&text, &path);
        let label = path.display().to_string();
        let kernel = OcctKernel::default();
        let mut volume = 0.;
        for (index, body) in document.bodies().iter().enumerate() {
            let evaluated = kernel.evaluate(body);
            let evaluated = evaluated
                .as_ref()
                .as_ref()
                .unwrap_or_else(|error| panic!("{label}: body {}: {error}", index + 1));
            let facts = &evaluated.facts;
            assert!(facts.valid, "{label}: invalid body {}", index + 1);
            assert_eq!(
                facts.solids,
                1,
                "{label}: solid count for body {}",
                index + 1
            );
            assert!(
                facts.volume.is_finite() && facts.volume > 0.,
                "{label}: invalid volume for body {}",
                index + 1
            );

            assert!(
                facts.shells > 0 && facts.closed_shells == facts.shells,
                "{label}: open OCCT shell on body {}",
                index + 1
            );
            if document.bodies().len() > 1 {
                let body_label = format!("{label}: STL for body {}", index + 1);
                let single = Document::from_bodies(vec![body.clone()]);
                let stl = export_and_check(&single, &kernel, &body_label);
                assert!(
                    stl.closed && stl.oriented,
                    "{body_label}: invalid STL topology"
                );
                check_mesh_volume(&stl, facts.volume, &body_label);
            }
            volume += facts.volume;
        }
        if let Some(expected) = expected {
            assert!(
                (volume - expected).abs() <= VOLUME_TOLERANCE_MM3,
                "{label}: OCCT volume {volume:.9} mm³, expected {expected:.9} mm³"
            );
        }

        let stl = export_and_check(&document, &kernel, &label);
        check_mesh_volume(&stl, volume, &label);
        println!(
            "{label}: {:.9} mm³ kernel, {:.9} mm³ STL, {} triangles, closed={}, oriented={}",
            volume, stl.volume, stl.triangles, stl.closed, stl.oriented
        );
        // The original bracket places two closed bodies on the same edge.
        // Its scene-wide STL welds that edge into a non-manifold seam (see FOUND_BUGS.md).
        // Its individual bodies and the scene-wide volume still have to pass above.
        if !path.ends_with("examples/bracket.cadscene") {
            assert!(
                stl.closed && stl.oriented,
                "{label}: open or inconsistently oriented STL"
            );
        }
    }
}

#[test]
fn cli_check_accepts_each_example() {
    for path in examples() {
        let output = Command::new(env!("CARGO_BIN_EXE_cad-cli"))
            .arg("check")
            .arg(&path)
            .output()
            .unwrap_or_else(|error| panic!("run cad-cli check on {}: {error}", path.display()));
        assert!(
            output.status.success(),
            "cad-cli check {} exited {}\nstdout:\n{}\nstderr:\n{}",
            path.display(),
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }
}

#[test]
fn printable_export_rejects_the_touching_bracket_and_accepts_its_union() {
    let raw = cad_io::decode(cad_io::DEMO).unwrap();
    let kernel = OcctKernel::default();
    let error = cad_io::prepare_stl(&raw, &kernel).unwrap_err();
    assert!(error.contains("Combine touching bodies with Union"));
    let united = raw.bodies()[0]
        .drawn()
        .with_feature(cad_model::Feature::Boolean {
            op: cad_model::BooleanOp::Union,
            body: Box::new(raw.bodies()[1].clone()),
        })
        .unwrap();
    let fused = Document::from_bodies(vec![united]);
    assert!(kernel.evaluate(&fused.bodies()[0]).is_ok());
    let (_, stl) = cad_io::prepare_stl(&fused, &kernel).unwrap();
    assert!(stl.closed && stl.oriented);
    assert!((stl.volume - 14_976.).abs() < 1e-6);
}
