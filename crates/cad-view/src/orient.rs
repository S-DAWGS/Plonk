//! Which way up to print a part, and how much support it would need.
//!
//! Each of the six ways a part can sit on the bed (a quarter turn about X or
//! Y, or upside down) is scored from its triangles: overhangs past 45° that
//! need support, how tall it stands (print time), and how much of it touches
//! the bed (so it doesn't tip or lift).
use crate::print_profile::Supports;
use cad_model::{BodyId, Document, Motion, Point};
use glam::DVec3;

pub type Tri = [[f64; 3]; 3];

/// Steeper than this from vertical needs support (45°).
const OVERHANG: f64 = std::f64::consts::FRAC_1_SQRT_2;
/// Support is printed sparse: about this much of the space under an
/// overhang is plastic, interfaces included.
const SUPPORT_FILL: f64 = 0.2;

/// One way to sit the part on the bed.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// Which side goes down, in words.
    pub name: &'static str,
    /// Turns the part this way up, about `pivot`.
    pub axis: usize,
    pub degrees: f64,
    pub overhang_mm2: f64,
    pub support_mm3: f64,
    pub height: f64,
    pub contact_mm2: f64,
    /// Lower is better.
    pub score: f64,
    /// Plain-words notes: why it's good or bad.
    pub notes: Vec<String>,
}

const WAYS: [(&str, usize, f64); 6] = [
    ("As it is", 2, 0.),
    ("Upside down", 0, 180.),
    ("On its front", 0, 90.),
    ("On its back", 0, -90.),
    ("On its left side", 1, -90.),
    ("On its right side", 1, 90.),
];

fn area_normal(t: &Tri) -> (DVec3, f64) {
    let [a, b, c] = t.map(DVec3::from_array);
    let n = (b - a).cross(c - a);
    let len = n.length();
    (if len > 0. { n / len } else { DVec3::ZERO }, len / 2.)
}

/// Overhangs, support and bed contact of triangles already turned the way
/// they'd print (Z up).
pub fn measure(tris: &[Tri]) -> (f64, f64, f64, f64) {
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in tris.iter().flatten() {
        low = low.min(p[2]);
        high = high.max(p[2]);
    }
    let (mut overhang, mut support, mut contact) = (0., 0., 0.);
    for t in tris {
        let (n, area) = area_normal(t);
        if n.z >= -OVERHANG {
            continue;
        }
        let z = (t[0][2] + t[1][2] + t[2][2]) / 3.;
        // Match the layer preview: only exempt a downward facet when
        // every corner is within the 0.3 mm bed-contact allowance.
        if t.iter().all(|p| p[2] <= low + 0.3) {
            if n.z < -0.999 {
                contact += area;
            }
            continue;
        }
        overhang += area;
        support += area * -n.z * (z - low) * SUPPORT_FILL;
    }
    (overhang, support, contact, (high - low).max(0.))
}

/// Sample vertical columns through the mesh. Normal supports can start on a
/// lower face; for plate-only trees estimate only the directly reachable spans.
/// Actual branches may reach around the part, so the slicer gives the final weight.
fn support_volume(tris: &[Tri], mode: Supports) -> f64 {
    if mode == Supports::Off || tris.is_empty() {
        return 0.;
    }
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in tris.iter().flatten() {
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    const N: usize = 48;
    let step = [(hi[0] - lo[0]) / N as f64, (hi[1] - lo[1]) / N as f64];
    if step.contains(&0.) {
        return 0.;
    }
    let mut columns = vec![Vec::new(); N * N];
    for tri in tris {
        let [a, b, c] = *tri;
        let (n, _) = area_normal(tri);
        if n.z.abs() < 1e-8 {
            continue;
        }
        let span = |i: usize| {
            let to_cell = |p: f64| (((p - lo[i]) / step[i]).floor() as usize).min(N - 1);
            to_cell(a[i].min(b[i]).min(c[i]))..=to_cell(a[i].max(b[i]).max(c[i]))
        };
        let det = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        for y in span(1) {
            for x in span(0) {
                let dx = lo[0] + (x as f64 + 0.5) * step[0] - a[0];
                let dy = lo[1] + (y as f64 + 0.5) * step[1] - a[1];
                let u = (dx * (c[1] - a[1]) - dy * (c[0] - a[0])) / det;
                let v = ((b[0] - a[0]) * dy - (b[1] - a[1]) * dx) / det;
                if u >= 0. && v >= 0. && u + v <= 1. {
                    columns[y * N + x].push((a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]), n.z));
                }
            }
        }
    }
    let mut length = 0.;
    let limit = -50_f64.to_radians().cos();
    for hits in &mut columns {
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut floor = lo[2];
        for (i, &(z, n)) in hits.iter().enumerate() {
            if n < limit && (mode == Supports::Everywhere || i == 0) && z - floor > 0.01 {
                length += z - floor;
            }
            floor = z;
        }
    }
    length * step[0] * step[1] * SUPPORT_FILL
}

