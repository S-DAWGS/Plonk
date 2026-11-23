//! A scene's motion and fit setup (its joints and saved fit checks) as plain text
//! lines, kept in the scene and its undo history. A body is written `#n`, with `n`
//! its [`BodyId::number`]; the scene file turns those into positions on save.
//!
//! ```text
//! hinge #1 0 40 25.3 -1 0 0 100 0        body, pivot xyz, axis xyz, from°, to°
//! slider #2 1 0 0 0 7.5                  body, direction xyz, from mm, to mm
//! fit #2 12 0 14 #0 10 0 16 - - 0.18 Knob in slot
//!     body a + point, body b + point, measured diameters (or -), measured gap (or -), name
//! ```
//!
//! Older files wrote bare numbers (`hinge 1 …`); those are read the same way.
use crate::{FeatureRef, FitCheck, Joint};
use cad_model::BodyId;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Study {
    /// Which body moves, and how. One joint per body.
    pub joints: Vec<(BodyId, Joint)>,
    pub fits: Vec<FitCheck>,
    /// Lines about bodies that aren't in the scene right now (deleted, and maybe
    /// coming back with undo). Kept as they are and written back unchanged.
    pub(crate) dormant: Vec<String>,
}

impl Study {
    pub fn is_empty(&self) -> bool {
        self.joints.is_empty() && self.fits.is_empty()
    }

    pub fn joint(&self, body: BodyId) -> Option<&Joint> {
        self.joints
            .iter()
            .find(|(id, _)| *id == body)
            .map(|(_, j)| j)
    }

    /// Text lines for the document.
    pub fn encode(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (body, joint) in &self.joints {
            let n = body.number();
            lines.push(match joint {
                Joint::Hinge {
                    pivot,
                    axis,
                    from,
                    to,
                } => format!(
                    "hinge #{n} {} {} {} {} {} {} {from} {to}",
                    pivot[0], pivot[1], pivot[2], axis[0], axis[1], axis[2]
                ),
                Joint::Slider {
                    direction: d,
                    from,
                    to,
                } => {
                    format!("slider #{n} {} {} {} {from} {to}", d[0], d[1], d[2])
                }
            });
        }
        let maybe = |v: Option<f64>| v.map_or("-".to_string(), |v| v.to_string());
        for fit in &self.fits {
            let [a, b] = fit.features;
            lines.push(format!(
                "fit #{} {} {} {} #{} {} {} {} {} {} {} {}",
                a.body.number(),
                a.point[0],
                a.point[1],
                a.point[2],
                b.body.number(),
                b.point[0],
                b.point[1],
                b.point[2],
                maybe(fit.measured[0]),
                maybe(fit.measured[1]),
                maybe(fit.measured_gap),
                fit.name.trim()
            ));
        }
        lines.extend(self.dormant.iter().cloned());
        lines
    }

    /// Read lines back. `body` finds a live body by its number; lines about
    /// bodies it can't find are kept aside (see `dormant`).
    pub fn decode(
        lines: &[String],
        body: impl Fn(usize) -> Option<BodyId>,
    ) -> Result<Self, String> {
        let mut study = Study::default();
        for line in lines {
            let words: Vec<&str> = line.split_whitespace().collect();
            let bad = || format!("can't read motion/fit line: {line}");
            let number = |i: usize| {
                words
                    .get(i)
                    .and_then(|w| w.parse::<f64>().ok())
                    .ok_or_else(bad)
            };
            let optional = |i: usize| match words.get(i) {
                Some(&"-") => Ok(None),
                _ => number(i).map(Some),
            };
            let reference = |i: usize| {
                let word = words.get(i).ok_or_else(bad)?;
                word.trim_start_matches('#')
                    .parse::<usize>()
                    .map_err(|_| bad())
            };
            // Which body positions this kind of line names.
            let refs: &[usize] = match words.first() {
                Some(&"hinge" | &"slider") => &[1],
                Some(&"fit") => &[1, 5],
                _ => return Err(bad()),
            };
            let mut ids = Vec::new();
            for &i in refs {
                ids.push(body(reference(i)?));
            }
            let Some(ids) = ids.into_iter().collect::<Option<Vec<BodyId>>>() else {
                study.dormant.push(line.trim().to_string());
                continue;
            };
            match words[0] {
                "hinge" => {
                    let joint = Joint::Hinge {
                        pivot: [number(2)?, number(3)?, number(4)?],
                        axis: [number(5)?, number(6)?, number(7)?],
                        from: number(8)?,
                        to: number(9)?,
                    };
                    joint.validate()?;
                    study.joints.push((ids[0], joint));
                }
                "slider" => {
                    let joint = Joint::Slider {
                        direction: [number(2)?, number(3)?, number(4)?],
                        from: number(5)?,
                        to: number(6)?,
                    };
                    joint.validate()?;
                    study.joints.push((ids[0], joint));
                }
                _ => {
                    let a = FeatureRef {
                        body: ids[0],
                        point: [number(2)?, number(3)?, number(4)?],
                    };
                    let b = FeatureRef {
                        body: ids[1],
                        point: [number(6)?, number(7)?, number(8)?],
                    };
                    let mut fit =
                        FitCheck::new(words.get(12..).unwrap_or_default().join(" "), a, b);
                    fit.measured = [optional(9)?, optional(10)?];
                    fit.measured_gap = optional(11)?;
                    study.fits.push(fit);
                }
            }
        }
        Ok(study)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::body_id;

    fn live(n: usize) -> Option<BodyId> {
        (0..3).map(body_id).find(|id| id.number() == n)
    }

    #[test]
    fn joints_and_fits_round_trip_by_body_number() {
        let (lid, knob) = (body_id(1), body_id(2));
        let mut fit = FitCheck::new(
            "Knob in slot",
            FeatureRef {
                body: knob,
                point: [12., 0., 14.],
            },
            FeatureRef {
                body: body_id(0),
                point: [10., 0., 16.],
            },
        );
        fit.measured_gap = Some(0.18);
        let study = Study {
            joints: vec![
                (
                    lid,
                    Joint::Hinge {
                        pivot: [0., 40., 25.3],
                        axis: [-1., 0., 0.],
                        from: 100.,
                        to: 0.,
                    },
                ),
                (
                    knob,
                    Joint::Slider {
                        direction: [1., 0., 0.],
                        from: 0.,
                        to: 7.5,
                    },
                ),
            ],
            fits: vec![fit],
            dormant: Vec::new(),
        };
        let lines = study.encode();
        assert_eq!(lines[0], "hinge #1 0 40 25.3 -1 0 0 100 0");
        assert_eq!(lines[2], "fit #2 12 0 14 #0 10 0 16 - - 0.18 Knob in slot");
        assert_eq!(Study::decode(&lines, live).unwrap(), study);
        // Older files without `#` read the same.
        let old = Study::decode(&["hinge 1 0 40 25.3 -1 0 0 100 0".into()], live).unwrap();
        assert_eq!(old.joints[0].0, lid);
        // A body that isn't there: the line waits, and comes back out unchanged.
        let waiting = Study::decode(&["hinge #9 0 0 0 1 0 0 0 90".into()], live).unwrap();
        assert!(waiting.is_empty());
        assert_eq!(waiting.encode(), ["hinge #9 0 0 0 1 0 0 0 90"]);
        assert!(Study::decode(&["hinge #0 0 0 0 0 0 0 0 90".into()], live).is_err());
        assert!(Study::decode(&["wobble #0".into()], live).is_err());
    }
}
