use crate::{
    files::prepare_visible_stl,
    params::{LiveEdit, Params},
    templates,
};
use cad_model::{Body, Document, Feature};
use cad_occt::OcctKernel;
use std::{fs, path::PathBuf};

fn rounded_plate(corner: f64, extra: f64, hole: f64) -> Document {
    let mut body = Body::extrude_rectangle([0., 0., 0.], 80., 60., 2.).unwrap();
    body = body
        .with_feature(Feature::Round {
            edges: vec![
                [[0., 0., 0.], [0., 0., 2.], [0., 0., 1.]],
                [[80., 0., 0.], [80., 0., 2.], [80., 0., 1.]],
                [[0., 60., 0.], [0., 60., 2.], [0., 60., 1.]],
                [[80., 60., 0.], [80., 60., 2.], [80., 60., 1.]],
            ],
            size: corner,
            bevel: false,
        })
        .unwrap();
    body = body
        .with_feature(Feature::Push {
            point: [40., 30., 2.],
            normal: [0., 0., 1.],
            distance: extra,
        })
        .unwrap();
    for (x, y) in [(8., 8.), (72., 8.), (8., 52.), (72., 52.)] {
        body = body
            .with_feature(Feature::Hole {
                centre: [x, y, 2.],
                direction: [0., 0., -1.],
                diameter: hole,
            })
            .unwrap();
    }
    let mut doc = Document::from_bodies(vec![body]);
    doc.set_params(vec![
        concat!(
            "template | Mounting plate | A flat 80 x 60 mm plate with four screw holes. ",
            "Pick the thickness, hole size and how round the corners are."
        )
        .into(),
        "value corner 5".into(),
        "value extra 3".into(),
        "value hole 3.4".into(),
        "link corner #0 step 0".into(),
        "link extra #0 step 1".into(),
        "link hole #0 step 2".into(),
        "link hole #0 step 3".into(),
        "link hole #0 step 4".into(),
        "link hole #0 step 5".into(),
        concat!(
            "ui corner 2 10 0.5 mm 5 | Corner rounding | ",
            "Rounder corners are kinder to hands and print more cleanly"
        )
        .into(),
        "ui extra 1 10 0.5 mm 3 | Extra thickness | Added on top of the 2 mm base plate".into(),
        "ui hole 2.5 8 0.1 mm 3.4 | Hole size | 3.4 fits M3 screws, 4.5 fits M4".into(),
    ]);
    doc
}

fn open_box(corner: f64, wall: f64, extra: f64) -> Document {
    let mut body = Body::extrude_rectangle([0., 0., 0.], 60., 40., 30.).unwrap();
    body = body
        .with_feature(Feature::Round {
            edges: vec![
                [[0., 0., 0.], [0., 0., 30.], [0., 0., 15.]],
                [[60., 0., 0.], [60., 0., 30.], [60., 0., 15.]],
                [[0., 40., 0.], [0., 40., 30.], [0., 40., 15.]],
                [[60., 40., 0.], [60., 40., 30.], [60., 40., 15.]],
            ],
            size: corner,
            bevel: false,
        })
        .unwrap();
    body = body
        .with_feature(Feature::Push {
            point: [30., 20., 0.],
            normal: [0., 0., -1.],
            distance: extra,
        })
        .unwrap();
    body = body
        .with_feature(Feature::Shell {
            point: [30., 20., 30.],
            normal: [0., 0., 1.],
            thickness: wall,
        })
        .unwrap();
    let mut doc = Document::from_bodies(vec![body]);
    doc.set_params(vec![
        concat!(
            "template | Open box | A 60 x 40 mm open-top box. ",
            "Pick the height, wall thickness and corner rounding."
        )
        .into(),
        "value corner 6".into(),
        "value wall 2".into(),
        "value extra 10".into(),
        "link corner #0 step 0".into(),
        "link extra #0 step 1".into(),
        "link wall #0 step 2".into(),
        concat!(
            "ui corner 5 15 0.5 mm 6 | Corner rounding | ",
            "Rounder corners are kinder to hands and print more cleanly"
        )
        .into(),
        "ui wall 1.2 4 0.2 mm 2 | Wall thickness | Thicker walls are stronger; 2 mm prints well"
            .into(),
        "ui extra 1 40 1 mm 10 | Extra height | Added to the 30 mm box".into(),
    ]);
    doc
}

#[test]
#[ignore]
fn generate_starter_template_files() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    for (name, doc) in [
        ("mounting-plate", rounded_plate(5., 3., 3.4)),
        ("open-box", open_box(6., 2., 10.)),
    ] {
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        fs::write(root.join(format!("{name}.cadscene")), bytes).unwrap();
    }
}

