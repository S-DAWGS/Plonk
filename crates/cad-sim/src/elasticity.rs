//! Three-dimensional, small-strain finite elements on cuboids and voxelized solids.
//! Inputs use mm, N and MPa. Each hexahedral cell is split into six P1 tetrahedra.

mod printed;
mod solid;
pub use printed::{Filament, PrintFailure, PrintSettings};
pub use solid::{tipping_angle_deg, Material, Orthotropic, Probe, SolidResult, SolidStudy, SurfaceTriangle};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// End deflection of a rectangular cantilever under a point load at its tip.
/// Dimensions are in mm, force in N, and Young's modulus in MPa (N/mm²).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cantilever {
    pub span_mm: f64,
    pub load_n: f64,
    pub width_mm: f64,
    pub thickness_mm: f64,
    pub young_mpa: f64,
}

impl Cantilever {
    /// Euler–Bernoulli result δ = P L³ / (3 E I), with I = b h³ / 12.
    pub fn tip_deflection_mm(self) -> Result<f64, &'static str> {
        if ![
            self.span_mm,
            self.load_n,
            self.width_mm,
            self.thickness_mm,
            self.young_mpa,
        ]
        .into_iter()
        .all(|value| value.is_finite() && value > 0.)
        {
            return Err("Span, load, section dimensions and modulus must be positive finite values.");
        }
        let deflection = 4. * self.load_n * self.span_mm.powi(3)
            / (self.young_mpa * self.width_mm * self.thickness_mm.powi(3));
        if deflection.is_finite() {
            Ok(deflection)
        } else {
            Err("The deflection is outside the calculation's numeric range.")
        }
    }
}

#[cfg(test)]
mod cantilever_tests {
    use super::Cantilever;

    #[test]
    fn rectangular_cantilever_matches_standard_beam_formula() {
        let beam = Cantilever {
            span_mm: 100.,
            load_n: 10.,
            width_mm: 10.,
            thickness_mm: 10.,
            young_mpa: 2000.,
        };
        // I = b h³ / 12 = 833.333 mm⁴; δ = P L³ / (3 E I) = 2 mm.
        assert!((beam.tip_deflection_mm().unwrap() - 2.).abs() < 1e-12);
    }

    #[test]
    fn cantilever_rejects_invalid_dimensions_and_properties() {
        let beam = Cantilever {
            span_mm: 100.,
            load_n: 10.,
            width_mm: 10.,
            thickness_mm: 10.,
            young_mpa: 2000.,
        };
        for invalid in [
            Cantilever { span_mm: 0., ..beam },
            Cantilever { load_n: -1., ..beam },
            Cantilever { width_mm: f64::NAN, ..beam },
            Cantilever { thickness_mm: f64::INFINITY, ..beam },
            Cantilever { young_mpa: 0., ..beam },
            Cantilever { span_mm: f64::MAX, ..beam },
        ] {
            assert!(invalid.tip_deflection_mm().is_err());
        }
    }
}

/// Effective-length factor for the ideal Euler column end conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnEndCondition {
    PinnedPinned,
    FixedPinned,
    FixedFixed,
    FixedFree,
}

impl ColumnEndCondition {
    fn effective_length_factor(self) -> f64 {
        match self {
            Self::PinnedPinned => 1.0,
            Self::FixedPinned => 0.699,
            Self::FixedFixed => 0.5,
            Self::FixedFree => 2.0,
        }
    }
}

/// Ideal Euler load for a circular column, using mm, MPa and N.
/// Returns `None` when dimensions or modulus are non-positive or non-finite.
pub fn euler_buckling_load_n(length_mm: f64, diameter_mm: f64, young_mpa: f64, ends: ColumnEndCondition) -> Option<f64> {
    if !length_mm.is_finite() || length_mm <= 0.0
        || !diameter_mm.is_finite() || diameter_mm <= 0.0
        || !young_mpa.is_finite() || young_mpa <= 0.0
    {
        return None;
    }
    let second_moment_mm4 = std::f64::consts::PI * diameter_mm.powi(4) / 64.0;
    let effective_length_mm = ends.effective_length_factor() * length_mm;
    let load = std::f64::consts::PI.powi(2) * young_mpa * second_moment_mm4 / effective_length_mm.powi(2);
    load.is_finite().then_some(load)
}

