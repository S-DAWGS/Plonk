use super::{apply_features, Allowance, Document, FacePlane, Feature, OcctKernel, Screw, Target};
use cad_model::{Curve, Profile};
use egui::DragValue;
use std::f64::consts::TAU;

const SIZES: [(Screw, f64, f64); 3] = [
    (Screw::M3, 5.5, 2.4),
    (Screw::M4, 7., 3.2),
    (Screw::M5, 8., 4.),
];

#[derive(Default)]
pub(super) struct Panel {
    size: usize,
    dimensions: Option<[f64; 2]>,
    offset: [f64; 2],
}

impl Panel {
    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        target: Option<&Target>,
        kernel: &OcctKernel,
        allowance: Allowance,
    ) -> Option<Result<String, String>> {
        egui::CollapsingHeader::new("Hex nut pocket")
            .show(ui, |ui| {
                ui.weak("Drop a nut into the recess so it stays put while you tighten the screw.");
                ui.horizontal(|ui| {
                    for (i, (screw, _, _)) in SIZES.iter().enumerate() {
                        if ui
                            .selectable_value(&mut self.size, i, screw.label())
                            .changed()
                        {
                            self.dimensions = None;
                        }
                    }
                });
                let (screw, nut_width, nut_height) = SIZES[self.size];
                let defaults = [nut_width + 0.3, nut_height + 0.2];
                let mut dimensions = self.dimensions.unwrap_or(defaults);
                for (label, value) in ["Across flats", "Pocket depth"]
                    .into_iter()
                    .zip(&mut dimensions)
                {
                    ui.horizontal(|ui| {
                        ui.label(label);
                        ui.add(
                            DragValue::new(value)
                                .speed(0.05)
                                .suffix(" mm")
                                .clamp_range(0.1..=30.),
                        );
                    });
                }
                if dimensions != defaults {
                    self.dimensions = Some(dimensions);
                    if ui.small_button("Reset size").clicked() {
                        self.dimensions = None;
                        dimensions = defaults;
                    }
                } else {
                    self.dimensions = None;
                }
                ui.horizontal(|ui| {
                    ui.label("Offset from face centre");
                    for (value, hint) in self
                        .offset
                        .iter_mut()
                        .zip(["Along the flats", "Across the flats"])
                    {
                        ui.add(DragValue::new(value).speed(0.1).suffix(" mm"))
                            .on_hover_text(hint);
                    }
                });
                let bore = screw.clearance_hole(allowance);
                ui.weak(format!("Ø{bore:.2} mm screw hole through the whole part"));
                let Some(target) = target else {
                    ui.weak("Pick a flat face on the nut side of the part.");
                    return None;
                };
                if ui.button("Cut nut pocket").clicked() {
                    let done = format!("Cut {} nut pocket", screw.label());
                    Some(apply(
                        doc,
                        kernel,
                        target,
                        self.offset,
                        dimensions,
                        bore,
                        &done,
                    ))
                } else {
                    None
                }
            })
            .body_returned
            .flatten()
    }
}

/// A regular hexagon with two flats parallel to the face's first axis.
fn recess(face: &FacePlane, offset: [f64; 2], width: f64, depth: f64) -> Feature {
    let radius = width / 3_f64.sqrt();
    let corners: [[f64; 3]; 6] = std::array::from_fn(|i| {
        let (s, c) = (i as f64 * TAU / 6.).sin_cos();
        face.at([offset[0] + c * radius, offset[1] + s * radius])
    });
    let curves = (0..6)
        .map(|i| Curve::Line {
            a: corners[i],
            b: corners[(i + 1) % 6],
        })
        .collect();
    Feature::Extrude {
        profile: Profile {
            curves,
            normal: face.normal,
        },
        distance: -depth,
    }
}

