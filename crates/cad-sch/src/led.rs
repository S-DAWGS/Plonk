//! The LED resistor helper: pick a series resistor for an LED.

const E12: [f64; 12] = [10., 12., 15., 18., 22., 27., 33., 39., 47., 56., 68., 82.];

/// A divider resistor pair and the output it produces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DividerPick {
    pub top_ohms: f64,
    pub bottom_ohms: f64,
    pub output_v: f64,
}

/// Output voltage for a supply feeding `top_ohms`, with `bottom_ohms` to ground.
pub fn divider_output(supply_v: f64, top_ohms: f64, bottom_ohms: f64) -> Option<f64> {
    if ![supply_v, top_ohms, bottom_ohms].iter().all(|v| v.is_finite())
        || supply_v < 0.
        || top_ohms <= 0.
        || bottom_ohms <= 0.
    {
        return None;
    }
    let scale = top_ohms.max(bottom_ohms);
    let top = top_ohms / scale;
    let bottom = bottom_ohms / scale;
    Some(supply_v * bottom / (top + bottom))
}

/// Closest E12 resistor pairs for a target output, ranked by voltage error.
pub fn divider_picks(supply_v: f64, target_v: f64, limit: usize) -> Result<Vec<DividerPick>, String> {
    if ![supply_v, target_v].iter().all(|v| v.is_finite()) || supply_v <= 0. {
        return Err("Enter finite supply and target voltages, with supply above 0 V.".into());
    }
    if target_v <= 0. || target_v >= supply_v {
        return Err("Target output must be above 0 V and below the supply.".into());
    }
    let values: Vec<f64> = (1..=5)
        .flat_map(|decade| E12.into_iter().map(move |v| v * 10f64.powi(decade)))
        .collect();
    let mut picks = Vec::new();
    for &top_ohms in &values {
        for &bottom_ohms in &values {
            let output_v = divider_output(supply_v, top_ohms, bottom_ohms).unwrap();
            picks.push(DividerPick { top_ohms, bottom_ohms, output_v });
        }
    }
    picks.sort_by(|a, b| {
        (a.output_v - target_v).abs().total_cmp(&(b.output_v - target_v).abs())
            .then_with(|| (a.top_ohms + a.bottom_ohms).total_cmp(&(b.top_ohms + b.bottom_ohms)))
            .then_with(|| a.top_ohms.total_cmp(&b.top_ohms))
    });
    picks.dedup_by(|a, b| a.top_ohms == b.top_ohms && a.bottom_ohms == b.bottom_ohms);
    picks.truncate(limit);
    Ok(picks)
}

/// The next E12 value at or above `ohms` (so the LED never gets more current
/// than asked for). `None` for zero, negative or non-finite input.
pub fn e12_round_up(ohms: f64) -> Option<f64> {
    if !ohms.is_finite() || ohms <= 0. {
        return None;
    }
    let decade = 10f64.powf(ohms.log10().floor() - 1.);
    for step in 0..2 {
        for e in E12 {
            let v = e * decade * 10f64.powi(step);
            if v >= ohms * (1. - 1e-9) {
                return Some((v * 1e6).round() / 1e6);
            }
        }
    }
    None
}

/// Colour names for the 4-band code (two digits, multiplier, gold tolerance).
pub fn colour_bands(ohms: f64) -> Option<[&'static str; 4]> {
    const NAMES: [&str; 10] = [
        "black", "brown", "red", "orange", "yellow", "green", "blue", "violet", "grey", "white",
    ];
    if !ohms.is_finite() || ohms < 0.1 {
        return None;
    }
    let mut exp = ohms.log10().floor() as i32 - 1;
    let mut sig = (ohms / 10f64.powi(exp)).round() as i32;
    if sig >= 100 {
        sig /= 10;
        exp += 1;
    }
    let multiplier = match exp {
        -2 => "silver",
        -1 => "gold",
        0..=9 => NAMES[exp as usize],
        _ => return None,
    };
    Some([NAMES[(sig / 10) as usize], NAMES[(sig % 10) as usize], multiplier, "gold"])
}

