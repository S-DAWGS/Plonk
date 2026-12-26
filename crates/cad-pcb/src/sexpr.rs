//! S-expressions: the bracketed text KiCad files are made of.
//!
//! `(at 10 5 90)` is a list of the atoms `at`, `10`, `5` and `90`. Lists nest,
//! and strings with spaces are quoted: `(property "Value" "10k")`.

use std::{ops::Range, sync::Arc};

#[derive(Clone, Debug, PartialEq)]
pub enum Sexp {
    /// A bare word or number: `smd`, `1.6`.
    Atom(String),
    /// Text, always written in quotes: `"F.Cu"`, `"10k"`. KiCad insists on
    /// quotes for names and values, and on none for keywords.
    Str(String),
    List(Vec<Sexp>),
    /// Source text to write as-is.
    Raw(Arc<str>),
}

impl Sexp {
    pub fn list(items: impl IntoIterator<Item = Sexp>) -> Self {
        Self::List(items.into_iter().collect())
    }

    pub fn atom(text: impl ToString) -> Self {
        Self::Atom(text.to_string())
    }

    /// Quoted text.
    pub fn string(text: impl ToString) -> Self {
        Self::Str(text.to_string())
    }

    /// A list starting with `head`: `(head …rest)`.
    pub fn node(head: &str, rest: impl IntoIterator<Item = Sexp>) -> Self {
        Self::List(std::iter::once(Self::atom(head)).chain(rest).collect())
    }

    /// The text of an atom.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Atom(s) | Self::Str(s) => Some(s),
            Self::List(_) | Self::Raw(_) => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        self.text()?.parse().ok()
    }

    /// The first word of a list: `at` for `(at 1 2)`.
    pub fn head(&self) -> Option<&str> {
        match self {
            Self::List(items) => items.first()?.text(),
            _ => None,
        }
    }

    /// Everything after the first word.
    pub fn rest(&self) -> &[Sexp] {
        match self {
            Self::List(items) if !items.is_empty() => &items[1..],
            _ => &[],
        }
    }

    /// Child lists called `head`.
    pub fn all<'a>(&'a self, head: &'a str) -> impl Iterator<Item = &'a Sexp> + 'a {
        self.rest().iter().filter(move |s| s.head() == Some(head))
    }

    /// The first child list called `head`.
    pub fn get(&self, head: &str) -> Option<&Sexp> {
        self.rest().iter().find(|s| s.head() == Some(head))
    }

    /// The numbers after the first word: `[1, 2]` for `(at 1 2)`.
    pub fn numbers(&self) -> Vec<f64> {
        self.rest().iter().filter_map(Sexp::number).collect()
    }

    /// The `n`th item after the first word, as text.
    pub fn arg(&self, n: usize) -> Option<&str> {
        self.rest().get(n)?.text()
    }
}

/// Deepest bracket nesting [`parse`] accepts. KiCad boards nest about a dozen
/// levels; the limit keeps code that walks the tree from running out of stack.
pub const MAX_DEPTH: usize = 256;

/// Read one S-expression nested at most [`MAX_DEPTH`] deep.
#[cfg(test)]
pub fn parse(text: &str) -> Result<Sexp, String> {
    parse_with_depth(text, MAX_DEPTH)
}

/// Read one S-expression nested at most `max_depth` deep.
#[cfg(test)]
pub fn parse_with_depth(text: &str, max_depth: usize) -> Result<Sexp, String> {
    parse_spanned(text, max_depth, |_, _| {})
}

pub fn parse_spanned(
    text: &str,
    max_depth: usize,
    mut span: impl FnMut(usize, Range<usize>),
) -> Result<Sexp, String> {
    let mut chars = text.char_indices().peekable();
    let mut stack: Vec<(usize, Vec<Sexp>)> = Vec::new();
    let mut done: Option<Sexp> = None;
    while let Some((at, c)) = chars.next() {
        match c {
            '(' => {
                if stack.len() >= max_depth {
                    return Err(format!(
                        "Brackets nest more than {max_depth} deep at byte {at}"
                    ));
                }
                stack.push((at, Vec::new()))
            }
            ')' => {
                let (start, list) = stack.pop().ok_or(format!("Unexpected ')' at byte {at}"))?;
                span(stack.len(), start..at + 1);
                let item = Sexp::List(list);
                match stack.last_mut() {
                    Some((_, parent)) => parent.push(item),
                    None => {
                        done = Some(item);
                        break;
                    }
                }
            }
            '"' => {
                let mut s = String::new();
                let end = loop {
                    match chars.next() {
                        Some((end, '"')) => break end + 1,
                        Some((_, '\\')) => match chars.next() {
                            Some((_, 'n')) => s.push('\n'),
                            Some((_, other)) => s.push(other),
                            None => return Err("Unfinished string".into()),
                        },
                        Some((_, other)) => s.push(other),
                        None => return Err("Unfinished string".into()),
                    }
                };
                span(stack.len(), at..end);
                stack
                    .last_mut()
                    .ok_or("Text outside brackets")?
                    .1
                    .push(Sexp::Str(s));
            }
            c if c.is_whitespace() => {}
            _ => {
                let mut s = String::from(c);
                while let Some(&(_, next)) = chars.peek() {
                    if next.is_whitespace() || next == '(' || next == ')' || next == '"' {
                        break;
                    }
                    s.push(next);
                    chars.next();
                }
                span(stack.len(), at..at + s.len());
                stack
                    .last_mut()
                    .ok_or("Text outside brackets")?
                    .1
                    .push(Sexp::Atom(s));
            }
        }
    }
    done.ok_or_else(|| "The file ends before its brackets close".into())
}

