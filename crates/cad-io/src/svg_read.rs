//! Reading a simple SVG (a logo or cut-out outline) as sketch curves on the XY
//! plane, in millimetres. A deliberately small reader: `rect`, `circle`,
//! `ellipse`, `line`, `polyline`, `polygon` and `path` (M L H V Z, C S Q T A,
//! absolute and relative; curves become short straight lines). `translate` and
//! `scale` on `g` and shapes are honoured; rotation, skew and general matrices
//! are skipped and counted, as are text, images, `<use>` and styles.
//!
//! Size: `width`/`height` in mm, cm, in, pt, pc or px (96 px = 1 in) with the
//! `viewBox` give millimetres; with no units the file is taken as px. SVG's y
//! points down, the sketch's y points up, so the picture is flipped to stand
//! the right way up, with its bottom-left corner of the view box at the origin.
use cad_model::{Curve, Point};

/// What came in from an SVG file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SvgImport {
    pub curves: Vec<Curve>,
    /// Things that couldn't be read, with how many of each.
    pub skipped: Vec<(String, usize)>,
    /// Millimetres per SVG drawing unit.
    pub scale: f64,
}

impl SvgImport {
    /// "skipped 2 shapes with rotation, 1 text", or empty when nothing was skipped.
    pub fn skipped_note(&self) -> String {
        if self.skipped.is_empty() {
            return String::new();
        }
        let parts: Vec<String> = self
            .skipped
            .iter()
            .map(|(kind, n)| {
                let kind = if *n == 1 {
                    kind.replace("shapes ", "shape ")
                } else {
                    kind.clone()
                };
                format!("{n} {kind}")
            })
            .collect();
        format!("skipped {}", parts.join(", "))
    }
}

const UP: Point = [0., 0., 1.];
const MM_PER_PX: f64 = 25.4 / 96.;
/// How far a flattened curve may stray from the true one, in millimetres.
const TOLERANCE_MM: f64 = 0.02;
const MAX_SEGMENTS: usize = 400;
/// Stops a hostile file from making millions of curves.
const MAX_CURVES: usize = 200_000;

/// x' = sx*x + tx, y' = sy*y + ty, plus whether something unsupported was seen.
#[derive(Clone, Copy, Debug)]
struct Affine {
    sx: f64,
    sy: f64,
    tx: f64,
    ty: f64,
    unsupported: bool,
}

impl Affine {
    const IDENTITY: Affine = Affine {
        sx: 1.,
        sy: 1.,
        tx: 0.,
        ty: 0.,
        unsupported: false,
    };
    /// `self` applied after `inner`.
    fn after(self, inner: Affine) -> Affine {
        Affine {
            sx: self.sx * inner.sx,
            sy: self.sy * inner.sy,
            tx: self.sx * inner.tx + self.tx,
            ty: self.sy * inner.ty + self.ty,
            unsupported: self.unsupported || inner.unsupported,
        }
    }
    fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        [self.sx * p[0] + self.tx, self.sy * p[1] + self.ty]
    }
    /// Millimetres per local unit, the larger of the two axes.
    fn size(&self) -> f64 {
        self.sx.abs().max(self.sy.abs())
    }
}

// ---------- tags ----------

struct Tag<'a> {
    name: &'a str,
    closing: bool,
    self_closing: bool,
    attrs: Vec<(&'a str, &'a str)>,
}

impl Tag<'_> {
    fn get(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
    }
    fn number(&self, name: &str) -> f64 {
        self.get(name).and_then(length).unwrap_or(0.)
    }
}

/// Read the tag that starts at `s[start] == '<'`. Returns it and the index after `>`.
fn read_tag(s: &str, start: usize) -> Option<(Tag<'_>, usize)> {
    let b = s.as_bytes();
    let mut i = start + 1;
    let closing = b.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let name_start = i;
    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'/' && b[i] != b'>' {
        i += 1;
    }
    let name = &s[name_start..i];
    if name.is_empty() {
        return None;
    }
    let mut attrs = Vec::new();
    let mut self_closing = false;
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        match b.get(i) {
            None => return None,
            Some(b'>') => {
                i += 1;
                break;
            }
            Some(b'/') => {
                self_closing = true;
                i += 1;
                continue;
            }
            _ => {}
        }
        let key_start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'/' | b'>') {
            i += 1;
        }
        let key = &s[key_start..i];
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if b.get(i) != Some(&b'=') {
            if key.is_empty() {
                i += 1; // a stray character: step over it
            }
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = match b.get(i) {
            Some(&q) if q == b'"' || q == b'\'' => {
                let from = i + 1;
                let to = s[from..].find(q as char)? + from;
                i = to + 1;
                &s[from..to]
            }
            Some(_) => {
                let from = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                &s[from..i]
            }
            None => return None,
        };
        attrs.push((key, value));
    }
    Some((
        Tag {
            name,
            closing,
            self_closing,
            attrs,
        },
        i,
    ))
}

// ---------- numbers and units ----------

