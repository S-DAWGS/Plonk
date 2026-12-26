//! Timings for the slow or per-frame jobs. Skipped in normal test runs; run
//! each on its own in a release build:
//!
//! ```text
//! cargo test --release -p cad-view perf_ -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Every test warms up once, then prints three timed runs as `PERF name: a, b, c`
//! (milliseconds).

use crate::plop_seam_tests::{example_scenes, open};
use crate::plop_seam_tests::kernel as new_kernel;
use std::hint::black_box;
use std::time::Instant;

pub(crate) fn report(name: &str, mut job: impl FnMut()) {
    job();
    let runs: Vec<String> = (0..3)
        .map(|_| {
            let start = Instant::now();
            job();
            format!("{:.3}", start.elapsed().as_secs_f64() * 1000.)
        })
        .collect();
    println!("PERF {name}: {} ms", runs.join(", "));
}

fn scene_text(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[test]
#[ignore = "timing: run on its own in a release build"]
fn perf_open_and_rebuild_every_example_scene() {
    let scenes = example_scenes();
    let texts: Vec<String> = scenes.iter().map(|p| scene_text(p)).collect();
    report("open (decode) all example scenes", || {
        for text in &texts {
            black_box(cad_io::decode(text).unwrap());
        }
    });
    let docs: Vec<_> = scenes.iter().map(|p| open(p)).collect();
    report("rebuild all bodies, cold kernel", || {
        let kernel = new_kernel();
        for doc in &docs {
            for body in doc.bodies() {
                black_box(kernel.evaluate(body));
            }
        }
    });
    // Per scene, once, so the slowest scene shows.
    for (path, doc) in scenes.iter().zip(&docs) {
        let kernel = new_kernel();
        let start = Instant::now();
        for body in doc.bodies() {
            black_box(kernel.evaluate(body));
        }
        println!(
            "PERF   rebuild {}: {:.3} ms ({} bodies)",
            path.file_name().unwrap().to_string_lossy(),
            start.elapsed().as_secs_f64() * 1000.,
            doc.bodies().len()
        );
    }
}

#[test]
#[ignore = "timing: run on its own in a release build"]
fn perf_schematic_tidy() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let text = std::fs::read_to_string(root.join("usb-led-board.cassch")).unwrap();
    let schematic = cad_sch::decode(&text).unwrap();
    report("schematic Tidy, usb-led-board.cassch", || {
        let mut s = schematic.clone();
        black_box(s.tidy(cad_sch::Spacing::Spread).unwrap());
    });
    // The example is small, so also a 120-part design (as in cad-sch's own test).
    let mut big = cad_sch::Schematic::default();
    for k in 0..120 {
        big.place("R_0805", [(k % 12) * 20, (k / 12) * 20]).unwrap();
    }
    let pin = |s: &cad_sch::Schematic, r: &str, k: usize| {
        let symbol = s.symbols.iter().find(|x| x.reference == r).unwrap();
        symbol.pin_at(&symbol.pins()[k])
    };
    for k in 0..119 {
        let (a, b) = (pin(&big, &format!("R{}", k + 1), 1), pin(&big, &format!("R{}", k + 2), 0));
        big.wire(a, b);
    }
    report("schematic Tidy, 120 parts", || {
        let mut s = big.clone();
        black_box(s.tidy(cad_sch::Spacing::Spread).unwrap());
    });
}

#[test]
#[ignore = "timing: run on its own in a release build"]
fn perf_board_tidy_and_routing() {
    let doc = open(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/usb-led-board.cadscene"));
    let pcb = crate::board::scene_board(&doc).expect("the example has a board");
    report("board Tidy (parts), usb-led-board", || {
        let mut p = pcb.clone();
        black_box(cad_sch::tidy_board(&mut p, cad_sch::Spacing::Spread).unwrap());
    });
    report("board Tidy wiring (route), usb-led-board", || {
        let mut p = pcb.clone();
        black_box(cad_sch::route::tidy_wiring(&mut p).unwrap());
    });
}

#[test]
#[ignore = "timing: run on its own in a release build"]
fn perf_slice_preview() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let doc = open(&root.join("mounting-block.cadscene"));
    let kernel = new_kernel();
    let body = &doc.bodies()[0];
    report("slice preview: body triangles (cold mesh)", || {
        let kernel = new_kernel();
        black_box(crate::print_preview::body_triangles(&kernel, body));
    });
    let tris = crate::print_preview::body_triangles(&kernel, body);
    report("slice preview: layer lines at 0.2 mm", || {
        black_box(crate::print_preview::layer_lines(&tris, 0.2, 5000));
    });
}

#[test]
#[ignore = "timing: run on its own in a release build"]
fn perf_simulation_panel_signature_per_frame() {
    // The out-of-date check runs every frame while the Simulation panel is open.
    for name in ["usb-led-board.cadscene", "switch-enclosure.cadscene"] {
        let doc = open(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples").join(name));
        let mut cache = crate::sim_hub::SceneSignature::default();
        report(&format!("sim panel signature, 100 frames, uncached hash: {name}"), || {
            for _ in 0..100 {
                black_box(crate::sim_hub::scene_signature(&doc.bodies()));
            }
        });
        report(&format!("sim panel signature, 100 frames, cached: {name}"), || {
            for _ in 0..100 {
                black_box(cache.of(&doc));
            }
        });
    }
}

#[test]
#[ignore = "timing: run on its own in a release build"]
fn perf_where_the_thread_rebuild_goes() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/threads");
    let doc = open(&root.join("m8-fit.cadscene"));
    let kernel = new_kernel();
    for body in doc.bodies() {
        let start = Instant::now();
        let evaluated = kernel.evaluate(body);
        println!("PERF   m8 body evaluate: {:.1} ms", start.elapsed().as_secs_f64() * 1000.);
        let ok = evaluated.as_ref().as_ref().unwrap();
        let solid = ok.solid().unwrap();
        let start = Instant::now();
        black_box(solid.facts().unwrap());
        println!("PERF   m8 facts: {:.1} ms", start.elapsed().as_secs_f64() * 1000.);
        let start = Instant::now();
        black_box(solid.tessellate(Default::default()).unwrap());
        println!("PERF   m8 tessellate: {:.1} ms", start.elapsed().as_secs_f64() * 1000.);
        let start = Instant::now();
        black_box(solid.edges().unwrap());
        println!("PERF   m8 edges: {:.1} ms", start.elapsed().as_secs_f64() * 1000.);
    }
}

#[test]
#[ignore = "timing: run on its own in a release build"]
fn perf_where_the_board_rebuild_goes() {
    let doc = open(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/usb-led-board.cadscene"));
    let kernel = new_kernel();
    for (i, body) in doc.bodies().iter().enumerate() {
        let start = Instant::now();
        let evaluated = kernel.evaluate(body);
        println!("PERF   board body {i}: {:.1} ms, {} features, ok={}", start.elapsed().as_secs_f64() * 1000., body.features().len(), evaluated.is_ok());
    }
}
