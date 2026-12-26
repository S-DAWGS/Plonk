//! Quick heat estimate for a closed or vented enclosure.
//!
//! Heat flows like current in a circuit, so the box becomes a small network:
//!
//! | Circuit         | Heat                                   |
//! |-----------------|----------------------------------------|
//! | voltage         | temperature                            |
//! | current         | heat flow (W)                          |
//! | resistor        | wall, air film, vent (K/W)             |
//! | capacitor       | how much heat a part soaks up (J/K)    |
//! | current source  | a part giving off heat                 |
//!
//! [`Network`] solves any such network, at rest ([`Network::steady`]) or step
//! by step over time ([`Network::step`]). [`Enclosure`] builds the network for a
//! printed box from textbook heat-transfer formulas, which depend on the
//! temperatures themselves (hot air rises faster), so it re-solves until they
//! settle.
//!
//! Accuracy: the formulas are for simple shapes in still air. Expect the
//! temperature *rise* within about ±30%: good for "safe or not", not for the
//! last degree.

/// Stefan–Boltzmann constant (W/m²·K⁴).
const SIGMA: f64 = 5.670_374e-8;
const GRAVITY: f64 = 9.81;
/// Air near 30 °C.
const AIR_DENSITY: f64 = 1.16;
const AIR_HEAT_CAPACITY: f64 = 1007.;
/// Discharge coefficient of a sharp-edged vent opening.
const VENT_DISCHARGE: f64 = 0.6;
const KELVIN: f64 = 273.15;

/// A heat network. Nodes are numbered in the order they are added.
#[derive(Clone, Debug, Default)]
pub struct Network {
    /// Heat each node soaks up per kelvin (J/K).
    capacity: Vec<f64>,
    /// Heat each node gives off (W).
    power: Vec<f64>,
    /// Conductances (W/K) between two nodes, or to the surroundings (`None`).
    links: Vec<(usize, Option<usize>, f64)>,
    /// Temperature of the surroundings (°C).
    pub ambient_c: f64,
}

impl Network {
    pub fn new(ambient_c: f64) -> Self {
        Self {
            ambient_c,
            ..Self::default()
        }
    }

    /// Add a node and return its number.
    pub fn node(&mut self, capacity_j_k: f64, power_w: f64) -> usize {
        self.capacity.push(capacity_j_k);
        self.power.push(power_w);
        self.capacity.len() - 1
    }

    /// Connect two nodes, or a node to the surroundings with `b = None`.
    pub fn link(&mut self, a: usize, b: Option<usize>, conductance_w_k: f64) {
        if conductance_w_k > 0. {
            self.links.push((a, b, conductance_w_k));
        }
    }

    pub fn len(&self) -> usize {
        self.capacity.len()
    }

    pub fn is_empty(&self) -> bool {
        self.capacity.is_empty()
    }

    /// The matrix and right-hand side of `G·T = P + G_ambient·T_ambient`, plus
    /// `extra` on the diagonal and `extra·previous` on the right (time steps).
    fn system(&self, extra: &[f64], previous: &[f64]) -> (Vec<Vec<f64>>, Vec<f64>) {
        let n = self.len();
        let mut g = vec![vec![0.; n]; n];
        let mut rhs = self.power.clone();
        for &(a, b, c) in &self.links {
            g[a][a] += c;
            match b {
                Some(b) => {
                    g[b][b] += c;
                    g[a][b] -= c;
                    g[b][a] -= c;
                }
                None => rhs[a] += c * self.ambient_c,
            }
        }
        for i in 0..n {
            g[i][i] += extra[i];
            rhs[i] += extra[i] * previous[i];
        }
        (g, rhs)
    }

    /// Temperatures once everything has settled (°C).
    pub fn steady(&self) -> Result<Vec<f64>, String> {
        let zeros = vec![0.; self.len()];
        let (g, rhs) = self.system(&zeros, &zeros);
        solve(g, rhs).ok_or_else(|| "Some part has no path for its heat to leave.".into())
    }

