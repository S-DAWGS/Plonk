//! Editing sketch curves: dragging handles, finding crossings, trimming pieces
//! away and rounding corners between two curves.
use super::*;

/// Draggable points of a sketch curve: line ends, or a spline piece's ends and its
/// two handles (a, c1, c2, b).
pub(super) fn handles(curve: &Curve) -> Vec<Point> {
    match *curve {
        Curve::Line { a, b } => vec![a, b],
        Curve::Bezier { a, c1, c2, b } => vec![a, c1, c2, b],
        _ => Vec::new(),
    }
}

/// The curve with handle `which` moved to `to`. Moving a spline's end carries its
/// neighbouring handle along, so the shape near the end keeps its direction.
fn with_handle(curve: &Curve, which: usize, to: Point) -> Curve {
    let shift = |p: Point, from: Point| [0, 1, 2].map(|i| p[i] + to[i] - from[i]);
    match *curve {
        Curve::Line { a, b } => {
            if which == 0 {
                Curve::Line { a: to, b }
            } else {
                Curve::Line { a, b: to }
            }
        }
        Curve::Bezier { a, c1, c2, b } => match which {
            0 => Curve::Bezier {
                a: to,
                c1: shift(c1, a),
                c2,
                b,
            },
            1 => Curve::Bezier { a, c1: to, c2, b },
            2 => Curve::Bezier { a, c1, c2: to, b },
            _ => Curve::Bezier {
                a,
                c1,
                c2: shift(c2, b),
                b: to,
            },
        },
        other => other,
    }
}

/// Curve swaps for dragging handle `which` of curve `index` from `from` to `to`.
/// Moving an end also moves the ends of lines and splines joined there.
pub(super) fn handle_swaps(
    doc: &Document,
    index: usize,
    which: usize,
    from: Point,
    to: Point,
) -> Vec<(usize, Vec<Curve>)> {
    let curves = doc.curves();
    let Some(curve) = curves.get(index) else {
        return Vec::new();
    };
    let mut swaps = vec![(index, vec![with_handle(curve, which, to)])];
    let is_end = match curve {
        Curve::Line { .. } => true,
        Curve::Bezier { .. } => which == 0 || which == 3,
        _ => false,
    };
    if is_end {
        for (i, other) in curves.iter().enumerate() {
            if i == index {
                continue;
            }
            let ends = handles(other);
            let last = ends.len().saturating_sub(1);
            for (k, p) in ends.iter().enumerate() {
                if (k == 0 || k == last) && distance(*p, from) < 1e-9 {
                    swaps.push((i, vec![with_handle(other, k, to)]));
                }
            }
        }
    }
    swaps
}

/// The visible, unlocked sketch curve nearest the cursor (within 9 px), and the
/// parameter along it nearest the cursor.
pub(super) fn curve_near(
    pos: [f32; 2],
    view: View,
    doc: &Document,
    viewport: [f32; 2],
) -> Option<(usize, f64)> {
    curve_near_access(pos, view, doc, viewport, false)
}

/// Know that a visible locked sketch is under the cursor, without making
/// it selectable or treating the ground behind it as an intended point.
pub(super) fn locked_curve_near(pos: [f32; 2], view: View, doc: &Document, viewport: [f32; 2]) -> bool {
    curve_near_access(pos, view, doc, viewport, true).is_some()
}

