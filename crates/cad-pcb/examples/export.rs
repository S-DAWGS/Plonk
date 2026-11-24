//! Write boards for KiCad to check: a small board made from CasCADe's own part
//! library, and every KiCad demo board after a trip through our reader and
//! writer. `cargo run -p cad-pcb --example export -- <folder>`
use cad_pcb::{kicad, library::part, Netlist, Pcb, Track, Via};
use std::path::{Path, PathBuf};

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("an output folder"));
    std::fs::create_dir_all(&out).unwrap();
    // 50 × 30 mm: USB-C power, a resistor and an LED, a header and two holes.
    let mut pcb = Pcb::rectangle(50., 30.);
    for (name, reference, at, turn) in [
        ("USB_C_Power", "J1", [10., 25.], 0.),
        ("R_0805", "R1", [25., 15.], 0.),
        ("LED_0805", "D1", [35., 15.], 0.),
        ("PinHeader_1x04", "J2", [25., 5.], 0.),
        ("MountingHole_M3", "H1", [4., 4.], 0.),
        ("MountingHole_M3", "H2", [46., 26.], 0.),
    ] {
        pcb.footprints
            .push(part(name, reference, at, turn).unwrap());
    }
    let pin = |r: &str, p: &str| (r.to_string(), p.to_string());
    pcb.apply_netlist(&Netlist {
        nets: vec![
            (
                "+5V".into(),
                vec![pin("J1", "A9"), pin("J1", "B9"), pin("R1", "1")],
            ),
            ("LED".into(), vec![pin("R1", "2"), pin("D1", "1")]),
            (
                "GND".into(),
                vec![
                    pin("J1", "A12"),
                    pin("J1", "B12"),
                    pin("D1", "2"),
                    pin("J2", "1"),
                ],
            ),
        ],
    });
    let led = pcb.net("LED");
    let (a, b) = (
        pcb.footprint("R1")
            .unwrap()
            .pad_position(pcb.footprint("R1").unwrap().pad("2").unwrap()),
        pcb.footprint("D1")
            .unwrap()
            .pad_position(pcb.footprint("D1").unwrap().pad("1").unwrap()),
    );
    pcb.tracks.push(Track {
        side: cad_pcb::Side::Top,
        start: a,
        end: b,
        width: 0.25,
        net: led,
    });
    let gnd = pcb.net("GND");
    pcb.vias.push(Via {
        at: [30., 20.],
        diameter: 0.6,
        drill: 0.3,
        net: gnd,
    });
    std::fs::write(out.join("casCADe-parts.kicad_pcb"), kicad::write(&pcb)).unwrap();
    let demos = Path::new("/Library/Application Support/kicad/demos");
    let mut walk = vec![demos.to_path_buf()];
    while let Some(dir) = walk.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk.push(path);
            } else if path.extension().is_some_and(|e| e == "kicad_pcb") {
                let board = kicad::read(&std::fs::read_to_string(&path).unwrap())
                    .unwrap()
                    .pcb;
                let name = path.file_name().unwrap();
                std::fs::write(out.join(name), kicad::write(&board)).unwrap();
            }
        }
    }
}
