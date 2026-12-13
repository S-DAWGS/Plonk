//! Sketch constraints: rules a sketch keeps when you edit it. A line stays
//! horizontal, two lines stay parallel, a side stays 40 mm.
//!
//! Each rule names sketch curves by their place in the document's curve list.
//! They're kept with the parameters (`constraint parallel 3 5`), so they save
//! and undo with the scene. The solver moves the sketch's points, a little at
//! a time, until every rule holds; points that touch stay joined, and a point
//! you're dragging stays under your cursor.
use cad_model::{Curve, Document, Point};
use glam::DVec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rule {
    Horizontal(usize),
    Vertical(usize),
    Length(usize, f64),
    Radius(usize, f64),
    Parallel(usize, usize),
    Perpendicular(usize, usize),
    Equal(usize, usize),
    Fixed(usize),
}

impl Rule {
    pub fn curves(&self) -> Vec<usize> {
        match *self {
            Rule::Horizontal(i) | Rule::Vertical(i) | Rule::Length(i, _) | Rule::Radius(i, _) | Rule::Fixed(i) => vec![i],
            Rule::Parallel(i, j) | Rule::Perpendicular(i, j) | Rule::Equal(i, j) => vec![i, j],
        }
    }

    pub fn label(&self) -> String {
        match *self {
            Rule::Horizontal(_) => "Horizontal".into(),
            Rule::Vertical(_) => "Vertical".into(),
            Rule::Length(_, l) => format!("Length {}", trimmed(l)),
            Rule::Radius(_, r) => format!("Radius {}", trimmed(r)),
            Rule::Parallel(..) => "Parallel".into(),
            Rule::Perpendicular(..) => "Perpendicular".into(),
            Rule::Equal(..) => "Equal".into(),
            Rule::Fixed(_) => "Fixed".into(),
        }
    }

    fn line(&self) -> String {
        match *self {
            Rule::Horizontal(i) => format!("constraint horizontal {i}"),
            Rule::Vertical(i) => format!("constraint vertical {i}"),
            Rule::Length(i, l) => format!("constraint length {i} {l}"),
            Rule::Radius(i, r) => format!("constraint radius {i} {r}"),
            Rule::Parallel(i, j) => format!("constraint parallel {i} {j}"),
            Rule::Perpendicular(i, j) => format!("constraint perpendicular {i} {j}"),
            Rule::Equal(i, j) => format!("constraint equal {i} {j}"),
            Rule::Fixed(i) => format!("constraint fixed {i}"),
        }
    }

    fn parse(line: &str) -> Option<Rule> {
        let w: Vec<&str> = line.split_whitespace().collect();
        let n = |k: usize| w.get(k)?.parse::<usize>().ok();
        let f = |k: usize| w.get(k)?.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.);
        Some(match *w.get(1)? {
            "horizontal" => Rule::Horizontal(n(2)?),
            "vertical" => Rule::Vertical(n(2)?),
            "length" => Rule::Length(n(2)?, f(3)?),
            "radius" => Rule::Radius(n(2)?, f(3)?),
            "parallel" => Rule::Parallel(n(2)?, n(3)?),
            "perpendicular" => Rule::Perpendicular(n(2)?, n(3)?),
            "equal" => Rule::Equal(n(2)?, n(3)?),
            "fixed" => Rule::Fixed(n(2)?),
            _ => return None,
        })
    }

    /// Does the rule fit the curves it names (a line for Horizontal, a
    /// circle or arc for Radius)?
    fn fits(&self, curves: &[Curve]) -> bool {
        let line = |i: usize| matches!(curves.get(i), Some(Curve::Line { .. }));
        let round = |i: usize| matches!(curves.get(i), Some(Curve::Circle { .. } | Curve::Arc { .. }));
        match *self {
            Rule::Horizontal(i) | Rule::Vertical(i) | Rule::Length(i, _) => line(i),
            Rule::Radius(i, _) => round(i),
            Rule::Parallel(i, j) | Rule::Perpendicular(i, j) => i != j && line(i) && line(j),
            Rule::Equal(i, j) => i != j && ((line(i) && line(j)) || (round(i) && round(j))),
            Rule::Fixed(i) => i < curves.len(),
        }
    }
}

fn trimmed(v: f64) -> String {
    let t = format!("{v:.4}");
    t.trim_end_matches('0').trim_end_matches('.').to_string() + " mm"
}

