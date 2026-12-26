//! Fit coupons: a small test print for one fit check. A plate of holes (or slots)
//! and a bar of pegs (or tabs), stepping through five clearances around the
//! designed gap. Print both, try each peg in its hole, and the one that fits the
//! way you want tells you the gap your printer really needs.
//!
//! Pegs and holes are in the same order, left to right; the notched corner marks
//! the tightest end on both pieces.
use crate::{FeatureKind, FitReport};
use cad_model::{Body, BooleanOp, Curve, Feature, Point, Profile};

/// Gap between neighbouring steps (mm).
pub const STEP_MM: f64 = 0.1;
const STEPS: usize = 5;
const PLATE_MM: f64 = 4.;
const BAR_MM: f64 = 3.;
const PEG_MM: f64 = 8.;
/// Tabs and slots: the tab's thickness, across the gap (mm).
const TAB_MM: f64 = 4.;

pub struct Coupon {
    /// The plate (holes or slots), then the bar (pegs or tabs).
    pub bodies: Vec<Body>,
    /// Gap of each step, left to right (mm, on each side).
    pub clearances: Vec<f64>,
    /// Where each peg's or tab's middle sits along X, left to right.
    pub positions: Vec<f64>,
    /// How far the bar sits behind the plate (along Y), so a test can slide the
    /// pegs into the holes.
    pub bar_offset: f64,
    pub description: String,
}

/// Five steps, 0.1 mm apart, centred on the designed gap (never below 0).
pub fn clearances(design_mm: f64) -> Vec<f64> {
    let first = (design_mm - 2. * STEP_MM).max(0.);
    (0..STEPS)
        .map(|k| round(first + STEP_MM * k as f64))
        .collect()
}

fn round(v: f64) -> f64 {
    (v * 1000.).round() / 1000.
}

/// A coupon for `report`, with its front left corner at `corner`.
pub fn coupon(report: &FitReport, corner: Point) -> Result<Coupon, String> {
    if !report.design.mm.is_finite() || report.design.mm < 0. || corner.iter().any(|v| !v.is_finite()) {
        return Err("Fit coupon needs a finite designed gap and placement.".into());
    }
    let gaps = clearances(report.design.mm);
    if gaps.iter().any(|v| !v.is_finite()) {
        return Err("The fit coupon gap is too large.".into());
    }
    match report.kinds {
        [FeatureKind::Boss { diameter: peg }, FeatureKind::Hole { diameter: hole }]
        | [FeatureKind::Hole { diameter: hole }, FeatureKind::Boss { diameter: peg }] => {
            if !peg.is_finite() || !hole.is_finite() || peg <= 0. || hole <= 0. {
                return Err("Fit coupon needs positive, finite peg and hole diameters.".into());
            }
            if gaps.iter().any(|gap| hole / 2. - gap <= 1e-9) {
                return Err("Five clearance steps would make a peg zero or negative in diameter. Check the mating placement or use Fit Test: Match a real part with smaller clearance steps.".into());
            }
            pegs_and_holes(hole, gaps, corner)
        }
        [FeatureKind::Flat, FeatureKind::Flat] => tabs_and_slots(gaps, corner),
        _ => Err("Coupons need a boss and a hole, or two flat faces".into()),
    }
}

/// A plate with holes of the designed diameter, and a bar of pegs each a step
/// thinner.
fn pegs_and_holes(hole: f64, gaps: Vec<f64>, [x0, y0, z0]: Point) -> Result<Coupon, String> {
    let pitch = hole + 6.;
    let width = pitch * STEPS as f64;
    let depth = hole + 8.;
    let positions: Vec<f64> = (0..STEPS).map(|k| x0 + pitch * (k as f64 + 0.5)).collect();
    let mut plate = block([x0, y0, z0], width, depth, PLATE_MM)?;
    for x in &positions {
        plate = plate
            .with_feature(Feature::Hole {
                centre: [*x, y0 + depth / 2., z0 + PLATE_MM],
                direction: [0., 0., -1.],
                diameter: hole,
            })?;
    }
    let bar_offset = depth + 5.;
    let (by, bar_depth) = (y0 + bar_offset, depth);
    let mut bar = block([x0, by, z0], width, bar_depth, BAR_MM)?;
    for (x, gap) in positions.iter().zip(&gaps) {
        let peg = cylinder(
            [*x, by + bar_depth / 2., z0 + BAR_MM - 0.5],
            hole / 2. - gap,
            PEG_MM + 0.5,
        )?;
        bar = bar.with_feature(union(peg))?;
    }
    let description = format!(
        "Ø{hole:.2} holes; pegs left to right leave {} mm all round. The notched corner is the tightest.",
        list(&gaps)
    );
    finish(
        plate,
        bar,
        gaps,
        positions,
        bar_offset,
        [x0, y0, z0],
        description,
    )
}

