//! Buoyant air and conjugate heat transfer on a uniform Cartesian grid.
//! The enclosure solver targets a steady field. Its wall relaxation has no physical time scale.

use crate::external::index;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub const PLA_W_M_K: f64 = 0.13;
pub const PETG_W_M_K: f64 = 0.20;
/// Isotropic bare FR-4 estimate. Use a measured effective value for a populated stack-up.
pub const FR4_W_M_K: f64 = 0.35;
pub const MAX_STEPS: u32 = 50_000;
const AIR_K: f64 = 0.026;
const AIR_NU: f64 = 1.57e-5;
const PRANDTL: f64 = 0.71;
const FILM_H: f64 = 10.;
// A powered component is a heat spreader distinct from its printed enclosure.
const SOURCE_K: f32 = 10.;
const GRAY_PAIR_EMISSIVITY: f32 = 0.9 / (2. - 0.9);
const STEFAN_BOLTZMANN: f32 = 5.670_374_4e-8;

const Q: usize = 19;
const QT: usize = 7;
// Same direction ordering as external.rs, so the first seven directions are D3Q7.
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
const W: [f32; Q] = [
    1. / 3.,
    1. / 18.,
    1. / 18.,
    1. / 18.,
    1. / 18.,
    1. / 18.,
    1. / 18.,
    1. / 36.,
    1. / 36.,
    1. / 36.,
    1. / 36.,
    1. / 36.,
    1. / 36.,
    1. / 36.,
    1. / 36.,
    1. / 36.,
    1. / 36.,
    1. / 36.,
    1. / 36.,
];
const WT: [f32; QT] = [0.25, 0.125, 0.125, 0.125, 0.125, 0.125, 0.125];
const OUTSIDE: usize = usize::MAX;
const CELLS_PER_TASK: usize = 2048;

#[derive(Clone, Debug)]
pub struct Settings {
    pub shape: [usize; 3],
    pub spacing_m: f64,
    pub ambient_c: f64,
    pub wall_conductivity_w_m_k: f64,
    pub steps: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnerTemperature {
    pub owner: usize,
    pub mean_c: f64,
    pub max_c: f64,
}

#[derive(Debug)]
pub struct Field {
    pub shape: [usize; 3],
    /// X varies fastest, as in the external flow grid.
    pub temperature_c: Vec<f32>,
    /// Sampled owners in ascending order, including owner zero (air).
    pub owners: Vec<OwnerTemperature>,
    pub hottest_cell: [usize; 3],
    pub steps: u32,
    /// Maximum cell temperature change in the most recent convergence window.
    pub residual_c: f32,
    pub converged: bool,
    /// Net heat leaving through all open air boundary faces.
    pub vent_heat_w: f64,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Setup(&'static str),
    Cancelled,
    Unstable {
        step: u32,
        cell: [usize; 3],
        detail: &'static str,
    },
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::Setup(message) => f.write_str(message),
            Self::Cancelled => f.write_str("Thermal solve cancelled."),
            Self::Unstable {
                step,
                cell: [x, y, z],
                detail,
            } => write!(
                f,
                "{detail} at step {step}, cell {x}, {y}, {z}. Try less power or a finer grid."
            ),
        }
    }
}

#[derive(Clone, Copy)]
enum Boundary {
    Enclosure,
    #[cfg_attr(not(test), allow(dead_code))]
    Cavity,
}

impl Settings {
    /// Watts are indexed by owner; entry zero (air) must be zero. A missing
    /// trailing entry means zero watts. Air cells on the box boundary are vents.
    pub fn run(
        &self,
        owners: &[usize],
        watts: &[f64],
        cancel: &AtomicBool,
        progress: &AtomicU32,
    ) -> Result<Field, Failure> {
        self.run_with_materials(owners, watts, &[], cancel, progress)
    }

