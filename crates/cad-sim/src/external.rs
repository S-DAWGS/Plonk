//! Transient low-Mach external flow on a Cartesian lattice. Lengths used by the
//! field are in cell units; the physical time step follows from the inlet speed.
use rayon::prelude::*;
use std::{
    fmt,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        Arc,
    },
};

const Q: usize = 19;
const CELLS_PER_TASK: usize = 2048;
pub const AIR_DENSITY_KG_M3: f64 = 1.204;
pub const MAX_STEPS: u32 = 6_000;

/// Rough inlet-volume estimate for two fan speeds, assuming the full circular
/// inlet carries air at the stated speed. Returns litres per minute.
pub fn fan_sweep_l_min(diameter_mm: f64, speeds_m_s: [f64; 2]) -> Result<[f64; 2], &'static str> {
    if !diameter_mm.is_finite() || diameter_mm <= 0. {
        return Err("Inlet diameter must be positive.");
    }
    if speeds_m_s.iter().any(|speed| !speed.is_finite() || *speed <= 0.) {
        return Err("Fan speed must be positive.");
    }
    let radius_m = diameter_mm / 2000.;
    let area_m2 = std::f64::consts::PI * radius_m * radius_m;
    Ok(speeds_m_s.map(|speed| area_m2 * speed * 60_000.))
}
const INLET: f32 = 0.065;
const MIN_TAU_OFFSET: f64 = 0.01;
const MAX_TAU_OFFSET: f64 = 2.;
const C: [[isize; 3]; Q] = [
    [0, 0, 0],
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
    [1, 1, 0],
    [-1, -1, 0],
    [1, -1, 0],
    [-1, 1, 0],
    [1, 0, 1],
    [-1, 0, -1],
    [1, 0, -1],
    [-1, 0, 1],
    [0, 1, 1],
    [0, -1, -1],
    [0, 1, -1],
    [0, -1, 1],
];

type Populations = [f32; Q];

pub struct Settings {
    pub shape: [usize; 3],
    pub spacing_m: f64,
    pub speed_m_s: f64,
    pub viscosity_m2_s: f64,
    pub steps: u32,
}

pub struct Field {
    shape: [usize; 3],
    solid: Arc<[bool]>,
    velocity: Vec<[f32; 3]>,
    density_offset: Vec<f32>,
    forces_n: Vec<[f64; 3]>,
    pub elapsed_s: f64,
    pub max_density_deviation: f32,
}

/// Velocity relative to the inlet speed and pressure relative to inlet dynamic pressure.
#[derive(Clone, Copy, Debug)]
pub struct FlowSample {
    pub velocity_ratio: [f32; 3],
    pub pressure_coefficient: f32,
}

#[derive(Debug, PartialEq)]
pub enum Instability {
    NonFinite,
    DensityOutOfRange(f32),
    ExcessDensityVariation(f32),
    ExcessLatticeSpeed(f32),
}

impl fmt::Display for Instability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::NonFinite => write!(f, "Density or velocity became non-finite"),
            Self::DensityOutOfRange(value) => write!(f, "Relative density reached {value:.3}, outside the 0.500–1.500 stability bounds"),
            Self::ExcessDensityVariation(value) => write!(f, "Air density shifted by {:.1}%, above the 8% low-Mach tolerance", 100. * value),
            Self::ExcessLatticeSpeed(value) => write!(f, "Local velocity component reached {value:.3} cells per step, above the 0.250 stability limit"),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Setup(&'static str),
    AtCell {
        reason: Instability,
        cell: [usize; 3],
        step: u32,
        time_s: f64,
    },
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(message) => write!(f, "{message}"),
            Self::AtCell {
                reason,
                cell: [x, y, z],
                step,
                time_s,
            } => write!(
                f,
                "{reason} at {time_s:.3} s (step {step}, cell {x}, {y}, {z})."
            ),
        }
    }
}

impl Settings {
    fn tau_offset(&self) -> f64 {
        3. * self.viscosity_m2_s * f64::from(INLET) / (self.speed_m_s * self.spacing_m)
    }

