//! Seeing a print before printing it:
//! - layer lines drawn on the model at the chosen layer height (no slicing);
//! - the real toolpaths from CuraEngine, colour-coded, with a layer slider and
//!   playback, plus print time, filament and cost;
//! - a quick warning for overhangs steeper than 45°.
use crate::camera::{Line, View};
use cad_model::{BodyId, Document};
#[cfg(test)]
use cad_model::Tessellator;
use cad_occt::OcctKernel;

/// What a stretch of extrusion is, from Cura's `;TYPE:` comments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    OuterWall,
    InnerWall,
    Infill,
    TopBottom,
    Support,
    Skirt,
    Other,
}

impl Kind {
    pub const SHOWN: [Kind; 6] = [
        Kind::OuterWall,
        Kind::InnerWall,
        Kind::Infill,
        Kind::TopBottom,
        Kind::Support,
        Kind::Skirt,
    ];

    fn from_type(name: &str) -> Self {
        match name.trim() {
            "WALL-OUTER" => Kind::OuterWall,
            "WALL-INNER" => Kind::InnerWall,
            "FILL" => Kind::Infill,
            "SKIN" | "TOP-SURFACE" | "BOTTOM-SURFACE" => Kind::TopBottom,
            "SUPPORT" | "SUPPORT-INTERFACE" => Kind::Support,
            "SKIRT" => Kind::Skirt,
            _ => Kind::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::OuterWall => "Outer wall",
            Kind::InnerWall => "Inner walls",
            Kind::Infill => "Infill",
            Kind::TopBottom => "Top and bottom",
            Kind::Support => "Support",
            Kind::Skirt => "Skirt",
            Kind::Other => "Other",
        }
    }

    pub fn colour(self) -> [f32; 3] {
        match self {
            Kind::OuterWall => [0.96, 0.44, 0.33],
            Kind::InnerWall => [0.38, 0.80, 0.45],
            Kind::Infill => [0.95, 0.75, 0.30],
            Kind::TopBottom => [0.95, 0.90, 0.40],
            Kind::Support => [1.0, 0.42, 0.05],
            Kind::Skirt => [0.62, 0.62, 0.66],
            Kind::Other => [0.75, 0.75, 0.80],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub a: [f64; 3],
    pub b: [f64; 3],
    pub kind: Kind,
}

/// A sliced print, in the printer's coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Toolpath {
    pub layers: Vec<Vec<Segment>>,
    /// Print time from the slicer (s).
    pub seconds: u64,
    /// Filament pushed through the nozzle (mm of 1.75 mm filament).
    pub filament_mm: f64,
    pub support_mm: f64,
    pub part_mm: f64,
}

impl Toolpath {
    /// The printed part's extent on the bed (skirt left out).
    fn part_bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for s in self
            .layers
            .iter()
            .flatten()
            .filter(|s| !matches!(s.kind, Kind::Skirt | Kind::Support))
        {
            for p in [s.a, s.b] {
                for i in 0..3 {
                    low[i] = low[i].min(p[i]);
                    high[i] = high[i].max(p[i]);
                }
            }
        }
        low[0].is_finite().then_some((low, high))
    }
}

/// Read Cura G-code: every extruding move, by layer and kind.
pub fn parse(gcode: &str) -> Toolpath {
    read(gcode, true)
}

pub fn weights(gcode: &str, density: f64) -> (f64, f64) {
    let path = read(gcode, false);
    (
        grams(path.part_mm, density),
        grams(path.support_mm, density),
    )
}