    /// Optional solid conductivity by owner. Air (owner zero) always keeps its
    /// own properties and default solid-to-solid links assume perfect contact.
    pub fn run_with_materials(
        &self,
        owners: &[usize],
        watts: &[f64],
        conductivity_w_m_k: &[Option<f64>],
        cancel: &AtomicBool,
        progress: &AtomicU32,
    ) -> Result<Field, Failure> {
        progress.store(0, Relaxed);
        if self.shape.iter().any(|&size| !(3..=128).contains(&size))
            || self.shape.iter().product::<usize>() != owners.len()
            || owners.len() > 100_000
            || !(1..=MAX_STEPS).contains(&self.steps)
            || !self.spacing_m.is_finite()
            || self.spacing_m <= 0.
            || !(-100. ..=150.).contains(&self.ambient_c)
            || !(0.001..=5.).contains(&self.wall_conductivity_w_m_k)
            || watts.iter().any(|p| !p.is_finite() || *p < 0.)
            || conductivity_w_m_k
                .iter()
                .flatten()
                .any(|k| !(0.001..=100.).contains(k))
            || watts.first().is_some_and(|&p| p != 0.)
            || owners.iter().any(|&owner| owner > owners.len())
        {
            return Err(Failure::Setup(
                "Check the voxel grid, ambient temperature, conductivity and heat loads.",
            ));
        }
        if cancel.load(Relaxed) {
            return Err(Failure::Cancelled);
        }
        let counts = owner_counts(owners);
        if watts
            .iter()
            .enumerate()
            .any(|(id, &power)| power > 0. && counts.get(id).copied().unwrap_or(0) == 0)
        {
            return Err(Failure::Setup(
                "A powered body has no voxels. Increase the grid resolution.",
            ));
        }
        if counts[0] == 0 {
            return Err(Failure::Setup("The voxel grid contains no air."));
        }

        let length = self.spacing_m * *self.shape.iter().max().unwrap() as f64;
        let [x, y, z] = self.shape.map(|n| n as f64 * self.spacing_m);
        let power: f64 = watts.iter().sum();
        let temperature_scale = (power / (FILM_H * 2. * (x * y + y * z + z * x))).max(1.);
        let gravity = 9.81 / (273.15 + self.ambient_c);
        let free_fall = (gravity * temperature_scale * length).sqrt();
        let vented = owners.iter().enumerate().any(|(i, &id)| {
            id == 0
                && coordinates(self.shape, i)
                    .into_iter()
                    .zip(self.shape)
                    .any(|(c, n)| c == 0 || c == n - 1)
        });
        // Openings concentrate buoyant flow, so keep more Mach headroom.
        let speed_limit = if vented { 0.09 } else { 0.12 };
        let dt =
            (0.035 * self.spacing_m.powi(2) / AIR_NU).min(speed_limit * self.spacing_m / free_fall);
        let nu = AIR_NU * dt / self.spacing_m.powi(2);
        if nu < 0.001 || !nu.is_finite() {
            return Err(Failure::Setup(
                "The power and grid spacing exceed this thermal preview's low-Mach range.",
            ));
        }
        let air_k = AIR_K as f32;
        let conductivity: Vec<_> = (0..counts.len())
            .map(|id| {
                if id == 0 {
                    air_k
                } else if let Some(Some(k)) = conductivity_w_m_k.get(id) {
                    *k as f32
                } else if watts.get(id).is_some_and(|&power| power > 0.) {
                    SOURCE_K
                } else {
                    self.wall_conductivity_w_m_k as f32
                }
            })
            .collect();
        let source = owners
            .iter()
            .map(|&id| {
                (watts.get(id).copied().unwrap_or(0.) / counts[id] as f64 / self.spacing_m) as f32
            })
            .collect();
        let mut lattice = Lattice::new(
            self.shape,
            owners,
            nu as f32,
            (nu / PRANDTL) as f32,
            (gravity * dt * dt / self.spacing_m) as f32,
            Boundary::Enclosure,
        );
        let walls = Walls {
            air_k,
            conductivity,
            film: (FILM_H * self.spacing_m) as f32,
            source,
            radiation_to: lattice.radiation_partners(),
            ambient_k: (self.ambient_c + 273.15) as f32,
            spacing_m: self.spacing_m as f32,
        };
        let mut previous = vec![0.; owners.len()];
        let mut residual = f32::INFINITY;
        let mut steps = 0;
        let mut converged = false;
        for step in 1..=self.steps {
            if cancel.load(Relaxed) {
                return Err(Failure::Cancelled);
            }
            lattice
                .advance(Some(&walls))
                .map_err(|(cell, detail)| Failure::Unstable { step, cell, detail })?;
            steps = step;
            if step % 100 == 0 || step == self.steps {
                progress.store(step, Relaxed);
                residual = previous
                    .iter()
                    .zip(&lattice.temperature)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0., f32::max);
                previous.copy_from_slice(&lattice.temperature);
                // Check drift over several diffusion/flow updates, including the walls.
                if step >= 600 && step % 100 == 0 && residual < 0.002 {
                    converged = true;
                    break;
                }
            }
        }
        let vent_heat_w = AIR_K * self.spacing_m / f64::from(lattice.alpha) * lattice.vent_delta;
        Ok(summarize(
            self,
            owners,
            lattice.temperature,
            steps,
            residual,
            converged,
            vent_heat_w,
        ))
    }
}