    /// Temperatures `dt` seconds after `now` (implicit Euler: stable for any step).
    pub fn step(&self, now: &[f64], dt: f64) -> Result<Vec<f64>, String> {
        let extra: Vec<f64> = self.capacity.iter().map(|c| c / dt).collect();
        let (g, rhs) = self.system(&extra, now);
        solve(g, rhs).ok_or_else(|| "Some part has no path for its heat to leave.".into())
    }

    /// Heat flowing out to the surroundings through each link (W).
    fn to_surroundings<'a>(&'a self, t: &'a [f64]) -> impl Iterator<Item = (usize, f64)> + 'a {
        self.links
            .iter()
            .enumerate()
            .filter(|(_, (_, b, _))| b.is_none())
            .map(move |(i, &(a, _, c))| (i, c * (t[a] - self.ambient_c)))
    }
}

/// Gaussian elimination with partial pivoting. `None` when singular.
fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for col in 0..n {
        let pivot = (col..n).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        if a[pivot][col].abs() < 1e-15 {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        for row in col + 1..n {
            let factor = a[row][col] / a[col][col];
            if factor != 0. {
                let (above, below) = a.split_at_mut(row);
                for (x, p) in below[0][col..].iter_mut().zip(&above[col][col..]) {
                    *x -= factor * p;
                }
                b[row] -= factor * b[col];
            }
        }
    }
    let mut x = vec![0.; n];
    for row in (0..n).rev() {
        let sum: f64 = (row + 1..n).map(|k| a[row][k] * x[k]).sum();
        x[row] = (b[row] - sum) / a[row][row];
    }
    Some(x)
}

/// The enclosure's printed walls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wall {
    /// Outside surface area (m²).
    pub area_m2: f64,
    pub thickness_m: f64,
    pub conductivity_w_mk: f64,
    pub density_kg_m3: f64,
    pub heat_capacity_j_kgk: f64,
    /// How well the surface radiates: about 0.9 for matte plastic.
    pub emissivity: f64,
}

/// A part giving off heat inside the box.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub name: String,
    pub power_w: f64,
    /// Surface area in contact with the air (m²).
    pub area_m2: f64,
    /// Height, for how air rises along its sides (m).
    pub height_m: f64,
    /// Heat it soaks up per kelvin (J/K).
    pub capacity_j_k: f64,
}

/// Vent openings. Warm air leaves through the high ones and cool air comes in
/// low (the chimney effect); it only works with both, one above the other.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vents {
    pub low_m2: f64,
    pub high_m2: f64,
    /// Height between the low and high vents (m).
    pub rise_m: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Enclosure {
    pub ambient_c: f64,
    /// Outside height of the box (m).
    pub height_m: f64,
    /// Air inside the box (m³).
    pub air_m3: f64,
    pub wall: Wall,
    pub sources: Vec<Source>,
    pub vents: Vents,
    /// Fan airflow through the box (m³/s); 0 for none.
    pub fan_m3_s: f64,
    /// Wind past the outside (m/s); 0 for still air.
    pub wind_m_s: f64,
}

/// Node numbers in an enclosure network: the sources, then these.
#[derive(Clone, Copy, Debug)]
struct Nodes {
    air: usize,
    wall_in: usize,
    wall_out: usize,
}

/// Where the heat leaves the box, in watts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HeatPaths {
    /// Off the outside walls by air movement.
    pub convection_w: f64,
    /// Off the outside walls as infrared.
    pub radiation_w: f64,
    /// Carried out by air through vents or a fan.
    pub airflow_w: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Estimate {
    /// One per source, in order (°C).
    pub sources_c: Vec<f64>,
    pub air_c: f64,
    pub wall_inside_c: f64,
    pub wall_outside_c: f64,
    /// Air moving through the box (m³/s).
    pub airflow_m3_s: f64,
    pub paths: HeatPaths,
}

