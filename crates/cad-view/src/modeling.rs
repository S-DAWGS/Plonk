use crate::camera::{self, Projection, View};
use cad_model::{Body, BodyId, Document, Feature, Point};
use cad_occt::{EdgeKind, OcctKernel, Plane};
use egui::{Color32, Pos2, Stroke};

const AXES: [&str; 3] = ["X", "Y", "Z"];

/// A hole being placed on one planar face. `uv` are the centre's world coordinates
/// along the two axes that span the face, so a top face shows X and Y.
#[derive(Clone, Copy, Debug)]
struct HolePlacement {
    id: BodyId,
    plane: Plane,
    axes: [usize; 2],
    uv: [f64; 2],
}

impl HolePlacement {
    fn new(id: BodyId, plane: Plane, point: Point) -> Self {
        let normal_axis = (0..3)
            .max_by(|&a, &b| plane.normal[a].abs().total_cmp(&plane.normal[b].abs()))
            .unwrap();
        let axes = match normal_axis {
            0 => [1, 2],
            1 => [0, 2],
            _ => [0, 1],
        };
        // 1 mm snap, like the rectangle tool. The fields allow exact values.
        let uv = axes.map(|axis| point[axis].round());
        Self {
            id,
            plane,
            axes,
            uv,
        }
    }

    /// The centre on the face plane: the two in-plane coordinates, the third solved
    /// from the plane equation.
    fn centre(&self) -> Point {
        let [a, b] = self.axes;
        let c = 3 - a - b;
        let (o, n) = (self.plane.origin, self.plane.normal);
        let mut p = [0.; 3];
        p[a] = self.uv[0];
        p[b] = self.uv[1];
        p[c] = o[c] - (n[a] * (p[a] - o[a]) + n[b] * (p[b] - o[b])) / n[c];
        p
    }

    fn feature(&self, diameter: f64) -> Feature {
        Feature::Hole {
            centre: self.centre(),
            // `0. - v` rather than `-v` so a zero component is stored as 0, not -0.
            direction: self.plane.normal.map(|v| 0. - v),
            diameter,
        }
    }
}

/// A straight topological edge of a committed body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgePick {
    id: BodyId,
    start: Point,
    end: Point,
}

impl EdgePick {
    fn length(&self) -> f64 {
        (0..3)
            .map(|i| (self.end[i] - self.start[i]).powi(2))
            .sum::<f64>()
            .sqrt()
    }
}

/// Trim floating-point noise for display only.
fn round(v: f64) -> f64 {
    (v * 1e6).round() / 1e6 + 0.
}

#[derive(Clone, Copy)]
struct Rectangle {
    base: [f64; 3],
    width: f64,
    depth: f64,
}
impl Rectangle {
    fn between(a: [f64; 2], b: [f64; 2]) -> Self {
        Self {
            base: [a[0].min(b[0]), a[1].min(b[1]), 0.],
            width: (b[0] - a[0]).abs(),
            depth: (b[1] - a[1]).abs(),
        }
    }
}

#[derive(Clone, Copy, Default)]
enum Tool {
    #[default]
    Select,
    Rectangle,
    Corner {
        start: [f64; 2],
        end: [f64; 2],
    },
    Extrude {
        profile: Rectangle,
        anchor: f32,
        height: f64,
    },
    PickFace,
    HolePick,
    Hole(HolePlacement),
    FilletPick {
        hover: Option<EdgePick>,
    },
    Fillet {
        edge: EdgePick,
        hover: Option<EdgePick>,
    },
    /// Dragging one flat outer face of a block along its outward normal.
    DragFace {
        id: BodyId,
        axis: usize,
        positive: bool,
        anchor: [f32; 2],
        /// Clip-space movement of the cursor per millimetre along the normal.
        per_mm: [f32; 2],
        offset: f64,
    },
}

pub struct Modeling {
    tool: Tool,
    error: Option<String>,
    /// Last diameter and radius entered, reused by the next hole or fillet.
    diameter: f64,
    radius: f64,
    /// Largest working radius found after a fillet failed: (failed radius, result).
    hint: Option<(u64, Option<f64>)>,
    /// Result of the last save or export, shown in the Model window.
    pub status: Option<String>,
    export: bool,
    hover_hole: Option<HolePlacement>,
    pub committed: Option<BodyId>,
}

impl Default for Modeling {
    fn default() -> Self {
        Self {
            tool: Tool::default(),
            error: None,
            diameter: 4.,
            radius: 1.,
            hint: None,
            status: None,
            export: false,
            hover_hole: None,
            committed: None,
        }
    }
}

impl Modeling {
    pub fn hole(&mut self) {
        self.status = None;
        self.hover_hole = None;
        self.tool = Tool::HolePick;
        self.error = None;
    }
    pub fn fillet(&mut self) {
        self.status = None;
        self.hover_hole = None;
        self.tool = Tool::FilletPick { hover: None };
        self.error = None;
    }
    /// True once after Export STL was pressed in the Model window.
    pub fn take_export(&mut self) -> bool {
        std::mem::take(&mut self.export)
    }

    /// The body that would replace a committed one if the current tool were applied.
    fn candidate(&self, doc: &Document) -> Option<(BodyId, Result<Body, String>)> {
        if let Tool::DragFace {
            id,
            axis,
            positive,
            offset,
            ..
        } = self.tool
        {
            let body = &doc.bodies()[doc.index_of(id)?];
            let (mut origin, mut size) = (body.origin(), body.size());
            size[axis] += offset;
            if !positive {
                origin[axis] -= offset;
            }
            let moved = body
                .reshaped(origin, size)
                .map_err(|_| "The face cannot move past the opposite face.".to_string());
            return Some((id, moved));
        }
        let (id, feature) = match self.tool {
            Tool::Hole(place) => (place.id, place.feature(self.diameter)),
            Tool::Fillet { edge, .. } => (
                edge.id,
                Feature::Fillet {
                    start: edge.start,
                    end: edge.end,
                    radius: self.radius,
                },
            ),
            _ => return None,
        };
        let body = &doc.bodies()[doc.index_of(id)?];
        Some((id, body.with_feature(feature).map_err(str::to_owned)))
    }

