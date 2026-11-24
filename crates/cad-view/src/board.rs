//! Circuit boards in 3D: a KiCad board becomes a board body with its holes,
//! plus one block per part at the part's real height. Being ordinary bodies,
//! they work with everything else: move, Fit Check, Heat, enclosure tools.
//!
//! The board is centred on the origin with its underside on the ground (z = 0),
//! so it's easy to find and drop into a box. The original KiCad file is kept
//! with the scene, unchanged, and is what Export KiCad Board writes back.
use cad_model::{
    Body, BodyId, BooleanOp, Curve, Document, Feature, ItemInfo, Motion, Profile, Tessellator,
};
use cad_occt::OcctKernel;
use cad_pcb::{kicad, Footprint, PadKind, Pcb, Side, Xy};

/// Holes drilled in the 3D board: every mounting hole, then up to this many of
/// the biggest pin holes. Each hole re-cuts the board (about 0.2 s on a curvy
/// outline), and hundreds of small pin holes add nothing you can see.
const MAX_PIN_HOLES: usize = 16;

/// A body and what to call it in the outliner.
pub struct Piece {
    pub body: Body,
    pub name: String,
}

pub struct Built {
    pub pieces: Vec<Piece>,
    pub notes: Vec<String>,
}

fn polygon(points: &[Xy], z: f64) -> Profile {
    let n = points.len();
    Profile {
        curves: (0..n)
            .map(|i| Curve::Line {
                a: [points[i][0], points[i][1], z],
                b: [points[(i + 1) % n][0], points[(i + 1) % n][1], z],
            })
            .collect(),
        normal: [0., 0., 1.],
    }
}

fn area(points: &[Xy]) -> f64 {
    let n = points.len();
    0.5 * (0..n)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
}

