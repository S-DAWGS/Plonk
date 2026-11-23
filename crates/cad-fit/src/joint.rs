//! Hinges and sliders, and sweeping a part through its range to find the
//! tightest clearance and the first collision.
use crate::{check_against, Clearance, Collision, Part};
use cad_model::{BodyId, Mesh, Placement, Point};
use glam::{DMat3, DVec3};

/// A rigid move: turn by `rotation`, then shift. p' = R p + t.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub rotation: DMat3,
    pub shift: DVec3,
}

impl Pose {
    pub const IDENTITY: Pose = Pose {
        rotation: DMat3::IDENTITY,
        shift: DVec3::ZERO,
    };

    pub fn apply(&self, p: DVec3) -> DVec3 {
        self.rotation * p + self.shift
    }

    /// As the document's placement: the 3 × 3 rotation row by row, then the shift.
    pub fn placement(&self) -> Placement {
        let r = |row: usize, col: usize| self.rotation.col(col)[row];
        [
            r(0, 0),
            r(0, 1),
            r(0, 2),
            r(1, 0),
            r(1, 1),
            r(1, 2),
            r(2, 0),
            r(2, 1),
            r(2, 2),
            self.shift.x,
            self.shift.y,
            self.shift.z,
        ]
    }
}

/// How a part moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Joint {
    /// Turns about the line through `pivot` along `axis` (right-hand rule), from
    /// `from` to `to` degrees. 0° is where the part was modelled.
    Hinge {
        pivot: Point,
        axis: Point,
        from: f64,
        to: f64,
    },
    /// Slides along `direction`, from `from` to `to` mm. 0 is where it was modelled.
    Slider {
        direction: Point,
        from: f64,
        to: f64,
    },
}

impl Joint {
    /// The two limits, in the order the motion runs.
    pub fn limits(&self) -> (f64, f64) {
        match *self {
            Joint::Hinge { from, to, .. } | Joint::Slider { from, to, .. } => (from, to),
        }
    }

    pub fn set_limits(&mut self, start: f64, end: f64) {
        match self {
            Joint::Hinge { from, to, .. } | Joint::Slider { from, to, .. } => {
                *from = start;
                *to = end;
            }
        }
    }

    /// `value` kept within the limits.
    pub fn clamp(&self, value: f64) -> f64 {
        let (a, b) = self.limits();
        value.clamp(a.min(b), a.max(b))
    }

    pub fn unit(&self) -> &'static str {
        match self {
            Joint::Hinge { .. } => "°",
            Joint::Slider { .. } => "mm",
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let finite = |v: &[f64]| v.iter().all(|x| x.is_finite());
        let (direction, numbers) = match self {
            Joint::Hinge {
                pivot,
                axis,
                from,
                to,
            } => (*axis, [&pivot[..], &[*from, *to]].concat()),
            Joint::Slider {
                direction,
                from,
                to,
            } => (*direction, vec![*from, *to]),
        };
        if !finite(&numbers) || !finite(&direction) {
            return Err("The joint has a number that isn't finite".into());
        }
        if DVec3::from_array(direction).length() < 1e-9 {
            return Err("The joint needs a direction".into());
        }
        let (a, b) = self.limits();
        if (a - b).abs() < 1e-9 {
            return Err("The two limits are the same, so nothing moves".into());
        }
        Ok(())
    }

    /// Where the part is at `value` (degrees or mm).
    pub fn pose(&self, value: f64) -> Pose {
        match *self {
            Joint::Hinge { pivot, axis, .. } => {
                let axis = DVec3::from_array(axis).normalize_or_zero();
                let rotation = DMat3::from_axis_angle(axis, value.to_radians());
                let pivot = DVec3::from_array(pivot);
                Pose {
                    rotation,
                    shift: pivot - rotation * pivot,
                }
            }
            Joint::Slider { direction, .. } => Pose {
                rotation: DMat3::IDENTITY,
                shift: DVec3::from_array(direction).normalize_or_zero() * value,
            },
        }
    }
}

/// The part at one joint value.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub value: f64,
    /// Tightest gap to the other parts (0 when touching or colliding).
    pub clearance: Option<Clearance>,
    pub colliding: bool,
}

/// The first value where the moving part cuts into another, found to within a
/// millionth of the range.
#[derive(Clone, Debug, PartialEq)]
pub struct FirstCollision {
    pub value: f64,
    pub collisions: Vec<Collision>,
}

