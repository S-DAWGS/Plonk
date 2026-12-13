use super::{check_point, rail, Point, Schematic, Symbol, WireColour};
use cad_pcb::library;
use std::{collections::BTreeSet, fmt::Write};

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

pub fn decode(text: &str) -> Result<Schematic, String> {
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'));
    if lines.next().is_none_or(|(_, header)| header != "cassch 1") {
        return Err("Expected cassch 1".into());
    }
    let mut schematic = Schematic::default();
    let mut refs = BTreeSet::new();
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
                    if reference.is_empty() || !refs.insert(reference.clone()) {
                        return Err("Empty or duplicate reference designator".into());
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
    Ok(schematic)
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