    /// Bodies to display: the committed ones, with a valid hole or fillet preview
    /// substituted. Nothing here touches history.
    pub fn preview(&self, doc: &Document, kernel: &OcctKernel) -> Vec<Body> {
        let mut bodies = doc.bodies().to_vec();
        if let Some((id, Ok(body))) = self.candidate(doc) {
            if kernel.evaluate(&body).is_ok() {
                bodies[doc.index_of(id).unwrap()] = body;
            }
        }
        bodies
    }

    /// Track the straight edge under the cursor while the fillet tool is active.
    #[allow(clippy::too_many_arguments)]
    pub fn hover(
        &mut self,
        pos: [f32; 2],
        view: View,
        display: &Projection,
        doc: &Document,
        kernel: &OcctKernel,
        viewport: [f32; 2],
        threshold_px: f32,
    ) {
        if matches!(self.tool, Tool::HolePick) {
            self.hover_hole = camera::pick(display, pos).and_then(|(id, face)| {
                let body = &doc.bodies()[doc.index_of(id)?];
                body.extrusion()?;
                let eval = kernel.evaluate(body);
                let plane = eval
                    .as_ref()
                    .as_ref()
                    .ok()?
                    .mesh
                    .planes
                    .get(face.0)
                    .copied()
                    .flatten()?;
                Some(HolePlacement::new(
                    id,
                    plane,
                    view.on_plane(pos, plane.origin, plane.normal)?,
                ))
            });
        }
        if let Tool::FilletPick { hover } | Tool::Fillet { hover, .. } = &mut self.tool {
            *hover = edge_under(pos, view, display, doc, kernel, viewport, threshold_px);
        }
    }
    pub fn rectangle(&mut self) {
        self.status = None;
        self.hover_hole = None;
        self.tool = Tool::Rectangle;
        self.error = None;
    }
    pub fn pull(&mut self) {
        self.status = None;
        self.hover_hole = None;
        self.tool = Tool::PickFace;
        self.error = None;
    }
    /// Leave the current tool. Never touches the document or its history.
    pub fn cancel(&mut self) {
        self.tool = Tool::Select;
        self.error = None;
        self.hint = None;
    }
    pub fn active(&self) -> bool {
        !matches!(self.tool, Tool::Select)
    }
    pub fn dragging(&self) -> bool {
        matches!(self.tool, Tool::DragFace { .. })
    }

    pub fn motion(&mut self, pos: [f32; 2], view: View) {
        match &mut self.tool {
            Tool::Corner { end, .. } => {
                if let Some(p) = view.on_xy(pos) {
                    *end = p;
                }
            }
            Tool::Extrude { anchor, height, .. } => *height = view.pull_distance(pos[1] - *anchor),
            Tool::DragFace {
                anchor,
                per_mm,
                offset,
                ..
            } => {
                let d = [pos[0] - anchor[0], pos[1] - anchor[1]];
                let along = (d[0] * per_mm[0] + d[1] * per_mm[1])
                    / (per_mm[0] * per_mm[0] + per_mm[1] * per_mm[1]);
                // 1 mm steps, like the rectangle and extrude tools.
                *offset = f64::from(along).round();
            }
            _ => {}
        }
    }

    pub fn press(
        &mut self,
        pos: [f32; 2],
        view: View,
        display: &Projection,
        doc: &mut Document,
        kernel: &OcctKernel,
    ) {
        self.error = None;
        match self.tool {
            Tool::Rectangle | Tool::Corner { .. } => {
                let Some(p) = view.on_xy(pos) else {
                    self.error = Some("Orbit above the XY plane to draw.".into());
                    return;
                };
                if let Tool::Corner { start, .. } = self.tool {
                    let profile = Rectangle::between(start, p);
                    if profile.width == 0. || profile.depth == 0. {
                        self.error = Some("Choose a corner with both width and depth.".into());
                        return;
                    }
                    self.tool = Tool::Extrude {
                        profile,
                        anchor: pos[1],
                        height: 0.,
                    };
                } else {
                    self.tool = Tool::Corner { start: p, end: p };
                }
            }
            Tool::Extrude { .. } => {
                self.motion(pos, view);
                self.commit(doc, kernel);
            }
            Tool::HolePick | Tool::Hole(_) => {
                let Some((id, face)) = camera::pick(display, pos) else {
                    self.error = Some("Click a flat face of a body.".into());
                    return;
                };
                let Some(index) = doc.index_of(id) else {
                    return;
                };
                let body = &doc.bodies()[index];
                if body.extrusion().is_none() {
                    self.error =
                        Some("Holes apply to extruded bodies. Draw one with Rectangle (R).".into());
                    return;
                }
                let evaluated = kernel.evaluate(body);
                let plane = match evaluated.as_ref() {
                    Ok(solid) => solid.mesh.planes.get(face.0).copied().flatten(),
                    Err(e) => {
                        self.error = Some(e.clone());
                        return;
                    }
                };
                let Some(plane) = plane else {
                    self.error = Some("Pick a flat face. Holes start on a planar face.".into());
                    return;
                };
                let Some(point) = view.on_plane(pos, plane.origin, plane.normal) else {
                    self.error = Some("Orbit so the face is not edge-on, then click it.".into());
                    return;
                };
                self.tool = Tool::Hole(HolePlacement::new(id, plane, point));
            }
            Tool::FilletPick { hover } | Tool::Fillet { hover, .. } => match hover {
                Some(edge) => {
                    self.hint = None;
                    self.tool = Tool::Fillet { edge, hover: None };
                }
                // With an edge already chosen, a click elsewhere keeps it.
                None if matches!(self.tool, Tool::Fillet { .. }) => {}
                None => {
                    self.error = Some("Move onto a straight edge until it highlights.".into());
                }
            },
            Tool::PickFace => {
                let Some((id, face)) = camera::pick(display, pos) else {
                    self.error = Some("Press on a flat face of a body, then drag.".into());
                    return;
                };
                let Some(index) = doc.index_of(id) else {
                    return;
                };
                let body = &doc.bodies()[index];
                let evaluated = kernel.evaluate(body);
                let plane = match evaluated.as_ref() {
                    Ok(solid) => solid.mesh.planes.get(face.0).copied().flatten(),
                    Err(e) => {
                        self.error = Some(e.clone());
                        return;
                    }
                };
                // Only the six outer faces of the block can move: an axis-aligned plane
                // lying on the block's boundary.
                let outer = plane.and_then(|plane| {
                    let axis = (0..3).find(|&a| (plane.normal[a].abs() - 1.).abs() < 1e-9)?;
                    let positive = plane.normal[axis] > 0.;
                    let boundary =
                        body.origin()[axis] + if positive { body.size()[axis] } else { 0. };
                    ((plane.origin[axis] - boundary).abs() < 1e-9)
                        .then_some((plane, axis, positive))
                });
                let Some((plane, axis, positive)) = outer else {
                    self.error = Some(
                        "Pull a flat outer face of the block. Hole and fillet faces cannot be pulled."
                            .into(),
                    );
                    return;
                };
                let at = view
                    .on_plane(pos, plane.origin, plane.normal)
                    .unwrap_or(plane.origin);
                let mut ahead = at;
                ahead[axis] += if positive { 1. } else { -1. };
                let (a, b) = (view.project(at), view.project(ahead));
                let per_mm = [b[0] - a[0], b[1] - a[1]];
                if per_mm[0].hypot(per_mm[1]) < 1e-4 {
                    self.error = Some(
                        "This face points straight at you. Orbit a little, then pull it.".into(),
                    );
                    return;
                }
                self.tool = Tool::DragFace {
                    id,
                    axis,
                    positive,
                    anchor: pos,
                    per_mm,
                    offset: 0.,
                };
            }
            _ => {}
        }
    }

