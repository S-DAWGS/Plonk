//! Sketch into solid, the quick way: closed sketch shapes get a light fill so
//! you can see which can become solid, a picked one becomes a solid in one
//! click (shapes inside it become holes, like a washer), and a shape that
//! isn't closed says where its gap is.
use cad_model::{closed_loops, Body, BodyId, BooleanOp, Curve, Document, Feature, Point, Profile};
use cad_occt::OcctKernel;
use glam::DVec3;

fn same(a: Point, b: Point) -> bool {
    DVec3::from_array(a).distance(DVec3::from_array(b)) < 1e-6
}

fn holds(profile: &Profile, curve: &Curve) -> bool {
    profile.curves.iter().any(|c| c == curve || *c == curve.reversed())
}

/// A profile's outline flattened into its own plane's 2D coordinates.
fn flat(profile: &Profile, u: DVec3, v: DVec3) -> Vec<[f64; 2]> {
    profile
        .outline()
        .into_iter()
        .map(|p| {
            let p = DVec3::from_array(p);
            [p.dot(u), p.dot(v)]
        })
        .collect()
}

fn inside(p: [f64; 2], polygon: &[[f64; 2]]) -> bool {
    let mut hit = false;
    let mut j = polygon.len().saturating_sub(1);
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            hit = !hit;
        }
        j = i;
    }
    hit
}

fn frame(normal: Point) -> (DVec3, DVec3, DVec3) {
    let n = DVec3::from_array(normal).normalize();
    let helper = if n.z.abs() < 0.9 { DVec3::Z } else { DVec3::X };
    let u = n.cross(helper).normalize();
    (n, u, n.cross(u))
}

/// The closed shape that sketch curve `index` belongs to, and the closed
/// shapes inside it on the same plane (its holes).
pub fn shape_of(curves: &[Curve], index: usize) -> Option<(Profile, Vec<Profile>)> {
    let curve = curves.get(index)?;
    let loops = closed_loops(curves);
    let outer = loops.iter().find(|l| holds(l, curve))?.clone();
    let (n, u, v) = frame(outer.normal);
    let level = DVec3::from_array(outer.outline()[0]).dot(n);
    let ring = flat(&outer, u, v);
    let holes = loops
        .into_iter()
        .filter(|l| !holds(l, curve))
        .filter(|l| {
            let first = DVec3::from_array(l.outline()[0]);
            (first.dot(n) - level).abs() < 1e-6
                && DVec3::from_array(l.normal).cross(n).length() < 1e-6
                && flat(l, u, v).iter().all(|p| inside(*p, &ring))
        })
        .collect();
    Some((outer, holes))
}

/// A solid `thickness` thick (negative: the other way) from the closed shape
/// that curve `index` is part of, with the shapes inside it cut out.
pub fn solid(curves: &[Curve], index: usize, thickness: f64) -> Result<Body, String> {
    if !thickness.is_finite() || thickness.abs() < 1e-6 {
        return Err("Give it a thickness.".into());
    }
    let Some((outer, holes)) = shape_of(curves, index) else {
        return Err(match open_gap(curves, index) {
            Some((_, _, gap)) => format!("This shape isn't closed: there's a {gap:.2} mm gap (marked in red). Drag the ends together, then try again."),
            None => "This curve isn't part of a closed shape.".into(),
        });
    };
    let normal = DVec3::from_array(outer.normal);
    let mut body = Body::extrude_profile(outer, thickness)?;
    let sign = thickness.signum();
    for hole in holes {
        // Start a little outside and go a little past, so the cut is clean.
        let shifted = Profile {
            curves: hole
                .curves
                .iter()
                .map(|c| c.moved(&cad_model::Motion::translation((-normal * sign * 0.5).to_array())))
                .collect(),
            normal: hole.normal,
        };
        let cutter = Body::extrude_profile(shifted, thickness + sign)?;
        body = body.with_feature(Feature::Boolean { op: BooleanOp::Subtract, body: Box::new(cutter) })?;
    }
    Ok(body)
}

