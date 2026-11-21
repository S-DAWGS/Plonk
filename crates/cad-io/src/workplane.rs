use cad_model::{Document, PlaneAxis, Workplane};
use std::io::{self, Write};

#[derive(Default)]
pub(super) struct Workplanes {
    planes: Vec<Workplane>,
    active: Option<(usize, usize)>,
}

impl Workplanes {
    pub fn line<'a>(
        &mut self,
        kind: &str,
        mut fields: impl Iterator<Item = &'a str>,
        line: usize,
    ) -> Result<(), String> {
        if kind == "active-workplane" {
            let index = fields
                .next()
                .and_then(|value| value.parse().ok())
                .filter(|_| fields.next().is_none())
                .ok_or_else(|| format!("line {line}: expected active-workplane index"))?;
            if self.active.replace((index, line)).is_some() {
                return Err(format!("line {line}: duplicate active-workplane"));
            }
        } else {
            let invalid = || format!("line {line}: expected workplane XY|XZ|YZ offset name");
            let axis = fields
                .next()
                .and_then(PlaneAxis::parse)
                .ok_or_else(invalid)?;
            let offset = fields
                .next()
                .and_then(|value| value.parse().ok())
                .ok_or_else(invalid)?;
            let name = fields.collect::<Vec<_>>().join(" ");
            self.planes.push(
                Workplane::new(&name, axis, offset)
                    .map_err(|error| format!("line {line}: {error}"))?,
            );
        }
        Ok(())
    }

    pub fn apply(self, doc: &mut Document) -> Result<(), String> {
        for plane in self.planes {
            doc.add_workplane(plane);
        }
        if let Some((index, line)) = self.active {
            doc.activate_workplane(Some(index))
                .map_err(|error| format!("line {line}: {error}"))?;
        }
        Ok(())
    }
}

pub(super) fn write(doc: &Document, mut out: impl Write) -> io::Result<()> {
    for plane in doc.workplanes() {
        writeln!(
            out,
            "workplane {} {} {}",
            plane.axis().label(),
            plane.offset(),
            plane.name()
        )?;
    }
    if let Some(index) = doc.active_workplane_index() {
        writeln!(out, "active-workplane {index}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn planes_round_trip_with_layered_bodies_and_sketches() {
        let text = "cadscene 11 mm\nworkplane XY 12 Cap plane\nworkplane XZ -4 Side datum\nactive-workplane 1\nlayer 1 0 Parts\nlayer 1 0 Sketches\nbox 0 0 0 10 10 10\nmeta 0 1 Body 1\nsketch 1 1 Profile\ncircle 0 -4 0 0 1 0 3\n";
        let mut doc = crate::decode(text).unwrap();
        let mut bytes = Vec::new();
        crate::encode(&doc, &mut bytes).unwrap();
        assert_eq!(std::str::from_utf8(&bytes).unwrap(), text);
        doc.remove_workplane(0);
        assert_eq!(doc.active_workplane().unwrap().name(), "Side datum");
        assert_eq!(doc.active_workplane_index(), Some(0));
        doc.remove_workplane(0);
        assert!(doc.active_workplane().is_none());
        for invalid in [
            text.replace("active-workplane 1", "active-workplane 4"),
            text.replace("XY 12", "XY inf"),
            text.replace("cadscene 11 mm", "cadscene 10 mm"),
        ] {
            assert!(crate::decode(&invalid).is_err());
        }
    }
}