/// The document's rules that still fit its curves.
pub fn read(doc: &Document) -> Vec<Rule> {
    doc.params()
        .iter()
        .filter(|l| l.starts_with("constraint "))
        .filter_map(|l| Rule::parse(l))
        .filter(|r| r.fits(doc.curves()))
        .collect()
}

/// The document's parameter lines with `rules` in place of the old ones.
pub fn lines_with(doc: &Document, rules: &[Rule]) -> Vec<String> {
    let mut out: Vec<String> = doc.params().iter().filter(|l| !l.starts_with("constraint ")).cloned().collect();
    out.extend(rules.iter().map(Rule::line));
    out
}

/// Rules after curve `index` is deleted: its own go, later ones shift down.
pub fn after_delete(rules: &[Rule], index: usize) -> Vec<Rule> {
    let shift = |i: usize| if i > index { i - 1 } else { i };
    rules
        .iter()
        .filter(|r| !r.curves().contains(&index))
        .map(|r| match *r {
            Rule::Horizontal(i) => Rule::Horizontal(shift(i)),
            Rule::Vertical(i) => Rule::Vertical(shift(i)),
            Rule::Length(i, l) => Rule::Length(shift(i), l),
            Rule::Radius(i, l) => Rule::Radius(shift(i), l),
            Rule::Parallel(i, j) => Rule::Parallel(shift(i), shift(j)),
            Rule::Perpendicular(i, j) => Rule::Perpendicular(shift(i), shift(j)),
            Rule::Equal(i, j) => Rule::Equal(shift(i), shift(j)),
            Rule::Fixed(i) => Rule::Fixed(shift(i)),
        })
        .collect()
}

// ---- The solver ------------------------------------------------------------

/// A curve as indices into the shared point list.
#[derive(Clone, Copy)]
enum Shape {
    Line(usize, usize),
    Circle(usize, f64, DVec3),
    Arc(usize, usize, usize, DVec3),
    /// Ends, and the handles' offsets from them (they follow their end).
    Bezier(usize, usize, DVec3, DVec3),
}

struct Sketch {
    points: Vec<DVec3>,
    pinned: Vec<bool>,
    shapes: Vec<Shape>,
}

impl Sketch {
    fn new(curves: &[Curve], pins: &[Point]) -> Self {
        let mut s = Sketch { points: Vec::new(), pinned: Vec::new(), shapes: Vec::new() };
        let id = |p: Point, s: &mut Sketch| {
            let p = DVec3::from_array(p);
            if let Some(k) = s.points.iter().position(|q| q.distance(p) < 1e-7) {
                return k;
            }
            s.points.push(p);
            s.pinned.push(pins.iter().any(|q| DVec3::from_array(*q).distance(p) < 1e-7));
            s.points.len() - 1
        };
        for c in curves {
            let shape = match *c {
                Curve::Line { a, b } => Shape::Line(id(a, &mut s), id(b, &mut s)),
                Curve::Circle { centre, normal, radius } => Shape::Circle(id(centre, &mut s), radius, DVec3::from_array(normal)),
                Curve::Arc { centre, normal, start, end } => {
                    Shape::Arc(id(centre, &mut s), id(start, &mut s), id(end, &mut s), DVec3::from_array(normal))
                }
                Curve::Bezier { a, c1, c2, b } => {
                    let (pa, pb) = (DVec3::from_array(a), DVec3::from_array(b));
                    Shape::Bezier(id(a, &mut s), id(b, &mut s), DVec3::from_array(c1) - pa, DVec3::from_array(c2) - pb)
                }
            };
            s.shapes.push(shape);
        }
        s
    }

    fn ends(&self, i: usize) -> Option<(usize, usize)> {
        match self.shapes.get(i)? {
            Shape::Line(a, b) => Some((*a, *b)),
            _ => None,
        }
    }

    fn weight(&self, p: usize) -> f64 {
        if self.pinned[p] { 0. } else { 1. }
    }

    /// Move point `p` by `d`, unless it's pinned.
    fn nudge(&mut self, p: usize, d: DVec3) {
        if !self.pinned[p] {
            self.points[p] += d;
        }
    }

    fn radius(&self, i: usize) -> Option<f64> {
        match self.shapes[i] {
            Shape::Circle(_, r, _) => Some(r),
            Shape::Arc(c, s, _, _) => Some(self.points[s].distance(self.points[c])),
            _ => None,
        }
    }

