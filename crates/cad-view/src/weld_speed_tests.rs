//! How fast each engine's weld is, on every example scene. Skipped in normal
//! test runs; run it on its own in a release build:
//!
//! ```text
//! cargo test --release -p cad-view weld_speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Both welds get the same Open CASCADE triangles and must give the same mesh
//! before anything is timed. Engines take turns going first, and each result is
//! the median of several rounds, so a busy machine skews both the same way.

use crate::plop_seam_tests::{example_scenes, open};
use cad_occt::{weld_with, OcctKernel, Tolerance};
use cad_plop::Engine;
use std::hint::black_box;
use std::time::{Duration, Instant};

const ROUNDS: usize = 9;
const REPEATS: u32 = 20;

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() / 2]
}

/// Average time of one weld, over `REPEATS` welds.
fn time_weld(corners: &[f64], engine: Engine) -> Duration {
    let start = Instant::now();
    for _ in 0..REPEATS {
        black_box(weld_with(black_box(corners), engine).unwrap());
    }
    start.elapsed() / REPEATS
}

fn ratio(plop: Duration, occt: Duration) -> f64 {
    plop.as_secs_f64() / occt.as_secs_f64()
}

#[test]
#[ignore = "speed measurement: run on its own in a release build"]
fn weld_speed() {
    let scenes = example_scenes();
    let finer = Tolerance {
        linear: Tolerance::default().linear / 20.,
        angular: Tolerance::default().angular / 4.,
    };
    for (label, tolerance) in [
        ("normal detail", Tolerance::default()),
        ("20x finer", finer),
    ] {
        let (mut triangles, mut bodies) = (0, 0);
        let (mut occt_total, mut plop_total) = (Duration::ZERO, Duration::ZERO);
        let mut biggest = (0, Duration::ZERO, Duration::ZERO, String::new());
        for path in &scenes {
            let doc = open(path);
            let kernel = OcctKernel::default();
            for body in doc.bodies() {
                let evaluated = kernel.evaluate(body);
                let built = evaluated.as_ref().as_ref();
                let solid = built
                    .map_err(String::clone)
                    .and_then(|e| e.solid())
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                let corners = solid.corners(tolerance).unwrap();
                assert_eq!(
                    weld_with(&corners, Engine::Occt).unwrap(),
                    weld_with(&corners, Engine::Plop).unwrap(),
                    "{}: the welds differ",
                    path.display()
                );
                let (mut occt, mut plop) = (Vec::new(), Vec::new());
                for round in 0..ROUNDS {
                    if round % 2 == 0 {
                        occt.push(time_weld(&corners, Engine::Occt));
                        plop.push(time_weld(&corners, Engine::Plop));
                    } else {
                        plop.push(time_weld(&corners, Engine::Plop));
                        occt.push(time_weld(&corners, Engine::Occt));
                    }
                }
                let (occt, plop, count) = (median(occt), median(plop), corners.len() / 9);
                triangles += count;
                bodies += 1;
                occt_total += occt;
                plop_total += plop;
                if count > biggest.0 {
                    biggest = (
                        count,
                        occt,
                        plop,
                        path.file_stem().unwrap().to_string_lossy().into(),
                    );
                }
            }
        }
        println!(
            "Weld, {label}: {bodies} bodies, {triangles} triangles. C++ {occt_total:?}, Plop {plop_total:?}, Plop/C++ {:.2}",
            ratio(plop_total, occt_total)
        );
        println!(
            "  Biggest: {} ({} triangles). C++ {:?}, Plop {:?}, Plop/C++ {:.2}",
            biggest.3,
            biggest.0,
            biggest.1,
            biggest.2,
            ratio(biggest.2, biggest.1)
        );
    }

    // A full rebuild of every body: shape, triangles and weld, as after an edit.
    let mut totals = [Vec::new(), Vec::new()];
    for round in 0..7 {
        let order = if round % 2 == 0 {
            [Engine::Occt, Engine::Plop]
        } else {
            [Engine::Plop, Engine::Occt]
        };
        for engine in order {
            let start = Instant::now();
            for path in &scenes {
                let doc = open(path);
                let kernel = OcctKernel::with_engine(engine);
                for body in doc.bodies() {
                    black_box(kernel.evaluate(body));
                }
            }
            totals[usize::from(engine == Engine::Plop)].push(start.elapsed());
        }
    }
    let [occt, plop] = totals.map(median);
    println!(
        "Full rebuild, {} scenes: C++ weld {occt:?}, Plop weld {plop:?}, Plop/C++ {:.3}",
        scenes.len(),
        ratio(plop, occt)
    );
}