/// A leading number from `s` and the rest of the text after it.
fn split_number(s: &str) -> Option<(f64, &str)> {
    let s = s.trim_start();
    let b = s.as_bytes();
    let mut i = 0;
    if matches!(b.first(), Some(b'+' | b'-')) {
        i += 1;
    }
    let digits = |i: &mut usize| {
        let from = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - from
    };
    let whole = digits(&mut i);
    let mut frac = 0;
    if b.get(i) == Some(&b'.') {
        i += 1;
        frac = digits(&mut i);
    }
    if whole + frac == 0 {
        return None;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(b.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if digits(&mut j) > 0 {
            i = j;
        }
    }
    let value: f64 = s[..i].parse().ok()?;
    value.is_finite().then(|| (value, &s[i..]))
}

/// A length such as `12`, `12px` or `3.5mm`, in SVG user units' own unit (px for
/// plain numbers). Percentages and unknown units give `None`.
fn length(s: &str) -> Option<f64> {
    let (value, unit) = split_number(s)?;
    Some(value * unit_to_px(unit.trim())?)
}

fn unit_to_px(unit: &str) -> Option<f64> {
    Some(match unit {
        "" | "px" => 1.,
        "mm" => 96. / 25.4,
        "cm" => 96. / 2.54,
        "in" => 96.,
        "pt" => 96. / 72.,
        "pc" => 16.,
        _ => return None,
    })
}

/// All the numbers in a list such as `0 0 100 50` or `10,20`.
fn numbers(s: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        match split_number(rest) {
            Some((v, after)) => {
                out.push(v);
                rest = after;
            }
            None => return out,
        }
    }
}

// ---------- transforms ----------

fn parse_transform(s: &str) -> Affine {
    let mut total = Affine::IDENTITY;
    let mut rest = s.trim();
    while !rest.is_empty() {
        let Some(open) = rest.find('(') else {
            total.unsupported = true;
            break;
        };
        let Some(close) = rest[open..].find(')').map(|c| c + open) else {
            total.unsupported = true;
            break;
        };
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let args = numbers(&rest[open + 1..close]);
        let step = match (name, args.as_slice()) {
            ("translate", [x]) => Affine { tx: *x, ty: 0., ..Affine::IDENTITY },
            ("translate", [x, y]) => Affine { tx: *x, ty: *y, ..Affine::IDENTITY },
            ("scale", [s]) => Affine { sx: *s, sy: *s, ..Affine::IDENTITY },
            ("scale", [x, y]) => Affine { sx: *x, sy: *y, ..Affine::IDENTITY },
            // A matrix with no rotation or skew is just a scale and a move.
            ("matrix", [a, b, c, d, e, f]) if b.abs() < 1e-12 && c.abs() < 1e-12 => Affine {
                sx: *a,
                sy: *d,
                tx: *e,
                ty: *f,
                unsupported: false,
            },
            _ => Affine { unsupported: true, ..Affine::IDENTITY },
        };
        // Later items in the list apply first.
        total = total.after(step);
        rest = rest[close + 1..].trim_start_matches(|c: char| c.is_whitespace() || c == ',');
    }
    total
}

// ---------- flattening ----------

type P2 = [f64; 2];

fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn cubic_points(p0: P2, p1: P2, p2: P2, p3: P2, tol: f64, out: &mut Vec<P2>) {
    let dd = |a: P2, b: P2, c: P2| (a[0] - 2. * b[0] + c[0]).hypot(a[1] - 2. * b[1] + c[1]);
    let m = dd(p0, p1, p2).max(dd(p1, p2, p3));
    let n = ((0.75 * m / tol).sqrt().ceil() as usize).clamp(1, MAX_SEGMENTS);
    for i in 1..=n {
        let t = i as f64 / n as f64;
        let u = 1. - t;
        let w = [u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t];
        out.push([
            w[0] * p0[0] + w[1] * p1[0] + w[2] * p2[0] + w[3] * p3[0],
            w[0] * p0[1] + w[1] * p1[1] + w[2] * p2[1] + w[3] * p3[1],
        ]);
    }
    if let Some(last) = out.last_mut() {
        *last = p3;
    }
}

fn quad_points(p0: P2, p1: P2, p2: P2, tol: f64, out: &mut Vec<P2>) {
    let m = (p0[0] - 2. * p1[0] + p2[0]).hypot(p0[1] - 2. * p1[1] + p2[1]);
    let n = ((0.25 * m / tol).sqrt().ceil() as usize).clamp(1, MAX_SEGMENTS);
    for i in 1..=n {
        let t = i as f64 / n as f64;
        let u = 1. - t;
        out.push([
            u * u * p0[0] + 2. * u * t * p1[0] + t * t * p2[0],
            u * u * p0[1] + 2. * u * t * p1[1] + t * t * p2[1],
        ]);
    }
    if let Some(last) = out.last_mut() {
        *last = p2;
    }
}

/// Segments needed so an arc of radius `r` sweeping `sweep` radians stays within `tol`.
fn arc_steps(r: f64, sweep: f64, tol: f64) -> usize {
    let step = if r <= tol {
        std::f64::consts::FRAC_PI_2
    } else {
        2. * (1. - tol / r).clamp(-1., 1.).acos()
    };
    ((sweep.abs() / step.max(1e-3)).ceil() as usize).clamp(2, MAX_SEGMENTS)
}