    fn set_radius(&mut self, i: usize, r: f64) {
        match self.shapes[i] {
            Shape::Circle(c, _, n) => self.shapes[i] = Shape::Circle(c, r, n),
            Shape::Arc(c, s, e, _) => {
                for p in [s, e] {
                    let d = self.points[p] - self.points[c];
                    if d.length() > 1e-12 {
                        let to = self.points[c] + d.normalize() * r;
                        self.nudge(p, to - self.points[p]);
                    }
                }
            }
            _ => {}
        }
    }

    fn set_length(&mut self, a: usize, b: usize, length: f64, axes: [usize; 2]) {
        let d = self.points[b] - self.points[a];
        let now = d.length();
        let dir = if now > 1e-12 { d / now } else { DVec3::from_array(unit(axes[0])) };
        let (wa, wb) = (self.weight(a), self.weight(b));
        if wa + wb == 0. {
            return;
        }
        let grow = length - now;
        self.nudge(a, -dir * grow * wa / (wa + wb));
        self.nudge(b, dir * grow * wb / (wa + wb));
    }

    /// Turn line `i` to point along `dir` (or against it, whichever is nearer),
    /// about its pinned end or its middle.
    fn turn(&mut self, i: usize, dir: DVec3) {
        let Some((a, b)) = self.ends(i) else { return };
        let (pa, pb) = (self.points[a], self.points[b]);
        let length = pa.distance(pb);
        let dir = if (pb - pa).dot(dir) < 0. { -dir } else { dir };
        let (na, nb) = match (self.pinned[a], self.pinned[b]) {
            (true, true) => return,
            (true, false) => (pa, pa + dir * length),
            (false, true) => (pb - dir * length, pb),
            (false, false) => {
                let mid = (pa + pb) / 2.;
                (mid - dir * length / 2., mid + dir * length / 2.)
            }
        };
        self.nudge(a, na - pa);
        self.nudge(b, nb - pb);
    }

    fn direction(&self, i: usize) -> Option<DVec3> {
        let (a, b) = self.ends(i)?;
        let d = self.points[b] - self.points[a];
        (d.length() > 1e-12).then(|| d.normalize())
    }

    fn pinned_line(&self, i: usize) -> bool {
        self.ends(i).is_some_and(|(a, b)| self.pinned[a] && self.pinned[b])
    }

    /// One pass over every rule; returns the largest error found before it.
    fn pass(&mut self, rules: &[Rule], normal: DVec3, axes: [usize; 2]) -> f64 {
        let mut worst: f64 = 0.;
        for rule in rules {
            match *rule {
                Rule::Horizontal(i) | Rule::Vertical(i) => {
                    let Some((a, b)) = self.ends(i) else { continue };
                    // Horizontal: same "up" coordinate; vertical: same "across".
                    let axis = if matches!(rule, Rule::Horizontal(_)) { axes[1] } else { axes[0] };
                    let (va, vb) = (self.points[a][axis], self.points[b][axis]);
                    worst = worst.max((va - vb).abs());
                    let (wa, wb) = (self.weight(a), self.weight(b));
                    if wa + wb == 0. {
                        continue;
                    }
                    let target = if wa == 0. { va } else if wb == 0. { vb } else { (va + vb) / 2. };
                    self.points[a][axis] = if wa == 0. { va } else { target };
                    self.points[b][axis] = if wb == 0. { vb } else { target };
                }
                Rule::Length(i, l) => {
                    let Some((a, b)) = self.ends(i) else { continue };
                    worst = worst.max((self.points[a].distance(self.points[b]) - l).abs());
                    self.set_length(a, b, l, axes);
                }
                Rule::Radius(i, r) => {
                    let Some(now) = self.radius(i) else { continue };
                    worst = worst.max((now - r).abs());
                    self.set_radius(i, r);
                }
                Rule::Parallel(i, j) | Rule::Perpendicular(i, j) => {
                    let (Some(di), Some(dj)) = (self.direction(i), self.direction(j)) else { continue };
                    let square = matches!(rule, Rule::Perpendicular(..));
                    let want = |d: DVec3| if square { normal.cross(d).normalize() } else { d };
                    let error = if square { di.dot(dj).abs() } else { di.cross(dj).length() };
                    let span = self.ends(j).map_or(1., |(a, b)| self.points[a].distance(self.points[b]));
                    worst = worst.max(error * span.max(1.));
                    if !self.pinned_line(j) {
                        self.turn(j, want(di));
                    } else {
                        self.turn(i, want(dj));
                    }
                }
                Rule::Equal(i, j) => {
                    if let (Some((a, b)), Some((c, d))) = (self.ends(i), self.ends(j)) {
                        let (li, lj) = (self.points[a].distance(self.points[b]), self.points[c].distance(self.points[d]));
                        worst = worst.max((li - lj).abs());
                        let target = if self.pinned_line(i) { li } else if self.pinned_line(j) { lj } else { (li + lj) / 2. };
                        self.set_length(a, b, target, axes);
                        self.set_length(c, d, target, axes);
                    } else if let (Some(ri), Some(rj)) = (self.radius(i), self.radius(j)) {
                        worst = worst.max((ri - rj).abs());
                        let target = (ri + rj) / 2.;
                        self.set_radius(i, target);
                        self.set_radius(j, target);
                    }
                }
                Rule::Fixed(_) => {}
            }
        }
        // An arc's ends stay the same distance from its centre.
        for k in 0..self.shapes.len() {
            if let Shape::Arc(c, s, e, _) = self.shapes[k] {
                let (rs, re) = (self.points[s].distance(self.points[c]), self.points[e].distance(self.points[c]));
                worst = worst.max((rs - re).abs());
                let r = if self.pinned[s] { rs } else if self.pinned[e] { re } else { (rs + re) / 2. };
                self.set_radius(k, r);
            }
        }
        worst
    }

