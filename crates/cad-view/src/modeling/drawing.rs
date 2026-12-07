//! What a tool draws over the viewport: previews, measurements, snap markers,
//! the gizmo and the readout next to the pointer.
use super::*;

impl Modeling {
    /// The measured segment with its length, dashed X, Y and Z legs, and the point
    /// under the cursor.
    pub(super) fn measure_overlay(&self, painter: &egui::Painter, screen: &dyn Fn(Point) -> Pos2) {
        let Tool::Measure { first, second } = self.tool else {
            return;
        };
        let accent = Color32::from_rgb(255, 214, 92);
        let diamond = |at: Pos2, fill: Color32| {
            let d = 5.;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    at + egui::vec2(0., -d),
                    at + egui::vec2(d, 0.),
                    at + egui::vec2(0., d),
                    at + egui::vec2(-d, 0.),
                ],
                fill,
                Stroke::new(1.5, accent),
            ));
        };
        let end = second.or(first.and(self.measure_hover.map(|(p, _)| p)));
        if let (Some(a), Some(b)) = (first, end) {
            let mut at = a;
            for (axis, colour) in AXIS_COLOURS.iter().enumerate() {
                let mut next = at;
                next[axis] = b[axis];
                if (next[axis] - at[axis]).abs() > 1e-9 {
                    painter.extend(egui::Shape::dashed_line(
                        &[screen(at), screen(next)],
                        Stroke::new(1.3, *colour),
                        5.,
                        4.,
                    ));
                }
                at = next;
            }
            let (pa, pb) = (screen(a), screen(b));
            painter.line_segment([pa, pb], Stroke::new(2.5, accent));
            diamond(pa, accent);
            diamond(pb, accent);
            let galley = painter.layout_no_wrap(
                format!("{} mm", millimetres(distance(a, b))),
                egui::FontId::proportional(13.),
                Color32::from_rgb(20, 22, 26),
            );
            let mid = pa + (pb - pa) * 0.5 + egui::vec2(10., -10.);
            let rect = egui::Rect::from_min_size(mid, galley.size()).expand(4.);
            painter.rect_filled(rect, 4., accent);
            painter.galley(mid, galley, Color32::from_rgb(20, 22, 26));
        } else if let Some(a) = first {
            diamond(screen(a), accent);
        }
        if let Some((p, kind)) = self.measure_hover {
            let at = screen(p);
            diamond(at, Color32::TRANSPARENT);
            if let Some(kind) = kind {
                painter.text(
                    at + egui::vec2(9., -9.),
                    egui::Align2::LEFT_BOTTOM,
                    kind.label(),
                    egui::FontId::proportional(11.),
                    accent,
                );
            }
        }
    }

    pub fn overlay(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        bounds: egui::Rect,
        view: View,
        timeline_visible: bool,
    ) {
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
        // The ground grid is drawn in 3D by the renderer, behind the solids.
        let mut gizmo_bounds = bounds;
        if timeline_visible {
            gizmo_bounds.max.y -= 49.;
        }
        self.gizmo(&painter, gizmo_bounds, view);
        // Closed sketch shapes get a light fill: they can become solids.
        crate::sketch_solid::paint_fills(&painter, &screen, &doc.visible_curves());
        // A picked shape that isn't closed shows its gap in red.
        if let Some((p, q, _)) = self
            .selected_curve
            .and_then(|i| crate::sketch_solid::open_gap(doc.curves(), i))
        {
            let red = Color32::from_rgb(240, 90, 80);
            let (p, q) = (screen(p), screen(q));
            painter.line_segment([p, q], Stroke::new(2., red));
            for end in [p, q] {
                painter.circle_stroke(end, 6., Stroke::new(2., red));
            }
        }
        self.edit_overlay(&painter, &screen, doc, bounds);
        super::dimensions::paint(&painter, &screen, &self.dimensions(doc));
        if let Some(tool) = &self.shape_tool {
            tool.overlay(doc, &painter, &screen);
        }
        let placing = self.placing();
        self.sketch_preview(&painter, &screen);
        if let Some(curve) = self.paired_curve.and_then(|i| doc.curves().get(i)) {
            let points: Vec<Pos2> = curve.samples().into_iter().map(&screen).collect();
            painter.add(egui::Shape::line(points, Stroke::new(4., Color32::from_rgb(120, 190, 255))));
        }
        if let Some(curve) = self.selected_curve.and_then(|i| doc.curves().get(i)) {
            let points: Vec<Pos2> = curve.samples().into_iter().map(&screen).collect();
            painter.add(egui::Shape::line(
                points,
                Stroke::new(4., Color32::from_rgb(255, 196, 84)),
            ));
        }
        if let (Tool::Pattern { id }, PatternKind::Mirror) = (self.tool, self.pattern.kind) {
            if let Some(index) = doc.index_of(id) {
                let (mut low, mut high) = doc.bodies()[index].bounds();
                let axis = self.pattern.axis;
                for i in 0..3 {
                    low[i] -= 5.;
                    high[i] += 5.;
                }
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let corner = |a: bool, b: bool| {
                    let mut p = [0.; 3];
                    p[axis] = self.pattern.at;
                    p[u] = if a { high[u] } else { low[u] };
                    p[v] = if b { high[v] } else { low[v] };
                    screen(p)
                };
                let ring = [
                    corner(false, false),
                    corner(true, false),
                    corner(true, true),
                    corner(false, true),
                    corner(false, false),
                ];
                painter.add(egui::Shape::convex_polygon(
                    ring[..4].to_vec(),
                    Color32::from_rgba_unmultiplied(255, 196, 84, 30),
                    Stroke::NONE,
                ));
                painter.extend(egui::Shape::dashed_line(
                    &ring,
                    Stroke::new(1.5, Color32::from_rgb(255, 196, 84)),
                    6.,
                    4.,
                ));
            }
        }
        self.extrude_overlay(&painter, &screen);
        self.gizmo_overlay(&painter, &screen, doc);
        self.measure_overlay(&painter, &screen);
        if placing {
            self.draw_markers(&painter, &screen);
        }
        if let Tool::Hole(place) = &self.tool {
            if let Some(area) = place.area {
                draw_edge_distances(&painter, &screen, area, place.uv);
            }
        }
        if let (true, Some((_, snapped))) = (placing, &self.snapped) {
            let guide = Stroke::new(1.2, Color32::from_rgb(130, 210, 255));
            for &(from, to) in &snapped.guides {
                painter.extend(egui::Shape::dashed_line(
                    &[screen(from), screen(to)],
                    guide,
                    5.,
                    4.,
                ));
                painter.circle_stroke(screen(from), 3., guide);
            }
            if let Some(kind) = snapped.kind {
                let at = screen(snapped.point);
                let marker = Color32::from_rgb(255, 214, 92);
                let d = 6.;
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        at + egui::vec2(0., -d),
                        at + egui::vec2(d, 0.),
                        at + egui::vec2(0., d),
                        at + egui::vec2(-d, 0.),
                    ],
                    Color32::TRANSPARENT,
                    Stroke::new(2., marker),
                ));
                painter.text(
                    at + egui::vec2(9., -9.),
                    egui::Align2::LEFT_BOTTOM,
                    kind.label(),
                    egui::FontId::proportional(11.),
                    marker,
                );
            }
            // Where the next click lands: a bright ring and dot at the exact point,
            // whether or not it sits on a snap target.
            let at = screen(snapped.point);
            let landing = if snapped.kind.is_some() {
                Color32::from_rgb(255, 214, 92)
            } else {
                Color32::from_rgb(120, 230, 255)
            };
            painter.circle_stroke(at, 7., Stroke::new(2., landing));
            painter.circle_filled(at, 2.5, landing);
            painter.circle_stroke(at, 9., Stroke::new(1., Color32::from_black_alpha(140)));
        }
        if let Tool::OffsetOutline { picked: true } = self.tool {
            let chosen = Stroke::new(2., Color32::from_rgb(255, 214, 92));
            for curve in self.outline.iter().flat_map(|p| &p.curves) {
                let points: Vec<Pos2> = curve.samples().into_iter().map(&screen).collect();
                painter.add(egui::Shape::line(points, chosen));
            }
            if let Some((_, Ok(curves))) = &self.outline_preview {
                let new = Stroke::new(2., Color32::from_rgb(120, 230, 255));
                for curve in curves {
                    let points: Vec<Pos2> = curve.samples().into_iter().map(&screen).collect();
                    painter.add(egui::Shape::dashed_line(&points, new, 6., 4.));
                }
            }
        }
        if let Tool::FaceCorner { plane, start, end } = self.tool {
            if let Some(corners) = rect_corners(start, end, plane.normal) {
                let ring: Vec<Pos2> = corners.iter().map(|p| screen(*p)).collect();
                fill_quad(&painter, &ring, Color32::from_rgba_unmultiplied(82, 204, 180, 48));
                let mut closed = ring.clone();
                closed.push(ring[0]);
                painter.add(egui::Shape::line(closed, Stroke::new(2., Color32::from_rgb(114, 223, 202))));
            }
            painter.circle_filled(screen(start), 3.5, Color32::from_rgb(114, 223, 202));
        }
        if let (true, Some((_, snapped))) = (self.placing_body(), &self.snapped) {
            let at = screen(snapped.point);
            let gold = Color32::from_rgb(255, 214, 92);
            painter.circle_filled(at, 2.5, gold);
            painter.circle_stroke(at, 6., Stroke::new(1.5, gold));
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
            // On screen the top can be any four-cornered shape (perspective, or
            // flat as it starts to rise): fill it properly, not as a fan.
            fill_quad(&painter, &top, Color32::from_rgba_unmultiplied(82, 204, 180, 48));
            for i in 0..4 {
                painter.line_segment([top[i], top[(i + 1) % 4]], stroke);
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
                let ring = if self.insert_too_thin() {
                    Stroke::new(2.5, Color32::from_rgb(240, 90, 80))
                } else {
                    accent
                };
                painter.add(egui::Shape::line(hole_ring(place, self.hole_size()), ring));
                let c = screen(place.centre());
                painter.line_segment([c - egui::vec2(6., 0.), c + egui::vec2(6., 0.)], accent);
                painter.line_segment([c - egui::vec2(0., 6.), c + egui::vec2(0., 6.)], accent);
            }
            Tool::FilletPick { hover } | Tool::Fillet { hover, .. } => {
                if let Tool::Fillet { edge, .. } = &self.tool {
                    for e in std::iter::once(edge).chain(&self.more_edges) {
                        painter.add(egui::Shape::line(
                            e.path.iter().map(|p| screen(*p)).collect(),
                            Stroke::new(5., Color32::from_rgb(255, 120, 40)),
                        ));
                    }
                }
                if let Some(edge) = hover {
                    painter.add(egui::Shape::line(
                        edge.path.iter().map(|p| screen(*p)).collect(),
                        accent,
                    ));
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

    pub(super) fn readout(&self, doc: &Document) -> Option<String> {
        let text = self.measure(doc)?;
        let snapped = matches!(
            self.tool,
            Tool::Corner { .. }
                | Tool::Extrude { .. }
                | Tool::DragFace { .. }
                | Tool::Move { .. }
                | Tool::Hole(_)
                | Tool::HolePick
        ) || self.sketching();
        let kind = self.snapped.as_ref().and_then(|(_, s)| s.kind).filter(|_| {
            matches!(
                self.tool,
                Tool::Corner { .. } | Tool::HolePick | Tool::Hole(_)
            ) || self.sketching()
        });
        Some(match kind {
            Some(kind) => format!("{text} · {}", kind.label()),
            None if snapped && !self.snap.active() => format!("{text} · free"),
            None => text,
        })
    }

    pub(super) fn measure(&self, doc: &Document) -> Option<String> {
        let cursor = self.snapped.as_ref().map(|(_, s)| s.point);
        match self.tool {
            Tool::SketchExtrude { distance: 0.0, .. } => return Some("0 mm".into()),
            Tool::SketchExtrude { distance, .. } => {
                let mode = match (self.extrude_op, &self.extrude, distance > 0.) {
                    (ExtrudeOp::Auto, Some((_, None)), _) | (ExtrudeOp::New, ..) => "new body",
                    (ExtrudeOp::Auto, _, true) | (ExtrudeOp::Join, ..) => "join",
                    (ExtrudeOp::Auto, _, false) | (ExtrudeOp::Cut, ..) => "cut",
                    (ExtrudeOp::Intersect, ..) => "intersect",
                };
                return Some(format!("{} mm · {mode}", round(distance)));
            }
            Tool::SketchLine { plane } => {
                let (Some(&last), Some(p)) = (self.sketch_points.last(), cursor) else {
                    return cursor.map(|p| format!("{} mm", format_point(p)));
                };
                let normal = plane.map_or([0., 0., 1.], |pl| pl.normal);
                let [a, b] = snapping::plane_axes(normal);
                let angle = (p[b] - last[b]).atan2(p[a] - last[a]).to_degrees();
                return Some(format!(
                    "L {} mm · {}°",
                    round(distance(last, p)),
                    round((angle * 10.).round() / 10.)
                ));
            }
            Tool::SketchCircle {
                centre: Some(c), ..
            } => {
                return cursor.map(|p| format!("R {} mm", round(distance(c, p))));
            }
            Tool::SketchArc {
                centre: Some(c),
                start: Some(st),
                plane,
            } => {
                let p = cursor?;
                let normal = plane.map_or([0., 0., 1.], |pl| pl.normal);
                let r = distance(c, st);
                let d = distance(c, p).max(1e-12);
                let end = [0, 1, 2].map(|i| c[i] + (p[i] - c[i]) * r / d);
                let sweep = Curve::Arc {
                    centre: c,
                    normal,
                    start: st,
                    end,
                }
                .sweep()
                .unwrap_or(0.);
                // With the cursor still on the start there is no arc yet: 0°, not 360°.
                let sweep = if distance(end, st) < 1e-9 { 0. } else { sweep };
                return Some(format!(
                    "R {} mm · {}°",
                    round(r),
                    round((sweep.to_degrees() * 10.).round() / 10.)
                ));
            }
            Tool::SketchArc {
                centre: Some(c), ..
            } => {
                return cursor.map(|p| format!("R {} mm", round(distance(c, p))));
            }
            Tool::SketchCircle { .. } | Tool::SketchArc { .. } => {
                return cursor.map(|p| format!("{} mm", format_point(p)));
            }
            _ => {}
        }
        let hole = |p: HolePlacement| {
            format!(
                "{} {}, {} {} mm · Ø{} · R{} mm",
                AXES[p.axes[0]],
                round(p.uv[0]),
                AXES[p.axes[1]],
                round(p.uv[1]),
                round(self.hole_size()),
                round(self.hole_size() / 2.)
            )
        };
        match self.tool {
            Tool::Corner { start, end } => {
                let r = Rectangle::between(start, end);
                Some(format!("{} × {} mm", round(r.width), round(r.depth)))
            }
            Tool::Extrude { height, .. } => Some(match self.extrude_op {
                ExtrudeOp::Auto => format!("Height {} mm", round(height)),
                op => format!("Height {} mm · {}", round(height), op.label().to_lowercase()),
            }),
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
            Tool::PlaceOnFace { .. } => {
                cursor.map(|point| format!("Place at {} mm", format_point(point)))
            }
            Tool::Move { offset, .. } if self.grip_drag.is_some() => {
                Some(format!("Move {} mm", format_point(offset)))
            }
            Tool::Rotate { axis, angle, .. } if angle != 0. => {
                Some(format!("{}° about {}", round(angle), AXES[axis]))
            }
            Tool::Measure {
                first: Some(a),
                second: None,
            } => self
                .measure_hover
                .map(|(b, _)| format!("{} mm", millimetres(distance(a, b)))),
            Tool::HolePick => self.hover_hole.map(hole),
            Tool::Hole(place) => Some(hole(place)),
            Tool::Fillet { .. } if !self.more_edges.is_empty() => Some(format!(
                "{} {} mm × {} edges",
                if self.chamfer { "C" } else { "R" },
                round(if self.chamfer {
                    self.chamfer_distance
                } else {
                    self.radius
                }),
                self.more_edges.len() + 1
            )),
            Tool::FilletPick { hover: Some(_) } | Tool::Fillet { .. } if self.chamfer => {
                Some(format!("C {} mm", round(self.chamfer_distance)))
            }
            Tool::FilletPick { hover: Some(_) } | Tool::Fillet { .. } => {
                Some(format!("R {} mm", round(self.radius)))
            }
            Tool::Shell { .. } => Some(format!("Wall {} mm", round(self.thickness))),
            Tool::OffsetFace { offset, .. } => Some(format!("Offset {} mm", round(offset))),
            Tool::PushFace { offset, .. } => Some(format!(
                "{} {} mm",
                if offset >= 0. { "Out" } else { "In" },
                round(offset.abs())
            )),
            _ => None,
        }
    }

    /// The profile under the cursor, or the chosen one with an arrow showing the
    /// extrusion distance.
    pub(super) fn extrude_overlay(&self, painter: &egui::Painter, screen: &dyn Fn(Point) -> Pos2) {
        let accent = Color32::from_rgb(255, 176, 64);
        let ring = |profile: &Profile, width: f32| {
            let mut points: Vec<Pos2> = profile.outline().into_iter().map(screen).collect();
            if let Some(first) = points.first().copied() {
                points.push(first);
            }
            painter.add(egui::Shape::line(points, Stroke::new(width, accent)));
        };
        if let Some(profile) = &self.extrude_hover {
            ring(profile, 3.);
        }
        if let (Tool::SketchExtrude { distance, .. }, Some((profile, _))) =
            (self.tool, &self.extrude)
        {
            ring(profile, 2.);
            let at = centroid(profile);
            let tip = [0, 1, 2].map(|i| at[i] + profile.normal[i] * distance);
            let (a, b) = (screen(at), screen(tip));
            painter.line_segment([a, b], Stroke::new(2., accent));
            if (b - a).length() > 1. {
                let dir = (b - a).normalized();
                let side = egui::vec2(-dir.y, dir.x) * 5.;
                painter.add(egui::Shape::convex_polygon(
                    vec![b, b - dir * 10. + side, b - dir * 10. - side],
                    accent,
                    Stroke::NONE,
                ));
            }
        }
    }

    /// Every snap point on the current plane, as small hollow shapes: squares for
    /// ends, triangles for midpoints, circles for centres, a crossed circle for the
    /// middle of a face.
    pub(super) fn draw_markers(&self, painter: &egui::Painter, screen: &dyn Fn(Point) -> Pos2) {
        let stroke = Stroke::new(1.3, Color32::from_rgb(222, 230, 240));
        let current = self
            .snapped
            .as_ref()
            .filter(|(_, s)| s.kind.is_some())
            .map(|(_, s)| s.point);
        for marker in &self.markers {
            if current == Some(marker.point) {
                continue;
            }
            let at = screen(marker.point);
            let r = 3.5;
            match marker.kind {
                SnapKind::Endpoint => {
                    painter.rect_stroke(
                        egui::Rect::from_center_size(at, egui::vec2(2. * r, 2. * r)),
                        0.,
                        stroke,
                    );
                }
                SnapKind::Midpoint => {
                    let points = vec![
                        at + egui::vec2(0., -r - 0.5),
                        at + egui::vec2(r, r),
                        at + egui::vec2(-r, r),
                    ];
                    painter.add(egui::Shape::convex_polygon(
                        points,
                        Color32::TRANSPARENT,
                        stroke,
                    ));
                }
                SnapKind::Centre => {
                    painter.circle_stroke(at, r, stroke);
                }
                SnapKind::FaceCentre => {
                    painter.circle_stroke(at, r + 1., stroke);
                    painter.line_segment([at - egui::vec2(r, 0.), at + egui::vec2(r, 0.)], stroke);
                    painter.line_segment([at - egui::vec2(0., r), at + egui::vec2(0., r)], stroke);
                }
            }
        }
    }

    /// The sketch in progress: placed points, the rubber band to the cursor and the
    /// circle or arc that the next click would add.
    /// Where a sketch tool's next point would go: the snapped cursor, the
    /// same point a click would use.
    pub(super) fn sketch_cursor(&self) -> Option<Point> {
        self.snapped.as_ref().map(|(_, s)| s.point)
    }

    /// The point the preview shows the shape reaching: while typing in the
    /// Tab box, where the typed sizes put it (as Enter will); otherwise the
    /// cursor.
    pub(super) fn sketch_target(&self) -> Option<Point> {
        if !self.typing() {
            return self.sketch_cursor();
        }
        let axes = |normal: Point| {
            let [first, _] = snapping::plane_axes(normal);
            let u = in_plane(normal, first);
            (u, cross(normal, u))
        };
        let at = |p: Point, u: Point, v: Point, a: f64, b: f64| [0, 1, 2].map(|i| p[i] + u[i] * a + v[i] * b);
        match self.tool {
            Tool::SketchCircle { plane: Some(plane), centre: Some(c) }
            | Tool::SketchPolygon { plane: Some(plane), centre: Some(c) } => {
                let (u, v) = axes(plane.normal);
                Some(at(c, u, v, self.sketch_radius, 0.))
            }
            Tool::SketchRect { plane: Some(plane), start: Some(a) } => {
                let (u, v) = axes(plane.normal);
                Some(at(a, u, v, self.typed_size[0], self.typed_size[1]))
            }
            Tool::SketchLine { plane: Some(plane) } => {
                let last = *self.sketch_points.last()?;
                let (u, v) = axes(plane.normal);
                let (s, c) = self.line_angle.to_radians().sin_cos();
                Some(at(last, u, v, self.line_length * c, self.line_length * s))
            }
            _ => self.sketch_cursor(),
        }
    }

    pub(super) fn sketch_preview(&self, painter: &egui::Painter, screen: &dyn Fn(Point) -> Pos2) {
        if !self.sketching() {
            return;
        }
        let ink = Stroke::new(2., Color32::from_rgb(120, 220, 245));
        let faint = Stroke::new(1., Color32::from_rgb(90, 150, 170));
        let cursor = self.sketch_target();
        let polyline = |points: &[Point]| points.iter().map(|&p| screen(p)).collect::<Vec<_>>();
        match self.tool {
            Tool::SketchLine { .. } => {
                let mut points = self.sketch_points.clone();
                if let (false, Some(c)) = (points.is_empty(), cursor) {
                    points.push(c);
                }
                if points.len() >= 2 {
                    painter.add(egui::Shape::line(polyline(&points), ink));
                }
                for p in &self.sketch_points {
                    painter.circle_filled(screen(*p), 3.5, ink.color);
                }
            }
            Tool::SketchCircle {
                plane: Some(plane),
                centre: Some(c),
            } => {
                painter.circle_filled(screen(c), 3.5, ink.color);
                if let Some(p) = cursor {
                    let radius = distance(c, p);
                    if radius > 1e-9 {
                        let circle = Curve::Circle {
                            centre: c,
                            normal: plane.normal,
                            radius,
                        };
                        painter.add(egui::Shape::line(polyline(&circle.samples()), ink));
                    }
                }
            }
            Tool::SketchArc {
                plane: Some(plane),
                centre: Some(c),
                start,
            } => {
                painter.circle_filled(screen(c), 3.5, ink.color);
                match (start, cursor) {
                    (None, Some(p)) => {
                        painter.extend(egui::Shape::dashed_line(
                            &[screen(c), screen(p)],
                            faint,
                            4.,
                            3.,
                        ));
                    }
                    (Some(st), Some(p)) => {
                        let (r, d) = (distance(c, st), distance(c, p));
                        if d > 1e-9 {
                            let end = [0, 1, 2].map(|i| c[i] + (p[i] - c[i]) * r / d);
                            let arc = Curve::Arc {
                                centre: c,
                                normal: plane.normal,
                                start: st,
                                end,
                            };
                            if arc.validate().is_ok() {
                                painter.add(egui::Shape::line(polyline(&arc.samples()), ink));
                            }
                        }
                        painter.line_segment([screen(c), screen(st)], faint);
                    }
                    _ => {}
                }
            }
            Tool::SketchRect {
                plane: Some(plane),
                start: Some(a),
            } => {
                painter.circle_filled(screen(a), 3.5, ink.color);
                if let Some(corners) = cursor.and_then(|b| rect_corners(a, b, plane.normal)) {
                    let mut ring = corners.to_vec();
                    ring.push(corners[0]);
                    painter.add(egui::Shape::line(polyline(&ring), ink));
                }
            }
            Tool::SketchPolygon {
                plane: Some(plane),
                centre: Some(c),
            } => {
                painter.circle_filled(screen(c), 3.5, ink.color);
                if let Some(mut ring) =
                    cursor.and_then(|p| polygon_corners(c, p, plane.normal, self.polygon_sides))
                {
                    ring.push(ring[0]);
                    painter.add(egui::Shape::line(polyline(&ring), ink));
                }
            }
            Tool::SketchSpline { .. } => {
                let mut points = self.sketch_points.clone();
                if let (false, Some(c)) = (points.is_empty(), cursor) {
                    points.push(c);
                }
                for curve in cad_model::spline_through(&points, false) {
                    painter.add(egui::Shape::line(polyline(&curve.samples()), ink));
                }
                for p in &self.sketch_points {
                    painter.circle_filled(screen(*p), 3.5, ink.color);
                }
            }
            _ => {}
        }
    }

    /// Selection box, handles of the selected sketch curve, the curve being reshaped,
    /// the piece Trim would remove, and the split plane.
    pub(super) fn edit_overlay(
        &self,
        painter: &egui::Painter,
        screen: &dyn Fn(Point) -> Pos2,
        doc: &Document,
        bounds: egui::Rect,
    ) {
        let amber = Color32::from_rgb(255, 196, 84);
        for path in &self.dxf_problems {
            let points: Vec<Pos2> = path.iter().map(|p| screen(*p)).collect();
            painter.add(egui::Shape::line(
                points.clone(),
                Stroke::new(5., Color32::from_rgb(240, 70, 60)),
            ));
            if let Some(mid) = points.get(points.len() / 2) {
                painter.text(
                    *mid + egui::vec2(8., -8.),
                    egui::Align2::LEFT_BOTTOM,
                    "not a line or arc",
                    egui::FontId::proportional(12.),
                    Color32::from_rgb(240, 70, 60),
                );
            }
        }
        if let Some((a, b)) = self.box_rect {
            let at = |c: [f32; 2]| {
                Pos2::new(
                    bounds.center().x + c[0] * bounds.width() * 0.5,
                    bounds.center().y - c[1] * bounds.height() * 0.5,
                )
            };
            let rect = egui::Rect::from_two_pos(at(a), at(b));
            painter.rect(
                rect,
                0.,
                Color32::from_rgba_unmultiplied(120, 200, 255, 25),
                Stroke::new(1., Color32::from_rgb(120, 200, 255)),
            );
        }
        let reshaped = match self.tool {
            Tool::DragHandle {
                index,
                which,
                from,
                to,
                ..
            } => handle_swaps(doc, index, which, from, to),
            _ => Vec::new(),
        };
        for (_, curves) in &reshaped {
            for curve in curves {
                let points: Vec<Pos2> = curve.samples().into_iter().map(screen).collect();
                painter.add(egui::Shape::line(points, Stroke::new(3., amber)));
            }
        }
        let shown = match self.tool {
            Tool::DragHandle { index, .. } => reshaped
                .iter()
                .find(|(i, _)| *i == index)
                .and_then(|(_, c)| c.first().copied()),
            _ => self
                .selected_curve
                .and_then(|i| doc.curves().get(i).copied()),
        };
        if let Some(curve) = shown {
            let ends = handles(&curve);
            if let Curve::Bezier { a, c1, c2, b } = curve {
                let faint = Stroke::new(1., Color32::from_gray(170));
                painter.line_segment([screen(a), screen(c1)], faint);
                painter.line_segment([screen(b), screen(c2)], faint);
            }
            for p in ends {
                let at = screen(p);
                painter.rect(
                    egui::Rect::from_center_size(at, egui::vec2(8., 8.)),
                    1.,
                    Color32::from_rgb(30, 34, 42),
                    Stroke::new(1.5, amber),
                );
            }
        }
        if let Tool::Trim {
            hover: Some((index, t)),
        } = self.tool
        {
            if let Some(curve) = doc.curves().get(index) {
                if let Some((lo, hi)) = trim_interval(doc, index, t) {
                    let steps = 24;
                    let points: Vec<Pos2> = (0..=steps)
                        .map(|k| {
                            let s = lo + (hi - lo) * f64::from(k) / f64::from(steps);
                            screen(curve.at(s.rem_euclid(1.0 + f64::EPSILON)))
                        })
                        .collect();
                    painter.extend(egui::Shape::dashed_line(
                        &points,
                        Stroke::new(3., Color32::from_rgb(240, 90, 80)),
                        6.,
                        4.,
                    ));
                }
            }
        }
        if let Tool::Split { id } = self.tool {
            if let Some(index) = doc.index_of(id) {
                let (mut low, mut high) = doc.bodies()[index].bounds();
                for i in 0..3 {
                    low[i] -= 4.;
                    high[i] += 4.;
                }
                let axis = self.split_axis;
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let corner = |a: bool, b: bool| {
                    let mut p = [0.; 3];
                    p[axis] = self.split_at;
                    p[u] = if a { high[u] } else { low[u] };
                    p[v] = if b { high[v] } else { low[v] };
                    screen(p)
                };
                let ring = [
                    corner(false, false),
                    corner(true, false),
                    corner(true, true),
                    corner(false, true),
                    corner(false, false),
                ];
                painter.add(egui::Shape::convex_polygon(
                    ring[..4].to_vec(),
                    Color32::from_rgba_unmultiplied(240, 90, 80, 30),
                    Stroke::NONE,
                ));
                painter.extend(egui::Shape::dashed_line(
                    &ring,
                    Stroke::new(1.5, Color32::from_rgb(240, 90, 80)),
                    6.,
                    4.,
                ));
            }
        }
    }

    /// X/Y/Z indicator in the bottom-left corner of the viewport.
    pub(super) fn gizmo(&self, painter: &egui::Painter, bounds: egui::Rect, view: View) {
        let centre = bounds.left_bottom() + egui::vec2(46., -46.);
        painter.circle_filled(centre, 34., Color32::from_rgba_unmultiplied(0, 0, 0, 70));
        let colours = AXIS_COLOURS;
        let mut axes: Vec<_> = (0..3).map(|i| (i, view.axis(i))).collect();
        // Draw the axis pointing away first so nearer ones overlap it.
        axes.sort_by(|a, b| a.1[2].total_cmp(&b.1[2]));
        for (i, [x, y, _]) in axes {
            let tip = centre + egui::vec2(x, -y) * 26.;
            painter.line_segment([centre, tip], Stroke::new(2.5, colours[i]));
            painter.circle_filled(tip, 7.5, colours[i]);
            painter.text(
                tip,
                egui::Align2::CENTER_CENTER,
                AXES[i],
                egui::FontId::proportional(10.),
                Color32::from_rgb(16, 18, 22),
            );
        }
    }
}

/// Fill a four-cornered outline on screen as two triangles that stay inside
/// it, whatever its shape or winding (a convex fan from one corner spills out
/// of a dented one and draws a stray triangle).
pub(super) fn fill_quad(painter: &egui::Painter, ring: &[Pos2], fill: Color32) {
    let points: Vec<[f32; 2]> = ring.iter().map(|p| [p.x, p.y]).collect();
    let mut mesh = egui::Mesh::default();
    for p in ring {
        mesh.colored_vertex(*p, fill);
    }
    for [a, b, c] in crate::sketch_solid::triangulate(&points) {
        mesh.add_triangle(a as u32, b as u32, c as u32);
    }
    painter.add(egui::Shape::mesh(mesh));
}