/// SVG's endpoint arc (rotation 0 turned into the standard centre form).
#[allow(clippy::too_many_arguments)]
fn arc_points(
    from: P2,
    mut rx: f64,
    mut ry: f64,
    rotation_deg: f64,
    large: bool,
    sweep: bool,
    to: P2,
    tol: f64,
    out: &mut Vec<P2>,
) {
    rx = rx.abs();
    ry = ry.abs();
    if dist(from, to) < 1e-12 {
        return;
    }
    if rx < 1e-12 || ry < 1e-12 {
        out.push(to);
        return;
    }
    let phi = rotation_deg.to_radians();
    let (sin, cos) = phi.sin_cos();
    let dx = (from[0] - to[0]) / 2.;
    let dy = (from[1] - to[1]) / 2.;
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    let lambda = (x1 / rx).powi(2) + (y1 / ry).powi(2);
    if lambda > 1. {
        let k = lambda.sqrt();
        rx *= k;
        ry *= k;
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut k = if den > 0. { (num / den).max(0.).sqrt() } else { 0. };
    if large == sweep {
        k = -k;
    }
    let cxp = k * rx * y1 / ry;
    let cyp = -k * ry * x1 / rx;
    let cx = cos * cxp - sin * cyp + (from[0] + to[0]) / 2.;
    let cy = sin * cxp + cos * cyp + (from[1] + to[1]) / 2.;
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let theta1 = angle(1., 0., (x1 - cxp) / rx, (y1 - cyp) / ry);
    let mut delta = angle(
        (x1 - cxp) / rx,
        (y1 - cyp) / ry,
        (-x1 - cxp) / rx,
        (-y1 - cyp) / ry,
    );
    let tau = std::f64::consts::TAU;
    if !sweep && delta > 0. {
        delta -= tau;
    } else if sweep && delta < 0. {
        delta += tau;
    }
    let n = arc_steps(rx.max(ry), delta, tol);
    for i in 1..=n {
        let t = theta1 + delta * i as f64 / n as f64;
        let (st, ct) = t.sin_cos();
        out.push([
            cos * rx * ct - sin * ry * st + cx,
            sin * rx * ct + cos * ry * st + cy,
        ]);
    }
    if let Some(last) = out.last_mut() {
        *last = to;
    }
}

/// A run of points, joined end to end; `closed` joins the last back to the first.
struct Sub {
    points: Vec<P2>,
    closed: bool,
}

struct Scanner<'a> {
    b: &'a [u8],
    i: usize,
}

impl Scanner<'_> {
    fn skip(&mut self) {
        while self.i < self.b.len() && (self.b[self.i].is_ascii_whitespace() || self.b[self.i] == b',')
        {
            self.i += 1;
        }
    }
    fn at_number(&mut self) -> bool {
        self.skip();
        matches!(self.b.get(self.i), Some(c) if c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.'))
    }
    fn number(&mut self) -> Option<f64> {
        self.skip();
        let text = std::str::from_utf8(&self.b[self.i..]).ok()?;
        let (v, rest) = split_number(text)?;
        self.i = self.b.len() - rest.len();
        Some(v)
    }
    /// Arc flags are single 0 or 1 characters and may touch the next number.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let flag = match self.b.get(self.i)? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.i += 1;
        Some(flag)
    }
}

/// Flatten a path's `d` text. `Err` carries what was read before it went wrong.
fn flatten_path(d: &str, tol: f64) -> (Vec<Sub>, bool) {
    let mut sc = Scanner { b: d.as_bytes(), i: 0 };
    let mut subs: Vec<Sub> = Vec::new();
    let mut cur: P2 = [0., 0.];
    let mut start: P2 = [0., 0.];
    // Last control point, for smooth curves, and which kind it belonged to.
    let mut last_cubic: Option<P2> = None;
    let mut last_quad: Option<P2> = None;
    let mut cmd = b' ';
    let mut ok = true;
    macro_rules! num {
        () => {
            match sc.number() {
                Some(v) => v,
                None => {
                    ok = false;
                    break;
                }
            }
        };
    }
    loop {
        sc.skip();
        let Some(&c) = sc.b.get(sc.i) else { break };
        if c.is_ascii_alphabetic() {
            cmd = c;
            sc.i += 1;
            if matches!(cmd, b'Z' | b'z') {
                if let Some(sub) = subs.last_mut() {
                    sub.closed = true;
                }
                cur = start;
                last_cubic = None;
                last_quad = None;
                continue;
            }
        } else if !sc.at_number() || cmd == b' ' || matches!(cmd, b'Z' | b'z') {
            ok = false;
            break;
        } else if cmd == b'M' {
            cmd = b'L';
        } else if cmd == b'm' {
            cmd = b'l';
        }
        let rel = cmd.is_ascii_lowercase();
        let origin = if rel { cur } else { [0., 0.] };
        let mut cubic_ctrl = None;
        let mut quad_ctrl = None;
        match cmd.to_ascii_uppercase() {
            b'M' => {
                let p = [origin[0] + num!(), origin[1] + num!()];
                subs.push(Sub { points: vec![p], closed: false });
                cur = p;
                start = p;
            }
            b'L' | b'H' | b'V' => {
                let p = match cmd.to_ascii_uppercase() {
                    b'L' => [origin[0] + num!(), origin[1] + num!()],
                    b'H' => [origin[0] + num!(), cur[1]],
                    _ => [cur[0], origin[1] + num!()],
                };
                if !line_to(&mut subs, &mut cur, &mut start, p) {
                    ok = false;
                    break;
                }
            }
            b'C' | b'S' => {
                let c1 = if cmd.to_ascii_uppercase() == b'S' {
                    last_cubic.map_or(cur, |l| [2. * cur[0] - l[0], 2. * cur[1] - l[1]])
                } else {
                    [origin[0] + num!(), origin[1] + num!()]
                };
                let c2 = [origin[0] + num!(), origin[1] + num!()];
                let p = [origin[0] + num!(), origin[1] + num!()];
                if !begin(&mut subs, cur, &mut start) {
                    ok = false;
                    break;
                }
                let pts = &mut subs.last_mut().expect("begun").points;
                cubic_points(cur, c1, c2, p, tol, pts);
                cur = p;
                cubic_ctrl = Some(c2);
            }
            b'Q' | b'T' => {
                let c1 = if cmd.to_ascii_uppercase() == b'T' {
                    last_quad.map_or(cur, |l| [2. * cur[0] - l[0], 2. * cur[1] - l[1]])
                } else {
                    [origin[0] + num!(), origin[1] + num!()]
                };
                let p = [origin[0] + num!(), origin[1] + num!()];
                if !begin(&mut subs, cur, &mut start) {
                    ok = false;
                    break;
                }
                let pts = &mut subs.last_mut().expect("begun").points;
                quad_points(cur, c1, p, tol, pts);
                cur = p;
                quad_ctrl = Some(c1);
            }
            b'A' => {
                let rx = num!();
                let ry = num!();
                let rot = num!();
                let (Some(large), Some(sweep)) = (sc.flag(), sc.flag()) else {
                    ok = false;
                    break;
                };
                let p = [origin[0] + num!(), origin[1] + num!()];
                if !begin(&mut subs, cur, &mut start) {
                    ok = false;
                    break;
                }
                let pts = &mut subs.last_mut().expect("begun").points;
                arc_points(cur, rx, ry, rot, large, sweep, p, tol, pts);
                cur = p;
            }
            _ => {
                ok = false;
                break;
            }
        }
        last_cubic = cubic_ctrl;
        last_quad = quad_ctrl;
        if subs.iter().map(|s| s.points.len()).sum::<usize>() > MAX_CURVES {
            ok = false;
            break;
        }
    }
    (subs, ok)
}

