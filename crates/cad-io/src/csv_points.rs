//! Bounded import of spreadsheet X,Y coordinate rows.

/// Maximum accepted CSV payload (1 MiB).
pub const MAX_XY_CSV_BYTES: usize = 1024 * 1024;
const MAX_XY_CSV_ROWS: usize = 50_000;

/// Read X,Y rows in millimetres. A single optional `X,Y` header and blank lines
/// are accepted; other rows must contain exactly two finite numbers.
pub fn read_xy_csv(text: &str) -> Result<Vec<[f64; 3]>, String> {
    if text.len() > MAX_XY_CSV_BYTES {
        return Err(format!("CSV is too large ({} bytes; limit is {MAX_XY_CSV_BYTES})", text.len()));
    }
    let mut points = Vec::new();
    let mut first_row = true;
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() { continue; }
        if first_row && line.eq_ignore_ascii_case("x,y") { first_row = false; continue; }
        first_row = false;
        if points.len() >= MAX_XY_CSV_ROWS {
            return Err(format!("CSV has more than {MAX_XY_CSV_ROWS} coordinate rows"));
        }
        let mut fields = line.split(',');
        let (Some(x), Some(y), None) = (fields.next(), fields.next(), fields.next()) else {
            return Err(format!("line {}: expected exactly two comma-separated numbers", index + 1));
        };
        let parse = |s: &str| s.trim().parse::<f64>().ok().filter(|n| n.is_finite());
        let (Some(x), Some(y)) = (parse(x), parse(y)) else {
            return Err(format!("line {}: X and Y must be finite numbers", index + 1));
        };
        points.push([x, y, 0.]);
    }
    if points.is_empty() { return Err("CSV contains no coordinate rows".into()); }
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_header_whitespace_and_blank_lines() {
        assert_eq!(read_xy_csv("X,Y\n1.25, -2\n\n3,4\n").unwrap(), vec![[1.25, -2., 0.], [3., 4., 0.]]);
    }

    #[test]
    fn rejects_malformed_and_non_finite_numbers() {
        for text in ["1,nope", "1,2,3", "NaN,2", "1,inf"] {
            assert!(read_xy_csv(text).is_err(), "accepted {text:?}");
        }
    }

    #[test]
    fn rejects_oversized_input() {
        let text = " ".repeat(MAX_XY_CSV_BYTES + 1);
        assert!(read_xy_csv(&text).unwrap_err().contains("too large"));
    }
}