    pub fn tau(&self) -> f64 {
        0.5 + self.tau_offset()
    }

    pub fn warmup_steps(&self) -> u32 {
        3 * self.shape[0] as u32
    }

    pub fn step_seconds(&self) -> f64 {
        self.spacing_m * f64::from(INLET) / self.speed_m_s
    }

    pub fn speed_range(&self) -> [f64; 2] {
        let factor = 3. * self.viscosity_m2_s * f64::from(INLET) / self.spacing_m;
        [factor / MAX_TAU_OFFSET, factor / MIN_TAU_OFFSET]
    }

    pub fn run(
        &self,
        solid: Vec<bool>,
        cancel: &AtomicBool,
        progress: &AtomicU32,
        snapshot_stride: u32,
        record: impl FnMut(Field),
    ) -> Result<(), Failure> {
        self.run_labeled(
            solid.into_iter().map(usize::from).collect(),
            cancel,
            progress,
            snapshot_stride,
            record,
        )
    }

    /// Owner 0 is fluid. Positive values identify individual solids.
    pub fn run_labeled(
        &self,
        owners: Vec<usize>,
        cancel: &AtomicBool,
        progress: &AtomicU32,
        snapshot_stride: u32,
        mut record: impl FnMut(Field),
    ) -> Result<(), Failure> {
        let [nx, ny, nz] = self.shape;
        if self.shape.iter().any(|&n| !(4..=192).contains(&n))
            || owners.len() != nx * ny * nz
            || owners.len() > 220_000
            || !(1..=MAX_STEPS).contains(&self.steps)
            || ![self.spacing_m, self.speed_m_s, self.viscosity_m2_s]
                .into_iter()
                .all(|value| value.is_finite() && value > 0.)
            || snapshot_stride == 0
        {
            return Err(Failure::Setup("Invalid wind tunnel settings."));
        }
        let tau = self.tau_offset();
        if !(MIN_TAU_OFFSET..=MAX_TAU_OFFSET).contains(&tau) {
            return Err(Failure::Setup(
                "Speed is outside the supported range for this grid.",
            ));
        }
        if owners.iter().any(|&owner| owner > owners.len()) {
            return Err(Failure::Setup("Invalid solid owner."));
        }
        if owners
            .chunks_exact(nx)
            .any(|row| row[0] != 0 || row[nx - 1] != 0)
        {
            return Err(Failure::Setup("A solid intersects the inlet or outlet."));
        }

        // TRT collision relaxes opposite populations' symmetric (viscous) and
        // antisymmetric parts separately. 3/16 places aligned no-slip walls at
        // the midpoint of a fluid-solid link for steady Stokes flow.
        let rates = [
            (0.5 + tau).recip() as f32,
            (0.5 + (3. / 16.) / tau).recip() as f32,
        ];
        let incoming = equilibrium(1., [INLET, 0., 0.]);
        let mut population = vec![incoming; owners.len()];
        let mut next = population.clone();
        let solid: Arc<[bool]> = owners.iter().map(|&owner| owner != 0).collect();
        let mut walls = Walls::new(self.shape, owners);
        // Let the initial pressure pulse from imposing a no-slip solid settle
        // before the playback clock starts. Hard stability bounds apply throughout.
        let warmup = self.warmup_steps();
        for iteration in 0..=warmup + self.steps {
            if cancel.load(Relaxed) {
                return Err(Failure::Setup("Solve cancelled."));
            }
            let step = iteration.saturating_sub(warmup);
            let locate = |(reason, cell)| Failure::AtCell {
                reason,
                cell,
                step: if iteration < warmup { iteration } else { step },
                time_s: (f64::from(iteration) - f64::from(warmup)) * self.step_seconds(),
            };
            if iteration >= warmup && (step == self.steps || step % snapshot_stride == 0) {
                let mut field = self.snapshot(&solid, &population, step).map_err(locate)?;
                // A lattice mass is rho * dx³ and a lattice acceleration is dx / dt².
                let scale =
                    AIR_DENSITY_KG_M3 * self.spacing_m.powi(4) / self.step_seconds().powi(2);
                field.forces_n = walls
                    .impulse
                    .iter()
                    .map(|force| force.map(|f| f * scale))
                    .collect();
                record(field);
            }
            if step == self.steps {
                break;
            }
            let density_limit = if iteration < warmup { 0.5 } else { 0.08 };
            advance(
                self.shape,
                &mut walls,
                &mut population,
                &mut next,
                rates,
                Some(incoming),
                density_limit,
            )
            .map_err(locate)?;
            progress.store(iteration + 1, Relaxed);
        }
        Ok(())
    }