fn owner_counts(owners: &[usize]) -> Vec<usize> {
    let mut counts = vec![0; 1 + owners.iter().copied().max().unwrap_or(0)];
    for &id in owners {
        counts[id] += 1;
    }
    counts
}

fn coordinates(shape: [usize; 3], i: usize) -> [usize; 3] {
    [
        i % shape[0],
        i / shape[0] % shape[1],
        i / (shape[0] * shape[1]),
    ]
}

fn summarize(
    settings: &Settings,
    owners: &[usize],
    temperature: Vec<f32>,
    steps: u32,
    residual_c: f32,
    converged: bool,
    vent_heat_w: f64,
) -> Field {
    let counts = owner_counts(owners);
    let mut totals = vec![0.; counts.len()];
    let mut maxima = vec![f64::NEG_INFINITY; counts.len()];
    let mut hottest = 0;
    let mut peak = f32::NEG_INFINITY;
    let temperature_c = temperature
        .into_iter()
        .enumerate()
        .map(|(i, t)| {
            let absolute = t + settings.ambient_c as f32;
            let id = owners[i];
            totals[id] += f64::from(absolute);
            maxima[id] = maxima[id].max(f64::from(absolute));
            if absolute > peak {
                hottest = i;
                peak = absolute;
            }
            absolute
        })
        .collect();
    let owners = counts
        .into_iter()
        .enumerate()
        .filter(|&(_, count)| count > 0)
        .map(|(owner, count)| OwnerTemperature {
            owner,
            mean_c: totals[owner] / count as f64,
            max_c: maxima[owner],
        })
        .collect();
    Field {
        shape: settings.shape,
        owners,
        temperature_c,
        hottest_cell: coordinates(settings.shape, hottest),
        steps,
        residual_c,
        converged,
        vent_heat_w,
    }
}

struct Walls {
    air_k: f32,
    conductivity: Vec<f32>,
    film: f32,
    source: Vec<f32>,
    radiation_to: Vec<[usize; 6]>,
    ambient_k: f32,
    spacing_m: f32,
}

impl Walls {
    fn link(&self, a: usize, b: usize) -> f32 {
        let (a, b) = (self.conductivity[a], self.conductivity[b]);
        2. * a * b / (a + b)
    }

    fn exterior(&self, owner: usize) -> f32 {
        self.film / (1. + self.film / (2. * self.conductivity[owner]))
    }
}

#[derive(Clone, Copy, Default)]
struct Populations {
    flow: [f32; Q],
    heat: [f32; QT],
}

struct Lattice<'a> {
    shape: [usize; 3],
    owners: &'a [usize],
    neighbors: Vec<[usize; Q]>,
    boundary: Boundary,
    population: Vec<Populations>,
    next: Vec<Populations>,
    vent_by_chunk: Vec<f64>,
    temperature: Vec<f32>,
    next_temperature: Vec<f32>,
    alpha: f32,
    flow_even: f32,
    flow_odd: f32,
    heat_even: f32,
    heat_odd: f32,
    buoyancy: f32,
    vent_delta: f64,
}

fn opposite(direction: usize) -> usize {
    // Directions 1/2, 3/4, ... are opposite.
    if direction % 2 == 1 {
        direction + 1
    } else {
        direction - 1
    }
}

