use super::{check_point, prefix, rail, Point, Schematic, Symbol, WireColour};
use cad_pcb::{library, Netlist};
use std::fmt::Write;

pub fn encode(schematic: &Schematic) -> String {
    let mut text = "cassch 1\n".to_owned();
    for s in &schematic.symbols {
        write!(
            text,
            "symbol {} {} {} {} {}",
            word(&s.part),
            word(&s.reference),
            s.at[0],
            s.at[1],
            word(&s.value)
        )
        .unwrap();
        // Only turned or flipped symbols carry the extra field, so upright
        // schematics still open in older versions of Plonk.
        if s.rotation % 4 != 0 || s.mirrored {
            write!(text, " r{}{}", s.rotation % 4, if s.mirrored { "m" } else { "" }).unwrap();
        }
        text.push('\n');
    }
    for &[a, b] in &schematic.wires {
        writeln!(text, "wire {} {} {} {}", a[0], a[1], b[0], b[1]).unwrap();
    }
    for &[x, y] in &schematic.junctions {
        writeln!(text, "junction {x} {y}").unwrap();
    }
    for (&[x, y], label) in &schematic.labels {
        writeln!(text, "label {x} {y} {}", word(label)).unwrap();
    }
    // Newer records go last and only when used, so plain schematics still
    // open in older versions of Plonk.
    for s in schematic.symbols.iter().filter(|s| !s.purpose.is_empty()) {
        writeln!(text, "use {} {}", word(&s.reference), word(&s.purpose)).unwrap();
    }
    for (&[x, y], colour) in &schematic.colours {
        writeln!(text, "colour {x} {y} {colour}").unwrap();
    }
    if schematic.auto_colour {
        text.push_str("colours auto\n");
    }
    for s in schematic.symbols.iter().filter(|s| s.off_board) {
        writeln!(text, "offboard {}", word(&s.reference)).unwrap();
    }
    for s in schematic.symbols.iter().filter(|s| s.price_milli.is_some()) {
        writeln!(
            text,
            "price {} {}",
            word(&s.reference),
            crate::format_price(u64::from(s.price_milli.unwrap()))
        )
        .unwrap();
    }
    text
}

/// Encode each connected pin as one deterministic CSV row.
pub fn netlist_csv(netlist: &Netlist) -> String {
    let mut rows: Vec<_> = netlist
        .nets
        .iter()
        .flat_map(|(net, pins)| pins.iter().map(move |(part, pin)| (net, part, pin)))
        .collect();
    rows.sort();
    let mut csv = String::from("net,part,pin\n");
    for (net, part, pin) in rows {
        for (i, field) in [net, part, pin].iter().enumerate() {
            if i > 0 { csv.push(','); }
            csv_field(&mut csv, field);
        }
        csv.push('\n');
    }
    csv
}

fn csv_field(out: &mut String, field: &str) {
    if field.bytes().any(|b| matches!(b, b',' | b'"' | b'\n' | b'\r')) {
        out.push('"');
        for c in field.chars() {
            if c == '"' { out.push('"'); }
            out.push(c);
        }
        out.push('"');
    } else {
        out.push_str(field);
    }
}

pub fn decode(text: &str) -> Result<Schematic, String> {
    decode_with_notice(text).map(|(schematic, _)| schematic)
}

