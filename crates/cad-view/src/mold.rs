//! Make a mold around a part: a block with the part's shape cut out of it,
//! either open on top (pour in) or split in two at a height you choose, with a
//! pour hole, air vents and alignment pins so the halves line up.
//!
//! Everything is built from the part's real shape with boolean cuts, so holes,
//! fillets and drafts on the part come out in the mold too.
use cad_model::{Body, BodyId, BooleanOp, Curve, Document, Feature, ItemInfo, Profile, Tessellator};
use cad_occt::OcctKernel;

type Point = [f64; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Material around the part on every side (mm).
    pub margin: f64,
    /// Split in two (true) or one block open on top (false).
    pub two_piece: bool,
    /// Where the halves meet, as a height above the part's bottom (mm).
    pub split_at: f64,
    /// Pour hole diameter, 0 for none (mm).
    pub pour: f64,
    /// Air vent diameter, 0 for none (mm).
    pub vent: f64,
    /// Alignment pins on the bottom half, sockets in the top.
    pub keys: bool,
    /// Gap between pins and sockets so the halves go together (mm).
    pub key_gap: f64,
    /// Move the top half up so both halves show.
    pub spread: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            margin: 8.,
            two_piece: true,
            split_at: f64::NAN,
            pour: 6.,
            vent: 2.,
            keys: true,
            key_gap: 0.25,
            spread: true,
        }
    }
}

/// A finished mold: its pieces, each with a name.
pub struct Mold {
    pub pieces: Vec<(String, Body)>,
}

/// The part's real extent, from its mesh.
pub fn bounds(kernel: &OcctKernel, part: &Body) -> Result<(Point, Point), String> {
    let mesh = kernel.shared_mesh(part);
    if mesh.vertices.is_empty() {
        return Err("The part has no shape to mold.".into());
    }
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for v in &mesh.vertices {
        for i in 0..3 {
            low[i] = low[i].min(v[i]);
            high[i] = high[i].max(v[i]);
        }
    }
    Ok((low, high))
}

fn cut(body: Body, tool: Body) -> Result<Body, String> {
    body.drawn().with_feature(Feature::Boolean {
        op: BooleanOp::Subtract,
        body: Box::new(tool),
    })
    .map_err(str::to_owned)
}

fn join(body: Body, tool: Body) -> Result<Body, String> {
    body.drawn().with_feature(Feature::Boolean {
        op: BooleanOp::Union,
        body: Box::new(tool),
    })
    .map_err(str::to_owned)
}

/// An upright cylinder from `z0` to `z1` around (x, y).
fn cylinder(x: f64, y: f64, z0: f64, z1: f64, radius: f64) -> Result<Body, String> {
    Body::extrude_profile(
        Profile {
            curves: vec![Curve::Circle {
                centre: [x, y, z0],
                normal: [0., 0., 1.],
                radius,
            }],
            normal: [0., 0., 1.],
        },
        z1 - z0,
    )
    .map_err(str::to_owned)
}

fn block(low: Point, high: Point) -> Result<Body, String> {
    Body::new(low, std::array::from_fn(|i| high[i] - low[i])).map_err(str::to_owned)
}

/// Build the mold pieces around `part`.
pub fn make(kernel: &OcctKernel, part: &Body, s: Settings) -> Result<Mold, String> {
    let (low, high) = bounds(kernel, part)?;
    #[allow(clippy::neg_cmp_op_on_partial_ord)] // NaN must be refused too
    if !(s.margin >= 1.) {
        return Err("Give the mold at least 1 mm of material around the part.".into());
    }
    let m = s.margin;
    let centre = [0.5 * (low[0] + high[0]), 0.5 * (low[1] + high[1])];
    let size = [high[0] - low[0], high[1] - low[1]];
    let outer_low = [low[0] - m, low[1] - m, low[2] - m];
    if !s.two_piece {
        // One block, open on top: the part's top is flush with the open face.
        let open = cut(block(outer_low, [high[0] + m, high[1] + m, high[2]])?, part.clone())?;
        return check(kernel, vec![("Mold".into(), open)]);
    }
    let split = if s.split_at.is_finite() {
        low[2] + s.split_at
    } else {
        0.5 * (low[2] + high[2])
    };
    if !(low[2] < split && split < high[2]) {
        return Err(format!(
            "Split the mold between the part's bottom and top (0 to {:.1} mm up).",
            high[2] - low[2]
        ));
    }
    let outer_high = [high[0] + m, high[1] + m, high[2] + m];
    let mut bottom = cut(block(outer_low, [outer_high[0], outer_high[1], split])?, part.clone())?;
    let mut top = cut(block([outer_low[0], outer_low[1], split], outer_high)?, part.clone())?;
    // Pour hole and vents go from the top of the mold down into the part.
    let into_part = high[2] - 0.2 * (high[2] - split).min(2.);
    if s.pour > 0. {
        top = cut(top, cylinder(centre[0], centre[1], into_part, outer_high[2] + 1., s.pour / 2.)?)?;
    }
    if s.vent > 0. {
        for side in [-1., 1.] {
            let x = centre[0] + side * 0.35 * size[0];
            top = cut(top, cylinder(x, centre[1], into_part, outer_high[2] + 1., s.vent / 2.)?)?;
        }
    }
    if s.keys {
        // Pins in the margin at the four corners; sockets a little bigger.
        let radius = (0.3 * m).min(3.);
        if radius < 1. {
            return Err("Alignment pins need a margin of at least 4 mm.".into());
        }
        let reach = (0.6 * m).min(radius * 2.);
        for (dx, dy) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
            let x = centre[0] + dx * (0.5 * size[0] + 0.5 * m);
            let y = centre[1] + dy * (0.5 * size[1] + 0.5 * m);
            bottom = join(bottom, cylinder(x, y, split - 0.5, split + reach, radius)?)?;
            top = cut(top, cylinder(x, y, split - 0.5, split + reach + s.key_gap, radius + s.key_gap)?)?;
        }
    }
    if s.spread {
        let lift = cad_model::Motion::translation([0., 0., m + 10.]);
        top = top.moved(&lift).map_err(str::to_owned)?;
    }
    check(
        kernel,
        vec![("Mold bottom".into(), bottom), ("Mold top".into(), top)],
    )
}