fn curve_near_access(
    pos: [f32; 2], view: View, doc: &Document, viewport: [f32; 2], locked: bool,
) -> Option<(usize, f64)> {
    let px = |p: Point| {
        let [x, y, _] = view.project(p);
        glam::Vec2::new(x * viewport[0] * 0.5, y * viewport[1] * 0.5)
    };
    let cursor = glam::Vec2::from_array(pos) * glam::Vec2::from_array(viewport) * 0.5;
    let mut best: Option<(f32, usize, f64)> = None;
    for (index, curve) in doc.curves().iter().enumerate() {
        let Some(sketch) = doc.curve_sketch(index) else {
            continue;
        };
        if !doc.is_sketch_shown(sketch) || doc.is_sketch_locked(sketch) != locked {
            continue;
        }
        // Match the polyline the viewport actually draws, rather than isolated
        // sample points. A long line can be thousands of pixels across at zoom.
        let samples = curve.samples();
        let count = samples.len() - 1;
        for (k, pair) in samples.windows(2).enumerate() {
            let start = px(pair[0]);
            let step = px(pair[1]) - start;
            let length2 = step.length_squared();
            let screen_t = if length2 > 0. {
                ((cursor - start).dot(step) / length2).clamp(0., 1.)
            } else {
                0.
            };
            let d = (start + step * screen_t - cursor).length();
            if d <= 9. && best.is_none_or(|(bd, ..)| d < bd) {
                // A fraction along a projected segment equals its world fraction
                // only in orthographic view. Recover the chord fraction under
                // perspective, so Trim still chooses the correct side of a crossing.
                let world_t = if view.is_perspective() && screen_t > 0. && screen_t < 1. {
                    let (mut lo, mut hi) = (0., 1.);
                    for _ in 0..24 {
                        let mid = (lo + hi) * 0.5;
                        let point = [0, 1, 2].map(|i| pair[0][i] + (pair[1][i] - pair[0][i]) * mid);
                        let projected_t = (px(point) - start).dot(step) / length2;
                        if projected_t < screen_t { lo = mid; } else { hi = mid; }
                    }
                    (lo + hi) * 0.5
                } else {
                    f64::from(screen_t)
                };
                best = Some((d, index, (k as f64 + world_t) / count as f64));
            }
        }
    }
    best.map(|(_, index, t)| (index, t))
}

/// Parameters where curve `index` meets other visible curves, sorted, inside (0, 1).
pub(super) fn crossings(doc: &Document, index: usize) -> Vec<f64> {
    let curves = doc.curves();
    let curve = curves[index];
    let mut out: Vec<f64> = Vec::new();
    for (i, other) in curves.iter().enumerate() {
        let shown = doc.curve_sketch(i).is_some_and(|s| doc.is_sketch_shown(s));
        if i == index || !shown {
            continue;
        }
        for t in intersections(&curve, other) {
            if t > 1e-7 && t < 1. - 1e-7 && out.iter().all(|u| (u - t).abs() > 1e-7) {
                out.push(t);
            }
        }
    }
    out.sort_by(f64::total_cmp);
    out
}

/// The parameter interval of curve `index` holding `t`, between neighbouring
/// crossings (a circle's interval may wrap past 1).
pub(super) fn trim_interval(doc: &Document, index: usize, t: f64) -> Option<(f64, f64)> {
    let cuts = crossings(doc, index);
    if let Curve::Circle { .. } = doc.curves()[index] {
        if cuts.len() < 2 {
            return None;
        }
        let k = cuts.iter().rposition(|&c| c <= t);
        return Some(match k {
            Some(k) if k + 1 < cuts.len() => (cuts[k], cuts[k + 1]),
            _ => (*cuts.last().unwrap(), cuts[0] + 1.),
        });
    }
    let lo = cuts.iter().rev().find(|&&c| c <= t).copied().unwrap_or(0.);
    let hi = cuts.iter().find(|&&c| c > t).copied().unwrap_or(1.);
    Some((lo, hi))
}

