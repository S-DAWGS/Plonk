//! Text on a part: letters raised out of a face (emboss) or cut into it
//! (engrave). The letters' outlines come straight from a font, curves and all,
//! so they rebuild exactly and print crisp.
use cad_model::{Body, BodyId, BooleanOp, Curve, Document, Feature, Point, Profile};
use cad_occt::OcctKernel;
use ttf_parser::OutlineBuilder;
use glam::DVec3;

/// A font to draw letters with: macOS's own, or one built into the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Font {
    pub name: &'static str,
    path: Option<&'static str>,
}

pub const FONTS: [Font; 5] = [
    Font { name: "Arial Bold", path: Some("/System/Library/Fonts/Supplemental/Arial Bold.ttf") },
    Font { name: "Arial Rounded", path: Some("/System/Library/Fonts/Supplemental/Arial Rounded Bold.ttf") },
    Font { name: "Arial Black", path: Some("/System/Library/Fonts/Supplemental/Arial Black.ttf") },
    Font { name: "Ubuntu (built in)", path: None },
    Font { name: "Hack mono (built in)", path: Some("") },
];

impl Font {
    fn bytes(&self) -> Option<Vec<u8>> {
        match self.path {
            Some(path) if !path.is_empty() => std::fs::read(path).ok(),
            built_in => {
                let key = if built_in.is_some() { "Hack" } else { "Ubuntu-Light" };
                let fonts = egui::FontDefinitions::default();
                Some(fonts.font_data.get(key)?.font.to_vec())
            }
        }
    }
}

/// One piece of a letter's outline, in mm on the text's own flat plane.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Piece {
    Line([f64; 2], [f64; 2]),
    Cubic([f64; 2], [f64; 2], [f64; 2], [f64; 2]),
}

impl Piece {
    /// A few points along it, for inside/outside tests.
    fn samples(&self) -> Vec<[f64; 2]> {
        match *self {
            Piece::Line(a, _) => vec![a],
            Piece::Cubic(a, c1, c2, b) => (0..6)
                .map(|k| {
                    let t = k as f64 / 6.;
                    let u = 1. - t;
                    std::array::from_fn(|i| {
                        u * u * u * a[i] + 3. * u * u * t * c1[i] + 3. * u * t * t * c2[i] + t * t * t * b[i]
                    })
                })
                .collect(),
        }
    }
}

type Loop = Vec<Piece>;

/// Collects a glyph outline, scaled to mm and shifted to its place in the line.
struct Pen {
    scale: f64,
    shift: f64,
    start: [f64; 2],
    at: [f64; 2],
    current: Loop,
    loops: Vec<Loop>,
}

impl Pen {
    fn point(&self, x: f32, y: f32) -> [f64; 2] {
        [f64::from(x) * self.scale + self.shift, f64::from(y) * self.scale]
    }
    fn far(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).hypot(a[1] - b[1]) > 1e-6
    }
    fn push(&mut self, piece: Piece, to: [f64; 2]) {
        if Self::far(self.at, to) {
            self.current.push(piece);
        }
        self.at = to;
    }
}

impl ttf_parser::OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.close();
        self.start = self.point(x, y);
        self.at = self.start;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let b = self.point(x, y);
        self.push(Piece::Line(self.at, b), b);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        // A quadratic curve is exactly a cubic with handles 2/3 of the way.
        let (a, c, b) = (self.at, self.point(x1, y1), self.point(x, y));
        let c1 = std::array::from_fn(|i| a[i] + 2. / 3. * (c[i] - a[i]));
        let c2 = std::array::from_fn(|i| b[i] + 2. / 3. * (c[i] - b[i]));
        self.push(Piece::Cubic(a, c1, c2, b), b);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let b = self.point(x, y);
        self.push(Piece::Cubic(self.at, self.point(x1, y1), self.point(x2, y2), b), b);
    }
    fn close(&mut self) {
        if Self::far(self.at, self.start) {
            let (a, b) = (self.at, self.start);
            self.push(Piece::Line(a, b), b);
        }
        let done = std::mem::take(&mut self.current);
        if done.len() >= 2 {
            self.loops.push(done);
        }
        self.at = self.start;
    }
}