/// Every piece must come out as a valid solid.
fn check(kernel: &OcctKernel, pieces: Vec<(String, Body)>) -> Result<Mold, String> {
    for (name, body) in &pieces {
        let evaluated = kernel.evaluate(body);
        match evaluated.as_ref().as_ref() {
            Ok(solid) if solid.facts.valid && solid.facts.volume > 0. => {}
            Ok(_) => return Err(format!("The {} came out invalid. Try a bigger margin.", name.to_lowercase())),
            Err(error) => return Err(format!("Couldn't build the {}: {error}", name.to_lowercase())),
        }
    }
    Ok(Mold { pieces })
}

/// Add the mold to the scene as one undo step, on a "Mold" layer.
pub fn add(doc: &mut Document, part: BodyId, mold: Mold) -> Vec<BodyId> {
    let layer = doc
        .layers()
        .iter()
        .position(|l| l.name == "Mold")
        .unwrap_or_else(|| doc.add_layer("Mold"));
    let part_name = doc.body_info(part).name;
    let (names, bodies): (Vec<String>, Vec<Body>) = mold.pieces.into_iter().unzip();
    let ids = doc.add_all(bodies);
    for (&id, name) in ids.iter().zip(names) {
        doc.set_body_info(
            id,
            ItemInfo {
                name: format!("{name} · {part_name}"),
                visible: true,
                layer,
            },
        );
    }
    doc.name_last_step(format!("Mold for {part_name}"));
    ids
}

/// The Inspector section for one selected body.
#[derive(Default)]
pub struct Panel {
    /// Unfold the section on the next draw (the Make a mold command).
    pub unfold: bool,
    settings: Option<Settings>,
    message: Option<Result<String, String>>,
}