/// Write an S-expression, one child list per line, indented like KiCad.
pub fn write(sexp: &Sexp) -> String {
    let mut out = String::new();
    write_into(sexp, 0, &mut out);
    out.push('\n');
    out
}

fn write_into(sexp: &Sexp, depth: usize, out: &mut String) {
    match sexp {
        Sexp::Raw(s) => out.push_str(s),
        Sexp::Atom(s) => out.push_str(&quote(s)),
        Sexp::Str(s) => out.push_str(&quoted(s)),
        Sexp::List(items) => {
            out.push('(');
            // Short lists of atoms stay on one line; nested lists break.
            let nested = items.iter().skip(1).any(
                |i| matches!(i, Sexp::List(l) if l.iter().any(|x| matches!(x, Sexp::List(_)))),
            );
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    if nested && matches!(item, Sexp::List(_) | Sexp::Raw(_)) {
                        out.push('\n');
                        out.push_str(&"\t".repeat(depth + 1));
                    } else {
                        out.push(' ');
                    }
                }
                write_into(item, depth + 1, out);
            }
            if nested {
                out.push('\n');
                out.push_str(&"\t".repeat(depth));
            }
            out.push(')');
        }
    }
}

/// Bare words stay bare; anything else is quoted.
fn quote(s: &str) -> String {
    let bare = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-+:/*".contains(c));
    if bare {
        s.into()
    } else {
        quoted(s)
    }
}

fn quoted(s: &str) -> String {
    let escaped = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    format!("\"{escaped}\"")
}

/// A number written the short way: `1.5`, not `1.500000`.
pub fn num(v: f64) -> Sexp {
    let v = (v * 1e6).round() / 1e6 + 0.;
    Sexp::Atom(format!("{v}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depth(s: &Sexp) -> usize {
        match s {
            Sexp::List(items) => 1 + items.iter().map(depth).max().unwrap_or(0),
            _ => 0,
        }
    }

    /// The KiCad board stored in the USB LED example scene.
    fn example_board() -> String {
        include_str!("../../../examples/usb-led-board.cadscene")
            .lines()
            .filter_map(|line| line.strip_prefix("pcb |"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn nesting_is_capped_at_the_given_depth() {
        let board = example_board();
        let deepest = depth(&parse(&board).unwrap());
        assert!((4..MAX_DEPTH).contains(&deepest), "{deepest}");
        assert!(parse_with_depth(&board, deepest).is_ok());
        let error = parse_with_depth(&board, deepest - 1).unwrap_err();
        assert!(
            error.contains(&format!("more than {} deep", deepest - 1)),
            "{error}"
        );
        assert!(crate::kicad::read(&board).is_ok());
        assert_eq!(depth(&parse_with_depth("(a (b (c)))", 3).unwrap()), 3);
        assert!(parse_with_depth("(a (b (c)))", 2).is_err());
    }

    #[test]
    fn reads_nested_lists_and_quoted_text() {
        let s =
            parse(r#"(footprint "R_0805" (at 10 -5.5 90) (property "Value" "10 \"k\"") locked)"#)
                .unwrap();
        assert_eq!(s.head(), Some("footprint"));
        assert_eq!(s.arg(0), Some("R_0805"));
        assert_eq!(s.get("at").unwrap().numbers(), [10., -5.5, 90.]);
        assert_eq!(s.get("property").unwrap().arg(1), Some("10 \"k\""));
        assert!(parse("(a (b)").is_err());
        assert!(parse("(a \"open)").is_err());
    }

    #[test]
    fn what_is_written_reads_back_the_same() {
        let s = Sexp::node(
            "kicad_pcb",
            [
                Sexp::node("version", [Sexp::atom(20240108)]),
                Sexp::node(
                    "net",
                    [Sexp::atom(1), Sexp::string("+3V3"), Sexp::string("A b\"c")],
                ),
                Sexp::node("at", [num(1.5), num(-0.25), num(0.1 + 0.2)]),
                Sexp::node("empty", [Sexp::string("")]),
            ],
        );
        let text = write(&s);
        assert!(text.contains("(at 1.5 -0.25 0.3)"), "{text}");
        assert_eq!(parse(&text).unwrap(), s);
    }
}
