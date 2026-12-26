use cad_occt::OcctKernel;

#[test]
fn mounting_plate_drill_template_matches_the_part_at_full_scale() {
    let doc = cad_io::decode(include_str!(
        "../../../examples/parts/four-hole-mounting-plate.cadscene"
    ))
    .unwrap();
    let kernel = OcctKernel::default();
    let evaluated = kernel.evaluate(&doc.bodies()[0]);
    let evaluated = evaluated.as_ref().as_ref().unwrap();
    let face = evaluated.face_facing([0., 0., 1.]).unwrap();
    let boundary = evaluated.solid().unwrap().face_boundary(face).unwrap();
    let loops = boundary.exact_loops().unwrap();
    let normal = evaluated.mesh.planes[face].unwrap().normal;
    let svg = cad_io::write_drill_template_svg(&loops, normal, "Plate & bracket · Face 1").unwrap();

    assert!(svg.contains(r#"width="210mm" height="297mm" viewBox="0 0 210 297""#));
    assert!(svg.contains("Plate &amp; bracket · Face 1"));
    assert!(svg.contains("Print at 100% and check this is 100 mm"));
    assert!(svg.contains("M 10 285 H 110"));
    assert_eq!(svg.matches(">Ø4 mm</text>").count(), 4);
    assert_eq!(svg.matches("<circle ").count(), 4);
    assert_eq!(svg.matches(" L ").count(), 4);
    assert!(svg.contains("M 81 132") || svg.contains("L 81 132"));
    assert!(svg.contains("M 129 164") || svg.contains("L 129 164"));

    let centres: Vec<_> = svg
        .lines()
        .filter_map(|line| line.strip_prefix(r#"<path class="hole-centre" d=""#))
        .map(|path| {
            let parts: Vec<_> = path.split_whitespace().collect();
            (
                parts[6].parse::<f64>().unwrap(),
                parts[2].parse::<f64>().unwrap(),
            )
        })
        .collect();
    assert_eq!(centres.len(), 4);
    // Two rows, each with 36 mm between centres. The rows are 20 mm apart.
    for (x, y) in [(87., 138.), (123., 138.), (87., 158.), (123., 158.)] {
        assert!(centres
            .iter()
            .any(|(cx, cy)| (cx - x).abs() < 1e-8 && (cy - y).abs() < 1e-8));
    }
}