/// What remains of curve `index` after cutting away the piece around parameter `t`.
pub(super) fn trim_pieces(doc: &Document, index: usize, t: f64) -> Result<Vec<Curve>, String> {
    let curve = doc.curves()[index];
    let Some((lo, hi)) = trim_interval(doc, index, t) else {
        return Err("A circle needs two curves crossing it before it can be trimmed.".into());
    };
    if let Curve::Circle { centre, normal, .. } = curve {
        // Keep the rest of the circle: from the far crossing round to the near one.
        let arc = Curve::Arc {
            centre,
            normal,
            start: curve.at(hi.rem_euclid(1.)),
            end: curve.at(lo),
        };
        arc.validate().map_err(str::to_owned)?;
        return Ok(vec![arc]);
    }
    let mut pieces = Vec::new();
    if lo > 1e-7 {
        pieces.extend(curve.piece(0., lo));
    }
    if hi < 1. - 1e-7 {
        pieces.extend(curve.piece(hi, 1.));
    }
    Ok(pieces)
}

/// Parameters along `curve` where it meets `other`: sampled crossings refined with
/// Newton steps until the two points agree to 1e-10 mm.
fn intersections(curve: &Curve, other: &Curve) -> Vec<f64> {
    const N: usize = 96;
    let sample = |c: &Curve| -> Vec<Point> { (0..=N).map(|k| c.at(k as f64 / N as f64)).collect() };
    let (p, q) = (sample(curve), sample(other));
    let sub = |a: Point, b: Point| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: Point, b: Point| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let mut found = Vec::new();
    for i in 0..N {
        for j in 0..N {
            // Closest points of the two sample segments.
            let (d1, d2, r) = (sub(p[i + 1], p[i]), sub(q[j + 1], q[j]), sub(p[i], q[j]));
            let (a, e, f) = (dot(d1, d1), dot(d2, d2), dot(d2, r));
            let (b, c) = (dot(d1, d2), dot(d1, r));
            let denom = a * e - b * b;
            if denom.abs() < 1e-18 {
                continue;
            }
            let s = ((b * f - c * e) / denom).clamp(0., 1.);
            let u = ((a * f - b * c) / denom).clamp(0., 1.);
            let gap = sub(
                [0, 1, 2].map(|k| p[i][k] + d1[k] * s),
                [0, 1, 2].map(|k| q[j][k] + d2[k] * u),
            );
            if dot(gap, gap).sqrt() > 0.1 * (a.sqrt() + e.sqrt()) {
                continue;
            }
            // Gauss-Newton on |curve(t) - other(v)|².
            let (mut t, mut v) = ((i as f64 + s) / N as f64, (j as f64 + u) / N as f64);
            let h = 1e-7;
            for _ in 0..30 {
                let g = sub(curve.at(t), other.at(v));
                let jt = sub(curve.at(t + h), curve.at(t - h)).map(|x| x / (2. * h));
                let jv = sub(other.at(v + h), other.at(v - h)).map(|x| -x / (2. * h));
                let (aa, bb, cc) = (dot(jt, jt), dot(jt, jv), dot(jv, jv));
                let (ga, gb) = (dot(jt, g), dot(jv, g));
                let det = aa * cc - bb * bb;
                if det.abs() < 1e-24 {
                    break;
                }
                t -= (cc * ga - bb * gb) / det;
                v -= (aa * gb - bb * ga) / det;
            }
            let closed = |c: &Curve| matches!(c, Curve::Circle { .. });
            if closed(other) {
                v = v.rem_euclid(1.);
            }
            if closed(curve) {
                t = t.rem_euclid(1.);
            }
            let g = sub(curve.at(t), other.at(v));
            if (-1e-9..=1. + 1e-9).contains(&t)
                && (-1e-9..=1. + 1e-9).contains(&v)
                && dot(g, g).sqrt() < 1e-9
                && found.iter().all(|x: &f64| (x - t).abs() > 1e-7)
            {
                found.push(t.clamp(0., 1.));
            }
        }
    }
    found
}