impl Estimate {
    pub fn hottest_c(&self) -> f64 {
        self.sources_c
            .iter()
            .copied()
            .fold(self.air_c.max(self.wall_inside_c), f64::max)
    }
}

/// Temperatures over time, sampled evenly.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    pub times_s: Vec<f64>,
    /// The hottest source, then the inside air, at each sample (°C).
    pub hottest_c: Vec<f64>,
    pub air_c: Vec<f64>,
}

impl Curve {
    /// When the hottest part first gets `fraction` of the way from its start
    /// to its end temperature.
    pub fn time_to(&self, fraction: f64) -> Option<f64> {
        self.time_for(&self.hottest_c, fraction)
    }

    /// The same for the air inside: how long the box as a whole takes.
    pub fn air_time_to(&self, fraction: f64) -> Option<f64> {
        self.time_for(&self.air_c, fraction)
    }

    fn time_for(&self, series: &[f64], fraction: f64) -> Option<f64> {
        let (first, last) = (*series.first()?, *series.last()?);
        let target = first + fraction * (last - first);
        let rising = last >= first;
        series
            .iter()
            .zip(&self.times_s)
            .find(|(&t, _)| if rising { t >= target } else { t <= target })
            .map(|(_, &time)| time)
    }
}

/// Air rising along a surface, still air, laminar (W/m²·K). A hair of
/// temperature difference is assumed even when there is none, so a film never
/// drops out of the network and leaves a part with no way out.
fn natural(delta_k: f64, length_m: f64) -> f64 {
    1.42 * (delta_k.abs().max(0.01) / length_m.max(0.005)).powf(0.25)
}

/// Wind along a flat surface, laminar (W/m²·K).
fn forced(speed_m_s: f64, length_m: f64) -> f64 {
    3.85 * (speed_m_s.max(0.) / length_m.max(0.005)).sqrt()
}

/// Radiation between two surfaces, as a conductance per area (W/m²·K).
fn radiation(emissivity: f64, a_c: f64, b_c: f64) -> f64 {
    let (a, b) = (a_c + KELVIN, b_c + KELVIN);
    emissivity * SIGMA * (a * a + b * b) * (a + b)
}

impl Enclosure {
    fn wall_capacity(&self) -> f64 {
        let w = self.wall;
        w.area_m2 * w.thickness_m * w.density_kg_m3 * w.heat_capacity_j_kgk
    }

    /// Air pushed through the vents by the chimney effect, plus any fan (m³/s).
    fn airflow(&self, air_c: f64) -> f64 {
        let v = self.vents;
        let chimney = if v.low_m2 > 0. && v.high_m2 > 0. && v.rise_m > 0. && air_c > self.ambient_c
        {
            // Two openings in a row behave like one smaller one.
            let area = 1. / (1. / (v.low_m2 * v.low_m2) + 1. / (v.high_m2 * v.high_m2)).sqrt();
            let lift =
                2. * GRAVITY * v.rise_m * (air_c - self.ambient_c) / (self.ambient_c + KELVIN);
            VENT_DISCHARGE * area * lift.sqrt()
        } else {
            0.
        };
        chimney + self.fan_m3_s.max(0.)
    }