    fn snapshot(
        &self,
        solid: &Arc<[bool]>,
        population: &[Populations],
        step: u32,
    ) -> Result<Field, (Instability, [usize; 3])> {
        let [nx, ny, _] = self.shape;
        let mut max_density_deviation = 0.;
        let mut velocity = Vec::with_capacity(solid.len());
        let mut density_offset = Vec::with_capacity(solid.len());
        for (i, (&inside, dist)) in solid.iter().zip(population).enumerate() {
            if inside {
                velocity.push([0.; 3]);
                density_offset.push(0.);
                continue;
            }
            let (density, v) = stable_moments(dist, 0.08)
                .map_err(|reason| (reason, [i % nx, i / nx % ny, i / (nx * ny)]))?;
            let relative = density - 1.;
            max_density_deviation = f32::max(max_density_deviation, relative.abs());
            density_offset.push(relative);
            velocity.push(v.map(|component| component / INLET));
        }
        Ok(Field {
            shape: self.shape,
            solid: Arc::clone(solid),
            velocity,
            density_offset,
            forces_n: Vec::new(),
            elapsed_s: f64::from(step) * self.step_seconds(),
            max_density_deviation,
        })
    }
}

fn weight(i: usize) -> f32 {
    match i {
        0 => 1. / 3.,
        1..=6 => 1. / 18.,
        _ => 1. / 36.,
    }
}

fn equilibrium(rho: f32, u: [f32; 3]) -> Populations {
    let [x, y, z] = u;
    let base = 1. - 1.5 * (x * x + y * y + z * z);
    let scaled = [x * 3., y * 3., z * 3.];
    let mut eq = [0.; Q];
    eq[0] = weight(0) * rho * base;
    for i in (1..Q).step_by(2) {
        let [a, b, c] = C[i];
        let dot = a as f32 * scaled[0] + b as f32 * scaled[1] + c as f32 * scaled[2];
        let symmetric = base + 0.5 * dot * dot;
        let w = weight(i) * rho;
        eq[i] = w * (symmetric + dot);
        eq[i + 1] = w * (symmetric - dot);
    }
    eq
}

fn moments(f: &Populations) -> (f32, [f32; 3]) {
    let rho = f.iter().sum::<f32>();
    let x = (f[1] - f[2]) + (f[7] - f[8]) + (f[9] - f[10]) + (f[11] - f[12]) + (f[13] - f[14]);
    let y = (f[3] - f[4]) + (f[7] - f[8]) - (f[9] - f[10]) + (f[15] - f[16]) + (f[17] - f[18]);
    let z = (f[5] - f[6]) + (f[11] - f[12]) - (f[13] - f[14]) + (f[15] - f[16]) - (f[17] - f[18]);
    (rho, [x / rho, y / rho, z / rho])
}

fn stable_moments(f: &Populations, density_limit: f32) -> Result<(f32, [f32; 3]), Instability> {
    let (density, velocity) = moments(f);
    if !density.is_finite() || velocity.iter().any(|v| !v.is_finite()) {
        return Err(Instability::NonFinite);
    }
    if !(0.5..=1.5).contains(&density) {
        return Err(Instability::DensityOutOfRange(density));
    }
    let deviation = (density - 1.).abs();
    if deviation > density_limit {
        return Err(Instability::ExcessDensityVariation(deviation));
    }
    let fastest = velocity.into_iter().map(f32::abs).fold(0., f32::max);
    if fastest > 0.25 {
        return Err(Instability::ExcessLatticeSpeed(fastest));
    }
    Ok((density, velocity))
}

