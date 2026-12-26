//! How wide a copper track must be to carry a current (IPC-2221).
//!
//! `I = k · ΔT^0.44 · A^0.725`, with `A` the copper cross-section in mil² and
//! `ΔT` the allowed temperature rise in °C. `k` is 0.048 on outer layers and
//! 0.024 on inner layers. Width is `A` divided by the copper thickness.

/// 1 oz copper is 1.378 mil thick (0.035 mm).
const MIL_PER_OZ: f64 = 1.378;
const MM_PER_MIL: f64 = 0.0254;
/// Extra room added to the minimum for the suggested width.
const MARGIN: f64 = 1.25;
/// Suggested widths round up to this step.
const STEP_MM: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Outer,
    Inner,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub current_a: f64,
    pub copper_oz: f64,
    pub rise_c: f64,
    pub layer: Layer,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            current_a: 1.,
            copper_oz: 1.,
            rise_c: 10.,
            layer: Layer::Outer,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Width {
    pub minimum_mm: f64,
    pub suggested_mm: f64,
}

/// The narrowest safe track, or why the inputs don't make sense.
pub fn trace_width(request: Request) -> Result<Width, String> {
    let positive = |v: f64| v.is_finite() && v > 0.;
    if !positive(request.current_a) {
        return Err("Current must be more than 0 A.".into());
    }
    if !positive(request.copper_oz) {
        return Err("Copper weight must be more than 0 oz.".into());
    }
    if !positive(request.rise_c) {
        return Err("Temperature rise must be more than 0 °C.".into());
    }
    let k = match request.layer {
        Layer::Outer => 0.048,
        Layer::Inner => 0.024,
    };
    let area = (request.current_a / (k * request.rise_c.powf(0.44))).powf(1. / 0.725);
    let minimum_mm = area / (MIL_PER_OZ * request.copper_oz) * MM_PER_MIL;
    if !minimum_mm.is_finite() {
        return Err("That current is too large to work out.".into());
    }
    let suggested_mm = ((minimum_mm * MARGIN / STEP_MM) - 1e-9).ceil() * STEP_MM;
    Ok(Width {
        minimum_mm,
        suggested_mm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outer(current_a: f64) -> Request {
        Request {
            current_a,
            ..Request::default()
        }
    }

    #[test]
    fn one_amp_ten_degrees_one_ounce_outer_is_about_a_third_of_a_millimetre() {
        // A = (1 / (0.048 · 10^0.44))^(1/0.725) = 16.29 mil²; /1.378 = 11.82 mil = 0.300 mm
        let w = trace_width(Request::default()).unwrap();
        assert!((w.minimum_mm - 0.300).abs() < 0.003, "{}", w.minimum_mm);
        assert!((w.suggested_mm - 0.40).abs() < 1e-9, "{}", w.suggested_mm);
    }

    #[test]
    fn width_grows_with_current() {
        let a = trace_width(outer(0.5)).unwrap().minimum_mm;
        let b = trace_width(outer(1.)).unwrap().minimum_mm;
        let c = trace_width(outer(3.)).unwrap().minimum_mm;
        assert!(a < b && b < c);
    }

    #[test]
    fn inner_layers_need_wider_tracks() {
        let inner = trace_width(Request {
            layer: Layer::Inner,
            ..Request::default()
        })
        .unwrap();
        assert!(inner.minimum_mm > trace_width(Request::default()).unwrap().minimum_mm);
    }

    #[test]
    fn heavier_copper_and_more_heat_allow_narrower_tracks() {
        let base = trace_width(Request::default()).unwrap().minimum_mm;
        let two_oz = trace_width(Request { copper_oz: 2., ..Request::default() }).unwrap().minimum_mm;
        let hot = trace_width(Request { rise_c: 30., ..Request::default() }).unwrap().minimum_mm;
        assert!((two_oz - base / 2.).abs() < 1e-9);
        assert!(hot < base);
    }

    #[test]
    fn bad_inputs_are_rejected() {
        for bad in [0., -1., f64::NAN, f64::INFINITY] {
            assert!(trace_width(outer(bad)).is_err());
            assert!(trace_width(Request { copper_oz: bad, ..Request::default() }).is_err());
            assert!(trace_width(Request { rise_c: bad, ..Request::default() }).is_err());
        }
    }
}
