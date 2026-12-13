//! Equivalent material for fused-filament prints. See docs/PRINT_STRENGTH.md.
use super::{dot, Orthotropic, Strain, Vec3};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Filament {
    #[default]
    Pla,
    Petg,
}

impl Filament {
    // XY/Z Young's modulus and XY tensile strength, MPa.
    fn coupon(self) -> (f64, f64, f64) {
        match self {
            Self::Pla => (2636., 2000., 46.6),
            Self::Petg => (1472., 1087., 31.9),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pla => "PLA",
            Self::Petg => "PETG",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrintSettings {
    pub filament: Filament,
    pub layer_mm: f64,
    /// 0 to 1. Applies only to the core.
    pub infill: f64,
    pub walls: usize,
    pub skins: usize,
    pub line_mm: f64,
    pub bond_ratio: f64,
    /// Material yaw and pitch. The local third axis is the bed normal in CAD.
    pub bed_angles_deg: [f64; 2],
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            filament: Filament::Pla,
            layer_mm: 0.2,
            infill: 0.2,
            walls: 2,
            skins: 4,
            line_mm: 0.4,
            bond_ratio: 0.6,
            bed_angles_deg: [0.; 2],
        }
    }
}

impl PrintSettings {
    pub fn turned(self) -> Self {
        let [yaw, pitch] = self.bed_angles_deg;
        Self {
            bed_angles_deg: [yaw, pitch + 90.],
            ..self
        }
    }

    pub(super) fn validate(self) -> Result<(), &'static str> {
        if !(0.04..=1.).contains(&self.layer_mm)
            || !(0.1..=2.).contains(&self.line_mm)
            || !(0.05..=1.).contains(&self.infill)
            || !(0.05..=1.).contains(&self.bond_ratio)
            || self.walls > 20
            || self.skins > 20
            || !self.bed_angles_deg.into_iter().all(f64::is_finite)
        {
            return Err("Invalid print settings. Use at least 5% infill for this analysis.");
        }
        Ok(())
    }

    pub fn elastic(self) -> Orthotropic {
        let (xy, z, _) = self.filament.coupon();
        let [yaw, pitch] = self.bed_angles_deg;
        Orthotropic {
            young_mpa: [xy, xy, z],
            shear_mpa: [xy / 2.6, z / 2.6, z / 2.6],
            // Reciprocal coupling must agree along both in-plane axes.
            poisson: [0.3, 0.3, 0.3 * z / xy],
            angles_deg: [yaw, pitch, 0.],
        }
    }

    pub fn tensile_limits_mpa(self) -> [f64; 2] {
        let (_, _, xy) = self.filament.coupon();
        [xy, xy * self.bond_ratio]
    }

    pub(super) fn thickness(self, cosine: f64) -> f64 {
        let wall = self.walls as f64 * self.line_mm;
        let skin = self.skins as f64 * self.layer_mm;
        wall + (skin - wall) * cosine.powi(2)
    }

    pub(super) fn factors(self, shell: f64) -> (f64, f64) {
        let blend = |core| shell + (1. - shell) * core;
        (blend(self.infill.powi(2)), blend(self.infill))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PrintFailure {
    /// Predicted onset under linear rescaling of the applied force.
    pub safety_factor: f64,
    pub first_failure_n: f64,
    pub hotspot_mm: Vec3,
    /// Peak positive normal stress divided by the local interlayer limit.
    pub split_utilization: f64,
    pub split_hotspot_mm: Vec3,
    pub shell_volume_fraction: f64,
}

pub(super) fn utilization(s: Strain, axes: [Vec3; 3], limits: [f64; 2]) -> (f64, f64) {
    let [x, y, z, xy, yz, zx] = s;
    let tensor = [[x, xy, zx], [xy, y, yz], [zx, yz, z]];
    let local = |a: usize, b: usize| dot(axes[a], tensor.map(|row| dot(row, axes[b])));
    let [in_layer, bond] = limits;
    let [u, v] = [local(0, 0), local(1, 1)];
    let middle = (u + v) / 2.;
    let radius = ((u - v) / 2.).hypot(local(0, 1));
    let planar = (middle.abs() + radius) / in_layer;
    let across = local(2, 2);
    let split = across.max(0.) / bond;
    let compression = (-across).max(0.) / in_layer;
    let shear = local(2, 0).hypot(local(2, 1)) * 3_f64.sqrt() / bond;
    (planar.max(split).max(compression).max(shear), split)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printed_shell_and_infill_follow_the_hand_numbers() {
        // Hand calc, defaults: 2 walls x 0.4 mm = 0.8 mm side shell,
        // 4 skins x 0.2 mm = 0.8 mm top shell, so shell is 0.8 mm at any angle.
        // Infill 20%: stiffness factor = shell + (1 - shell) x 0.2,
        // strength-side factor uses infill squared: shell + (1 - shell) x 0.04.
        let p = PrintSettings::default();
        assert!((p.thickness(0.) - 0.8).abs() < 1e-12);
        assert!((p.thickness(1.) - 0.8).abs() < 1e-12);
        let thin = PrintSettings { skins: 2, ..p };
        assert!((thin.thickness(1.) - 0.4).abs() < 1e-12);
        let (a, b) = p.factors(0.5);
        assert!((a - (0.5 + 0.5 * 0.04)).abs() < 1e-12);
        assert!((b - (0.5 + 0.5 * 0.2)).abs() < 1e-12);
        // Interlayer limit = in-layer limit x bond ratio (0.6).
        let [inplane, bond] = p.tensile_limits_mpa();
        assert!((bond - 0.6 * inplane).abs() < 1e-12);
        // Reciprocity: nu_zx / E_z = nu_xz / E_x  (0.3 / E_xy on the layer axis).
        let e = p.elastic();
        assert!((e.poisson[2] / e.young_mpa[2] - 0.3 / e.young_mpa[0]).abs() < 1e-12);
    }
}