/// Make sure a subpath is open at `cur` (after a Z the next draw restarts at the start).
fn begin(subs: &mut Vec<Sub>, cur: P2, start: &mut P2) -> bool {
    match subs.last() {
        Some(sub) if !sub.closed => true,
        Some(_) => {
            subs.push(Sub { points: vec![cur], closed: false });
            *start = cur;
            true
        }
        None => false, // a path has to begin with M
    }
}

fn line_to(subs: &mut Vec<Sub>, cur: &mut P2, start: &mut P2, p: P2) -> bool {
    if !begin(subs, *cur, start) {
        return false;
    }
    subs.last_mut().expect("begun").points.push(p);
    *cur = p;
    true
}

// ---------- the reader ----------

struct Frame {
    name: String,
    xf: Affine,
    /// Inside defs, text, etc.: nothing here draws.
    skip: bool,
}

struct Reader {
    curves: Vec<Curve>,
    skipped: Vec<(String, usize)>,
}

impl Reader {
    fn skip(&mut self, kind: &str) {
        match self.skipped.iter_mut().find(|(k, _)| k == kind) {
            Some((_, n)) => *n += 1,
            None => self.skipped.push((kind.to_string(), 1)),
        }
    }

    fn emit_points(&mut self, points: &[P2], closed: bool, xf: &Affine) {
        let mut mapped: Vec<P2> = points.iter().map(|p| xf.apply(*p)).collect();
        if closed && mapped.len() > 1 && dist(mapped[0], *mapped.last().expect("some")) < 1e-9 {
            mapped.pop();
        }
        let at = |p: P2| [p[0], p[1], 0.];
        let count = if closed { mapped.len() } else { mapped.len().saturating_sub(1) };
        for i in 0..count {
            let (a, b) = (mapped[i], mapped[(i + 1) % mapped.len()]);
            if dist(a, b) > 1e-9 && self.curves.len() < MAX_CURVES {
                self.curves.push(Curve::Line { a: at(a), b: at(b) });
            }
        }
    }

    fn ellipse(&mut self, c: P2, rx: f64, ry: f64, xf: &Affine) {
        if rx <= 0. || ry <= 0. {
            return;
        }
        let (sx, sy) = (xf.sx.abs(), xf.sy.abs());
        let centre = xf.apply(c);
        if (sx - sy).abs() < 1e-9 * sx.max(sy) && (rx - ry).abs() < 1e-12 {
            self.curves.push(Curve::Circle {
                centre: [centre[0], centre[1], 0.],
                normal: UP,
                radius: rx * sx,
            });
            return;
        }
        let n = arc_steps((rx * sx).max(ry * sy), std::f64::consts::TAU, TOLERANCE_MM).max(16);
        let points: Vec<P2> = (0..n)
            .map(|i| {
                let t = std::f64::consts::TAU * i as f64 / n as f64;
                [c[0] + rx * t.cos(), c[1] + ry * t.sin()]
            })
            .collect();
        self.emit_points(&points, true, xf);
    }