    fn curve(&self, k: usize) -> Curve {
        let p = |i: usize| self.points[i].to_array();
        match self.shapes[k] {
            Shape::Line(a, b) => Curve::Line { a: p(a), b: p(b) },
            Shape::Circle(c, r, n) => Curve::Circle { centre: p(c), normal: n.to_array(), radius: r },
            Shape::Arc(c, s, e, n) => Curve::Arc { centre: p(c), normal: n.to_array(), start: p(s), end: p(e) },
            Shape::Bezier(a, b, o1, o2) => Curve::Bezier {
                a: p(a),
                c1: (self.points[a] + o1).to_array(),
                c2: (self.points[b] + o2).to_array(),
                b: p(b),
            },
        }
    }
}

fn unit(axis: usize) -> Point {
    let mut u = [0.; 3];
    u[axis] = 1.;
    u
}

/// The plane the named curves lie in: a circle's or arc's normal, or the
/// cross of two lines that aren't parallel; flat on the ground otherwise.
fn plane_normal(curves: &[Curve], names: &[usize]) -> DVec3 {
    let mut lines = Vec::new();
    for &i in names {
        match curves.get(i) {
            Some(Curve::Circle { normal, .. } | Curve::Arc { normal, .. }) => return DVec3::from_array(*normal),
            Some(Curve::Line { a, b }) => lines.push(DVec3::from_array(*b) - DVec3::from_array(*a)),
            _ => {}
        }
    }
    for (k, a) in lines.iter().enumerate() {
        for b in &lines[k + 1..] {
            let n = a.cross(*b);
            if n.length() > 1e-6 * a.length() * b.length() {
                return n.normalize();
            }
        }
    }
    // Lines that keep a constant Z are on a flat (XY) sketch.
    DVec3::Z
}

/// Move the sketch so every rule holds. `pins` are points that mustn't move
/// (the one being dragged). Returns the curves that changed.
pub fn solve(curves: &[Curve], rules: &[Rule], pins: &[Point]) -> Result<Vec<(usize, Curve)>, String> {
    let rules: Vec<Rule> = rules.iter().copied().filter(|r| r.fits(curves)).collect();
    if rules.is_empty() {
        return Ok(Vec::new());
    }
    let named: Vec<usize> = rules.iter().flat_map(Rule::curves).collect();
    let normal = plane_normal(curves, &named);
    let axes = crate::snapping::plane_axes(normal.to_array());
    let mut sketch = Sketch::new(curves, pins);
    for rule in &rules {
        if let Rule::Fixed(i) = *rule {
            let fixed: Vec<usize> = match sketch.shapes[i] {
                Shape::Line(a, b) | Shape::Bezier(a, b, ..) => vec![a, b],
                Shape::Circle(c, ..) => vec![c],
                Shape::Arc(c, s, e, _) => vec![c, s, e],
            };
            for p in fixed {
                sketch.pinned[p] = true;
            }
        }
    }
    let mut worst = f64::INFINITY;
    for _ in 0..400 {
        worst = sketch.pass(&rules, normal, axes);
        if worst < 1e-9 {
            break;
        }
    }
    if worst > 1e-5 {
        return Err("These rules can't all hold at once. Remove one, or move a point first.".into());
    }
    Ok((0..curves.len())
        .map(|k| (k, sketch.curve(k)))
        .filter(|(k, c)| c != &curves[*k])
        .collect())
}

