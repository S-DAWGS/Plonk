//! Resistor colour bands: value to bands and bands back to a value.

use crate::led::ohms_text;
use crate::sim::parse_si;

/// A colour on a resistor body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colour {
    Black,
    Brown,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Violet,
    Grey,
    White,
    Gold,
    Silver,
}

impl Colour {
    /// Every colour, digits first, for a drop-down list.
    pub const ALL: [Colour; 12] = [
        Colour::Black,
        Colour::Brown,
        Colour::Red,
        Colour::Orange,
        Colour::Yellow,
        Colour::Green,
        Colour::Blue,
        Colour::Violet,
        Colour::Grey,
        Colour::White,
        Colour::Gold,
        Colour::Silver,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Colour::Black => "black",
            Colour::Brown => "brown",
            Colour::Red => "red",
            Colour::Orange => "orange",
            Colour::Yellow => "yellow",
            Colour::Green => "green",
            Colour::Blue => "blue",
            Colour::Violet => "violet",
            Colour::Grey => "grey",
            Colour::White => "white",
            Colour::Gold => "gold",
            Colour::Silver => "silver",
        }
    }

    /// A colour for a swatch on screen.
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Colour::Black => [20, 20, 20],
            Colour::Brown => [121, 72, 38],
            Colour::Red => [214, 48, 49],
            Colour::Orange => [240, 130, 30],
            Colour::Yellow => [240, 210, 50],
            Colour::Green => [60, 160, 70],
            Colour::Blue => [50, 100, 210],
            Colour::Violet => [140, 80, 190],
            Colour::Grey => [140, 140, 140],
            Colour::White => [245, 245, 245],
            Colour::Gold => [205, 165, 60],
            Colour::Silver => [190, 195, 200],
        }
    }

    /// The digit this colour stands for, if it is a digit colour.
    pub fn digit(self) -> Option<u32> {
        Colour::ALL[..10].iter().position(|c| *c == self).map(|d| d as u32)
    }

    fn from_digit(d: u32) -> Colour {
        Colour::ALL[d as usize]
    }

    /// The power of ten this colour means as a multiplier.
    fn exponent(self) -> i32 {
        match self {
            Colour::Gold => -1,
            Colour::Silver => -2,
            c => c.digit().unwrap_or(0) as i32,
        }
    }

    fn from_exponent(e: i32) -> Option<Colour> {
        match e {
            -2 => Some(Colour::Silver),
            -1 => Some(Colour::Gold),
            0..=9 => Some(Colour::from_digit(e as u32)),
            _ => None,
        }
    }

    /// Tolerance in percent, if this colour can be a tolerance band.
    pub fn tolerance(self) -> Option<f64> {
        match self {
            Colour::Brown => Some(1.),
            Colour::Red => Some(2.),
            Colour::Green => Some(0.5),
            Colour::Blue => Some(0.25),
            Colour::Violet => Some(0.1),
            Colour::Grey => Some(0.05),
            Colour::Gold => Some(5.),
            Colour::Silver => Some(10.),
            _ => None,
        }
    }
}

/// Read a typed value such as "4k7", "4.7k", "220R", "1M", "0R" or "330 Ω, 5%".
pub fn parse_ohms(text: &str) -> Option<f64> {
    parse_si(text).filter(|v| v.is_finite() && *v >= 0.)
}

/// The bands for a value: 4 bands (two digits, multiplier, gold 5%) or
/// 5 bands (three digits, multiplier, brown 1%). `None` when the value can't
/// be written exactly. 0 Ω is a single black band.
pub fn value_to_bands(ohms: f64, bands: usize) -> Option<Vec<Colour>> {
    if !(bands == 4 || bands == 5) || !ohms.is_finite() || ohms < 0. {
        return None;
    }
    if ohms == 0. {
        return Some(vec![Colour::Black]);
    }
    let digits = bands - 2;
    let (lo, hi) = (10f64.powi(digits as i32 - 1), 10f64.powi(digits as i32) - 1.);
    for e in -2..=9 {
        let scale = 10f64.powi(e);
        let m = (ohms / scale).round();
        if m < lo || m > hi || (m * scale - ohms).abs() > ohms * 1e-9 {
            continue;
        }
        let mut m = m as u32;
        let mut out = vec![Colour::Black; digits];
        for slot in out.iter_mut().rev() {
            *slot = Colour::from_digit(m % 10);
            m /= 10;
        }
        out.push(Colour::from_exponent(e)?);
        out.push(if bands == 4 { Colour::Gold } else { Colour::Brown });
        return Some(out);
    }
    None
}

/// The value and tolerance (percent) a set of bands means. Takes 1 band (a
/// lone black is 0 Ω), 3 (20%), 4 or 5 bands.
pub fn bands_to_value(bands: &[Colour]) -> Result<(f64, f64), String> {
    if bands == [Colour::Black] {
        return Ok((0., 0.));
    }
    let (digits, tolerance) = match bands.len() {
        3 => (2, 20.),
        4 | 5 => {
            let last = bands[bands.len() - 1];
            let t = last.tolerance().ok_or_else(|| {
                format!("{} can't be the last band. Tolerance is gold, silver, brown, red, green, blue, violet or grey.", last.name())
            })?;
            (bands.len() - 2, t)
        }
        _ => return Err("Pick 4 or 5 bands.".into()),
    };
    let mut mantissa = 0u32;
    for (n, c) in bands[..digits].iter().enumerate() {
        let d = c
            .digit()
            .ok_or_else(|| format!("{} can't be digit band {}. Digits are black to white.", c.name(), n + 1))?;
        mantissa = mantissa * 10 + d;
    }
    if bands[0] == Colour::Black {
        return Err("The first band can't be black. Only a single black band means 0 Ω.".into());
    }
    let e = bands[digits].exponent();
    let ohms = if e >= 0 { mantissa as f64 * 10f64.powi(e) } else { mantissa as f64 / 10f64.powi(-e) };
    Ok((ohms, tolerance))
}