/// A plate with slots, and a bar of 4 mm tabs; each slot is a step wider.
fn tabs_and_slots(gaps: Vec<f64>, [x0, y0, z0]: Point) -> Result<Coupon, String> {
    let pitch = TAB_MM + 2. * gaps[STEPS - 1] + 6.;
    let width = pitch * STEPS as f64;
    let depth = 16.;
    let positions: Vec<f64> = (0..STEPS).map(|k| x0 + pitch * (k as f64 + 0.5)).collect();
    let mut plate = block([x0, y0, z0], width, depth, PLATE_MM)?;
    for (x, gap) in positions.iter().zip(&gaps) {
        let slot = TAB_MM + 2. * gap;
        plate = plate
            .with_feature(subtract(block(
                [x - slot / 2., y0 + 3., z0 - 1.],
                slot,
                depth - 6.,
                PLATE_MM + 2.,
            )?))?;
    }
    let bar_offset = depth + 5.;
    let by = y0 + bar_offset;
    let mut bar = block([x0, by, z0], width, depth, BAR_MM)?;
    for x in &positions {
        let tab = block(
            [x - TAB_MM / 2., by + 4., z0 + BAR_MM - 0.5],
            TAB_MM,
            depth - 8.,
            PEG_MM + 0.5,
        )?;
        bar = bar.with_feature(union(tab))?;
    }
    let description = format!(
        "4 mm tabs; slots left to right leave {} mm each side. The notched corner is the tightest.",
        list(&gaps)
    );
    finish(
        plate,
        bar,
        gaps,
        positions,
        bar_offset,
        [x0, y0, z0],
        description,
    )
}

/// Notch the tightest corner of both pieces, so they can't be read backwards.
fn finish(
    plate: Body,
    bar: Body,
    clearances: Vec<f64>,
    positions: Vec<f64>,
    bar_offset: f64,
    [x0, y0, z0]: Point,
    description: String,
) -> Result<Coupon, String> {
    let notch = |y: f64| -> Result<Feature, String> {
        Ok(subtract(block([x0 - 1., y - 1., z0 - 1.], 3., 3., 20.)?))
    };
    let plate = plate.with_feature(notch(y0)?)?;
    let bar = bar.with_feature(notch(y0 + bar_offset)?)?;
    Ok(Coupon {
        bodies: vec![plate, bar],
        clearances,
        positions,
        bar_offset,
        description,
    })
}