/// Curves after `swaps` (one-for-one replacements), then solved with the
/// rules; the swaps to apply to the document. `pins` stay put.
pub fn constrained(doc: &Document, swaps: Vec<(usize, Vec<Curve>)>, pins: &[Point]) -> Result<Vec<(usize, Vec<Curve>)>, String> {
    let rules = read(doc);
    if rules.is_empty() || swaps.iter().any(|(_, c)| c.len() != 1) {
        return Ok(swaps);
    }
    let mut curves = doc.curves().to_vec();
    for (i, c) in &swaps {
        curves[*i] = c[0];
    }
    let solved = solve(&curves, &rules, pins)?;
    for (i, c) in solved {
        curves[i] = c;
    }
    Ok((0..curves.len())
        .filter(|&i| curves[i] != doc.curves()[i])
        .map(|i| (i, vec![curves[i]]))
        .collect())
}

/// Add `rule` and solve, as one undo step.
pub fn add(doc: &mut Document, rule: Rule) -> Result<(), String> {
    if !rule.fits(doc.curves()) {
        return Err("That rule doesn't fit these curves.".into());
    }
    let mut rules: Vec<Rule> = read(doc);
    // A new length or radius replaces the old one; others aren't doubled.
    rules.retain(|r| match (r, &rule) {
        (Rule::Length(i, _), Rule::Length(j, _)) | (Rule::Radius(i, _), Rule::Radius(j, _)) => i != j,
        _ => r != &rule,
    });
    rules.push(rule);
    let solved = solve(doc.curves(), &rules, &[])?;
    let lines = lines_with(doc, &rules);
    doc.change_params_and_curves(lines, solved)?;
    doc.name_last_step(format!("Constraint: {}", rule.label()));
    Ok(())
}

/// Remove rule `rule`, as one undo step.
pub fn remove(doc: &mut Document, rule: Rule) -> Result<(), String> {
    let rules: Vec<Rule> = read(doc).into_iter().filter(|r| *r != rule).collect();
    let lines = lines_with(doc, &rules);
    doc.change_params_and_curves(lines, Vec::new())?;
    doc.name_last_step(format!("Remove constraint: {}", rule.label()));
    Ok(())
}

/// The constraints section for the selected sketch curve (and a second one
/// picked with Shift), in the Inspector.
#[derive(Default)]
pub struct Panel {
    length: Option<(usize, f64)>,
    error: Option<String>,
    /// How thick "Make solid" makes it, mm (negative: the other way).
    thickness: f64,
    made: Option<String>,
}

