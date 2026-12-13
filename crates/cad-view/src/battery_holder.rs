//! Battery holder: an open-top block with one pocket per cell, a thin slot at
//! each end of a pocket for a spring or flat contact plate, and a wire exit hole.
//!
//! Layout (mm): X runs across the cells, Y along a cell, Z is up. The block
//! starts at the origin. `layout` is pure arithmetic, so it can be tested
//! without the kernel; `build` turns it into a body.
use cad_model::{Body, BodyId, BooleanOp, Curve, Document, Feature, ItemInfo, Profile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Aa,
    Aaa,
    Li18650,
    Cr2032,
}

impl Cell {
    pub const ALL: [Cell; 4] = [Cell::Aa, Cell::Aaa, Cell::Li18650, Cell::Cr2032];

    pub fn label(self) -> &'static str {
        match self {
            Cell::Aa => "AA (14.5 × 50.5)",
            Cell::Aaa => "AAA (10.5 × 44.5)",
            Cell::Li18650 => "18650 (18.6 × 65.2)",
            Cell::Cr2032 => "CR2032 coin (20 × 3.2)",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Cell::Aa => "AA",
            Cell::Aaa => "AAA",
            Cell::Li18650 => "18650",
            Cell::Cr2032 => "CR2032",
        }
    }

    /// (width across X, length along Y, height in Z) of the cell lying in its pocket.
    /// A coin lies flat, so its length is its diameter and its height is its thickness.
    pub fn size(self) -> [f64; 3] {
        match self {
            Cell::Aa => [14.5, 50.5, 14.5],
            Cell::Aaa => [10.5, 44.5, 10.5],
            Cell::Li18650 => [18.6, 65.2, 18.6],
            Cell::Cr2032 => [20., 20., 3.2],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrangement {
    SideBySide,
    EndToEnd,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub cell: Cell,
    pub count: u32,
    pub arrangement: Arrangement,
    pub wall: f64,
    /// Extra room around each cell, per side, mm.
    pub clearance: f64,
    /// Width of the contact plate slot at each end of a pocket, mm.
    pub slot: f64,
    pub wire_hole: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cell: Cell::Aa,
            count: 2,
            arrangement: Arrangement::SideBySide,
            wall: 1.6,
            clearance: 0.4,
            slot: 1.0,
            wire_hole: 3.,
        }
    }
}

/// An axis-aligned box: lowest corner and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub origin: [f64; 3],
    pub size: [f64; 3],
}

