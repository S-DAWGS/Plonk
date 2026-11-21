//! Shared acceptance checks. Backends supply observations from the returned solid.
use std::panic::{catch_unwind, AssertUnwindSafe};

pub const EXPECTED: f64 = 1600.0 - 32.0 * std::f64::consts::PI;
#[derive(Clone, Copy, Debug)]
pub struct Fixture {
    pub name: &'static str,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub length: f64,
}
pub const CENTER: Fixture = Fixture {
    name: "center",
    x: 10.,
    y: 5.,
    z: -1.,
    length: 10.,
};
pub const OFFSET: Fixture = Fixture {
    name: "offset",
    x: 6.,
    y: 4.,
    ..CENTER
};
pub const COPLANAR: Fixture = Fixture {
    name: "coplanar",
    z: 0.,
    length: 8.,
    ..CENTER
};
pub const TANGENT: Fixture = Fixture {
    name: "tangent",
    x: 2.,
    ..CENTER
};

#[derive(Debug, Default, PartialEq)]
pub struct Observation {
    pub valid: bool,
    pub faces: usize,
    pub planes: usize,
    pub cylinders: usize,
    pub samples: usize,
    pub max_radius_error: f64,
    pub raw_edges: usize,
    pub lines: usize,
    pub circles: usize,
    pub other_edges: usize,
    pub volume: f64,
    pub coarse_volume: Option<f64>,
    pub closed_mesh: bool,
}
impl Observation {
    fn faces_ok(&self) -> bool {
        self.valid
            && (self.faces, self.planes, self.cylinders, self.samples) == (7, 6, 1, 81)
            && self.max_radius_error <= 1e-7
    }
    fn edges_ok(&self) -> bool {
        (self.lines, self.circles, self.other_edges) == (12, 2, 0)
    }
    fn volume_ok(&self) -> bool {
        let error = (self.volume - EXPECTED).abs();
        match self.coarse_volume {
            None => error <= 1e-6,
            Some(coarse) => {
                let coarse_error = (coarse - EXPECTED).abs();
                coarse_error <= 0.1 && 5. * error <= coarse_error
            }
        }
    }
}
pub trait Kernel {
    type Solid;
    fn stock() -> Result<Self::Solid, String>;
    /// None is an explicit Boolean rejection. Adapter errors propagate separately.
    fn cut(stock: &Self::Solid, f: Fixture) -> Result<Option<Self::Solid>, String>;
    fn observe(solid: &Self::Solid, f: Fixture) -> Result<Observation, String>;
    fn stock_volume(stock: &Self::Solid) -> Result<f64, String>;
}
fn stage(name: &str, pass: bool, detail: impl std::fmt::Display) -> bool {
    println!(
        "stage={name} status={} class=KERNEL detail={detail}",
        if pass { "pass" } else { "fail" }
    );
    pass
}
fn guarded<T>(name: &str, f: impl FnOnce() -> Result<T, String>) -> Result<T, ()> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => {
            stage(name, false, e);
            Err(())
        }
        Err(_) => {
            stage(name, false, "panic");
            Err(())
        }
    }
}
pub fn run<K: Kernel>() -> std::process::ExitCode {
    let mut ok = true;
    let result = (|| {
        stage("init", true, "runtime entered");
        let stock = guarded("make", K::stock)?;
        stage("make", true, "stock constructed");
        let mut baseline = None;
        for f in [CENTER, OFFSET, COPLANAR, CENTER, TANGENT, CENTER] {
            let repeat = f.name == "center" && baseline.is_some();
            let stress = matches!(f.name, "coplanar" | "tangent");
            let op = if repeat {
                "repeat"
            } else if stress {
                "failure"
            } else {
                "boolean"
            };
            let result = guarded(op, || K::cut(&stock, f))?;
            match result {
                None => {
                    ok &= stage(op, stress, format!("{} rejected", f.name));
                }
                Some(solid) => {
                    let obs = guarded("faces", || K::observe(&solid, f))?;
                    ok &= stage(op, obs.valid, format!("{} valid={}", f.name, obs.valid));
                    // Tangency can split outer faces or edges; evaluate validity, volume and mesh there.
                    if f.name != "tangent" {
                        ok &= stage("faces", obs.faces_ok(), format!("{} {obs:?}", f.name));
                        ok &= stage(
                            "edges",
                            obs.edges_ok(),
                            format!(
                                "raw={} lines={} circles={} other={}",
                                obs.raw_edges, obs.lines, obs.circles, obs.other_edges
                            ),
                        );
                    }
                    ok &= stage(
                        "volume",
                        obs.volume_ok(),
                        format!(
                            "{} fine={} coarse={:?} error={}",
                            f.name,
                            obs.volume,
                            obs.coarse_volume,
                            (obs.volume - EXPECTED).abs()
                        ),
                    );
                    ok &= stage("tessellate", obs.closed_mesh, f.name);
                    if repeat {
                        ok &= stage(
                            "repeat",
                            baseline.as_ref() == Some(&obs),
                            "compared topology and measurements",
                        );
                    } else if f.name == "center" {
                        baseline = Some(obs);
                    }
                }
            }
            if stress {
                let v = guarded("failure", || K::stock_volume(&stock))?;
                ok &= stage(
                    "failure",
                    (v - 1600.).abs() <= 1e-6,
                    format!("{} stock_volume={v}", f.name),
                );
            }
        }
        Ok::<(), ()>(())
    })();
    if ok && result.is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn convergence_requires_two_finite_measurements() {
        let mut o = Observation {
            volume: EXPECTED + 0.005,
            coarse_volume: Some(EXPECTED + 0.05),
            ..Default::default()
        };
        assert!(o.volume_ok());
        o.volume = EXPECTED + 0.03;
        assert!(!o.volume_ok());
        o.volume = f64::NAN;
        assert!(!o.volume_ok());
    }
    #[test]
    fn stage_boundary_catches_a_panic() {
        assert!(guarded::<()>("failure", || panic!("probe test")).is_err());
    }
    #[test]
    fn malformed_edge_report_fails() {
        let mut o = Observation {
            raw_edges: 15,
            lines: 12,
            circles: 2,
            ..Default::default()
        };
        assert!(o.edges_ok());
        o.other_edges = 1;
        assert!(!o.edges_ok());
    }
    #[test]
    fn samples_alone_cannot_prove_type() {
        let mut o = Observation {
            valid: true,
            faces: 7,
            planes: 6,
            samples: 81,
            ..Default::default()
        };
        assert!(!o.faces_ok());
        o.cylinders = 1;
        assert!(o.faces_ok());
        o.max_radius_error = 1.1e-7;
        assert!(!o.faces_ok());
    }
}