    /// The network for these temperatures (sources, then air, wall in, wall out).
    fn network(&self, t: &[f64]) -> (Network, Nodes, [usize; 3]) {
        let mut net = Network::new(self.ambient_c);
        for s in &self.sources {
            net.node(s.capacity_j_k, s.power_w);
        }
        let air = net.node(AIR_DENSITY * self.air_m3 * AIR_HEAT_CAPACITY, 0.);
        let wall_in = net.node(0.5 * self.wall_capacity(), 0.);
        let wall_out = net.node(0.5 * self.wall_capacity(), 0.);
        let nodes = Nodes {
            air,
            wall_in,
            wall_out,
        };
        let (w, a) = (self.wall, self.wall.area_m2);
        for (i, s) in self.sources.iter().enumerate() {
            net.link(i, Some(air), natural(t[i] - t[air], s.height_m) * s.area_m2);
            // A small part sees mostly the walls around it.
            net.link(
                i,
                Some(wall_in),
                radiation(0.9, t[i], t[wall_in]) * s.area_m2,
            );
        }
        net.link(
            air,
            Some(wall_in),
            natural(t[air] - t[wall_in], self.height_m) * a,
        );
        net.link(
            wall_in,
            Some(wall_out),
            w.conductivity_w_mk * a / w.thickness_m,
        );
        // Outside: still-air and wind cooling combine; then radiation.
        let still = natural(t[wall_out] - self.ambient_c, self.height_m);
        let wind = forced(self.wind_m_s, self.height_m);
        let outside = (still.powi(3) + wind.powi(3)).cbrt();
        let convection = net.links.len();
        net.link(wall_out, None, outside * a);
        let radiating = net.links.len();
        net.link(
            wall_out,
            None,
            radiation(w.emissivity, t[wall_out], self.ambient_c) * a,
        );
        let venting = net.links.len();
        net.link(
            air,
            None,
            AIR_DENSITY * AIR_HEAT_CAPACITY * self.airflow(t[air]),
        );
        (net, nodes, [convection, radiating, venting])
    }

    fn start(&self) -> Vec<f64> {
        vec![self.ambient_c; self.sources.len() + 3]
    }

    /// Temperatures once the box has settled, after hours of running.
    pub fn steady(&self) -> Result<Estimate, String> {
        if self.sources.iter().any(|s| s.area_m2 <= 0.) || self.wall.area_m2 <= 0. {
            return Err("Every part and the box need some surface area.".into());
        }
        if self.wall.thickness_m <= 0. || self.wall.conductivity_w_mk <= 0. {
            return Err("The wall needs a positive thickness and conductivity.".into());
        }
        // The film coefficients depend on the temperatures: start a little warm
        // and re-solve, half a step at a time, until nothing moves.
        let n = self.sources.len();
        // Parts warmest, then the air, then the wall from inside out.
        let mut t = vec![self.ambient_c + 20.; n];
        t.extend([10., 6., 5.].map(|rise| self.ambient_c + rise));
        for _ in 0..500 {
            let (net, ..) = self.network(&t);
            let next = net.steady()?;
            let change = next
                .iter()
                .zip(&t)
                .map(|(a, b)| (a - b).abs())
                .fold(0., f64::max);
            for (old, new) in t.iter_mut().zip(next) {
                *old = 0.5 * (*old + new);
            }
            if change < 1e-7 {
                return Ok(self.report(&t));
            }
        }
        Err("The estimate did not settle. Check the inputs.".into())
    }

    fn report(&self, t: &[f64]) -> Estimate {
        let (net, nodes, [convection, radiating, venting]) = self.network(t);
        let mut paths = HeatPaths::default();
        for (link, watts) in net.to_surroundings(t) {
            match link {
                l if l == convection => paths.convection_w += watts,
                l if l == radiating => paths.radiation_w += watts,
                l if l == venting => paths.airflow_w += watts,
                _ => {}
            }
        }
        Estimate {
            sources_c: t[..self.sources.len()].to_vec(),
            air_c: t[nodes.air],
            wall_inside_c: t[nodes.wall_in],
            wall_outside_c: t[nodes.wall_out],
            airflow_m3_s: self.airflow(t[nodes.air]),
            paths,
        }
    }

    /// Switching on at room temperature: `samples` points over `duration_s`.
    pub fn warm_up(&self, duration_s: f64, samples: usize) -> Result<Curve, String> {
        self.run(self.start(), duration_s, samples, true)
    }