/// Round the corner where two sketch lines meet near the cursor with an arc of
/// `radius`, trimming both lines back to where the arc touches them.
pub(super) fn round_corner(
    pos: [f32; 2],
    view: View,
    doc: &Document,
    viewport: [f32; 2],
    radius: f64,
) -> Result<Vec<(usize, Vec<Curve>)>, String> {
    let px = |p: Point| {
        let [x, y, _] = view.project(p);
        [x * viewport[0] * 0.5, y * viewport[1] * 0.5]
    };
    let cursor = [pos[0] * viewport[0] * 0.5, pos[1] * viewport[1] * 0.5];
    // The line end nearest the cursor, then the other line ending there.
    let mut nearest: Option<(f32, Point)> = None;
    for (i, curve) in doc.curves().iter().enumerate() {
        let shown = doc.curve_sketch(i).is_some_and(|s| doc.is_sketch_shown(s));
        if let (true, Curve::Line { a, b }) = (shown, curve) {
            for p in [*a, *b] {
                let q = px(p);
                let d = (q[0] - cursor[0]).hypot(q[1] - cursor[1]);
                if d <= 14. && nearest.is_none_or(|(nd, _)| d < nd) {
                    nearest = Some((d, p));
                }
            }
        }
    }
    let Some((_, corner)) = nearest else {
        return Err("Click on the corner where two lines meet.".into());
    };
    let lines: Vec<(usize, Point)> = doc
        .curves()
        .iter()
        .enumerate()
        .filter_map(|(i, c)| match *c {
            Curve::Line { a, b } if distance(a, corner) < 1e-9 => Some((i, b)),
            Curve::Line { a, b } if distance(b, corner) < 1e-9 => Some((i, a)),
            _ => None,
        })
        .collect();
    let [(i1, far1), (i2, far2)] = lines[..] else {
        return Err("A corner needs exactly two lines meeting at it.".into());
    };
    let unit = |p: Point| {
        let d = [0, 1, 2].map(|k| p[k] - corner[k]);
        let l = distance(p, corner);
        (d.map(|x| x / l), l)
    };
    let ((u1, l1), (u2, l2)) = (unit(far1), unit(far2));
    let cos = (0..3).map(|k| u1[k] * u2[k]).sum::<f64>().clamp(-1., 1.);
    let angle = cos.acos();
    if !(1e-3..=std::f64::consts::PI - 1e-3).contains(&angle) {
        return Err("The lines are in a straight line; there is no corner to round.".into());
    }
    let back = radius / (angle / 2.).tan();
    if back >= l1.min(l2) - 1e-9 {
        return Err(format!(
            "A {} mm round needs longer lines. Try a smaller radius.",
            round(radius)
        ));
    }
    let t1 = [0, 1, 2].map(|k| corner[k] + u1[k] * back);
    let t2 = [0, 1, 2].map(|k| corner[k] + u2[k] * back);
    let bisector = {
        let s = [0, 1, 2].map(|k| u1[k] + u2[k]);
        let l = (0..3).map(|k| s[k] * s[k]).sum::<f64>().sqrt();
        s.map(|x| x / l)
    };
    let reach = radius / (angle / 2.).sin();
    let centre = [0, 1, 2].map(|k| corner[k] + bisector[k] * reach);
    let (r1, r2) = (
        [0, 1, 2].map(|k| t1[k] - centre[k]),
        [0, 1, 2].map(|k| t2[k] - centre[k]),
    );
    let n = cross(r1, r2);
    let ln = (0..3).map(|k| n[k] * n[k]).sum::<f64>().sqrt();
    let arc = Curve::Arc {
        centre,
        normal: n.map(|x| x / ln),
        start: t1,
        end: t2,
    };
    // Each line keeps its far end and is cut back to where the arc touches it.
    let keep = |i: usize, cut: Point| match doc.curves()[i] {
        Curve::Line { a, b } if distance(a, corner) < 1e-9 => Curve::Line { a: cut, b },
        Curve::Line { a, .. } => Curve::Line { a, b: cut },
        other => other,
    };
    Ok(vec![
        (i1, vec![keep(i1, t1), arc]),
        (i2, vec![keep(i2, t2)]),
    ])
}
