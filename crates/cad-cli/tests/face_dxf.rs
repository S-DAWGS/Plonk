//! Face → DXF: exact lines, arcs and circles in the face's own plane, and a clear
//! refusal for curves DXF lines and arcs can't hold.
use cad_model::{spline_through, Body, Profile};
use cad_occt::OcctKernel;

fn export(scene: &str, direction: [f64; 3]) -> (String, cad_io::DxfSummary) {
    let doc = cad_io::decode(scene).unwrap();
    let kernel = OcctKernel::default();
    let evaluated = kernel.evaluate(&doc.bodies()[0]);
    let evaluated = evaluated.as_ref().as_ref().unwrap();
    let face = evaluated.face_facing(direction).unwrap();
    let boundary = evaluated.solid().unwrap().face_boundary(face).unwrap();
    let loops = boundary.exact_loops().unwrap();
    let normal = evaluated.mesh.planes[face].unwrap().normal;
    cad_io::write_face_dxf(&loops, normal)
}

/// (code, value) pairs of a DXF, for reading numbers back.
fn pairs(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .chunks(2)
        .map(|c| (c[0].trim().to_string(), c[1].trim().to_string()))
        .collect()
}

#[test]
fn mounting_plate_flat_and_tilted() {
    let flat = include_str!("../../../examples/fixtures/mounting-plate.cadscene");
    let tilted = include_str!("../../../examples/fixtures/mounting-plate-tilted.cadscene");
    let tilt = [
        0.17101007166283433,
        -0.46984631039295416,
        0.8660254037844387,
    ];
    for (scene, up) in [(flat, [0., 0., 1.]), (tilted, tilt)] {
        let (text, s) = export(scene, up);
        assert_eq!((s.lines, s.arcs, s.circles, s.holes), (4, 0, 4, 4));
        assert!(
            (s.width - 60.).abs() < 1e-9 && (s.height - 40.).abs() < 1e-9,
            "{s:?}"
        );
        // Circles: Ø4 at 5 mm from the edges.
        let p = pairs(&text);
        let mut centres = Vec::new();
        for (i, (code, value)) in p.iter().enumerate() {
            if code == "0" && value == "CIRCLE" {
                let get = |c: &str| {
                    p[i..]
                        .iter()
                        .find(|(k, _)| k == c)
                        .unwrap()
                        .1
                        .parse::<f64>()
                        .unwrap()
                };
                assert!((get("40") - 2.).abs() < 1e-12);
                centres.push((get("10"), get("20")));
            }
        }
        assert_eq!(centres.len(), 4);
        for want in [(5., 5.), (5., 35.), (55., 5.), (55., 35.)] {
            assert!(
                centres
                    .iter()
                    .any(|got| (got.0 - want.0).abs() < 1e-9 && (got.1 - want.1).abs() < 1e-9),
                "{want:?} in {centres:?}"
            );
        }
        assert!(text.contains("$INSUNITS\n70\n4\n"), "millimetres");
    }
}

#[test]
fn rounded_corners_export_as_arcs() {
    let scene = include_str!("../../../examples/fixtures/mounting-plate-rounded.cadscene");
    let (text, s) = export(scene, [0., 0., 1.]);
    assert_eq!((s.lines, s.arcs, s.circles), (4, 4, 4));
    assert!(
        (s.width - 60.).abs() < 1e-9 && (s.height - 40.).abs() < 1e-9,
        "{s:?}"
    );
    // Every arc is a quarter turn of radius 5, counter-clockwise in DXF terms.
    let p = pairs(&text);
    for (i, (code, value)) in p.iter().enumerate() {
        if code == "0" && value == "ARC" {
            let get = |c: &str| {
                p[i..]
                    .iter()
                    .find(|(k, _)| k == c)
                    .unwrap()
                    .1
                    .parse::<f64>()
                    .unwrap()
            };
            assert!((get("40") - 5.).abs() < 1e-12);
            let sweep = (get("51") - get("50")).rem_euclid(360.);
            assert!((sweep - 90.).abs() < 1e-9, "sweep {sweep}");
        }
    }
}

#[test]
fn spline_edges_are_refused_with_their_kind() {
    let outline = spline_through(
        &[[0., 0., 0.], [30., -4., 0.], [40., 20., 0.], [5., 25., 0.]],
        true,
    );
    let body = Body::extrude_profile(
        Profile {
            curves: outline,
            normal: [0., 0., 1.],
        },
        3.,
    )
    .unwrap();
    let kernel = OcctKernel::default();
    let evaluated = kernel.evaluate(&body);
    let evaluated = evaluated.as_ref().as_ref().unwrap();
    let face = evaluated.face_facing([0., 0., 1.]).unwrap();
    let boundary = evaluated.solid().unwrap().face_boundary(face).unwrap();
    assert!(boundary.exact_loops().is_none());
    let bad = boundary.unsupported();
    assert_eq!(bad.len(), 4);
    assert!(
        bad.iter()
            .all(|(l, kind, _)| *l == 0 && kind.contains("curve")),
        "{bad:?}"
    );
}