impl Panel {
    pub fn ui(&mut self, ui: &mut egui::Ui, doc: &mut Document, kernel: &OcctKernel, part: BodyId) {
        egui::CollapsingHeader::new("Make a mold")
            .id_source("mold-panel")
            .open(std::mem::take(&mut self.unfold).then_some(true))
            .show(ui, |ui| {
                let Some(index) = doc.index_of(part) else {
                    return;
                };
                let height = bounds(kernel, &doc.bodies()[index])
                    .map(|(l, h)| h[2] - l[2])
                    .unwrap_or(0.);
                let s = self.settings.get_or_insert_with(Settings::default);
                if !s.split_at.is_finite() || s.split_at >= height {
                    s.split_at = (height / 2.).max(0.);
                }
                let mm = |ui: &mut egui::Ui, label: &str, v: &mut f64, range: std::ops::RangeInclusive<f64>, tip: &str| {
                    ui.horizontal(|ui| {
                        ui.label(label);
                        ui.add(egui::DragValue::new(v).speed(0.1).clamp_range(range).suffix(" mm"))
                            .on_hover_text(tip);
                    });
                };
                mm(ui, "Margin", &mut s.margin, 1. ..=200., "Material around the part on every side");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut s.two_piece, true, "Two halves");
                    ui.selectable_value(&mut s.two_piece, false, "One block, open top");
                });
                if s.two_piece {
                    mm(ui, "Split at", &mut s.split_at, 0.1..=(height - 0.1).max(0.2), "How high up the part the halves meet. Put it at the widest point so the part comes out.");
                    mm(ui, "Pour hole", &mut s.pour, 0. ..=30., "0 for none");
                    mm(ui, "Air vents", &mut s.vent, 0. ..=10., "0 for none. Lets air out so the cavity fills.");
                    ui.checkbox(&mut s.keys, "Alignment pins").on_hover_text("Pins on the bottom half, matching sockets in the top");
                    if s.keys {
                        mm(ui, "Pin gap", &mut s.key_gap, 0. ..=1., "Clearance so the pins fit in the sockets");
                    }
                    ui.checkbox(&mut s.spread, "Show the halves apart");
                }
                if ui.button("Make mold").clicked() {
                    let settings = *s;
                    let body = doc.bodies()[index].clone();
                    self.message = Some(make(kernel, &body, settings).map(|mold| {
                        let count = mold.pieces.len();
                        add(doc, part, mold);
                        format!(
                            "Made {} on the Mold layer. Hide the part (eye) to see inside. ⌘Z removes it.",
                            if count == 1 { "a one-piece mold".to_owned() } else { format!("{count} mold pieces") }
                        )
                    }));
                }
                match &self.message {
                    Some(Ok(text)) => {
                        ui.weak(text);
                    }
                    Some(Err(text)) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, text);
                    }
                    None => {}
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(kernel: &OcctKernel, body: &Body) -> f64 {
        kernel.evaluate(body).as_ref().as_ref().unwrap().facts.volume
    }

    #[test]
    fn a_two_piece_mold_holds_the_part_shape() {
        let kernel = OcctKernel::default();
        let part = Body::new([0.; 3], [20., 10., 6.]).unwrap();
        let settings = Settings {
            margin: 5.,
            pour: 0.,
            vent: 0.,
            keys: false,
            spread: false,
            ..Settings::default()
        };
        let mold = make(&kernel, &part, settings).unwrap();
        assert_eq!(mold.pieces.len(), 2);
        // The halves plus the part fill the whole block exactly.
        let total: f64 = mold.pieces.iter().map(|(_, b)| volume(&kernel, b)).sum();
        let block = 30. * 20. * 16.;
        assert!((total + 20. * 10. * 6. - block).abs() < 1e-3, "{total}");
        // Split in the middle by default: equal halves.
        let [a, b] = [&mold.pieces[0].1, &mold.pieces[1].1].map(|b| volume(&kernel, b));
        assert!((a - b).abs() < 1e-3);
    }

    #[test]
    fn pour_vents_and_pins_change_the_halves_as_expected() {
        let kernel = OcctKernel::default();
        let part = Body::new([0.; 3], [20., 10., 6.]).unwrap();
        let plain = Settings { margin: 6., pour: 0., vent: 0., keys: false, spread: false, ..Settings::default() };
        let full = Settings { margin: 6., keys: true, spread: true, ..Settings::default() };
        let a = make(&kernel, &part, plain).unwrap();
        let b = make(&kernel, &part, full).unwrap();
        let v = |m: &Mold, i: usize| volume(&kernel, &m.pieces[i].1);
        // Pins add to the bottom; sockets, pour and vents take from the top.
        assert!(v(&b, 0) > v(&a, 0) + 1.);
        assert!(v(&b, 1) < v(&a, 1) - 1.);
        // Spread: the top half sits above the bottom one.
        let (_, bottom_high) = bounds(&kernel, &b.pieces[0].1).unwrap();
        let (top_low, _) = bounds(&kernel, &b.pieces[1].1).unwrap();
        assert!(top_low[2] > bottom_high[2]);
    }

    #[test]
    fn an_open_top_mold_and_bad_settings() {
        let kernel = OcctKernel::default();
        let part = Body::new([0.; 3], [20., 10., 6.]).unwrap();
        let open = make(&kernel, &part, Settings { two_piece: false, margin: 4., ..Settings::default() }).unwrap();
        assert_eq!(open.pieces.len(), 1);
        let (_, high) = bounds(&kernel, &open.pieces[0].1).unwrap();
        assert!((high[2] - 6.).abs() < 1e-6, "flush with the part's top");
        assert!(make(&kernel, &part, Settings { split_at: 9., ..Settings::default() }).is_err());
        assert!(make(&kernel, &part, Settings { margin: 0.5, ..Settings::default() }).is_err());
    }

    #[test]
    fn adding_a_mold_is_one_undo_step_on_its_own_layer() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [12.; 3]).unwrap());
        let part = doc.id_at(0).unwrap();
        let mold = make(&kernel, &doc.bodies()[0].clone(), Settings::default()).unwrap();
        let ids = add(&mut doc, part, mold);
        assert_eq!(ids.len(), 2);
        let layer = doc.body_info(ids[0]).layer;
        assert_eq!(doc.layers()[layer].name, "Mold");
        assert_eq!(doc.steps().0.last().copied(), Some("Mold for Body 1"));
        doc.undo();
        assert_eq!(doc.bodies().len(), 1);
    }
}