/// The six ways up, best first.
pub fn choices(tris: &[Tri], pivot: Point, mode: Supports) -> Vec<Choice> {
    let mut out: Vec<Choice> = WAYS
        .iter()
        .map(|&(name, axis, degrees)| {
            let m = Motion::rotation(axis, degrees, pivot);
            let turned: Vec<Tri> = tris.iter().map(|t| t.map(|p| m.point(p))).collect();
            let (overhang_mm2, _, contact_mm2, height) = measure(&turned);
            let support_mm3 = support_volume(&turned, mode);
            let mut notes = Vec::new();
            let mut score = support_mm3 * 0.05 + height * 0.3;
            if overhang_mm2 < 1. {
                notes.push("no significant steep overhangs detected".to_owned());
            } else {
                notes.push(format!("{} steep overhang (may need support)", crate::units::mm2(overhang_mm2)));
            }
            if contact_mm2 < 20. {
                score += 40.;
                notes.push("small footprint, may tip or lift".to_owned());
            } else {
                notes.push(format!("{} on the bed", crate::units::mm2(contact_mm2)));
            }
            notes.push(format!("{} tall", crate::units::mm(height)));
            // Tall and thin: layers stack up the thin way and snap easily.
            let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for p in turned.iter().flatten() {
                for i in 0..2 {
                    lo[i] = lo[i].min(p[i]);
                    hi[i] = hi[i].max(p[i]);
                }
            }
            let narrow = (hi[0] - lo[0]).min(hi[1] - lo[1]);
            if height > 3. * narrow {
                score += 15.;
                notes.push("tall and thin: snaps along the layers if bent".to_owned());
            }
            Choice {
                name,
                axis,
                degrees,
                overhang_mm2,
                support_mm3,
                height,
                contact_mm2,
                score,
                notes,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        // With supports OFF, the sliced support estimate is zero for every
        // candidate, irrespective of the geometry. Prefer orientations with
        // negligible steep overhangs and otherwise minimize their area before
        // comparing print height and contact. This is a geometry heuristic,
        // not a guarantee that a bridge or overhang will print unsupported.
        let primary = if mode == Supports::Off {
            let risk = |c: &Choice| if c.overhang_mm2 < 1. { 0. } else { c.overhang_mm2 };
            risk(a).total_cmp(&risk(b))
        } else {
            a.support_mm3.total_cmp(&b.support_mm3)
        };
        primary.then_with(|| a.score.total_cmp(&b.score))
    });
    out
}

/// Grams of support plastic for `support_mm3` at `density_kg_m3`.
pub fn support_grams(support_mm3: f64, density_kg_m3: f64) -> f64 {
    support_mm3 * density_kg_m3 * 1e-6
}

/// Pillars from each overhang down to the bed, for the 3D view: at most
/// `limit` of them, spread over the overhangs.
pub fn pillars(tris: &[Tri], limit: usize) -> Vec<[[f64; 3]; 2]> {
    let low = tris
        .iter()
        .flatten()
        .map(|p| p[2])
        .fold(f64::INFINITY, f64::min);
    let mut out = Vec::new();
    for t in tris {
        let (n, area) = area_normal(t);
        if n.z >= -OVERHANG || t.iter().all(|p| p[2] <= low + 0.3) {
            continue;
        }
        // Big triangles get a pillar at each corner too.
        let centre = [0, 1, 2].map(|i| (t[0][i] + t[1][i] + t[2][i]) / 3.);
        let mut spots = vec![centre];
        if area > 20. {
            for p in t {
                spots.push([0, 1, 2].map(|i| 0.7 * p[i] + 0.3 * centre[i]));
            }
        }
        for p in spots {
            out.push([p, [p[0], p[1], low]]);
        }
    }
    let every = out.len().div_ceil(limit.max(1)).max(1);
    out.into_iter().step_by(every).collect()
}

/// The middle of a body's bounds, the point it turns about.
pub fn pivot(doc: &Document, id: BodyId) -> Option<Point> {
    let (low, high) = doc.bodies()[doc.index_of(id)?].bounds();
    Some(std::array::from_fn(|i| 0.5 * (low[i] + high[i])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print_preview::body_triangles;
    use cad_model::{Body, Curve, Profile};

    #[test]
    fn a_t_shape_prints_best_lying_flat() {
        // A T: a wide bar on top of a thin stem. Standing up, the bar's
        // underside overhangs; upside down it doesn't.
        let kernel = crate::test_engine::kernel();
        let pts = [
            [0., 0.],
            [40., 0.],
            [40., 8.],
            [24., 8.],
            [24., 30.],
            [16., 30.],
            [16., 8.],
            [0., 8.],
        ];
        // Draw it in XZ so the T stands up (stem pointing down, bar on top).
        let p3 = |p: [f64; 2]| [p[0], 0., 30. - p[1]];
        let profile = Profile {
            curves: (0..8)
                .map(|i| Curve::Line {
                    a: p3(pts[i]),
                    b: p3(pts[(i + 1) % 8]),
                })
                .collect(),
            normal: [0., 1., 0.],
        };
        let t = Body::extrude_profile(profile, 10.).unwrap();
        let tris = body_triangles(&kernel, &t);
        let best = choices(&tris, [20., 5., 15.], Supports::Smart);
        // Flat on its face is best: no overhangs and only 10 mm tall.
        assert!(
            matches!(best[0].name, "On its front" | "On its back"),
            "{best:#?}"
        );
        assert!(best[0].overhang_mm2 < 1. && (best[0].height - 10.).abs() < 0.01);
        // Upside down needs no support either, but stands 30 mm tall.
        let flipped = best.iter().find(|c| c.name == "Upside down").unwrap();
        assert!(flipped.overhang_mm2 < 1. && flipped.score > best[0].score);
        let as_is = best.iter().find(|c| c.name == "As it is").unwrap();
        // The two arms' undersides: 2 × 16 × 10 mm.
        assert!((as_is.overhang_mm2 - 320.).abs() < 1., "{as_is:?}");
        assert!(as_is.support_mm3 > 0.);
        assert!(!pillars(&tris, 100).is_empty());
    }

    #[test]
    fn bed_contact_does_not_exempt_a_steep_facet_rising_off_the_bed() {
        let bed = [[0., 0., 0.], [0., 2., 0.], [2., 0., 0.]];
        let (overhang, _, contact, _) = measure(&[bed]);
        assert_eq!(overhang, 0.);
        assert_eq!(contact, 2.);
        // The far corner is raised, but the centroid is only 0.2 mm
        // above the bed. Counting it by centroid alone hides its overhang.
        let slope = [[0., 0., 0.], [0., 2., 0.], [2., 0., 0.6]];
        let (overhang, _, contact, _) = measure(&[slope]);
        assert!(overhang > 2.);
        assert_eq!(contact, 0.);
        assert!(pillars(&[bed], 100).is_empty());
        assert!(!pillars(&[slope], 100).is_empty());
    }

    #[test]
    fn supports_off_prioritizes_low_overhang_before_print_height() {
        // A long T: standing up and flipped are equally short, and both
        // have ample bed contact. The old support-off ranking broke the tie
        // in favour of the unsupported arms because both support volumes
        // are zero.
        let kernel = crate::test_engine::kernel();
        let pts = [
            [0., 0.], [40., 0.], [40., 8.], [24., 8.],
            [24., 30.], [16., 30.], [16., 8.], [0., 8.],
        ];
        let p3 = |p: [f64; 2]| [p[0], 0., 30. - p[1]];
        let profile = Profile {
            curves: (0..8).map(|i| Curve::Line {
                a: p3(pts[i]), b: p3(pts[(i + 1) % 8]),
            }).collect(),
            normal: [0., 1., 0.],
        };
        let body = Body::extrude_profile(profile, 60.).unwrap();
        let tris = body_triangles(&kernel, &body);
        let choices = choices(&tris, [20., 30., 15.], Supports::Off);
        let upright = choices.iter().find(|c| c.name == "As it is").unwrap();
        assert!(upright.overhang_mm2 > 1000.);
        assert!(choices.iter().all(|c| c.support_mm3 == 0.));
        assert_eq!(choices[0].name, "Upside down", "{choices:#?}");
        assert!(choices[0].overhang_mm2 < 1.);
        assert!((upright.height - choices[0].height).abs() < 0.01);
        assert!((upright.score - choices[0].score).abs() < 0.01,
            "previous ranking compared only these identical scores");
        assert!(choices[0].notes.iter().any(|n| n.contains("detected")));
    }

    #[test]
    fn a_plain_block_needs_no_support_any_way() {
        let kernel = crate::test_engine::kernel();
        let tris = body_triangles(
            &kernel,
            &Body::extrude_rectangle([0.; 3], 30., 20., 5.).unwrap(),
        );
        let best = choices(&tris, [15., 10., 2.5], Supports::Everywhere);
        assert!(best.iter().all(|c| c.support_mm3 == 0.));
        // Flat is best: shortest, most on the bed.
        assert!(best[0].height < 5.01, "{best:#?}");
    }
}
