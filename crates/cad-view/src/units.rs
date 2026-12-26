#![allow(dead_code)] // helpers are adopted panel by panel

//! One place for how numbers with units are shown in panels.
//! Non-finite values show as "—".

const DASH: &str = "—";

/// Format with a fixed number of decimals, then drop trailing zeros ("12.50" -> "12.5").
fn trimmed(v: f64, dp: usize) -> String {
    let s = format!("{v:.dp$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s };
    if s == "-0" { "0".to_owned() } else { s }
}

/// Smart decimals: 100 or more shows no decimals, 10 or more shows 1, less shows 2.
fn smart(v: f64) -> String {
    let a = v.abs();
    trimmed(v, if a >= 100. { 0 } else if a >= 10. { 1 } else { 2 })
}

/// "12.5 mm"
pub fn mm(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    format!("{} mm", smart(v))
}

/// "12.5 mm²"
pub fn mm2(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    format!("{} mm²", smart(v))
}

/// Volume given in cubic centimetres: "12.5 cm³"
pub fn cm3(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    format!("{} cm³", smart(v))
}

/// Volume given in cubic millimetres, shown as cm³ from 1000 mm³ up, else mm³.
pub fn volume_mm3(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    if v.abs() >= 1000. { cm3(v / 1000.) } else { format!("{} mm³", smart(v)) }
}

/// "45.0°" (one decimal, no space)
pub fn deg(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    format!("{}°", trimmed_fixed(v, 1))
}

fn trimmed_fixed(v: f64, dp: usize) -> String {
    let s = format!("{v:.dp$}");
    if s.trim_start_matches('-').chars().all(|c| c == '0' || c == '.') { format!("{:.dp$}", 0.0) } else { s }
}

/// "78 °C" (up to one decimal, trailing zero dropped)
pub fn celsius(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    format!("{} °C", trimmed(v, 1))
}

/// "12.5 g"
pub fn grams(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    format!("{} g", smart(v))
}

/// "S$1.20" (negative: "-S$1.20")
pub fn sgd(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    let s = format!("{:.2}", v.abs());
    if v < 0. && s != "0.00" { format!("-S${s}") } else { format!("S${s}") }
}

/// "1.5 W", or "250 mW" below one watt.
pub fn watts(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    if v != 0. && v.abs() < 1. { format!("{} mW", smart(v * 1000.)) } else { format!("{} W", smart(v)) }
}

/// "0.5 A", or "250 mA" below one amp.
pub fn amps(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    if v != 0. && v.abs() < 1. { format!("{} mA", smart(v * 1000.)) } else { format!("{} A", smart(v)) }
}

/// "470 Ω", "4.7 kΩ", "1 MΩ"
pub fn ohms(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    let a = v.abs();
    if a >= 1e6 { format!("{} MΩ", trimmed(v / 1e6, 2)) }
    else if a >= 1e3 { format!("{} kΩ", trimmed(v / 1e3, 2)) }
    else { format!("{} Ω", trimmed(v, 2)) }
}

/// Input is a fraction 0..1 or already a percent? This takes a percent: 45.0 -> "45%".
pub fn percent(v: f64) -> String {
    if !v.is_finite() { return DASH.into(); }
    format!("{}%", trimmed(v, 1))
}

/// Input in minutes: "45 min", "2 h", "2 h 5 min".
pub fn minutes_hours(minutes: f64) -> String {
    if !minutes.is_finite() { return DASH.into(); }
    let total = minutes.abs().round() as u64;
    let sign = if minutes < 0. && total > 0 { "-" } else { "" };
    let (h, m) = (total / 60, total % 60);
    match (h, m) {
        (0, m) => format!("{sign}{m} min"),
        (h, 0) => format!("{sign}{h} h"),
        (h, m) => format!("{sign}{h} h {m} min"),
    }
}

/// One style for section and panel titles inside side panels.
pub fn section_header(ui: &mut egui::Ui, title: &str) {
    ui.add_space(4.);
    ui.label(egui::RichText::new(title).strong().size(15.));
    ui.add_space(2.);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mm_smart_decimals() {
        assert_eq!(mm(12.5), "12.5 mm");
        assert_eq!(mm(12.0), "12 mm");
        assert_eq!(mm(3.14259), "3.14 mm");
        assert_eq!(mm(3.0), "3 mm");
        assert_eq!(mm(99.96), "100 mm"); // rounds at the 1 dp step first
        assert_eq!(mm(250.4), "250 mm");
        assert_eq!(mm(0.0), "0 mm");
        assert_eq!(mm(-0.0), "0 mm");
        assert_eq!(mm(-12.5), "-12.5 mm");
        assert_eq!(mm(-0.001), "0 mm");
        assert_eq!(mm(f64::NAN), "—");
        assert_eq!(mm(f64::INFINITY), "—");
        assert_eq!(mm(1e12), "1000000000000 mm");
    }

    #[test]
    fn area_and_volume() {
        assert_eq!(mm2(42.25), "42.2 mm²");
        assert_eq!(mm2(f64::NAN), "—");
        assert_eq!(cm3(1.5), "1.5 cm³");
        assert_eq!(cm3(0.0), "0 cm³");
        assert_eq!(volume_mm3(500.0), "500 mm³");
        assert_eq!(volume_mm3(2500.0), "2.5 cm³");
        assert_eq!(volume_mm3(-2500.0), "-2.5 cm³");
    }

    #[test]
    fn degrees_one_style() {
        assert_eq!(deg(45.0), "45.0°");
        assert_eq!(deg(-12.34), "-12.3°");
        assert_eq!(deg(0.0), "0.0°");
        assert_eq!(deg(-0.01), "0.0°");
        assert_eq!(deg(f64::NAN), "—");
        assert!(!deg(90.0).contains(' '));
    }

    #[test]
    fn temperature() {
        assert_eq!(celsius(78.0), "78 °C");
        assert_eq!(celsius(78.46), "78.5 °C");
        assert_eq!(celsius(-5.0), "-5 °C");
        assert_eq!(celsius(0.0), "0 °C");
        assert_eq!(celsius(f64::NAN), "—");
    }

    #[test]
    fn weight_and_money() {
        assert_eq!(grams(12.5), "12.5 g");
        assert_eq!(grams(0.0), "0 g");
        assert_eq!(grams(1234.5), "1234 g");
        assert_eq!(grams(f64::NAN), "—");
        assert_eq!(sgd(1.2), "S$1.20");
        assert_eq!(sgd(0.0), "S$0.00");
        assert_eq!(sgd(-3.456), "-S$3.46");
        assert_eq!(sgd(-0.001), "S$0.00");
        assert_eq!(sgd(1_000_000.0), "S$1000000.00");
        assert_eq!(sgd(f64::NAN), "—");
    }

    #[test]
    fn electrical() {
        assert_eq!(watts(1.5), "1.5 W");
        assert_eq!(watts(0.25), "250 mW");
        assert_eq!(watts(0.0), "0 W");
        assert_eq!(watts(f64::NAN), "—");
        assert_eq!(amps(2.0), "2 A");
        assert_eq!(amps(0.02), "20 mA");
        assert_eq!(amps(f64::INFINITY), "—");
        assert_eq!(ohms(470.0), "470 Ω");
        assert_eq!(ohms(4700.0), "4.7 kΩ");
        assert_eq!(ohms(1_000_000.0), "1 MΩ");
        assert_eq!(ohms(0.0), "0 Ω");
        assert_eq!(ohms(-4700.0), "-4.7 kΩ");
        assert_eq!(ohms(f64::NAN), "—");
    }

    #[test]
    fn percent_and_time() {
        assert_eq!(percent(45.0), "45%");
        assert_eq!(percent(12.34), "12.3%");
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(f64::NAN), "—");
        assert_eq!(minutes_hours(0.0), "0 min");
        assert_eq!(minutes_hours(45.0), "45 min");
        assert_eq!(minutes_hours(120.0), "2 h");
        assert_eq!(minutes_hours(125.0), "2 h 5 min");
        assert_eq!(minutes_hours(-30.0), "-30 min");
        assert_eq!(minutes_hours(f64::NAN), "—");
        assert_eq!(minutes_hours(600_000.0), "10000 h");
    }

    #[test]
    fn section_header_runs() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| section_header(ui, "Align"));
        });
    }
}
