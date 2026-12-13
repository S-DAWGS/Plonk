//! Which geometry engine Plonk uses, saved between launches.
//!
//! Open CASCADE is the default. Plop is experimental: today it only changes
//! who welds each CAD solid's mesh (Rust instead of C++).

use cad_plop::{Engine, Plop};

/// The app's concrete engine holder. This file is the one place that names
/// Open CASCADE; everything else asks for `Kernel`, `make_kernel` or
/// `make_engine`.
pub type Kernel = cad_occt::OcctKernel;

/// A fresh engine holder for the choice, with an empty cache.
pub fn make_kernel(engine: Engine) -> Kernel {
    Kernel::with_engine(engine)
}

/// A fresh boxed engine for the choice, for code that only needs `Plop`.
pub fn make_engine(engine: Engine) -> Box<dyn Plop> {
    Box::new(make_kernel(engine))
}

/// Reads a saved setting. Anything missing or unknown means Open CASCADE.
pub fn parse(text: &str) -> Engine {
    for line in text.lines() {
        if let Some(("engine", value)) = line.trim().split_once(' ') {
            return match value.trim() {
                "plop" => Engine::Plop,
                _ => Engine::Occt,
            };
        }
    }
    Engine::Occt
}

pub fn format(engine: Engine) -> String {
    let name = match engine {
        Engine::Occt => "occt",
        Engine::Plop => "plop",
    };
    std::format!("engine {name}\n")
}

fn file() -> std::path::PathBuf {
    crate::recovery::application_data().join("engine.txt")
}

pub fn load() -> Engine {
    std::fs::read_to_string(file())
        .map(|text| parse(&text))
        .unwrap_or_default()
}

pub fn save(engine: Engine) -> Result<(), String> {
    let path = file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, format(engine)).map_err(|e| e.to_string())
}

/// Switches to `engine` with a fresh kernel, so no mesh made by the other
/// engine stays cached. Returns false when `engine` is already in use.
pub fn choose(kernel: &mut Kernel, engine: Engine) -> bool {
    if kernel.engine() == engine {
        return false;
    }
    *kernel = make_kernel(engine);
    true
}

pub fn label(engine: Engine) -> &'static str {
    match engine {
        Engine::Occt => "Open CASCADE for CAD solids",
        Engine::Plop => "Plop (experimental)",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Body;
    use cad_plop::{Engine, Plop};
    use std::rc::Rc;

    #[test]
    fn the_saved_engine_reads_back() {
        for engine in [Engine::Occt, Engine::Plop] {
            assert_eq!(parse(&format(engine)), engine);
        }
        assert_eq!(format(Engine::Plop), "engine plop\n");
        assert_eq!(format(Engine::Occt), "engine occt\n");
    }

    #[test]
    fn a_missing_or_unknown_setting_means_open_cascade() {
        assert_eq!(parse(""), Engine::Occt);
        assert_eq!(parse("engine fast\n"), Engine::Occt);
        assert_eq!(parse("colour red\n"), Engine::Occt);
        assert_eq!(parse("  engine plop  \n"), Engine::Plop);
    }

    #[test]
    fn choosing_another_engine_starts_a_fresh_kernel() {
        let body = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap();
        let mut kernel = make_kernel(Engine::Occt);
        let before = Plop::mesh(&kernel, &body).unwrap();

        assert!(
            !choose(&mut kernel, Engine::Occt),
            "same engine: nothing to do"
        );
        assert!(
            Rc::ptr_eq(&before, &Plop::mesh(&kernel, &body).unwrap()),
            "cache kept"
        );

        assert!(choose(&mut kernel, Engine::Plop));
        assert_eq!(kernel.engine(), Engine::Plop);
        let after = Plop::mesh(&kernel, &body).unwrap();
        assert!(
            !Rc::ptr_eq(&before, &after),
            "no mesh from the old engine is reused"
        );
        assert_eq!(after.vertices, before.vertices);
        assert_eq!(after.triangles, before.triangles);
    }
}
