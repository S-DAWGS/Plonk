//! Axisymmetric finite-volume solution of steady, fully developed, incompressible
//! laminar flow of a Newtonian fluid in a straight circular pipe. All inputs are SI.

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fluid {
    pub density_kg_m3: f64,
    pub viscosity_pa_s: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drive {
    FlowRate(f64),     // m³/s
    PressureDrop(f64), // Pa
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pipe {
    pub diameter_m: f64,
    pub length_m: f64,
    pub fluid: Fluid,
    pub drive: Drive,
    pub rings: usize,
    /// Number of 90-degree bends, estimated with a fixed loss coefficient of 0.9 each.
    pub bends_90: usize,
}

#[derive(Clone, Debug)]
pub struct PipeResult {
    pub flow_m3_s: f64,
    pub pressure_drop_pa: f64,
    pub reynolds: f64,
    pub mean_velocity_m_s: f64,
    pub analytical_relative_error: f64,
    pub radial_velocity_m_s: Vec<f64>,
}

impl Pipe {
    pub fn run(self) -> Result<PipeResult, &'static str> {
        let supplied = match self.drive {
            Drive::FlowRate(value) | Drive::PressureDrop(value) => value,
        };
        if ![
            self.diameter_m,
            self.length_m,
            self.fluid.density_kg_m3,
            self.fluid.viscosity_pa_s,
            supplied,
        ]
        .into_iter()
        .all(|x| x.is_finite() && x > 0.)
            || !(4..=256).contains(&self.rings)
        {
            return Err("Use positive pipe dimensions, fluid properties and driving input, and 4–256 radial rings.");
        }
        let radius = self.diameter_m / 2.;
        let area = PI * radius * radius;
        let mu = self.fluid.viscosity_pa_s;
        let dr = radius / self.rings as f64;
        // Under a unit pressure gradient the outward shear flux at each ring face
        // balances the integrated forcing inside it. Accumulate velocities inward
        // from the no-slip wall, using a one-sided half-cell for the first interval.
        let mut unit_velocity = vec![0.; self.rings];
        let mut outer_velocity = 0.;
        let mut unit_flow = 0.;
        for i in (0..self.rings).rev() {
            let outer_radius = (i + 1) as f64 * dr;
            let inner_radius = i as f64 * dr;
            let interval = if i + 1 == self.rings { 0.5 * dr } else { dr };
            outer_velocity += interval * outer_radius / (2. * mu);
            unit_velocity[i] = outer_velocity;
            unit_flow += PI * (outer_radius.powi(2) - inner_radius.powi(2)) * outer_velocity;
        }
        let analytic_conductance = PI * radius.powi(4) / (8. * mu);
        let gradient = match self.drive {
            Drive::FlowRate(rate) => rate / unit_flow,
            Drive::PressureDrop(pressure) => pressure / self.length_m,
        };
        let flow = unit_flow * gradient;
        let mean = flow / area;
        let reynolds = self.fluid.density_kg_m3 * mean * self.diameter_m / mu;
        if ![
            unit_flow,
            analytic_conductance,
            gradient,
            flow,
            mean,
            reynolds,
            gradient * self.length_m,
        ]
        .into_iter()
        .all(|x| x.is_finite() && x > 0.)
        {
            return Err("The pipe result is outside the numerical range. Check the input units.");
        }
        if reynolds >= 2300. {
            return Err("The Reynolds number is at least 2300. This laminar preview cannot model that flow.");
        }
        let analytical_relative_error = match self.drive {
            Drive::FlowRate(_) => (analytic_conductance / unit_flow - 1.).abs(),
            Drive::PressureDrop(_) => (unit_flow / analytic_conductance - 1.).abs(),
        };
        Ok(PipeResult {
            flow_m3_s: flow,
            pressure_drop_pa: gradient * self.length_m
                + self.bends_90 as f64 * 0.9 * self.fluid.density_kg_m3 * mean.powi(2) / 2.,
            reynolds,
            mean_velocity_m_s: mean,
            analytical_relative_error,
            radial_velocity_m_s: unit_velocity.into_iter().map(|x| x * gradient).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn water() -> Pipe {
        Pipe {
            diameter_m: 0.01,
            length_m: 1.,
            fluid: Fluid {
                density_kg_m3: 1000.,
                viscosity_pa_s: 0.001,
            },
            drive: Drive::FlowRate(0.25 / 60_000.),
            rings: 32,
            bends_90: 0,
        }
    }

    #[test]
    fn pipe_converges_to_poiseuille_in_both_drive_modes() {
        let pipe = water();
        let expected_pa = 128. * 0.001 * (0.25 / 60_000.) / (PI * 0.01f64.powi(4));
        let selected = pipe.run().unwrap();
        assert!((selected.pressure_drop_pa - expected_pa).abs() < 0.02);
        assert!((selected.reynolds - 530.516476973).abs() < 1e-8);
        assert!((selected.radial_velocity_m_s[0] / selected.mean_velocity_m_s - 2.).abs() < 0.003);
        for drive in [pipe.drive, Drive::PressureDrop(expected_pa)] {
            let coarse = Pipe {
                drive,
                rings: 16,
                ..pipe
            }
            .run()
            .unwrap();
            let fine = Pipe {
                drive,
                rings: 64,
                ..pipe
            }
            .run()
            .unwrap();
            assert!(fine.analytical_relative_error < 0.0003);
            assert!(fine.analytical_relative_error * 14. < coarse.analytical_relative_error);
        }
    }

    #[test]
    fn fluid_properties_and_regime_are_checked() {
        let pipe = water();
        let base = pipe.run().unwrap();
        let thicker = Pipe {
            fluid: Fluid {
                viscosity_pa_s: 0.01,
                ..pipe.fluid
            },
            ..pipe
        }
        .run()
        .unwrap();
        assert!((thicker.pressure_drop_pa / base.pressure_drop_pa - 10.).abs() < 1e-12);
        assert!((thicker.reynolds / base.reynolds - 0.1).abs() < 1e-12);
        assert!(Pipe {
            drive: Drive::FlowRate(0.01),
            ..pipe
        }
        .run()
        .is_err());
        assert!(Pipe {
            diameter_m: f64::NAN,
            ..pipe
        }
        .run()
        .is_err());
    }

    #[test]
    fn bends_add_minor_loss_and_zero_preserves_straight_pipe_result() {
        let pipe = water();
        let straight = pipe.run().unwrap();
        let zero = Pipe { bends_90: 0, ..pipe }.run().unwrap();
        assert_eq!(zero.pressure_drop_pa, straight.pressure_drop_pa);

        let with_bends = Pipe { bends_90: 3, ..pipe }.run().unwrap();
        assert!(with_bends.pressure_drop_pa > straight.pressure_drop_pa);
        let expected_minor_loss = 3. * 0.9 * pipe.fluid.density_kg_m3
            * straight.mean_velocity_m_s.powi(2) / 2.;
        assert!((with_bends.pressure_drop_pa - straight.pressure_drop_pa - expected_minor_loss).abs() < 1e-12);
    }

    #[test]
    fn bend_count_handles_large_counts_without_wrapping() {
        let pipe = water();
        let many = Pipe { bends_90: usize::MAX, ..pipe }.run().unwrap();
        assert!(many.pressure_drop_pa.is_finite());
        assert!(many.pressure_drop_pa > pipe.run().unwrap().pressure_drop_pa);
    }
}
