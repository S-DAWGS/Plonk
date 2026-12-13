//! Parts report: one CSV row per body, for a maker space or for comparing
//! designs. No kernel here; the app measures each body and passes the numbers in.

/// PLA density in g/cm³, for the mass estimate.
pub const PLA_DENSITY_G_CM3: f64 = 1.24;

/// One body's measurements. Sizes in mm, volume in mm³, area in mm².
#[derive(Clone, Debug, PartialEq)]
pub struct PartRow {
    pub name: String,
    pub layer: String,
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    pub volume_mm3: f64,
    pub surface_mm2: f64,
    pub hidden: bool,
}

const HEADER: &str = "name,layer,width_mm,depth_mm,height_mm,volume_cm3,surface_cm2,pla_mass_g,hidden";

/// Quote a field when it holds a comma, quote, or line break (RFC 4180).
fn field(text: &str) -> String {
    if text.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// A finite number, with a negative zero turned into plain zero.
fn clean(value: f64) -> f64 {
    if value.is_finite() && value != 0. { value } else { 0. }
}

/// The report text: a header, a row per body, then a TOTAL row. Lines end in CRLF.
pub fn write_parts_report(rows: &[PartRow]) -> String {
    let mut out = String::new();
    out.push_str(HEADER);
    out.push_str("\r\n");
    let (mut volume, mut surface, mut mass) = (0., 0., 0.);
    for row in rows {
        let cm3 = clean(row.volume_mm3) / 1000.;
        let cm2 = clean(row.surface_mm2) / 100.;
        let grams = cm3 * PLA_DENSITY_G_CM3;
        volume += cm3;
        surface += cm2;
        mass += grams;
        out.push_str(&format!(
            "{},{},{:.2},{:.2},{:.2},{:.3},{:.3},{:.1},{}\r\n",
            field(&row.name),
            field(&row.layer),
            clean(row.width_mm),
            clean(row.depth_mm),
            clean(row.height_mm),
            cm3,
            cm2,
            grams,
            if row.hidden { "yes" } else { "no" },
        ));
    }
    out.push_str(&format!("TOTAL,,,,,{volume:.3},{surface:.3},{mass:.1},\r\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, hidden: bool) -> PartRow {
        PartRow {
            name: name.into(),
            layer: "Parts".into(),
            width_mm: 20.,
            depth_mm: 10.5,
            height_mm: 5.123,
            volume_mm3: 1000.,
            surface_mm2: 500.,
            hidden,
        }
    }

    #[test]
    fn empty_scene_is_header_and_zero_total() {
        let text = write_parts_report(&[]);
        assert_eq!(
            text,
            "name,layer,width_mm,depth_mm,height_mm,volume_cm3,surface_cm2,pla_mass_g,hidden\r\n\
             TOTAL,,,,,0.000,0.000,0.0,\r\n"
        );
    }

    #[test]
    fn units_and_rounding() {
        let text = write_parts_report(&[row("Plate", false)]);
        let line = text.lines().nth(1).unwrap();
        // 1000 mm³ = 1 cm³ -> 1.24 g; 500 mm² = 5 cm².
        assert_eq!(line, "Plate,Parts,20.00,10.50,5.12,1.000,5.000,1.2,no");
    }

    #[test]
    fn many_bodies_and_total() {
        let mut second = row("Lid", true);
        second.volume_mm3 = 2500.;
        second.surface_mm2 = 1250.;
        let text = write_parts_report(&[row("Base", false), second]);
        let lines: Vec<_> = text.split("\r\n").collect();
        assert_eq!(lines.len(), 5); // header, 2 rows, total, empty tail
        assert!(lines[2].ends_with(",yes"));
        // 3.5 cm³, 17.5 cm², 4.34 g
        assert_eq!(lines[3], "TOTAL,,,,,3.500,17.500,4.3,");
        assert_eq!(lines[4], "");
    }

    #[test]
    fn names_with_comma_and_quote_are_quoted() {
        let text = write_parts_report(&[row("Arm, left", false), row("The \"big\" one", false)]);
        let lines: Vec<_> = text.split("\r\n").collect();
        assert!(lines[1].starts_with("\"Arm, left\",Parts,"));
        assert!(lines[2].starts_with("\"The \"\"big\"\" one\",Parts,"));
    }

    #[test]
    fn every_line_ends_crlf_and_bad_numbers_become_zero() {
        let mut bad = row("Odd", false);
        bad.width_mm = f64::NAN;
        bad.volume_mm3 = -0.0;
        let text = write_parts_report(&[bad]);
        assert!(!text.replace("\r\n", "").contains(['\r', '\n']));
        assert!(text.contains("Odd,Parts,0.00,10.50,5.12,0.000,5.000,0.0,no"));
    }
}