#[cfg(test)]
mod buckling_tests {
    use super::{euler_buckling_load_n, ColumnEndCondition as Ends};

    #[test]
    fn matches_pinned_and_fixed_reference_cases() {
        let pinned = euler_buckling_load_n(100.0, 10.0, 200_000.0, Ends::PinnedPinned).unwrap();
        let fixed = euler_buckling_load_n(100.0, 10.0, 200_000.0, Ends::FixedFixed).unwrap();
        let reference = std::f64::consts::PI.powi(2) * 200_000.0
            * std::f64::consts::PI * 10_f64.powi(4) / 64.0 / 100_f64.powi(2);
        assert!((pinned - reference).abs() / reference < 1e-12);
        assert!((fixed / pinned - 4.0).abs() < 1e-12);
    }

    #[test]
    fn load_scales_with_inverse_square_length() {
        let short = euler_buckling_load_n(50.0, 5.0, 3000.0, Ends::PinnedPinned).unwrap();
        let long = euler_buckling_load_n(100.0, 5.0, 3000.0, Ends::PinnedPinned).unwrap();
        assert!((short / long - 4.0).abs() < 1e-12);
    }

    #[test]
    fn rejects_non_positive_and_non_finite_inputs() {
        for input in [
            (0.0, 5.0, 3000.0), (-1.0, 5.0, 3000.0),
            (10.0, 0.0, 3000.0), (10.0, 5.0, 0.0),
            (f64::NAN, 5.0, 3000.0), (10.0, f64::INFINITY, 3000.0),
            (10.0, 5.0, f64::NEG_INFINITY),
            (f64::MIN_POSITIVE, f64::MAX, f64::MAX),
        ] {
            assert!(euler_buckling_load_n(input.0, input.1, input.2, Ends::PinnedPinned).is_none());
        }
    }
}

/// First bending frequency of a uniform rectangular cantilever with a tip mass.
/// Dimensions are in mm, Young's modulus in MPa, density in kg/m³, and tip mass in g.
/// The estimate uses the static cantilever shape as a Rayleigh mode, with 0.236
/// of the beam mass as its effective first-mode mass.
/// Maximum number of candidate thicknesses in a quick beam comparison.
pub const MAX_BEAM_CANDIDATES: usize = 8;

/// Centre deflection for a simply supported rectangular beam under a point load.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeamEstimate {
    pub thickness_mm: f64,
    pub deflection_mm: f64,
}

/// Compare a bounded set of rectangular beam thicknesses using Euler-Bernoulli theory.
/// Dimensions are in mm, force in N and Young's modulus in MPa.
pub fn beam_comparison(
    span_mm: f64,
    width_mm: f64,
    force_n: f64,
    young_mpa: f64,
    thicknesses_mm: &[f64],
) -> Result<Vec<BeamEstimate>, &'static str> {
    if thicknesses_mm.is_empty() || thicknesses_mm.len() > MAX_BEAM_CANDIDATES {
        return Err("Choose between 1 and 8 beam thicknesses.");
    }
    if [span_mm, width_mm, force_n, young_mpa]
        .into_iter()
        .chain(thicknesses_mm.iter().copied())
        .any(|value| !value.is_finite() || value <= 0.)
    {
        return Err("Beam dimensions, load and modulus must be positive finite values.");
    }
    if [span_mm, width_mm]
        .into_iter()
        .chain(thicknesses_mm.iter().copied())
        .any(|value| value > 10_000.)
        || force_n > 1_000_000.
        || young_mpa > 1_000_000_000.
    {
        return Err("Beam inputs exceed the supported comparison range.");
    }
    let estimates = thicknesses_mm
        .iter()
        .copied()
        .map(|thickness_mm| BeamEstimate {
            thickness_mm,
            // I = width * thickness^3 / 12 and δ = P L^3 / (48 E I).
            deflection_mm: force_n * span_mm.powi(3)
                / (4. * young_mpa * width_mm * thickness_mm.powi(3)),
        })
        .collect::<Vec<_>>();
    if estimates.iter().any(|estimate| !estimate.deflection_mm.is_finite()) {
        return Err("These beam inputs produce an out-of-range estimate.");
    }
    Ok(estimates)
}