/// The text's outlines in mm: capital letters `height` tall, the baseline
/// along y = 0 starting at x = 0. Also gives the line's width.
fn outlines(font: &[u8], text: &str, height: f64) -> Result<(Vec<Loop>, f64), String> {
    let face = ttf_parser::Face::parse(font, 0).map_err(|_| "That font can't be read".to_string())?;
    let caps = face
        .capital_height()
        .filter(|&h| h > 0)
        .map_or(f64::from(face.units_per_em()) * 0.7, f64::from);
    let mut pen = Pen {
        scale: height / caps,
        shift: 0.,
        start: [0.; 2],
        at: [0.; 2],
        current: Vec::new(),
        loops: Vec::new(),
    };
    for ch in text.chars() {
        let glyph = face.glyph_index(ch).ok_or_else(|| format!("The font has no “{ch}”"))?;
        face.outline_glyph(glyph, &mut pen);
        pen.close();
        pen.shift += f64::from(face.glyph_hor_advance(glyph).unwrap_or(0)) * pen.scale;
    }
    Ok((pen.loops, pen.shift))
}

fn inside(p: [f64; 2], polygon: &[[f64; 2]]) -> bool {
    let mut hit = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            hit = !hit;
        }
        j = i;
    }
    hit
}

/// Letter shapes: each outer outline with the holes inside it (the middle of
/// an O, the two of a B).
fn shapes(loops: Vec<Loop>) -> Vec<(Loop, Vec<Loop>)> {
    let polygons: Vec<Vec<[f64; 2]>> = loops.iter().map(|l| l.iter().flat_map(Piece::samples).collect()).collect();
    let area = |p: &[[f64; 2]]| {
        let mut twice = 0.;
        for i in 0..p.len() {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            twice += a[0] * b[1] - b[0] * a[1];
        }
        (twice / 2.).abs()
    };
    // Which loops each loop sits inside.
    let parents: Vec<Vec<usize>> = (0..loops.len())
        .map(|i| {
            (0..loops.len())
                .filter(|&j| j != i && inside(polygons[i][0], &polygons[j]))
                .collect()
        })
        .collect();
    let mut out: Vec<(usize, Loop, Vec<Loop>)> = Vec::new();
    for (i, l) in loops.iter().enumerate() {
        if parents[i].len().is_multiple_of(2) {
            out.push((i, l.clone(), Vec::new()));
        }
    }
    for (i, l) in loops.into_iter().enumerate() {
        if parents[i].len() % 2 == 1 {
            // The smallest outer outline around it.
            if let Some(slot) = out
                .iter_mut()
                .filter(|(o, ..)| parents[i].contains(o))
                .min_by(|a, b| area(&polygons[a.0]).total_cmp(&area(&polygons[b.0])))
            {
                slot.2.push(l);
            }
        }
    }
    out.into_iter().map(|(_, l, h)| (l, h)).collect()
}

/// A side of the part's bounding box to put text on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Top,
    Bottom,
    Front,
    Back,
    Left,
    Right,
}

impl Side {
    pub const ALL: [Side; 6] = [Side::Top, Side::Front, Side::Right, Side::Back, Side::Left, Side::Bottom];