fn list(gaps: &[f64]) -> String {
    gaps.iter()
        .map(|g| format!("{g:.2}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn block(origin: Point, w: f64, d: f64, h: f64) -> Result<Body, String> {
    Body::extrude_rectangle(origin, w, d, h).map_err(str::to_owned)
}

fn cylinder(base: Point, radius: f64, height: f64) -> Result<Body, String> {
    Body::extrude_profile(
        Profile {
            curves: vec![Curve::Circle {
                centre: base,
                normal: [0., 0., 1.],
                radius,
            }],
            normal: [0., 0., 1.],
        },
        height,
    )
    .map_err(str::to_owned)
}

fn union(body: Body) -> Feature {
    Feature::Boolean {
        op: BooleanOp::Union,
        body: Box::new(body),
    }
}

fn subtract(body: Body) -> Feature {
    Feature::Boolean {
        op: BooleanOp::Subtract,
        body: Box::new(body),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FeatureRef, FitCheck, Part, Pose};
    use cad_model::{Document, Tessellator};
    use cad_occt::OcctKernel;
    use glam::{DMat3, DVec3};

    #[test]
    fn steps_centre_on_the_design_and_never_go_negative() {
        assert_eq!(clearances(0.25), [0.05, 0.15, 0.25, 0.35, 0.45]);
        assert_eq!(clearances(0.05), [0., 0.1, 0.2, 0.3, 0.4]);
    }

    /// Slide the bar onto the plate and check every peg's gap in its hole.
    fn measured_gaps(
        coupon: &Coupon,
        on_peg: impl Fn(f64, f64) -> Point,
        in_hole: impl Fn(f64, f64) -> Point,
    ) -> Vec<f64> {
        let kernel = OcctKernel::default();
        let doc = Document::from_bodies(coupon.bodies.clone());
        for body in doc.bodies() {
            assert!(
                kernel.evaluate(body).is_ok(),
                "{:?}",
                kernel.evaluate(body).as_ref().as_ref().err()
            );
        }
        let (plate_id, bar_id) = (doc.id_at(0).unwrap(), doc.id_at(1).unwrap());
        let plate = Part::new(plate_id, &kernel.shared_mesh(&doc.bodies()[0]));
        let slid = Pose {
            rotation: DMat3::IDENTITY,
            shift: DVec3::new(0., -coupon.bar_offset, 0.),
        };
        let bar = Part::posed(bar_id, &kernel.shared_mesh(&doc.bodies()[1]), &slid);
        coupon
            .positions
            .iter()
            .zip(&coupon.clearances)
            .map(|(&x, &gap)| {
                let fit = FitCheck::new(
                    "step",
                    FeatureRef {
                        body: bar_id,
                        point: on_peg(x, gap),
                    },
                    FeatureRef {
                        body: plate_id,
                        point: in_hole(x, gap),
                    },
                );
                fit.evaluate([&bar, &plate]).unwrap().design.mm
            })
            .collect()
    }

    #[test]
    fn peg_coupon_gaps_match_their_labels() {
        let hole = 6.2;
        let report = FitReport {
            design: crate::Clearance {
                mm: 0.2,
                points: [[0.; 3]; 2],
                parts: [crate::tests::body_id(0); 2],
            },
            overlapping: false,
            kinds: [
                FeatureKind::Boss { diameter: 5.8 },
                FeatureKind::Hole { diameter: hole },
            ],
            predicted_mm: 0.2,
            verdict: crate::Verdict::Good,
        };
        let coupon = coupon(&report, [100., 0., 0.]).unwrap();
        assert_eq!(coupon.clearances, [0., 0.1, 0.2, 0.3, 0.4]);
        let y = (hole + 8.) / 2.;
        let gaps = measured_gaps(
            &coupon,
            |x, gap| [x + hole / 2. - gap, y, 6.],
            |x, _| [x + hole / 2., y, 2.],
        );
        for (got, want) in gaps.iter().zip(&coupon.clearances) {
            assert!((got - want).abs() < 0.01, "{gaps:?}");
        }
    }

    #[test]
    fn impossible_small_pegs_and_large_gaps_return_errors_not_panics() {
        let mut report = FitReport {
            design: crate::Clearance {
                mm: 3.,
                points: [[0.; 3]; 2],
                parts: [crate::tests::body_id(0); 2],
            },
            overlapping: false,
            kinds: [FeatureKind::Boss { diameter: 5.8 }, FeatureKind::Hole { diameter: 6.2 }],
            predicted_mm: 3.,
            verdict: crate::Verdict::Loose,
        };
        let why = coupon(&report, [0.; 3]).err().unwrap();
        assert!(why.contains("peg zero or negative"), "{why}");
        report.design.mm = 0.05;
        report.kinds = [FeatureKind::Boss { diameter: 0.5 }, FeatureKind::Hole { diameter: 0.6 }];
        assert!(coupon(&report, [0.; 3]).err().unwrap().contains("peg zero or negative"));
        report.kinds = [FeatureKind::Boss { diameter: 5.8 }, FeatureKind::Hole { diameter: 6.2 }];
        assert!(coupon(&report, [f64::MAX, 0., 0.]).is_err());
        assert!(coupon(&report, [f64::INFINITY, 0., 0.]).is_err());
        report.design.mm = f64::NAN;
        assert!(coupon(&report, [0.; 3]).is_err());
        report.design.mm = f64::MAX;
        report.kinds = [FeatureKind::Flat, FeatureKind::Flat];
        assert!(coupon(&report, [0.; 3]).is_err());
    }

    #[test]
    fn slot_coupon_gaps_match_their_labels() {
        let report = FitReport {
            design: crate::Clearance {
                mm: 0.25,
                points: [[0.; 3]; 2],
                parts: [crate::tests::body_id(0); 2],
            },
            overlapping: false,
            kinds: [FeatureKind::Flat, FeatureKind::Flat],
            predicted_mm: 0.25,
            verdict: crate::Verdict::Good,
        };
        let coupon = coupon(&report, [0.; 3]).unwrap();
        let gaps = measured_gaps(
            &coupon,
            |x, _| [x + TAB_MM / 2., 8., 6.],
            |x, gap| [x + TAB_MM / 2. + gap, 8., 2.],
        );
        for (got, want) in gaps.iter().zip(&coupon.clearances) {
            assert!((got - want).abs() < 0.01, "{gaps:?}");
        }
        // Mixed kinds have no coupon.
        let mut odd = report.clone();
        odd.kinds = [FeatureKind::Flat, FeatureKind::Hole { diameter: 3. }];
        assert!(super::coupon(&odd, [0.; 3]).is_err());
    }
}