impl Panel {
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &cad_occt::OcctKernel,
        first: usize,
        second: Option<usize>,
    ) {
        let Some(curve) = doc.curves().get(first).copied() else { return };
        crate::units::section_header(ui, "Sketch curve");
        // Sketch into solid, in one click.
        if self.thickness == 0. {
            self.thickness = 5.;
        }
        match crate::sketch_solid::shape_of(doc.curves(), first) {
            Some((_, holes)) => {
                ui.horizontal(|ui| {
                    ui.label("Thickness");
                    ui.add(
                        egui::DragValue::new(&mut self.thickness)
                            .speed(0.1)
                            .suffix(" mm")
                            .custom_parser(crate::params::parse),
                    )
                    .on_hover_text("Negative goes the other way");
                    if ui.button("Make solid").clicked() {
                        match crate::sketch_solid::make(doc, kernel, first, self.thickness) {
                            Ok(_) => {
                                self.made = Some("Made a solid. ⌘Z undoes it.".into());
                                self.error = None;
                            }
                            Err(e) => self.error = Some(e),
                        }
                    }
                });
                if !holes.is_empty() {
                    ui.weak(format!(
                        "{} shape{} inside become{} hole{}",
                        holes.len(),
                        if holes.len() == 1 { "" } else { "s" },
                        if holes.len() == 1 { "s a" } else { "" },
                        if holes.len() == 1 { "" } else { "s" }
                    ));
                }
                if let Some(m) = &self.made {
                    ui.weak(m);
                }
            }
            None => match crate::sketch_solid::open_gap(doc.curves(), first) {
                Some((_, _, gap)) => {
                    ui.colored_label(
                        egui::Color32::from_rgb(240, 130, 110),
                        format!("Not closed yet: a {gap:.2} mm gap (marked in red). Join the ends to make it a solid."),
                    );
                }
                None => {
                    ui.weak("A single open curve: close the shape to make it a solid.");
                }
            },
        }
        ui.separator();
        let kind = match curve {
            Curve::Line { a, b } => format!("Line, {}", trimmed(DVec3::from_array(a).distance(DVec3::from_array(b)))),
            Curve::Circle { radius, .. } => format!("Circle, radius {}", trimmed(radius)),
            Curve::Arc { centre, start, .. } => format!("Arc, radius {}", trimmed(DVec3::from_array(centre).distance(DVec3::from_array(start)))),
            Curve::Bezier { .. } => "Spline".into(),
        };
        ui.label(kind);
        let mut chosen = None;
        let line = matches!(curve, Curve::Line { .. });
        let round = matches!(curve, Curve::Circle { .. } | Curve::Arc { .. });
        ui.horizontal_wrapped(|ui| {
            if line && ui.button("Horizontal").clicked() {
                chosen = Some(Rule::Horizontal(first));
            }
            if line && ui.button("Vertical").clicked() {
                chosen = Some(Rule::Vertical(first));
            }
            if ui.button("Fix in place").clicked() {
                chosen = Some(Rule::Fixed(first));
            }
        });
        if line || round {
            let now = match curve {
                Curve::Line { a, b } => DVec3::from_array(a).distance(DVec3::from_array(b)),
                _ => Sketch::new(&[curve], &[]).radius(0).unwrap_or(1.),
            };
            let value = match self.length {
                Some((i, v)) if i == first => v,
                _ => now,
            };
            let mut v = value;
            ui.horizontal(|ui| {
                ui.label(if line { "Length" } else { "Radius" });
                ui.add(
                    egui::DragValue::new(&mut v)
                        .speed(0.05)
                        .suffix(" mm")
                        .clamp_range(0.001..=f64::MAX)
                        .custom_parser(crate::params::parse),
                );
                if v != value {
                    self.length = Some((first, v));
                }
                if ui.button("Keep").on_hover_text("Lock this size: the sketch keeps it when you edit").clicked() {
                    chosen = Some(if line { Rule::Length(first, v) } else { Rule::Radius(first, v) });
                    self.length = None;
                }
            });
        }
        match second.filter(|&j| j != first) {
            Some(j) => {
                ui.label(format!("With the other curve (Shift-clicked): {}", match doc.curves().get(j) {
                    Some(Curve::Line { .. }) => "a line",
                    Some(Curve::Circle { .. }) => "a circle",
                    Some(Curve::Arc { .. }) => "an arc",
                    _ => "a curve",
                }));
                ui.horizontal_wrapped(|ui| {
                    for rule in [Rule::Parallel(first, j), Rule::Perpendicular(first, j), Rule::Equal(first, j)] {
                        if rule.fits(doc.curves()) && ui.button(rule.label()).clicked() {
                            chosen = Some(rule);
                        }
                    }
                });
            }
            None => {
                ui.weak("Shift-click a second curve for Parallel, Perpendicular or Equal.");
            }
        }
        if let Some(rule) = chosen {
            self.error = add(doc, rule).err();
        }
        let on_it: Vec<Rule> = read(doc).into_iter().filter(|r| r.curves().contains(&first)).collect();
        if !on_it.is_empty() {
            ui.label("Keeps:");
            for rule in on_it {
                ui.horizontal(|ui| {
                    ui.label(format!("• {}", rule.label()));
                    if ui.small_button("×").clicked() {
                        self.error = remove(doc, rule).err();
                    }
                });
            }
        }
        if let Some(e) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, e);
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(a: [f64; 2], b: [f64; 2]) -> Curve {
        Curve::Line { a: [a[0], a[1], 0.], b: [b[0], b[1], 0.] }
    }

    fn apply(curves: &mut [Curve], changed: Vec<(usize, Curve)>) {
        for (i, c) in changed {
            curves[i] = c;
        }
    }

    /// A slightly crooked rectangle.
    fn quad() -> Vec<Curve> {
        vec![
            line([0., 0.], [30., 1.]),
            line([30., 1.], [31., 20.]),
            line([31., 20.], [-1., 19.]),
            line([-1., 19.], [0., 0.]),
        ]
    }

    #[test]
    fn rules_square_up_a_crooked_rectangle_and_keep_its_corners_joined() {
        let mut c = quad();
        let rules = [
            Rule::Horizontal(0),
            Rule::Vertical(1),
            Rule::Parallel(0, 2),
            Rule::Perpendicular(0, 3),
            Rule::Length(0, 40.),
        ];
        let changed = solve(&c, &rules, &[]).unwrap();
        apply(&mut c, changed);
        let ends = |c: &Curve| match *c {
            Curve::Line { a, b } => (DVec3::from_array(a), DVec3::from_array(b)),
            _ => unreachable!(),
        };
        let (a0, b0) = ends(&c[0]);
        assert!((a0.y - b0.y).abs() < 1e-6, "{c:?}");
        assert!((a0.distance(b0) - 40.).abs() < 1e-6);
        let (a1, b1) = ends(&c[1]);
        assert!((a1.x - b1.x).abs() < 1e-6);
        // Still a closed outline: each end meets the next start.
        for k in 0..4 {
            assert!(ends(&c[k]).1.distance(ends(&c[(k + 1) % 4]).0) < 1e-9);
        }
        let (a3, b3) = ends(&c[3]);
        assert!((a3 - b3).dot(b0 - a0).abs() < 1e-6, "square corner");

        // A fixed side doesn't move; the side joined to it turns about their corner.
        let mut c = quad();
        let changed = solve(&c, &[Rule::Fixed(3), Rule::Horizontal(0)], &[]).unwrap();
        apply(&mut c, changed);
        assert_eq!(c[3], quad()[3]);
        assert_eq!(ends(&c[0]).0, DVec3::ZERO);
        assert!(ends(&c[0]).1.y.abs() < 1e-9);
    }

    #[test]
    fn a_dragged_point_stays_put_and_the_rules_follow() {
        let mut c = vec![line([0., 0.], [10., 0.]), line([10., 0.], [10., 10.])];
        let rules = [Rule::Horizontal(0), Rule::Vertical(1)];
        // Drag the corner to (14, 3): both lines follow it.
        c[0] = line([0., 0.], [14., 3.]);
        c[1] = line([14., 3.], [10., 10.]);
        let changed = solve(&c, &rules, &[[14., 3., 0.]]).unwrap();
        apply(&mut c, changed);
        assert_eq!(c[0], line([0., 3.], [14., 3.]));
        assert_eq!(c[1], line([14., 3.], [14., 10.]));
    }

    #[test]
    fn circles_take_a_radius_and_impossible_rules_say_so() {
        let mut c = vec![Curve::Circle { centre: [0.; 3], normal: [0., 0., 1.], radius: 4. }];
        let changed = solve(&c, &[Rule::Radius(0, 6.5)], &[]).unwrap();
        apply(&mut c, changed);
        assert!(matches!(c[0], Curve::Circle { radius, .. } if (radius - 6.5).abs() < 1e-12));
        let l = vec![line([0., 0.], [10., 1.])];
        assert!(solve(&l, &[Rule::Horizontal(0), Rule::Vertical(0), Rule::Length(0, 10.)], &[]).is_err());
    }

    #[test]
    fn rules_save_as_lines_and_shift_when_a_curve_goes() {
        let rules = [Rule::Length(2, 12.5), Rule::Parallel(1, 3), Rule::Horizontal(1)];
        for r in rules {
            assert_eq!(Rule::parse(&r.line()), Some(r));
        }
        assert_eq!(after_delete(&rules, 1), vec![Rule::Length(1, 12.5)]);
    }

    #[test]
    fn adding_a_rule_is_one_undo_step() {
        let mut doc = Document::default();
        doc.sketch(quad()).unwrap();
        let depth = doc.history_depth();
        add(&mut doc, Rule::Horizontal(0)).unwrap();
        assert_eq!(doc.history_depth(), depth + 1);
        assert_eq!(read(&doc), vec![Rule::Horizontal(0)]);
        doc.undo();
        assert!(read(&doc).is_empty());
        assert_eq!(doc.curves(), quad().as_slice());
    }
}
