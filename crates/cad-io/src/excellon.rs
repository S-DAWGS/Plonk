//! Read common Excellon drill files as editable hole centres in millimetres.

/// One drilled location. `tool` is the Excellon tool number; `diameter` is in mm.
#[derive(Clone, Debug, PartialEq)]
pub struct ExcellonHole {
    pub x: f64,
    pub y: f64,
    pub diameter: f64,
    pub tool: u32,
}

/// Parsed drill locations and the source unit scale, expressed in mm.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExcellonImport {
    pub holes: Vec<ExcellonHole>,
    pub scale: f64,
}

/// Read an Excellon text drill file. Explicit decimals and common zero-suppressed
/// coordinate declarations (for example `METRIC,TZ,000.000`) are supported.
pub fn read_excellon(text: &str) -> Result<ExcellonImport, String> {
    let mut scale = None;
    let mut decimals = 3usize;
    let mut tools = std::collections::HashMap::<u32, f64>::new();
    let mut active_tool = None;
    let mut holes = Vec::new();
    let mut header = false;
    let mut ended = false;

    for raw in text.lines() {
        let line = raw.trim().trim_end_matches('*').trim();
        if line.is_empty() || line.starts_with(';') { continue; }
        let upper = line.to_ascii_uppercase();
        if upper == "M48" { header = true; continue; }
        if upper == "%" { header = false; continue; }
        if upper == "M30" || upper == "M00" { ended = true; break; }
        if upper.starts_with("METRIC") || upper.starts_with("INCH") {
            if scale.is_some() { return Err("The drill file declares units more than once".into()); }
            scale = Some(if upper.starts_with("METRIC") { 1. } else { 25.4 });
            if let Some(fmt) = upper.split(',').nth(2) {
                if let Some(dot) = fmt.find('.') { decimals = fmt.len() - dot - 1; }
            }
            continue;
        }
        if let Some(rest) = upper.strip_prefix('T') {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let number: u32 = digits.parse().map_err(|_| format!("Invalid tool declaration: {line}"))?;
            if let Some(cpos) = upper.find('C') {
                let diameter: f64 = upper[cpos + 1..].parse().map_err(|_| format!("Invalid tool diameter: {line}"))?;
                if !diameter.is_finite() || diameter <= 0. { return Err(format!("Invalid tool diameter: {line}")); }
                tools.insert(number, diameter * scale.unwrap_or(1.));
            } else if !header {
                if !tools.contains_key(&number) { return Err(format!("Tool T{number:02} has no diameter")); }
                active_tool = Some(number);
            }
            continue;
        }
        if upper.starts_with('X') || upper.starts_with('Y') {
            let tool = active_tool.ok_or_else(|| format!("Coordinate has no selected tool: {line}"))?;
            let unit_scale = scale.ok_or_else(|| "The drill file is missing METRIC or INCH units".to_string())?;
            let x = axis_value(&upper, 'X', decimals)?;
            let y = axis_value(&upper, 'Y', decimals)?;
            if x.is_none() && y.is_none() { return Err(format!("Coordinate has no X or Y value: {line}")); }
            let last = holes.last();
            let x = x.or_else(|| last.map(|h: &ExcellonHole| h.x / unit_scale)).unwrap_or(0.);
            let y = y.or_else(|| last.map(|h: &ExcellonHole| h.y / unit_scale)).unwrap_or(0.);
            let point = ExcellonHole { x: x * unit_scale, y: y * unit_scale, diameter: tools[&tool], tool };
            if !point.x.is_finite() || !point.y.is_finite() { return Err(format!("Invalid coordinate: {line}")); }
            holes.push(point);
            continue;
        }
        if upper.starts_with("G") || upper.starts_with("M") || upper.starts_with("FMAT") || upper.starts_with("VER") { continue; }
        return Err(format!("Unrecognised Excellon record: {line}"));
    }
    if scale.is_none() { return Err("The drill file is missing METRIC or INCH units".into()); }
    if holes.is_empty() { return Err("The drill file contains no hole coordinates".into()); }
    let _ = (header, ended);
    Ok(ExcellonImport { holes, scale: scale.unwrap() })
}

fn axis_value(line: &str, axis: char, decimals: usize) -> Result<Option<f64>, String> {
    let Some(start) = line.find(axis) else { return Ok(None) };
    let value = &line[start + 1..];
    let end = value.find(['X', 'Y']).unwrap_or(value.len());
    let raw = &value[..end];
    if raw.is_empty() { return Err(format!("Missing {axis} coordinate")); }
    let number: f64 = if raw.contains('.') { raw.parse().map_err(|_| format!("Invalid {axis} coordinate"))? }
    else {
        let negative = raw.starts_with('-');
        let digits = raw.trim_start_matches(['-', '+']);
        if digits.len() > 12 || !digits.chars().all(|c| c.is_ascii_digit()) { return Err(format!("Invalid {axis} coordinate")); }
        let n: f64 = digits.parse().map_err(|_| format!("Invalid {axis} coordinate"))?;
        (if negative { -n } else { n }) / 10f64.powi(decimals as i32)
    };
    if !number.is_finite() { return Err(format!("Invalid {axis} coordinate")); }
    Ok(Some(number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_locations_and_tool_change() {
        let read = read_excellon("M48\nMETRIC,TZ,000.000\nT01C0.800\nT02C1.200\n%\nT01\nX010000Y020000\nT02\nX030000Y040000\nM30\n").unwrap();
        assert_eq!(read.holes.len(), 2);
        assert_eq!(read.holes[0], ExcellonHole { x: 10., y: 20., diameter: 0.8, tool: 1 });
        assert_eq!(read.holes[1], ExcellonHole { x: 30., y: 40., diameter: 1.2, tool: 2 });
    }

    #[test]
    fn inch_coordinates_are_converted_to_mm() {
        let read = read_excellon("M48\nINCH,LZ,00.0000\nT1C0.040\n%\nT1\nX1.25Y-0.5\nM30\n").unwrap();
        assert_eq!((read.holes[0].x, read.holes[0].y, read.holes[0].diameter), (31.75, -12.7, 1.016));
    }

    #[test]
    fn malformed_files_are_rejected() {
        assert!(read_excellon("M48\nT01C0.8\n%\nT01\nX1Y2\n").unwrap_err().contains("units"));
        assert!(read_excellon("METRIC\nT01\nX1Y2").unwrap_err().contains("no diameter"));
        assert!(read_excellon("METRIC\nT01C0.8\n%\nT01\nXbadY2").is_err());
        assert!(read_excellon("METRIC\nT01C0.8\n%\nT01\n").unwrap_err().contains("no hole"));
    }
}
