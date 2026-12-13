//! One CSV field writer shared by every CSV export (RFC 4180).

/// One CSV field, quoted when it holds a comma, quote or line break; embedded
/// quotes are doubled.
pub fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::csv_field;

    #[test]
    fn plain_text_is_left_alone() {
        assert_eq!(csv_field("Bracket"), "Bracket");
        assert_eq!(csv_field(""), "");
        assert_eq!(csv_field("螺絲"), "螺絲");
    }

    #[test]
    fn commas_quotes_and_line_breaks_are_quoted() {
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("a\nb"), "\"a\nb\"");
        assert_eq!(csv_field("a\rb"), "\"a\rb\"");
    }
}