fn read(gcode: &str, keep_moves: bool) -> Toolpath {
    let mut path = Toolpath::default();
    let (mut x, mut y, mut z, mut e) = (0., 0., 0., 0.);
    let mut absolute_e = true;
    let mut kind = Kind::Other;
    let mut layer: Option<usize> = None;
    for line in gcode.lines() {
        if let Some(rest) = line.strip_prefix(";LAYER:") {
            layer = rest.trim().parse::<i64>().ok().filter(|n| *n >= 0).map(|_| {
                path.layers.push(Vec::new());
                path.layers.len() - 1
            });
            continue;
        }
        if let Some(rest) = line.strip_prefix(";TYPE:") {
            kind = Kind::from_type(rest);
            continue;
        }
        if let Some(rest) = line.strip_prefix(";TIME:") {
            if let Ok(t) = rest.trim().parse::<f64>() {
                path.seconds = t.max(0.) as u64;
            }
            continue;
        }
        let code = line.split(';').next().unwrap_or("").trim();
        let mut words = code.split_ascii_whitespace();
        let Some(command) = words.next() else {
            continue;
        };
        let value = |letter: char| {
            code.split_ascii_whitespace()
                .skip(1)
                .find_map(|w| w.strip_prefix(letter)?.parse::<f64>().ok())
        };
        match command {
            "M82" => absolute_e = true,
            "M83" => absolute_e = false,
            "G92" => {
                if let Some(v) = value('E') {
                    e = v;
                }
            }
            "G0" | "G1" => {
                let (nx, ny, nz) = (value('X').unwrap_or(x), value('Y').unwrap_or(y), value('Z').unwrap_or(z));
                let pushed = match value('E') {
                    Some(v) if absolute_e => {
                        let d = v - e;
                        e = v;
                        d
                    }
                    Some(v) => {
                        e += v;
                        v
                    }
                    None => 0.,
                };
                if pushed > 0. {
                    let moved = (nx - x) != 0. || (ny - y) != 0.;
                    if let (Some(index), true) = (layer, moved) {
                        path.filament_mm += pushed;
                        match kind {
                            Kind::Support => path.support_mm += pushed,
                            Kind::Skirt => (),
                            _ => path.part_mm += pushed,
                        }
                        if keep_moves {
                            path.layers[index].push(Segment {
                                a: [x, y, nz],
                                b: [nx, ny, nz],
                                kind,
                            });
                        }
                    }
                }
                (x, y, z) = (nx, ny, nz);
            }
            _ => {}
        }
    }
    path
}

/// Grams of 1.75 mm filament for `mm` of it, at `density` kg/m³.
pub fn grams(mm: f64, density_kg_m3: f64) -> f64 {
    let area_mm2 = std::f64::consts::PI * 0.875 * 0.875;
    // mm³ → cm³ is ÷1000; kg/m³ → g/cm³ is ÷1000.
    mm * area_mm2 / 1000. * density_kg_m3 / 1000.
}

/// "1 h 23 min" or "17 min".
pub fn duration(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    if minutes >= 60 {
        format!("{} h {} min", minutes / 60, minutes % 60)
    } else {
        format!("{minutes} min")
    }
}

/// A toolpath read from G-code and lined up with the model, ready to show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prepared {
    pub toolpath: Toolpath,
    /// Shift from the printer's bed to model space.
    pub shift: [f64; 3],
}

/// Read G-code and line it up with the model's bounds (`low`, `high`), in
/// model space. Needs no kernel, so it runs on the slicing thread.
pub fn prepare(gcode: &str, model: Option<([f64; 3], [f64; 3])>) -> Prepared {
    let toolpath = parse(gcode);
    let shift = align(model, &toolpath);
    Prepared { toolpath, shift }
}

/// Line the printed part up with the model: centre over centre, and each
/// layer's lines mid-layer (Cura gives the top of the layer).
pub fn align(model: Option<([f64; 3], [f64; 3])>, path: &Toolpath) -> [f64; 3] {
    match (model, path.part_bounds()) {
        (Some((ml, mh)), Some((pl, ph))) => [
            0.5 * (ml[0] + mh[0]) - 0.5 * (pl[0] + ph[0]),
            0.5 * (ml[1] + mh[1]) - 0.5 * (pl[1] + ph[1]),
            ml[2] - 0.1,
        ],
        _ => [0.; 3],
    }
}

/// Every triangle of the bodies being printed, in model space.
fn triangles(doc: &Document, kernel: &OcctKernel, ids: &[BodyId]) -> Result<Vec<[[f64; 3]; 3]>, String> {
    let mut out = Vec::new();
    for &id in ids {
        let index = doc.index_of(id).ok_or("A selected body is unavailable.")?;
        let result = kernel.evaluate(&doc.bodies()[index]);
        let actual = result.as_ref().as_ref().map_err(Clone::clone)?;
        if !actual.facts.valid || !actual.facts.volume.is_finite() || actual.facts.volume <= 0. {
            return Err("Every selected body must be a valid closed solid or printable closed mesh.".into());
        }
        let triangles = actual.mesh.checked_print_triangles().ok_or("Every selected body must be a valid closed solid or printable closed mesh.")?;
        let mesh = &actual.mesh.mesh;
        if mesh.vertices.is_empty() || triangles.is_empty()
            || !mesh.vertices.iter().flatten().all(|v| v.is_finite())
            || triangles.iter().flatten().any(|&i| i >= mesh.vertices.len()) {
            return Err("A selected body has no usable print mesh.".into());
        }
        out.extend(triangles.iter().map(|t| t.map(|i| mesh.vertices[i])));
    }
    if out.is_empty() { return Err("Show or select a solid body first.".into()); }
    Ok(out)
}

