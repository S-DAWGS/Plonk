//! What your printer really needs, learnt from the printer test kit: the gap
//! a peg needs to slide into a hole, and how much bigger or smaller insert
//! holes should be than the chart says. Saved in the app's data folder as
//! `calibration.txt`, and used by Fit Check, Enclosure tools and the Hole tool.
use cad_model::{Body, BooleanOp, BodyId, Curve, Document, Feature, Profile};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    /// The total gap (hole minus peg, mm) that slid in nicely. None: not tested.
    pub fit_gap: Option<f64>,
    /// Added to every insert hole from the chart (mm).
    pub insert_adjust: f64,
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            fit_gap: None,
            insert_adjust: 0.,
        }
    }
}

static CURRENT: Mutex<Option<Calibration>> = Mutex::new(None);

fn file() -> std::path::PathBuf {
    crate::recovery::application_data().join("calibration.txt")
}

fn parse(text: &str) -> Calibration {
    let mut c = Calibration::default();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(key), Some(value)) = (parts.next(), parts.next().and_then(|v| v.parse::<f64>().ok())) else {
            continue;
        };
        if !value.is_finite() {
            continue;
        }
        match key {
            "fit_gap" => c.fit_gap = Some(value.clamp(0., 2.)),
            "insert_adjust" => c.insert_adjust = value.clamp(-1., 1.),
            _ => {}
        }
    }
    c
}

fn format(c: Calibration) -> String {
    let mut out = String::new();
    if let Some(gap) = c.fit_gap {
        out.push_str(&std::format!("fit_gap {gap}\n"));
    }
    out.push_str(&std::format!("insert_adjust {}\n", c.insert_adjust));
    out
}

/// The saved calibration (read once, then kept).
pub fn current() -> Calibration {
    let mut slot = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    *slot.get_or_insert_with(|| std::fs::read_to_string(file()).map(|t| parse(&t)).unwrap_or_default())
}

pub fn set(c: Calibration) {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
    let path = file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, format(c));
}

/// The fit allowance with your printer's tested gap: the per-side gap that
/// slid nicely is "good", a bit under it is tight.
pub fn adjust(mut a: cad_fit::Allowance) -> cad_fit::Allowance {
    if let Some(gap) = current().fit_gap {
        let side = gap / 2.;
        a.tight_below = (side - 0.05).max(0.);
        a.loose_above = a.loose_above.max(side + 0.25);
    }
    a
}

/// Gaps on the fit test plate, total (hole minus peg), mm.
pub const GAPS: [f64; 5] = [0.1, 0.2, 0.3, 0.4, 0.5];
/// Insert hole steps either side of the chart size, mm.
pub const STEPS: [f64; 5] = [-0.2, -0.1, 0., 0.1, 0.2];
const PEG: f64 = 6.;

fn circle(centre: [f64; 3], diameter: f64) -> Profile {
    Profile {
        curves: vec![Curve::Circle { centre, normal: [0., 0., 1.], radius: diameter / 2. }],
        normal: [0., 0., 1.],
    }
}

fn label(kernel: &cad_occt::OcctKernel, plate: Body, text: &str, x: f64, plate_width: f64) -> Result<Body, String> {
    let s = crate::text::Settings {
        text: text.into(),
        font: 0,
        height: 3.5,
        depth: 0.6,
        emboss: false,
        side: crate::text::Side::Top,
        offset: [x - plate_width / 2., -4.5],
    };
    crate::text::apply(kernel, &plate, &s)
}

/// The test pieces: a plate of five holes with their gaps cut in, a peg to
/// try in each, and a plate of five insert holes around the chart size.
pub fn kit(kernel: &cad_occt::OcctKernel, insert: usize) -> Result<Vec<(String, Body)>, String> {
    let chart = cad_fit::inserts::INSERTS[insert];
    let adjust = current().insert_adjust;
    let (w, d) = (70., 20.);
    // Fit plate, at the origin.
    let mut plate = Body::extrude_rectangle([0., 0., 0.], w, d, 4.)?.drawn();
    for (k, gap) in GAPS.iter().enumerate() {
        let x = 7. + 14. * k as f64;
        plate = plate.with_feature(Feature::Hole {
            centre: [x, 13., 4.],
            direction: [0., 0., -1.],
            diameter: PEG + gap,
        })?;
        plate = label(kernel, plate, &std::format!(".{}", (gap * 10.).round()), x, w)?;
    }
    // A peg on a small grip.
    let base = Body::extrude_rectangle([0., 26., 0.], 14., 14., 3.)?.drawn();
    let pin = Body::extrude_profile(circle([7., 33., 2.5], PEG), 12.5)?;
    let peg = base.with_feature(Feature::Boolean { op: BooleanOp::Union, body: Box::new(pin) })?;
    // Insert plate, beside the fit plate.
    let (iw, id, ih) = (70., 22., chart.depth() + 3.);
    let mut inserts = Body::extrude_rectangle([0., -30., 0.], iw, id, ih)?.drawn();
    for (k, step) in STEPS.iter().enumerate() {
        let x = 7. + 14. * k as f64;
        inserts = inserts.with_feature(cad_fit::inserts::feature(
            [x, -30. + 14., ih],
            [0., 0., -1.],
            chart.hole + adjust + step,
            chart.depth(),
        )?)?;
        let text = if *step == 0. { "0".to_owned() } else { std::format!("{:+.1}", step).replace("0.", ".") };
        // The label sits below the holes, in plate coordinates.
        let s = crate::text::Settings {
            text,
            font: 0,
            height: 3.5,
            depth: 0.6,
            emboss: false,
            side: crate::text::Side::Top,
            offset: [x - iw / 2., -id / 2. + 3.5],
        };
        inserts = crate::text::apply(kernel, &inserts, &s)?;
    }
    for (name, body) in [("fit plate", &plate), ("peg", &peg), ("insert plate", &inserts)] {
        kernel.evaluate(body).as_ref().as_ref().map_err(|e| std::format!("The {name} didn't build: {e}"))?;
    }
    Ok(vec![
        ("Fit test: holes".into(), plate),
        ("Fit test: peg".into(), peg),
        (std::format!("Insert test: {}", chart.name), inserts),
    ])
}