/// "brown black orange gold".
pub fn bands_text(bands: &[Colour]) -> String {
    bands.iter().map(|c| c.name()).collect::<Vec<_>>().join(" ")
}

/// "10 kΩ ±5%".
pub fn value_with_tolerance(ohms: f64, tolerance: f64) -> String {
    if tolerance == 0. {
        ohms_text(ohms)
    } else {
        format!("{} ±{}%", ohms_text(ohms), tolerance)
    }
}

#[cfg(test)]
mod tests {
    use super::Colour::*;
    use super::*;

    #[test]
    fn typed_values_parse() {
        assert_eq!(parse_ohms("10k"), Some(10_000.));
        assert_eq!(parse_ohms("4k7"), Some(4700.));
        assert_eq!(parse_ohms("4.7k"), Some(4700.));
        assert_eq!(parse_ohms("220R"), Some(220.));
        assert_eq!(parse_ohms("1M"), Some(1e6));
        assert_eq!(parse_ohms("0R"), Some(0.));
        assert_eq!(parse_ohms("0.47 Ω"), Some(0.47));
        assert_eq!(parse_ohms("LED"), None);
    }

    #[test]
    fn four_band_values() {
        assert_eq!(value_to_bands(10_000., 4), Some(vec![Brown, Black, Orange, Gold]));
        assert_eq!(value_to_bands(4700., 4), Some(vec![Yellow, Violet, Red, Gold]));
        assert_eq!(value_to_bands(220., 4), Some(vec![Red, Red, Brown, Gold]));
        assert_eq!(value_to_bands(1e6, 4), Some(vec![Brown, Black, Green, Gold]));
        assert_eq!(value_to_bands(4.7, 4), Some(vec![Yellow, Violet, Gold, Gold]));
        assert_eq!(value_to_bands(0.47, 4), Some(vec![Yellow, Violet, Silver, Gold]));
    }

    #[test]
    fn zero_ohm_is_one_black_band() {
        assert_eq!(value_to_bands(0., 4), Some(vec![Black]));
        assert_eq!(bands_to_value(&[Black]), Ok((0., 0.)));
    }

    #[test]
    fn five_band_values() {
        assert_eq!(value_to_bands(1000., 5), Some(vec![Brown, Black, Black, Brown, Brown]));
        assert_eq!(bands_to_value(&[Brown, Black, Black, Brown, Brown]), Ok((1000., 1.)));
    }

    #[test]
    fn values_that_do_not_fit_give_none() {
        assert_eq!(value_to_bands(1234., 4), None);
        assert!(value_to_bands(1230., 5).is_some());
        assert_eq!(value_to_bands(0.1, 5), None);
        assert_eq!(value_to_bands(1e12, 4), None);
        assert_eq!(value_to_bands(0.001, 4), None);
        assert_eq!(value_to_bands(-5., 4), None);
        assert_eq!(value_to_bands(100., 6), None);
    }

    #[test]
    fn bands_read_back() {
        assert_eq!(bands_to_value(&[Brown, Black, Orange, Gold]), Ok((10_000., 5.)));
        assert_eq!(bands_to_value(&[Yellow, Violet, Red, Gold]), Ok((4700., 5.)));
        assert_eq!(bands_to_value(&[Yellow, Violet, Silver, Gold]), Ok((0.47, 5.)));
        assert_eq!(bands_to_value(&[Brown, Black, Green, Silver]), Ok((1e6, 10.)));
        assert_eq!(bands_to_value(&[Red, Red, Brown]), Ok((220., 20.)));
    }

    #[test]
    fn bad_bands_give_plain_errors() {
        let e = bands_to_value(&[Gold, Black, Red, Gold]).unwrap_err();
        assert!(e.contains("gold can't be digit band 1"), "{e}");
        assert!(bands_to_value(&[Black, Brown, Red, Gold]).is_err());
        assert!(bands_to_value(&[Brown, Black, Red, Orange]).unwrap_err().contains("last band"));
        assert!(bands_to_value(&[Brown, Black]).is_err());
        assert!(bands_to_value(&[]).is_err());
    }

    #[test]
    fn e24_round_trips() {
        const E24: [f64; 24] = [
            10., 11., 12., 13., 15., 16., 18., 20., 22., 24., 27., 30., 33., 36., 39., 43., 47., 51., 56., 62., 68., 75.,
            82., 91.,
        ];
        for decade in -2..=7 {
            for e in E24 {
                let ohms = e * 10f64.powi(decade);
                let four = value_to_bands(ohms, 4).unwrap_or_else(|| panic!("4-band {ohms}"));
                let (back, t) = bands_to_value(&four).unwrap();
                assert!((back - ohms).abs() <= ohms * 1e-9, "{ohms} came back as {back}");
                assert_eq!(t, 5.);
                if ohms < 1. {
                    continue; // 5 bands start at 1.00 Ω
                }
                let five = value_to_bands(ohms, 5).unwrap_or_else(|| panic!("5-band {ohms}"));
                let (back, t) = bands_to_value(&five).unwrap();
                assert!((back - ohms).abs() <= ohms * 1e-9, "{ohms} came back as {back}");
                assert_eq!(t, 1.);
            }
        }
    }
}