fn sources() -> Vec<(String, Vec<u8>, Document)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    ["mounting-plate", "open-box"]
        .into_iter()
        .map(|name| {
            let bytes = fs::read(root.join(format!("{name}.cadscene"))).unwrap();
            let doc = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
            (name.to_owned(), bytes, doc)
        })
        .collect()
}

#[test]
fn starter_template_files_decode_with_expected_sliders_and_defaults() {
    for (name, _, doc) in sources() {
        let p = Params::read(&doc);
        let (title, names): (&str, &[&str]) = match name.as_str() {
            "mounting-plate" => ("Mounting plate", &["corner", "extra", "hole"]),
            _ => ("Open box", &["corner", "wall", "extra"]),
        };
        assert_eq!(p.template.as_ref().unwrap().title, title);
        assert_eq!(
            p.ui.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(),
            names
        );
        for ui in &p.ui {
            assert_eq!(p.ui_value(&ui.name), Some(ui.default));
        }
    }
}

#[test]
fn starter_template_sliders_rebuild_at_minimum_and_maximum() {
    let kernel = OcctKernel::default();
    for (name, bytes, _) in sources() {
        let baseline =
            Params::read(&cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap()).ui;
        for ui in &baseline {
            for value in [ui.min, ui.max] {
                let mut changed = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
                let mut p = Params::read(&changed);
                p.set_ui(&ui.name, value);
                p.commit(&mut changed, &kernel, "Boundary slider")
                    .unwrap_or_else(|e| panic!("{}={value}: {e}", ui.name));
                kernel
                    .evaluate(&changed.bodies()[0])
                    .as_ref()
                    .as_ref()
                    .unwrap_or_else(|e| panic!("{name} {}={value}: {e}", ui.name));
            }
        }
    }
}

#[test]
fn starter_template_drag_is_one_undo_step_and_restores_original() {
    let kernel = OcctKernel::default();
    for (_, _, mut doc) in sources() {
        let before_params = doc.params().to_vec();
        let before_bodies = doc.bodies().to_vec();
        let depth = doc.history_depth();
        let ui = Params::read(&doc).ui[0].clone();
        let mut drag = LiveEdit::begin(&doc);
        let mut p = Params::read(&doc);
        for n in 1..=3 {
            p.set_ui(&ui.name, ui.default + ui.step * n as f64);
            drag.update(&p, &mut doc, &kernel).unwrap();
        }
        drag.finish(&p, &mut doc, &kernel, "Slider drag").unwrap();
        assert_eq!(doc.history_depth(), depth + 1);
        assert!(doc.undo());
        assert_eq!(doc.params(), before_params);
        assert_eq!(doc.bodies(), before_bodies);
    }
}

#[test]
fn mounting_plate_holes_remain_through_at_extra_height_limits() {
    let kernel = OcctKernel::default();
    for extra in [1., 10.] {
        let mut doc = sources()
            .into_iter()
            .find(|(n, _, _)| n == "mounting-plate")
            .unwrap()
            .2;
        let mut p = Params::read(&doc);
        p.set_ui("extra", extra);
        p.commit(&mut doc, &kernel, "Extra thickness").unwrap();
        let volume = kernel
            .evaluate(&doc.bodies()[0])
            .as_ref()
            .as_ref()
            .unwrap()
            .facts
            .volume;
        let corner: f64 = p.value("corner").unwrap();
        let radius: f64 = p.value("hole").unwrap() / 2.;
        let area = 80. * 60.
            - (4. - std::f64::consts::PI) * corner * corner
            - 4. * std::f64::consts::PI * radius * radius;
        let expected = area * (2. + extra);
        assert!(
            (volume - expected).abs() / expected < 1e-3,
            "got {volume}, expected {expected}"
        );
    }
}

#[test]
fn starter_template_parts_export_nonempty_stl_with_triangles() {
    let kernel = OcctKernel::default();
    for (name, _, doc) in sources() {
        let (bytes, check, _) = prepare_visible_stl(&doc, &kernel).unwrap();
        assert!(!bytes.is_empty());
        assert!(check.triangles > 0);
        let path =
            std::env::temp_dir().join(format!("plonk-template-{name}-{}.stl", std::process::id()));
        fs::write(&path, bytes).unwrap();
        assert!(fs::metadata(&path).unwrap().len() > 0);
        let _ = fs::remove_file(path);
    }
}

#[test]
fn starter_template_tests_do_not_modify_the_files_and_gallery_lists_templates() {
    let before = sources()
        .into_iter()
        .map(|(n, b, _)| (n, b))
        .collect::<Vec<_>>();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    let entries = templates::list(&root);
    assert_eq!(
        entries.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(),
        ["GRIDHAUS drawer cell", "Hinged door", "Mounting plate", "Open box"]
    );
    for (name, bytes) in before {
        assert_eq!(
            fs::read(root.join(format!("{name}.cadscene"))).unwrap(),
            bytes
        );
    }
}
