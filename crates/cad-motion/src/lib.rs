//! "Release on wheels": how far a body rolls when recorded forces push it.
//!
//! # Units and axes (the contract with the force recorder)
//!
//! * World axes are CasCADe's: right-handed, **Z up**. The ground (the track) is the
//!   XY plane, so a rolling direction is horizontal: a direction in XY.
//! * Time is in **seconds** of simulation time.
//! * Force is a world-space vector `[Fx, Fy, Fz]` in **newtons**.
//! * Mass is entered in **grams** (as the user types it).
//! * Speed is reported in **metres per second**; travel and the viewport offset in
//!   **millimetres**, because CasCADe geometry is in millimetres.
//!
//! # Model (first version)
//!
//! An ideal level track: wheel inertia, rolling resistance and friction are taken
//! as negligible, and the body cannot leave the track. Only the part of the force
//! along the rolling direction moves it; vertical and sideways parts are carried
//! by the track. The body starts at rest at the first sample's time.
//!
//! Between samples the force is taken to change linearly, and speed and travel are
//! integrated exactly for that, so a position depends only on the time asked for:
//! scrubbing to the same time always gives the same position. Motion stops at the
//! last sample; after that the body stays where it got to.
mod preview;

pub use preview::{PreviewInput, PreviewOutput, ReleasePreview};

use std::fmt;

/// One recorded force: simulation time in seconds and world force in newtons.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ForceSample {
    pub time_s: f64,
    pub force_n: [f64; 3],
}

/// A horizontal unit direction in the world XY plane, along which the body rolls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RollingDirection([f64; 2]);

impl RollingDirection {
    /// Heading in degrees, measured from +X towards +Y (0° is +X, 90° is +Y).
    pub fn from_degrees(degrees: f64) -> Result<Self, MotionError> {
        if !degrees.is_finite() {
            return Err(MotionError::Direction);
        }
        // Quarter turns are exact, so the axis buttons roll exactly along an axis.
        let quarter = degrees / 90.;
        if (quarter - quarter.round()).abs() < 1e-12 {
            let unit = match (quarter.round() as i64).rem_euclid(4) {
                0 => [1., 0.],
                1 => [0., 1.],
                2 => [-1., 0.],
                _ => [0., -1.],
            };
            return Ok(Self(unit));
        }
        let r = degrees.to_radians();
        Ok(Self([r.cos(), r.sin()]))
    }

    /// Any vector; its vertical part is dropped and the rest scaled to length 1.
    pub fn from_vector(v: [f64; 3]) -> Result<Self, MotionError> {
        let length = v[0].hypot(v[1]);
        if !length.is_finite() || length < 1e-12 {
            return Err(MotionError::Direction);
        }
        Ok(Self([v[0] / length, v[1] / length]))
    }

    /// The direction as a world vector (Z = 0).
    pub fn world(self) -> [f64; 3] {
        [self.0[0], self.0[1], 0.]
    }

    /// The part of `force` along this direction, in newtons.
    pub fn along(self, force: [f64; 3]) -> f64 {
        force[0] * self.0[0] + force[1] * self.0[1]
    }

    /// Heading in degrees from +X towards +Y, in (-180, 180].
    pub fn degrees(self) -> f64 {
        self.0[1].atan2(self.0[0]).to_degrees()
    }
}

/// Why a motion couldn't be worked out, in words the user can act on.
#[derive(Clone, Debug, PartialEq)]
pub enum MotionError {
    /// Mass must be a positive, finite number of grams.
    Mass(f64),
    /// The rolling direction must be horizontal and not zero.
    Direction,
    /// At least two force samples are needed to cover any time.
    TooFewSamples(usize),
    /// A timestamp that isn't a finite number.
    TimeNotNumber { index: usize },
    /// Timestamps must strictly increase.
    TimeNotIncreasing {
        index: usize,
        previous: f64,
        time: f64,
    },
    /// A force component that isn't a finite number.
    ForceNotNumber { index: usize },
}

impl fmt::Display for MotionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mass(m) => write!(
                f,
                "Mass must be a positive number of grams (got {m}). Enter the body's mass, for example 100 g."
            ),
            Self::Direction => write!(
                f,
                "Choose a horizontal rolling direction (along the ground, not straight up or down)."
            ),
            Self::TooFewSamples(n) => write!(
                f,
                "The force recording has {n} sample{}; at least 2 are needed. Run the airflow simulation first.",
                if *n == 1 { "" } else { "s" }
            ),
            Self::TimeNotNumber { index } => {
                write!(f, "Force sample {} has a time that isn't a number.", index + 1)
            }
            Self::TimeNotIncreasing {
                index,
                previous,
                time,
            } => write!(
                f,
                "Force sample {} is at {time} s, which is not after the sample before it ({previous} s). Times must increase.",
                index + 1
            ),
            Self::ForceNotNumber { index } => {
                write!(f, "Force sample {} has a force that isn't a number.", index + 1)
            }
        }
    }
}