    /// Switching off once settled: how long the box holds its heat.
    pub fn cool_down(&self, duration_s: f64, samples: usize) -> Result<Curve, String> {
        let settled = self.steady()?;
        let mut t = settled.sources_c.clone();
        t.extend([settled.air_c, settled.wall_inside_c, settled.wall_outside_c]);
        self.run(t, duration_s, samples, false)
    }

    /// Compute both curves, using parallel solves for larger enclosures.
    pub fn temperature_curves(
        &self,
        duration_s: f64,
        samples: usize,
    ) -> Result<(Curve, Curve), String> {
        if self.sources.len() < 4 {
            return Ok((self.warm_up(duration_s, samples)?, self.cool_down(duration_s, samples)?));
        }
        let (warm, cool) = rayon::join(
            || self.warm_up(duration_s, samples),
            || self.cool_down(duration_s, samples),
        );
        Ok((warm?, cool?))
    }

    fn run(
        &self,
        mut t: Vec<f64>,
        duration: f64,
        samples: usize,
        on: bool,
    ) -> Result<Curve, String> {
        let samples = samples.max(2);
        let steps_per_sample = 20;
        let dt = duration / ((samples - 1) * steps_per_sample) as f64;
        let mut quiet = self.clone();
        if !on {
            for s in &mut quiet.sources {
                s.power_w = 0.;
            }
        }
        let n = self.sources.len();
        let mut curve = Curve {
            times_s: Vec::with_capacity(samples),
            hottest_c: Vec::with_capacity(samples),
            air_c: Vec::with_capacity(samples),
        };
        let mut record = |t: &[f64], time: f64| {
            curve.times_s.push(time);
            curve
                .hottest_c
                .push(t[..n].iter().copied().fold(t[n], f64::max));
            curve.air_c.push(t[n]);
        };
        record(&t, 0.);
        for sample in 1..samples {
            for _ in 0..steps_per_sample {
                // Film coefficients from the current temperatures (semi-implicit).
                let (net, ..) = quiet.network(&t);
                t = net.step(&t, dt)?;
            }
            record(&t, sample as f64 * steps_per_sample as f64 * dt);
        }
        Ok(curve)
    }