pub fn rectangular_cantilever_frequency_hz(
    length_mm: f64,
    width_mm: f64,
    thickness_mm: f64,
    young_mpa: f64,
    density_kg_m3: f64,
    tip_mass_g: f64,
) -> Result<f64, &'static str> {
    let inputs = [length_mm, width_mm, thickness_mm, young_mpa, density_kg_m3, tip_mass_g];
    if !inputs.into_iter().all(f64::is_finite)
        || length_mm <= 0.
        || width_mm <= 0.
        || thickness_mm <= 0.
        || young_mpa <= 0.
        || density_kg_m3 <= 0.
        || tip_mass_g < 0.
    {
        return Err("Use positive dimensions, modulus and density, and a non-negative tip mass.");
    }
    let (length, width, thickness) = (length_mm * 1e-3, width_mm * 1e-3, thickness_mm * 1e-3);
    let young_pa = young_mpa * 1e6;
    let area = width * thickness;
    let second_moment = width * thickness.powi(3) / 12.;
    let stiffness = 3. * young_pa * second_moment / length.powi(3);
    let effective_mass = tip_mass_g * 1e-3 + 0.236 * density_kg_m3 * area * length;
    let frequency = (stiffness / effective_mass).sqrt() / (2. * std::f64::consts::PI);
    if frequency.is_finite() {
        Ok(frequency)
    } else {
        Err("The frequency estimate is outside the supported numeric range.")
    }
}

type Vec3 = [f64; 3];
type Strain = [f64; 6];
type Stiffness = [[f64; 12]; 12];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// Normal displacement restrained on each of the three minimum-coordinate faces.
    Symmetry,
    /// All three displacement components restrained on the minimum-X face.
    Clamp,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tension {
    pub size_mm: Vec3,
    pub force_n: f64,
    pub young_mpa: f64,
    pub poisson: f64,
    pub support: Support,
    pub subdivisions: usize,
}

#[derive(Clone, Debug)]
pub struct Band {
    pub peak_von_mises_mpa: f64,
}

#[derive(Clone, Debug)]
pub struct TensionResult {
    pub end_mean_mm: f64,
    pub nominal_mpa: f64,
    pub reaction_n: f64,
    pub relative_residual: f64,
    pub iterations: usize,
    pub tetrahedra: usize,
    pub bands: Vec<Band>,
}

struct TetRule {
    corners: [[usize; 3]; 4],
    strains: [Strain; 12],
    stiffness: Stiffness,
}

const PERMUTATIONS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

fn dot<const N: usize>(a: [f64; N], b: [f64; N]) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn stress(strain: Strain, lambda: f64, mu: f64) -> Strain {
    let hydrostatic = lambda * (strain[0] + strain[1] + strain[2]);
    [
        hydrostatic + 2. * mu * strain[0],
        hydrostatic + 2. * mu * strain[1],
        hydrostatic + 2. * mu * strain[2],
        mu * strain[3],
        mu * strain[4],
        mu * strain[5],
    ]
}

fn mises([xx, yy, zz, xy, yz, zx]: Strain) -> f64 {
    (0.5 * ((xx - yy).powi(2) + (yy - zz).powi(2) + (zz - xx).powi(2))
        + 3. * (xy.powi(2) + yz.powi(2) + zx.powi(2)))
    .sqrt()
}