    pub fn label(self) -> &'static str {
        match self {
            Side::Top => "Top",
            Side::Bottom => "Bottom",
            Side::Front => "Front",
            Side::Back => "Back",
            Side::Left => "Left",
            Side::Right => "Right",
        }
    }

    /// Outward normal, then the text's right and up directions, chosen so the
    /// text reads correctly when you look at that side from outside.
    fn frame(self) -> [DVec3; 3] {
        let (x, y, z) = (DVec3::X, DVec3::Y, DVec3::Z);
        match self {
            Side::Top => [z, x, y],
            Side::Bottom => [-z, x, -y],
            Side::Front => [-y, x, z],
            Side::Back => [y, -x, z],
            Side::Right => [x, y, z],
            Side::Left => [-x, -y, z],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub text: String,
    pub font: usize,
    /// Capital letter height, mm.
    pub height: f64,
    /// How far the letters stand out or cut in, mm.
    pub depth: f64,
    pub emboss: bool,
    pub side: Side,
    /// From the middle of the side, along the text's right and up, mm.
    pub offset: [f64; 2],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            text: "Plonk".into(),
            font: 0,
            height: 6.,
            depth: 0.8,
            emboss: true,
            side: Side::Top,
            offset: [0.; 2],
        }
    }
}

fn profile(l: &Loop, origin: DVec3, right: DVec3, up: DVec3, normal: DVec3) -> Profile {
    let at = |p: [f64; 2]| -> Point { (origin + right * p[0] + up * p[1]).to_array() };
    Profile {
        curves: l
            .iter()
            .map(|piece| match *piece {
                Piece::Line(a, b) => Curve::Line { a: at(a), b: at(b) },
                Piece::Cubic(a, c1, c2, b) => Curve::Bezier { a: at(a), c1: at(c1), c2: at(c2), b: at(b) },
            })
            .collect(),
        normal: normal.to_array(),
    }
}

/// How wide and tall the chosen side of the part is, along the text's right and up.
fn side_size(kernel: &OcctKernel, part: &Body, side: Side) -> Result<(f64, f64), String> {
    let (low, high) = crate::mold::bounds(kernel, part)?;
    let span = DVec3::from_array(high) - DVec3::from_array(low);
    let [_, right, up] = side.frame();
    Ok((span.dot(right.abs()), span.dot(up.abs())))
}

/// The biggest letter height that fits the text across the chosen side, with
/// a margin all round.
pub fn fit_height(kernel: &OcctKernel, part: &Body, s: &Settings) -> Result<f64, String> {
    let font = FONTS[s.font.min(FONTS.len() - 1)];
    let bytes = font.bytes().ok_or_else(|| format!("{} isn't on this Mac", font.name))?;
    let (_, width) = outlines(&bytes, s.text.trim(), 1.)?;
    let (across, tall) = side_size(kernel, part, s.side)?;
    let height = (across * 0.85 / width.max(1e-9)).min(tall * 0.6);
    Ok((height * 10.).floor() / 10.)
}