fn bounds_of(tris: &[[[f64; 3]; 3]]) -> Option<([f64; 3], [f64; 3])> {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for p in tris.iter().flatten() {
        for i in 0..3 {
            low[i] = low[i].min(p[i]);
            high[i] = high[i].max(p[i]);
        }
    }
    low[0].is_finite().then_some((low, high))
}

fn normal(t: &[[f64; 3]; 3]) -> ([f64; 3], f64) {
    let u = [0, 1, 2].map(|i| t[1][i] - t[0][i]);
    let v = [0, 1, 2].map(|i| t[2][i] - t[0][i]);
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if len == 0. {
        return ([0.; 3], 0.);
    }
    (n.map(|c| c / len), 0.5 * len)
}

/// Downward faces steeper than 45° that aren't on the bed: they print in mid
/// air without support. Returns their area (mm²).
pub fn overhang_area(tris: &[[[f64; 3]; 3]]) -> f64 {
    let Some((low, _)) = bounds_of(tris) else {
        return 0.;
    };
    tris.iter()
        .filter(|t| t.iter().any(|p| p[2] > low[2] + 0.3))
        .map(|t| normal(t))
        .filter(|(n, _)| n[2] < -std::f64::consts::FRAC_1_SQRT_2)
        .map(|(_, area)| area)
        .sum()
}

/// Where each layer cuts the model: (segment, on an overhang?).
pub fn layer_lines(tris: &[[[f64; 3]; 3]], layer_mm: f64, max_layers: usize) -> (Vec<([[f64; 3]; 2], bool)>, usize) {
    let Some((low, high)) = bounds_of(tris) else {
        return (Vec::new(), 1);
    };
    let count = ((high[2] - low[2]) / layer_mm).floor().max(0.) as usize;
    let every = count.div_ceil(max_layers.max(1)).max(1);
    // Keep the very same sampled heights as the full scan. A triangle can
    // cross only layers strictly between its min/max Z. Add it once at the
    // first such sample and remove it after the last. The ordered active set
    // preserves the old per-layer input triangle order without storing the
    // same triangle index once for every layer it spans.
    let heights: Vec<_> = (1..=count).step_by(every).map(|k| low[2] + k as f64 * layer_mm).collect();
    let mut starts = vec![Vec::new(); heights.len()];
    let mut ends = vec![Vec::new(); heights.len()];
    for (index, t) in tris.iter().enumerate() {
        let min = t.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
        let max = t.iter().map(|p| p[2]).fold(f64::NEG_INFINITY, f64::max);
        let first = heights.partition_point(|&z| z <= min);
        let end = heights.partition_point(|&z| z < max);
        if first < end {
            starts[first].push(index);
            if end < heights.len() { ends[end].push(index); }
        }
    }
    let mut active = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for (layer, z) in heights.into_iter().enumerate() {
        for index in &ends[layer] { active.remove(index); }
        active.extend(starts[layer].iter().copied());
        for &index in &active {
            let t = &tris[index];
            let crossing: Vec<[f64; 3]> = (0..3)
                .filter_map(|i| {
                    let (p, q) = (t[i], t[(i + 1) % 3]);
                    ((p[2] - z) * (q[2] - z) < 0.).then(|| {
                        let s = (z - p[2]) / (q[2] - p[2]);
                        [p[0] + s * (q[0] - p[0]), p[1] + s * (q[1] - p[1]), z]
                    })
                })
                .collect();
            if let [a, b] = crossing[..] {
                let over = normal(t).0[2] < -std::f64::consts::FRAC_1_SQRT_2;
                out.push(([a, b], over));
            }
        }
    }
    (out, every)
}

/// Reference full scan for testing that acceleration doesn't change the
/// sampled heights, segment arithmetic, order, or overhang flags.
#[cfg(test)]
pub(crate) fn reference_layer_lines(tris: &[[[f64; 3]; 3]], layer_mm: f64, max_layers: usize) -> (Vec<([[f64; 3]; 2], bool)>, usize) {
    let Some((low, high)) = bounds_of(tris) else {
        return (Vec::new(), 1);
    };
    let count = ((high[2] - low[2]) / layer_mm).floor().max(0.) as usize;
    let every = count.div_ceil(max_layers.max(1)).max(1);
    let mut out = Vec::new();
    for k in (1..=count).step_by(every) {
        let z = low[2] + k as f64 * layer_mm;
        for t in tris {
            let crossing: Vec<[f64; 3]> = (0..3)
                .filter_map(|i| {
                    let (p, q) = (t[i], t[(i + 1) % 3]);
                    ((p[2] - z) * (q[2] - z) < 0.).then(|| {
                        let s = (z - p[2]) / (q[2] - p[2]);
                        [p[0] + s * (q[0] - p[0]), p[1] + s * (q[1] - p[1]), z]
                    })
                })
                .collect();
            if let [a, b] = crossing[..] {
                let over = normal(t).0[2] < -std::f64::consts::FRAC_1_SQRT_2;
                out.push(([a, b], over));
            }
        }
    }
    (out, every)
}