    pub fn commit(&mut self, doc: &mut Document, kernel: &OcctKernel) {
        if let Some((id, candidate)) = self.candidate(doc) {
            let result = candidate.and_then(|body| {
                kernel
                    .evaluate(&body)
                    .as_ref()
                    .as_ref()
                    .map_err(Clone::clone)?;
                doc.modify(id, body).map_err(str::to_owned)
            });
            match result {
                Ok(()) => {
                    self.committed = Some(id);
                    self.cancel();
                }
                Err(error) => {
                    if self.dragging() {
                        self.tool = Tool::PickFace;
                    }
                    self.error = Some(error);
                }
            }
            return;
        }
        let (edit, candidate) = match self.tool {
            Tool::Extrude {
                profile, height, ..
            } => (
                None,
                Body::extrude_rectangle(profile.base, profile.width, profile.depth, height),
            ),
            _ => return,
        };
        let result = candidate.map_err(str::to_owned).and_then(|body| {
            kernel
                .evaluate(&body)
                .as_ref()
                .as_ref()
                .map_err(Clone::clone)?;
            if let Some(id) = edit {
                doc.resize(id, body.size())?;
            } else {
                doc.add(body);
            }
            Ok(())
        });
        match result {
            Ok(()) => {
                self.committed = doc.ids().last();
                self.cancel();
            }
            Err(error) => {
                if edit.is_some() {
                    self.tool = Tool::PickFace;
                }
                self.error = Some(error);
            }
        }
    }

    pub fn overlay(&mut self, ctx: &egui::Context, doc: &Document, bounds: egui::Rect, view: View) {
        let screen = |p| {
            let [x, y, _] = view.project(p);
            Pos2::new(
                bounds.center().x + x * bounds.width() * 0.5,
                bounds.center().y - y * bounds.height() * 0.5,
            )
        };
        let painter = ctx
            .layer_painter(egui::LayerId::background())
            .with_clip_rect(bounds);
        if doc.bodies().is_empty() || matches!(self.tool, Tool::Rectangle | Tool::Corner { .. }) {
            for step in -10..=10 {
                let s = f64::from(step) * 5.;
                let stroke = Stroke::new(1., Color32::from_gray(if step == 0 { 108 } else { 51 }));
                painter.line_segment([screen([s, -50., 0.]), screen([s, 50., 0.])], stroke);
                painter.line_segment([screen([-50., s, 0.]), screen([50., s, 0.])], stroke);
            }
        }
        let preview = match self.tool {
            Tool::Corner { start, end } => Some((Rectangle::between(start, end), 0.)),
            Tool::Extrude {
                profile, height, ..
            } => Some((profile, height)),
            _ => None,
        };
        if let Some((rect, height)) = preview {
            let [x, y, z] = rect.base;
            let corners = [
                [x, y],
                [x + rect.width, y],
                [x + rect.width, y + rect.depth],
                [x, y + rect.depth],
            ];
            let bottom = corners.map(|[x, y]| screen([x, y, z]));
            let top = corners.map(|[x, y]| screen([x, y, z + height]));
            let stroke = Stroke::new(2., Color32::from_rgb(114, 223, 202));
            painter.add(egui::Shape::convex_polygon(
                top.to_vec(),
                Color32::from_rgba_unmultiplied(82, 204, 180, 48),
                stroke,
            ));
            for i in 0..4 {
                painter.line_segment([bottom[i], bottom[(i + 1) % 4]], stroke);
                painter.line_segment([bottom[i], top[i]], stroke);
            }
        }
        if let (Tool::DragFace { .. }, Some((_, Ok(body)))) = (&self.tool, self.candidate(doc)) {
            let ([x, y, z], [w, d, h]) = (body.origin(), body.size());
            let corner = |i: usize| {
                screen([
                    x + w * (i & 1) as f64,
                    y + d * ((i >> 1) & 1) as f64,
                    z + h * ((i >> 2) & 1) as f64,
                ])
            };
            let stroke = Stroke::new(2., Color32::from_rgb(114, 223, 202));
            for i in 0..8usize {
                for bit in [1, 2, 4] {
                    if i & bit == 0 {
                        painter.line_segment([corner(i), corner(i | bit)], stroke);
                    }
                }
            }
        }
        let hole_ring = |place: &HolePlacement, diameter: f64| -> Vec<Pos2> {
            let [a, b] = place.axes;
            let centre = place.centre();
            (0..=48)
                .map(|k| {
                    let t = std::f64::consts::TAU * f64::from(k) / 48.;
                    let mut p = centre;
                    p[a] += 0.5 * diameter * t.cos();
                    p[b] += 0.5 * diameter * t.sin();
                    // Stay on the face plane when it is not axis-aligned.
                    let c = 3 - a - b;
                    let (o, n) = (place.plane.origin, place.plane.normal);
                    p[c] = o[c] - (n[a] * (p[a] - o[a]) + n[b] * (p[b] - o[b])) / n[c];
                    screen(p)
                })
                .collect()
        };
        let accent = Stroke::new(2.5, Color32::from_rgb(255, 176, 64));
        match &self.tool {
            Tool::Hole(place) => {
                painter.add(egui::Shape::line(hole_ring(place, self.diameter), accent));
                let c = screen(place.centre());
                painter.line_segment([c - egui::vec2(6., 0.), c + egui::vec2(6., 0.)], accent);
                painter.line_segment([c - egui::vec2(0., 6.), c + egui::vec2(0., 6.)], accent);
            }
            Tool::FilletPick { hover } | Tool::Fillet { hover, .. } => {
                if let Tool::Fillet { edge, .. } = &self.tool {
                    painter.line_segment(
                        [screen(edge.start), screen(edge.end)],
                        Stroke::new(5., Color32::from_rgb(255, 120, 40)),
                    );
                }
                if let Some(edge) = hover {
                    painter.line_segment([screen(edge.start), screen(edge.end)], accent);
                }
            }
            _ => {}
        }
        if let (Some(text), Some(cursor)) = (
            self.readout(doc),
            ctx.pointer_hover_pos().filter(|p| bounds.contains(*p)),
        ) {
            let galley = painter.layout_no_wrap(text, egui::FontId::monospace(13.), Color32::WHITE);
            let size = galley.size() + egui::vec2(16., 10.);
            let x = if cursor.x + 16. + size.x <= bounds.right() {
                cursor.x + 16.
            } else {
                cursor.x - 16. - size.x
            };
            let y = if cursor.y + 16. + size.y <= bounds.bottom() {
                cursor.y + 16.
            } else {
                cursor.y - 16. - size.y
            };
            let pos = egui::pos2(x.max(bounds.left()), y.max(bounds.top()));
            let rect = egui::Rect::from_min_size(pos, size);
            painter.rect(
                rect,
                4.,
                Color32::from_rgb(25, 34, 43),
                Stroke::new(1., Color32::from_rgb(106, 175, 169)),
            );
            painter.galley(pos + egui::vec2(8., 5.), galley, Color32::WHITE);
        }
    }