    fn shape(&mut self, tag: &Tag<'_>, xf: &Affine) {
        let tol = TOLERANCE_MM / xf.size().max(1e-9);
        let (name, before) = (tag.name, self.curves.len());
        match name {
            "rect" => {
                let (x, y, w, h) = (tag.number("x"), tag.number("y"), tag.number("width"), tag.number("height"));
                if w > 0. && h > 0. {
                    self.emit_points(&[[x, y], [x + w, y], [x + w, y + h], [x, y + h]], true, xf);
                }
            }
            "circle" => {
                let r = tag.number("r");
                self.ellipse([tag.number("cx"), tag.number("cy")], r, r, xf);
            }
            "ellipse" => {
                self.ellipse(
                    [tag.number("cx"), tag.number("cy")],
                    tag.number("rx"),
                    tag.number("ry"),
                    xf,
                );
            }
            "line" => {
                let pts = [[tag.number("x1"), tag.number("y1")], [tag.number("x2"), tag.number("y2")]];
                self.emit_points(&pts, false, xf);
            }
            "polyline" | "polygon" => {
                let v = numbers(tag.get("points").unwrap_or(""));
                let pts: Vec<P2> = v.chunks_exact(2).map(|c| [c[0], c[1]]).collect();
                self.emit_points(&pts, name == "polygon", xf);
            }
            "path" => {
                let (subs, ok) = flatten_path(tag.get("d").unwrap_or(""), tol);
                for sub in &subs {
                    self.emit_points(&sub.points, sub.closed, xf);
                }
                if !ok {
                    self.skip("paths with errors");
                }
            }
            _ => {}
        }
        let _ = before;
    }
}

/// Where in the SVG tree drawing stops.
fn skips_contents(name: &str) -> bool {
    matches!(
        name,
        "defs" | "style" | "script" | "text" | "clipPath" | "mask" | "symbol" | "pattern"
            | "marker" | "filter" | "metadata" | "title" | "desc" | "foreignObject"
            | "linearGradient" | "radialGradient"
    )
}

/// Skipped things worth telling the user about.
fn noted(name: &str) -> bool {
    matches!(name, "defs" | "style" | "text" | "image" | "use" | "symbol" | "clipPath" | "mask")
}

fn root_affine(tag: &Tag<'_>) -> (Affine, f64) {
    let view: Vec<f64> = tag.get("viewBox").map(numbers).unwrap_or_default();
    let view = (view.len() == 4 && view[2] > 0. && view[3] > 0.).then(|| (view[0], view[1], view[2], view[3]));
    // Plain numbers and px both mean "user unit = px"; mm and friends set the real size.
    let size_mm = |name: &str| {
        tag.get(name)
            .and_then(length)
            .filter(|v| *v > 0.)
            .map(|px| px * MM_PER_PX)
    };
    let (w, h) = (size_mm("width"), size_mm("height"));
    let scale = match view {
        Some((_, _, vw, vh)) => match (w, h) {
            (Some(w), _) => w / vw,
            (None, Some(h)) => h / vh,
            _ => MM_PER_PX,
        },
        None => MM_PER_PX,
    };
    let (min_x, min_y, _, vh) = view.unwrap_or((0., 0., 0., 0.));
    (
        Affine {
            sx: scale,
            sy: -scale,
            tx: -min_x * scale,
            ty: (min_y + vh) * scale,
            unsupported: false,
        },
        scale,
    )
}