/// Inside a polygon (even-odd rule).
fn inside(p: Xy, polygon: &[Xy]) -> bool {
    let n = polygon.len();
    let mut crossings = false;
    for i in 0..n {
        let (a, b) = (polygon[i], polygon[(i + 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
        {
            crossings = !crossings;
        }
    }
    crossings
}

/// Drop points that sit on top of the one before (KiCad arcs often end where
/// the next line starts).
fn tidy(points: &[Xy]) -> Vec<Xy> {
    let mut out: Vec<Xy> = Vec::new();
    for &p in points {
        if out
            .last()
            .is_none_or(|q| (p[0] - q[0]).hypot(p[1] - q[1]) > 1e-4)
        {
            out.push(p);
        }
    }
    while out.len() > 2 && {
        let (a, b) = (out[0], *out.last().unwrap());
        (a[0] - b[0]).hypot(a[1] - b[1]) <= 1e-4
    } {
        out.pop();
    }
    out
}

/// A part's footprint rectangle (its courtyard, or around its pads) on the board.
fn footprint_corners(fp: &Footprint) -> Option<[Xy; 4]> {
    let (lo, hi) = fp.courtyard.or_else(|| {
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for p in &fp.pads {
            for i in 0..2 {
                lo[i] = lo[i].min(p.at[i] - 0.5 * p.size[i]);
                hi[i] = hi[i].max(p.at[i] + 0.5 * p.size[i]);
            }
        }
        lo[0].is_finite().then_some((lo, hi))
    })?;
    if hi[0] - lo[0] < 0.05 || hi[1] - lo[1] < 0.05 {
        return None;
    }
    Some([lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]].map(|c| fp.to_board(c)))
}

/// Build the board and its parts as bodies, centred on the origin.
pub fn build(pcb: &Pcb, kernel: &OcctKernel) -> Result<Built, String> {
    let mut notes = Vec::new();
    let mut loops: Vec<Vec<Xy>> = pcb
        .outline_loops()
        .iter()
        .map(|l| tidy(l))
        .filter(|l| l.len() >= 3)
        .collect();
    if loops.is_empty() {
        return Err("The board has no outline (Edge.Cuts) to build from.".into());
    }
    // The biggest loop is the board; any others are cut-outs.
    loops.sort_by(|a, b| area(b).abs().total_cmp(&area(a).abs()));
    let (lo, hi) = pcb.bounds().ok_or("The board has no size.")?;
    let centre = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])];
    let shift = |p: Xy| [p[0] - centre[0], p[1] - centre[1]];
    let t = pcb.thickness_mm;
    let outer: Vec<Xy> = loops[0].iter().map(|&p| shift(p)).collect();
    let mut board =
        Body::extrude_profile(polygon(&outer, 0.), t).map_err(|e| format!("Board outline: {e}"))?;
    let mut outside = 0;
    for cut in &loops[1..] {
        if !inside(cut[0], &loops[0]) {
            // A separate piece (a panel rail, a second board): not a cut-out.
            outside += 1;
            continue;
        }
        let points: Vec<Xy> = cut.iter().map(|&p| shift(p)).collect();
        // A little taller than the board, so the cut goes cleanly through.
        let cut = Body::extrude_profile(polygon(&points, -0.1), t + 0.2).and_then(|tool| {
            board.with_feature(Feature::Boolean {
                op: BooleanOp::Subtract,
                body: Box::new(tool),
            })
        });
        // Keep only cut-outs the kernel can make; KiCad outlines can be messy.
        match cut {
            Ok(cut) if kernel.evaluate(&cut).as_ref().is_ok() => board = cut,
            _ => outside += 1,
        }
    }
    if outside > 0 {
        notes.push(format!(
            "{outside} outline shapes that aren't cut-outs of the main board were left out."
        ));
    }
    // Holes: always the mounting holes, then the biggest plated ones.
    let mounting = pcb.mounting_holes();
    let mut plated: Vec<(Xy, f64)> = pcb
        .footprints
        .iter()
        .filter(|f| !f.lib_id.starts_with("MountingHole"))
        .flat_map(|f| {
            f.pads
                .iter()
                .filter(|p| p.kind == PadKind::ThroughHole)
                .filter_map(move |p| Some((f.pad_position(p), p.drill?)))
        })
        .collect();
    plated.sort_by(|a, b| b.1.total_cmp(&a.1));
    let room = MAX_PIN_HOLES;
    if plated.len() > room {
        let drilled = match mounting.len() {
            0 => format!("the {room} biggest pin holes"),
            1 => format!("the mounting hole and the {room} biggest pin holes"),
            n => format!("the {n} mounting holes and the {room} biggest pin holes"),
        };
        notes.push(format!(
            "Drilled {drilled}; the other {} small ones are left solid to keep the model quick.",
            plated.len() - room
        ));
    }
    let mut holes = mounting.clone();
    holes.extend(plated.into_iter().take(room));
    // Holes off the board (on a panel rail, say) can't be drilled.
    let before = holes.len();
    holes.retain(|&(at, _)| inside(at, &loops[0]));
    if holes.len() < before {
        notes.push(format!(
            "{} holes outside the board outline were skipped.",
            before - holes.len()
        ));
    }
    let undrilled = board.clone();
    for (at, drill) in holes {
        let [x, y] = shift(at);
        if let Ok(drilled) = board.with_feature(Feature::Hole {
            centre: [x, y, t],
            direction: [0., 0., -1.],
            diameter: drill,
        }) {
            board = drilled;
        }
    }
    if kernel.evaluate(&board).as_ref().is_err() {
        notes.push("The holes couldn't be drilled, so the board is shown without them.".into());
        board = undrilled;
    }
    let mut pieces = vec![Piece {
        body: board,
        name: "Board".into(),
    }];
    let mut flat = 0;
    for fp in &pcb.footprints {
        if fp.height_mm <= 0. {
            continue;
        }
        let Some(corners) = footprint_corners(fp) else {
            flat += 1;
            continue;
        };
        let corners: Vec<Xy> = corners.iter().map(|&p| shift(p)).collect();
        // Top parts stand on the board; bottom parts hang beneath it.
        let (base, height) = match fp.side {
            Side::Top => (t, fp.height_mm),
            Side::Bottom => (0., -fp.height_mm),
        };
        // Counter-clockwise seen from where the block grows.
        let mut corners = corners;
        if (area(&corners) < 0.) == (height > 0.) {
            corners.reverse();
        }
        match Body::extrude_profile(polygon(&corners, base), height) {
            Ok(body) => pieces.push(Piece {
                body,
                name: if fp.value.is_empty() {
                    fp.reference.clone()
                } else {
                    format!("{} · {}", fp.reference, fp.value)
                },
            }),
            Err(_) => flat += 1,
        }
    }
    if flat > 0 {
        notes.push(format!("{flat} parts had no size to draw."));
    }
    Ok(Built { pieces, notes })
}

/// The layer the board's bodies live on, so they can be found and rebuilt.
pub const LAYER: &str = "Circuit board";

fn board_layer(doc: &mut Document) -> usize {
    match doc.layers().iter().position(|l| l.name == LAYER) {
        Some(i) => i,
        None => doc.add_layer(LAYER),
    }
}