fn apply(
    doc: &mut Document,
    kernel: &OcctKernel,
    target: &Target,
    offset: [f64; 2],
    [width, depth]: [f64; 2],
    bore: f64,
    done: &str,
) -> Result<String, String> {
    if ![width, depth, bore]
        .into_iter()
        .chain(offset)
        .all(f64::is_finite)
        || depth <= 0.
        || bore <= 0.
        || width <= bore
    {
        return Err("Enter a positive depth and make the pocket wider than the screw hole.".into());
    }
    if doc.is_body_locked(target.body) {
        return Err("Unlock the part before cutting the nut pocket.".into());
    }
    let body = &doc.bodies()[doc.index_of(target.body).ok_or("Pick a part to cut.")?];
    let volume = |body| {
        kernel
            .evaluate(body)
            .as_ref()
            .as_ref()
            .map(|e| e.facts.volume)
            .map_err(Clone::clone)
    };

    // Check just beyond the pocket to make sure all six walls and the seat remain.
    let (check_width, check_depth) = (width + 0.1, depth + 0.05);
    let probe = body.with_feature(recess(&target.face, offset, check_width, check_depth))?;
    let expected = 3_f64.sqrt() / 2. * check_width.powi(2) * check_depth;
    let before = volume(body)?;
    if !volume(&probe).is_ok_and(|after| (before - after - expected).abs() < 1e-5) {
        return Err("The pocket needs solid material around and below it. Move it inward, make it shallower, or choose an undrilled spot.".into());
    }
    let features = vec![
        recess(&target.face, offset, width, depth),
        Feature::Hole {
            centre: target.face.at(offset),
            direction: target.face.normal.map(|v| -v),
            diameter: bore,
        },
    ];
    apply_features(doc, kernel, target.body, Ok(features), done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Body;
    use glam::DVec3;

    fn block(kernel: &OcctKernel, height: f64, normal: [f64; 3]) -> (Document, Target) {
        let body = Body::extrude_rectangle([0.; 3], 20., 20., height).unwrap();
        let doc = Document::from_bodies(vec![body]);
        let built = kernel.evaluate(&doc.bodies()[0]);
        let index = built
            .as_ref()
            .as_ref()
            .unwrap()
            .mesh
            .planes
            .iter()
            .position(|plane| plane.is_some_and(|p| p.normal == normal))
            .unwrap();
        let target = super::super::target(
            &doc,
            kernel,
            doc.id_at(0).unwrap(),
            cad_model::FaceId(index),
        )
        .unwrap();
        (doc, target)
    }

    #[test]
    fn recess_measures_across_flats_on_the_face() {
        let kernel = OcctKernel::default();
        let (_, target) = block(&kernel, 10., [1., 0., 0.]);
        let offset = [1., 2.];
        let Feature::Extrude { profile, distance } = recess(&target.face, offset, 7.3, 3.4) else {
            panic!("Expected an extruded pocket");
        };
        assert_eq!(profile.normal, [1., 0., 0.]);
        assert_eq!(distance, -3.4);
        let centre = DVec3::from_array(target.face.at(offset));
        assert_eq!(profile.curves.len(), 6);
        for curve in profile.curves {
            let Curve::Line { a, b } = curve else {
                panic!("Expected a flat side")
            };
            let (a, b) = (DVec3::from_array(a), DVec3::from_array(b));
            assert!((((a + b) / 2. - centre).length() - 3.65).abs() < 1e-9);
            assert_eq!((a.x, b.x), (20., 20.));
        }
    }

    #[test]
    fn pocket_and_bore_cut_exactly_and_undo_together() {
        let kernel = OcctKernel::default();
        let (mut doc, target) = block(&kernel, 8., [0., 0., 1.]);
        let original = doc.bodies()[0].clone();
        let before = doc.history_depth();
        let (width, depth, bore) = (5.8_f64, 2.6, 3.4_f64);
        apply(
            &mut doc,
            &kernel,
            &target,
            [2., -1.],
            [width, depth],
            bore,
            "Cut M3 nut pocket",
        )
        .unwrap();
        assert_eq!(doc.history_depth(), before + 1);

        let mut scene = Vec::new();
        cad_io::encode(&doc, &mut scene).unwrap();
        let saved = cad_io::decode(std::str::from_utf8(&scene).unwrap()).unwrap();
        let built = kernel.evaluate(&saved.bodies()[0]);
        let facts = &built.as_ref().as_ref().unwrap().facts;
        let removed = 3_f64.sqrt() / 2. * width.powi(2) * depth
            + std::f64::consts::PI * (bore / 2.).powi(2) * (8. - depth);
        assert!(facts.valid && facts.solids == 1);
        assert!((facts.volume - (3200. - removed)).abs() < 1e-5);
        assert!(doc.undo());
        assert_eq!(doc.bodies()[0], original);
        assert!(doc.redo());
        assert_eq!(doc.bodies()[0], saved.bodies()[0]);
    }

    #[test]
    fn slip_off_edge_or_through_wall_leaves_the_part_intact() {
        let kernel = OcctKernel::default();
        let (mut doc, target) = block(&kernel, 3., [0., 0., 1.]);
        let before = doc.bodies()[0].clone();
        let history = doc.history_depth();
        for (offset, dimensions) in [
            ([8., 0.], [5.8, 2.6]),
            ([0., 0.], [5.8, 3.]),
            ([0., 0.], [3.4, 2.6]),
            ([f64::NAN, 0.], [5.8, 2.6]),
        ] {
            assert!(apply(&mut doc, &kernel, &target, offset, dimensions, 3.4, "").is_err());
            assert_eq!(doc.bodies()[0], before);
            assert_eq!(doc.history_depth(), history);
        }
    }
}