impl<'a> Lattice<'a> {
    fn new(
        shape: [usize; 3],
        owners: &'a [usize],
        nu: f32,
        alpha: f32,
        buoyancy: f32,
        boundary: Boundary,
    ) -> Self {
        let neighbors = (0..owners.len())
            .map(|i| {
                let point = coordinates(shape, i);
                C.map(|dir| {
                    let mut next = [0; 3];
                    for axis in 0..3 {
                        let coord = point[axis] as isize + dir[axis];
                        if axis == 1 && matches!(boundary, Boundary::Cavity) {
                            next[axis] = coord.rem_euclid(shape[axis] as isize) as usize;
                        } else if !(0..shape[axis] as isize).contains(&coord) {
                            return OUTSIDE;
                        } else {
                            next[axis] = coord as usize;
                        }
                    }
                    index(shape, next[0], next[1], next[2])
                })
            })
            .collect();
        let cells = owners.len();
        let viscosity_offset = 3. * nu;
        let diffusivity_offset = 4. * alpha;
        Self {
            shape,
            owners,
            neighbors,
            boundary,
            population: vec![Populations::default(); cells],
            next: vec![Populations::default(); cells],
            vent_by_chunk: vec![0.; cells.div_ceil(CELLS_PER_TASK)],
            temperature: vec![0.; cells],
            next_temperature: vec![0.; cells],
            alpha,
            flow_even: 1. / (0.5 + viscosity_offset),
            flow_odd: 1. / (0.5 + (3. / 16.) / viscosity_offset),
            heat_even: 1. / (0.5 + (3. / 16.) / diffusivity_offset),
            heat_odd: 1. / (0.5 + diffusivity_offset),
            buoyancy,
            vent_delta: 0.,
        }
    }

    // One normal ray per exposed face. A pair sees the same equal-area
    // voxel face from either end, so exchange conserves power exactly.
    fn radiation_partners(&self) -> Vec<[usize; 6]> {
        self.owners
            .iter()
            .enumerate()
            .map(|(i, &owner)| {
                let mut partners = [OUTSIDE; 6];
                if owner != 0 {
                    for (axis_face, partner) in partners.iter_mut().enumerate() {
                        let direction = axis_face + 1;
                        let mut cell = self.neighbors[i][direction];
                        if cell != OUTSIDE && self.owners[cell] == 0 {
                            while cell != OUTSIDE && self.owners[cell] == 0 {
                                cell = self.neighbors[cell][direction];
                            }
                            *partner = cell;
                        }
                    }
                }
                partners
            })
            .collect()
    }