/// A geometry-only estimate, never a slicing result.
pub struct GeometryEstimate {
    pub support_mm3: f64,
    pub overhang_mm2: f64,
    pillars: Vec<[[f64; 3]; 2]>,
    segments: Vec<([[f64; 3]; 2], bool)>,
}

struct GeometryCache {
    parts: Vec<(BodyId, Option<cad_model::Body>)>,
    engine: cad_plop::Engine,
    tolerance: cad_occt::Tolerance,
    /// A layer sample has been calculated at this height, if requested.
    layer_mm: Option<f64>,
    /// Support pillars have been calculated (also true if none are needed).
    has_supports: bool,
    result: Result<GeometryEstimate, String>,
}

fn part_inputs<'a>(doc: &'a Document, ids: &'a [BodyId]) -> impl Iterator<Item = (BodyId, Option<&'a cad_model::Body>)> {
    ids.iter().map(|&id| (id, doc.index_of(id).map(|i| &doc.bodies()[i])))
}

/// The preview's state, kept by the Slice & Export panel.
#[derive(Default)]
pub struct Preview {
    pub layer_lines: bool,
    /// Show where supports would go, as pillars under the overhangs.
    pub supports: bool,
    pub toolpath: Option<Toolpath>,
    /// Bodies the toolpath was sliced from; hidden while it shows.
    pub bodies: Vec<BodyId>,
    /// Shift from the printer's bed to model space.
    shift: [f64; 3],
    /// Layers shown: 1 to this many.
    pub layer: usize,
    pub playing: bool,
    /// Kinds switched off in the legend.
    pub hidden: Vec<Kind>,
    /// Cached actual geometry (including failures) for these exact inputs.
    cache: Option<GeometryCache>,
}

impl Preview {
    /// Work the layer lines out again next time (the parts or their tilt changed).
    pub fn forget(&mut self) {
        self.cache = None;
    }

    /// Show a toolpath read and lined up off the UI thread, for `bodies`.
    pub fn show(&mut self, bodies: Vec<BodyId>, prepared: Prepared) {
        self.shift = prepared.shift;
        self.layer = prepared.toolpath.layers.len();
        self.bodies = bodies;
        self.toolpath = Some(prepared.toolpath);
        self.playing = false;
    }

    /// Hide a body while its toolpath is on show.
    pub fn hides(&self, id: BodyId) -> bool {
        self.toolpath.is_some() && self.bodies.contains(&id)
    }

    /// Refresh only when actual geometry or the meshing/layer settings changed.
    /// Called before the panel reads numbers, not only after painting the model.
    pub fn refresh_estimate(&mut self, doc: &Document, kernel: &OcctKernel, ids: &[BodyId], layer_mm: f64) {
        if self.toolpath.is_some() || !(self.supports || self.layer_lines) { return; }
        let same_source = self.cache.as_ref().is_some_and(|cache|
            cache.engine == kernel.engine() && cache.tolerance == kernel.tolerance()
                && cache.parts.iter().map(|(id, body)| (*id, body.as_ref())).eq(part_inputs(doc, ids)));
        let need_layers = self.layer_lines && (!same_source || self.cache.as_ref().unwrap().layer_mm != Some(layer_mm));
        let need_supports = self.supports && (!same_source || !self.cache.as_ref().unwrap().has_supports);
        if same_source && (self.cache.as_ref().unwrap().result.is_err() || (!need_layers && !need_supports)) {
            return;
        }
        let tris = triangles(doc, kernel, ids);
        if same_source {
            // A toggle or new layer height can reuse the existing geometry
            // estimates and any other overlay. No need to scan invisible
            // layers, and turning an overlay off retains its cached result.
            let cache = self.cache.as_mut().unwrap();
            match tris {
                Ok(tris) => {
                    let estimate = cache.result.as_mut().unwrap();
                    if need_layers {
                        estimate.segments = layer_lines(&tris, layer_mm, 600).0;
                        cache.layer_mm = Some(layer_mm);
                    }
                    if need_supports {
                        estimate.pillars = crate::orient::pillars(&tris, 400);
                        cache.has_supports = true;
                    }
                }
                Err(error) => {
                    cache.result = Err(error);
                    cache.layer_mm = None;
                    cache.has_supports = false;
                }
            }
            return;
        }
        let result = tris.map(|tris| {
            let overhang_mm2 = overhang_area(&tris);
            let support_mm3 = crate::orient::measure(&tris).1;
            let pillars = if need_supports { crate::orient::pillars(&tris, 400) } else { Vec::new() };
            let segments = if need_layers { layer_lines(&tris, layer_mm, 600).0 } else { Vec::new() };
            GeometryEstimate { overhang_mm2, support_mm3, pillars, segments }
        });
        self.cache = Some(GeometryCache {
            parts: part_inputs(doc, ids).map(|(id, body)| (id, body.cloned())).collect(),
            engine: kernel.engine(), tolerance: kernel.tolerance(),
            layer_mm: need_layers.then_some(layer_mm), has_supports: need_supports, result,
        });
    }