/// The bodies on the board layer, the board itself first.
fn board_bodies(doc: &Document) -> Vec<BodyId> {
    let Some(layer) = doc.layers().iter().position(|l| l.name == LAYER) else {
        return Vec::new();
    };
    let mut ids: Vec<BodyId> = doc
        .ids()
        .filter(|&id| doc.body_info(id).layer == layer)
        .collect();
    ids.sort_by_key(|&id| doc.body_info(id).name != "Board");
    ids
}

/// Swap the old board bodies for new pieces in one undo step, named and on the
/// board layer.
fn add_pieces(
    doc: &mut Document,
    old: &[BodyId],
    pieces: Vec<Piece>,
    shift: [f64; 3],
    file: Vec<String>,
) {
    let layer = board_layer(doc);
    let motion = Motion::translation(shift);
    let (names, bodies): (Vec<_>, Vec<_>) = pieces
        .into_iter()
        .map(|p| {
            let body = if shift == [0.; 3] {
                p.body
            } else {
                p.body.moved(&motion).unwrap_or(p.body)
            };
            (p.name, body)
        })
        .unzip();
    let ids = doc.replace_board(old, bodies, file);
    for (id, name) in ids.into_iter().zip(names) {
        doc.set_body_info(
            id,
            ItemInfo {
                name,
                visible: true,
                layer,
            },
        );
    }
}

/// The lowest corner of a body's real shape.
fn low_corner(kernel: &OcctKernel, body: &Body) -> Option<[f64; 3]> {
    let mesh = kernel.shared_mesh(body);
    (!mesh.vertices.is_empty()).then(|| {
        [0, 1, 2].map(|i| {
            mesh.vertices
                .iter()
                .map(|v| v[i])
                .fold(f64::INFINITY, f64::min)
        })
    })
}

/// The scene's board, read from its KiCad file.
pub fn scene_board(doc: &Document) -> Option<Pcb> {
    kicad::read(&export_text(doc)?).ok().map(|i| i.pcb)
}

/// Put an edited board back into the scene: its KiCad file is replaced and its
/// 3D bodies rebuilt, kept where the old board was (if it was moved into a box,
/// the new one is too). Returns the message for the status bar.
pub fn update(doc: &mut Document, kernel: &OcctKernel, pcb: &Pcb) -> Result<String, String> {
    let Built { pieces, notes } = build(pcb, kernel)?;
    let old = board_bodies(doc);
    // Line the new board's lowest corner up with the old one's.
    let shift = old
        .first()
        .and_then(|&id| low_corner(kernel, &doc.bodies()[doc.index_of(id)?]))
        .zip(low_corner(kernel, &pieces[0].body))
        .map_or([0.; 3], |(was, now)| [0, 1, 2].map(|i| was[i] - now[i]));
    let parts = pieces.len() - 1;
    let file = kicad::write(pcb).lines().map(str::to_string).collect();
    add_pieces(doc, &old, pieces, shift, file);
    let mut message = format!(
        "Board updated in 3D: {parts} parts, {} tracks, {} vias",
        pcb.tracks.len(),
        pcb.vias.len()
    );
    for note in &notes {
        message.push_str(". ");
        message.push_str(note.trim_end_matches('.'));
    }
    Ok(message)
}

/// Add a KiCad board to the document as one undo step, and keep its file.
/// Returns the message for the status bar.
pub fn import(
    doc: &mut Document,
    kernel: &OcctKernel,
    text: &str,
    name: &str,
) -> Result<String, String> {
    let kicad::Import { pcb, notes } = kicad::read(text)?;
    let Built {
        pieces,
        notes: built,
    } = build(&pcb, kernel)?;
    let parts = pieces.len() - 1;
    let replaced = !doc.pcb().is_empty();
    add_pieces(
        doc,
        &[],
        pieces,
        [0.; 3],
        text.lines().map(str::to_string).collect(),
    );
    let (lo, hi) = pcb.bounds().unwrap_or(([0.; 2], [0.; 2]));
    let mut message = format!(
        "Imported {name}: {:.1} × {:.1} mm board, {:.1} mm thick, {parts} parts, {} nets",
        hi[0] - lo[0],
        hi[1] - lo[1],
        pcb.thickness_mm,
        pcb.nets.len() - 1
    );
    if replaced {
        message.push_str(". This scene's board file is now this one");
    }
    for note in notes.iter().chain(&built) {
        message.push_str(". ");
        message.push_str(note.trim_end_matches('.'));
    }
    Ok(message)
}