    fn advance(&mut self, walls: Option<&Walls>) -> Result<(), ([usize; 3], &'static str)> {
        let shape = self.shape;
        let owners = self.owners;
        let neighbors = &self.neighbors;
        let temperature = &self.temperature;
        let boundary = self.boundary;
        let (alpha, buoyancy) = (self.alpha, self.buoyancy);
        let (flow_even, flow_odd) = (self.flow_even, self.flow_odd);
        let (heat_even, heat_odd) = (self.heat_even, self.heat_odd);

        // Collide locally, then pull each incoming population into its own cell.
        let collide = |chunk: usize,
                       cells: &mut [Populations],
                       next_temperature: &mut [f32],
                       vent_delta: &mut f64| {
            *vent_delta = 0.;
            for (local, (cell, next_t)) in cells.iter_mut().zip(next_temperature).enumerate() {
                let i = chunk * CELLS_PER_TASK + local;
                let owner = owners[i];
                let adjacent_cells = &neighbors[i];
                let t = temperature[i];
                if owner != 0 {
                    let walls = walls.expect("enclosure solids require wall properties");
                    let mut flux = walls.source[i];
                    let mut conductance = 0.;
                    for &neighbor in &adjacent_cells[1..QT] {
                        let (k, adjacent) = if neighbor == OUTSIDE {
                            (walls.exterior(owner), 0.)
                        } else {
                            (walls.link(owner, owners[neighbor]), temperature[neighbor])
                        };
                        flux += k * (adjacent - t);
                        conductance += k;
                    }
                    for &partner in &walls.radiation_to[i] {
                        if partner != OUTSIDE {
                            let adjacent = temperature[partner];
                            let own_k = t + walls.ambient_k;
                            let other_k = adjacent + walls.ambient_k;
                            let k = GRAY_PAIR_EMISSIVITY
                                * STEFAN_BOLTZMANN
                                * (own_k + other_k)
                                * (own_k * own_k + other_k * other_k)
                                * walls.spacing_m;
                            flux += k * (adjacent - t);
                            conductance += k;
                        }
                    }
                    // Relax the solid conduction equation toward steady state.
                    *next_t = t + 0.9 * flux / conductance;
                    if !next_t.is_finite() {
                        return Some((
                            coordinates(shape, i),
                            "Solid temperature became non-finite",
                        ));
                    }
                    continue;
                }

                let force = buoyancy * t;
                let [rho, x, y, z] = moments(&cell.flow);
                let velocity = [x / rho, y / rho, (z + 0.5 * force) / rho];
                let detail = if !t.is_finite()
                    || !rho.is_finite()
                    || velocity.iter().any(|v| !v.is_finite())
                {
                    Some("Air temperature, density or velocity became non-finite")
                } else if !(0.9..=1.1).contains(&rho) {
                    Some("Air density deviated by more than 10%")
                } else if velocity.iter().any(|u| u.abs() > 0.25) {
                    Some("Air speed exceeded the low-Mach limit")
                } else {
                    None
                };
                if let Some(detail) = detail {
                    return Some((coordinates(shape, i), detail));
                }
                cell.flow = collide_flow(cell.flow, rho, velocity, force, flow_even, flow_odd);
                cell.heat = collide_heat(cell.heat, t, velocity, heat_even, heat_odd);
                for direction in 1..QT {
                    let neighbor = adjacent_cells[direction];
                    let post = cell.heat[direction];
                    if neighbor == OUTSIDE {
                        cell.heat[direction] = match boundary {
                            Boundary::Enclosure => {
                                let vent_t = if dot(C[direction], velocity) > 0. {
                                    t
                                } else {
                                    0.
                                };
                                let incoming = 2. * WT[direction] * vent_t - post;
                                *vent_delta += f64::from(post - incoming);
                                incoming
                            }
                            Boundary::Cavity if direction <= 2 => {
                                let wall_t = if direction == 1 { -0.5 } else { 0.5 };
                                2. * WT[direction] * wall_t - post
                            }
                            Boundary::Cavity => post,
                        };
                    } else if owners[neighbor] != 0 {
                        let walls = walls.expect("enclosure solids require wall properties");
                        let flux = alpha * walls.link(0, owners[neighbor]) / walls.air_k
                            * (temperature[neighbor] - t);
                        cell.heat[direction] = post + flux;
                    }
                }
            }
            None
        };

        let parallel = self.vent_by_chunk.len() > 1;
        let failure = if parallel {
            self.population
                .par_chunks_mut(CELLS_PER_TASK)
                .zip(self.next_temperature.par_chunks_mut(CELLS_PER_TASK))
                .zip(&mut self.vent_by_chunk)
                .enumerate()
                .find_map_first(|(i, ((cells, temperatures), vent))| {
                    collide(i, cells, temperatures, vent)
                })
        } else {
            collide(
                0,
                &mut self.population,
                &mut self.next_temperature,
                &mut self.vent_by_chunk[0],
            )
        };
        if let Some(error) = failure {
            return Err(error);
        }

        let population = &self.population;
        let stream = |chunk: usize, cells: &mut [Populations], next_temperature: &mut [f32]| {
            for (local, (cell, next_t)) in cells.iter_mut().zip(next_temperature).enumerate() {
                let i = chunk * CELLS_PER_TASK + local;
                if owners[i] != 0 {
                    continue;
                }
                let own = &population[i];
                cell.flow[0] = own.flow[0];
                cell.heat[0] = own.heat[0];
                for direction in 1..Q {
                    let back = opposite(direction);
                    let source = neighbors[i][back];
                    if source != OUTSIDE && owners[source] == 0 {
                        cell.flow[direction] = population[source].flow[direction];
                        if direction < QT {
                            cell.heat[direction] = population[source].heat[direction];
                        }
                    } else {
                        cell.flow[direction] =
                            if source == OUTSIDE && matches!(boundary, Boundary::Enclosure) {
                                0.
                            } else {
                                own.flow[back]
                            };
                        if direction < QT {
                            cell.heat[direction] = own.heat[back];
                        }
                    }
                }
                *next_t = cell.heat.iter().sum();
                if !next_t.is_finite() {
                    return Some((coordinates(shape, i), "Air temperature became non-finite"));
                }
            }
            None
        };
        let failure = if parallel {
            self.next
                .par_chunks_mut(CELLS_PER_TASK)
                .zip(self.next_temperature.par_chunks_mut(CELLS_PER_TASK))
                .enumerate()
                .find_map_first(|(i, (cells, temperatures))| stream(i, cells, temperatures))
        } else {
            stream(0, &mut self.next, &mut self.next_temperature)
        };
        if let Some(error) = failure {
            return Err(error);
        }
        self.vent_delta = self.vent_by_chunk.iter().sum();
        std::mem::swap(&mut self.population, &mut self.next);
        std::mem::swap(&mut self.temperature, &mut self.next_temperature);
        Ok(())
    }
}