/// Read the drawing's shapes as curves on the XY plane, in millimetres.
pub fn read_svg(text: &str) -> Result<SvgImport, String> {
    const NOT_SVG: &str = "This doesn't look like an SVG file";
    let text = text.trim_start_matches('\u{feff}');
    if !text.contains("<svg") {
        return Err(NOT_SVG.into());
    }
    let mut reader = Reader { curves: Vec::new(), skipped: Vec::new() };
    let mut stack: Vec<Frame> = Vec::new();
    let mut scale = MM_PER_PX;
    let mut found_root = false;
    let mut i = 0;
    while let Some(found) = text[i..].find('<') {
        i += found;
        let rest = &text[i..];
        // Comments, processing instructions, doctype and CDATA.
        if let Some(skip_to) = [("<!--", "-->"), ("<?", "?>"), ("<![CDATA[", "]]>")]
            .iter()
            .find(|(open, _)| rest.starts_with(open))
            .map(|(open, close)| rest[open.len()..].find(close).map(|n| n + open.len() + close.len()))
        {
            match skip_to {
                Some(n) => {
                    i += n;
                    continue;
                }
                None => break,
            }
        }
        if rest.starts_with("<!") {
            match rest.find('>') {
                Some(n) => {
                    i += n + 1;
                    continue;
                }
                None => break,
            }
        }
        let Some((tag, next)) = read_tag(text, i) else {
            i += 1;
            continue;
        };
        i = next;
        if tag.closing {
            if let Some(at) = stack.iter().rposition(|f| f.name == tag.name) {
                stack.truncate(at);
            }
            continue;
        }
        let parent_skips = stack.last().is_some_and(|f| f.skip);
        let parent_xf = stack.last().map_or(Affine::IDENTITY, |f| f.xf);
        if tag.name == "svg" && !found_root {
            found_root = true;
            let (xf, s) = root_affine(&tag);
            scale = s;
            if !tag.self_closing {
                stack.push(Frame { name: "svg".into(), xf, skip: false });
            }
            continue;
        }
        if !found_root {
            continue;
        }
        if parent_skips {
            if !tag.self_closing {
                stack.push(Frame { name: tag.name.into(), xf: parent_xf, skip: true });
            }
            continue;
        }
        let hides = skips_contents(tag.name)
            || tag.get("display").is_some_and(|d| d == "none");
        if hides {
            if noted(tag.name) {
                reader.skip(tag.name);
            }
            if matches!(tag.name, "style" | "script") && !tag.self_closing {
                // Their text may hold '<' and '>' that aren't tags.
                let close = format!("</{}", tag.name);
                match text[i..].find(&close) {
                    Some(n) => i += n,
                    None => break,
                }
                continue;
            }
            if !tag.self_closing {
                stack.push(Frame { name: tag.name.into(), xf: parent_xf, skip: true });
            }
            continue;
        }
        let xf = match tag.get("transform") {
            Some(t) => parent_xf.after(parse_transform(t)),
            None => parent_xf,
        };
        match tag.name {
            "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path" => {
                if xf.unsupported {
                    reader.skip("shapes with rotation");
                } else {
                    reader.shape(&tag, &xf);
                }
            }
            "image" | "use" => reader.skip(tag.name),
            _ => {}
        }
        if !tag.self_closing {
            stack.push(Frame { name: tag.name.into(), xf, skip: false });
        }
    }
    if !found_root {
        return Err(NOT_SVG.into());
    }
    if reader.curves.is_empty() {
        let why = if reader.skipped.is_empty() {
            String::new()
        } else {
            let note = SvgImport { skipped: reader.skipped.clone(), ..Default::default() }.skipped_note();
            format!(" ({note})")
        };
        return Err(format!(
            "No shapes this reader understands were found{why}. It reads rectangles, circles, ellipses, lines, polylines, polygons and paths"
        ));
    }
    Ok(SvgImport { curves: reader.curves, skipped: reader.skipped, scale })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(attrs: &str, body: &str) -> String {
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" {attrs}>{body}</svg>")
    }

    fn lines(import: &SvgImport) -> Vec<([f64; 2], [f64; 2])> {
        import
            .curves
            .iter()
            .map(|c| match c {
                Curve::Line { a, b } => ([a[0], a[1]], [b[0], b[1]]),
                other => panic!("expected a line, got {other:?}"),
            })
            .collect()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    /// Bounding box of all curve endpoints (circles by their extent).
    fn bounds(import: &SvgImport) -> [f64; 4] {
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        let mut add = |x: f64, y: f64| {
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        };
        for c in &import.curves {
            match c {
                Curve::Line { a, b } => {
                    add(a[0], a[1]);
                    add(b[0], b[1]);
                }
                Curve::Circle { centre, radius, .. } => {
                    add(centre[0] - radius, centre[1] - radius);
                    add(centre[0] + radius, centre[1] + radius);
                }
                _ => unreachable!(),
            }
        }
        b
    }

    #[test]
    fn a_rect_is_four_lines_in_one_closed_shape() {
        let r = read_svg(&svg("", r#"<rect x="0" y="0" width="96" height="48" rx="5"/>"#)).unwrap();
        assert_eq!(r.curves.len(), 4);
        assert_eq!(cad_model::closed_loops(&r.curves).len(), 1);
        let b = bounds(&r);
        // 96 px = 1 in = 25.4 mm. y is flipped, so it hangs below the origin.
        assert!(close(b[2] - b[0], 25.4) && close(b[3] - b[1], 12.7));
    }

    #[test]
    fn a_circle_stays_a_circle() {
        let r = read_svg(&svg("", r#"<circle cx="96" cy="0" r="48"/>"#)).unwrap();
        match &r.curves[..] {
            [Curve::Circle { centre, radius, .. }] => {
                assert!(close(centre[0], 25.4) && close(centre[1], 0.) && close(*radius, 12.7));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_ellipse_becomes_a_closed_polyline_of_the_right_size() {
        let r = read_svg(&svg("", r#"<ellipse cx="0" cy="0" rx="96" ry="48"/>"#)).unwrap();
        assert!(r.curves.len() >= 16);
        assert_eq!(cad_model::closed_loops(&r.curves).len(), 1);
        let b = bounds(&r);
        assert!(close(b[2], 25.4) && close(b[0], -25.4));
        assert!(close(b[3], 12.7) && close(b[1], -12.7));
    }

    #[test]
    fn line_polyline_and_polygon() {
        let r = read_svg(&svg("", r#"<line x1="0" y1="0" x2="96" y2="0"/>"#)).unwrap();
        assert_eq!(lines(&r).len(), 1);
        let r = read_svg(&svg("", r#"<polyline points="0,0 96,0 96,96"/>"#)).unwrap();
        assert_eq!(r.curves.len(), 2);
        assert!(cad_model::closed_loops(&r.curves).is_empty());
        let r = read_svg(&svg("", r#"<polygon points="0 0 96 0 96 96"/>"#)).unwrap();
        assert_eq!(r.curves.len(), 3);
        assert_eq!(cad_model::closed_loops(&r.curves).len(), 1);
    }

    #[test]
    fn a_100_px_file_is_26_4583_mm() {
        let r = read_svg(&svg(r#"width="100" height="100""#, r#"<rect width="100" height="100"/>"#)).unwrap();
        let b = bounds(&r);
        assert!(((b[2] - b[0]) - 26.4583).abs() < 1e-3, "{b:?}");
        assert!((r.scale - 25.4 / 96.).abs() < 1e-12);
    }

    #[test]
    fn units_and_view_box_give_millimetres() {
        let body = r#"<rect width="100" height="50"/>"#;
        // 50 mm wide for 100 view-box units: half a mm per unit.
        let r = read_svg(&svg(r#"width="50mm" height="25mm" viewBox="0 0 100 50""#, body)).unwrap();
        assert!(close(r.scale, 0.5));
        let b = bounds(&r);
        assert!(close(b[2] - b[0], 50.) && close(b[3] - b[1], 25.));
        // cm and in.
        let r = read_svg(&svg(r#"width="5cm" viewBox="0 0 100 50""#, body)).unwrap();
        assert!(close(r.scale, 0.5));
        let r = read_svg(&svg(r#"width="2in" viewBox="0 0 100 50""#, body)).unwrap();
        assert!(close(r.scale, 0.508));
        // A view box alone means px.
        let r = read_svg(&svg(r#"viewBox="0 0 100 50""#, body)).unwrap();
        assert!(close(r.scale, 25.4 / 96.));
        // Only a height still sets the scale.
        let r = read_svg(&svg(r#"height="25mm" viewBox="0 0 100 50""#, body)).unwrap();
        assert!(close(r.scale, 0.5));
    }

    #[test]
    fn y_is_flipped_and_the_view_box_corner_sits_at_the_origin() {
        let r = read_svg(&svg(
            r#"width="100mm" height="50mm" viewBox="0 0 100 50""#,
            r#"<line x1="10" y1="0" x2="10" y2="20"/>"#,
        ))
        .unwrap();
        let (a, b) = lines(&r)[0];
        // SVG top (y = 0) is the top of the sketch (y = 50 mm).
        assert!(close(a[0], 10.) && close(a[1], 50.));
        assert!(close(b[0], 10.) && close(b[1], 30.));
        // With no view box, y simply changes sign.
        let r = read_svg(&svg(r#"width="96" height="96""#, r#"<line x1="0" y1="96" x2="0" y2="0"/>"#)).unwrap();
        let (a, b) = lines(&r)[0];
        assert!(close(a[1], -25.4) && close(b[1], 0.));
    }

    #[test]
    fn view_box_offset_moves_the_picture() {
        let r = read_svg(&svg(
            r#"width="100mm" height="100mm" viewBox="50 50 100 100""#,
            r#"<line x1="50" y1="150" x2="150" y2="150"/>"#,
        ))
        .unwrap();
        let (a, b) = lines(&r)[0];
        assert!(close(a[0], 0.) && close(a[1], 0.) && close(b[0], 100.));
    }

    #[test]
    fn path_absolute_and_relative_commands_match() {
        let abs = read_svg(&svg(
            r#"width="96" height="96""#,
            r#"<path d="M 10 10 L 50 10 H 90 V 50 L 10 50 Z"/>"#,
        ))
        .unwrap();
        let rel = read_svg(&svg(
            r#"width="96" height="96""#,
            r#"<path d="m10 10 l40 0 h40 v40 l-80 0 z"/>"#,
        ))
        .unwrap();
        assert_eq!(abs.curves.len(), 5);
        assert_eq!(cad_model::closed_loops(&abs.curves).len(), 1);
        assert_eq!(lines(&abs).len(), lines(&rel).len());
        for ((a1, b1), (a2, b2)) in lines(&abs).iter().zip(lines(&rel)) {
            assert!(close(a1[0], a2[0]) && close(a1[1], a2[1]));
            assert!(close(b1[0], b2[0]) && close(b1[1], b2[1]));
        }
    }

    #[test]
    fn implicit_lineto_after_move_and_two_subpaths() {
        let r = read_svg(&svg(
            "",
            r#"<path d="M0 0 96 0 96 96zM200,0 l96,0 0,96 z"/>"#,
        ))
        .unwrap();
        assert_eq!(cad_model::closed_loops(&r.curves).len(), 2);
    }

    #[test]
    fn curves_are_flattened_and_end_exactly_where_they_should() {
        // A quarter circle of radius 96 px by cubic, quadratic and arc.
        for d in [
            "M96 0 C96 53 53 96 0 96 L0 0 Z",
            "M96 0 Q96 96 0 96 L0 0 Z",
            "M96 0 A96 96 0 0 1 0 96 L0 0 Z",
        ] {
            let r = read_svg(&svg("", &format!(r#"<path d="{d}"/>"#))).unwrap();
            assert!(r.curves.len() > 4, "{d}: {}", r.curves.len());
            assert_eq!(cad_model::closed_loops(&r.curves).len(), 1, "{d}");
            let b = bounds(&r);
            assert!(close(b[2], 25.4) && close(b[0], 0.), "{d} {b:?}");
        }
    }

    #[test]
    fn an_arc_lies_on_its_circle() {
        let r = read_svg(&svg("", r#"<path d="M96 0 A96 96 0 0 1 0 96"/>"#)).unwrap();
        for (a, _) in lines(&r) {
            // Centre at the SVG origin, radius 96 px = 25.4 mm.
            assert!((a[0].hypot(a[1]) - 25.4).abs() < 0.03, "{a:?}");
            assert!(a[0] >= -1e-9 && a[1] <= 1e-9, "{a:?}");
        }
    }

    #[test]
    fn compact_arc_flags_are_read() {
        let r = read_svg(&svg("", r#"<path d="M0 0a48 48 0 0196 0"/>"#)).unwrap();
        assert!(r.curves.len() > 3);
        assert!(r.skipped.is_empty());
    }

    #[test]
    fn translate_and_scale_apply_to_groups_and_shapes() {
        let r = read_svg(&svg(
            r#"width="96" height="96""#,
            r#"<g transform="translate(10 0) scale(2)"><rect x="1" y="1" width="2" height="2" transform="translate(1,0)"/></g>"#,
        ))
        .unwrap();
        let b = bounds(&r);
        // x: translate(10) then scale 2 of (1 + 1 .. 1 + 1 + 2) = 10 + 4 .. 10 + 8.
        let mm = 25.4 / 96.;
        assert!(close(b[0], 14. * mm) && close(b[2], 18. * mm), "{b:?}");
        assert!(close(b[3] - b[1], 4. * mm));
    }

    #[test]
    fn rotation_is_skipped_with_a_note() {
        let r = read_svg(&svg(
            "",
            r#"<rect width="10" height="10"/>
               <rect width="10" height="10" transform="rotate(45)"/>
               <g transform="matrix(1 1 0 1 0 0)"><circle r="5"/></g>"#,
        ))
        .unwrap();
        assert_eq!(r.curves.len(), 4);
        assert_eq!(r.skipped, vec![("shapes with rotation".to_string(), 2)]);
        assert_eq!(r.skipped_note(), "skipped 2 shapes with rotation");
        let one = read_svg(&svg("", r#"<rect width="9" height="9"/><rect width="9" height="9" transform="rotate(5)"/>"#)).unwrap();
        assert_eq!(one.skipped_note(), "skipped 1 shape with rotation");
    }

    #[test]
    fn a_plain_matrix_counts_as_scale_and_move() {
        let r = read_svg(&svg(
            r#"width="96" height="96""#,
            r#"<rect width="1" height="1" transform="matrix(96 0 0 96 0 0)"/>"#,
        ))
        .unwrap();
        let b = bounds(&r);
        assert!(close(b[2] - b[0], 25.4));
    }

    #[test]
    fn defs_style_and_text_are_ignored_and_listed() {
        let r = read_svg(&svg(
            "",
            r#"<defs><rect id="hidden" width="5" height="5"/></defs>
               <style>.a > .b { fill: red }</style>
               <text x="1" y="1">Hello <tspan>there</tspan></text>
               <!-- a comment with <rect width="9" height="9"/> inside -->
               <rect width="10" height="10"/>"#,
        ))
        .unwrap();
        assert_eq!(r.curves.len(), 4);
        let note = r.skipped_note();
        assert!(note.contains("defs") && note.contains("style") && note.contains("text"), "{note}");
    }

    #[test]
    fn single_quotes_and_self_closing_and_line_breaks_work() {
        let r = read_svg("<?xml version='1.0'?>\n<!DOCTYPE svg>\n<svg\n  width='96'\n  height='96'>\n<circle\n  cx='1' cy='1'\n  r='1'\n/></svg>").unwrap();
        assert_eq!(r.curves.len(), 1);
    }

    #[test]
    fn not_svg_and_empty_svg_are_errors() {
        assert!(read_svg("").unwrap_err().contains("SVG"));
        assert!(read_svg("hello world").is_err());
        assert!(read_svg("<html><body/></html>").is_err());
        let e = read_svg(&svg("", "")).unwrap_err();
        assert!(e.contains("No shapes"), "{e}");
        let e = read_svg(&svg("", r#"<text>Hi</text>"#)).unwrap_err();
        assert!(e.contains("skipped 1 text"), "{e}");
    }

    #[test]
    fn garbage_never_panics() {
        let cases = [
            "<",
            "<svg",
            "<svg ",
            "<svg width=",
            "<svg width=\"",
            "<svg><",
            "<svg><path d=\"M\"/>",
            "<svg><path d=\"M 1 2 L\"/></svg>",
            "<svg><path d=\"M 1 2 A 1 1 0 2 0 3 3\"/></svg>",
            "<svg><path d=\"L 1 2\"/></svg>",
            "<svg><path d=\"M 1e999 2 L 3 4\"/></svg>",
            "<svg><rect width=\"abc\"/><circle r=\"-4\"/></svg>",
            "<svg><g transform=\"translate(\"><rect width='1' height='1'/></g></svg>",
            "<svg><!-- unterminated",
            "<svg><style>never closed",
            "<svg><![CDATA[ x",
            "<svg viewBox=\"0 0 0 0\" width=\"-5\"><line x2=\"5\"/></svg>",
            "\u{feff}<svg>\u{1F600}<rect width=\"\u{1F600}\"/></svg>",
            "</svg></g></svg>",
        ];
        for text in cases {
            let _ = read_svg(text);
        }
        let junk: String = (0..2000u32)
            .map(|i| ['<', '>', '/', '"', ' ', 'a', '1', '=', '-', '.'][(i * 7 % 10) as usize])
            .collect();
        let _ = read_svg(&junk);
        let _ = read_svg(&format!("<svg>{junk}</svg>"));
    }

    #[test]
    fn a_bad_path_keeps_what_it_read_and_says_so() {
        let r = read_svg(&svg("", r#"<path d="M0 0 L96 0 L 96 x"/><rect width="1" height="1"/>"#)).unwrap();
        assert!(r.skipped_note().contains("paths with errors"));
        assert!(r.curves.len() >= 5);
    }
}