pub fn decode_with_notice(text: &str) -> Result<(Schematic, Option<String>), String> {
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'));
    if lines.next().is_none_or(|(_, header)| header != "cassch 1") {
        return Err("Expected cassch 1".into());
    }
    let mut schematic = Schematic::default();
    for (line, record) in lines {
        let fields: Vec<_> = record.split_ascii_whitespace().collect();
        let result = (|| {
            match fields.as_slice() {
                ["symbol", part, reference, x, y, value, ref orient @ ..] if orient.len() <= 1 => {
                    let (part, reference, value) =
                        (unword(part)?, unword(reference)?, unword(value)?);
                    if !rail(&part) && library::info_for(&part).is_none() {
                        return Err(format!("Unknown part {part}"));
                    }
                    if reference.is_empty() {
                        return Err("Empty reference designator".into());
                    }
                    let mut symbol = Symbol::new(&part, &reference, &value, point(x, y)?);
                    if let Some(orient) = orient.first() {
                        let turn = orient.strip_prefix('r').ok_or("Invalid symbol orientation")?;
                        let (turn, mirrored) = match turn.strip_suffix('m') {
                            Some(turn) => (turn, true),
                            None => (turn, false),
                        };
                        symbol.rotation = match turn {
                            "0" => 0,
                            "1" => 1,
                            "2" => 2,
                            "3" => 3,
                            _ => return Err("Invalid symbol orientation".into()),
                        };
                        symbol.mirrored = mirrored;
                    }
                    schematic.symbols.push(symbol);
                }
                ["wire", x, y, end_x, end_y] => {
                    let (a, b) = (point(x, y)?, point(end_x, end_y)?);
                    if a == b || (a[0] != b[0] && a[1] != b[1]) {
                        return Err("Wire must be orthogonal and non-zero".into());
                    }
                    schematic.wires.push([a, b]);
                }
                ["junction", x, y] => {
                    schematic.junctions.insert(point(x, y)?);
                }
                ["label", x, y, name] => {
                    let name = unword(name)?;
                    if name.is_empty() || schematic.labels.insert(point(x, y)?, name).is_some() {
                        return Err("Empty or duplicate label".into());
                    }
                }
                ["use", reference, purpose] => {
                    let reference = unword(reference)?;
                    let symbol = schematic
                        .symbols
                        .iter_mut()
                        .find(|s| s.reference == reference)
                        .ok_or_else(|| format!("No part {reference} to name"))?;
                    symbol.purpose = unword(purpose)?;
                }
                ["colour", x, y, colour] => {
                    let colour: WireColour = colour.parse()?;
                    schematic.colours.insert(point(x, y)?, colour);
                }
                ["colours", "auto"] => schematic.auto_colour = true,
                ["offboard", reference] => {
                    let reference = unword(reference)?;
                    let symbol = schematic
                        .symbols
                        .iter_mut()
                        .find(|s| s.reference == reference && !rail(&s.part))
                        .ok_or_else(|| format!("No part {reference} to leave off the board"))?;
                    symbol.off_board = true;
                }
                ["price", reference, price] => {
                    let reference = unword(reference)?;
                    let price = crate::parse_price(price).ok_or("Invalid price")?;
                    let symbol = schematic
                        .symbols
                        .iter_mut()
                        .find(|s| s.reference == reference && !rail(&s.part))
                        .ok_or_else(|| format!("No part {reference} to price"))?;
                    symbol.price_milli = Some(price);
                }
                _ => return Err("Invalid schematic record".into()),
            }
            Ok(())
        })();
        result.map_err(|error| format!("Line {line}: {error}"))?;
    }
    let notice = cad_pcb::references::repair(
        schematic.symbols.iter_mut().map(|s| (&mut s.reference, prefix(&s.part))),
    );
    Ok((schematic, notice))
}

fn point(x: &str, y: &str) -> Result<Point, String> {
    let p = [
        x.parse().map_err(|_| "Invalid X coordinate")?,
        y.parse().map_err(|_| "Invalid Y coordinate")?,
    ];
    check_point(p)?;
    Ok(p)
}

// Percent escapes keep a record line-oriented and preserve Unicode and spaces.
fn word(text: &str) -> String {
    if text.is_empty() {
        return "~".into();
    }
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_graphic() && !matches!(b, b'%' | b'~') {
            out.push(char::from(b));
        } else {
            write!(out, "%{b:02X}").unwrap();
        }
    }
    out
}