/// Add the kit on its own "Test prints" layer, as one undo step.
pub fn add_kit(doc: &mut Document, kernel: &cad_occt::OcctKernel, insert: usize) -> Result<Vec<BodyId>, String> {
    let pieces = kit(kernel, insert)?;
    let layer = doc
        .layers()
        .iter()
        .position(|l| l.name == "Test prints")
        .unwrap_or_else(|| doc.add_layer("Test prints"));
    let names: Vec<String> = pieces.iter().map(|(n, _)| n.clone()).collect();
    let ids = doc.add_all(pieces.into_iter().map(|(_, b)| b).collect());
    for (id, name) in ids.iter().zip(names) {
        let mut info = doc.body_info(*id);
        info.name = name;
        info.layer = layer;
        doc.set_body_info(*id, info);
    }
    doc.name_last_step("Printer test kit");
    Ok(ids)
}

/// The "My printer" section of Slice & Export.
pub fn ui(ui: &mut egui::Ui) -> bool {
    let mut c = current();
    let before = c;
    let mut make_kit = false;
    ui.strong("My printer");
    ui.horizontal(|ui| {
        if ui
            .button("Make printer test kit")
            .on_hover_text("Adds a hole plate, a peg and an insert plate on a Test prints layer")
            .clicked()
        {
            make_kit = true;
        }
    });
    ui.weak("Print it, try the peg in each hole and an insert in each hole, then pick what worked:");
    ui.horizontal_wrapped(|ui| {
        ui.label("Peg slid in nicely at");
        for gap in GAPS {
            if ui.selectable_label(c.fit_gap == Some(gap), std::format!("{gap:.1}")).clicked() {
                c.fit_gap = Some(gap);
            }
        }
        if ui.selectable_label(c.fit_gap.is_none(), "Not tested").clicked() {
            c.fit_gap = None;
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Best insert hole");
        for step in STEPS {
            let name = if step == 0. { "chart".to_owned() } else { std::format!("{step:+.1}") };
            let target = (c.insert_adjust - step).abs() < 1e-9;
            if ui.selectable_label(target, name).clicked() {
                c.insert_adjust = step;
            }
        }
    });
    if c != before {
        set(c);
    }
    if let Some(gap) = c.fit_gap {
        ui.weak(std::format!(
            "Fit Check and Enclosure tools now use your {gap:.1} mm gap. Insert holes are {}.",
            if c.insert_adjust == 0. { "the chart size".to_owned() } else { std::format!("{:+.1} mm from the chart", c.insert_adjust) }
        ));
    }
    make_kit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_round_trips_and_ignores_rubbish() {
        let c = Calibration { fit_gap: Some(0.3), insert_adjust: -0.1 };
        assert_eq!(parse(&format(c)), c);
        assert_eq!(parse("fit_gap nan\nwho knows\ninsert_adjust 9"), Calibration { fit_gap: None, insert_adjust: 1. });
    }

    #[test]
    fn the_kit_builds_with_its_holes_and_labels() {
        let kernel = cad_occt::OcctKernel::default();
        let pieces = kit(&kernel, cad_fit::inserts::DEFAULT).unwrap();
        assert_eq!(pieces.len(), 3);
        let facts = |b: &Body| {
            let e = kernel.evaluate(b);
            let f = &e.as_ref().as_ref().unwrap().facts;
            (f.cylindrical_faces, f.solids)
        };
        // Five round holes in the fit plate, five insert holes in the other.
        assert!(facts(&pieces[0].1).0 >= 5);
        assert!(facts(&pieces[2].1).0 >= 5);
        assert_eq!(facts(&pieces[1].1).1, 1);
    }
}
