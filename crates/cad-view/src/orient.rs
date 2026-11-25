//! Which way up to print a part, and how much support it would need.
//!
//! Each of the six ways a part can sit on the bed (a quarter turn about X or
//! Y, or upside down) is scored from its triangles: overhangs past 45° that
//! need support, how tall it stands (print time), and how much of it touches
//! the bed (so it doesn't tip or lift).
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
        if z - low < 0.3 {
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

/// The six ways up, best first.
pub fn choices(tris: &[Tri], pivot: Point) -> Vec<Choice> {
    let mut out: Vec<Choice> = WAYS
        .iter()
        .map(|&(name, axis, degrees)| {
            let m = Motion::rotation(axis, degrees, pivot);
            let turned: Vec<Tri> = tris.iter().map(|t| t.map(|p| m.point(p))).collect();
            let (overhang_mm2, support_mm3, contact_mm2, height) = measure(&turned);
            let mut notes = Vec::new();
            let mut score = support_mm3 * 0.05 + height * 0.3;
            if overhang_mm2 < 1. {
                notes.push("no supports".to_owned());
            } else {
                notes.push(format!("{overhang_mm2:.0} mm² needs support"));
            }
            if contact_mm2 < 20. {
                score += 40.;
                notes.push("small footprint, may tip or lift".to_owned());
            } else {
                notes.push(format!("{contact_mm2:.0} mm² on the bed"));
            }
            notes.push(format!("{height:.1} mm tall"));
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
    out.sort_by(|a, b| a.score.total_cmp(&b.score));
    out
}

/// Grams of support plastic for `support_mm3` at `density_kg_m3`.
pub fn support_grams(support_mm3: f64, density_kg_m3: f64) -> f64 {
    support_mm3 * density_kg_m3 * 1e-6
}

/// Pillars from each overhang down to the bed, for the 3D view: at most
/// `limit` of them, spread over the overhangs.
pub fn pillars(tris: &[Tri], limit: usize) -> Vec<[[f64; 3]; 2]> {
    let low = tris.iter().flatten().map(|p| p[2]).fold(f64::INFINITY, f64::min);
    let mut out = Vec::new();
    for t in tris {
        let (n, area) = area_normal(t);
        let z = (t[0][2] + t[1][2] + t[2][2]) / 3.;
        if n.z >= -OVERHANG || z - low < 0.3 {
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
    use cad_occt::OcctKernel;

    #[test]
    fn a_t_shape_prints_best_lying_flat() {
        // A T: a wide bar on top of a thin stem. Standing up, the bar's
        // underside overhangs; upside down it doesn't.
        let kernel = OcctKernel::default();
        let pts = [[0., 0.], [40., 0.], [40., 8.], [24., 8.], [24., 30.], [16., 30.], [16., 8.], [0., 8.]];
        // Draw it in XZ so the T stands up (stem pointing down, bar on top).
        let p3 = |p: [f64; 2]| [p[0], 0., 30. - p[1]];
        let profile = Profile {
            curves: (0..8)
                .map(|i| Curve::Line { a: p3(pts[i]), b: p3(pts[(i + 1) % 8]) })
                .collect(),
            normal: [0., 1., 0.],
        };
        let t = Body::extrude_profile(profile, 10.).unwrap();
        let tris = body_triangles(&kernel, &t);
        let best = choices(&tris, [20., 5., 15.]);
        // Flat on its face is best: no overhangs and only 10 mm tall.
        assert!(matches!(best[0].name, "On its front" | "On its back"), "{best:#?}");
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
    fn a_plain_block_needs_no_support_any_way() {
        let kernel = OcctKernel::default();
        let tris = body_triangles(&kernel, &Body::extrude_rectangle([0.; 3], 30., 20., 5.).unwrap());
        let best = choices(&tris, [15., 10., 2.5]);
        assert!(best.iter().all(|c| c.support_mm3 == 0.));
        // Flat is best: shortest, most on the bed.
        assert!(best[0].height < 5.01, "{best:#?}");
    }
}