fn rule(permutation: [usize; 3], step: Vec3, constitutive: impl Fn(Strain) -> Strain) -> TetRule {
    let mut corners = [[0; 3]; 4];
    for (i, axis) in permutation.into_iter().enumerate() {
        corners[i + 1] = corners[i];
        corners[i + 1][axis] = 1;
    }
    let [_, a, b, c] = corners.map(|p| std::array::from_fn(|i| p[i] as f64 * step[i]));
    let determinant = dot(a, cross(b, c));
    let [g1, g2, g3] = [cross(b, c), cross(c, a), cross(a, b)].map(|g| g.map(|x| x / determinant));
    let g0 = std::array::from_fn(|i| -g1[i] - g2[i] - g3[i]);
    let gradients = [g0, g1, g2, g3];
    // Voigt ordering xx, yy, zz, xy, yz, zx, with engineering shear strains.
    let strains = std::array::from_fn(|i| {
        let [x, y, z] = gradients[i / 3];
        match i % 3 {
            0 => [x, 0., 0., y, 0., z],
            1 => [0., y, 0., x, z, 0.],
            _ => [0., 0., z, 0., y, x],
        }
    });
    let stresses = strains.map(constitutive);
    let volume = determinant.abs() / 6.;
    let stiffness =
        std::array::from_fn(|i| std::array::from_fn(|j| volume * dot(strains[i], stresses[j])));
    TetRule {
        corners,
        strains,
        stiffness,
    }
}

/// A stiffness matrix in compressed rows: row `i` holds `columns[starts[i]..starts[i + 1]]`
/// and the values at the same positions, in increasing column order. One flat
/// allocation instead of a vector per row, and 4-byte column numbers, so the
/// conjugate-gradient loop streams through less memory.
struct Sparse {
    starts: Vec<usize>,
    columns: Vec<u32>,
    values: Vec<f64>,
}

impl Sparse {
    fn from_rows(rows: Vec<BTreeMap<usize, f64>>) -> Self {
        let entries = rows.iter().map(BTreeMap::len).sum();
        let mut starts = Vec::with_capacity(rows.len() + 1);
        let mut columns = Vec::with_capacity(entries);
        let mut values = Vec::with_capacity(entries);
        starts.push(0);
        for row in rows {
            for (column, value) in row {
                columns.push(u32::try_from(column).expect("fewer than 2^32 unknowns"));
                values.push(value);
            }
            starts.push(columns.len());
        }
        Self {
            starts,
            columns,
            values,
        }
    }

    fn rows(&self) -> usize {
        self.starts.len() - 1
    }

    fn row(&self, i: usize) -> (&[u32], &[f64]) {
        let range = self.starts[i]..self.starts[i + 1];
        (&self.columns[range.clone()], &self.values[range])
    }

    fn diagonal(&self, i: usize) -> f64 {
        let (columns, values) = self.row(i);
        columns
            .iter()
            .position(|&j| j as usize == i)
            .map_or(0., |k| values[k])
    }
}

/// Rows run in parallel; each row's sum keeps its column order, so the result
/// is bit-for-bit the same as a single-threaded product.
fn multiply(matrix: &Sparse, x: &[f64], out: &mut [f64]) {
    use rayon::prelude::*;
    const ROWS_PER_TASK: usize = 2048;
    out[..matrix.rows()]
        .par_chunks_mut(ROWS_PER_TASK)
        .enumerate()
        .for_each(|(chunk, out)| {
            for (k, output) in out.iter_mut().enumerate() {
                let (columns, values) = matrix.row(chunk * ROWS_PER_TASK + k);
                *output = columns
                    .iter()
                    .zip(values)
                    .map(|(&column, &value)| value * x[column as usize])
                    .sum();
            }
        });
}

fn inner(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// Error text when a solve is stopped through its cancel flag.
pub const CANCELLED: &str = "Cancelled";

fn solve(
    matrix: &Sparse,
    load: &[f64],
    fixed: &[bool],
) -> Result<(Vec<f64>, usize, f64), &'static str> {
    solve_with(matrix, load, fixed, &AtomicBool::new(false), &AtomicU32::new(0))
}

