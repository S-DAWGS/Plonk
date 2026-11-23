//! Run with `cargo run --release -p cad-fit --example switch_enclosure`.
//! Builds the demo enclosure, then asks the API the Motion Studio questions.
use cad_fit::{check, demo, sweep, Part};
use cad_model::Tessellator;
use cad_occt::OcctKernel;

fn main() {
    let kernel = OcctKernel::default();
    let (doc, study) = demo::switch_enclosure();
    let name = |id| ["base", "lid", "knob"][doc.index_of(id).unwrap()];
    let parts: Vec<Part> = doc
        .ids()
        .zip(doc.bodies())
        .map(|(id, body)| Part::new(id, &kernel.shared_mesh(body)))
        .collect();

    let at_rest = check(&parts);
    if let Some(gap) = at_rest.clearance {
        println!(
            "As modelled: tightest gap {:.3} mm ({} – {})",
            gap.mm,
            name(gap.parts[0]),
            name(gap.parts[1])
        );
    }
    for hit in &at_rest.collisions {
        let [x, y, z] = hit.location;
        println!(
            "  collision {} – {} at ({x:.1}, {y:.1}, {z:.1})",
            name(hit.parts[0]),
            name(hit.parts[1])
        );
    }

    for (id, joint) in &study.joints {
        let mesh = kernel.shared_mesh(&doc.bodies()[doc.index_of(*id).unwrap()]);
        let others: Vec<Part> = doc
            .ids()
            .zip(doc.bodies())
            .filter(|(other, _)| other != id && study.joint(*other).is_none())
            .map(|(other, body)| Part::new(other, &kernel.shared_mesh(body)))
            .collect();
        let start = std::time::Instant::now();
        let result = sweep(*id, &mesh, joint, &others, 100);
        let (from, to) = joint.limits();
        println!(
            "\n{} moves {from}{u} → {to}{u} ({} samples, {:.0} ms)",
            name(*id),
            result.samples.len(),
            start.elapsed().as_secs_f64() * 1000.,
            u = joint.unit()
        );
        if let Some((value, gap)) = result.tightest {
            println!(
                "  tightest {:.3} mm at {value:.1}{}, against {}",
                gap.mm,
                joint.unit(),
                name(gap.parts[1])
            );
        }
        match &result.first_collision {
            Some(first) => {
                let [x, y, z] = first.collisions[0].location;
                println!(
                    "  first collision at {:.2}{}: {} – {} at ({x:.1}, {y:.1}, {z:.1})",
                    first.value,
                    joint.unit(),
                    name(first.collisions[0].parts[0]),
                    name(first.collisions[0].parts[1])
                );
            }
            None => println!("  no collision"),
        }
    }
}
