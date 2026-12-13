//! Overhang map: colour each triangle by how steeply it hangs, so you can
//! see before slicing where a part will need support. Z is up (the part as
//! it sits on the bed after the chosen orientation).

pub type Tri = [[f64; 3]; 3];

/// Default limit: faces tilted more than this from vertical start to sag.
pub const DEFAULT_THRESHOLD: f64 = 45.;
/// Yellow runs this many degrees past the limit; beyond it is red.
pub const BORDERLINE: f64 = 15.;
/// Faces whose middle is this close to the lowest point sit on the bed.
const BED_MM: f64 = 0.3;
const EPS: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Faces up, or leans less than the limit from vertical.
    Fine,
    /// Just past the limit: may print with some sag.
    Borderline,
    /// Nearly flat and facing down: needs support.
    Needs,
}

impl Class {
    pub fn colour(self) -> [f32; 3] {
        match self {
            Class::Fine => [0.25, 0.75, 0.40],
            Class::Borderline => [0.95, 0.80, 0.25],
            Class::Needs => [0.95, 0.30, 0.28],
        }
    }
}

/// How a face with this unit `normal` prints. `on_bed` faces rest on the
/// bed, so they are never overhangs. `threshold` is degrees from vertical.
pub fn classify(normal: [f64; 3], on_bed: bool, threshold: f64) -> Class {
    let nz = normal[2];
    if on_bed || nz >= 0. {
        return Class::Fine;
    }
    // 0° = vertical wall, 90° = flat ceiling.
    let angle = (-nz).clamp(0., 1.).asin().to_degrees();
    if angle < threshold - EPS {
        Class::Fine
    } else if angle < threshold + BORDERLINE - EPS {
        Class::Borderline
    } else {
        Class::Needs
    }
}

fn unit_normal(t: &Tri) -> ([f64; 3], f64) {
    let u = [0, 1, 2].map(|i| t[1][i] - t[0][i]);
    let v = [0, 1, 2].map(|i| t[2][i] - t[0][i]);
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if len == 0. {
        return ([0.; 3], 0.);
    }
    (n.map(|c| c / len), 0.5 * len)
}

fn lowest(tris: &[Tri]) -> f64 {
    tris.iter().flatten().map(|p| p[2]).fold(f64::INFINITY, f64::min)
}