/// Same solve, stopping early when `cancel` is set. `progress` rises from 0 to
/// 1000 (per mille) as the residual falls towards its target.
fn solve_with(
    matrix: &Sparse,
    load: &[f64],
    fixed: &[bool],
    cancel: &AtomicBool,
    progress: &AtomicU32,
) -> Result<(Vec<f64>, usize, f64), &'static str> {
    // Jacobi-preconditioned conjugate gradients on the free displacement components.
    let diagonal: Vec<_> = (0..matrix.rows()).map(|i| matrix.diagonal(i)).collect();
    if diagonal.iter().any(|x| !x.is_finite() || *x <= 0.) {
        return Err("The stiffness matrix has an invalid diagonal.");
    }
    let mut displacement = vec![0.; load.len()];
    let mut residual = load.to_vec();
    let precondition = |r: &[f64], z: &mut [f64]| {
        for (((z, &r), &d), &fixed) in z.iter_mut().zip(r).zip(&diagonal).zip(fixed) {
            *z = if fixed { 0. } else { r / d };
        }
    };
    let mut direction = vec![0.; load.len()];
    precondition(&residual, &mut direction);
    let mut z = vec![0.; load.len()];
    let mut product = vec![0.; load.len()];
    let load_norm = inner(load, load).sqrt();
    let mut rr = inner(&residual, &direction);
    for iteration in 1..=6000 {
        if iteration % 8 == 1 {
            if cancel.load(Relaxed) {
                return Err(CANCELLED);
            }
            // Residual 1 down to 1e-10 maps onto 0 to 1000.
            let ratio = (inner(&residual, &residual).sqrt() / load_norm).max(1e-10);
            progress.fetch_max(((-ratio.log10() / 10.).clamp(0., 0.99) * 1000.) as u32, Relaxed);
        }
        multiply(matrix, &direction, &mut product);
        for (entry, &fixed) in product.iter_mut().zip(fixed) {
            if fixed {
                *entry = 0.;
            }
        }
        let denominator = inner(&direction, &product);
        if denominator <= 0. || !denominator.is_finite() {
            return Err("The displacement solve lost positive definiteness.");
        }
        let step = rr / denominator;
        for i in 0..load.len() {
            displacement[i] += step * direction[i];
            residual[i] -= step * product[i];
        }
        if inner(&residual, &residual).sqrt() <= load_norm * 1e-10 {
            // Recompute the residual from K u to catch drift in the iteration.
            multiply(matrix, &displacement, &mut product);
            let relative = product
                .iter()
                .zip(load)
                .zip(fixed)
                .filter(|(_, fixed)| !**fixed)
                .map(|((ku, f), _)| (ku - f).powi(2))
                .sum::<f64>()
                .sqrt()
                / load_norm;
            if !relative.is_finite() || relative > 1e-8 {
                return Err("The recomputed force residual is too large.");
            }
            return Ok((displacement, iteration, relative));
        }
        precondition(&residual, &mut z);
        let next = inner(&residual, &z);
        for (d, &z) in direction.iter_mut().zip(&z) {
            *d = z + (next / rr) * *d;
        }
        rr = next;
    }
    Err("The displacement solve did not converge. Try a coarser grid or check the supports and material.")
}