    /// A sensible time to plot: about five time constants of the whole box.
    pub fn settling_scale_s(&self) -> f64 {
        let Ok(settled) = self.steady() else {
            return 3600.;
        };
        let total_power: f64 = self.sources.iter().map(|s| s.power_w).sum();
        let rise = settled.air_c.max(settled.wall_outside_c) - self.ambient_c;
        if total_power <= 0. || rise <= 0. {
            return 3600.;
        }
        let capacity: f64 = self.sources.iter().map(|s| s.capacity_j_k).sum::<f64>()
            + self.wall_capacity()
            + AIR_DENSITY * self.air_m3 * AIR_HEAT_CAPACITY;
        let tau = capacity * rise / total_power;
        (5. * tau).clamp(300., 6. * 3600.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_heater_one_wall_matches_the_hand_answer() {
        // 2 W through 0.1 W/K: 20 K above a 30 °C room. With 50 J/K the time
        // constant is 500 s, and after one of them it is 63.2% of the way there.
        let mut net = Network::new(30.);
        let part = net.node(50., 2.);
        net.link(part, None, 0.1);
        let settled = net.steady().unwrap();
        assert!((settled[part] - 50.).abs() < 1e-9);
        let mut t = vec![30.];
        for _ in 0..5000 {
            t = net.step(&t, 0.1).unwrap();
        }
        let expected = 30. + 20. * (1. - (-1f64).exp());
        assert!(
            (t[part] - expected).abs() < 0.01,
            "{} vs {expected}",
            t[part]
        );
    }

    #[test]
    fn conduction_through_a_plate_matches_k_a_dt_over_t() {
        // Hand calc: PLA plate, k = 0.13 W/m.K, 60 x 40 mm face, 2 mm thick.
        // G = k A / t = 0.13 x 0.0024 / 0.002 = 0.156 W/K. Pushing 1 W through
        // it gives dT = q / G = 1 / 0.156 = 6.410 K across the plate.
        let g: f64 = 0.13 * (0.06 * 0.04) / 0.002;
        assert!((g - 0.156).abs() < 1e-12);
        let mut net = Network::new(30.);
        let (inside, outside) = (net.node(0., 1.), net.node(0., 0.));
        net.link(inside, Some(outside), g);
        net.link(outside, None, 1e6);
        let t = net.steady().unwrap();
        assert!(((t[inside] - t[outside]) - 1. / 0.156).abs() < 1e-6);
    }

    #[test]
    fn resistances_in_a_row_add_up() {
        // 1 W through 10 K/W then 5 K/W: 15 K rise, 5 K across the second.
        let mut net = Network::new(0.);
        let (a, b) = (net.node(0., 1.), net.node(0., 0.));
        net.link(a, Some(b), 0.1);
        net.link(b, None, 0.2);
        let t = net.steady().unwrap();
        assert!((t[a] - 15.).abs() < 1e-12 && (t[b] - 5.).abs() < 1e-12);
        // A part with nowhere for its heat to go can't settle.
        let mut stuck = Network::new(0.);
        stuck.node(1., 1.);
        assert!(stuck.steady().is_err());
    }

    /// A 60 × 40 × 30 mm PLA box, 2 mm walls, one 15 × 15 × 5 mm part.
    pub(crate) fn small_box(power_w: f64) -> Enclosure {
        let (x, y, z) = (0.06, 0.04, 0.03);
        Enclosure {
            ambient_c: 30.,
            height_m: z,
            air_m3: (x - 0.004) * (y - 0.004) * (z - 0.004),
            wall: Wall {
                area_m2: 2. * (x * y + x * z + y * z),
                thickness_m: 0.002,
                conductivity_w_mk: 0.13,
                density_kg_m3: 1240.,
                heat_capacity_j_kgk: 1800.,
                emissivity: 0.9,
            },
            sources: vec![Source {
                name: "Regulator".into(),
                power_w,
                area_m2: 2. * 0.015 * 0.015 + 4. * 0.015 * 0.005,
                height_m: 0.005,
                capacity_j_k: 1.,
            }],
            vents: Vents::default(),
            fan_m3_s: 0.,
            wind_m_s: 0.,
        }
    }

    #[test]
    fn all_the_heat_leaves_somewhere() {
        for case in [
            small_box(1.),
            Enclosure {
                vents: Vents {
                    low_m2: 50e-6,
                    high_m2: 50e-6,
                    rise_m: 0.02,
                },
                wind_m_s: 1.,
                ..small_box(2.)
            },
        ] {
            let e = case.steady().unwrap();
            let out = e.paths.convection_w + e.paths.radiation_w + e.paths.airflow_w;
            let power: f64 = case.sources.iter().map(|s| s.power_w).sum();
            assert!((out - power).abs() < 1e-6, "{out} W out for {power} W in");
            // Heat runs downhill: part, air, wall inside, wall outside, room.
            assert!(e.sources_c[0] > e.air_c && e.air_c > e.wall_inside_c);
            assert!(e.wall_inside_c > e.wall_outside_c && e.wall_outside_c > 30.);
        }
    }

    #[test]
    fn a_sealed_box_sheds_heat_like_real_ones() {
        // A sealed box in still air sheds roughly 6 W/m²·K as infrared and about
        // as much again by convection; small boxes do a bit better than the
        // ~5–8 quoted for cabinets because air films on short walls are thin.
        let case = small_box(1.);
        let e = case.steady().unwrap();
        let per_area = 1. / ((e.wall_outside_c - 30.) * case.wall.area_m2);
        assert!((8. ..14.).contains(&per_area), "{per_area} W/m²·K");
        assert!((e.paths.radiation_w - 0.5).abs() < 0.15, "{:?}", e.paths);
        // 1 W in this little box: roughly 10–20 K hotter inside.
        assert!((40. ..50.).contains(&e.air_c), "{}", e.air_c);
    }

    #[test]
    fn vents_fans_and_wind_each_cool_it() {
        let sealed = small_box(2.).steady().unwrap().air_c;
        let vented = Enclosure {
            vents: Vents {
                low_m2: 60e-6,
                high_m2: 60e-6,
                rise_m: 0.02,
            },
            ..small_box(2.)
        }
        .steady()
        .unwrap();
        assert!(vented.air_c < sealed - 1., "{} vs {sealed}", vented.air_c);
        assert!(vented.airflow_m3_s > 0.);
        // Vents side by side, with no height between them, don't draw air.
        let level = Enclosure {
            vents: Vents {
                low_m2: 60e-6,
                high_m2: 60e-6,
                rise_m: 0.,
            },
            ..small_box(2.)
        };
        assert_eq!(level.steady().unwrap().air_c, sealed);
        // A small 1 CFM fan beats the chimney.
        let fan = Enclosure {
            fan_m3_s: 0.000_472,
            ..small_box(2.)
        };
        assert!(fan.steady().unwrap().air_c < vented.air_c);
        let windy = Enclosure {
            wind_m_s: 2.,
            ..small_box(2.)
        };
        assert!(windy.steady().unwrap().air_c < sealed);
    }

    fn multi_source_box() -> Enclosure {
        let mut case = small_box(0.125);
        case.sources.resize(8, case.sources[0].clone());
        case
    }

    #[test]
    fn parallel_temperature_curves_match_individual_solves() {
        for case in [small_box(1.), multi_source_box()] {
            let span = case.settling_scale_s();
            let (warm, cool) = case.temperature_curves(span, 120).unwrap();
            for (actual, expected) in [
                (warm, case.warm_up(span, 120).unwrap()),
                (cool, case.cool_down(span, 120).unwrap()),
            ] {
                assert_eq!(actual.times_s, expected.times_s);
                assert_eq!(actual.hottest_c, expected.hottest_c);
                assert_eq!(actual.air_c, expected.air_c);
            }
        }
    }

    #[test]
    #[ignore = "prints solver timing"]
    fn benchmark_temperature_curves() {
        let case = multi_source_box();
        let span = case.settling_scale_s();
        case.temperature_curves(span, 120).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..100 {
            std::hint::black_box(case.warm_up(span, 120).unwrap());
            std::hint::black_box(case.cool_down(span, 120).unwrap());
        }
        let serial = start.elapsed();
        let start = std::time::Instant::now();
        for _ in 0..100 {
            std::hint::black_box(case.temperature_curves(span, 120).unwrap());
        }
        println!(
            "Heat curves (eight sources, 100 pairs): {serial:?} serial, {:?} parallel",
            start.elapsed()
        );
    }

    #[test]
    fn warming_up_and_cooling_down_take_time() {
        let case = small_box(1.);
        let settled = case.steady().unwrap().hottest_c();
        let span = case.settling_scale_s();
        let warm = case.warm_up(span, 200).unwrap();
        assert_eq!(warm.hottest_c[0], 30.);
        // Five time constants: within a couple of percent of settled.
        let end = *warm.hottest_c.last().unwrap();
        assert!(
            (end - settled).abs() < 0.03 * (settled - 30.),
            "{end} vs {settled}"
        );
        let ninety = warm.time_to(0.9).unwrap();
        assert!(ninety > 60. && ninety < span, "{ninety} s");
        let cool = case.cool_down(span, 200).unwrap();
        assert!((cool.hottest_c[0] - settled).abs() < 1e-6);
        assert!(*cool.hottest_c.last().unwrap() < 31.);
        assert!(cool.time_to(0.9).unwrap() > 60.);
        // The air lags the part: the box as a whole is slower.
        assert!(warm.air_time_to(0.9).unwrap() >= ninety);
    }
}