/// Each triangle's class, in order.
pub fn classes(tris: &[Tri], threshold: f64) -> Vec<Class> {
    let low = lowest(tris);
    tris.iter()
        .map(|t| {
            let (n, _) = unit_normal(t);
            let z = (t[0][2] + t[1][2] + t[2][2]) / 3.;
            classify(n, z - low < BED_MM, threshold)
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    /// Red area, mm².
    pub needs_mm2: f64,
    /// Yellow area, mm².
    pub borderline_mm2: f64,
    pub total_mm2: f64,
}

impl Summary {
    pub fn percent(&self) -> f64 {
        if self.total_mm2 > 0. { 100. * self.needs_mm2 / self.total_mm2 } else { 0. }
    }

    /// One plain sentence for the panel.
    pub fn sentence(&self) -> String {
        if self.needs_mm2 < 0.5 {
            "No steep overhangs".to_string()
        } else {
            format!(
                "Overhang area {:.0} mm² ({:.0}% of the surface) — supports suggested",
                self.needs_mm2,
                self.percent()
            )
        }
    }
}

pub fn summarise(tris: &[Tri], threshold: f64) -> Summary {
    let mut s = Summary::default();
    for (t, c) in tris.iter().zip(classes(tris, threshold)) {
        let area = unit_normal(t).1;
        s.total_mm2 += area;
        match c {
            Class::Needs => s.needs_mm2 += area,
            Class::Borderline => s.borderline_mm2 += area,
            Class::Fine => {}
        }
    }
    s
}

/// Coloured lines over the model: every triangle's edges, plus a spoke to
/// its middle for the yellow and red ones so they read as filled. At most
/// `limit` triangles are drawn, spread evenly.
pub fn colour_lines(tris: &[Tri], threshold: f64, limit: usize) -> Vec<([[f64; 3]; 2], Class)> {
    let cls = classes(tris, threshold);
    let step = tris.len().div_ceil(limit.max(1)).max(1);
    let mut out = Vec::new();
    for (t, c) in tris.iter().zip(cls).step_by(step) {
        for i in 0..3 {
            out.push(([t[i], t[(i + 1) % 3]], c));
        }
        if c != Class::Fine {
            let mid = [0, 1, 2].map(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.);
            for p in t {
                out.push(([*p, mid], c));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slope(deg_from_horizontal: f64) -> [f64; 3] {
        // Downward-facing face tilted this far from flat.
        let a = deg_from_horizontal.to_radians();
        [a.sin(), 0., -a.cos()]
    }

    #[test]
    fn up_facing_is_fine() {
        assert_eq!(classify([0., 0., 1.], false, 45.), Class::Fine);
    }

    #[test]
    fn vertical_wall_is_fine() {
        assert_eq!(classify([1., 0., 0.], false, 45.), Class::Fine);
    }

    #[test]
    fn exactly_at_the_threshold_is_borderline() {
        assert_eq!(classify(slope(45.), false, 45.), Class::Borderline);
        assert_eq!(classify(slope(60.), false, 45.), Class::Fine);
    }

    #[test]
    fn a_30_degree_downward_slope_is_red() {
        assert_eq!(classify(slope(30.), false, 45.), Class::Needs);
        assert_eq!(classify([0., 0., -1.], false, 45.), Class::Needs);
    }

    #[test]
    fn faces_on_the_bed_are_not_overhangs() {
        assert_eq!(classify([0., 0., -1.], true, 45.), Class::Fine);
        let bed = box_tris(0.);
        assert_eq!(summarise(&bed, 45.).needs_mm2, 0.);
        assert_eq!(summarise(&bed, 45.).sentence(), "No steep overhangs");
    }

    #[test]
    fn the_threshold_moves_the_colours() {
        // 50° from vertical: yellow at 45, green at 60.
        let n = [0., (40f64).to_radians().sin() * -1., 0.];
        let _ = n;
        let n = slope(40.); // 50° from vertical
        assert_eq!(classify(n, false, 45.), Class::Borderline);
        assert_eq!(classify(n, false, 60.), Class::Fine);
    }

    /// Axis-aligned box 4 x 4 x 4 with its underside at `z0`.
    fn box_tris(z0: f64) -> Vec<Tri> {
        let (x, y, z) = (4., 4., z0 + 4.);
        let p = |a: f64, b: f64, c: f64| [a, b, c];
        let quad = |a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]| vec![[a, b, c], [a, c, d]];
        let mut v = Vec::new();
        v.extend(quad(p(0., 0., z0), p(0., y, z0), p(x, y, z0), p(x, 0., z0))); // bottom, faces down
        v.extend(quad(p(0., 0., z), p(x, 0., z), p(x, y, z), p(0., y, z))); // top
        v.extend(quad(p(0., 0., z0), p(x, 0., z0), p(x, 0., z), p(0., 0., z)));
        v.extend(quad(p(0., y, z0), p(0., y, z), p(x, y, z), p(x, y, z0)));
        v.extend(quad(p(0., 0., z0), p(0., 0., z), p(0., y, z), p(0., y, z0)));
        v.extend(quad(p(x, 0., z0), p(x, y, z0), p(x, y, z), p(x, 0., z)));
        v
    }

    #[test]
    fn a_ledge_adds_its_underside_area() {
        // Post on the bed with a 4 x 4 slab (1 mm thick) hanging out over
        // nothing: its underside is 16 mm² of overhang.
        let mut tris = box_tris(0.);
        let mut slab = box_tris(10.);
        for t in &mut slab {
            for p in t.iter_mut() {
                p[2] -= 3.; // slab spans z 7..11
            }
        }
        tris.extend(slab);
        let s = summarise(&tris, 45.);
        assert!((s.needs_mm2 - 16.).abs() < 1e-9, "{s:?}");
        assert!(s.sentence().contains("16 mm²") && s.sentence().contains("supports suggested"));
        assert!((s.percent() - 100. * 16. / s.total_mm2).abs() < 1e-9);
    }

    #[test]
    fn colour_lines_cover_each_triangle() {
        let tris = box_tris(0.);
        assert_eq!(colour_lines(&tris, 45., 100).len(), tris.len() * 3);
        assert!(colour_lines(&tris, 45., 4).len() < tris.len() * 3);
    }
}