    fn readout(&self, doc: &Document) -> Option<String> {
        let hole = |p: HolePlacement| {
            format!(
                "{} {}, {} {} mm · Ø{} mm",
                AXES[p.axes[0]],
                round(p.uv[0]),
                AXES[p.axes[1]],
                round(p.uv[1]),
                round(self.diameter)
            )
        };
        match self.tool {
            Tool::Corner { start, end } => {
                let r = Rectangle::between(start, end);
                Some(format!("{} × {} mm", round(r.width), round(r.depth)))
            }
            Tool::Extrude { height, .. } => Some(format!("Height {} mm", round(height))),
            Tool::DragFace {
                id,
                axis,
                positive,
                offset,
                ..
            } => Some(format!(
                "{}{} {} mm → {} {} mm",
                if positive { "+" } else { "−" },
                AXES[axis],
                round(offset),
                ["Width", "Depth", "Height"][axis],
                round(doc.bodies()[doc.index_of(id)?].size()[axis] + offset)
            )),
            Tool::HolePick => self.hover_hole.map(hole),
            Tool::Hole(place) => Some(hole(place)),
            Tool::FilletPick { hover: Some(_) } | Tool::Fillet { .. } => {
                Some(format!("R {} mm", round(self.radius)))
            }
            _ => None,
        }
    }