impl Block {
    #[cfg(test)]
    fn max(&self, i: usize) -> f64 {
        self.origin[i] + self.size[i]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pocket {
    /// Room for the cell itself.
    pub cavity: Block,
    /// The two contact plate slots, just beyond each end of the cavity.
    pub slots: [Block; 2],
    /// Centre of the wire exit hole on the outside face, and which way it points (-1 or +1 along Y).
    pub wire: Option<(f64, f64, f64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Outer size X, Y, Z.
    pub outer: [f64; 3],
    pub pockets: Vec<Pocket>,
}

/// Coin cells can only sit side by side.
pub fn effective_arrangement(s: &Settings) -> Arrangement {
    if s.cell == Cell::Cr2032 {
        Arrangement::SideBySide
    } else {
        s.arrangement
    }
}

pub fn check(s: &Settings) -> Result<(), String> {
    if !(1..=8).contains(&s.count) {
        return Err("A holder takes 1 to 8 cells.".into());
    }
    if !(s.wall.is_finite() && s.wall >= 0.8) {
        return Err("Wall must be at least 0.8 mm.".into());
    }
    if !(s.clearance.is_finite() && (0. ..=2.).contains(&s.clearance)) {
        return Err("Clearance should be between 0 and 2 mm.".into());
    }
    if !(s.slot.is_finite() && s.slot >= 0.4) {
        return Err("Contact slot must be at least 0.4 mm wide.".into());
    }
    if !(s.wire_hole.is_finite() && s.wire_hole >= 0.) {
        return Err("Wire hole can't be negative.".into());
    }
    let [_, _, h] = s.cell.size();
    if s.wire_hole > h + 2. * s.clearance {
        return Err("The wire hole is taller than the pocket. Make it smaller.".into());
    }
    Ok(())
}

/// Outer size and pocket positions.
pub fn layout(s: &Settings) -> Result<Layout, String> {
    check(s)?;
    let [cw, cl, ch] = s.cell.size();
    let (c, w, n) = (s.clearance, s.wall, s.count as f64);
    // Pocket (cell plus clearance) and the length including both contact slots.
    let pw = cw + 2. * c;
    let pl = cl + 2. * c;
    let ph = ch + 2. * c;
    let full_l = pl + 2. * s.slot;
    let side = effective_arrangement(s) == Arrangement::SideBySide;
    let outer = if side {
        [n * pw + (n + 1.) * w, full_l + 2. * w, w + ph]
    } else {
        [pw + 2. * w, n * full_l + (n + 1.) * w, w + ph]
    };
    let wire_z = w + ph / 2.;
    let mut pockets = Vec::new();
    for i in 0..s.count {
        let k = i as f64;
        let (x, y) = if side {
            (w + k * (pw + w), w)
        } else {
            (w, w + k * (full_l + w))
        };
        let cavity = Block { origin: [x, y + s.slot, w], size: [pw, pl, ph] };
        // Slots are as wide as the cell and as tall as the pocket.
        let sx = x + c;
        let sw = cw;
        let slots = [
            Block { origin: [sx, y, w], size: [sw, s.slot, ph] },
            Block { origin: [sx, y + s.slot + pl, w], size: [sw, s.slot, ph] },
        ];
        let cx = x + pw / 2.;
        // Wire exits at the low-Y end of each cell; end to end, the last cell also exits at the far end.
        let wire = if s.wire_hole <= 0. {
            None
        } else if side || i == 0 {
            Some((cx, wire_z, -1.))
        } else if i == s.count - 1 {
            Some((cx, wire_z, 1.))
        } else {
            None
        };
        pockets.push(Pocket { cavity, slots, wire });
    }
    Ok(Layout { outer, pockets })
}

/// "Holder 34.2 × 59.9 × 12.0 mm", or the reason it can't be made.
pub fn size_text(s: &Settings) -> Result<String, String> {
    let o = layout(s)?.outer;
    Ok(format!("Holder {:.1} × {:.1} × {:.1} mm", o[0], o[1], o[2]))
}

fn cut(body: Body, tool: Body) -> Result<Body, String> {
    body.with_feature(Feature::Boolean { op: BooleanOp::Subtract, body: Box::new(tool) })
        .map_err(str::to_owned)
}

fn block_body(b: &Block, grow_up: f64) -> Result<Body, String> {
    Body::new(b.origin, [b.size[0], b.size[1], b.size[2] + grow_up]).map_err(str::to_owned)
}

/// The holder as one body.
pub fn build(s: &Settings) -> Result<Body, String> {
    let l = layout(s)?;
    let mut body = Body::new([0.; 3], l.outer).map_err(str::to_owned)?.drawn();
    let w = s.wall;
    for p in &l.pockets {
        // Pockets run 1 mm past the top so the cut leaves the holder open.
        body = cut(body, block_body(&p.cavity, 1.)?)?;
        for slot in &p.slots {
            body = cut(body, block_body(slot, 1.)?)?;
        }
        if let Some((x, z, dir)) = p.wire {
            let len = w + s.slot + 0.5;
            let (y0, normal) = if dir < 0. {
                (-0.5, [0., 1., 0.])
            } else {
                (l.outer[1] + 0.5, [0., -1., 0.])
            };
            let hole = Body::extrude_profile(
                Profile {
                    curves: vec![Curve::Circle { centre: [x, y0, z], normal, radius: s.wire_hole / 2. }],
                    normal,
                },
                len + 0.5,
            )
            .map_err(str::to_owned)?;
            body = cut(body, hole)?;
        }
    }
    Ok(body)
}

pub fn name(s: &Settings) -> String {
    format!("Battery holder {}x {}", s.count, s.cell.short())
}

/// Add the holder as one new body (one undo step).
pub fn add(doc: &mut Document, kernel: &dyn cad_plop::Plop, s: &Settings) -> Result<BodyId, String> {
    let body = build(s)?;
    match kernel.facts(&body) {
        Ok(facts) if facts.valid => {}
        _ => return Err("The holder came out invalid. Try different numbers.".into()),
    }
    let ids = doc.add_all(vec![body]);
    let id = ids[0];
    let mut info: ItemInfo = doc.body_info(id);
    info.name = name(s);
    doc.set_body_info(id, info);
    doc.name_last_step(name(s));
    Ok(id)
}

#[derive(Default)]
pub struct Panel {
    /// Unfold the section on the next draw (the Battery holder command).
    pub unfold: bool,
    settings: Option<Settings>,
    message: Option<Result<String, String>>,
}

impl Panel {
    pub fn ui(&mut self, ui: &mut egui::Ui, doc: &mut Document, kernel: &dyn cad_plop::Plop) {
        egui::CollapsingHeader::new("Battery holder")
            .id_source("battery-holder-panel")
            .open(std::mem::take(&mut self.unfold).then_some(true))
            .show(ui, |ui| {
                let s = self.settings.get_or_insert_with(Settings::default);
                ui.horizontal(|ui| {
                    ui.label("Cell");
                    egui::ComboBox::from_id_source("battery-cell")
                        .selected_text(s.cell.label())
                        .show_ui(ui, |ui| {
                            for c in Cell::ALL {
                                ui.selectable_value(&mut s.cell, c, c.label());
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.label("Number of cells");
                    ui.add(egui::DragValue::new(&mut s.count).clamp_range(0..=9));
                });
                if s.cell == Cell::Cr2032 {
                    s.arrangement = Arrangement::SideBySide;
                    ui.weak("Coin cells sit side by side only.");
                } else {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut s.arrangement, Arrangement::SideBySide, "Side by side");
                        ui.selectable_value(&mut s.arrangement, Arrangement::EndToEnd, "End to end");
                    });
                }
                let mm = |ui: &mut egui::Ui, label: &str, v: &mut f64, max: f64| {
                    ui.horizontal(|ui| {
                        ui.label(label);
                        ui.add(egui::DragValue::new(v).clamp_range(0.0..=max).speed(0.05));
                    });
                };
                mm(ui, "Wall (mm)", &mut s.wall, 10.);
                mm(ui, "Print clearance (mm)", &mut s.clearance, 2.);
                mm(ui, "Contact slot (mm)", &mut s.slot, 5.);
                mm(ui, "Wire hole Ø (mm, 0 = none)", &mut s.wire_hole, 10.);
                match size_text(s) {
                    Ok(t) => {
                        ui.weak(t);
                    }
                    Err(e) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, e);
                    }
                }
                if ui.button("Add holder").clicked() {
                    let s = *s;
                    self.message = Some(add(doc, kernel, &s).map(|_| format!("Added {}", name(&s))));
                }
                match &self.message {
                    Some(Ok(m)) => {
                        ui.weak(m);
                    }
                    Some(Err(e)) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, e);
                    }
                    None => {}
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use cad_occt::OcctKernel;
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn inside(b: &Block, outer: [f64; 3]) -> bool {
        (0..3).all(|i| b.origin[i] >= -1e-9 && b.max(i) <= outer[i] + 1e-9)
    }

    /// Gap between two boxes along the axis where they are separated (negative if they overlap).
    fn gap(a: &Block, b: &Block) -> f64 {
        (0..3)
            .map(|i| (b.origin[i] - a.max(i)).max(a.origin[i] - b.max(i)))
            .fold(f64::NEG_INFINITY, f64::max)
    }

    #[test]
    fn two_aa_side_by_side_outer_size() {
        let l = layout(&Settings::default()).unwrap();
        // Two pockets of 14.5 + 0.8, three walls (one between the cells).
        assert!(close(l.outer[0], 2. * (14.5 + 0.8) + 3. * 1.6));
        // Cell length + clearance + a contact slot at each end + two end walls.
        assert!(close(l.outer[1], 50.5 + 0.8 + 2. * 1.0 + 2. * 1.6));
        assert!(close(l.outer[2], 1.6 + 14.5 + 0.8));
        assert_eq!(size_text(&Settings::default()).unwrap(), "Holder 35.4 × 56.5 × 16.9 mm");
    }

    #[test]
    fn count_must_be_1_to_8() {
        for n in [0, 9] {
            assert!(layout(&Settings { count: n, ..Settings::default() }).is_err(), "{n}");
        }
        for n in 1..=8 {
            assert!(layout(&Settings { count: n, ..Settings::default() }).is_ok(), "{n}");
        }
    }

    #[test]
    fn coin_cells_are_always_side_by_side() {
        let s = Settings { cell: Cell::Cr2032, arrangement: Arrangement::EndToEnd, count: 3, ..Settings::default() };
        assert_eq!(effective_arrangement(&s), Arrangement::SideBySide);
        let side = layout(&Settings { arrangement: Arrangement::SideBySide, ..s }).unwrap();
        assert_eq!(layout(&s).unwrap(), side);
    }

    #[test]
    fn pockets_sit_inside_with_a_wall_between() {
        for cell in Cell::ALL {
            for arrangement in [Arrangement::SideBySide, Arrangement::EndToEnd] {
                for count in 1..=8 {
                    let s = Settings { cell, arrangement, count, ..Settings::default() };
                    let l = layout(&s).unwrap();
                    assert_eq!(l.pockets.len(), count as usize);
                    for p in &l.pockets {
                        for b in std::iter::once(&p.cavity).chain(&p.slots) {
                            assert!(inside(b, l.outer), "{cell:?} {arrangement:?} {count}");
                            // Solid wall left on every side but the open top.
                            for i in 0..2 {
                                assert!(b.origin[i] >= s.wall - 1e-9);
                                assert!(b.max(i) <= l.outer[i] - s.wall + 1e-9);
                            }
                            assert!(b.origin[2] >= s.wall - 1e-9);
                        }
                    }
                    let all: Vec<Block> = l
                        .pockets
                        .iter()
                        .map(|p| Block {
                            origin: p.slots[0].origin,
                            size: [
                                p.cavity.size[0],
                                p.cavity.size[1] + 2. * s.slot,
                                p.cavity.size[2],
                            ],
                        })
                        .collect();
                    for (i, a) in all.iter().enumerate() {
                        for b in &all[i + 1..] {
                            assert!(gap(a, b) >= s.wall - 1e-9, "{cell:?} {arrangement:?} {count}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_cell_fits_its_pocket_with_clearance() {
        for cell in Cell::ALL {
            let l = layout(&Settings { cell, count: 1, ..Settings::default() }).unwrap();
            let [w, len, h] = cell.size();
            let c = l.pockets[0].cavity.size;
            assert!(close(c[0], w + 0.8) && close(c[1], len + 0.8) && close(c[2], h + 0.8));
        }
    }

    #[test]
    fn bad_settings_are_refused() {
        let d = Settings::default();
        assert!(layout(&Settings { wall: 0.2, ..d }).is_err());
        assert!(layout(&Settings { clearance: -1., ..d }).is_err());
        assert!(layout(&Settings { wire_hole: 30., ..d }).is_err());
    }

    #[test]
    fn small_solid_is_valid_and_hollow() {
        let kernel = OcctKernel::default();
        let s = Settings { count: 1, ..Settings::default() };
        let body = build(&s).unwrap();
        let v = kernel.evaluate(&body).as_ref().as_ref().unwrap().facts.volume;
        let o = layout(&s).unwrap().outer;
        assert!(v > 0. && v < o[0] * o[1] * o[2] * 0.6, "{v}");
    }

    #[test]
    fn adding_a_holder_is_one_named_undo() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        let id = add(&mut doc, &kernel, &Settings { count: 2, ..Settings::default() }).unwrap();
        assert_eq!(doc.body_info(id).name, "Battery holder 2x AA");
        assert_eq!(doc.bodies().len(), 1);
        assert!(doc.undo());
        assert!(doc.bodies().is_empty());
    }
}