/// A part moved from one limit to the other.
#[derive(Clone, Debug, PartialEq)]
pub struct Sweep {
    /// Evenly spaced along the motion, up to and including the first collision.
    pub samples: Vec<Sample>,
    /// The tightest clearance before any collision, and the value it occurs at.
    pub tightest: Option<(f64, Clearance)>,
    pub first_collision: Option<FirstCollision>,
}

/// Move part `id` (its mesh as modelled) through `joint` against `others`, in
/// `steps` even steps. Sampling stops at the first collision: in the real part
/// the motion would stop there too.
pub fn sweep(id: BodyId, mesh: &Mesh, joint: &Joint, others: &[Part], steps: usize) -> Sweep {
    let (start, end) = joint.limits();
    let steps = steps.max(1);
    let at = |value: f64| {
        let part = Part::posed(id, mesh, &joint.pose(value));
        check_against(&part, others)
    };
    let mut samples = Vec::new();
    let mut first_collision = None;
    for k in 0..=steps {
        let value = start + (end - start) * k as f64 / steps as f64;
        let report = at(value);
        let colliding = !report.collisions.is_empty();
        samples.push(Sample {
            value,
            clearance: report.clearance,
            colliding,
        });
        if colliding {
            // Narrow down between the last free sample and this one.
            let (mut free, mut hit, mut hits) = (
                samples.len().checked_sub(2).map(|i| samples[i].value),
                value,
                report.collisions,
            );
            if let Some(mut lo) = free.take() {
                for _ in 0..20 {
                    let middle = 0.5 * (lo + hit);
                    let report = at(middle);
                    if report.collisions.is_empty() {
                        lo = middle;
                    } else {
                        hit = middle;
                        hits = report.collisions;
                    }
                }
            }
            first_collision = Some(FirstCollision {
                value: hit,
                collisions: hits,
            });
            break;
        }
    }
    let tightest = samples
        .iter()
        .filter(|s| !s.colliding)
        .filter_map(|s| s.clearance.map(|c| (s.value, c)))
        .min_by(|a, b| a.1.mm.total_cmp(&b.1.mm));
    Sweep {
        samples,
        tightest,
        first_collision,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{block_part, body_id};
    use cad_model::{Body, BoxKernel, Tessellator};

    #[test]
    fn hinge_and_slider_poses() {
        let hinge = Joint::Hinge {
            pivot: [0., 10., 5.],
            axis: [-1., 0., 0.],
            from: 0.,
            to: 90.,
        };
        // A point 10 mm in front of the hinge lifts straight up at 90°.
        let p = hinge.pose(90.).apply(DVec3::new(3., 0., 5.));
        assert!(p.distance(DVec3::new(3., 10., 15.)) < 1e-9, "{p}");
        let slider = Joint::Slider {
            direction: [0., 2., 0.],
            from: 0.,
            to: 8.,
        };
        assert!(
            slider
                .pose(8.)
                .apply(DVec3::ZERO)
                .distance(DVec3::new(0., 8., 0.))
                < 1e-12
        );
        assert_eq!(slider.clamp(12.), 8.);
        // Placement rows match the rotation.
        let m = hinge.pose(30.).placement();
        let q = DVec3::new(1., 2., 3.);
        let by_rows = DVec3::new(
            m[0] * q.x + m[1] * q.y + m[2] * q.z + m[9],
            m[3] * q.x + m[4] * q.y + m[5] * q.z + m[10],
            m[6] * q.x + m[7] * q.y + m[8] * q.z + m[11],
        );
        assert!(by_rows.distance(hinge.pose(30.).apply(q)) < 1e-12);
    }

    #[test]
    fn a_slider_stops_at_the_first_collision() {
        // A 2 mm block sliding +X towards a wall 10 mm away.
        let wall = block_part(1, [12., -5., -5.], [2., 12., 12.]);
        let mesh = BoxKernel.tessellate(&Body::new([0.; 3], [2.; 3]).unwrap());
        let slider = Joint::Slider {
            direction: [1., 0., 0.],
            from: 0.,
            to: 20.,
        };
        let result = sweep(body_id(0), &mesh, &slider, &[wall], 40);
        let first = result.first_collision.unwrap();
        // It touches at 10 mm and cuts in just after.
        assert!((first.value - 10.).abs() < 1e-3, "{}", first.value);
        assert_eq!(first.collisions[0].parts, [body_id(0), body_id(1)]);
        let (value, tightest) = result.tightest.unwrap();
        assert!(tightest.mm <= 0.5 + 1e-9 && value <= 10.);
        assert!(result.samples.last().unwrap().colliding);
    }
}