    pub fn estimate(&self) -> Option<Result<&GeometryEstimate, &str>> {
        self.cache.as_ref().map(|cache| cache.result.as_ref().map_err(String::as_str))
    }

    /// The lines to draw this frame.
    pub fn lines(&mut self, doc: &Document, kernel: &OcctKernel, ids: &[BodyId], layer_mm: f64, view: View) -> Vec<Line> {
        if let Some(path) = &self.toolpath {
            return self.toolpath_lines(path, view);
        }
        if !(self.layer_lines || self.supports) || ids.is_empty() {
            return Vec::new();
        }
        self.refresh_estimate(doc, kernel, ids, layer_mm);
        let Some(Ok(estimate)) = self.estimate() else { return Vec::new(); };
        let mut lines: Vec<Line> = if self.layer_lines {
            estimate.segments
                .iter()
                .map(|(s, over)| Line {
                    a: view.project(s[0]),
                    b: view.project(s[1]),
                    color: if *over { [0.98, 0.35, 0.35] } else { [0.16, 0.19, 0.24] },
                    width: if *over { 1.6 } else { 1.0 },
                    bias: 0.0012,
                })
                .collect()
        } else {
            Vec::new()
        };
        if self.supports {
            lines.extend(estimate.pillars.iter().map(|p| Line {
                a: view.project(p[0]),
                b: view.project(p[1]),
                color: [0.98, 0.72, 0.30],
                width: 1.3,
                bias: 0.,
            }));
        }
        lines
    }

    fn toolpath_lines(&self, path: &Toolpath, view: View) -> Vec<Line> {
        let shown = self.layer.min(path.layers.len());
        // Keep it quick: far below the current layer, draw only some layers.
        let total: usize = path.layers[..shown].iter().map(Vec::len).sum();
        let every = (total / 150_000).max(1);
        let mut lines = Vec::new();
        for (index, layer) in path.layers[..shown].iter().enumerate() {
            let top = index + 1 == shown;
            if !top && index + 8 < shown && index % every != 0 {
                continue;
            }
            for s in layer.iter().filter(|s| !self.hidden.contains(&s.kind)) {
                let at = |p: [f64; 3]| view.project([p[0] + self.shift[0], p[1] + self.shift[1], p[2] + self.shift[2]]);
                let [r, g, b] = s.kind.colour();
                let dim = if top { 1. } else { 0.72 };
                lines.push(Line {
                    a: at(s.a),
                    b: at(s.b),
                    color: [r * dim, g * dim, b * dim],
                    width: if top { 2.2 } else { 1.5 },
                    bias: 0.,
                });
            }
        }
        lines
    }

    /// Step playback on: one layer per tick.
    pub fn tick(&mut self) {
        let Some(path) = &self.toolpath else {
            self.playing = false;
            return;
        };
        if self.playing {
            if self.layer >= path.layers.len() {
                self.playing = false;
            } else {
                self.layer += 1;
            }
        }
    }
}

