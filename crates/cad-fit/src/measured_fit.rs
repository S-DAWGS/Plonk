//! Small cylindrical fit samples for a physical mating part.
use crate::FeatureKind;
use cad_model::{Body, BooleanOp, Curve, Feature, Point, Profile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleShape {
    Socket,
    Peg,
}

impl SampleShape {
    pub fn from_feature(kind: FeatureKind) -> Option<Self> {
        match kind {
            FeatureKind::Hole { .. } => Some(Self::Socket),
            FeatureKind::Boss { .. } => Some(Self::Peg),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Sample {
    pub body: Body,
    pub diameter_mm: f64,
    /// Diameter difference, not the gap on each side.
    pub clearance_mm: f64,
    pub marks: usize,
}

/// Three sizes, ordered from tighter to looser. Edge notches identify the
/// samples without putting text or bumps on the mating surface.
pub fn samples(
    shape: SampleShape,
    measured_mm: f64,
    middle_clearance_mm: f64,
    step_mm: f64,
    contact_depth_mm: f64,
) -> Result<[Sample; 3], String> {
    if !measured_mm.is_finite() || !(1.0..=160.0).contains(&measured_mm) {
        return Err("Enter a measured mating diameter from 1 to 160 mm.".into());
    }
    if !middle_clearance_mm.is_finite() || !step_mm.is_finite() || !(0.01..=2.).contains(&step_mm) {
        return Err("Use a sample step from 0.01 to 2 mm.".into());
    }
    if !contact_depth_mm.is_finite() || !(1.0..=50.0).contains(&contact_depth_mm) {
        return Err("Enter a contact depth from 1 to 50 mm.".into());
    }
    let gaps = [-1., 0., 1.].map(|i| middle_clearance_mm + i * step_mm);
    if gaps.iter().any(|g| !(-2.0..=5.0).contains(g)) {
        return Err("Keep each total diameter clearance between −2 and 5 mm.".into());
    }
    let sign = if shape == SampleShape::Socket {
        1.
    } else {
        -1.
    };
    let diameters = gaps.map(|g| measured_mm + sign * g);
    if diameters.iter().any(|d| *d < 0.5 || *d > 165.) {
        return Err("Those clearances produce a sample outside 0.5 to 165 mm.".into());
    }
    let pad = diameters.into_iter().fold(0_f64, f64::max) + 8.;
    let mut out = Vec::with_capacity(3);
    for (i, (diameter, gap)) in diameters.into_iter().zip(gaps).enumerate() {
        let x = i as f64 * (pad + 3.);
        let z = if shape == SampleShape::Socket {
            contact_depth_mm
        } else {
            2.
        };
        let mut body =
            Body::extrude_rectangle([x, 0., 0.], pad, pad, z).map_err(|e| e.to_string())?;
        let centre = [x + pad / 2., pad / 2., z];
        let feature = match shape {
            SampleShape::Socket => Feature::Hole {
                centre,
                direction: [0., 0., -1.],
                diameter,
            },
            SampleShape::Peg => Feature::Boolean {
                op: BooleanOp::Union,
                body: Box::new(cylinder(
                    [centre[0], centre[1], z - 0.3],
                    diameter / 2.,
                    contact_depth_mm + 0.3,
                )?),
            },
        };
        body = body.with_feature(feature).map_err(|e| e.to_string())?;
        for mark in 0..=i {
            let cutter = Body::new([x + 1. + 2. * mark as f64, -0.5, -0.5], [1.1, 1.7, z + 1.])
                .map_err(|e| e.to_string())?;
            body = body
                .with_feature(Feature::Boolean {
                    op: BooleanOp::Subtract,
                    body: Box::new(cutter),
                })
                .map_err(|e| e.to_string())?;
        }
        out.push(Sample {
            body,
            diameter_mm: diameter,
            clearance_mm: gap,
            marks: i + 1,
        });
    }
    out.try_into()
        .map_err(|_| "Could not make three fit samples.".into())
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
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::{Surface, Tessellator};
    use cad_occt::OcctKernel;

    #[test]
    fn three_real_solids_match_the_mating_diameters_and_are_labeled() {
        let kernel = OcctKernel::default();
        for (shape, expected) in [
            (SampleShape::Socket, [20.1, 20.2, 20.3]),
            (SampleShape::Peg, [19.9, 19.8, 19.7]),
        ] {
            let parts = samples(shape, 20.0, 0.2, 0.1, 6.0).unwrap();
            for (i, p) in parts.iter().enumerate() {
                assert_eq!(p.marks, i + 1);
                assert!((p.diameter_mm - expected[i]).abs() < 1e-9);
                let evaluated = kernel.evaluate(&p.body);
                let facts = &evaluated.as_ref().as_ref().unwrap().facts;
                assert!(facts.valid && facts.solids == 1 && facts.volume > 0.);
                let mesh = kernel.shared_mesh(&p.body);
                assert!(mesh.faces.iter().any(|surface| matches!(surface, Surface::Cylinder { radius } if (2. * radius - expected[i]).abs() < 1e-7)));
            }
        }
    }

    #[test]
    fn rejects_nonfinite_and_impossible_dimensions() {
        assert!(samples(SampleShape::Socket, f64::NAN, 0.2, 0.1, 5.).is_err());
        assert!(samples(SampleShape::Peg, 1.0, 2.0, 0.1, 5.).is_err());
        assert!(samples(SampleShape::Socket, 20., 0.2, 0., 5.).is_err());
    }
}