/// A resistor value as written on a card: "330 Ω", "4.7 kΩ", "1 MΩ".
pub fn ohms_text(ohms: f64) -> String {
    let trim = |v: f64| {
        let s = format!("{:.2}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    if ohms >= 1e6 {
        format!("{} MΩ", trim(ohms / 1e6))
    } else if ohms >= 1e3 {
        format!("{} kΩ", trim(ohms / 1e3))
    } else {
        format!("{} Ω", trim(ohms))
    }
}

/// The value as typed into a part's Value field: "330", "4.7k", "1M".
pub fn ohms_value(ohms: f64) -> String {
    ohms_text(ohms).replace(" Ω", "").replace(" kΩ", "k").replace(" MΩ", "M")
}

/// The forward voltage to start from, by the colour in the LED's value.
pub fn default_vf(value: &str) -> f64 {
    let v = value.to_lowercase();
    if v.contains("blue") || v.contains("white") {
        3.0
    } else if v.contains("green") || v.contains("yellow") {
        2.1
    } else {
        2.0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LedResistor {
    /// The exact value asked for, before rounding.
    pub exact_ohms: f64,
    /// The E12 value to fit.
    pub ohms: f64,
    pub amps: f64,
    pub watts: f64,
    /// A common through-hole resistor rating used for the simple pass/fail check.
    pub rating_watts: f64,
    /// Whether the estimated dissipation fits the assumed rating.
    pub within_rating: bool,
    pub rating: &'static str,
    pub bands: [&'static str; 4],
}

/// R = (Vs - Vf) / I, rounded up to E12, with the real current and power.
pub fn led_resistor(supply_v: f64, vf: f64, amps: f64) -> Result<LedResistor, String> {
    if ![supply_v, vf, amps].iter().all(|v| v.is_finite()) || amps <= 0. {
        return Err("Enter a supply voltage, forward voltage and a current above 0.".into());
    }
    if supply_v <= vf {
        return Err(format!(
            "A {supply_v} V supply can't light a {vf} V LED. Use a supply above {vf} V."
        ));
    }
    let exact = (supply_v - vf) / amps;
    let ohms = e12_round_up(exact).ok_or("That works out to a resistor too small to pick.")?;
    let real = (supply_v - vf) / ohms;
    let watts = real * real * ohms;
    const RATING_WATTS: f64 = 0.25;
    let within_rating = watts <= RATING_WATTS * (1. + 1e-12);
    let rating = if watts <= 0.125 {
        "1/4 W"
    } else if watts <= 0.25 {
        "1/2 W"
    } else {
        "1 W or more"
    };
    let bands = colour_bands(ohms).ok_or("No colour code for that value.")?;
    Ok(LedResistor { exact_ohms: exact, ohms, amps: real, watts, rating_watts: RATING_WATTS, within_rating, rating, bands })
}

/// The index of a resistor wired in series with the LED `led_ref`: a net that
/// holds only one of the LED's pins and one resistor pin.
pub fn series_resistor(design: &crate::Schematic, led_ref: &str) -> Option<usize> {
    let nets = design.netlist();
    for (_, pins) in &nets.nets {
        if pins.len() != 2 {
            continue;
        }
        let Some(other) = pins.iter().find(|(r, _)| r != led_ref) else { continue };
        if !pins.iter().any(|(r, _)| r == led_ref) {
            continue;
        }
        if let Some(i) = design
            .symbols
            .iter()
            .position(|s| s.reference == other.0 && s.part.starts_with("R_"))
        {
            return Some(i);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divider_calculates_output_and_rejects_invalid_values() {
        assert_eq!(divider_output(5., 10_000., 10_000.), Some(2.5));
        assert!((divider_output(3.3, 10_000., 20_000.).unwrap() - 2.2).abs() < 1e-12);
        assert_eq!(divider_output(5., 0., 10_000.), None);
        assert_eq!(divider_output(5., 10_000., f64::INFINITY), None);
    }

    #[test]
    fn divider_picks_are_ranked_by_output_error() {
        let picks = divider_picks(5., 2.5, 5).unwrap();
        assert_eq!(picks.len(), 5);
        assert_eq!(picks[0].output_v, 2.5);
        assert_eq!((picks[0].top_ohms, picks[0].bottom_ohms), (100., 100.));
        assert!(picks.windows(2).all(|pair| {
            (pair[0].output_v - 2.5).abs() <= (pair[1].output_v - 2.5).abs()
        }));
        assert!(picks.iter().all(|p| {
            E12.iter().any(|v| (p.top_ohms / v).log10().fract().abs() < 1e-10)
                && E12.iter().any(|v| (p.bottom_ohms / v).log10().fract().abs() < 1e-10)
        }));
    }

    #[test]
    fn divider_picks_reject_bad_targets_and_allow_no_results() {
        for (supply, target) in [(0., 1.), (f64::NAN, 1.), (5., 0.), (5., 5.), (5., 6.)] {
            assert!(divider_picks(supply, target, 3).is_err());
        }
        assert!(divider_picks(5., 2.5, 0).unwrap().is_empty());
    }

    #[test]
    fn e12_rounds_up() {
        assert_eq!(e12_round_up(300.), Some(330.));
        assert_eq!(e12_round_up(330.), Some(330.));
        assert_eq!(e12_round_up(331.), Some(390.));
        assert_eq!(e12_round_up(4.5), Some(4.7));
        assert_eq!(e12_round_up(830.), Some(1000.));
        assert_eq!(e12_round_up(0.), None);
        assert_eq!(e12_round_up(-5.), None);
    }

    #[test]
    fn colour_codes() {
        assert_eq!(colour_bands(330.), Some(["orange", "orange", "brown", "gold"]));
        assert_eq!(colour_bands(4700.), Some(["yellow", "violet", "red", "gold"]));
        assert_eq!(colour_bands(10.), Some(["brown", "black", "black", "gold"]));
        assert_eq!(colour_bands(4.7), Some(["yellow", "violet", "gold", "gold"]));
        assert_eq!(colour_bands(1e6), Some(["brown", "black", "green", "gold"]));
    }

    #[test]
    fn text_forms() {
        assert_eq!(ohms_text(330.), "330 Ω");
        assert_eq!(ohms_text(4700.), "4.7 kΩ");
        assert_eq!(ohms_value(4700.), "4.7k");
        assert_eq!(ohms_value(330.), "330");
    }

    #[test]
    fn default_colours() {
        assert_eq!(default_vf("LED red"), 2.0);
        assert_eq!(default_vf("green"), 2.1);
        assert_eq!(default_vf("Yellow"), 2.1);
        assert_eq!(default_vf("LED blue"), 3.0);
        assert_eq!(default_vf("white"), 3.0);
        assert_eq!(default_vf(""), 2.0);
    }

    #[test]
    fn five_volts_red_ten_milliamps() {
        let r = led_resistor(5., 2., 0.01).unwrap();
        assert_eq!(r.ohms, 330.);
        assert!((r.amps - 3. / 330.).abs() < 1e-12);
        assert!(r.watts < 0.03);
        assert_eq!(r.rating, "1/4 W");
        assert_eq!(r.bands, ["orange", "orange", "brown", "gold"]);
    }

    #[test]
    fn big_drops_want_bigger_resistors() {
        let r = led_resistor(24., 2., 0.1).unwrap();
        assert_eq!(r.ohms, 220.);
        assert_eq!(r.rating, "1 W or more");
        assert!(!r.within_rating);
        assert_eq!(r.rating_watts, 0.25);
    }

    #[test]
    fn power_rating_limit_includes_exact_boundary() {
        let below = led_resistor(5., 2., 0.01).unwrap();
        assert!(below.within_rating);
        let over = led_resistor(24., 2., 0.1).unwrap();
        assert!(over.watts > over.rating_watts);
        assert!(!over.within_rating);
        // 100 Ω at 50 mA dissipates exactly 0.25 W.
        let edge = led_resistor(5., 0., 0.05).unwrap();
        assert!((edge.watts - 0.25).abs() < 1e-12);
        assert!(edge.within_rating);
    }

    #[test]
    fn supply_at_or_below_the_led_is_a_clear_message() {
        for vs in [3., 2.5] {
            let e = led_resistor(vs, 3., 0.01).unwrap_err();
            assert!(e.contains("can't light"), "{e}");
        }
        assert!(led_resistor(5., 2., 0.).is_err());
        assert!(led_resistor(f64::NAN, 2., 0.01).is_err());
    }
}