fn dot([x, y, z]: [isize; 3], [u, v, w]: [f32; 3]) -> f32 {
    x as f32 * u + y as f32 * v + z as f32 * w
}

fn moments(f: &[f32; Q]) -> [f32; 4] {
    let x = (f[1] - f[2]) + (f[7] - f[8]) + (f[9] - f[10]) + (f[11] - f[12]) + (f[13] - f[14]);
    let y = (f[3] - f[4]) + (f[7] - f[8]) - (f[9] - f[10]) + (f[15] - f[16]) + (f[17] - f[18]);
    let z = (f[5] - f[6]) + (f[11] - f[12]) - (f[13] - f[14]) + (f[15] - f[16]) - (f[17] - f[18]);
    [1. + f.iter().sum::<f32>(), x, y, z]
}

fn collide_flow(
    mut f: [f32; Q],
    rho: f32,
    velocity: [f32; 3],
    force: f32,
    even: f32,
    odd: f32,
) -> [f32; Q] {
    let speed_sq = velocity.iter().map(|u| u * u).sum::<f32>();
    let base = rho - 1. - 1.5 * rho * speed_sq;
    let force_even = (1. - 0.5 * even) * force;
    let force_odd = (1. - 0.5 * odd) * force;
    f[0] += even * (W[0] * base - f[0]) - 3. * W[0] * velocity[2] * force_even;
    for direction in (1..Q).step_by(2) {
        let back = direction + 1;
        let speed = dot(C[direction], velocity);
        let vertical = C[direction][2] as f32;
        let symmetric = 0.5 * (f[direction] + f[back]);
        let antisymmetric = 0.5 * (f[direction] - f[back]);
        let average = even * (W[direction] * (base + 4.5 * rho * speed * speed) - symmetric)
            + W[direction] * (9. * speed * vertical - 3. * velocity[2]) * force_even;
        let difference = odd * (3. * W[direction] * rho * speed - antisymmetric)
            + 3. * W[direction] * vertical * force_odd;
        f[direction] += average + difference;
        f[back] += average - difference;
    }
    f
}