impl std::error::Error for MotionError {}

/// Where the body is at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionState {
    /// Seconds since release (the first sample), clamped to the recording.
    pub elapsed_s: f64,
    /// Speed along the rolling direction, m/s; negative when rolling backwards.
    pub speed_m_s: f64,
    /// Distance along the rolling direction from the start, mm; negative behind it.
    pub travel_mm: f64,
    /// Temporary world offset of the body for the viewport, mm (Z is always 0).
    pub offset_mm: [f64; 3],
    /// True once the recording has run out and the body has stopped there.
    pub finished: bool,
}

/// A released body's motion over the recorded interval.
#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseMotion {
    direction: RollingDirection,
    mass_kg: f64,
    /// Sample times relative to the first sample, s.
    times: Vec<f64>,
    /// Acceleration along the direction at each sample, m/s².
    accel: Vec<f64>,
    /// Speed (m/s) and travel (m) at each sample.
    speed: Vec<f64>,
    travel: Vec<f64>,
}

impl ReleaseMotion {
    /// Work out the motion of a body of `mass_g` grams released from rest at the
    /// first sample's time, rolling along `direction`, pushed by `samples`.
    pub fn compute(
        mass_g: f64,
        direction: RollingDirection,
        samples: &[ForceSample],
    ) -> Result<Self, MotionError> {
        if !mass_g.is_finite() || mass_g <= 0. {
            return Err(MotionError::Mass(mass_g));
        }
        if samples.len() < 2 {
            return Err(MotionError::TooFewSamples(samples.len()));
        }
        for (index, sample) in samples.iter().enumerate() {
            if !sample.time_s.is_finite() {
                return Err(MotionError::TimeNotNumber { index });
            }
            if !sample.force_n.iter().all(|v| v.is_finite()) {
                return Err(MotionError::ForceNotNumber { index });
            }
            if index > 0 && sample.time_s <= samples[index - 1].time_s {
                return Err(MotionError::TimeNotIncreasing {
                    index,
                    previous: samples[index - 1].time_s,
                    time: sample.time_s,
                });
            }
        }
        let mass_kg = mass_g / 1000.;
        let start = samples[0].time_s;
        let times: Vec<f64> = samples.iter().map(|s| s.time_s - start).collect();
        let accel: Vec<f64> = samples
            .iter()
            .map(|s| direction.along(s.force_n) / mass_kg)
            .collect();
        let (mut speed, mut travel) = (vec![0.], vec![0.]);
        for i in 0..times.len() - 1 {
            let h = times[i + 1] - times[i];
            let (v, x) = step(speed[i], travel[i], accel[i], accel[i + 1], h, h);
            speed.push(v);
            travel.push(x);
        }
        Ok(Self {
            direction,
            mass_kg,
            times,
            accel,
            speed,
            travel,
        })
    }

    /// Length of the recording, s. Motion stops here.
    pub fn duration_s(&self) -> f64 {
        *self.times.last().unwrap()
    }

    pub fn direction(&self) -> RollingDirection {
        self.direction
    }

    pub fn mass_g(&self) -> f64 {
        self.mass_kg * 1000.
    }

    /// The state `elapsed_s` seconds after release. Times before release give the
    /// start; times after the end give the stopped body at the end. The same time
    /// always gives the same state.
    pub fn at(&self, elapsed_s: f64) -> MotionState {
        let end = self.duration_s();
        let t = if elapsed_s.is_finite() {
            elapsed_s.clamp(0., end)
        } else {
            0.
        };
        // The interval holding t (the last one for t = end).
        let i = match self.times.partition_point(|&s| s <= t) {
            0 => 0,
            n => (n - 1).min(self.times.len() - 2),
        };
        let h = self.times[i + 1] - self.times[i];
        let (v, x) = step(
            self.speed[i],
            self.travel[i],
            self.accel[i],
            self.accel[i + 1],
            h,
            t - self.times[i],
        );
        let travel_mm = x * 1000.;
        let d = self.direction.world();
        MotionState {
            elapsed_s: t,
            speed_m_s: v,
            travel_mm,
            offset_mm: [0. + d[0] * travel_mm, 0. + d[1] * travel_mm, 0.],
            finished: t >= end,
        }
    }
}

