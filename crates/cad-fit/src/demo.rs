//! The two-piece switch enclosure used to show Motion Studio and Fit Check.
//!
//! - **Base**: a 60 × 40 × 25 mm box, 2 mm walls, open on top, with a Ø7 mm screw
//!   boss in the back right corner and a slot in the front wall for the switch.
//! - **Lid**: a 2 mm plate hinged along the back edge, 0.3 mm above the rim when
//!   shut. Underneath it a rib hangs down 4 mm, right above the boss, so the lid
//!   catches the boss before it closes. That's the mistake the demo finds.
//! - **Switch knob**: slides 7.5 mm along the slot with 0.25 mm all round.
use crate::{FeatureRef, FitCheck, Joint, Study};
use cad_model::{Body, BooleanOp, Curve, Document, Feature, Profile};

pub const BOSS_CENTRE: [f64; 2] = [52., 32.];
pub const BOSS_TOP: f64 = 23.;
pub const RIM: f64 = 25.;
/// Lid underside when shut.
pub const LID_BOTTOM: f64 = 25.3;

pub fn switch_enclosure() -> (Document, Study) {
    let block = |origin, w, d, h| Body::extrude_rectangle(origin, w, d, h).expect("valid block");
    let union = |body: Body| Feature::Boolean {
        op: BooleanOp::Union,
        body: Box::new(body),
    };
    let boss = Body::extrude_profile(
        Profile {
            curves: vec![Curve::Circle {
                centre: [BOSS_CENTRE[0], BOSS_CENTRE[1], 1.],
                normal: [0., 0., 1.],
                radius: 3.5,
            }],
            normal: [0., 0., 1.],
        },
        BOSS_TOP - 1.,
    )
    .expect("valid boss");
    let base = block([0., 0., 0.], 60., 40., RIM)
        .with_feature(Feature::Shell {
            point: [30., 20., RIM],
            normal: [0., 0., 1.],
            thickness: 2.,
        })
        .and_then(|b| b.with_feature(union(boss)))
        .and_then(|b| {
            b.with_feature(Feature::Boolean {
                op: BooleanOp::Subtract,
                body: Box::new(block([10., -1., 12.], 14., 4., 4.)),
            })
        })
        .expect("valid base");
    let lid = block([0., 0., LID_BOTTOM], 60., 40., 2.)
        .with_feature(union(block([44., 30., LID_BOTTOM - 4.], 12., 2., 4.2)))
        .expect("valid lid");
    let knob = block([12., -3., 12.25], 4., 6., 3.5);
    let doc = Document::from_bodies(vec![base, lid, knob]);
    let id = |i| doc.id_at(i).expect("three bodies");
    let (base, lid, knob) = (id(0), id(1), id(2));
    let study = Study {
        joints: vec![
            (
                lid,
                Joint::Hinge {
                    pivot: [0., 40., LID_BOTTOM],
                    axis: [-1., 0., 0.],
                    from: 100.,
                    to: 0.,
                },
            ),
            (
                knob,
                Joint::Slider {
                    direction: [1., 0., 0.],
                    from: 0.,
                    to: 7.5,
                },
            ),
        ],
        fits: vec![FitCheck::new(
            "Knob top in slot",
            FeatureRef {
                body: knob,
                point: [14., 1., 15.75],
            },
            FeatureRef {
                body: base,
                point: [17., 1., 16.],
            },
        )],
        ..Study::default()
    };
    (doc, study)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, sweep, FeatureKind, Part, Verdict};
    use cad_model::Tessellator as _;
    use cad_occt::OcctKernel;

    fn parts(doc: &Document, kernel: &OcctKernel) -> Vec<Part> {
        doc.ids()
            .zip(doc.bodies())
            .map(|(id, body)| {
                assert!(
                    kernel.evaluate(body).is_ok(),
                    "{:?}",
                    kernel.evaluate(body).as_ref().as_ref().err()
                );
                Part::new(id, &kernel.shared_mesh(body))
            })
            .collect()
    }

    #[test]
    fn closing_the_lid_catches_the_screw_boss() {
        let kernel = OcctKernel::default();
        let (doc, study) = switch_enclosure();
        let all = parts(&doc, &kernel);
        let (lid, joint) = study.joints[0];
        let others: Vec<Part> = parts(&doc, &kernel)
            .into_iter()
            .filter(|p| p.id != lid)
            .collect();
        let mesh = kernel.shared_mesh(&doc.bodies()[doc.index_of(lid).unwrap()]);
        let result = sweep(lid, &mesh, &joint, &others, 100);
        let first = result.first_collision.expect("the rib hits the boss");
        // Somewhere on the way down, not at the ends.
        assert!(first.value > 1. && first.value < 30., "{}", first.value);
        let hit = first.collisions[0];
        assert_eq!(hit.parts, [lid, doc.id_at(0).unwrap()]);
        // At the boss: near its top, inside its footprint (plus the rib's width).
        let [x, y, z] = hit.location;
        assert!((44. ..=56.).contains(&x), "{x}");
        assert!((y - BOSS_CENTRE[1]).abs() <= 4., "{y}");
        assert!((z - BOSS_TOP).abs() <= 0.5, "{z}");
        // Before that the lid is clear of everything.
        let (_, tightest) = result.tightest.unwrap();
        assert!(tightest.mm >= 0., "{}", tightest.mm);
        // At rest (lid shut) the rib is buried in the boss.
        let shut = check(&all);
        assert!(shut.collisions.iter().any(|c| c.parts.contains(&lid)));
    }

    #[test]
    fn the_switch_slides_with_a_quarter_millimetre_all_round() {
        let kernel = OcctKernel::default();
        let (doc, study) = switch_enclosure();
        let (knob, joint) = study.joints[1];
        let others: Vec<Part> = parts(&doc, &kernel)
            .into_iter()
            .filter(|p| p.id != knob && p.id != study.joints[0].0)
            .collect();
        let mesh = kernel.shared_mesh(&doc.bodies()[doc.index_of(knob).unwrap()]);
        let result = sweep(knob, &mesh, &joint, &others, 30);
        assert!(result.first_collision.is_none());
        let (_, tightest) = result.tightest.unwrap();
        assert!((tightest.mm - 0.25).abs() < 0.01, "{}", tightest.mm);
        assert_eq!(tightest.parts[0], knob);
    }

    #[test]
    fn fit_check_with_measured_sizes() {
        let kernel = OcctKernel::default();
        let (doc, study) = switch_enclosure();
        let all = parts(&doc, &kernel);
        let part = |id| all.iter().find(|p| p.id == id).unwrap();
        let mut fit = study.fits[0].clone();
        let report = fit
            .evaluate([part(fit.features[0].body), part(fit.features[1].body)])
            .unwrap();
        assert!(
            (report.design.mm - 0.25).abs() < 1e-6,
            "{}",
            report.design.mm
        );
        assert_eq!(report.kinds, [FeatureKind::Flat, FeatureKind::Flat]);
        assert_eq!(report.verdict, Verdict::Good);
        // Measured with a feeler gauge after printing: tighter than drawn.
        fit.measured_gap = Some(0.06);
        let report = fit
            .evaluate([part(fit.features[0].body), part(fit.features[1].body)])
            .unwrap();
        assert_eq!(
            (report.predicted_mm, report.verdict),
            (0.06, Verdict::Tight)
        );
    }

    #[test]
    fn peg_and_hole_diameters_change_the_predicted_gap() {
        let kernel = OcctKernel::default();
        // A Ø5.8 peg standing in a Ø6.2 hole: 0.2 mm all round as drawn.
        let plate = Body::extrude_rectangle([0., 0., 0.], 20., 20., 5.)
            .unwrap()
            .with_feature(Feature::Hole {
                centre: [10., 10., 5.],
                direction: [0., 0., -1.],
                diameter: 6.2,
            })
            .unwrap();
        let peg = Body::extrude_profile(
            Profile {
                curves: vec![Curve::Circle {
                    centre: [10., 10., -2.],
                    normal: [0., 0., 1.],
                    radius: 2.9,
                }],
                normal: [0., 0., 1.],
            },
            10.,
        )
        .unwrap();
        let doc = Document::from_bodies(vec![plate, peg]);
        let all = parts(&doc, &kernel);
        let (plate_id, peg_id) = (doc.id_at(0).unwrap(), doc.id_at(1).unwrap());
        let mut fit = FitCheck::new(
            "Peg in hole",
            FeatureRef {
                body: peg_id,
                point: [12.9, 10., 2.],
            },
            FeatureRef {
                body: plate_id,
                point: [13.1, 10., 2.],
            },
        );
        let report = fit.evaluate([&all[1], &all[0]]).unwrap();
        assert!(
            matches!(report.kinds[0], FeatureKind::Boss { diameter } if (diameter - 5.8).abs() < 1e-9)
        );
        assert!(
            matches!(report.kinds[1], FeatureKind::Hole { diameter } if (diameter - 6.2).abs() < 1e-9)
        );
        assert!(
            (report.design.mm - 0.2).abs() < 0.01,
            "{}",
            report.design.mm
        );
        // Printed: the peg came out 0.1 fatter, the hole 0.2 smaller.
        fit.measured = [Some(5.9), Some(6.0)];
        let report = fit.evaluate([&all[1], &all[0]]).unwrap();
        assert!(
            (report.predicted_mm - 0.05).abs() < 0.01,
            "{}",
            report.predicted_mm
        );
        assert_eq!(report.verdict, Verdict::Tight);
        // Measured smaller than the peg: they won't go together.
        fit.measured = [Some(5.9), Some(5.8)];
        assert_eq!(
            fit.evaluate([&all[1], &all[0]]).unwrap().verdict,
            Verdict::Interference
        );
    }
}