fn collide_heat(mut g: [f32; QT], t: f32, velocity: [f32; 3], even: f32, odd: f32) -> [f32; QT] {
    g[0] += even * (WT[0] * t - g[0]);
    for (axis, &speed) in velocity.iter().enumerate() {
        let direction = 2 * axis + 1;
        let back = direction + 1;
        let symmetric = 0.5 * (g[direction] + g[back]);
        let antisymmetric = 0.5 * (g[direction] - g[back]);
        let average = even * (WT[direction] * t - symmetric);
        let difference = odd * (4. * WT[direction] * t * speed - antisymmetric);
        g[direction] += average + difference;
        g[back] += average - difference;
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "prints solver timing"]
    fn benchmark_heat_field() {
        check_enclosure(2, 96.6752, true);
    }

    #[test]
    fn vented_heat_field_is_identical_across_worker_counts() {
        let (settings, owners, _) = enclosure_case(2, true);
        let settings = Settings {
            steps: 500,
            ..settings
        };
        let solve = |workers| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap()
                .install(|| {
                    settings
                        .run(
                            &owners,
                            &[0., 0., 1.],
                            &AtomicBool::new(false),
                            &AtomicU32::new(0),
                        )
                        .unwrap()
                })
        };
        let one = solve(1);
        let four = solve(4);
        assert_eq!(one.temperature_c, four.temperature_c);
        assert_eq!(one.hottest_cell, four.hottest_cell);
        assert_eq!(one.residual_c, four.residual_c);
        assert_eq!(one.vent_heat_w, four.vent_heat_w);
        assert!(one.vent_heat_w > 0.);
    }

    #[test]
    fn closed_pla_enclosure() {
        let closed = check_enclosure(2, 96.6752, false);
        let vented = check_enclosure(2, 96.6752, true);
        assert!(vented.owners[0].mean_c < closed.owners[0].mean_c - 0.2);
        assert!(vented.owners[2].max_c < closed.owners[2].max_c);
    }

    #[test]
    #[ignore = "full 1 mm verification grid"]
    fn closed_pla_enclosure_one_mm() {
        check_enclosure(1, 103.3594, false);
    }

    fn enclosure_case(mm: usize, vented: bool) -> (Settings, Vec<usize>, [usize; 3]) {
        let shape = [60 / mm, 40 / mm, 30 / mm];
        let [nx, ny, nz] = shape;
        let wall = 2 / mm;
        let width = 15_usize.div_ceil(mm);
        let height = 5_usize.div_ceil(mm);
        let origin = [(nx - width) / 2, (ny - width) / 2, (nz - height) / 2];
        let mut owners = vec![0; shape.iter().product()];
        for (i, owner) in owners.iter_mut().enumerate() {
            let [x, y, z] = coordinates(shape, i);
            if [x, y, z]
                .into_iter()
                .zip(shape)
                .any(|(c, n)| c < wall || c >= n - wall)
            {
                *owner = 1;
            } else if [x, y, z]
                .into_iter()
                .zip(origin)
                .zip([width, width, height])
                .all(|((c, low), size)| (low..low + size).contains(&c))
            {
                *owner = 2;
            }
        }
        if vented {
            for x in nx / 2 - 3..nx / 2 + 3 {
                for z in 1..5 {
                    owners[index(shape, x, 0, z)] = 0;
                }
                for z in nz - 5..nz - 1 {
                    owners[index(shape, x, ny - 1, z)] = 0;
                }
            }
        }
        let settings = Settings {
            shape,
            ambient_c: 30.,
            spacing_m: mm as f64 * 0.001,
            wall_conductivity_w_m_k: PLA_W_M_K,
            steps: MAX_STEPS,
        };
        (settings, owners, origin)
    }

    fn check_enclosure(mm: usize, reference_c: f64, vented: bool) -> Field {
        let (settings, owners, origin) = enclosure_case(mm, vented);
        let shape @ [nx, ny, _] = settings.shape;
        let wall = 2 / mm;
        let height = 5_usize.div_ceil(mm);
        let start = std::time::Instant::now();
        let field = settings
            .run(
                &owners,
                &[0., 0., 1.],
                &AtomicBool::new(false),
                &AtomicU32::new(0),
            )
            .unwrap();
        let above = field.temperature_c[index(shape, nx / 2, ny / 2, origin[2] + height + wall)];
        let below = field.temperature_c[index(shape, nx / 2, ny / 2, origin[2] - wall - 1)];
        let peak = field
            .owners
            .iter()
            .find(|row| row.owner == 2)
            .unwrap()
            .max_c;
        let rise_error = ((peak - 30.) / (reference_c - 30.) - 1.).abs();
        eprintln!(
            "Peak vs quick estimate: {peak:.2} vs {reference_c:.2} °C, rise error {:.2}%",
            rise_error * 100.
        );
        if !vented {
            assert!(rise_error < 0.30);
        }
        eprintln!(
            "owners={:?} hot={:?} above={above} below={below} steps={} drift={} time={:?}",
            field.owners,
            field.hottest_cell,
            field.steps,
            field.residual_c,
            start.elapsed()
        );
        assert!(field.converged, "closed enclosure did not settle");
        assert!(above > below, "hot plume should rise");
        assert_eq!(
            owners[index(
                shape,
                field.hottest_cell[0],
                field.hottest_cell[1],
                field.hottest_cell[2]
            )],
            2
        );
        let boundary_loss: f64 = owners
            .iter()
            .enumerate()
            .filter(|&(_, &owner)| owner == 1)
            .map(|(i, _)| {
                let faces = coordinates(shape, i)
                    .iter()
                    .zip(shape)
                    .filter(|&(&v, n)| v == 0 || v == n - 1)
                    .count();
                let effective_h = 1. / (1. / FILM_H + settings.spacing_m / (2. * PLA_W_M_K));
                faces as f64
                    * settings.spacing_m.powi(2)
                    * effective_h
                    * (f64::from(field.temperature_c[i]) - 30.)
            })
            .sum();
        eprintln!(
            "Exterior heat loss = {boundary_loss:.5} W, vent heat = {:.5} W",
            field.vent_heat_w
        );
        assert!((boundary_loss + field.vent_heat_w - 1.).abs() < 0.02);
        if vented {
            assert!(field.vent_heat_w > 0.02, "vents should remove heat");
        } else {
            assert!((boundary_loss - 1.).abs() < 0.02);
        }
        field
    }

    #[test]
    fn a_conductive_pcb_spreads_heat_from_a_touching_component() {
        let shape = [22, 16, 14];
        let mut owners = vec![0; shape.iter().product()];
        for (i, owner) in owners.iter_mut().enumerate() {
            let [x, y, z] = coordinates(shape, i);
            if [x, y, z]
                .into_iter()
                .zip(shape)
                .any(|(p, n)| p == 0 || p == n - 1)
            {
                *owner = 1;
            } else if z == 6 && (4..18).contains(&x) && (4..12).contains(&y) {
                *owner = 2;
            } else if (7..9).contains(&z) && (10..13).contains(&x) && (7..10).contains(&y) {
                *owner = 3;
            }
        }
        let settings = Settings {
            shape,
            ambient_c: 30.,
            spacing_m: 0.002,
            wall_conductivity_w_m_k: PLA_W_M_K,
            steps: MAX_STEPS,
        };
        let solve = |k| {
            settings
                .run_with_materials(
                    &owners,
                    &[0., 0., 0., 0.12],
                    &[None, None, Some(k)],
                    &AtomicBool::new(false),
                    &AtomicU32::new(0),
                )
                .unwrap()
        };
        let insulating = solve(0.01);
        let fr4 = solve(FR4_W_M_K);
        assert!(insulating.converged && fr4.converged);
        let remote = index(shape, 7, 8, 6);
        eprintln!(
            "PCB 8 mm from source: {:.2} °C vs {:.2} °C, chip peak {:.2} °C vs {:.2} °C",
            fr4.temperature_c[remote],
            insulating.temperature_c[remote],
            fr4.owners[3].max_c,
            insulating.owners[3].max_c
        );
        assert!(fr4.temperature_c[remote] > insulating.temperature_c[remote] + 0.5);
        assert!(fr4.owners[3].max_c + 0.5 < insulating.owners[3].max_c);
    }

    #[test]
    fn de_vahl_davis_cavity() {
        let n = 40;
        for (rayleigh, nu, reference) in
            [(1e3, 0.06, 1.118), (1e4, 0.04, 2.243), (1e5, 0.023, 4.519)]
        {
            let alpha = nu / PRANDTL as f32;
            let shape = [n, 1, n];
            let owners = vec![0; n * n];
            let mut grid = Lattice::new(
                shape,
                &owners,
                nu,
                alpha,
                rayleigh * nu * alpha / (n as f32).powi(3),
                Boundary::Cavity,
            );
            for (i, t) in grid.temperature.iter_mut().enumerate() {
                *t = 0.5 - (i % n) as f32 / n as f32 - 0.5 / n as f32;
                grid.population[i].heat = WT.map(|w| w * *t);
            }
            let mut previous_nu = 0.;
            let mut nusselt = 0.;
            let mut steps = 0;
            for step in 1..=36_000 {
                grid.advance(None).unwrap();
                if step % 1000 == 0 {
                    nusselt = (0..n)
                        .map(|row| {
                            let left = grid.temperature[row * n];
                            let next = grid.temperature[row * n + 1];
                            // Second-order one-sided face derivative using cell centres.
                            (8. / 3.) * 0.5 - 3. * left + (1. / 3.) * next
                        })
                        .sum::<f32>();
                    steps = step;
                    if step >= 5000 && (nusselt - previous_nu).abs() < 0.0005 {
                        break;
                    }
                    previous_nu = nusselt;
                }
            }
            eprintln!("Ra={rayleigh:.0} Nu={nusselt:.5} reference={reference:.3} steps={steps}");
            assert!(steps < 36_000, "cavity did not converge");
            assert!((nusselt / reference - 1.).abs() < 0.05);
        }
    }
}
