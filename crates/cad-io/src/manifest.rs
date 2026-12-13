//! CSV list of body names for identifying exported workshop parts.
use cad_model::Document;
use std::io::{self, Write};

/// Write the visible bodies as a two-column CSV manifest.
pub fn write_body_manifest(mut output: impl Write, doc: &Document) -> io::Result<()> {
    writeln!(output, "body,name")?;
    for id in doc.ids() {
        let info = doc.body_info(id);
        if !info.visible {
            continue;
        }
        write!(output, "{},", id.number() + 1)?;
        write_csv_field(&mut output, &info.name)?;
        writeln!(output)?;
    }
    Ok(())
}

fn write_csv_field(output: &mut impl Write, value: &str) -> io::Result<()> {
    if value.chars().any(|ch| matches!(ch, ',' | '"' | '\n' | '\r')) {
        write!(output, "\"")?;
        for ch in value.chars() {
            if ch == '"' {
                write!(output, "\"\"")?;
            } else {
                write!(output, "{ch}")?;
            }
        }
        write!(output, "\"")
    } else {
        write!(output, "{value}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::{Body, Document, ItemInfo};

    #[test]
    fn writes_multiple_named_bodies_with_csv_quoting_and_unicode() {
        let mut doc = Document::from_bodies(vec![
            Body::new([0.; 3], [1.; 3]).unwrap(),
            Body::new([2., 0., 0.], [1.; 3]).unwrap(),
        ]);
        let ids: Vec<_> = doc.ids().collect();
        doc.set_body_info(ids[0], ItemInfo { name: "Bracket, left".into(), visible: true, layer: 0 });
        doc.set_body_info(ids[1], ItemInfo { name: "螺絲 \"M3\"".into(), visible: true, layer: 0 });
        let mut csv = Vec::new();
        write_body_manifest(&mut csv, &doc).unwrap();
        assert_eq!(String::from_utf8(csv).unwrap(), concat!("body,name\n1,\"Bracket, left\"\n2,\"螺絲 \"\"M3\"\"\"\n"));
    }

    #[test]
    fn omits_hidden_bodies() {
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [1.; 3]).unwrap()]);
        let id = doc.ids().next().unwrap();
        doc.set_body_info(id, ItemInfo { name: "Hidden".into(), visible: false, layer: 0 });
        let mut csv = Vec::new();
        write_body_manifest(&mut csv, &doc).unwrap();
        assert_eq!(csv, b"body,name\n");
    }
}