/// Speed and travel after `tau` seconds into an interval of length `h` whose
/// acceleration changes linearly from `a0` to `a1`, starting at speed `v` and
/// travel `x`. Exact for the linear force, so constant forces are exact too.
fn step(v: f64, x: f64, a0: f64, a1: f64, h: f64, tau: f64) -> (f64, f64) {
    let slope = (a1 - a0) / h;
    let speed = v + a0 * tau + slope * tau * tau / 2.;
    let travel = x + v * tau + a0 * tau * tau / 2. + slope * tau * tau * tau / 6.;
    (speed, travel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constant(force: [f64; 3], times: &[f64]) -> Vec<ForceSample> {
        times
            .iter()
            .map(|&time_s| ForceSample {
                time_s,
                force_n: force,
            })
            .collect()
    }

    fn even(n: usize, end: f64) -> Vec<f64> {
        (0..=n).map(|k| end * k as f64 / n as f64).collect()
    }

    const X: [f64; 3] = [1., 0., 0.];

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn acceptance_100_g_under_10_mn_reaches_0_1_m_s_and_50_mm_in_1_s() {
        let direction = RollingDirection::from_vector(X).unwrap();
        let motion =
            ReleaseMotion::compute(100., direction, &constant([0.010, 0., 0.], &even(100, 1.)))
                .unwrap();
        let end = motion.at(1.0);
        assert!(close(end.speed_m_s, 0.100), "{end:?}");
        assert!(close(end.travel_mm, 50.0), "{end:?}");
        assert_eq!(end.offset_mm[1], 0.);
        assert!(close(end.offset_mm[0], 50.0));
        assert!(end.finished);
        // Halfway: v = a t = 0.05 m/s, x = a t²/2 = 12.5 mm.
        let half = motion.at(0.5);
        assert!(close(half.speed_m_s, 0.05) && close(half.travel_mm, 12.5));
        // Two samples cover the same interval just as exactly.
        let coarse =
            ReleaseMotion::compute(100., direction, &constant([0.010, 0., 0.], &[0., 1.])).unwrap();
        assert!(close(coarse.at(1.).travel_mm, 50.0));
    }

    #[test]
    fn zero_reversed_and_perpendicular_forces() {
        let along_x = RollingDirection::from_degrees(0.).unwrap();
        let times = even(10, 1.);
        let still = ReleaseMotion::compute(50., along_x, &constant([0.; 3], &times)).unwrap();
        assert_eq!((still.at(1.).speed_m_s, still.at(1.).travel_mm), (0., 0.));
        // Pushed backwards: negative speed and travel, offset towards -X.
        let back =
            ReleaseMotion::compute(100., along_x, &constant([-0.01, 0., 0.], &times)).unwrap();
        let s = back.at(1.);
        assert!(
            close(s.speed_m_s, -0.1) && close(s.travel_mm, -50.) && close(s.offset_mm[0], -50.)
        );
        // Sideways and vertical force is carried by the track.
        let side =
            ReleaseMotion::compute(100., along_x, &constant([0., 0.3, -2.0], &times)).unwrap();
        assert_eq!(side.at(1.).travel_mm, 0.);
        // At 45° only cos 45° of an X force pushes.
        let diagonal = RollingDirection::from_degrees(45.).unwrap();
        let d = ReleaseMotion::compute(100., diagonal, &constant([0.01, 0., 0.], &times)).unwrap();
        let s = d.at(1.);
        assert!(close(s.travel_mm, 50. * 0.5f64.sqrt()));
        assert!(close(s.offset_mm[0], s.offset_mm[1]));
    }

    #[test]
    fn wind_that_reverses_rolls_the_body_back() {
        // +10 mN for 1 s, then -20 mN: it stops at 1.5 s and ends behind the start.
        let samples = [
            ForceSample {
                time_s: 0.,
                force_n: [0.01, 0., 0.],
            },
            ForceSample {
                time_s: 1.,
                force_n: [0.01, 0., 0.],
            },
            ForceSample {
                time_s: 1. + 1e-9,
                force_n: [-0.02, 0., 0.],
            },
            ForceSample {
                time_s: 4.,
                force_n: [-0.02, 0., 0.],
            },
        ];
        let motion =
            ReleaseMotion::compute(100., RollingDirection::from_degrees(0.).unwrap(), &samples)
                .unwrap();
        assert!(motion.at(1.5).speed_m_s.abs() < 1e-6);
        let end = motion.at(4.);
        // x(4) = 50 mm + 0.1·3 m - 0.2·9/2 m = 50 + 300 - 900 mm.
        assert!((end.travel_mm - (-550.)).abs() < 1e-3, "{end:?}");
    }

    #[test]
    fn uneven_sample_intervals_follow_a_ramp_exactly() {
        // Force rising linearly: F = 0.02·t N on 0.2 kg, so a = 0.1·t,
        // v = 0.05 t², x = t³/60 m.
        let times = [0., 0.07, 0.3, 0.31, 0.75, 1.2, 2.0];
        let samples: Vec<ForceSample> = times
            .iter()
            .map(|&t| ForceSample {
                time_s: t,
                force_n: [0., 0.02 * t, 0.],
            })
            .collect();
        let motion =
            ReleaseMotion::compute(200., RollingDirection::from_degrees(90.).unwrap(), &samples)
                .unwrap();
        for t in [0.05, 0.3, 0.9, 1.7, 2.0] {
            let s = motion.at(t);
            assert!(close(s.speed_m_s, 0.05 * t * t), "t {t}: {s:?}");
            assert!(close(s.travel_mm, t * t * t / 60. * 1000.), "t {t}: {s:?}");
            assert!(close(s.offset_mm[1], s.travel_mm) && s.offset_mm[0] == 0.);
        }
    }

    #[test]
    fn recording_that_starts_late_or_stops_early() {
        // Samples from 2 s to 2.5 s: release at 2 s, motion stops after 0.5 s.
        let motion = ReleaseMotion::compute(
            100.,
            RollingDirection::from_degrees(0.).unwrap(),
            &constant([0.01, 0., 0.], &[2.0, 2.25, 2.5]),
        )
        .unwrap();
        assert!(close(motion.duration_s(), 0.5));
        let stopped = motion.at(0.5);
        assert!(stopped.finished && close(stopped.travel_mm, 12.5));
        // Later times hold the stopped body; earlier times give the start.
        assert_eq!(motion.at(10.), stopped);
        assert_eq!(motion.at(-1.).travel_mm, 0.);
        assert_eq!(motion.at(f64::NAN).travel_mm, 0.);
    }

    #[test]
    fn the_same_time_always_gives_the_same_position() {
        let samples: Vec<ForceSample> = even(37, 1.3)
            .into_iter()
            .map(|t| ForceSample {
                time_s: t,
                force_n: [(7. * t).sin() * 0.02, 0.01, 0.],
            })
            .collect();
        let motion =
            ReleaseMotion::compute(80., RollingDirection::from_degrees(30.).unwrap(), &samples)
                .unwrap();
        let first = motion.at(0.777);
        for t in [1.3, 0.1, 0.9, 0.0, 0.777] {
            let _ = motion.at(t);
        }
        assert_eq!(motion.at(0.777), first);
    }

    #[test]
    fn readable_errors_for_bad_mass_times_and_directions() {
        let x = RollingDirection::from_degrees(0.).unwrap();
        let good = constant([0.01, 0., 0.], &[0., 1.]);
        for mass in [0., -5., f64::NAN, f64::INFINITY] {
            let e = ReleaseMotion::compute(mass, x, &good).unwrap_err();
            assert!(matches!(e, MotionError::Mass(_)));
            assert!(e.to_string().contains("grams"), "{e}");
        }
        let e = ReleaseMotion::compute(100., x, &constant([0.01, 0., 0.], &[0., 0.5, 0.5]))
            .unwrap_err();
        assert_eq!(
            e,
            MotionError::TimeNotIncreasing {
                index: 2,
                previous: 0.5,
                time: 0.5
            }
        );
        assert!(e.to_string().contains("Force sample 3"), "{e}");
        let e =
            ReleaseMotion::compute(100., x, &constant([0.01, 0., 0.], &[0., 1., 0.4])).unwrap_err();
        assert!(e.to_string().contains("must increase"), "{e}");
        let e = ReleaseMotion::compute(100., x, &constant([0.01, 0., 0.], &[0., f64::NAN]))
            .unwrap_err();
        assert_eq!(e, MotionError::TimeNotNumber { index: 1 });
        let e =
            ReleaseMotion::compute(100., x, &constant([f64::NAN, 0., 0.], &[0., 1.])).unwrap_err();
        assert_eq!(e, MotionError::ForceNotNumber { index: 0 });
        let e = ReleaseMotion::compute(100., x, &constant([0.01, 0., 0.], &[0.])).unwrap_err();
        assert!(e.to_string().contains("at least 2"), "{e}");
        assert_eq!(
            RollingDirection::from_vector([0., 0., 1.]),
            Err(MotionError::Direction)
        );
        assert_eq!(
            RollingDirection::from_degrees(f64::NAN),
            Err(MotionError::Direction)
        );
        // A sloping vector rolls along its horizontal part.
        let d = RollingDirection::from_vector([3., 4., 9.]).unwrap();
        assert!(close(d.world()[0], 0.6) && close(d.world()[1], 0.8));
    }
}