/// The scene's board as a KiCad file, exactly as it was imported.
pub fn export_text(doc: &Document) -> Option<String> {
    (!doc.pcb().is_empty()).then(|| {
        let mut text = doc.pcb().join("\n");
        text.push('\n');
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Tessellator;
    use cad_pcb::library::part;

    /// A 50 × 30 mm board: USB-C, a resistor turned 90°, a header, a part
    /// underneath, two M3 holes and a round cut-out.
    fn sample() -> Pcb {
        let mut pcb = Pcb::rectangle(50., 30.);
        pcb.outline.push(cad_pcb::Edge::Circle {
            centre: [40., 10.],
            radius: 3.,
        });
        for (name, reference, at, turn) in [
            ("USB_C_Power", "J1", [10., 25.], 0.),
            ("R_0805", "R1", [25., 15.], 90.),
            ("PinHeader_1x04", "J2", [25., 5.], 0.),
            ("MountingHole_M3", "H1", [4., 4.], 0.),
            ("MountingHole_M3", "H2", [46., 26.], 0.),
        ] {
            pcb.footprints
                .push(part(name, reference, at, turn).unwrap());
        }
        let mut under = part("SOIC-8", "U1", [15., 10.], 0.).unwrap();
        under.side = Side::Bottom;
        pcb.footprints.push(under);
        pcb
    }

    #[test]
    fn a_board_becomes_bodies_that_evaluate() {
        let kernel = OcctKernel::default();
        let built = build(&sample(), &kernel).unwrap();
        // Board, USB-C, resistor, header, chip underneath (holes have no height).
        let names: Vec<_> = built.pieces.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Board",
                "J1 · USB-C",
                "R1 · 10k",
                "J2 · Conn",
                "U1 · SOIC-8"
            ]
        );
        for piece in &built.pieces {
            let e = kernel.evaluate(&piece.body);
            assert!(
                e.as_ref().is_ok(),
                "{}: {:?}",
                piece.name,
                e.as_ref().as_ref().err()
            );
        }
        let board = &built.pieces[0].body;
        // Measured on the real shape: a body's own bounds include cutting tools.
        let mesh = kernel.shared_mesh(board);
        let lo = [0, 1, 2].map(|i| {
            mesh.vertices
                .iter()
                .map(|v| v[i])
                .fold(f64::INFINITY, f64::min)
        });
        let hi = [0, 1, 2].map(|i| {
            mesh.vertices
                .iter()
                .map(|v| v[i])
                .fold(f64::NEG_INFINITY, f64::max)
        });
        // Centred, underside on the ground, 1.6 mm thick.
        assert!((lo[0] + 25.).abs() < 1e-6 && (hi[1] - 15.).abs() < 1e-6);
        assert!(lo[2].abs() < 1e-9 && (hi[2] - 1.6).abs() < 1e-9);
        // 50 × 30 × 1.6 minus the cut-out (r 3), two M3 holes, four header holes
        // and the USB-C socket's two 0.6 mm shield holes.
        let volume = kernel
            .evaluate(board)
            .as_ref()
            .as_ref()
            .unwrap()
            .facts
            .volume;
        let hole = |d: f64| std::f64::consts::PI * d * d / 4. * 1.6;
        let expected =
            50. * 30. * 1.6 - hole(6.) - 2. * hole(3.2) - 4. * hole(1.0) - 2. * hole(0.6);
        // Round holes are many-sided polygons in the model: a hair smaller.
        assert!((volume - expected).abs() < 0.2, "{volume} vs {expected}");
        // The USB-C socket stands 3.3 mm on top; the chip hangs 1.75 mm below.
        let usb = built.pieces[1].body.bounds();
        assert!((usb.0[2] - 1.6).abs() < 1e-9 && (usb.1[2] - 4.9).abs() < 1e-9);
        let chip = built.pieces[4].body.bounds();
        assert!((chip.0[2] + 1.75).abs() < 1e-9 && chip.1[2].abs() < 1e-9);
        // The resistor turned 90° is taller (in Y) than wide.
        let (rl, rh) = built.pieces[2].body.bounds();
        assert!(rh[1] - rl[1] > rh[0] - rl[0]);
    }

    #[test]
    fn importing_keeps_the_file_and_is_one_undo_step() {
        let text = kicad::write(&sample());
        let mut doc = Document::default();
        let kernel = OcctKernel::default();
        let message = import(&mut doc, &kernel, &text, "demo.kicad_pcb").unwrap();
        assert!(message.contains("50.0 × 30.0 mm board"), "{message}");
        assert_eq!(doc.bodies().len(), 5);
        assert_eq!(doc.body_info(doc.id_at(0).unwrap()).name, "Board");
        assert_eq!(
            doc.layers()[doc.body_info(doc.id_at(0).unwrap()).layer].name,
            LAYER
        );
        assert_eq!(export_text(&doc).unwrap(), text);
        doc.undo();
        assert!(doc.bodies().is_empty());
        assert!(doc.pcb().is_empty());
        assert!(import(&mut doc, &kernel, "(kicad_pcb (version 2017))", "old").is_err());
    }

    #[test]
    fn an_edited_board_comes_back_where_it_was() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [5., 5., 5.]).unwrap());
        import(&mut doc, &kernel, &kicad::write(&sample()), "demo").unwrap();
        // Drop the board into a box: move every board body up and across.
        let lift = Motion::translation([100., 20., 30.]);
        for id in board_bodies(&doc) {
            let moved = doc.bodies()[doc.index_of(id).unwrap()]
                .moved(&lift)
                .unwrap();
            doc.modify(id, moved).unwrap();
        }
        // Edit it as the board editor would: a new part and a track.
        let mut pcb = scene_board(&doc).unwrap();
        pcb.footprints
            .push(part("LED_0805", "D1", [35., 15.], 0.).unwrap());
        pcb.tracks.push(cad_pcb::Track {
            side: Side::Top,
            start: [30., 15.],
            end: [34., 15.],
            width: 0.25,
            net: cad_pcb::NetId(0),
        });
        let message = update(&mut doc, &kernel, &pcb).unwrap();
        assert!(message.contains("5 parts, 1 tracks"), "{message}");
        // The unrelated body is untouched; the board has one more part.
        assert_eq!(doc.bodies().len(), 1 + 6);
        let board = board_bodies(&doc);
        assert_eq!(board.len(), 6);
        assert_eq!(doc.body_info(board[0]).name, "Board");
        // Still where it was moved to.
        let corner = low_corner(&kernel, &doc.bodies()[doc.index_of(board[0]).unwrap()]).unwrap();
        assert!(
            (corner[0] - 75.).abs() < 1e-6 && (corner[2] - 30.).abs() < 1e-6,
            "{corner:?}"
        );
        // And the scene's KiCad file has the new part.
        assert!(scene_board(&doc).unwrap().footprint("D1").is_some());
        // One Undo brings back the old board, in place, not an empty scene.
        doc.undo();
        assert_eq!(board_bodies(&doc).len(), 5);
        assert_eq!(doc.bodies().len(), 1 + 5);
        // …and the file goes back with them.
        assert!(scene_board(&doc).unwrap().footprint("D1").is_none());
        doc.redo();
        assert_eq!(board_bodies(&doc).len(), 6);
    }

    /// Regenerate `examples/usb-led-board.cadscene`:
    /// `cargo test -p cad-view write_board_example -- --ignored`
    #[test]
    #[ignore]
    fn write_board_example() {
        let mut doc = Document::default();
        let kernel = OcctKernel::default();
        import(&mut doc, &kernel, &kicad::write(&sample()), "usb-led").unwrap();
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/usb-led-board.cadscene"
        );
        let mut file = std::fs::File::create(path).unwrap();
        cad_io::encode(&doc, &mut file).unwrap();
        let back = cad_io::decode(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(back.bodies().len(), 5);
        assert_eq!(export_text(&back), export_text(&doc));
    }

    /// The biggest KiCad demo boards build quickly enough to import.
    /// `cargo test -p cad-view --release kicad_demos_build -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn kicad_demos_build() {
        let kernel = OcctKernel::default();
        let root = std::path::Path::new("/Library/Application Support/kicad/demos");
        let mut walk = vec![root.to_path_buf()];
        while let Some(dir) = walk.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "kicad_pcb") {
                    continue;
                }
                let start = std::time::Instant::now();
                let pcb = kicad::read(&std::fs::read_to_string(&path).unwrap())
                    .unwrap()
                    .pcb;
                let built = build(&pcb, &kernel).unwrap();
                let failed = built
                    .pieces
                    .iter()
                    .filter(|p| kernel.evaluate(&p.body).as_ref().is_err())
                    .count();
                let mesh: usize = built
                    .pieces
                    .iter()
                    .map(|p| kernel.shared_mesh(&p.body).triangles.len())
                    .sum();
                println!(
                    "{}: {} bodies, {failed} failed, {mesh} triangles, {:.2} s {:?}",
                    path.file_name().unwrap().to_string_lossy(),
                    built.pieces.len(),
                    start.elapsed().as_secs_f64(),
                    built.notes
                );
                let board = kernel.evaluate(&built.pieces[0].body);
                assert!(
                    board.as_ref().is_ok(),
                    "{} board: {:?}",
                    path.display(),
                    board.as_ref().as_ref().err()
                );
            }
        }
    }
}
