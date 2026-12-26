//! Read-only wiring handoff from the actual schematic netlist. Not an inferred
//! device pinout or electrical validation.
use super::{rail, Rule, Schematic};
use std::collections::{BTreeMap, BTreeSet};

/// A cell for tab-separated clipboard text. Embedded line breaks/control
/// characters cannot add rows or columns; quotes are escaped and spreadsheet
/// expressions are forced to text, including after leading whitespace.
pub(crate) fn spreadsheet_cell(value: &str) -> String {
    let flat: String = value.chars().map(|c| {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c }
    }).collect();
    let formula = value.chars().next().is_some_and(char::is_control)
        || flat.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '\u{feff}' | '\u{200b}' | '\u{2060}'))
            .starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠']);
    let safe = if formula { format!("'{flat}") } else { flat };
    if safe.contains('"') { format!("\"{}\"", safe.replace('"', "\"\"")) } else { safe }
}

impl Schematic {
    /// All current named or connected netlist members, one physical symbol pin
    /// per row. No guessed pin names, values, inferred wiring or ERC pass claim.
    pub fn wiring_text(&self) -> Result<String, String> {
        let mut nets = self.netlist().nets;
        if nets.is_empty() {
            return Err("No connected or named nets to copy.".into());
        }
        nets.sort();
        let mut names = BTreeSet::new();
        let mut text_names = BTreeSet::new();
        for (name, _) in &nets {
            if !names.insert(name) {
                return Err(format!("Separate connections share net name {name}. Rename the matching label before copying the wiring table."));
            }
            if !text_names.insert(spreadsheet_cell(name)) {
                return Err("Separate net names become identical in spreadsheet text. Rename the matching labels before copying.".into());
            }
        }
        // Multiple explicit names on the same connection are also ambiguous.
        if self.erc().iter().any(|issue| issue.rule == Rule::ConflictingNetNames) {
            return Err("Conflicting net names: resolve the labels in ERC before copying the wiring table.".into());
        }
        let mut pins = BTreeMap::new();
        for symbol in self.symbols.iter().filter(|s| !rail(&s.part)) {
            for pin in symbol.pins() {
                let key = (symbol.reference.clone(), pin.number);
                if pins.insert(key.clone(), (symbol, pin.name)).is_some() {
                    return Err(format!("Ambiguous schematic pin {}.{}; fix duplicate references before copying.", key.0, key.1));
                }
            }
        }
        let mut members_seen = BTreeSet::new();
        let mut text_members_seen = BTreeSet::new();
        let mut table = String::from("Net\tReference\tPin number\tPin name\tValue\tUsed for\n");
        for (name, mut members) in nets {
            members.sort();
            for member in members {
                if !members_seen.insert(member.clone()) {
                    return Err(format!("Schematic pin {}.{} appears in more than one connection.", member.0, member.1));
                }
                let Some((symbol, pin_name)) = pins.get(&member) else {
                    return Err(format!("Could not find schematic pin {}.{}.", member.0, member.1));
                };
                if !text_members_seen.insert((spreadsheet_cell(&member.0), spreadsheet_cell(&member.1))) {
                    return Err("Separate pins become identical in spreadsheet text. Fix their references before copying.".into());
                }
                let fields = [
                    name.as_str(), member.0.as_str(), member.1.as_str(), *pin_name,
                    symbol.value.as_str(), symbol.purpose.as_str(),
                ].map(spreadsheet_cell);
                table.push_str(&fields.join("\t"));
                table.push('\n');
            }
        }
        Ok(table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(s: &Schematic, index: usize, number: &str) -> crate::Point {
        let symbol = &s.symbols[index];
        symbol.pin_at(&symbol.pins().into_iter().find(|pin| pin.number == number).unwrap())
    }

    #[test]
    fn wiring_text_reports_actual_named_auto_and_power_members_and_safe_fields() {
        let mut s = Schematic::default();
        for (part, at) in [
            ("ESP32_DevKitC", [0,0]), ("R_0805", [40,35]),
            ("R_0805", [80,0]), ("R_0805", [110,0]),
        ] {
            s.place(part, at).unwrap();
        }
        s.labels.insert(pin(&s, 0, "25"), "PUMP_ENABLE".into());
        s.labels.insert(pin(&s, 1, "1"), "PUMP_ENABLE".into());
        s.wire(pin(&s, 2, "2"), pin(&s, 3, "1"));
        s.place("GND", pin(&s, 1, "2")).unwrap();
        s.symbols[0].purpose = "Pump control".into();
        s.symbols[1].value = "=1+2".into();
        s.symbols[1].purpose = "filter\tline\n\"quoted\"".into();
        let before = s.clone();
        let text = s.wiring_text().unwrap();
        assert_eq!(s.wiring_text().unwrap(), text);
        assert_eq!(text.lines().count(), 6);
        assert!(text.lines().all(|line| line.split('\t').count() == 6));
        assert!(text.contains("PUMP_ENABLE\tU1\t25\tIO21\t"));
        assert!(text.contains("PUMP_ENABLE\tR1\t1\t\t'=1+2\t\"filter line \"\"quoted\"\"\""));
        assert!(text.contains("GND\tR1\t2\t"));
        assert!(text.contains("N$R2.2\tR2\t2\t"));
        assert!(text.contains("N$R2.2\tR3\t1\t"));
        assert!(!text.contains("IO36"));
        assert_eq!(s, before);
    }

    #[test]
    fn wiring_text_refuses_ambiguous_names_or_empty_lists() {
        let mut s = Schematic::default();
        assert!(s.wiring_text().is_err());
        for x in [0, 40, 80] { s.place("R_0805", [x, 0]).unwrap(); }
        s.wire(pin(&s,0,"2"),pin(&s,1,"1"));
        let auto = s.netlist().nets[0].0.clone();
        s.labels.insert(pin(&s,2,"1"), auto.clone());
        assert!(s.wiring_text().unwrap_err().contains("net name"));
        s.labels.insert(pin(&s,2,"1"), "OTHER".into());
        assert!(s.wiring_text().is_ok());
        s.labels.insert(pin(&s,1,"1"), "FIRST".into());
        s.labels.insert(pin(&s,0,"2"), "SECOND".into());
        assert!(s.wiring_text().unwrap_err().contains("net names"));
    }

    #[test]
    fn wiring_text_refuses_names_that_would_merge_in_spreadsheet_text() {
        let mut s = Schematic::default();
        s.place("R_0805", [0,0]).unwrap();
        s.place("R_0805", [40,0]).unwrap();
        for (a, b) in [("A\tB", "A B"), ("=A", "'=A")] {
            s.labels.insert(pin(&s,0,"1"), a.into());
            s.labels.insert(pin(&s,1,"1"), b.into());
            let nets = s.netlist();
            assert_eq!(nets.nets.len(), 2);
            assert_ne!(nets.nets[0].0, nets.nets[1].0);
            assert!(s.wiring_text().unwrap_err().contains("identical in spreadsheet text"));
        }
    }

    #[test]
    fn spreadsheet_cells_protect_formulas_quotes_and_row_boundaries() {
        assert_eq!(spreadsheet_cell(" =1+2"), "' =1+2");
        assert_eq!(spreadsheet_cell("\t@SUM(1,2)"), "' @SUM(1,2)");
        assert_eq!(spreadsheet_cell("-5V"), "'-5V");
        assert_eq!(spreadsheet_cell("\u{feff}=X"), "'\u{feff}=X");
        assert_eq!(spreadsheet_cell("a\t\"b\"\r\nc"), "\"a \"\"b\"\"  c\"");
        assert_eq!(spreadsheet_cell(""), "");
        assert_eq!(spreadsheet_cell("IO21"), "IO21");
    }
}