/// Make the solid and add it as a new body, as one undo step.
pub fn make(doc: &mut Document, kernel: &OcctKernel, index: usize, thickness: f64) -> Result<BodyId, String> {
    let body = solid(doc.curves(), index, thickness)?;
    kernel.evaluate(&body).as_ref().as_ref().map_err(|e| format!("It didn't build: {e}"))?;
    let id = doc.next_body_id();
    doc.add(body);
    doc.name_last_step(format!("Solid from sketch, {} mm", (thickness * 1e4).round() / 1e4));
    Ok(id)
}

/// For an open chain of lines and arcs: the two loose ends closest to each
/// other, and the gap between them.
pub fn open_gap(curves: &[Curve], index: usize) -> Option<(Point, Point, f64)> {
    let ends: Vec<(usize, Point)> = curves
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.ends().map(|(a, b)| [(i, a), (i, b)]))
        .flatten()
        .collect();
    // The chain the picked curve is in: everything joined to it end to end.
    let mut chain = vec![index];
    let mut k = 0;
    while k < chain.len() {
        let here = chain[k];
        for &(i, p) in &ends {
            if !chain.contains(&i) && ends.iter().any(|&(j, q)| j == here && same(p, q)) {
                chain.push(i);
            }
        }
        k += 1;
    }
    let loose: Vec<Point> = ends
        .iter()
        .filter(|(i, _)| chain.contains(i))
        .map(|&(_, p)| p)
        .filter(|p| ends.iter().filter(|(i, q)| chain.contains(i) && same(*p, *q)).count() == 1)
        .collect();
    let mut best: Option<(Point, Point, f64)> = None;
    for (a, p) in loose.iter().enumerate() {
        for q in &loose[a + 1..] {
            let d = DVec3::from_array(*p).distance(DVec3::from_array(*q));
            if best.is_none_or(|(_, _, b)| d < b) {
                best = Some((*p, *q, d));
            }
        }
    }
    best
}

/// Triangles filling a simple polygon (ear clipping), as index triples.
pub fn triangulate(points: &[[f32; 2]]) -> Vec<[usize; 3]> {
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let area: f32 = (0..n)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    let mut left: Vec<usize> = if area >= 0. { (0..n).collect() } else { (0..n).rev().collect() };
    let cross = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let mut out = Vec::new();
    let mut guard = 0;
    while left.len() > 3 && guard < n * n {
        guard += 1;
        let m = left.len();
        let mut clipped = false;
        for k in 0..m {
            let (i, j, l) = (left[(k + m - 1) % m], left[k], left[(k + 1) % m]);
            let (a, b, c) = (points[i], points[j], points[l]);
            if cross(a, b, c) <= 0. {
                continue;
            }
            let blocked = left.iter().any(|&o| {
                o != i && o != j && o != l && {
                    let p = points[o];
                    cross(a, b, p) >= 0. && cross(b, c, p) >= 0. && cross(c, a, p) >= 0.
                }
            });
            if !blocked {
                out.push([i, j, l]);
                left.remove(k);
                clipped = true;
                break;
            }
        }
        if !clipped {
            break;
        }
    }
    if left.len() == 3 {
        out.push([left[0], left[1], left[2]]);
    }
    out
}