/// The triangles of a whole body.
#[cfg(test)]
pub fn body_triangles(kernel: &OcctKernel, body: &cad_model::Body) -> Vec<[[f64; 3]; 3]> {
    let mesh = kernel.shared_mesh(body);
    mesh.triangles.iter().map(|t| t.map(|i| mesh.vertices[i as usize])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Body;

    const SAMPLE: &str = ";FLAVOR:Marlin
;TIME:754
M82
G92 E0
;LAYER:0
;TYPE:SKIRT
G0 X0 Y0 Z0.2
G1 X10 Y0 E1
;TYPE:WALL-OUTER
G0 X100 Y100
G1 X120 Y100 E2
G1 X120 Y110 E3
;LAYER:1
;TYPE:FILL
G0 X101 Y101 Z0.4
G1 X119 Y109 E4.5
G1 E2.5 ; retract
G0 X100 Y100
G1 E4.5 ; prime
;TYPE:WALL-INNER
G1 X110 Y105 E5
;End of Gcode
";

    #[test]
    fn prepare_reads_and_lines_the_toolpath_up_with_the_model() {
        // The part (skirt left out) spans x 100–120, y 100–110 on the bed;
        // the model is 20 × 10 from the origin, 5 tall.
        let prepared = prepare(SAMPLE, Some(([0., 0., 0.], [20., 10., 5.])));
        assert_eq!(prepared.toolpath, parse(SAMPLE));
        let expected = [-100., -100., -0.1];
        for k in 0..3 {
            assert!((prepared.shift[k] - expected[k]).abs() < 1e-9, "{:?}", prepared.shift);
        }
        // Lifted models sit their first layer on the model's bottom.
        let lifted = prepare(SAMPLE, Some(([5., 5., 12.], [25., 15., 17.])));
        assert!((lifted.shift[2] - 11.9).abs() < 1e-9 && (lifted.shift[0] + 95.).abs() < 1e-9, "{:?}", lifted.shift);
    }

    #[test]
    fn without_a_model_or_a_part_nothing_moves() {
        assert_eq!(prepare(SAMPLE, None).shift, [0.; 3]);
        let skirt_only = ";LAYER:0\n;TYPE:SKIRT\nG0 X0 Y0 Z0.2\nG1 X10 Y0 E1\n";
        let prepared = prepare(skirt_only, Some(([0.; 3], [1.; 3])));
        assert_eq!(prepared.shift, [0.; 3]);
        assert_eq!(prepared.toolpath.layers.len(), 1);
        assert_eq!(prepare("", Some(([0.; 3], [1.; 3]))), Prepared::default());
    }

    #[test]
    fn showing_a_prepared_toolpath_starts_at_its_top_layer_and_hides_its_parts() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
        let id = doc.ids().next().unwrap();
        let mut preview = Preview { playing: true, layer: 99, ..Preview::default() };
        assert!(!preview.hides(id));
        let prepared = prepare(SAMPLE, Some(([0.; 3], [20., 10., 5.])));
        preview.show(vec![id], prepared.clone());
        assert_eq!(preview.layer, 2);
        assert!(!preview.playing);
        assert!(preview.hides(id));
        assert_eq!(preview.shift, prepared.shift);
        assert_eq!(preview.toolpath, Some(prepared.toolpath));
        preview.toolpath = None;
        assert!(!preview.hides(id));
    }

    #[test]
    fn reads_layers_kinds_time_and_filament() {
        let path = parse(SAMPLE);
        assert_eq!(path.layers.len(), 2);
        assert_eq!(path.seconds, 754);
        assert_eq!(path.layers[0].len(), 3);
        assert_eq!(path.layers[0][0].kind, Kind::Skirt);
        assert_eq!(path.layers[0][2].kind, Kind::OuterWall);
        assert_eq!(path.layers[1][0].kind, Kind::Infill);
        assert_eq!(path.layers[1][0].a[2], 0.4);
        // A retract and prime in place draws nothing.
        assert_eq!(path.layers[1].len(), 2);
        assert_eq!(path.layers[1][1].kind, Kind::InnerWall);
        // Filament: 1 + 1 + 1 + 1.5 + 0.5 = 5 mm.
        assert!((path.filament_mm - 5.).abs() < 1e-9, "{}", path.filament_mm);
        // The part sits in X 100–120, skirt left out.
        let (low, high) = path.part_bounds().unwrap();
        assert_eq!((low[0], high[0]), (100., 120.));
    }

    #[test]
    fn support_and_interface_count_only_deposited_filament() {
        let path = parse(";LAYER:0\nM83\n;TYPE:SUPPORT\nG1 X5 E2\nG1 E-3\nG1 E3\n;TYPE:SUPPORT-INTERFACE\nG1 X8 E1\nM82\nG92 E0\n;TYPE:SKIN\nG1 X12 E4\n");
        assert_eq!(
            (path.part_mm, path.support_mm, path.filament_mm),
            (4., 3., 7.)
        );
        assert_eq!(path.layers[0][1].kind, Kind::Support);
    }

    #[test]
    fn filament_weight_and_time_read_right() {
        // One metre of 1.75 mm PLA (1240 kg/m³) weighs about 2.98 g.
        assert!((grams(1000., 1240.) - 2.982).abs() < 0.01);
        assert_eq!(duration(754), "13 min");
        assert_eq!(duration(4980), "1 h 23 min");
    }

    #[test]
    fn geometry_preview_builds_only_requested_overlays_and_reuses_them_when_toggled() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = OcctKernel::with_engine(engine);
            let doc = Document::from_bodies(vec![
                Body::new([0.; 3], [20., 20., 4.]).unwrap(),
                Body::new([30., 0., 10.], [20., 20., 4.]).unwrap(),
            ]);
            let ids: Vec<_> = doc.ids().collect();
            let tris = triangles(&doc, &kernel, &ids).unwrap();
            let expected_pillars = crate::orient::pillars(&tris, 400);
            let expected = crate::orient::measure(&tris).1;
            assert!(!expected_pillars.is_empty() && expected > 0.);
            let mut preview = Preview { supports: true, ..Preview::default() };
            preview.refresh_estimate(&doc, &kernel, &ids, 0.2);
            let current = preview.cache.as_ref().unwrap();
            assert_eq!(current.layer_mm, None);
            assert!(current.has_supports);
            let ready = current.result.as_ref().unwrap();
            assert!(ready.segments.is_empty());
            assert_eq!(ready.pillars, expected_pillars);
            assert_eq!(ready.support_mm3, expected);
            let support_pointer = ready.pillars.as_ptr();
            // Changing quality with supports only cannot generate unused layers.
            preview.refresh_estimate(&doc, &kernel, &ids, 0.3);
            assert_eq!(preview.cache.as_ref().unwrap().layer_mm, None);
            assert_eq!(preview.estimate().unwrap().unwrap().pillars.as_ptr(), support_pointer);
            // Enabling layers constructs just the missing overlay.
            preview.layer_lines = true;
            preview.refresh_estimate(&doc, &kernel, &ids, 0.3);
            let ready = preview.estimate().unwrap().unwrap();
            assert_eq!(ready.segments, reference_layer_lines(&tris, 0.3, 600).0);
            assert_eq!(ready.pillars.as_ptr(), support_pointer);
            let layer_pointer = ready.segments.as_ptr();
            preview.supports = false;
            preview.refresh_estimate(&doc, &kernel, &ids, 0.3);
            preview.supports = true;
            preview.refresh_estimate(&doc, &kernel, &ids, 0.3);
            assert_eq!(preview.estimate().unwrap().unwrap().segments.as_ptr(), layer_pointer);
            assert_eq!(preview.estimate().unwrap().unwrap().pillars.as_ptr(), support_pointer);
            preview.refresh_estimate(&doc, &kernel, &ids, 0.2);
            let ready = preview.estimate().unwrap().unwrap();
            assert_eq!(ready.segments, reference_layer_lines(&tris, 0.2, 600).0);
            assert_eq!(ready.pillars.as_ptr(), support_pointer);
            // A new source with layer-only mode must not build hidden pillars.
            let subset = &ids[..1];
            preview.supports = false;
            preview.refresh_estimate(&doc, &kernel, subset, 0.2);
            assert!(!preview.cache.as_ref().unwrap().has_supports);
            assert!(preview.estimate().unwrap().unwrap().pillars.is_empty());
            let layers = preview.estimate().unwrap().unwrap().segments.as_ptr();
            // Genuine toolpaths bypass estimate rebuilds completely.
            preview.show(subset.to_vec(), Prepared { toolpath: parse(SAMPLE), shift: [0.; 3] });
            preview.supports = true;
            preview.refresh_estimate(&doc, &kernel, &ids, 0.3);
            assert_eq!(preview.estimate().unwrap().unwrap().segments.as_ptr(), layers);
            assert!(!preview.cache.as_ref().unwrap().has_supports);
            assert!(preview.toolpath.is_some());
        }
    }

    #[test]
    fn estimate_cache_matches_geometry_engine_tolerance_and_layer_and_accepts_closed_stl() {
        let kernel = OcctKernel::default();
        let other = OcctKernel::with_engine(cad_plop::Engine::Plop);
        let tolerance = OcctKernel::with_tolerance(cad_occt::Tolerance { linear: 0.02, angular: 0.2 });
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [20., 20., 4.]).unwrap()]);
        let ids: Vec<_> = doc.ids().collect();
        let mut preview = Preview { supports: true, layer_lines: true, ..Preview::default() };
        preview.refresh_estimate(&doc, &kernel, &ids, 0.2);
        let segments = |p: &Preview| p.estimate().unwrap().unwrap().segments.as_ptr();
        let initial = segments(&preview);
        preview.refresh_estimate(&doc, &kernel, &ids, 0.2);
        assert_eq!(initial, segments(&preview));
        doc.resize(ids[0], [20., 20., 10.]).unwrap();
        preview.refresh_estimate(&doc, &kernel, &ids, 0.2);
        assert_ne!(initial, segments(&preview));
        assert!(preview.estimate().unwrap().unwrap().segments.iter().any(|(p, _)| p[0][2] > 8.));
        for (k, layer) in [(&other, 0.2), (&tolerance, 0.2), (&tolerance, 0.3)] {
            let previous = segments(&preview);
            preview.refresh_estimate(&doc, k, &ids, layer);
            assert_ne!(previous, segments(&preview));
        }
        let (bytes, _) = cad_io::prepare_stl(&doc, &kernel).unwrap();
        let closed = Body::imported_mesh(cad_io::read_stl(&bytes).unwrap()).unwrap();
        let closed_doc = Document::from_bodies(vec![closed]);
        let closed_ids: Vec<_> = closed_doc.ids().collect();
        let open = Body::imported_mesh([[[0., 0., 0.], [20., 0., 0.], [20., 20., 0.]]]).unwrap();
        let open_doc = Document::from_bodies(vec![open]);
        let open_ids: Vec<_> = open_doc.ids().collect();
        for k in [&kernel, &other] {
            preview.refresh_estimate(&closed_doc, k, &closed_ids, 0.2);
            let actual = preview.estimate().unwrap().unwrap();
            assert!(!actual.segments.is_empty());
            assert_eq!(actual.overhang_mm2, 0.);
            preview.refresh_estimate(&open_doc, k, &open_ids, 0.2);
            let error = preview.estimate().unwrap().err().unwrap().as_ptr();
            preview.refresh_estimate(&open_doc, k, &open_ids, 0.2);
            assert_eq!(error, preview.estimate().unwrap().err().unwrap().as_ptr());
        }
    }

    #[test]
    fn layer_active_ranges_match_full_scan_order_heights_and_flags() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = OcctKernel::with_engine(engine);
            let block = Body::new([0.; 3], [20., 15., 8.]).unwrap();
            let tilted = block.moved(&cad_model::Motion::rotation(0, 33., block.centre())).unwrap();
            let other = Body::new([30., 0., 7.], [8., 8., 3.]).unwrap();
            let mut joined = body_triangles(&kernel, &tilted);
            joined.extend(body_triangles(&kernel, &other));
            for tris in [Vec::new(), body_triangles(&kernel, &block), joined] {
                // Include exact vertex/plane coincidences, coarsely sampled
                // layer ranges, tiny caps and the no-layer result.
                for (layer, cap) in [(0.2, 600), (1., 600), (0.3, 5), (0.2, 1), (0.2, 0), (50., 600)] {
                    let expected = reference_layer_lines(&tris, layer, cap);
                    let actual = layer_lines(&tris, layer, cap);
                    assert_eq!(actual, expected, "{engine:?} at {layer} mm, cap {cap}");
                }
            }
        }
    }

    #[test]
    fn layer_lines_ring_a_block_and_overhangs_are_found() {
        let kernel = OcctKernel::default();
        let block = Body::new([0.; 3], [10., 10., 2.]).unwrap();
        let tris = body_triangles(&kernel, &block);
        let (lines, every) = layer_lines(&tris, 0.2, 600);
        assert_eq!(every, 1);
        // 9 inner layers (0.2 … 1.8), each a loop round the 4 sides.
        let heights: std::collections::BTreeSet<i64> =
            lines.iter().map(|(s, _)| (s[0][2] * 1000.).round() as i64).collect();
        assert_eq!(heights.len(), 9);
        let perimeter: f64 = lines
            .iter()
            .filter(|(s, _)| (s[0][2] - 1.).abs() < 1e-9)
            .map(|(s, _)| ((s[1][0] - s[0][0]).powi(2) + (s[1][1] - s[0][1]).powi(2)).sqrt())
            .sum();
        assert!((perimeter - 40.).abs() < 1e-6, "{perimeter}");
        // A box sitting on the bed has no overhang; one lifted off it does.
        assert_eq!(overhang_area(&tris), 0.);
        let mut lifted = tris.clone();
        lifted.extend(body_triangles(&kernel, &Body::new([20., 0., 5.], [4., 4., 1.]).unwrap()));
        assert!((overhang_area(&lifted) - 16.).abs() < 1e-6);
    }
}
