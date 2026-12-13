//! Circuit boards in 3D: a KiCad board becomes a board body with its holes,
//! plus one block per part at the part's real height. Being ordinary bodies,
//! they work with everything else: move, Fit Check, Heat, enclosure tools.
//!
//! The board is centred on the origin with its underside on the ground (z = 0),
//! so it's easy to find and drop into a box. The original KiCad file is kept
//! with the scene, unchanged, and is what Export KiCad Board writes back.
use cad_model::{Body, BodyId, BooleanOp, Curve, Document, Feature, ItemInfo, Motion, Profile};
use cad_occt::OcctKernel;
use cad_pcb::{kicad, Footprint, PadKind, Pcb, Side, Xy};
use glam::{DMat3, DVec3};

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
pub(crate) fn footprint_corners(fp: &Footprint) -> Option<[Xy; 4]> {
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

fn outlines(pcb: &Pcb) -> Vec<Vec<Xy>> {
    let mut loops: Vec<_> = pcb
        .outline_loops()
        .iter()
        .map(|l| tidy(l))
        .filter(|l| l.len() >= 3)
        .collect();
    loops.sort_by(|a, b| area(b).abs().total_cmp(&area(a).abs()));
    loops
}

fn centre(pcb: &Pcb) -> Result<Xy, String> {
    let (lo, hi) = pcb.bounds().ok_or("The board has no size.")?;
    Ok(std::array::from_fn(|i| (lo[i] + hi[i]) / 2.))
}

/// Build the board and its parts as bodies, centred on the origin.
pub fn build(pcb: &Pcb, kernel: &OcctKernel) -> Result<Built, String> {
    let mut notes = Vec::new();
    let loops = outlines(pcb);
    if loops.is_empty() {
        return Err("The board has no outline (Edge.Cuts) to build from.".into());
    }
    let centre = centre(pcb)?;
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
                name: match (fp.purpose.is_empty(), fp.value.is_empty()) {
                    (false, true) => format!("{} · {}", fp.reference, fp.purpose),
                    (false, false) => format!("{} · {} ({})", fp.reference, fp.purpose, fp.value),
                    (true, true) => fp.reference.clone(),
                    (true, false) => format!("{} · {}", fp.reference, fp.value),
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

/// The centre of the unplaced board is the model-space origin.
pub(crate) struct Frame {
    pub motion: Motion,
    centre: Xy,
}

impl Frame {
    pub fn at(&self, p: Xy, z: f64) -> DVec3 {
        DVec3::from_array(
            self.motion
                .point([p[0] - self.centre[0], p[1] - self.centre[1], z]),
        )
    }

    pub fn up(&self) -> DVec3 {
        DVec3::from_array(self.motion.vector([0., 0., 1.]))
    }
}

/// Every body of the scene's circuit board, with its shape.
pub(crate) fn pieces(doc: &Document) -> Vec<(BodyId, Body)> {
    if doc.pcb().is_empty() {
        return Vec::new();
    }
    board_bodies(doc)
        .into_iter()
        .filter_map(|id| Some((id, doc.bodies()[doc.index_of(id)?].clone())))
        .collect()
}

/// True for the layer that holds the scene's circuit board.
pub(crate) fn is_board_layer(doc: &Document, layer: usize) -> bool {
    !doc.pcb().is_empty() && doc.layers().get(layer).is_some_and(|l| l.name == LAYER)
}

/// Add the whole board, every part joined to it, as one ordinary solid on
/// the Parts layer, where it works with booleans, moves and exports like any
/// other body. The live board stays as it is. Returns the new body and its name.
pub(crate) fn copy_as_one(doc: &mut Document, kernel: &OcctKernel) -> Result<(BodyId, String), String> {
    use cad_model::{BooleanOp, Feature};
    let mut pieces = pieces(doc).into_iter();
    let (_, board) = pieces.next().ok_or("There's no circuit board in this scene.")?;
    let mut whole = board.drawn();
    for (_, piece) in pieces {
        let joined = whole
            .with_feature(Feature::Boolean { op: BooleanOp::Union, body: Box::new(piece) })
            .map_err(str::to_owned)?;
        // A part that can't be joined (an odd 3D model) is left out rather
        // than spoiling the whole copy.
        if kernel.evaluate(&joined).is_ok() {
            whole = joined;
        }
    }
    kernel.evaluate(&whole).as_ref().as_ref().map_err(Clone::clone)?;
    let name = "Circuit board (one part)".to_string();
    let id = doc.next_body_id();
    doc.add(whole);
    let mut info = doc.body_info(id);
    info.name = name.clone();
    info.layer = cad_model::PARTS_LAYER;
    info.visible = true;
    doc.set_body_info(id, info);
    Ok((id, name))
}

pub(crate) fn substrate(doc: &Document) -> Option<BodyId> {
    (!doc.pcb().is_empty()).then_some(())?;
    board_bodies(doc)
        .into_iter()
        .find(|&id| doc.body_info(id).name == "Board")
}

pub(crate) fn is_board_piece(doc: &Document, id: BodyId) -> bool {
    !doc.pcb().is_empty()
        && doc
            .layers()
            .get(doc.body_info(id).layer)
            .is_some_and(|layer| layer.name == LAYER)
}

/// The board's up direction in the scene, read from the Board body's outline.
fn up(doc: &Document) -> Option<DVec3> {
    let id = substrate(doc)?;
    match &doc.bodies()[doc.index_of(id)?] {
        Body::Extruded { profile, .. } => DVec3::from_array(profile.normal).try_normalize(),
        _ => None,
    }
}

/// How a part on the board moves on its own, or None when the motion takes
/// the whole board along: moving the Board itself, or a turn that would tilt
/// the part off the board. A part only slides along the board, so any shift
/// along the board's up is dropped.
pub(crate) fn part_alone(doc: &Document, id: BodyId, motion: &Motion) -> Option<Motion> {
    if !is_board_piece(doc, id) || substrate(doc) == Some(id) {
        return None;
    }
    let up = up(doc)?;
    if DVec3::from_array(motion.vector(up.to_array())).distance(up) > 1e-6 {
        return None;
    }
    let centre = doc.bodies()[doc.index_of(id)?].centre();
    let shift = DVec3::from_array(motion.point(centre)) - DVec3::from_array(centre);
    let lift = up * shift.dot(up);
    Some(motion.then(&Motion::translation((-lift).to_array())))
}

/// The parts that get a body, in the order `build` makes them.
fn drawn_parts(pcb: &Pcb) -> Vec<usize> {
    (0..pcb.footprints.len())
        .filter(|&i| {
            let fp = &pcb.footprints[i];
            fp.height_mm > 0. && footprint_corners(fp).is_some()
        })
        .collect()
}

/// The footprint a part body was built from. Body names start with the
/// part's reference ("U1 · Pump"), so that is tried first; if the name was
/// changed or the reference is used twice, the body's place in the board
/// layer (the order `build` made them) decides, when that still lines up.
fn footprint_of(doc: &Document, pcb: &Pcb, id: BodyId) -> Option<usize> {
    let drawn = drawn_parts(pcb);
    let name = doc.body_info(id).name;
    let reference = name.split(" · ").next().unwrap_or_default();
    let named: Vec<usize> = drawn
        .iter()
        .copied()
        .filter(|&i| pcb.footprints[i].reference == reference)
        .collect();
    if let [only] = named[..] {
        return Some(only);
    }
    let parts: Vec<BodyId> = board_bodies(doc)
        .into_iter()
        .filter(|&b| Some(b) != substrate(doc))
        .collect();
    if parts.len() != drawn.len() {
        return None;
    }
    let by_place = drawn[parts.iter().position(|&b| b == id)?];
    (named.is_empty() || named.contains(&by_place)).then_some(by_place)
}

/// Rows and shift of a motion: p' = R p + t.
fn matrix(motion: &Motion) -> (DMat3, DVec3) {
    let p = motion.placement();
    (
        DMat3::from_cols_array(&std::array::from_fn(|i| p[i])).transpose(),
        DVec3::new(p[9], p[10], p[11]),
    )
}

/// Move or turn one part on the scene's board by `motion` (from `part_alone`).
/// The part's place in the board's KiCad file changes and the board is rebuilt,
/// as one undo step. Returns the part's new body and its reference; the same
/// body, with nothing changed, when the motion only lifts it off the board.
pub(crate) fn move_part(
    doc: &mut Document,
    kernel: &OcctKernel,
    id: BodyId,
    motion: &Motion,
) -> Result<(BodyId, String), String> {
    let mut pcb = scene_board(doc).ok_or("There's no circuit board in this scene.")?;
    let index = footprint_of(doc, &pcb, id).ok_or("Couldn't tell which part this body is on the board.")?;
    let frame = frame(doc, &pcb)?;
    // The motion as seen from the board: board → scene, move, scene → board.
    let (board, shift) = matrix(&frame.motion);
    let (moved, by) = matrix(motion);
    let back = board.transpose();
    let to_board = |p: DVec3| back * (p - shift);
    let fp = &mut pcb.footprints[index];
    let at = DVec3::new(fp.at[0] - frame.centre[0], fp.at[1] - frame.centre[1], 0.);
    let new_at = to_board(moved * (board * at + shift) + by);
    let turn = back * moved * board;
    let angle = turn.x_axis.y.atan2(turn.x_axis.x).to_degrees();
    // Rounded so the file doesn't fill with 1e-12 noise.
    let tidy = |v: f64| (v * 1e6).round() / 1e6 + 0.;
    let at = [tidy(new_at.x + frame.centre[0]), tidy(new_at.y + frame.centre[1])];
    // A typed "inf" or a huge number would write a board file that can't be
    // read back, losing the board.
    if !angle.is_finite() || !at.iter().all(|v| v.is_finite() && v.abs() < 10_000.) {
        return Err("That would put the part too far away.".into());
    }
    let reference = fp.reference.clone();
    let turned = angle.abs() > 1e-9;
    // Only a lift off the board, which a part doesn't do: nothing changes.
    if at == fp.at && !turned {
        return Ok((id, reference));
    }
    fp.at = at;
    if turned {
        fp.rotation_deg = tidy((fp.rotation_deg + angle).rem_euclid(360.)) % 360.;
    }
    update(doc, kernel, &pcb)?;
    // The rebuilt board has new bodies: find this part's.
    let new = board_bodies(doc)
        .into_iter()
        .find(|&b| Some(b) != substrate(doc) && footprint_of(doc, &pcb, b) == Some(index))
        .ok_or("The part couldn't be rebuilt.")?;
    Ok((new, reference))
}

/// Recover the placement from the unchanged, ordered outline vertices in the
/// base prism. This keeps rotation even for square boards and after reopening.
pub(crate) fn frame(doc: &Document, pcb: &Pcb) -> Result<Frame, String> {
    let centre = centre(pcb)?;
    let id = substrate(doc).ok_or("The scene's Board body is missing.")?;
    let shape = &doc.bodies()[doc.index_of(id).ok_or("The Board body is missing.")?];
    let Body::Extruded { profile, .. } = shape else {
        return Err("The Board body is no longer an outline prism.".into());
    };
    let loops = outlines(pcb);
    let outer = loops.first().ok_or("The board outline is missing.")?;
    let local: Vec<_> = outer
        .iter()
        .map(|p| DVec3::new(p[0] - centre[0], p[1] - centre[1], 0.))
        .collect();
    let world: Vec<_> = profile
        .curves
        .iter()
        .map(|curve| match curve {
            Curve::Line { a, .. } => Ok(DVec3::from_array(*a)),
            _ => Err("The Board outline no longer matches the PCB."),
        })
        .collect::<Result<_, _>>()?;
    if local.len() != world.len() || local.len() < 3 {
        return Err("The Board outline no longer matches the PCB.".into());
    }
    let basis = |a: DVec3, b: DVec3, z: DVec3| {
        let x = (b - a).try_normalize()?;
        let y = z.cross(x).try_normalize()?;
        Some(DMat3::from_cols(x, y, x.cross(y)))
    };
    let dst = basis(world[0], world[1], DVec3::from_array(profile.normal))
        .ok_or("Invalid Board placement.")?;
    let src = basis(local[0], local[1], DVec3::Z).ok_or("Invalid PCB outline.")?;
    let matrix = dst * src.transpose();
    let shift = world[0] - matrix * local[0];
    if local
        .iter()
        .zip(world)
        .any(|(&a, b)| (matrix * a + shift).distance(b) > 1e-5)
    {
        return Err("The Board outline was changed in 3D. Restore the original outline before editing the PCB.".into());
    }
    let rows = matrix.transpose().to_cols_array();
    let motion = Motion::from_placement(std::array::from_fn(|i| {
        if i < 9 {
            rows[i]
        } else {
            shift[i - 9]
        }
    }));
    Ok(Frame { motion, centre })
}

/// Swap the old board bodies for new pieces in one undo step.
fn add_pieces(
    doc: &mut Document,
    old: &[BodyId],
    pieces: Vec<Piece>,
    motion: &Motion,
    file: Vec<String>,
) -> Result<(), String> {
    let (names, bodies): (Vec<_>, Vec<_>) = pieces
        .into_iter()
        .map(|p| p.body.moved(motion).map(|body| (p.name, body)))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .unzip();
    let layer = board_layer(doc);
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
    Ok(())
}

#[cfg(test)]
fn low_corner(kernel: &OcctKernel, body: &Body) -> Option<[f64; 3]> {
    use cad_model::Tessellator;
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
    let motion = match scene_board(doc) {
        Some(previous) if !old.is_empty() => frame(doc, &previous)?.motion,
        _ => Motion::translation([0.; 3]),
    };
    let parts = pieces.len() - 1;
    let file = kicad::write(pcb)
        .split_terminator('\n')
        .map(str::to_string)
        .collect();
    add_pieces(doc, &old, pieces, &motion, file)?;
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
    let kicad::Import {
        pcb,
        notes,
        repaired_text,
    } = kicad::read(text)?;
    let Built {
        pieces,
        notes: built,
    } = build(&pcb, kernel)?;
    let parts = pieces.len() - 1;
    let replaced = !doc.pcb().is_empty();
    let old = if replaced {
        board_bodies(doc)
    } else {
        Vec::new()
    };
    let motion = match scene_board(doc) {
        Some(previous) if !old.is_empty() => frame(doc, &previous)?.motion,
        _ => Motion::translation([0.; 3]),
    };
    add_pieces(
        doc,
        &old,
        pieces,
        &motion,
        repaired_text
            .as_deref()
            .unwrap_or(text)
            .split_terminator('\n')
            .map(str::to_string)
            .collect(),
    )?;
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

/// The scene's current board as a KiCad file.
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
    fn the_whole_board_copies_as_one_ordinary_part() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        import(&mut doc, &kernel, &kicad::write(&sample()), "demo").unwrap();
        let count = doc.bodies().len();
        let (id, name) = copy_as_one(&mut doc, &kernel).unwrap();
        assert_eq!(doc.bodies().len(), count + 1);
        assert_eq!(name, "Circuit board (one part)");
        assert_eq!(doc.body_info(id).layer, cad_model::PARTS_LAYER);
        assert!(!is_board_piece(&doc, id), "the copy is a plain body");
        let copy = &doc.bodies()[doc.index_of(id).unwrap()];
        assert!(kernel.evaluate(copy).is_ok());
        // It covers the board and the parts standing on it.
        let board = &doc.bodies()[doc.index_of(substrate(&doc).unwrap()).unwrap()];
        assert!(copy.bounds().1[2] > board.bounds().1[2] + 0.5);
        doc.undo();
        assert_eq!(doc.bodies().len(), count);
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
    fn importing_reports_renames_and_saves_them_with_the_scene() {
        let mut pcb = sample();
        pcb.footprints[0].reference = "R1".into();
        pcb.footprints[2].reference = "R?".into();
        let text = kicad::write(&pcb);
        let mut doc = Document::default();
        let kernel = OcctKernel::default();
        let message = import(&mut doc, &kernel, &text, "demo.kicad_pcb").unwrap();
        assert!(message.contains("Renamed references: R1 → R1_2, R? → R2"), "{message}");
        let exported = kicad::read(&export_text(&doc).unwrap()).unwrap();
        assert!(exported.repaired_text.is_none());
        assert!(exported.pcb.footprint("R1_2").is_some());
        assert!(exported.pcb.footprint("R2").is_some());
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

    #[test]
    fn a_board_keeps_its_rotation_after_reopening_and_editing() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        import(&mut doc, &kernel, &kicad::write(&sample()), "sample").unwrap();
        let motion = Motion::rotation(2, 133., [0.; 3])
            .then(&Motion::rotation(0, 24., [3., 6., 9.]))
            .then(&Motion::translation([33., -17., 22.]));
        for id in board_bodies(&doc) {
            let placed = doc.bodies()[doc.index_of(id).unwrap()]
                .moved(&motion)
                .unwrap();
            doc.modify(id, placed).unwrap();
        }
        let mut text = Vec::new();
        cad_io::encode(&doc, &mut text).unwrap();
        let mut doc = cad_io::decode(std::str::from_utf8(&text).unwrap()).unwrap();
        let mut pcb = scene_board(&doc).unwrap();
        pcb.footprints
            .push(part("LED_0805", "D1", [33., 20.], 28.).unwrap());
        update(&mut doc, &kernel, &pcb).unwrap();
        let frame = frame(&doc, &pcb).unwrap();
        for p in [[0., 0., 0.], [10., 9., 3.], [0., 0., 1.]] {
            let expected = DVec3::from_array(motion.point(p));
            let actual = DVec3::from_array(frame.motion.point(p));
            assert!(actual.distance(expected) < 1e-6, "{actual} vs {expected}");
        }
        let expected = build(&pcb, &kernel)
            .unwrap()
            .pieces
            .pop()
            .unwrap()
            .body
            .moved(&motion)
            .unwrap();
        let part = board_bodies(&doc)
            .into_iter()
            .find(|&id| doc.body_info(id).name.starts_with("D1 ·"))
            .unwrap();
        let actual = &doc.bodies()[doc.index_of(part).unwrap()];
        for (a, b) in actual.bounds().0.into_iter().zip(expected.bounds().0) {
            assert!((a - b).abs() < 1e-6);
        }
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