/// A light fill over every closed sketch shape, so it's clear which can
/// become solid.
pub fn paint_fills(painter: &egui::Painter, screen: &impl Fn(Point) -> egui::Pos2, curves: &[Curve]) {
    let fill = egui::Color32::from_rgba_unmultiplied(106, 175, 169, 38);
    for profile in closed_loops(curves) {
        let points: Vec<egui::Pos2> = profile.outline().into_iter().map(screen).collect();
        let flat: Vec<[f32; 2]> = points.iter().map(|p| [p.x, p.y]).collect();
        let mut mesh = egui::Mesh::default();
        for p in &points {
            mesh.colored_vertex(*p, fill);
        }
        for [a, b, c] in triangulate(&flat) {
            mesh.add_triangle(a as u32, b as u32, c as u32);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// Area and perimeter of the sketch's closed shapes, shown in the side panel.
/// Nothing is shown when the sketch has no closed shape.
pub fn area_readout(ui: &mut egui::Ui, curves: &[Curve]) {
    let Some(measure) = cad_model::measure_sketch(curves) else {
        return;
    };
    ui.group(|ui| {
        for (i, line) in cad_model::sketch_readout(&measure).into_iter().enumerate() {
            let text = egui::RichText::new(line);
            ui.label(if i == 0 { text.strong() } else { text.weak() });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(a: [f64; 2], b: [f64; 2]) -> Curve {
        Curve::Line { a: [a[0], a[1], 0.], b: [b[0], b[1], 0.] }
    }

    fn square(x: f64, y: f64, s: f64) -> Vec<Curve> {
        vec![
            line([x, y], [x + s, y]),
            line([x + s, y], [x + s, y + s]),
            line([x + s, y + s], [x, y + s]),
            line([x, y + s], [x, y]),
        ]
    }

    #[test]
    fn a_square_with_a_circle_inside_becomes_a_washer() {
        let kernel = OcctKernel::default();
        let mut curves = square(0., 0., 30.);
        curves.push(Curve::Circle { centre: [15., 15., 0.], normal: [0., 0., 1.], radius: 5. });
        let body = solid(&curves, 1, 4.).unwrap();
        let volume = kernel.evaluate(&body).as_ref().as_ref().unwrap().facts.volume;
        let want = 30. * 30. * 4. - std::f64::consts::PI * 25. * 4.;
        assert!((volume - want).abs() < 0.05, "{volume} vs {want}");
        // Downwards works too.
        assert!(solid(&curves, 0, -4.).is_ok());
    }

    #[test]
    fn an_open_shape_says_where_its_gap_is() {
        let mut curves = square(0., 0., 30.);
        curves[3] = line([0., 30.], [0., 0.3]);
        let (a, b, gap) = open_gap(&curves, 0).unwrap();
        assert!((gap - 0.3).abs() < 1e-9, "{gap}");
        assert!([a, b].contains(&[0., 0.3, 0.]));
        let error = solid(&curves, 2, 5.).unwrap_err();
        assert!(error.contains("0.30 mm gap"), "{error}");
        assert!(open_gap(&square(0., 0., 5.), 0).is_none(), "closed: no gap");
    }

    #[test]
    fn a_dented_four_corner_shape_fills_inside_itself() {
        // A quad dented at its last corner, as perspective can make a box top.
        let q = [[0., 0.], [10., 0.], [10., 10.], [6., 3.]];
        let tris = triangulate(&q);
        assert_eq!(tris.len(), 2);
        let area: f32 = tris
            .iter()
            .map(|[a, b, c]| {
                let (a, b, c) = (q[*a], q[*b], q[*c]);
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.
            })
            .sum();
        // The quad's area is 35. A fan from corner 0 covers 65 and spills
        // outside it; the ear-clipped fill matches exactly.
        assert!((area - 35.).abs() < 1e-4, "{area}");
        // Either winding works.
        let mut back = q;
        back.reverse();
        assert_eq!(triangulate(&back).len(), 2);
    }

    #[test]
    fn concave_outlines_fill_without_spilling() {
        // An L shape: 6 corners, 4 triangles, covering exactly its area (4).
        let l = [[0., 0.], [3., 0.], [3., 1.], [1., 1.], [1., 2.], [0., 2.]];
        let tris = triangulate(&l);
        assert_eq!(tris.len(), 4);
        let area: f32 = tris
            .iter()
            .map(|[a, b, c]| {
                let (a, b, c) = (l[*a], l[*b], l[*c]);
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.
            })
            .sum();
        assert!((area - 4.).abs() < 1e-5, "{area}");
    }
}