    fn hint_text(&self) -> &'static str {
        match self.tool {
            Tool::Select => "Click to select  ·  Drag to orbit  ·  Scroll to zoom",
            Tool::Rectangle => "Click the first corner on XY  ·  1 mm snap",
            Tool::Corner { .. } => "Click the opposite corner  ·  Esc to cancel",
            Tool::Extrude { .. } => "Move vertically and click to extrude, or enter dimensions",
            Tool::PickFace => "Drag a flat outer face along its normal",
            Tool::DragFace { .. } => "Release to apply  ·  Esc to cancel",
            Tool::HolePick => "Click a planar face to place a through-hole",
            Tool::Hole(_) => "Click to reposition, or enter the centre  ·  Enter to drill",
            Tool::FilletPick { .. } => "Click a highlighted straight edge",
            Tool::Fillet { .. } => "Adjust the radius  ·  Enter to apply",
        }
    }

    pub fn toolbar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("tools").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("casCADe");
                ui.separator();
                let active = match self.tool {
                    Tool::Select => 0,
                    Tool::Rectangle | Tool::Corner { .. } | Tool::Extrude { .. } => 1,
                    Tool::PickFace | Tool::DragFace { .. } => 2,
                    Tool::HolePick | Tool::Hole(_) => 3,
                    _ => 4,
                };
                for (index, label) in ["Select", "Rectangle  R", "Pull  P", "Hole  H", "Fillet  L"]
                    .iter()
                    .enumerate()
                {
                    if ui.selectable_label(active == index, *label).clicked() {
                        match index {
                            0 => self.cancel(),
                            1 => self.rectangle(),
                            2 => self.pull(),
                            3 => self.hole(),
                            _ => self.fillet(),
                        }
                    }
                }
                ui.separator();
                if ui.button("Export STL  E").clicked() {
                    self.export = true;
                }
            });
        });
    }

    pub fn status_bar(&self, ctx: &egui::Context, preview_error: Option<&str>) {
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            let error = self.error.as_deref().or(preview_error);
            let message = error.or(self.status.as_deref()).unwrap_or(self.hint_text());
            let colour = if error.is_some() {
                Color32::LIGHT_RED
            } else {
                ui.visuals().text_color()
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(message.lines().next().unwrap_or("")).color(colour),
                )
                .truncate(true),
            )
            .on_hover_text(message);
        });
    }

    pub fn controls(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &OcctKernel,
    ) -> Option<String> {
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let mut numeric = |name: &str, value: &mut f64, positive: bool| {
            ui.horizontal(|ui| {
                ui.label(name);
                let mut field = egui::DragValue::new(value).speed(0.1).suffix(" mm");
                if positive {
                    field = field.clamp_range(0.001..=f64::MAX);
                }
                ui.add(field);
            });
        };
        match &mut self.tool {
            Tool::Extrude {
                profile, height, ..
            } => {
                numeric("Width", &mut profile.width, true);
                numeric("Depth", &mut profile.depth, true);
                numeric("Height", height, false);
                if ui.button("Extrude").clicked() || enter {
                    self.commit(doc, kernel);
                }
            }
            Tool::Hole(p) => {
                for k in 0..2 {
                    numeric(AXES[p.axes[k]], &mut p.uv[k], false);
                }
                numeric("Diameter", &mut self.diameter, true);
            }
            Tool::Fillet { edge, .. } => {
                numeric("Radius", &mut self.radius, true);
                ui.label(format!("Edge length {} mm", round(edge.length())));
            }
            Tool::Corner { .. } | Tool::Rectangle => {
                ui.label("Sketch plane   XY");
                ui.label("Grid snap   1 mm");
            }
            _ => {}
        }
        let mut error = None;
        if let Some((id, candidate)) = self.candidate(doc) {
            match candidate.and_then(|body| {
                kernel
                    .evaluate(&body)
                    .as_ref()
                    .as_ref()
                    .map(|e| e.facts.volume)
                    .map_err(Clone::clone)
            }) {
                Ok(volume) => {
                    ui.label(format!("Preview {volume:.3} mm³"));
                    if !self.dragging() && (ui.button("Apply").clicked() || enter) {
                        self.commit(doc, kernel);
                    }
                }
                Err(e) => {
                    error = Some(e);
                    if let Tool::Fillet { edge, .. } = self.tool {
                        let key = self.radius.to_bits();
                        if self.hint.is_none_or(|(k, _)| k != key) {
                            self.hint = Some((
                                key,
                                kernel.largest_fillet(
                                    &doc.bodies()[doc.index_of(id).unwrap()],
                                    edge.start,
                                    edge.end,
                                    self.radius,
                                ),
                            ));
                        }
                        match self.hint {
                            Some((_, Some(r))) => ui.add(
                                egui::Label::new(format!(
                                    "Largest that works: {} mm",
                                    (r * 100.).floor() / 100.
                                ))
                                .wrap(true),
                            ),
                            _ => {
                                ui.add(egui::Label::new("No radius works on this edge").wrap(true))
                            }
                        };
                    }
                }
            }
        }
        if self.active() && ui.button("Cancel   Esc").clicked() {
            self.cancel();
        }
        error
    }
}

