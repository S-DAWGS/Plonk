//! Small-strain elasticity on a Cartesian approximation of a closed CAD surface.
use super::printed::{utilization, PrintFailure, PrintSettings};
use super::{
    cross, dot, mises, multiply, rule, stress, Sparse, Strain, Vec3, PERMUTATIONS,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Material {
    Isotropic { young_mpa: f64, poisson: f64 },
    Orthotropic(Orthotropic),
    Printed(PrintSettings),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orthotropic {
    pub young_mpa: Vec3,
    /// G12, G23, G31.
    pub shear_mpa: Vec3,
    /// ν12, ν23, ν31, where νij is transverse strain along j under loading along i.
    pub poisson: Vec3,
    /// Intrinsic yaw, pitch and roll, in degrees (Rz Ry Rx).
    pub angles_deg: Vec3,
}

impl Orthotropic {
    pub fn axes(self) -> [Vec3; 3] {
        let [(sz, cz), (sy, cy), (sx, cx)] = self.angles_deg.map(|a| a.to_radians().sin_cos());
        [
            [cz * cy, sz * cy, -sy],
            [cz * sy * sx - sz * cx, sz * sy * sx + cz * cx, cy * sx],
            [cz * sy * cx + sz * sx, sz * sy * cx - cz * sx, cy * cx],
        ]
    }
}

impl Material {
    fn matrix(self) -> Result<[Strain; 6], &'static str> {
        let unit = |i: usize| std::array::from_fn(|j| f64::from(i == j));
        match self {
            Self::Isotropic {
                young_mpa: e,
                poisson: n,
            } => {
                if !(e.is_finite() && e > 0. && -1. < n && n < 0.5) {
                    return Err(
                        "Enter positive Young’s modulus and a Poisson ratio between −1 and 0.5.",
                    );
                }
                let mu = e / (2. * (1. + n));
                let lambda = n * e / ((1. + n) * (1. - 2. * n));
                Ok(std::array::from_fn(|i| stress(unit(i), lambda, mu)))
            }
            Self::Printed(settings) => {
                settings.validate()?;
                Self::Orthotropic(settings.elastic()).matrix()
            }
            Self::Orthotropic(p) => {
                if !p
                    .young_mpa
                    .into_iter()
                    .chain(p.shear_mpa)
                    .all(|x| x.is_finite() && x > 0.)
                    || !p
                        .poisson
                        .into_iter()
                        .chain(p.angles_deg)
                        .all(f64::is_finite)
                {
                    return Err("Enter positive stiffnesses and finite Poisson ratios and angles.");
                }
                let [a, b, c] = p.young_mpa.map(f64::recip);
                let [d, e, f] = std::array::from_fn(|i| -p.poisson[i] / p.young_mpa[i]);
                let s = [[a, d, f], [d, b, e], [f, e, c]];
                let cofactors = [cross(s[1], s[2]), cross(s[2], s[0]), cross(s[0], s[1])];
                let determinant = dot(s[0], cofactors[0]);
                if a * b <= d * d || !determinant.is_finite() || determinant <= 0. {
                    return Err("These material constants do not give positive elastic energy.");
                }
                let stiffness = cofactors.map(|row| row.map(|v| v / determinant));
                let axes = p.axes();
                let tensor =
                    |[x, y, z, xy, yz, zx]: Strain| [[x, xy, zx], [xy, y, yz], [zx, yz, z]];
                let rotate = |t: [Vec3; 3], basis: [Vec3; 3]| {
                    basis.map(|a| basis.map(|b| dot(a, t.map(|row| dot(row, b)))))
                };
                let transpose = std::array::from_fn(|i| std::array::from_fn(|j| axes[j][i]));
                Ok(std::array::from_fn(|i| {
                    let mut strain = unit(i);
                    strain[3..].iter_mut().for_each(|v| *v *= 0.5);
                    let [a, b, c] = rotate(tensor(strain), axes);
                    let [x, y, z] = stiffness.map(|row| dot(row, [a[0], b[1], c[2]]));
                    let [xy, yz, zx] =
                        std::array::from_fn(|i| 2. * p.shear_mpa[i] * [a[1], b[2], c[0]][i]);
                    let [a, b, c] = rotate(tensor([x, y, z, xy, yz, zx]), transpose);
                    [a[0], b[1], c[2], a[1], b[2], c[0]]
                }))
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct SurfaceTriangle {
    pub points: [Vec3; 3],
    pub face: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolidStudy {
    pub support: usize,
    pub load: usize,
    pub force_n: Vec3,
    pub material: Material,
    pub resolution: usize,
}

#[derive(Clone, Copy, Default)]
pub struct Probe {
    pub displacement_mm: Vec3,
    pub min_principal_mpa: f64,
    pub max_principal_mpa: f64,
    pub von_mises_mpa: f64,
    pub split_utilization: f64,
}

pub struct SolidResult {
    grid: Grid,
    samples: Vec<Option<Probe>>,
    pub load_displacement_mm: f64,
    pub reaction_n: Vec3,
    pub residual: f64,
    pub tetrahedra: usize,
    pub peak_tension_mpa: f64,
    pub peak_compression_mpa: f64,
    pub peak_displacement_mm: f64,
    pub peak_von_mises_mpa: f64,
    pub print_failure: Option<PrintFailure>,
    pub volume_mm3: f64,
    pub cell_mm: Vec3,
}

/// Gravity-only first tipping angle for a rectangular XY support footprint.
/// Coordinates are in mm; the result is in degrees. This ignores applied pushes,
/// friction, compliance and anything attached to the model.
pub fn tipping_angle_deg(lower: Vec3, upper: Vec3, centre_of_mass: Vec3) -> Option<f64> {
    if !lower.into_iter().chain(upper).chain(centre_of_mass).all(f64::is_finite)
        || upper[0] <= lower[0]
        || upper[1] <= lower[1]
        || upper[2] <= lower[2]
        || centre_of_mass[2] <= lower[2]
    {
        return None;
    }
    let edge_distance = (centre_of_mass[0] - lower[0])
        .min(upper[0] - centre_of_mass[0])
        .min(centre_of_mass[1] - lower[1])
        .min(upper[1] - centre_of_mass[1]);
    if edge_distance < 0. { return None; }
    Some((edge_distance / (centre_of_mass[2] - lower[2])).atan().to_degrees())
}

struct Hit {
    at: f64,
    face: usize,
    normal: Vec3,
}

struct Grid {
    origin: Vec3,
    step: Vec3,
    shape: [usize; 3],
    occupied: Vec<bool>,
}

fn id(p: [usize; 3], shape: [usize; 3]) -> usize {
    (p[2] * shape[1] + p[1]) * shape[0] + p[0]
}

fn coords(i: usize, [nx, ny, _]: [usize; 3]) -> [usize; 3] {
    [i % nx, i / nx % ny, i / (nx * ny)]
}

fn neighbors(
    p: [usize; 3],
    shape: [usize; 3],
) -> impl Iterator<Item = (usize, bool, Option<usize>)> {
    (0..3).flat_map(move |axis| {
        [false, true].map(move |positive| {
            let mut q = p;
            let index = if positive {
                p[axis].checked_add(1).filter(|&v| v < shape[axis])
            } else {
                p[axis].checked_sub(1)
            };
            (
                axis,
                positive,
                index.map(|v| {
                    q[axis] = v;
                    id(q, shape)
                }),
            )
        })
    })
}

fn rays(
    tris: &[SurfaceTriangle],
    axis: usize,
    origin: Vec3,
    step: Vec3,
    shape: [usize; 3],
) -> Vec<Vec<Hit>> {
    let u = (axis + 1) % 3;
    let v = (axis + 2) % 3;
    let origin: Vec3 = std::array::from_fn(|i| origin[i] + step[i] * 0.5);
    let mut rows: Vec<Vec<Hit>> = (0..shape[u] * shape[v]).map(|_| Vec::new()).collect();
    for tri in tris {
        let [a, b, c] = tri.points;
        let b: Vec3 = std::array::from_fn(|i| b[i] - a[i]);
        let c: Vec3 = std::array::from_fn(|i| c[i] - a[i]);
        let det = b[u] * c[v] - c[u] * b[v];
        if det.abs() < 1e-12 * step[u] * step[v] {
            continue;
        }
        let normal = cross(b, c);
        let length = dot(normal, normal).sqrt();
        let normal = normal.map(|x| x / length);
        let range = |i: usize| {
            let lo = (a[i] + b[i].min(c[i]).min(0.) - origin[i]) / step[i];
            let hi = (a[i] + b[i].max(c[i]).max(0.) - origin[i]) / step[i];
            ((lo - 1e-9).ceil().max(0.) as usize)
                ..=((hi + 1e-9).floor().min(shape[i] as f64 - 1.) as usize)
        };
        for j in range(v) {
            for i in range(u) {
                let du = origin[u] + i as f64 * step[u] - a[u];
                let dv = origin[v] + j as f64 * step[v] - a[v];
                let s = (du * c[v] - dv * c[u]) / det;
                let t = (b[u] * dv - b[v] * du) / det;
                if s >= -1e-9 && t >= -1e-9 && s + t <= 1. + 1e-9 {
                    rows[j * shape[u] + i].push(Hit {
                        at: a[axis] + s * b[axis] + t * c[axis],
                        face: tri.face,
                        normal,
                    });
                }
            }
        }
    }
    for row in &mut rows {
        row.sort_unstable_by(|a, b| a.at.total_cmp(&b.at).then(a.face.cmp(&b.face)));
        row.dedup_by(|a, b| (a.at - b.at).abs() < 1e-8 * step[axis]);
    }
    rows
}

fn principal([x, y, z, xy, yz, zx]: Strain) -> (f64, f64) {
    let q = (x + y + z) / 3.;
    let [x, y, z] = [x - q, y - q, z - q];
    let p = ((x * x + y * y + z * z + 2. * (xy * xy + yz * yz + zx * zx)) / 6.).sqrt();
    if p == 0. {
        return (q, q);
    }
    let [x, y, z, xy, yz, zx] = [x, y, z, xy, yz, zx].map(|v| v / p);
    let det = x * y * z + 2. * xy * yz * zx - x * yz * yz - y * zx * zx - z * xy * xy;
    let angle = (det / 2.).clamp(-1., 1.).acos() / 3.;
    (
        q + 2. * p * (angle + std::f64::consts::TAU / 3.).cos(),
        q + 2. * p * angle.cos(),
    )
}

impl SolidStudy {
    pub fn run(self, tris: &[SurfaceTriangle]) -> Result<SolidResult, &'static str> {
        self.run_with(tris, &AtomicBool::new(false), &AtomicU32::new(0))
    }

    /// As `run`, but stops with `CANCELLED` when `cancel` is set and writes a
    /// 0 to 1000 progress estimate.
    pub fn run_with(
        self,
        tris: &[SurfaceTriangle],
        cancel: &AtomicBool,
        progress: &AtomicU32,
    ) -> Result<SolidResult, &'static str> {
        let c = self.material.matrix()?;
        let force = dot(self.force_n, self.force_n).sqrt();
        if self.support == self.load
            || !force.is_finite()
            || force <= 0.
            || !(8..=96).contains(&self.resolution)
        {
            return Err("Choose separate support and load faces, a nonzero force and 8–96 cells on the longest side.");
        }
        let mut origin = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in tris.iter().flat_map(|t| t.points) {
            if !p.into_iter().all(f64::is_finite) {
                return Err("Invalid CAD surface.");
            }
            for i in 0..3 {
                origin[i] = origin[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let size: Vec3 = std::array::from_fn(|i| hi[i] - origin[i]);
        if !size.into_iter().all(|v| v.is_finite() && v > 0.) {
            return Err("Solid must have volume.");
        }
        let target = size.into_iter().fold(0., f64::max) / self.resolution as f64;
        let shape = size.map(|v| (v / target).round().max(2.) as usize);
        let count: usize = shape.iter().product();
        if count > 160_000 {
            return Err("Grid is too large. Reduce cells on the longest side.");
        }
        let step: Vec3 = std::array::from_fn(|i| size[i] / shape[i] as f64);
        let rows = [0, 1, 2].map(|axis| rays(tris, axis, origin, step, shape));
        let mut occupied = vec![false; count];
        for (index, cell) in occupied.iter_mut().enumerate() {
            let p = coords(index, shape);
            // A ray along an axis can graze an edge. Use a second axis when
            // the crossing count on the first is odd.
            *cell = rows
                .iter()
                .enumerate()
                .find_map(|(axis, slices)| {
                    let hits =
                        &slices[p[(axis + 2) % 3] * shape[(axis + 1) % 3] + p[(axis + 1) % 3]];
                    let at = origin[axis] + (p[axis] as f64 + 0.5) * step[axis];
                    (hits.len() % 2 == 0).then(|| hits.partition_point(|hit| hit.at <= at) % 2 == 1)
                })
                .ok_or("The grid met an open CAD seam. Try a different grid size.")?;
        }
        if occupied.iter().filter(|&&cell| cell).count() > 55_000 {
            return Err("Too many solid cells. Reduce cells on the longest side.");
        }
        let mut stack = vec![occupied
            .iter()
            .position(|&v| v)
            .ok_or("No solid cells. Try a finer grid.")?];
        let mut visited = vec![false; count];
        visited[stack[0]] = true;
        while let Some(i) = stack.pop() {
            for j in neighbors(coords(i, shape), shape).filter_map(|(_, _, j)| j) {
                if occupied[j] && !visited[j] {
                    visited[j] = true;
                    stack.push(j);
                }
            }
        }
        if visited != occupied {
            return Err("The solid is disconnected on this grid. Try a finer grid.");
        }
        let grid = Grid {
            origin,
            step,
            shape,
            occupied,
        };
        if cancel.load(Relaxed) {
            return Err(super::CANCELLED);
        }
        grid.solve(self, &rows, c, force, cancel, progress)
    }
}

impl Grid {
    fn centre(&self, p: [usize; 3]) -> Vec3 {
        std::array::from_fn(|i| self.origin[i] + (p[i] as f64 + 0.5) * self.step[i])
    }

    fn shell_fraction(
        &self,
        p: [usize; 3],
        rows: &[Vec<Vec<Hit>>; 3],
        print: PrintSettings,
        build: Vec3,
    ) -> f64 {
        let centre = self.centre(p);
        let mut core_fraction = 1.;
        for (axis, slices) in rows.iter().enumerate() {
            let u = (axis + 1) % 3;
            let v = (axis + 2) % 3;
            let hits = &slices[p[v] * self.shape[u] + p[u]];
            let before = hits.partition_point(|hit| hit.at <= centre[axis]);
            if hits.len() % 2 != 0 || before % 2 == 0 {
                continue;
            }
            let mut skin_along_axis: f64 = 0.;
            for hit in [&hits[before - 1], &hits[before]] {
                let normal = hit.normal.map(f64::abs);
                let largest = normal.into_iter().fold(0., f64::max);
                // Count the same surface once, along its dominant normal axis.
                if normal.iter().position(|&x| x >= largest - 1e-9) != Some(axis) {
                    continue;
                }
                let projected = normal[axis];
                let distance = (hit.at - centre[axis]).abs() * projected;
                let half_width = dot(self.step, normal) / 2.;
                let depth = print.thickness(dot(build, hit.normal).abs());
                // Integrate a linear slab approximation across the inside of
                // the voxel. Even a sub-voxel perimeter contributes stiffness.
                let low = (distance - half_width).max(0.);
                let high = distance + half_width;
                skin_along_axis += ((depth - low) / (high - low)).clamp(0., 1.);
            }
            core_fraction *= 1. - skin_along_axis.min(1.);
        }
        1. - core_fraction
    }

    fn solve(
        self,
        study: SolidStudy,
        rows: &[Vec<Vec<Hit>>; 3],
        c: [Strain; 6],
        force: f64,
        cancel: &AtomicBool,
        progress: &AtomicU32,
    ) -> Result<SolidResult, &'static str> {
        let shape = self.shape;
        let node_shape = shape.map(|n| n + 1);
        let mut nodes = vec![usize::MAX; node_shape.iter().product()];
        let mut count = 0;
        let cells = || {
            self.occupied
                .iter()
                .enumerate()
                .filter(|(_, active)| **active)
                .map(|(i, _)| (i, coords(i, shape)))
        };
        let corner =
            |p: [usize; 3], b: [usize; 3]| id(std::array::from_fn(|i| p[i] + b[i]), node_shape);
        for (_, p) in cells() {
            for bits in 0..8 {
                let entry = &mut nodes[corner(p, [bits & 1, (bits >> 1) & 1, bits >> 2])];
                if *entry == usize::MAX {
                    *entry = count;
                    count += 1;
                }
            }
        }
        let constitutive = |strain: Strain| std::array::from_fn(|i| dot(c[i], strain));
        let rules = PERMUTATIONS.map(|p| rule(p, self.step, constitutive));
        let dofs = |p, offsets: [[usize; 3]; 4]| {
            let n = offsets.map(|b| nodes[corner(p, b)]);
            std::array::from_fn::<_, 12, _>(|i| 3 * n[i / 3] + i % 3)
        };
        let mut matrix = vec![BTreeMap::new(); 3 * count];
        let mut fixed = vec![false; 3 * count];
        let mut weights = vec![0.; count];
        let print = match study.material {
            Material::Printed(settings) => Some((settings, settings.elastic().axes())),
            _ => None,
        };
        let mut shell_volume = 0.;
        let mut factors = vec![(1., 1.); self.occupied.len()];
        for (index, p) in cells() {
            if let Some((settings, axes)) = print {
                let shell = self.shell_fraction(p, rows, settings, axes[2]);
                shell_volume += shell;
                factors[index] = settings.factors(shell);
            }
            let stiffness_scale = factors[index].0;
            for r in &rules {
                let indices = dofs(p, r.corners);
                for (i, row) in indices.into_iter().enumerate() {
                    for (j, col) in indices.into_iter().enumerate() {
                        *matrix[row].entry(col).or_insert(0.) +=
                            stiffness_scale * r.stiffness[i][j];
                    }
                }
            }
            for (axis, positive, _) in
                neighbors(p, shape).filter(|&(_, _, j)| j.is_none_or(|j| !self.occupied[j]))
            {
                let u = (axis + 1) % 3;
                let v = (axis + 2) % 3;
                let at = self.origin[axis] + (p[axis] as f64 + 0.5) * self.step[axis];
                let row = &rows[axis][p[v] * shape[u] + p[u]];
                let hit = if positive {
                    row.iter().find(|h| h.at >= at)
                } else {
                    row.iter().rev().find(|h| h.at <= at)
                };
                let Some(Hit { at: x, face, .. }) = hit else {
                    continue;
                };
                if (x - at).abs() > self.step[axis] * (1. + 1e-8) {
                    continue;
                }
                if *face != study.support && *face != study.load {
                    continue;
                }
                for (a, b, multiplicity) in [(0, 0, 2.), (1, 0, 1.), (0, 1, 1.), (1, 1, 2.)] {
                    let mut offset = [0; 3];
                    offset[axis] = usize::from(positive);
                    offset[u] = a;
                    offset[v] = b;
                    let n = nodes[corner(p, offset)];
                    if *face == study.support {
                        fixed[3 * n..3 * n + 3].fill(true);
                    }
                    if *face == study.load {
                        weights[n] += self.step[u] * self.step[v] * multiplicity / 6.;
                    }
                }
            }
        }
        let area: f64 = weights.iter().sum();
        if area <= 0. || !fixed.contains(&true) {
            return Err("The grid missed the support or load face. Try a finer grid.");
        }
        let full_load: Vec<_> = weights
            .iter()
            .flat_map(|w| study.force_n.map(|f| f * w / area))
            .collect();
        let load: Vec<_> = full_load
            .iter()
            .zip(&fixed)
            .map(|(&f, &locked)| if locked { 0. } else { f })
            .collect();
        if !load.iter().any(|&f| f != 0.) {
            return Err("The load is entirely on restrained nodes. Try a finer grid.");
        }
        let matrix = Sparse::from_rows(matrix);
        let (u, _, residual) = super::solve_with(&matrix, &load, &fixed, cancel, progress)?;
        let load_displacement_mm = u.iter().zip(&load).map(|(a, b)| a * b).sum::<f64>() / force;
        let mut balanced = vec![0.; u.len()];
        multiply(&matrix, &u, &mut balanced);
        let mut reaction_n = [0.; 3];
        for (i, &locked) in fixed.iter().enumerate() {
            if locked {
                reaction_n[i % 3] += balanced[i] - full_load[i];
            }
        }
        let imbalance: Vec3 = std::array::from_fn(|i| reaction_n[i] + study.force_n[i]);
        if dot(imbalance, imbalance).sqrt() > force * 1e-6 {
            return Err("Support reaction does not balance the load.");
        }
        let mut samples = vec![None; self.occupied.len()];
        let mut peak_tension_mpa: f64 = 0.;
        let mut peak_compression_mpa: f64 = 0.;
        let mut active = 0;
        let mut peak_von_mises_mpa: f64 = 0.;
        let mut maximum = (0., self.origin);
        let mut split = (0., self.origin);
        for (index, p) in cells() {
            active += 1;
            let mut sample = Probe::default();
            let mut mean_stress = [0.; 6];
            for r in &rules {
                let indices = dofs(p, r.corners);
                let strain = std::array::from_fn(|i| {
                    indices
                        .iter()
                        .zip(r.strains)
                        .map(|(&d, b)| u[d] * b[i])
                        .sum()
                });
                let stress = constitutive(strain).map(|value| value * factors[index].0);
                for (sum, value) in mean_stress.iter_mut().zip(stress) {
                    *sum += value / 6.;
                }
                if let Some((settings, axes)) = print {
                    let limits = settings.tensile_limits_mpa().map(|v| v * factors[index].1);
                    let (failure, layer) = utilization(stress, axes, limits);
                    if failure > maximum.0 {
                        maximum = (failure, self.centre(p));
                    }
                    if layer > split.0 {
                        split = (layer, self.centre(p));
                    }
                    sample.split_utilization = sample.split_utilization.max(layer);
                }
            }
            (sample.min_principal_mpa, sample.max_principal_mpa) = principal(mean_stress);
            for bits in 0..8 {
                let n = nodes[corner(p, [bits & 1, (bits >> 1) & 1, bits >> 2])];
                for i in 0..3 {
                    sample.displacement_mm[i] += u[3 * n + i] / 8.;
                }
            }
            sample.von_mises_mpa = mises(mean_stress);
            peak_von_mises_mpa = peak_von_mises_mpa.max(sample.von_mises_mpa);
            peak_tension_mpa = peak_tension_mpa.max(sample.max_principal_mpa);
            peak_compression_mpa = peak_compression_mpa.max(-sample.min_principal_mpa);
            samples[index] = Some(sample);
        }
        let peak_displacement_mm = samples
            .iter()
            .flatten()
            .map(|p| dot(p.displacement_mm, p.displacement_mm).sqrt())
            .fold(0., f64::max);
        let cell_mm = self.step;
        Ok(SolidResult {
            grid: self,
            samples,
            load_displacement_mm,
            reaction_n,
            residual,
            tetrahedra: active * 6,
            peak_tension_mpa,
            peak_compression_mpa,
            peak_displacement_mm,
            peak_von_mises_mpa,
            print_failure: print.map(|_| PrintFailure {
                safety_factor: maximum.0.recip(),
                first_failure_n: force / maximum.0,
                hotspot_mm: maximum.1,
                split_utilization: split.0,
                split_hotspot_mm: split.1,
                shell_volume_fraction: shell_volume / active as f64,
            }),
            volume_mm3: active as f64 * cell_mm.into_iter().product::<f64>(),
            cell_mm,
        })
    }
}

impl SolidResult {
    /// Nearest occupied voxel centre within the surrounding 3×3×3 cells.
    pub fn probe(&self, point: Vec3) -> Option<Probe> {
        let location: Vec3 =
            std::array::from_fn(|i| (point[i] - self.grid.origin[i]) / self.grid.step[i]);
        if (0..3).any(|i| !(-1. ..self.grid.shape[i] as f64 + 1.).contains(&location[i])) {
            return None;
        }
        let base = location.map(|p| p.floor() as isize);
        let range = |i: usize| {
            (base[i] - 1).max(0) as usize
                ..=(base[i] + 1).min(self.grid.shape[i] as isize - 1) as usize
        };
        let mut nearest = None;
        let mut distance = f64::INFINITY;
        for z in range(2) {
            for y in range(1) {
                for x in range(0) {
                    let p = [x, y, z];
                    if let Some(sample) = self.samples[id(p, self.grid.shape)] {
                        let r: f64 = (0..3)
                            .map(|i| {
                                ((p[i] as f64 + 0.5 - location[i]) * self.grid.step[i]).powi(2)
                            })
                            .sum();
                        if r < distance {
                            nearest = Some(sample);
                            distance = r;
                        }
                    }
                }
            }
        }
        nearest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tipping_angle_handles_symmetric_and_offset_centres() {
        assert!((tipping_angle_deg([0., 0., 0.], [20., 20., 20.], [10., 10., 10.]).unwrap() - 45.).abs() < 1e-10);
        let offset = tipping_angle_deg([0., 0., 0.], [20., 20., 20.], [15., 10., 10.]).unwrap();
        assert!((offset - 26.565051177).abs() < 1e-6);
    }

    #[test]
    fn tipping_angle_rejects_invalid_geometry_and_com() {
        assert!(tipping_angle_deg([0.; 3], [0., 20., 20.], [0., 10., 10.]).is_none());
        assert!(tipping_angle_deg([0.; 3], [20., 20., 20.], [21., 10., 10.]).is_none());
        assert!(tipping_angle_deg([0.; 3], [20., 20., 20.], [10., 10., 0.]).is_none());
        assert!(tipping_angle_deg([0.; 3], [20., 20., 20.], [f64::NAN, 10., 10.]).is_none());
    }

    /// Six faces of an axis-aligned box, two triangles each; face `2 * axis + side`.
    fn box_surface(size: Vec3) -> Vec<SurfaceTriangle> {
        let mut out = Vec::new();
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for side in 0..2 {
                let corner = |a: f64, b: f64| {
                    let mut p = [0.; 3];
                    p[axis] = side as f64 * size[axis];
                    p[u] = a * size[u];
                    p[v] = b * size[v];
                    p
                };
                let face = 2 * axis + side;
                out.push(SurfaceTriangle { points: [corner(0., 0.), corner(1., 0.), corner(1., 1.)], face });
                out.push(SurfaceTriangle { points: [corner(0., 0.), corner(1., 1.), corner(0., 1.)], face });
            }
        }
        out
    }

    /// `cargo test --release -p cad-sim solid_speed -- --ignored --nocapture`
    #[test]
    #[ignore = "timing, run by hand"]
    fn solid_speed() {
        let tris = box_surface([100., 10., 10.]);
        let study = SolidStudy {
            support: 0,
            load: 1,
            force_n: [0., 0., -10.],
            material: Material::Isotropic { young_mpa: 200_000., poisson: 0.3 },
            resolution: 96,
        };
        let start = std::time::Instant::now();
        let result = study.run(&tris).unwrap();
        println!(
            "solid study 96 cells: {:.0} ms, {} tets, displacement {:.10} mm",
            start.elapsed().as_secs_f64() * 1000.,
            result.tetrahedra,
            result.load_displacement_mm
        );
    }

    #[test]
    fn solid_cancel_stops_early_and_progress_is_reported() {
        let tris = box_surface([100., 10., 10.]);
        let study = SolidStudy {
            support: 0,
            load: 1,
            force_n: [0., 0., -10.],
            material: Material::Isotropic { young_mpa: 200_000., poisson: 0.3 },
            resolution: 40,
        };
        let cancel = AtomicBool::new(true);
        let progress = AtomicU32::new(0);
        let started = std::time::Instant::now();
        assert_eq!(study.run_with(&tris, &cancel, &progress).err(), Some(super::super::CANCELLED));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        // Not cancelled: same answer as `run`, progress ends above zero.
        let cancel = AtomicBool::new(false);
        let done = study.run_with(&tris, &cancel, &progress).unwrap();
        assert_eq!(done.load_displacement_mm, study.run(&tris).unwrap().load_displacement_mm);
        assert!(progress.load(Relaxed) > 0 && progress.load(Relaxed) <= 1000);
    }

    #[test]
    fn solid_cantilever_tip_matches_beam_theory() {
        // Hand calc: 100 x 10 x 10 mm steel-like bar, E = 200 000 MPa, P = 10 N.
        // I = b h^3 / 12 = 10 x 1000 / 12 = 833.33 mm^4.
        // Tip deflection = P L^3 / (3 E I) = 10 x 1e6 / (3 x 200000 x 833.33) = 0.0200 mm.
        let tris = box_surface([100., 10., 10.]);
        let study = SolidStudy {
            support: 0,
            load: 1,
            force_n: [0., 0., -10.],
            material: Material::Isotropic { young_mpa: 200_000., poisson: 0.3 },
            resolution: 64,
        };
        let result = study.run(&tris).unwrap();
        let ratio = result.load_displacement_mm / 0.02;
        eprintln!("cantilever tip ratio to hand calc: {ratio:.4}");
        assert!((0.85..1.1).contains(&ratio), "{ratio}");
    }

    #[test]
    fn rotated_isotropic_constants_match_the_isotropic_tensor() {
        let e = 2200.;
        let nu = 0.27;
        let expected = Material::Isotropic {
            young_mpa: e,
            poisson: nu,
        }
        .matrix()
        .unwrap();
        let properties = Orthotropic {
            young_mpa: [e; 3],
            shear_mpa: [e / (2. * (1. + nu)); 3],
            poisson: [nu; 3],
            angles_deg: [31., -43., 17.],
        };
        let rotated = Material::Orthotropic(properties).matrix().unwrap();
        for (a, b) in expected
            .into_iter()
            .flatten()
            .zip(rotated.into_iter().flatten())
        {
            assert!((a - b).abs() < 1e-10);
        }
        assert!(Material::Orthotropic(Orthotropic {
            poisson: [0.8; 3],
            ..properties
        })
        .matrix()
        .is_err());
    }
}