fn unword(mut text: &str) -> Result<String, String> {
    if text == "~" {
        return Ok(String::new());
    }
    let mut out = Vec::new();
    while !text.is_empty() {
        if let Some(escaped) = text.strip_prefix('%') {
            let hex = escaped.get(..2).ok_or("Incomplete text escape")?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| "Invalid text escape")?);
            text = &escaped[2..];
        } else {
            let c = text.chars().next().unwrap();
            out.extend_from_slice(&text.as_bytes()[..c.len_utf8()]);
            text = &text[c.len_utf8()..];
        }
    }
    String::from_utf8(out).map_err(|_| "Invalid UTF-8 text escape".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netlist_csv_quotes_fields_and_sorts_rows() {
        let n = Netlist { nets: vec![
            ("z,net".into(), vec![("R2".into(), "2".into()), ("R1\"x".into(), "1".into())]),
            ("GND".into(), vec![("U1".into(), "3".into())]),
        ]};
        assert_eq!(netlist_csv(&n), "net,part,pin\nGND,U1,3\n\"z,net\",\"R1\"\"x\",1\n\"z,net\",R2,2\n");
    }

    #[test]
    fn repairs_references_after_reading_part_details() {
        let text = "cassch 1\n\
            symbol R_0805 R1 0 0 10k\n\
            symbol R_0805 R1 20 0 22k\n\
            symbol R_0805 R? 40 0 33k\n\
            symbol C_0805 ? 60 0 100n\n\
            symbol R_0805 R3 80 0 47k\n\
            use R1 Pull-up\n\
            offboard ?\n";
        let (schematic, notice) = decode_with_notice(text).unwrap();
        let refs: Vec<_> = schematic.symbols.iter().map(|s| s.reference.as_str()).collect();
        assert_eq!(refs, ["R1", "R1_2", "R2", "C1", "R3"]);
        assert_eq!(notice.unwrap(), "Renamed references: R1 → R1_2, R? → R2, ? → C1.");
        assert_eq!(schematic.symbols[0].purpose, "Pull-up");
        assert!(schematic.symbols[1].purpose.is_empty());
        assert!(schematic.symbols[3].off_board);
        assert_eq!(decode(text), Ok(schematic));
    }

    #[test]
    fn leaves_clean_schematic_unchanged() {
        let text = "cassch 1\nsymbol R_0805 R1 0 0 10k\nsymbol C_0805 C3 20 0 100n\n";
        let (schematic, notice) = decode_with_notice(text).unwrap();
        assert!(notice.is_none());
        assert_eq!(encode(&schematic), text);
    }

    #[test]
    fn malformed_text_is_an_error_not_a_panic() {
        for bad in [
            "",
            "\n\n# only a comment\n",
            "cassch 2\n",
            "cassch\n",
            "symbol R_0805 R1 0 0 10k\n",
            "cassch 1\nsymbol\n",
            "cassch 1\nsymbol R_0805\n",
            "cassch 1\nsymbol Not_A_Part R1 0 0 10k\n",
            "cassch 1\nsymbol R_0805 R1 x y 10k\n",
            "cassch 1\nsymbol R_0805 R1 0 0 10k r9\n",
            "cassch 1\nsymbol R_0805 R1 0 0 10k q1\n",
            "cassch 1\nsymbol R_0805 R1 0 0 10k r1 extra\n",
            "cassch 1\nsymbol R_0805 R1 NaN inf 10k\n",
            "cassch 1\nwire 1 2\n",
            "cassch 1\nwire a b c d\n",
            "cassch 1\nnonsense line here\n",
        ] {
            assert!(decode(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn every_prefix_of_a_good_schematic_decodes_or_errors_without_panicking() {
        let text = "cassch 1\nsymbol R_0805 R1 0 0 10k r1m\nsymbol C_0805 C3 20 0 100n\nuse R1 Pull-up\noffboard C3\n";
        assert!(decode(text).is_ok());
        for end in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
            let _ = decode(&text[..end]);
        }
    }
}