/// The straight OCCT edge nearest the cursor, within `threshold_px` on screen and not
/// hidden behind the face under the cursor. Edges come from the B-rep topology, so
/// mesh triangle diagonals are never candidates.
pub fn edge_under(
    pos: [f32; 2],
    view: View,
    display: &Projection,
    doc: &Document,
    kernel: &OcctKernel,
    viewport: [f32; 2],
    threshold_px: f32,
) -> Option<EdgePick> {
    let surface = camera::pick_with_depth(display, pos).map(|(_, depth)| depth);
    let px = |p: [f32; 3]| [p[0] * viewport[0] * 0.5, p[1] * viewport[1] * 0.5];
    let cursor = px([pos[0], pos[1], 0.]);
    let mut best: Option<(f32, f32, EdgePick)> = None;
    for (id, body) in doc.ids().zip(doc.bodies()) {
        let evaluated = kernel.evaluate(body);
        let Ok(solid) = evaluated.as_ref() else {
            continue;
        };
        for edge in &solid.edges {
            if edge.kind != EdgeKind::Line {
                continue;
            }
            let (start, end) = (edge.points[0], edge.points[edge.points.len() - 1]);
            let (a, b) = (view.project(start), view.project(end));
            let (pa, pb) = (px(a), px(b));
            let d = [pb[0] - pa[0], pb[1] - pa[1]];
            let length2 = d[0] * d[0] + d[1] * d[1];
            let t = if length2 > 0. {
                (((cursor[0] - pa[0]) * d[0] + (cursor[1] - pa[1]) * d[1]) / length2).clamp(0., 1.)
            } else {
                0.
            };
            let near = [pa[0] + d[0] * t - cursor[0], pa[1] + d[1] * t - cursor[1]];
            let distance = near[0].hypot(near[1]);
            let depth = a[2] + (b[2] - a[2]) * t;
            // An edge deeper than the face under the cursor is hidden behind it.
            if distance > threshold_px || surface.is_some_and(|front| depth > front + 0.01) {
                continue;
            }
            let better = best.is_none_or(|(bd, bz, _)| {
                distance < bd - 0.5 || (distance <= bd + 0.5 && depth < bz)
            });
            if better {
                best = Some((distance, depth, EdgePick { id, start, end }));
            }
        }
    }
    best.map(|(_, _, edge)| edge)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{project_bodies, Camera};

    fn cursor(view: View, p: [f64; 3]) -> [f32; 2] {
        let [x, y, _] = view.project(p);
        [x, y]
    }

    #[test]
    fn draw_pull_drag_and_reopen() {
        let mut doc = Document::default();
        let kernel = OcctKernel::default();
        let mut model = Modeling::default();
        let camera = Camera::default();
        let view = View::new(doc.bodies(), &camera, 1.5);
        let blank = Projection::default();
        model.rectangle();
        for p in [[0., 0., 0.], [20., 10., 0.]] {
            let hit = cursor(view, p);
            model.motion(hit, view);
            model.press(hit, view, &blank, &mut doc, &kernel);
        }
        assert!(doc.bodies().is_empty());
        let end = cursor(view, [20., 10., 8.]);
        model.motion(end, view);
        assert_eq!(model.readout(&doc).as_deref(), Some("Height 8 mm"));
        assert!(doc.bodies().is_empty());
        model.press(end, view, &blank, &mut doc, &kernel);
        let id = doc.id_at(0).unwrap();
        let check = |doc: &Document, h: f64| {
            let body = &doc.bodies()[doc.index_of(id).unwrap()];
            assert_eq!(body.extrusion(), Some(([0.; 3], h)));
            let exact = kernel.evaluate(body);
            let solid = exact.as_ref().as_ref().unwrap();
            assert!(solid.mesh.manifold && solid.facts.valid);
            assert_eq!((solid.facts.solids, solid.facts.planar_faces), (1, 6));
            assert!((solid.facts.volume - h * 200.).abs() < 1e-6);
            println!("height {h} mm, OCCT volume {:.12} mm³", solid.facts.volume);
        };
        check(&doc, 8.);
        let view = View::new(doc.bodies(), &camera, 1.5);
        let displayed = project_bodies(doc.ids().zip(doc.bodies()), &kernel, view, None);
        model.pull();
        model.press(
            cursor(view, [10., 5., 8.]),
            view,
            &displayed,
            &mut doc,
            &kernel,
        );
        assert!(model.dragging());
        model.motion(cursor(view, [10., 5., 12.]), view);
        assert_eq!(
            model.readout(&doc).as_deref(),
            Some("+Z 4 mm → Height 12 mm")
        );
        check(&doc, 8.);
        model.commit(&mut doc, &kernel);
        check(&doc, 12.);
        assert!(doc.undo());
        check(&doc, 8.);
        assert!(doc.undo());
        assert!(doc.bodies().is_empty());
        assert!(doc.redo() && doc.redo());
        check(&doc, 12.);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let decoded = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(decoded.bodies(), doc.bodies());
        assert_eq!(kernel.booleans(), 0);
    }

    #[test]
    fn cancel_incomplete_profile_and_extrude_downwards() {
        let mut doc = Document::default();
        let view = View::new(&[], &Camera::default(), 1.);
        let kernel = OcctKernel::default();
        let blank = Projection::default();
        let mut model = Modeling::default();
        model.rectangle();
        model.press(cursor(view, [3., 2., 0.]), view, &blank, &mut doc, &kernel);
        model.commit(&mut doc, &kernel);
        model.press(cursor(view, [3., 9., 0.]), view, &blank, &mut doc, &kernel);
        assert!(model.error.is_some());
        model.cancel();
        assert!(!doc.undo());
        for cancel in [true, false] {
            model.rectangle();
            for p in [[23., 12., 0.], [3., 2., 0.]] {
                model.press(cursor(view, p), view, &blank, &mut doc, &kernel);
            }
            model.commit(&mut doc, &kernel);
            assert!(model.error.is_some());
            assert!(doc.bodies().is_empty());
            model.motion(cursor(view, [3., 2., -8.]), view);
            if cancel {
                model.cancel();
                assert!(!doc.undo());
            } else {
                model.commit(&mut doc, &kernel);
            }
        }
        let body = &doc.bodies()[0];
        assert_eq!(body.origin(), [3., 2., -8.]);
        assert_eq!(body.extrusion(), Some(([3., 2., 0.], -8.)));
        let exact = kernel.evaluate(body);
        assert!((exact.as_ref().as_ref().unwrap().facts.volume - 1600.).abs() < 1e-6);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        assert_eq!(
            cad_io::decode(std::str::from_utf8(&bytes).unwrap())
                .unwrap()
                .bodies(),
            doc.bodies()
        );
    }

    const PI: f64 = std::f64::consts::PI;

    fn volume(doc: &Document, kernel: &OcctKernel) -> f64 {
        let evaluated = kernel.evaluate(&doc.bodies()[0]);
        let solid = evaluated.as_ref().as_ref().unwrap();
        assert!(solid.facts.valid && solid.facts.solids == 1 && solid.mesh.manifold);
        solid.facts.volume
    }

    fn display(doc: &Document, kernel: &OcctKernel, view: View) -> Projection {
        project_bodies(doc.ids().zip(doc.bodies()), kernel, view, None)
    }

    /// Draw 20 x 10 mm on XY and extrude 8 mm through the normal tool path.
    fn extruded_block(kernel: &OcctKernel) -> Document {
        let mut doc = Document::default();
        let mut model = Modeling::default();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let blank = Projection::default();
        model.rectangle();
        for p in [[0., 0., 0.], [20., 10., 0.], [20., 10., 8.]] {
            let at = cursor(view, p);
            model.motion(at, view);
            model.press(at, view, &blank, &mut doc, kernel);
        }
        doc
    }

    const VIEWPORT: [f32; 2] = [1500., 1000.];

    /// The acceptance part: block, top hole, rounded vertical edge, history, reopen, STL.
    #[test]
    fn mounting_block_hole_fillet_history_and_stl() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let block = 1600.;
        let drilled = 1600. - 32. * PI;
        let rounded = drilled - 8. * (1. - PI / 4.);
        let measure = |doc: &Document, want: f64, label: &str| {
            let got = volume(doc, &kernel);
            println!(
                "{label}: kernel volume {got:.12} mm³, error {:+e}",
                got - want
            );
            assert!((got - want).abs() <= 1e-6, "{label}: {got} vs {want}");
        };
        measure(&doc, block, "extruded");

        // Hole: click the top face near its middle; the centre snaps to X 10, Y 5.
        let camera = Camera::default();
        let view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        model.press(
            cursor(view, [10.2, 4.9, 8.]),
            view,
            &shown,
            &mut doc,
            &kernel,
        );
        let Tool::Hole(place) = model.tool else {
            panic!("no hole placement: {:?}", model.error)
        };
        assert_eq!((place.axes, place.uv), ([0, 1], [10., 5.]));
        assert_eq!(place.plane.normal, [0., 0., 1.]);
        assert_eq!(place.centre(), [10., 5., 8.]);
        assert_eq!(model.readout(&doc).as_deref(), Some("X 10, Y 5 mm · Ø4 mm"));
        assert_eq!(model.diameter, 4.);
        // The preview evaluates the cut without adding history.
        let preview = model.preview(&doc, &kernel);
        let shown_volume = kernel
            .evaluate(&preview[0])
            .as_ref()
            .as_ref()
            .unwrap()
            .facts
            .volume;
        assert!((shown_volume - drilled).abs() <= 1e-6);
        assert_eq!(doc.history_depth(), 1);
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert_eq!(doc.history_depth(), 2);
        measure(&doc, drilled, "drilled");

        // Fillet: hover the vertical corner edge nearest the viewer and click it.
        let view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(&doc, &kernel, view);
        let corner = [[0., 0.], [20., 0.], [20., 10.], [0., 10.]]
            .into_iter()
            .min_by(|a, b| {
                let depth = |c: &[f64; 2]| view.project([c[0], c[1], 4.])[2];
                depth(a).total_cmp(&depth(b))
            })
            .unwrap();
        let mid = cursor(view, [corner[0], corner[1], 4.]);
        model.fillet();
        model.hover(mid, view, &shown, &doc, &kernel, VIEWPORT, 10.);
        let Tool::FilletPick { hover: Some(edge) } = model.tool else {
            panic!("no edge under the cursor")
        };
        let mut ends = [edge.start, edge.end];
        ends.sort_by(|a, b| a[2].total_cmp(&b[2]));
        assert_eq!(
            ends,
            [[corner[0], corner[1], 0.], [corner[0], corner[1], 8.]]
        );
        model.press(mid, view, &shown, &mut doc, &kernel);
        assert!(matches!(model.tool, Tool::Fillet { .. }));
        assert_eq!(model.radius, 1.);
        assert_eq!(model.readout(&doc).as_deref(), Some("R 1 mm"));
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
        measure(&doc, rounded, "drilled and filleted");

        // Undo the fillet, undo the hole, then redo both.
        assert!(doc.undo());
        measure(&doc, drilled, "undo fillet");
        assert!(doc.undo());
        measure(&doc, block, "undo hole");
        assert!(doc.redo());
        measure(&doc, drilled, "redo hole");
        assert!(doc.redo());
        measure(&doc, rounded, "redo fillet");

        // Save and reopen.
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        println!("{text}");
        assert!(text.starts_with("cadscene 5 mm\n"));
        let reopened = cad_io::decode(&text).unwrap();
        assert_eq!(reopened.bodies(), doc.bodies());
        measure(&reopened, rounded, "reopened");

        // Export STL, then re-read the file bytes and measure them.
        let mut stl = Vec::new();
        let count = cad_io::write_stl(&reopened, &kernel, &mut stl).unwrap();
        let check = cad_io::check_stl(&cad_io::read_stl(&stl).unwrap());
        println!(
            "STL {count} triangles: {check:?}, mesh error {:+.6} mm³",
            check.volume - rounded
        );
        assert_eq!(check.triangles as u32, count);
        assert!(check.closed && check.oriented);
        let bounds = [check.low, check.high].concat();
        for (got, want) in bounds.iter().zip([0., 0., 0., 20., 10., 8.]) {
            assert!(
                (f64::from(*got) - want).abs() <= 1e-6,
                "STL bounds {bounds:?}"
            );
        }
        // Chords sit inside the bore and fillet arcs, so the mesh volume is close but not exact.
        assert!((check.volume - rounded).abs() < 0.05);
        // Repeated redraws and picks reused the cached solids.
        assert_eq!((kernel.booleans(), kernel.fillets()), (1, 1));
    }

    #[test]
    fn side_face_hole_uses_the_face_normal() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        // Look at the +X face.
        let camera = Camera {
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: 0.2,
            zoom: 1.,
        };
        let view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        model.press(
            cursor(view, [20., 5.2, 3.9]),
            view,
            &shown,
            &mut doc,
            &kernel,
        );
        let Tool::Hole(place) = model.tool else {
            panic!("no placement: {:?}", model.error)
        };
        assert_eq!(place.plane.normal, [1., 0., 0.]);
        assert_eq!((place.axes, place.uv), ([1, 2], [5., 4.]));
        model.commit(&mut doc, &kernel);
        let got = volume(&doc, &kernel);
        println!("side hole volume {got:.12}");
        assert!((got - (1600. - 80. * PI)).abs() <= 1e-6);
        assert_eq!(
            doc.bodies()[0].features(),
            &[Feature::Hole {
                centre: [20., 5., 4.],
                direction: [-1., 0., 0.],
                diameter: 4.
            }]
        );
    }

    #[test]
    fn escape_cancels_previews_and_diagonals_are_never_edges() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        // Top-face points on both diagonals, away from every real edge.
        model.fillet();
        for p in [[5., 2.5, 8.], [15., 7.5, 8.], [5., 7.5, 8.], [10., 5., 8.]] {
            model.hover(cursor(view, p), view, &shown, &doc, &kernel, VIEWPORT, 10.);
            assert!(
                matches!(model.tool, Tool::FilletPick { hover: None }),
                "{p:?}"
            );
        }
        // The real top front edge is selectable along its length.
        model.hover(
            cursor(view, [10., 0., 8.]),
            view,
            &shown,
            &doc,
            &kernel,
            VIEWPORT,
            10.,
        );
        assert!(matches!(model.tool, Tool::FilletPick { hover: Some(_) }));
        // An impossible radius previews an error and the committed body stays usable.
        model.press(cursor(view, [10., 0., 8.]), view, &shown, &mut doc, &kernel);
        model.radius = 9.;
        let (_, candidate) = model.candidate(&doc).unwrap();
        let error = kernel
            .evaluate(&candidate.unwrap())
            .as_ref()
            .as_ref()
            .err()
            .cloned();
        println!("{error:?}");
        assert!(error.unwrap().contains("Fillet 9 mm"));
        model.commit(&mut doc, &kernel);
        assert!(model.error.as_deref().unwrap().contains("Fillet 9 mm"));
        assert_eq!(model.preview(&doc, &kernel), doc.bodies());
        assert_eq!(doc.history_depth(), 1);
        assert!((volume(&doc, &kernel) - 1600.).abs() <= 1e-6);
        // Escape on a hole preview leaves no history either.
        model.cancel();
        model.hole();
        model.press(cursor(view, [10., 5., 8.]), view, &shown, &mut doc, &kernel);
        assert!(matches!(model.tool, Tool::Hole(_)));
        model.cancel();
        assert!(!model.active());
        assert_eq!(doc.history_depth(), 1);
        assert!(doc.bodies()[0].features().is_empty());
    }

    /// Press on a face point and drag the cursor to where that point should go.
    fn pull_face(
        doc: &mut Document,
        kernel: &OcctKernel,
        camera: &Camera,
        from: Point,
        to: Point,
    ) -> Modeling {
        let view = View::new(doc.bodies(), camera, 1.5);
        let shown = display(doc, kernel, view);
        let mut model = Modeling::default();
        model.pull();
        model.press(cursor(view, from), view, &shown, doc, kernel);
        assert!(model.dragging(), "{:?}", model.error);
        model.motion(cursor(view, to), view);
        model.commit(doc, kernel);
        model
    }

    #[test]
    fn pull_side_and_bottom_faces_keep_features() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let id = doc.id_at(0).unwrap();
        let camera = Camera::default();
        // +X face out by 2 mm: width 22, origin unchanged.
        pull_face(&mut doc, &kernel, &camera, [20., 5., 4.], [22., 5., 4.]);
        assert_eq!(
            (doc.bodies()[0].origin(), doc.bodies()[0].size()),
            ([0.; 3], [22., 10., 8.])
        );
        assert!((volume(&doc, &kernel) - 1760.).abs() <= 1e-6);
        // -Y face (front) out by 3 mm: the block grows towards -Y.
        pull_face(&mut doc, &kernel, &camera, [10., 0., 4.], [10., -3., 4.]);
        assert_eq!(
            (doc.bodies()[0].origin(), doc.bodies()[0].size()),
            ([0., -3., 0.], [22., 13., 8.])
        );
        // Drill the top, then pull the bottom face down 2 mm: still a through-hole.
        let model_view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(&doc, &kernel, model_view);
        let mut model = Modeling::default();
        model.hole();
        model.press(
            cursor(model_view, [10., 4., 8.]),
            model_view,
            &shown,
            &mut doc,
            &kernel,
        );
        model.commit(&mut doc, &kernel);
        let below = Camera {
            yaw: -0.65,
            pitch: -0.52,
            zoom: 1.,
        };
        pull_face(&mut doc, &kernel, &below, [15., 2., 0.], [15., 2., -2.]);
        let body = &doc.bodies()[doc.index_of(id).unwrap()];
        assert_eq!(
            (body.origin(), body.size()),
            ([0., -3., -2.], [22., 13., 10.])
        );
        assert_eq!(body.features().len(), 1);
        let want = 22. * 13. * 10. - std::f64::consts::PI * 4. * 10.;
        assert!(
            (volume(&doc, &kernel) - want).abs() <= 1e-6,
            "{}",
            volume(&doc, &kernel)
        );
        // Each pull is one undo step.
        assert_eq!(doc.history_depth(), 5);
        assert!(doc.undo());
        assert_eq!(doc.bodies()[0].size(), [22., 13., 8.]);
    }

    #[test]
    fn hole_faces_cannot_be_pulled() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        model.press(cursor(view, [10., 5., 8.]), view, &shown, &mut doc, &kernel);
        model.commit(&mut doc, &kernel);
        // Look straight down the bore and press on its wall.
        let top = Camera {
            yaw: 0.,
            pitch: 1.2,
            zoom: 1.,
        };
        let view = View::new(doc.bodies(), &top, 1.5);
        let shown = display(&doc, &kernel, view);
        model.pull();
        model.press(
            cursor(view, [10., 6.9, 6.]),
            view,
            &shown,
            &mut doc,
            &kernel,
        );
        assert!(!model.dragging());
        assert!(
            model.error.as_deref().unwrap_or("").contains("outer face"),
            "{:?}",
            model.error
        );
        model.cancel();
        assert_eq!(doc.history_depth(), 2);
    }

    #[test]
    fn pulled_faces_carry_the_fillet_and_hole_with_them() {
        let kernel = OcctKernel::default();
        let text = "cadscene 5 mm\nextrude-rect 0 0 0 20 10 8\nhole 10 5 8 0 0 -1 4\nfillet 20 0 0 20 0 8 1\n";
        let mut doc = cad_io::decode(text).unwrap();
        let camera = Camera::default();
        // +X face out 4 mm: the filleted corner edge moves to X 24.
        let model = pull_face(&mut doc, &kernel, &camera, [20., 6., 3.], [24., 6., 3.]);
        assert!(model.error.is_none(), "{:?}", model.error);
        let pi = std::f64::consts::PI;
        let want = 24. * 10. * 8. - 32. * pi - 8. * (1. - pi / 4.);
        assert!((volume(&doc, &kernel) - want).abs() <= 1e-6);
        // Top face up 2 mm: the vertical fillet edge grows, the hole stays through.
        let model = pull_face(&mut doc, &kernel, &camera, [4., 5., 8.], [4., 5., 10.]);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert_eq!(
            doc.bodies()[0].features(),
            &[
                Feature::Hole {
                    centre: [10., 5., 10.],
                    direction: [0., 0., -1.],
                    diameter: 4.
                },
                Feature::Fillet {
                    start: [24., 0., 0.],
                    end: [24., 0., 10.],
                    radius: 1.
                },
            ]
        );
        let want = 24. * 10. * 10. - 40. * pi - 10. * (1. - pi / 4.);
        assert!((volume(&doc, &kernel) - want).abs() <= 1e-6);
        assert!(doc.undo() && doc.undo());
        assert_eq!(
            doc.bodies()[0].features()[1],
            Feature::Fillet {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                radius: 1.
            }
        );
    }
}