/// `part` with the text added: one Boolean step per letter shape.
pub fn apply(kernel: &OcctKernel, part: &Body, s: &Settings) -> Result<Body, String> {
    let text = s.text.trim();
    if text.is_empty() {
        return Err("Type some text first".into());
    }
    if !(s.height > 0.5 && s.depth > 0.05) {
        return Err("The letters need a height over 0.5 mm and a depth".into());
    }
    let font = FONTS[s.font.min(FONTS.len() - 1)];
    let bytes = font.bytes().ok_or_else(|| format!("{} isn't on this Mac", font.name))?;
    let (loops, width) = outlines(&bytes, text, s.height)?;
    let (across, tall) = side_size(kernel, part, s.side)?;
    let overhang = (width / 2. + s.offset[0].abs() - across / 2.).max(s.height / 2. + s.offset[1].abs() - tall / 2.);
    if overhang > 0.01 {
        return Err(format!(
            "The text is {:.1} × {:.1} mm but the {} side is only {:.1} × {:.1} mm. Press Fit to side, or shorten the text.",
            width,
            s.height,
            s.side.label().to_lowercase(),
            across,
            tall
        ));
    }
    let (low, high) = crate::mold::bounds(kernel, part)?;
    let (low, high) = (DVec3::from_array(low), DVec3::from_array(high));
    let [normal, right, up] = s.side.frame();
    let centre = (low + high) / 2.;
    // Where the side is: the box's face along the normal.
    let half = (high - low) / 2.;
    let face = centre + normal * half.dot(normal.abs());
    let start = face + right * (s.offset[0] - width / 2.) + up * (s.offset[1] - s.height / 2.);
    let (op, plane, along) = if s.emboss {
        (BooleanOp::Union, start - normal * 0.2, s.depth + 0.2)
    } else {
        (BooleanOp::Subtract, start + normal * 0.2, -(s.depth + 0.2))
    };
    let mut body = part.drawn();
    let mut count = 0;
    for (outer, holes) in shapes(loops) {
        let mut letter = Body::extrude_profile(profile(&outer, plane, right, up, normal), along)?;
        for hole in holes {
            let cutter = Body::extrude_profile(
                profile(&hole, plane - normal * along.signum() * 0.5, right, up, normal),
                along + along.signum() * 1.,
            )?;
            letter = letter.with_feature(Feature::Boolean { op: BooleanOp::Subtract, body: Box::new(cutter) })?;
        }
        body = body.with_feature(Feature::Boolean { op, body: Box::new(letter) })?;
        count += 1;
    }
    if count == 0 {
        return Err("Those characters have no outline (spaces only?)".into());
    }
    let evaluated = kernel.evaluate(&body);
    let facts = &evaluated.as_ref().as_ref().map_err(Clone::clone)?.facts;
    if facts.solids != 1 {
        return Err("Some letters don't touch the part. Text goes on the flat outside of a side.".into());
    }
    Ok(body)
}

/// Add the text to body `id` in one undo step.
pub fn add(doc: &mut Document, kernel: &OcctKernel, id: BodyId, s: &Settings) -> Result<(), String> {
    let part = doc.bodies()[doc.index_of(id).ok_or("The part is gone")?].clone();
    let body = apply(kernel, &part, s)?;
    doc.modify(id, body)?;
    doc.name_last_step(format!(
        "{} “{}”",
        if s.emboss { "Embossed" } else { "Engraved" },
        s.text.trim()
    ));
    Ok(())
}

/// The Inspector section for one selected body.
#[derive(Default)]
pub struct Panel {
    /// Unfold the section on the next draw (the Add text command).
    pub unfold: bool,
    settings: Settings,
    message: Option<Result<String, String>>,
}

impl Panel {
    pub fn ui(&mut self, ui: &mut egui::Ui, doc: &mut Document, kernel: &OcctKernel, part: BodyId) {
        egui::CollapsingHeader::new("Text")
            .id_source("text-panel")
            .open(std::mem::take(&mut self.unfold).then_some(true))
            .show(ui, |ui| {
                let s = &mut self.settings;
                ui.add(egui::TextEdit::singleline(&mut s.text).hint_text("Your text"));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut s.emboss, true, "Raised");
                    ui.selectable_value(&mut s.emboss, false, "Cut in");
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Side");
                    for side in Side::ALL {
                        ui.selectable_value(&mut s.side, side, side.label());
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Font");
                    for (k, font) in FONTS.iter().enumerate() {
                        ui.selectable_value(&mut s.font, k, font.name);
                    }
                });
                let mm = |ui: &mut egui::Ui, label: &str, v: &mut f64, range: std::ops::RangeInclusive<f64>, tip: &str| {
                    ui.horizontal(|ui| {
                        ui.label(label);
                        ui.add(egui::DragValue::new(v).speed(0.1).clamp_range(range).suffix(" mm"))
                            .on_hover_text(tip);
                    });
                };
                mm(ui, "Letter height", &mut s.height, 0.5..=500., "How tall the capital letters are");
                mm(ui, "Depth", &mut s.depth, 0.1..=50., "How far they stand out or cut in");
                mm(ui, "Move right", &mut s.offset[0], -1000. ..=1000., "From the middle of the side");
                mm(ui, "Move up", &mut s.offset[1], -1000. ..=1000., "From the middle of the side");
                if ui
                    .small_button("Fit to side")
                    .on_hover_text("The biggest letters that fit across this side")
                    .clicked()
                {
                    if let Some(index) = doc.index_of(part) {
                        match fit_height(kernel, &doc.bodies()[index], s) {
                            Ok(h) => {
                                s.height = h;
                                s.offset = [0.; 2];
                                self.message = None;
                            }
                            Err(e) => self.message = Some(Err(e)),
                        }
                    }
                }
                if s.height < 4. {
                    ui.weak("Tip: under 4 mm tall, letters get blobby on most printers. Use a bold font.");
                }
                if ui.button(if s.emboss { "Emboss text" } else { "Engrave text" }).clicked() {
                    self.message = Some(
                        add(doc, kernel, part, s)
                            .map(|()| "Added. ⌘Z removes it.".to_owned()),
                    );
                }
                match &self.message {
                    Some(Ok(text)) => {
                        ui.weak(text);
                    }
                    Some(Err(text)) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, text);
                    }
                    None => {}
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(kernel: &OcctKernel, body: &Body) -> f64 {
        kernel.evaluate(body).as_ref().as_ref().unwrap().facts.volume
    }

