use super::{curve_text, parse_curve, Body, Feature, Profile, ProfileSolid};
use std::io::{self, Write};

pub(super) fn requires_version(body: &Body) -> bool {
    body.profile_solid().is_some()
        || body.features().iter().any(|feature| match feature {
            Feature::Boolean { body, .. } => requires_version(body),
            _ => false,
        })
}

pub(super) fn requires_sweep_version(body: &Body) -> bool {
    matches!(body.profile_solid(), Some(ProfileSolid::Sweep { .. }))
        || body.features().iter().any(|feature| match feature {
            Feature::Boolean { body, .. } => requires_sweep_version(body),
            _ => false,
        })
}

fn values<'a, const N: usize>(fields: impl Iterator<Item = &'a str>) -> Option<[f64; N]> {
    fields
        .map(str::parse)
        .collect::<Result<Vec<f64>, _>>()
        .ok()?
        .try_into()
        .ok()
}

pub(super) fn decode<'a>(
    kind: &str,
    fields: impl Iterator<Item = &'a str>,
    start: usize,
    lines: &mut impl Iterator<Item = (usize, &'a str)>,
) -> Result<Body, String> {
    let revolve = if kind == "revolve" {
        let [x, y, z, ex, ey, ez, degrees] = values(fields)
            .ok_or_else(|| format!("line {start}: expected revolve ax ay az bx by bz degrees"))?;
        Some(([x, y, z], [ex, ey, ez], degrees))
    } else {
        if fields.count() != 0 {
            return Err(format!("line {start}: {kind} takes no arguments"));
        }
        None
    };
    let mut sections: Vec<Profile> = Vec::new();
    let mut path = Vec::new();
    for (index, line) in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let lineno = index + 2;
        let mut fields = line.split_whitespace();
        match fields.next() {
            Some("section") => {
                let normal = values(fields)
                    .ok_or_else(|| format!("line {lineno}: expected section nx ny nz"))?;
                sections.push(Profile {
                    normal,
                    curves: Vec::new(),
                });
            }
            Some("seg") => {
                let section = sections
                    .last_mut()
                    .ok_or_else(|| format!("line {lineno}: section required before seg"))?;
                let name = fields.next().unwrap_or("");
                section.curves.push(parse_curve(name, &mut fields, lineno)?);
            }
            Some("path") if kind == "sweep" => {
                let name = fields.next().unwrap_or("");
                path.push(parse_curve(name, &mut fields, lineno)?);
            }
            Some("end-profile-solid") if fields.next().is_none() => {
                let recipe = if let Some((axis_start, axis_end, degrees)) = revolve {
                    let [profile] = <[Profile; 1]>::try_from(sections)
                        .map_err(|_| format!("line {start}: revolve needs one section"))?;
                    ProfileSolid::Revolve {
                        profile,
                        axis_start,
                        axis_end,
                        degrees,
                    }
                } else if kind == "sweep" {
                    let [profile] = <[Profile; 1]>::try_from(sections)
                        .map_err(|_| format!("line {start}: sweep needs one section"))?;
                    ProfileSolid::Sweep { profile, path }
                } else {
                    ProfileSolid::Loft { sections }
                };
                return Body::from_profile_solid(recipe).map_err(|e| format!("line {start}: {e}"));
            }
            _ => {
                return Err(format!(
                    "line {lineno}: unexpected line in {kind} definition"
                ));
            }
        }
    }
    Err(format!("line {start}: missing end-profile-solid"))
}

pub(super) fn write(out: &mut impl Write, recipe: &ProfileSolid) -> io::Result<()> {
    let sections = match recipe {
        ProfileSolid::Revolve {
            profile,
            axis_start: [x, y, z],
            axis_end: [ex, ey, ez],
            degrees,
        } => {
            writeln!(out, "revolve {x} {y} {z} {ex} {ey} {ez} {degrees}")?;
            std::slice::from_ref(profile)
        }
        ProfileSolid::Sweep { profile, .. } => {
            writeln!(out, "sweep")?;
            std::slice::from_ref(profile)
        }
        ProfileSolid::Loft { sections } => {
            writeln!(out, "loft")?;
            sections
        }
    };
    for section in sections {
        let [x, y, z] = section.normal;
        writeln!(out, "section {x} {y} {z}")?;
        for curve in &section.curves {
            writeln!(out, "seg {}", curve_text(curve))?;
        }
    }
    if let ProfileSolid::Sweep { path, .. } = recipe {
        for curve in path {
            writeln!(out, "path {}", curve_text(curve))?;
        }
    }
    writeln!(out, "end-profile-solid")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_solids_validate_and_use_version_ten() {
        let loft = "cadscene 10 mm\nloft\nsection 0 0 1\nseg circle 0 0 0 0 0 1 10\nsection 0 0 1\nseg circle 0 0 12 0 0 1 4\nend-profile-solid\n";
        let scene = crate::decode(loft).unwrap();
        assert!(matches!(
            scene.bodies()[0].profile_solid(),
            Some(ProfileSolid::Loft { .. })
        ));
        let mut bytes = Vec::new();
        crate::encode(&scene, &mut bytes).unwrap();
        assert_eq!(std::str::from_utf8(&bytes).unwrap(), loft);
        assert!(crate::decode(&loft.replace("12 0 0 1 4", "0 0 0 1 4")).is_err());
        assert!(crate::decode(&loft.replace("10 mm", "9 mm")).is_err());
        assert!(crate::decode(&loft.replace("end-profile-solid", "")).is_err());
    }
}