impl Tension {
    pub fn run(self) -> Result<TensionResult, &'static str> {
        if !self.size_mm.into_iter().all(|x| x.is_finite() && x > 0.)
            || !self.force_n.is_finite()
            || self.force_n <= 0.
            || !self.young_mpa.is_finite()
            || self.young_mpa <= 0.
            || self.poisson <= -1.
            || self.poisson >= 0.49
            || !self.poisson.is_finite()
            || !(1..=8).contains(&self.subdivisions)
        {
            return Err("Use positive dimensions, force and modulus, Poisson ratio between −1 and 0.49, and 1–8 subdivisions.");
        }
        let n = self.subdivisions;
        let width = n + 1;
        let node = |[i, j, k]: [usize; 3]| (i * width + j) * width + k;
        let dof_count = 3 * width.pow(3);
        let h = self.size_mm.map(|x| x / n as f64);
        let mu = self.young_mpa / (2. * (1. + self.poisson));
        let lambda =
            self.poisson * self.young_mpa / ((1. + self.poisson) * (1. - 2. * self.poisson));
        let rules = PERMUTATIONS.map(|p| rule(p, h, |strain| stress(strain, lambda, mu)));
        let cells =
            || (0..n).flat_map(|i| (0..n).flat_map(move |j| (0..n).map(move |k| [i, j, k])));
        let dofs = |base: [usize; 3], rule: &TetRule| -> [usize; 12] {
            let nodes = rule
                .corners
                .map(|corner| node(std::array::from_fn(|i| base[i] + corner[i])));
            std::array::from_fn(|i| 3 * nodes[i / 3] + i % 3)
        };
        let mut matrix = vec![BTreeMap::new(); dof_count];
        for cell in cells() {
            for rule in &rules {
                let dofs = dofs(cell, rule);
                for (i, &row) in dofs.iter().enumerate() {
                    for (j, &column) in dofs.iter().enumerate() {
                        *matrix[row].entry(column).or_insert(0.) += rule.stiffness[i][j];
                    }
                }
            }
        }
        let matrix = Sparse::from_rows(matrix);
        let mut fixed = vec![false; dof_count];
        let mut load = vec![0.; dof_count];
        for i in 0..=n {
            for j in 0..=n {
                for k in 0..=n {
                    let first = 3 * node([i, j, k]);
                    let restrained = match self.support {
                        Support::Symmetry => [i == 0, j == 0, k == 0],
                        Support::Clamp => [i == 0; 3],
                    };
                    fixed[first..first + 3].copy_from_slice(&restrained);
                }
            }
        }
        // Consistent traction loads: each triangle of the maximum-X face
        // contributes one sixth of the square's force to each of its vertices.
        for j in 0..n {
            for k in 0..n {
                let vertices = [[n, j, k], [n, j + 1, k], [n, j + 1, k + 1], [n, j, k + 1]];
                let share = self.force_n / (6. * (n * n) as f64);
                for (index, weight) in [2., 1., 2., 1.].into_iter().enumerate() {
                    load[3 * node(vertices[index])] += share * weight;
                }
            }
        }
        let (u, iterations, relative_residual) = solve(&matrix, &load, &fixed)?;
        // Force-weighted mean on the loaded face equals the area-mean displacement.
        let end_mean_mm = inner(&u, &load) / self.force_n;
        let mut ku = vec![0.; dof_count];
        multiply(&matrix, &u, &mut ku);
        let reaction_n: f64 = ku.iter().take(3 * width * width).step_by(3).sum();
        if (reaction_n + self.force_n).abs() > self.force_n * 1e-7 {
            return Err("The support reaction does not balance the applied force.");
        }
        let mut bands = vec![
            Band {
                peak_von_mises_mpa: 0.
            };
            n
        ];
        for cell in cells() {
            for rule in &rules {
                let dofs = dofs(cell, rule);
                let strain = std::array::from_fn(|i| {
                    dofs.iter()
                        .zip(&rule.strains)
                        .map(|(&dof, column)| u[dof] * column[i])
                        .sum()
                });
                let value = mises(stress(strain, lambda, mu));
                let band = &mut bands[cell[0]];
                band.peak_von_mises_mpa = band.peak_von_mises_mpa.max(value);
            }
        }
        Ok(TensionResult {
            end_mean_mm,
            nominal_mpa: self.force_n / (self.size_mm[1] * self.size_mm[2]),
            reaction_n,
            relative_residual,
            iterations,
            tetrahedra: 6 * n.pow(3),
            bands,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beam_estimate_matches_simply_supported_centre_load_solution() {
        let estimate = beam_comparison(100., 10., 10., 2000., &[2.]).unwrap()[0];
        // I = 10 * 2^3 / 12; δ = P L^3 / (48 E I) = 15.625 mm.
        assert!((estimate.deflection_mm - 15.625).abs() < 1e-10);
    }

    #[test]
    fn rectangular_cantilever_matches_reference_estimate() {
        let frequency = rectangular_cantilever_frequency_hz(100., 10., 2., 2000., 1240., 10.)
            .unwrap();
        assert!((frequency - 9.78).abs() < 0.02);
    }

    #[test]
    fn beam_comparison_orders_thicker_candidates_with_lower_sag() {
        let estimates = beam_comparison(40., 10., 10., 2000., &[1., 2., 4.]).unwrap();
        assert_eq!(estimates.len(), 3);
        assert!((estimates[0].deflection_mm / estimates[1].deflection_mm - 8.).abs() < 1e-12);
        assert!(estimates[1].deflection_mm > estimates[2].deflection_mm);
    }

    #[test]
    fn beam_comparison_rejects_zero_dimensions_and_unbounded_candidate_lists() {
        assert!(beam_comparison(0., 10., 10., 2000., &[1.]).is_err());
        assert!(beam_comparison(40., 0., 10., 2000., &[1.]).is_err());
        assert!(beam_comparison(40., 10., 0., 2000., &[1.]).is_err());
        assert!(beam_comparison(40., 10., 10., 0., &[1.]).is_err());
        assert!(beam_comparison(40., 10., 10., 2000., &[0.]).is_err());
        assert!(beam_comparison(40., 10., 10., 2000., &[]).is_err());
        assert!(beam_comparison(40., 10., 10., 2000., &[1.; MAX_BEAM_CANDIDATES + 1]).is_err());
    }

    #[test]
    fn longer_beam_has_lower_first_bending_frequency() {
        let short = rectangular_cantilever_frequency_hz(100., 10., 2., 2000., 1240., 10.)
            .unwrap();
        let long = rectangular_cantilever_frequency_hz(200., 10., 2., 2000., 1240., 10.)
            .unwrap();
        assert!(long < short);
    }

    #[test]
    fn rectangular_cantilever_rejects_invalid_inputs() {
        let valid = [100., 10., 2., 2000., 1240., 10.];
        for index in 0..valid.len() {
            let mut values = valid;
            values[index] = f64::NAN;
            assert!(rectangular_cantilever_frequency_hz(
                values[0], values[1], values[2], values[3], values[4], values[5]
            ).is_err());
        }
        assert!(rectangular_cantilever_frequency_hz(100., 10., 2., 2000., 1240., -1.).is_err());
        assert!(rectangular_cantilever_frequency_hz(0., 10., 2., 2000., 1240., 0.).is_err());
    }

    #[test]
    fn traction_patch_test_recovers_uniform_tension_on_three_meshes() {
        for subdivisions in [1, 2, 4] {
            let solution = Tension {
                size_mm: [100., 10., 2.],
                force_n: 1000.,
                young_mpa: 200_000.,
                poisson: 0.3,
                support: Support::Symmetry,
                subdivisions,
            }
            .run()
            .unwrap();
            assert!((solution.end_mean_mm - 0.025).abs() < 1e-9);
            assert!((solution.reaction_n + 1000.).abs() < 1e-5);
            for band in &solution.bands {
                assert!((band.peak_von_mises_mpa - 50.).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn clamp_restrains_poisson_contraction_and_creates_a_local_stress_gradient() {
        let tension = Tension {
            size_mm: [20., 20., 20.],
            force_n: 200.,
            young_mpa: 3000.,
            poisson: 0.35,
            support: Support::Symmetry,
            subdivisions: 4,
        };
        let baseline = tension.run().unwrap();
        let solution = Tension {
            support: Support::Clamp,
            ..tension
        }
        .run()
        .unwrap();
        assert!(solution.end_mean_mm < baseline.end_mean_mm);
        assert!((solution.reaction_n + 200.).abs() < 1e-5);
        let first = solution.bands.first().unwrap().peak_von_mises_mpa;
        let last = solution.bands.last().unwrap().peak_von_mises_mpa;
        assert!(first > last);
        assert!(Tension {
            poisson: 0.5,
            ..tension
        }
        .run()
        .is_err());
    }
}