pub fn index([nx, ny, _]: [usize; 3], x: usize, y: usize, z: usize) -> usize {
    (z * ny + y) * nx + x
}

struct Walls {
    owners: Vec<usize>,
    impulse: Vec<[f64; 3]>,
    links: Vec<(usize, usize, usize)>,
}

impl Walls {
    fn new(shape: [usize; 3], owners: Vec<usize>) -> Self {
        let count = owners.iter().copied().max().unwrap_or(0);
        let mut links = Vec::new();
        for (cell, &owner) in owners.iter().enumerate() {
            if owner == 0 {
                continue;
            }
            let [nx, ny, _] = shape;
            let point = [cell % nx, cell / nx % ny, cell / (nx * ny)];
            for direction in 1..Q {
                let source = periodic_neighbor(shape, point, C[opposite(direction)]);
                if owners[source] == 0 {
                    links.push((source, direction, owner - 1));
                }
            }
        }
        // Keep the sum in cell and direction order regardless of worker count.
        links.sort_unstable();
        Self {
            owners,
            impulse: vec![[0.; 3]; count],
            links,
        }
    }
}

fn opposite(direction: usize) -> usize {
    ((direction - 1) ^ 1) + 1
}

fn periodic_neighbor(shape: [usize; 3], point: [usize; 3], delta: [isize; 3]) -> usize {
    let wrap = |pos, delta, n| (pos as isize + delta + n as isize) as usize % n;
    let [nx, ny, nz] = shape;
    let [x, y, z] = point;
    let [dx, dy, dz] = delta;
    index(shape, wrap(x, dx, nx), wrap(y, dy, ny), wrap(z, dz, nz))
}

fn advance(
    shape: [usize; 3],
    walls: &mut Walls,
    population: &mut Vec<Populations>,
    next: &mut Vec<Populations>,
    rates: [f32; 2],
    inlet: Option<Populations>,
    density_limit: f32,
) -> Result<(), (Instability, [usize; 3])> {
    let [nx, ny, nz] = shape;
    let [even, odd] = rates.map(|r| 0.5 * r);
    let owners = &walls.owners;
    let collide = |chunk: usize, cells: &mut [Populations]| {
        for (local, f) in cells.iter_mut().enumerate() {
            let cell = chunk * CELLS_PER_TASK + local;
            if owners[cell] != 0 {
                continue;
            }
            let (rho, u) = match stable_moments(f, density_limit) {
                Ok(moments) => moments,
                Err(reason) => {
                    return Some((reason, [cell % nx, cell / nx % ny, cell / (nx * ny)]))
                }
            };
            let eq = equilibrium(rho, u);
            f[0] -= 2. * even * (f[0] - eq[0]);
            for i in (1..Q).step_by(2) {
                let j = i + 1;
                let a = f[i] - eq[i];
                let b = f[j] - eq[j];
                let symmetric = even * (a + b);
                let antisymmetric = odd * (a - b);
                f[i] = f[i] - symmetric - antisymmetric;
                f[j] = f[j] - symmetric + antisymmetric;
            }
        }
        None
    };
    let parallel = population.len() > CELLS_PER_TASK;
    let failure = if parallel {
        population
            .par_chunks_mut(CELLS_PER_TASK)
            .enumerate()
            .find_map_first(|(i, cells)| collide(i, cells))
    } else {
        collide(0, population)
    };
    if let Some(error) = failure {
        return Err(error);
    }

    // Reflection reverses the population momentum. Remove constant rest pressure.
    walls.impulse.fill([0.; 3]);
    for &(source, direction, owner) in &walls.links {
        let value = population[source][direction];
        let impulse = 2. * (f64::from(value) - f64::from(weight(direction)));
        for (force, component) in walls.impulse[owner].iter_mut().zip(C[direction]) {
            *force += impulse * component as f64;
        }
    }

    // Read the collided populations and write only the destination cell.
    let offsets = C.map(|[x, y, z]| x + y * nx as isize + z * (nx * ny) as isize);
    let stream = |first_row: usize, rows: &mut [Populations]| {
        for (local, row) in rows.chunks_exact_mut(nx).enumerate() {
            let row_index = first_row + local;
            let (y, z) = (row_index % ny, row_index / ny);
            let first = row_index * nx;
            for (x, f) in row.iter_mut().enumerate() {
                let cell = first + x;
                if owners[cell] != 0 {
                    continue;
                }
                let own = &population[cell];
                f[0] = own[0];
                let interior = x > 0 && x + 1 < nx && y > 0 && y + 1 < ny && z > 0 && z + 1 < nz;
                for direction in 1..Q {
                    let back = opposite(direction);
                    let source = if interior {
                        (cell as isize + offsets[back]) as usize
                    } else {
                        periodic_neighbor(shape, [x, y, z], C[back])
                    };
                    f[direction] = if owners[source] == 0 {
                        population[source][direction]
                    } else {
                        own[back]
                    };
                }
            }
            if let Some(incoming) = inlet {
                row[0] = incoming;
                // Zero population gradient at the outlet.
                row[nx - 1] = row[nx - 2];
            }
        }
    };
    if parallel {
        let rows_per_task = CELLS_PER_TASK.div_ceil(nx);
        next.par_chunks_mut(rows_per_task * nx)
            .enumerate()
            .for_each(|(i, rows)| stream(i * rows_per_task, rows));
    } else {
        stream(0, next);
    }
    std::mem::swap(population, next);
    Ok(())
}

