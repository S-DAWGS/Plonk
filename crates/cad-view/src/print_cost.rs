//! What a print costs in SGD: filament plus the electricity the printer uses.
//! The prices are remembered between launches, like the print profile.

/// Prices the estimate uses. All editable in the 3D Print panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CostSettings {
    /// A 1 kg spool, S$.
    pub price_per_kg: f64,
    /// What the printer draws while printing, W.
    pub printer_watts: f64,
    /// Electricity tariff, S$ per kWh.
    pub price_per_kwh: f64,
}

impl Default for CostSettings {
    fn default() -> Self {
        Self {
            price_per_kg: 25.,
            printer_watts: 120.,
            price_per_kwh: 0.30,
        }
    }
}

/// An estimate in whole cents' worth of dollars. `total` is the sum of the
/// two rounded parts, so the line on screen always adds up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cost {
    pub filament: f64,
    pub power: f64,
    pub total: f64,
}

/// Filament available after using `needed_g` from the spool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RemainingFilament {
    pub remaining_g: f64,
    pub fits: bool,
    pub below_reserve: bool,
}

pub const FILAMENT_RESERVE_G: f64 = 10.;

/// Check a user-entered spool amount against a sliced job. Blank input is optional.
pub fn remaining_filament(spool_g: &str, needed_g: f64) -> Result<Option<RemainingFilament>, &'static str> {
    let text = spool_g.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let available = text.parse::<f64>().ok()
        .filter(|g| g.is_finite() && *g >= 0.)
        .ok_or("Enter a weight of zero or more in grams.")?;
    if !needed_g.is_finite() || needed_g < 0. {
        return Err("The sliced filament estimate is invalid.");
    }
    let remaining_g = available - needed_g;
    Ok(Some(RemainingFilament {
        remaining_g,
        fits: remaining_g >= 0.,
        below_reserve: (0. ..FILAMENT_RESERVE_G).contains(&remaining_g),
    }))
}

/// A requested copy count, defaulting to one when the field is empty or invalid.
pub fn copy_count(text: &str) -> u32 {
    text.trim().parse::<u32>().ok().filter(|n| *n > 0).unwrap_or(1)
}

fn cents(value: f64) -> f64 {
    (value * 100.).round() / 100.
}

/// Cost of `grams` of filament and `seconds` of printing.
pub fn estimate(grams: f64, seconds: u64, settings: &CostSettings) -> Cost {
    let filament = cents(grams.max(0.) / 1000. * settings.price_per_kg.max(0.));
    let kwh = settings.printer_watts.max(0.) * seconds as f64 / 3600. / 1000.;
    let power = cents(kwh * settings.price_per_kwh.max(0.));
    Cost {
        filament,
        power,
        total: cents(filament + power),
    }
}

/// Allocate the rounded filament total across parts by their sliced filament weights.
/// Remainder cents go to the parts with the largest fractional cent, so the
/// displayed per-part costs always add up to the whole-print filament cost.
pub fn part_filament_costs(weights_g: &[f64], settings: &CostSettings) -> Vec<f64> {
    let total_g: f64 = weights_g.iter().map(|g| g.max(0.)).sum();
    if total_g <= 0. {
        return vec![0.; weights_g.len()];
    }
    let total_cents = (cents(total_g / 1000. * settings.price_per_kg.max(0.)) * 100.) as i64;
    let exact: Vec<f64> = weights_g.iter().map(|g| g.max(0.) / total_g * total_cents as f64).collect();
    let mut allocated: Vec<i64> = exact.iter().map(|c| c.floor() as i64).collect();
    let mut order: Vec<usize> = (0..exact.len()).collect();
    order.sort_by(|&a, &b| (exact[b] - allocated[b] as f64).total_cmp(&(exact[a] - allocated[a] as f64)));
    for i in order.into_iter().take((total_cents - allocated.iter().sum::<i64>()).max(0) as usize) {
        allocated[i] += 1;
    }
    allocated.into_iter().map(|c| c as f64 / 100.).collect()
}

/// Cost of a batch from a single-part slice result.
pub fn estimate_batch(grams: f64, seconds: u64, copies: u32, settings: &CostSettings) -> Cost {
    estimate(grams.max(0.) * copies as f64, seconds.saturating_mul(copies as u64), settings)
}

impl Cost {
    /// "About S$1.84 (filament S$1.60, power S$0.24)".
    pub fn summary(&self) -> String {
        format!(
            "About {} (filament {}, power {})",
            crate::units::sgd(self.total), crate::units::sgd(self.filament), crate::units::sgd(self.power)
        )
    }
}

