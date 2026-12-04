//! Fit checks: the designed gap between two chosen faces, and the gap to expect
//! once real (printed or machined) sizes are measured.
use crate::{clearance, collisions, Clearance, Part};
use cad_model::{BodyId, Point, Surface};
use glam::DVec3;

/// A face, remembered as its body and a point on it, so the check still finds it
/// after the body is rebuilt or the file is reopened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeatureRef {
    pub body: BodyId,
    pub point: Point,
}

/// A saved check between two faces, with any sizes measured on the real parts.
#[derive(Clone, Debug, PartialEq)]
pub struct FitCheck {
    pub name: String,
    pub features: [FeatureRef; 2],
    /// Measured diameter of each feature, when it is a boss or a hole (mm).
    pub measured: [Option<f64>; 2],
    /// The gap measured directly (feeler gauge, calipers), which wins over the
    /// diameters when given (mm).
    pub measured_gap: Option<f64>,
}

/// What a chosen face is, as far as fit is concerned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FeatureKind {
    /// Outside of a cylinder (a peg, a screw boss).
    Boss {
        diameter: f64,
    },
    /// Inside of a cylinder (a hole, a bore).
    Hole {
        diameter: f64,
    },
    Flat,
    Other,
}

/// Which gaps count as tight and loose. Print profiles supply these per
/// material; the default is a middle-of-the-road guide for FDM printing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Allowance {
    /// Gaps under this need force or sanding (mm).
    pub tight_below: f64,
    /// Gaps over this rattle (mm).
    pub loose_above: f64,
}

impl Default for Allowance {
    fn default() -> Self {
        Self {
            tight_below: 0.1,
            loose_above: 0.5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The parts overlap: they won't go together.
    Interference,
    /// A press fit, or sanding.
    Tight,
    /// Slides together.
    Good,
    /// Rattles.
    Loose,
}

impl Verdict {
    pub fn of(gap_mm: f64, allowance: Allowance) -> Self {
        if gap_mm < 0. {
            Verdict::Interference
        } else if gap_mm < allowance.tight_below {
            Verdict::Tight
        } else if gap_mm <= allowance.loose_above {
            Verdict::Good
        } else {
            Verdict::Loose
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Verdict::Interference => "Interference",
            Verdict::Tight => "Tight",
            Verdict::Good => "Good fit",
            Verdict::Loose => "Loose",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FitReport {
    /// The gap as modelled, between the two faces.
    pub design: Clearance,
    /// True when the modelled faces already cut into each other.
    pub overlapping: bool,
    pub kinds: [FeatureKind; 2],
    /// The gap to expect with the measured sizes (the design gap if none given).
    pub predicted_mm: f64,
    pub verdict: Verdict,
}

impl FitCheck {
    pub fn new(name: impl Into<String>, a: FeatureRef, b: FeatureRef) -> Self {
        Self {
            name: name.into(),
            features: [a, b],
            measured: [None, None],
            measured_gap: None,
        }
    }

    /// Work the check out on the two parts (`parts[i]` must be `features[i].body`;
    /// both may be the same part), judged by the default allowance.
    pub fn evaluate(&self, parts: [&Part; 2]) -> Result<FitReport, String> {
        self.evaluate_with(parts, Allowance::default())
    }

    /// As [`FitCheck::evaluate`], judged by a print profile's allowance.
    pub fn evaluate_with(
        &self,
        parts: [&Part; 2],
        allowance: Allowance,
    ) -> Result<FitReport, String> {
        let mut faces = Vec::new();
        for (feature, part) in self.features.iter().zip(parts) {
            if feature.body != part.id {
                return Err("A fit check was given the wrong part".into());
            }
            let face = part
                .face_at(feature.point)
                .ok_or("A chosen face is no longer there")?;
            faces.push((part.face(face), kind(part, face)));
        }
        let (a, b) = (&faces[0].0, &faces[1].0);
        let design = clearance(a, b).ok_or("A chosen face has no area")?;
        let overlapping = a.id != b.id && !collisions(a, b).is_empty();
        let kinds = [faces[0].1, faces[1].1];
        let predicted_mm = match self.measured_gap {
            Some(gap) => gap,
            None if overlapping => 0.,
            None => {
                // A boss that came out bigger, or a hole that came out smaller, eats
                // into the gap by half the difference in diameter (one side's worth).
                let growth = |kind: FeatureKind, measured: Option<f64>| match (kind, measured) {
                    (FeatureKind::Boss { diameter }, Some(m)) => (m - diameter) / 2.,
                    (FeatureKind::Hole { diameter }, Some(m)) => (diameter - m) / 2.,
                    _ => 0.,
                };
                design.mm - growth(kinds[0], self.measured[0]) - growth(kinds[1], self.measured[1])
            }
        };
        let verdict = if overlapping && self.measured_gap.is_none() {
            Verdict::Interference
        } else {
            Verdict::of(predicted_mm, allowance)
        };
        Ok(FitReport {
            design,
            overlapping,
            kinds,
            predicted_mm,
            verdict,
        })
    }
}

/// A cylinder face is a boss when its normals point away from its middle, a hole
/// when they point inward.
pub(crate) fn kind(part: &Part, face: cad_model::FaceId) -> FeatureKind {
    match part.surface(face) {
        Some(Surface::Plane) => FeatureKind::Flat,
        Some(Surface::Cylinder { radius }) => {
            let triangles: Vec<_> = part.triangles_of(face).collect();
            let corners = triangles.len() as f64 * 3.;
            let middle = triangles.iter().flat_map(|t| t.iter()).sum::<DVec3>() / corners;
            let outward: f64 = triangles
                .iter()
                .map(|t| {
                    let normal = (t[1] - t[0]).cross(t[2] - t[0]);
                    let centre = (t[0] + t[1] + t[2]) / 3.;
                    normal.dot(centre - middle)
                })
                .sum();
            let diameter = 2. * radius;
            if outward >= 0. {
                FeatureKind::Boss { diameter }
            } else {
                FeatureKind::Hole { diameter }
            }
        }
        _ => FeatureKind::Other,
    }
}