    #[test]
    fn letters_with_holes_keep_their_holes() {
        // Every font that's on this Mac reads (Arial is TrueType, quadratic curves).
        for f in FONTS {
            if let Some(bytes) = f.bytes() {
                let (loops, _) = outlines(&bytes, "Hello 8", 5.).unwrap();
                assert!(shapes(loops).len() >= 6, "{}", f.name);
            }
        }
        let font = FONTS[3].bytes().unwrap();
        let (loops, width) = outlines(&font, "OB", 10.).unwrap();
        assert!(width > 10.);
        let letters = shapes(loops);
        assert_eq!(letters.len(), 2);
        assert_eq!(letters[0].1.len(), 1, "O has one hole");
        assert_eq!(letters[1].1.len(), 2, "B has two");
    }

    #[test]
    fn embossing_adds_and_engraving_removes() {
        let kernel = OcctKernel::default();
        let part = Body::extrude_rectangle([0.; 3], 60., 20., 5.).unwrap();
        let plain = volume(&kernel, &part);
        let mut s = Settings { text: "HI O".into(), font: 3, ..Settings::default() };
        let raised = apply(&kernel, &part, &s).unwrap();
        let added = volume(&kernel, &raised) - plain;
        // H, I and O at 6 mm tall and 0.8 mm deep: tens of mm³.
        assert!(added > 10. && added < 100., "{added}");
        // The letters stand on the top.
        let (_, high) = crate::mold::bounds(&kernel, &raised).unwrap();
        assert!((high[2] - 5.8).abs() < 0.01, "{high:?}");
        s.emboss = false;
        let cut = apply(&kernel, &part, &s).unwrap();
        let removed = plain - volume(&kernel, &cut);
        assert!((removed - added).abs() < added * 0.05, "{removed} vs {added}");
    }

    #[test]
    fn text_too_big_for_the_side_says_so_and_fit_fixes_it() {
        let kernel = OcctKernel::default();
        let part = Body::extrude_rectangle([0.; 3], 12., 12., 12.).unwrap();
        let mut s = Settings { text: "Plonk".into(), font: 3, ..Settings::default() };
        let error = apply(&kernel, &part, &s).unwrap_err();
        assert!(error.contains("Fit to side"), "{error}");
        s.height = fit_height(&kernel, &part, &s).unwrap();
        assert!(s.height > 1. && s.height < 3., "{}", s.height);
        apply(&kernel, &part, &s).unwrap();
    }

    #[test]
    fn every_side_reads_the_right_way_round() {
        for side in Side::ALL {
            let [n, r, u] = side.frame();
            assert!((r.cross(u) - n).length() < 1e-12, "{side:?}");
        }
    }
}
