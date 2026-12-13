//! First-pass pull-up estimates for open-drain I²C and digital inputs.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    /// Highest resistance allowed by the input leakage limit.
    pub max_ohms: f64,
    /// E12 value no higher than 4.7 kΩ or the leakage limit, whichever is lower.
    pub suggested_ohms: f64,
    /// Approximate 30–70% rise time, in seconds.
    pub rise_seconds: f64,
}

/// Estimate a pull-up using the leakage limit and the standard 30–70% RC rise.
/// Inputs are volts, amperes and farads. The estimate does not check bus
/// sink-current limits, which can impose a lower maximum resistance.
pub fn estimate(supply_v: f64, threshold_v: f64, leakage_a: f64, capacitance_f: f64) -> Result<Estimate, &'static str> {
    if !supply_v.is_finite() || supply_v <= 0.0 { return Err("Supply must be greater than zero."); }
    if !threshold_v.is_finite() || threshold_v < 0.0 || threshold_v >= supply_v {
        return Err("Input threshold must be at least zero and below the supply.");
    }
    if !leakage_a.is_finite() || leakage_a <= 0.0 { return Err("Leakage current must be greater than zero."); }
    if !capacitance_f.is_finite() || capacitance_f <= 0.0 { return Err("Bus capacitance must be greater than zero."); }

    let max_ohms = (supply_v - threshold_v) / leakage_a;
    if !max_ohms.is_finite() || max_ohms < 10.0 { return Err("Leakage limit is too tight for an E12 pull-up."); }
    // 4.7 kΩ is a practical common starting point; lower it if the leakage
    // limit requires that. Higher values can make an otherwise unconstrained
    // estimate needlessly slow.
    let ceiling = max_ohms.min(4700.0);
    let decade = 10_f64.powf(ceiling.log10().floor());
    let suggested_ohms = [1.0, 1.2, 1.5, 1.8, 2.2, 2.7, 3.3, 3.9, 4.7, 5.6, 6.8, 8.2]
        .into_iter()
        .map(|n| n * decade)
        .filter(|r| *r <= ceiling)
        .next_back()
        .or_else(|| [1.0, 1.2, 1.5, 1.8, 2.2, 2.7, 3.3, 3.9, 4.7, 5.6, 6.8, 8.2]
            .into_iter().map(|n| n * decade / 10.0).filter(|r| *r <= ceiling).next_back())
        .ok_or("Could not choose an E12 pull-up value.")?;
    Ok(Estimate { max_ohms, suggested_ohms, rise_seconds: 0.8473 * suggested_ohms * capacitance_f })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_rc_example_uses_e12_and_30_to_70_rise_time() {
        let e = estimate(3.3, 2.0, 1e-6, 100e-12).unwrap();
        assert!((e.max_ohms - 1_300_000.0).abs() < 1e-6);
        assert_eq!(e.suggested_ohms, 4700.0);
        assert!((e.rise_seconds - 398.231e-9).abs() < 1e-12);
    }

    #[test]
    fn chooses_4k7_for_a_common_i2c_case() {
        let e = estimate(3.3, 2.0, 200e-6, 100e-12).unwrap();
        assert_eq!(e.suggested_ohms, 4700.0);
        assert!((e.rise_seconds - 398.231e-9).abs() < 1e-12);
    }

    #[test]
    fn rejects_invalid_and_unusable_inputs() {
        for args in [(-1., 1., 1e-6, 1e-10), (3.3, 3.3, 1e-6, 1e-10),
                     (3.3, 1., 0., 1e-10), (3.3, 1., 1e-6, 0.),
                     (3.3, 1., f64::NAN, 1e-10), (3.3, 1., 1e-6, f64::INFINITY),
                     (3.3, 3.29, 1., 1e-10)] {
            assert!(estimate(args.0, args.1, args.2, args.3).is_err(), "{args:?}");
        }
    }
}