impl Field {
    /// Force in newtons in the tunnel basis for a one-based solid owner.
    pub fn force_n(&self, owner: usize) -> Option<[f64; 3]> {
        self.forces_n.get(owner.checked_sub(1)?).copied()
    }

    /// Trilinear velocity relative to the imposed free-stream speed.
    pub fn sample(&self, point: [f32; 3]) -> Option<[f32; 3]> {
        let mut velocity = [0.; 3];
        for (cell, weight) in self.stencil(point)? {
            for (v, speed) in velocity.iter_mut().zip(self.velocity[cell]) {
                *v += weight * speed;
            }
        }
        Some(velocity)
    }

    /// Gauge pressure follows the isothermal lattice equation of state,
    /// delta_p = delta_density / 3 in lattice units. Use fluid neighbours
    /// only for pressure, since the solid mask has no prescribed density.
    pub fn measure(&self, point: [f32; 3]) -> Option<FlowSample> {
        let mut velocity = [0.; 3];
        let mut offset = 0.;
        let mut fluid_weight = 0.;
        for (cell, weight) in self.stencil(point)? {
            for (v, speed) in velocity.iter_mut().zip(self.velocity[cell]) {
                *v += weight * speed;
            }
            if !self.solid[cell] {
                fluid_weight += weight;
                offset += self.density_offset[cell] * weight;
            }
        }
        Some(FlowSample {
            velocity_ratio: velocity,
            pressure_coefficient: (offset / fluid_weight) * (2. / (3. * INLET * INLET)),
        })
    }