impl CostSettings {
    fn from_text(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let Ok(v) = value.trim().parse::<f64>() else {
                continue;
            };
            if !v.is_finite() || v < 0. {
                continue;
            }
            match key.trim() {
                "price_per_kg" => s.price_per_kg = v,
                "printer_watts" => s.printer_watts = v,
                "price_per_kwh" => s.price_per_kwh = v,
                _ => {}
            }
        }
        s
    }

    fn to_text(self) -> String {
        format!(
            "price_per_kg={}\nprinter_watts={}\nprice_per_kwh={}\n",
            self.price_per_kg, self.printer_watts, self.price_per_kwh
        )
    }

    /// The prices chosen last time, or the defaults.
    pub fn load() -> Self {
        std::fs::read_to_string(file()).map_or_else(|_| Self::default(), |t| Self::from_text(&t))
    }

    /// Remember these prices. A failure only costs the memory.
    pub fn save(&self) {
        let file = file();
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = std::fs::write(file, self.to_text());
    }

    /// The three editable prices. Returns true when one changed.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        let before = *self;
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.price_per_kg).prefix("S$").suffix(" / kg").speed(0.5).clamp_range(0. ..=500.))
                .on_hover_text("Filament price per kg");
            ui.add(egui::DragValue::new(&mut self.printer_watts).suffix(" W").speed(1.).clamp_range(0. ..=2000.))
                .on_hover_text("Printer power while printing");
            ui.add(egui::DragValue::new(&mut self.price_per_kwh).prefix("S$").suffix(" / kWh").speed(0.01).clamp_range(0. ..=5.))
                .on_hover_text("Electricity price per kWh");
        });
        *self != before
    }
}

fn file() -> std::path::PathBuf {
    crate::recovery::application_data().join("print-cost.txt")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filament_plus_power_in_dollars() {
        // 64 g at S$25/kg = S$1.60; 2 h at 120 W = 0.24 kWh at S$0.30 = S$0.072.
        let c = estimate(64., 7200, &CostSettings::default());
        assert_eq!(c.filament, 1.60);
        assert_eq!(c.power, 0.07);
        assert_eq!(c.total, 1.67);
        assert_eq!(
            c.summary(),
            "About S$1.67 (filament S$1.60, power S$0.07)"
        );
    }

    #[test]
    fn rounds_each_part_to_the_cent_and_the_total_adds_up() {
        // 10 h at 120 W = 1.2 kWh = S$0.36 exactly; 3.3 g = S$0.0825 -> S$0.08.
        let c = estimate(3.3, 36_000, &CostSettings::default());
        assert_eq!((c.filament, c.power, c.total), (0.08, 0.36, 0.44));
        // Half a cent rounds up.
        let s = CostSettings { price_per_kg: 10., ..Default::default() };
        assert_eq!(estimate(0.5, 0, &s).filament, 0.01);
    }

    #[test]
    fn nothing_printed_costs_nothing_and_bad_prices_do_not_go_negative() {
        assert_eq!(estimate(0., 0, &CostSettings::default()).total, 0.);
        let bad = CostSettings { price_per_kg: -5., printer_watts: -1., price_per_kwh: -1. };
        assert_eq!(estimate(50., 3600, &bad).total, 0.);
    }

    #[test]
    fn part_costs_add_to_total_and_zero_weight_parts_cost_zero() {
        let weights = [20., 0., 10.];
        let costs = part_filament_costs(&weights, &CostSettings::default());
        assert_eq!(costs, [0.50, 0., 0.25]);
        assert_eq!(costs.iter().sum::<f64>(), estimate(30., 0, &CostSettings::default()).filament);
        assert_eq!(part_filament_costs(&[0., 0.], &CostSettings::default()), [0., 0.]);
    }

    #[test]
    fn prices_are_remembered_as_text() {
        let s = CostSettings { price_per_kg: 31.5, printer_watts: 200., price_per_kwh: 0.28 };
        assert_eq!(CostSettings::from_text(&s.to_text()), s);
        assert_eq!(CostSettings::from_text("junk\nprice_per_kg=abc\nprinter_watts=-3"), CostSettings::default());
    }

    #[test]
    fn remaining_filament_reports_fit_shortage_and_reserve() {
        assert_eq!(remaining_filament("50", 50.).unwrap(), Some(RemainingFilament { remaining_g: 0., fits: true, below_reserve: true }));
        assert_eq!(remaining_filament("49", 50.).unwrap(), Some(RemainingFilament { remaining_g: -1., fits: false, below_reserve: false }));
        assert_eq!(remaining_filament("60", 50.).unwrap(), Some(RemainingFilament { remaining_g: 10., fits: true, below_reserve: false }));
        assert!(remaining_filament("NaN", 5.).is_err());
        assert!(remaining_filament("-1", 5.).is_err());
        assert!(remaining_filament("5", f64::NAN).is_err());
        assert_eq!(remaining_filament("", 5.).unwrap(), None);
    }

    #[test]
    fn batch_scales_filament_and_power_and_rounds_to_sgd_cents() {
        let settings = CostSettings::default();
        // Fixed slice: 3.3 g and 10 hours per copy; each line rounds to cents.
        let c = estimate_batch(3.3, 36_000, 3, &settings);
        assert_eq!((c.filament, c.power, c.total), (0.25, 1.08, 1.33));
    }

    #[test]
    fn copy_count_defaults_to_one_for_zero_or_invalid_input() {
        assert_eq!(copy_count("3"), 3);
        assert_eq!(copy_count("0"), 1);
        assert_eq!(copy_count(""), 1);
        assert_eq!(copy_count("many"), 1);
        assert_eq!(copy_count("4294967296"), 1);
    }
}
