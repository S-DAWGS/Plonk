use crate::{rail, Issue, Point, Rule, Schematic};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Power,
    Ground,
}

/// Pin roles for common power connectors supported by the schematic library.
fn role(part: &str, pin: &str) -> Option<Role> {
    match (part, pin) {
        ("BarrelJack", "1")
        | ("USB_C_Power", "A9" | "B9")
        | ("JST_PH_2" | "TerminalBlock_2", "1") => Some(Role::Power),
        ("BarrelJack", "2")
        | ("USB_C_Power", "A12" | "B12")
        | ("JST_PH_2" | "TerminalBlock_2", "2") => Some(Role::Ground),
        _ => None,
    }
}

fn is_ground(net: &str) -> bool {
    let name = net.trim().trim_start_matches(['+', '/']).to_ascii_uppercase();
    name.contains("GND") || matches!(name.as_str(), "0V" | "-" | "-V" | "V-" | "VSS" | "COM")
}

fn is_power(net: &str) -> bool {
    let name = net.trim().trim_start_matches(['+', '/']).to_ascii_uppercase();
    rail(&name)
        || matches!(name.as_str(), "+" | "VBUS" | "VIN" | "VSYS" | "VBAT" | "5V" | "5V0" | "3V3")
        || name.ends_with("V")
        || name.ends_with("V0")
}

/// Find obvious power/ground reversals on common two-wire and USB-C power connectors.
/// Nets that are unnamed or carry ordinary signal names are intentionally ignored.
pub fn check_connector_power_ground(schematic: &Schematic) -> Vec<Issue> {
    let rows = schematic.wiring_table();
    let mut issues = Vec::new();
    for row in rows {
        let Some(symbol) = schematic.symbols.iter().find(|s| s.reference == row.part) else {
            continue;
        };
        let Some(expected) = role(&symbol.part, &row.pin) else {
            continue;
        };
        let reversed = match expected {
            Role::Power => is_ground(&row.net),
            Role::Ground => is_power(&row.net) && !is_ground(&row.net),
        };
        if reversed {
            let pin = symbol.pins().into_iter().find(|p| p.number == row.pin);
            let at: Point = pin.map_or(symbol.at, |p| symbol.pin_at(&p));
            issues.push(Issue {
                rule: Rule::ConnectorPowerGround,
                at,
                detail: format!(
                    "{} pin {} is expected to be {}, but is connected to {}",
                    symbol.reference,
                    row.pin,
                    match expected { Role::Power => "power", Role::Ground => "ground" },
                    row.net
                ),
            });
        }
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connector(part: &str, net1: &str, net2: &str) -> Schematic {
        let mut schematic = Schematic::default();
        schematic.place(part, [0, 0]).unwrap();
        let points: Vec<_> = [("1", net1), ("2", net2)]
            .into_iter()
            .map(|(number, net)| {
                let symbol = &schematic.symbols[0];
                let pin = symbol.pins().into_iter().find(|p| p.number == number).unwrap();
                (symbol.pin_at(&pin), net)
            })
            .collect();
        for (at, net) in points {
            let end = [at[0] + 2, at[1]];
            schematic.wire(at, end);
            schematic.labels.insert(end, net.to_owned());
        }
        schematic
    }

    #[test]
    fn accepts_expected_barrel_jack_and_jst_mapping() {
        assert!(check_connector_power_ground(&connector("BarrelJack", "VIN", "GND")).is_empty());
        assert!(check_connector_power_ground(&connector("JST_PH_2", "5V", "0V")).is_empty());
    }

    #[test]
    fn reports_both_ends_of_reversed_connector() {
        let issues = check_connector_power_ground(&connector("BarrelJack", "GND", "5V"));
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().all(|issue| issue.rule == Rule::ConnectorPowerGround));
        assert!(issues.iter().any(|issue| issue.detail.contains("pin 1")));
        assert!(issues.iter().any(|issue| issue.detail.contains("pin 2")));
    }

    #[test]
    fn ignores_unlabelled_and_signal_nets() {
        assert!(check_connector_power_ground(&connector("BarrelJack", "SDA", "SCL")).is_empty());
        let mut schematic = Schematic::default();
        schematic.place("BarrelJack", [0, 0]).unwrap();
        assert!(check_connector_power_ground(&schematic).is_empty());
    }

    #[test]
    fn checks_terminal_block_and_usb_c_mapping() {
        assert_eq!(check_connector_power_ground(&connector("TerminalBlock_2", "0V", "12V")).len(), 2);
        let mut schematic = Schematic::default();
        schematic.place("USB_C_Power", [0, 0]).unwrap();
        let points: Vec<_> = ["A9", "B9"]
            .into_iter()
            .map(|pin_number| {
                let symbol = &schematic.symbols[0];
                let pin = symbol.pins().into_iter().find(|p| p.number == pin_number).unwrap();
                symbol.pin_at(&pin)
            })
            .collect();
        for at in points {
            let end = [at[0] + 2, at[1]];
            schematic.wire(at, end);
            schematic.labels.insert(end, "GND".into());
        }
        assert_eq!(check_connector_power_ground(&schematic).len(), 2);
    }
}