    fn stencil(&self, point: [f32; 3]) -> Option<[(usize, f32); 8]> {
        if (0..3).any(|i| {
            !point[i].is_finite() || point[i] < 0. || point[i] >= (self.shape[i] - 1) as f32
        }) {
            return None;
        }
        let [x, y, z] = point.map(|p| p.round() as usize);
        if self.solid[index(self.shape, x, y, z)] {
            return None;
        }
        let [x, y, z] = point.map(|p| p.floor() as usize);
        let grid = index(self.shape, x, y, z);
        let [nx, ny, _] = self.shape;
        let [u, v, w] = point.map(f32::fract);
        let front = [(1. - u) * (1. - v), u * (1. - v), (1. - u) * v, u * v];
        let corners = [grid, grid + 1, grid + nx, grid + nx + 1];
        Some(std::array::from_fn(|i| {
            let (depth, shift) = if i < 4 { (1. - w, 0) } else { (w, nx * ny) };
            (corners[i % 4] + shift, front[i % 4] * depth)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fan_sweep_estimates_are_ordered_and_zero_speed_is_rejected() {
        let estimates = fan_sweep_l_min(40., [1.5, 3.]).unwrap();
        assert!(estimates[0] > 0.);
        assert!(estimates[1] > estimates[0]);
        assert!(fan_sweep_l_min(40., [0., 3.]).is_err());
    }

    #[test]
    #[ignore = "prints solver timing"]
    fn benchmark_airflow() {
        let shape = [64, 32, 32];
        let owners = (0..shape.iter().product())
            .map(|i| {
                let [x, y, z] = [i % 64, i / 64 % 32, i / (64 * 32)];
                usize::from((20..28).contains(&x) && (12..20).contains(&y) && (12..20).contains(&z))
            })
            .collect();
        let settings = Settings {
            shape,
            spacing_m: 0.002,
            speed_m_s: 0.08,
            viscosity_m2_s: 1.57e-5,
            steps: 300,
        };
        let start = std::time::Instant::now();
        settings
            .run_labeled(
                owners,
                &AtomicBool::new(false),
                &AtomicU32::new(0),
                settings.steps,
                |_| {},
            )
            .unwrap();
        println!(
            "Airflow {shape:?}, 300 steps plus warm-up: {:?}",
            start.elapsed()
        );
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "run in release mode")]
    fn creeping_flow_sphere_drag() {
        let speed = 0.0033333333;
        let reynolds = 0.1;
        let mut errors = Vec::new();
        for (shape, diameter, steps) in [([40, 28, 28], 5., 640), ([60, 42, 42], 7.5, 1440)] {
            let [nx, ny, nz] = shape;
            let center = [
                nx as f64 * 0.4 - 0.5,
                (ny - 1) as f64 / 2.,
                (nz - 1) as f64 / 2.,
            ];
            let owners = (0..nx * ny * nz)
                .map(|i| {
                    let position = [i % nx, i / nx % ny, i / (nx * ny)];
                    let r2: f64 = position
                        .into_iter()
                        .zip(center)
                        .map(|(p, c)| (p as f64 - c).powi(2))
                        .sum();
                    usize::from(r2 <= diameter * diameter / 4.)
                })
                .collect();
            let mut walls = Walls::new(shape, owners);
            let nu = speed * diameter / reynolds;
            let rates = [
                (0.5 + 3. * nu).recip() as f32,
                (0.5 + 3. / (16. * 3. * nu)).recip() as f32,
            ];
            if steps == 640 {
                let still = equilibrium(1., [0.; 3]);
                let mut f = vec![still; nx * ny * nz];
                let mut next = f.clone();
                advance(
                    shape,
                    &mut walls,
                    &mut f,
                    &mut next,
                    rates,
                    Some(still),
                    0.08,
                )
                .unwrap();
                assert_eq!(walls.impulse[0], [0.; 3]);
            }
            let inlet = equilibrium(1., [speed as f32, 0., 0.]);
            let mut f = vec![inlet; nx * ny * nz];
            let mut next = f.clone();
            let reference = 3. * std::f64::consts::PI * nu * diameter * speed;
            let mut earlier = 0.;
            for step in 1..=steps {
                advance(
                    shape,
                    &mut walls,
                    &mut f,
                    &mut next,
                    rates,
                    Some(inlet),
                    0.08,
                )
                .unwrap();
                if step == steps * 3 / 4 {
                    earlier = walls.impulse[0][0];
                }
            }
            let [drag, side, lift] = walls.impulse[0];
            let error = (drag / reference - 1.).abs();
            let drift = (drag - earlier).abs() / drag;
            println!("Sphere D/dx={diameter}, Re={reynolds}: drag={drag:.8}, Stokes={reference:.8}, error={:.2}%, final-quarter drift={:.2}%, side={side:e}, lift={lift:e}", 100. * error, 100. * drift);
            assert!(drag > 0. && side.hypot(lift) < drag * 0.001);
            assert!(drift < 0.02, "sphere drag did not settle");
            assert!(error < 0.35, "sphere drag too far from Stokes");
            errors.push(error);
        }
        println!(
            "Refinement changed error by {:+.2} percentage points",
            (errors[1] - errors[0]) * 100.
        );
    }

    fn solve(block: bool) -> Field {
        let shape = [34, 18, 18];
        let mut solid = vec![false; shape.iter().product()];
        if block {
            for z in 7..=10 {
                for y in 6..=11 {
                    for x in 11..=16 {
                        solid[index(shape, x, y, z)] = true;
                    }
                }
            }
        }
        let mut frames = Vec::new();
        let settings = Settings {
            shape,
            spacing_m: 0.002,
            speed_m_s: 0.08,
            viscosity_m2_s: 1.5e-5,
            steps: 400,
        };
        settings
            .run(
                solid,
                &AtomicBool::new(false),
                &AtomicU32::new(0),
                75,
                |field| frames.push(field),
            )
            .unwrap();
        assert_eq!(frames.first().unwrap().elapsed_s, 0.);
        assert_eq!(frames.len(), 7);
        assert_eq!(
            frames.last().unwrap().elapsed_s,
            400. * settings.step_seconds()
        );
        frames.pop().unwrap()
    }

    #[test]
    fn airflow_and_wall_forces_are_identical_across_worker_counts() {
        let solve_with = |workers| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap()
                .install(|| solve(true))
        };
        let one = solve_with(1);
        let four = solve_with(4);
        assert_eq!(one.velocity, four.velocity);
        assert_eq!(one.density_offset, four.density_offset);
        assert_eq!(one.forces_n, four.forces_n);
    }

    #[test]
    fn unimpeded_wind_stays_uniform() {
        let field = solve(false);
        for pos in [[3., 5., 5.], [20.2, 8.7, 6.1], [32., 16., 16.]] {
            let sample = field.measure(pos).unwrap();
            let [u, v, w] = sample.velocity_ratio;
            assert!(sample.pressure_coefficient.abs() < 1e-3, "{sample:?}");
            assert!((u - 1.).abs() < 2e-5 && v.abs() < 1e-6 && w.abs() < 1e-6);
        }
    }

    #[test]
    fn wind_splits_around_a_block_and_leaves_a_slow_wake() {
        let field = solve(true);
        let left = field.sample([10., 5., 8.5]).unwrap();
        let right = field.sample([10., 12., 8.5]).unwrap();
        let wake = field.sample([21., 8.5, 8.5]).unwrap();
        assert!(left[1] < -0.12 && right[1] > 0.12, "{left:?} {right:?}");
        assert!((left[1] + right[1]).abs() < 0.005, "{left:?} {right:?}");
        assert!(wake[0] < 0.75, "{wake:?}");
        println!(
            "Block probe ratios: sideways {:.3}/{:.3}, wake axial {:.3}",
            left[1], right[1], wake[0]
        );
        assert!(field.measure([13., 8., 8.]).is_none());
        let front = field.measure([10., 8.5, 8.5]).unwrap();
        let behind = field.measure([18., 8.5, 8.5]).unwrap();
        assert!(
            front.pressure_coefficient > behind.pressure_coefficient + 0.3,
            "front={front:?}, behind={behind:?}"
        );
    }

    #[test]
    fn no_slip_walls_match_transient_shear_diffusion() {
        let shape = [8, 26, 8];
        let width = (shape[1] - 2) as f32;
        let wave = std::f32::consts::PI / width;
        let nu: f32 = 0.06;
        let solid: Vec<_> = (0..shape.iter().product())
            .map(|i| {
                let y = (i / shape[0]) % shape[1];
                y == 0 || y == shape[1] - 1
            })
            .collect();
        let mut population: Vec<_> = solid
            .iter()
            .enumerate()
            .map(|(i, &inside)| {
                let y = (i / shape[0]) % shape[1];
                let speed = if inside {
                    0.
                } else {
                    0.03 * (wave * (y as f32 - 0.5)).sin()
                };
                equilibrium(1., [speed, 0., 0.])
            })
            .collect();
        let mut next = population.clone();
        let rates = [
            (0.5 + 3. * nu).recip(),
            (0.5 + 3. / (16. * 3. * nu)).recip(),
        ];
        let mut walls = Walls::new(shape, solid.into_iter().map(usize::from).collect());
        for _ in 0..240 {
            advance(
                shape,
                &mut walls,
                &mut population,
                &mut next,
                rates,
                None,
                0.08,
            )
            .unwrap();
        }
        let amplitude = 0.03 * (-nu * wave * wave * 240.).exp();
        let mut error: f32 = 0.;
        for y in 1..(shape[1] - 1) {
            let (_, u) = moments(&population[index(shape, 4, y, 4)]);
            let expected = amplitude * (wave * (y as f32 - 0.5)).sin();
            error = error.max((u[0] - expected).abs() / amplitude);
        }
        assert!(error < 0.012, "{error:.5}");
        println!("Max shear profile error {:.4}% of peak", 100. * error);
    }

    #[test]
    fn bad_cells_report_the_measured_quantity_and_location() {
        let shape = [12, 18, 24];
        let mut walls = Walls::new(shape, vec![0; shape.iter().product()]);
        let mut population = vec![equilibrium(1., [0.02, 0., 0.]); walls.owners.len()];
        let mut next = population.clone();
        population[index(shape, 2, 3, 4)] = equilibrium(1.12, [0., 0., 0.]);
        population[index(shape, 2, 3, 14)] = equilibrium(1.15, [0., 0., 0.]);
        let (reason, cell) = advance(
            shape,
            &mut walls,
            &mut population,
            &mut next,
            [1., 1.],
            None,
            0.08,
        )
        .unwrap_err();
        assert_eq!(cell, [2, 3, 4]);
        assert!(
            matches!(reason, Instability::ExcessDensityVariation(value) if (value - 0.12).abs() < 0.0001)
        );
        assert_eq!(
            stable_moments(&[f32::NAN; Q], 0.08),
            Err(Instability::NonFinite)
        );
        assert!(matches!(
            stable_moments(&equilibrium(1., [0.3, 0., 0.]), 0.08),
            Err(Instability::ExcessLatticeSpeed(_))
        ));
    }

    #[test]
    fn viscosity_matches_periodic_shear_decay() {
        let shape = [8, 24, 8];
        let mut population: Vec<_> = (0..shape.iter().product())
            .map(|i| {
                let y = (i / shape[0]) % shape[1];
                let angle = std::f32::consts::TAU * y as f32 / shape[1] as f32;
                equilibrium(1., [0.025 * angle.sin(), 0., 0.])
            })
            .collect();
        let mut next = population.clone();
        let mut walls = Walls::new(shape, vec![0; population.len()]);
        let nu: f32 = 0.045;
        let rates = [
            (0.5 + 3. * nu).recip(),
            (0.5 + 3. / (16. * 3. * nu)).recip(),
        ];
        for _ in 0..160 {
            advance(
                shape,
                &mut walls,
                &mut population,
                &mut next,
                rates,
                None,
                0.08,
            )
            .unwrap();
        }
        let (_, u) = moments(&population[index(shape, 4, 6, 4)]);
        let wave = std::f32::consts::TAU / shape[1] as f32;
        let expected = 0.025 * (-nu * wave * wave * 160.).exp();
        assert!(
            (u[0] / expected - 1.).abs() < 0.018,
            "{} vs {expected}",
            u[0]
        );
    }
}
