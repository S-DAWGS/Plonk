//! What the mouse and keyboard do while a tool is active: moving, pressing, and
//! committing the result (Enter, or the second click).
use super::*;

impl Modeling {
    pub fn motion(&mut self, pos: [f32; 2], view: View) {
        if self.typing() {
            return;
        }
        if self.drag_grip(pos, view) {
            return;
        }
        let snap = self.snap;
        match &mut self.tool {
            Tool::DragHandle {
                from, to, normal, ..
            } => {
                if let Some(p) = view.on_plane(pos, *from, *normal) {
                    *to = if snap.active() {
                        // Snap within the plane: only the in-plane coordinates round.
                        let along = (0..3)
                            .max_by(|&a, &b| normal[a].abs().total_cmp(&normal[b].abs()))
                            .unwrap();
                        std::array::from_fn(|i| if i == along { p[i] } else { snap.apply(p[i]) })
                    } else {
                        p
                    };
                }
            }
            Tool::SketchExtrude {
                anchor,
                per_mm,
                distance,
            } => {
                let d = [pos[0] - anchor[0], pos[1] - anchor[1]];
                let along = (d[0] * per_mm[0] + d[1] * per_mm[1])
                    / (per_mm[0] * per_mm[0] + per_mm[1] * per_mm[1]);
                *distance = snap.apply(f64::from(along));
            }
            Tool::Corner { end, .. } => {
                if let Some(p) = view.on_xy(pos) {
                    *end = p.map(|v| snap.apply(v));
                }
            }
            Tool::Extrude { anchor, height, .. } => {
                *height = snap.apply(view.pull_distance(pos[1] - *anchor))
            }
            Tool::DragFace {
                anchor,
                per_mm,
                offset,
                ..
            } => {
                let d = [pos[0] - anchor[0], pos[1] - anchor[1]];
                let along = (d[0] * per_mm[0] + d[1] * per_mm[1])
                    / (per_mm[0] * per_mm[0] + per_mm[1] * per_mm[1]);
                *offset = snap.apply(f64::from(along));
            }
            Tool::PushFace {
                anchor,
                per_mm,
                offset,
                ..
            }
            | Tool::OffsetFace {
                anchor,
                per_mm,
                offset,
                ..
            } => {
                let d = [pos[0] - anchor[0], pos[1] - anchor[1]];
                let along = (d[0] * per_mm[0] + d[1] * per_mm[1])
                    / (per_mm[0] * per_mm[0] + per_mm[1] * per_mm[1]);
                *offset = snap.apply(f64::from(along));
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
        if self.click_applies(doc, kernel) {
            return;
        }
        if self.begin_grip(pos, view, doc, kernel) {
            return;
        }
        if let Tool::PlaceOnFace { id, .. } = self.tool {
            let Some((_, _, offset)) = self.placement_target(id, pos, view, display, doc, kernel)
            else {
                self.error = Some("Point at a flat face on another body".into());
                return;
            };
            if offset.iter().all(|value| value.abs() < 1e-9) {
                self.cancel();
                self.status = Some("Already on face".into());
                return;
            }
            self.tool = Tool::Move { id, offset };
            self.commit_motion(doc, kernel);
            if self.error.is_some() {
                self.tool = Tool::PlaceOnFace {
                    id,
                    offset: Some(offset),
                };
            } else {
                self.cancel();
                self.status = Some("Placed on face".into());
            }
            return;
        }
        if let Some(tool) = &mut self.shape_tool {
            if tool.direct_pipe_active() {
                let (viewport, reach) = self.reach;
                self.measure_hover = pipe_point(pos, view, display, doc, kernel, viewport, reach);
                self.error = match self.measure_hover {
                    Some((point, _)) => tool.select_direct_pipe_point(point).err(),
                    None if pipe_pose_active(view, display) => Some("Return to the normal model view before picking pipe points.".into()),
                    None => Some("Pick a visible unlocked snap point, flat face or the ground.".into()),
                };
            } else if tool.kind() == ShapeKind::Pipe {
                if let Some((index, _)) = curve_near(pos, view, doc, self.reach.0) {
                    self.error = tool.select_pipe_path(doc, index).err();
                }
            } else {
                tool.press(pos, view, doc, self.snap);
            }
            return;
        }
        if self.sketching() {
            self.status = None;
            if self.sketch_plane().is_none() && doc.active_workplane().is_none() {
                self.sketch_face = camera::pick(display, pos)
                    .and_then(|(id, face)| face_area(doc, kernel, id, face));
            }
            let plane = self
                .sketch_plane()
                .unwrap_or_else(|| sketch_plane_at(pos, display, doc, kernel));
            let Some(mut point) = self.snapped_at(pos).map(|s| s.point).or_else(|| {
                snapping::on_plane(
                    pos,
                    view,
                    plane.origin,
                    plane.normal,
                    &[],
                    [1., 1.],
                    0.,
                    self.snap,
                )
                .map(|s| s.point)
            }) else {
                self.error = Some("Orbit so the sketch plane is not edge-on.".into());
                return;
            };
            if matches!(self.tool, Tool::SketchLine { .. } | Tool::SketchSpline { .. })
                && self.sketch_points.len() >= 3
            {
                if let Some(&first) = self.sketch_points.first() {
                    let (viewport, threshold) = self.reach;
                    if endpoint_within_snap_reach(point, first, view, viewport, threshold) {
                        point = first;
                    }
                }
            }
            let same = |a: Point, b: Point| distance(a, b) < 1e-9;
            match self.tool {
                Tool::SketchLine { .. } => {
                    self.tool = Tool::SketchLine { plane: Some(plane) };
                    match (self.sketch_points.first(), self.sketch_points.last()) {
                        // A repeated click on the last point does nothing.
                        (_, Some(&last)) if same(last, point) => {}
                        // Clicking the first point again closes the shape.
                        (Some(&first), _)
                            if same(first, point) && self.sketch_points.len() >= 3 =>
                        {
                            self.sketch_points.push(point);
                            self.finish_line(doc);
                        }
                        _ => self.sketch_points.push(point),
                    }
                }
                Tool::SketchCircle { centre: None, .. } => {
                    self.tool = Tool::SketchCircle {
                        plane: Some(plane),
                        centre: Some(point),
                    };
                }
                Tool::SketchCircle {
                    centre: Some(centre),
                    ..
                } => {
                    let radius = distance(centre, point);
                    if radius > 1e-9 {
                        self.sketch_radius = radius;
                        let curve = Curve::Circle {
                            centre,
                            normal: plane.normal,
                            radius,
                        };
                        self.add_curve(doc, curve, "a circle");
                    }
                }
                Tool::SketchArc { centre: None, .. } => {
                    self.tool = Tool::SketchArc {
                        plane: Some(plane),
                        centre: Some(point),
                        start: None,
                    };
                }
                Tool::SketchArc {
                    centre: Some(centre),
                    start: None,
                    ..
                } => {
                    if distance(centre, point) > 1e-9 {
                        self.tool = Tool::SketchArc {
                            plane: Some(plane),
                            centre: Some(centre),
                            start: Some(point),
                        };
                    }
                }
                Tool::SketchArc {
                    centre: Some(centre),
                    start: Some(start),
                    ..
                } => {
                    // The end lies on the circle, in the direction of the click.
                    let r = distance(centre, start);
                    let d = distance(centre, point);
                    if d > 1e-9 && !same(point, start) {
                        let end = [0, 1, 2].map(|i| centre[i] + (point[i] - centre[i]) * r / d);
                        let curve = Curve::Arc {
                            centre,
                            normal: plane.normal,
                            start,
                            end,
                        };
                        self.add_curve(doc, curve, "an arc");
                    }
                }
                Tool::SketchRect { start: None, .. } => {
                    self.tool = Tool::SketchRect {
                        plane: Some(plane),
                        start: Some(point),
                    };
                }
                Tool::SketchRect {
                    start: Some(start), ..
                } => {
                    if let Some(corners) = rect_corners(start, point, plane.normal) {
                        self.add_shape(doc, corners.to_vec(), "a rectangle");
                    }
                }
                Tool::SketchPolygon { centre: None, .. } => {
                    self.tool = Tool::SketchPolygon {
                        plane: Some(plane),
                        centre: Some(point),
                    };
                }
                Tool::SketchPolygon {
                    centre: Some(centre),
                    ..
                } => {
                    if let Some(corners) =
                        polygon_corners(centre, point, plane.normal, self.polygon_sides)
                    {
                        let label = format!("a {}-sided polygon", self.polygon_sides);
                        self.add_shape(doc, corners, &label);
                    }
                }
                Tool::SketchSpline { .. } => {
                    self.tool = Tool::SketchSpline { plane: Some(plane) };
                    match (self.sketch_points.first(), self.sketch_points.last()) {
                        (_, Some(&last)) if same(last, point) => {}
                        // Clicking the first point again closes the spline smoothly.
                        (Some(&first), _)
                            if same(first, point) && self.sketch_points.len() >= 3 =>
                        {
                            self.finish_spline(doc, true);
                        }
                        _ => self.sketch_points.push(point),
                    }
                }
                _ => {}
            }
            return;
        }
        match self.tool {
            Tool::ExtrudePick => {
                let Some(profile) = profile_under(pos, view, doc) else {
                    self.error = Some(
                        "Click inside a closed sketch shape (draw one with Line, Circle or Arc)."
                            .into(),
                    );
                    return;
                };
                let (profile, host) = host_face(profile, doc, kernel);
                // Closed shapes inside this one, on its plane, become holes through it.
                self.extrude_holes = closed_loops(&doc.visible_curves())
                    .into_iter()
                    .filter(|inner| {
                        inner.area() < profile.area() - 1e-9
                            && inner.outline().iter().all(|p| {
                                profile.plane_distance(*p).abs() < 1e-6 && profile.contains(*p)
                            })
                    })
                    .map(|mut inner| {
                        inner.normal = profile.normal;
                        inner
                    })
                    .collect();
                let at = centroid(&profile);
                let ahead = [0, 1, 2].map(|i| at[i] + profile.normal[i]);
                let (a, b) = (view.project(at), view.project(ahead));
                let per_mm = [b[0] - a[0], b[1] - a[1]];
                if per_mm[0].hypot(per_mm[1]) < 1e-4 {
                    self.error = Some(
                        "The shape faces straight at you. Orbit a little, then pick it.".into(),
                    );
                    return;
                }
                self.extrude = Some((profile, host));
                self.extrude_hover = None;
                self.tool = Tool::SketchExtrude {
                    anchor: pos,
                    per_mm,
                    distance: 0.,
                };
            }
            Tool::SketchExtrude { distance, .. } => {
                if distance != 0. {
                    self.commit(doc, kernel);
                }
            }
            Tool::OffsetSolidPick | Tool::OffsetSolid { .. } => {
                let Some((id, _)) = camera::pick(display, pos) else { return };
                if !doc.is_body_shown(id) || doc.is_body_locked(id) {
                    self.error = Some("Pick a visible, unlocked body.".into());
                    return;
                }
                let distance = match self.tool {
                    Tool::OffsetSolid { distance, .. } => distance,
                    _ => 1.,
                };
                self.tool = Tool::OffsetSolid { id, distance };
                self.committed = Some(id);
            }
            Tool::OffsetOutline { .. } => match profile_under(pos, view, doc) {
                Some(profile) => {
                    self.outline = Some(profile);
                    self.outline_preview = None;
                    self.tool = Tool::OffsetOutline { picked: true };
                }
                None => self.error = Some("Click inside a closed sketch shape.".into()),
            },
            Tool::FacePointPick { .. } | Tool::RemoveFace { .. } => {
                let offset = matches!(self.tool, Tool::FacePointPick { offset: true });
                let Some((id, face)) = camera::pick(display, pos) else {
                    self.error = Some("Click a face of a body.".into());
                    return;
                };
                let Some((point, normal)) = face_point(pos, view, doc, kernel, id, face) else {
                    self.error = Some("Couldn't find that point on the face; try again.".into());
                    return;
                };
                if !offset {
                    self.tool = Tool::RemoveFace { id, point };
                    return;
                }
                let ahead = [0, 1, 2].map(|i| point[i] + normal[i]);
                let (a, b) = (view.project(point), view.project(ahead));
                let per_mm = [b[0] - a[0], b[1] - a[1]];
                if per_mm[0].hypot(per_mm[1]) < 1e-4 {
                    self.error = Some(
                        "This face points straight at you. Orbit a little, then drag it.".into(),
                    );
                    return;
                }
                self.tool = Tool::OffsetFace {
                    id,
                    point,
                    anchor: pos,
                    per_mm,
                    offset: 0.,
                };
            }
            Tool::Rectangle if camera::pick(display, pos).is_some() => {
                // First corner on a body's flat face: draw in that face's plane.
                let plane = sketch_plane_at(pos, display, doc, kernel);
                let point = self.snapped_at(pos).map(|s| s.point).or_else(|| {
                    snapping::on_plane(
                        pos,
                        view,
                        plane.origin,
                        plane.normal,
                        &[],
                        [1., 1.],
                        0.,
                        self.snap,
                    )
                    .map(|s| s.point)
                });
                let Some(point) = point else {
                    self.error = Some("Orbit so the face is not edge-on.".into());
                    return;
                };
                self.sketch_face = camera::pick(display, pos)
                    .and_then(|(id, face)| face_area(doc, kernel, id, face));
                self.tool = Tool::FaceCorner {
                    plane,
                    start: point,
                    end: point,
                };
            }
            Tool::FaceCorner { plane, start, .. } => {
                let end = self.snapped_at(pos).map(|s| s.point).or_else(|| {
                    snapping::on_plane(
                        pos,
                        view,
                        plane.origin,
                        plane.normal,
                        &[],
                        [1., 1.],
                        0.,
                        self.snap,
                    )
                    .map(|s| s.point)
                });
                let Some(corners) = end.and_then(|end| rect_corners(start, end, plane.normal))
                else {
                    self.error = Some("Choose a corner with both width and depth.".into());
                    return;
                };
                let profile = Profile {
                    curves: (0..4)
                        .map(|i| Curve::Line {
                            a: corners[i],
                            b: corners[(i + 1) % 4],
                        })
                        .collect(),
                    normal: plane.normal,
                };
                // Then pull it out of the face as a new body, like Extrude.
                let at = centroid(&profile);
                let ahead = [0, 1, 2].map(|i| at[i] + profile.normal[i]);
                let (a, b) = (view.project(at), view.project(ahead));
                let per_mm = [b[0] - a[0], b[1] - a[1]];
                if per_mm[0].hypot(per_mm[1]) < 1e-4 {
                    self.error =
                        Some("The face points straight at you. Orbit a little, then draw.".into());
                    return;
                }
                self.extrude = Some((profile, None));
                self.extrude_holes.clear();
                self.tool = Tool::SketchExtrude {
                    anchor: pos,
                    per_mm,
                    distance: 0.,
                };
            }
            Tool::Rectangle | Tool::Corner { .. } => {
                let snap = self.snap;
                let hovered = self.snapped_at(pos).map(|s| [s.point[0], s.point[1]]);
                let Some(p) = hovered.or_else(|| view.on_xy(pos).map(|p| p.map(|v| snap.apply(v))))
                else {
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
                let evaluated = kernel.evaluate(body);
                let plane = match evaluated.as_ref() {
                    Ok(solid) => solid.mesh.planes.get(face.0).copied().flatten(),
                    Err(e) => {
                        self.error = Some(e.clone());
                        return;
                    }
                };
                let Some(plane) = plane else {
                    // While placing, a click inside the previewed bore keeps the placement.
                    if !matches!(self.tool, Tool::Hole(_)) {
                        self.error = Some("Pick a flat face. Holes start on a planar face.".into());
                    }
                    return;
                };
                let on_face = |p: &Point| {
                    let d: f64 = (0..3)
                        .map(|i| (p[i] - plane.origin[i]) * plane.normal[i])
                        .sum();
                    d.abs() < 1e-6
                };
                let snapped = self
                    .snapped_at(pos)
                    .map(|s| s.point)
                    .filter(on_face)
                    .or_else(|| {
                        snapping::on_plane(
                            pos,
                            view,
                            plane.origin,
                            plane.normal,
                            &[],
                            [1., 1.],
                            0.,
                            self.snap,
                        )
                        .map(|s| s.point)
                    });
                let Some(point) = snapped else {
                    self.error = Some("Orbit so the face is not edge-on, then click it.".into());
                    return;
                };
                let area = face_area(doc, kernel, id, face);
                self.tool = Tool::Hole(HolePlacement::new(id, plane, point, area));
            }
            Tool::FilletPick { hover } | Tool::Fillet { hover, .. } => match hover {
                Some(edge) => {
                    self.hint = None;
                    match self.tool {
                        // Shift-click adds more edges of the same body to one step.
                        Tool::Fillet { edge: first, .. } if self.snap.shift => {
                            if edge.id == first.id
                                && edge != first
                                && !self.more_edges.contains(&edge)
                            {
                                self.more_edges.push(edge);
                            }
                        }
                        _ => {
                            self.more_edges.clear();
                            self.tool = Tool::Fillet { edge, hover: None };
                        }
                    }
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
                // A plain block resizes; any other flat face is swept out or in.
                let block = matches!(
                    body,
                    Body::Box(_) | Body::RectPrism { .. } | Body::DrilledBox { .. }
                ) && !body.features().iter().any(|f| {
                    matches!(
                        f,
                        Feature::Boolean { .. }
                            | Feature::Shell { .. }
                            | Feature::Push { .. }
                            | Feature::Extrude { .. }
                    )
                });
                let Some((plane, axis, positive)) = outer.filter(|_| block) else {
                    let Some(plane) = plane else {
                        self.error = Some("Pull a flat face. Curved faces can't be pulled.".into());
                        return;
                    };
                    let at = view
                        .on_plane(pos, plane.origin, plane.normal)
                        .unwrap_or(plane.origin);
                    let ahead = [0, 1, 2].map(|i| at[i] + plane.normal[i]);
                    let (a, b) = (view.project(at), view.project(ahead));
                    let per_mm = [b[0] - a[0], b[1] - a[1]];
                    if per_mm[0].hypot(per_mm[1]) < 1e-4 {
                        self.error = Some(
                            "This face points straight at you. Orbit a little, then pull it."
                                .into(),
                        );
                        return;
                    }
                    self.tool = Tool::PushFace {
                        id,
                        point: at,
                        // `+ 0.` turns -0 into 0, so saved files read cleanly.
                        normal: plane.normal.map(|v| v + 0.),
                        anchor: pos,
                        per_mm,
                        offset: 0.,
                    };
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
            Tool::Trim { .. } => {
                let (viewport, _) = self.reach;
                let Some((index, t)) = curve_near(pos, view, doc, viewport) else {
                    self.error = Some("Click on a sketch curve.".into());
                    return;
                };
                match trim_pieces(doc, index, t) {
                    Ok(pieces) => match doc.replace_curves(vec![(index, pieces)]) {
                        Ok(()) => self.status = Some("Trimmed".into()),
                        Err(e) => self.error = Some(e.into()),
                    },
                    Err(e) => self.error = Some(e),
                }
                self.tool = Tool::Trim { hover: None };
            }
            Tool::RoundCorner => {
                let (viewport, _) = self.reach;
                match round_corner(pos, view, doc, viewport, self.corner_radius) {
                    Ok(swaps) => match doc.replace_curves(swaps) {
                        Ok(()) => self.status = Some("Rounded the corner".into()),
                        Err(e) => self.error = Some(e.into()),
                    },
                    Err(e) => self.error = Some(e),
                }
            }
            Tool::SplitPick | Tool::Split { .. } => {
                let Some((id, _)) = camera::pick(display, pos) else {
                    if let Tool::SplitPick = self.tool {
                        self.error = Some("Click the body to split.".into());
                    }
                    return;
                };
                self.choose_split_body(doc, id, kernel);
                self.committed = Some(id);
            }
            Tool::DraftPick | Tool::Draft { .. } => {
                let Some((id, face)) = camera::pick(display, pos) else {
                    if let Tool::DraftPick = self.tool {
                        self.error = Some("Click a flat side face of a body.".into());
                    }
                    return;
                };
                let body = &doc.bodies()[doc.index_of(id).unwrap()];
                let evaluated = kernel.evaluate(body);
                let Some(plane) = evaluated
                    .as_ref()
                    .as_ref()
                    .ok()
                    .and_then(|e| e.mesh.planes.get(face.0).copied().flatten())
                else {
                    self.error = Some("Draft works on flat faces.".into());
                    return;
                };
                // Pull along the world axis the face is most side-on to.
                let axis = (0..3)
                    .min_by(|&a, &b| plane.normal[a].abs().total_cmp(&plane.normal[b].abs()))
                    .unwrap();
                if self.draft_axis == axis || plane.normal[self.draft_axis].abs() > 0.99 {
                    self.draft_axis = if plane.normal[2].abs() < 0.99 {
                        2
                    } else {
                        axis
                    };
                }
                let point = view
                    .on_plane(pos, plane.origin, plane.normal)
                    .unwrap_or(plane.origin);
                self.tool = Tool::Draft {
                    id,
                    point,
                    normal: plane.normal.map(|v| v + 0.),
                };
            }
            Tool::PatternPick | Tool::Pattern { .. } => {
                let Some((id, _)) = camera::pick(display, pos) else {
                    if let Tool::PatternPick = self.tool {
                        self.error = Some("Click the body to mirror or repeat.".into());
                    }
                    return;
                };
                self.choose_pattern_body(doc, id, kernel);
                self.committed = Some(id);
            }
            Tool::ShellPick | Tool::Shell { .. } => {
                let Some((id, face)) = camera::pick(display, pos) else {
                    if let Tool::ShellPick = self.tool {
                        self.error = Some("Click a flat face of a body.".into());
                    }
                    return;
                };
                let body = &doc.bodies()[doc.index_of(id).unwrap()];
                let evaluated = kernel.evaluate(body);
                let plane = evaluated
                    .as_ref()
                    .as_ref()
                    .ok()
                    .and_then(|e| e.mesh.planes.get(face.0).copied().flatten());
                let Some(plane) = plane else {
                    self.error = Some("Pick a flat face to leave open.".into());
                    return;
                };
                let point = view
                    .on_plane(pos, plane.origin, plane.normal)
                    .unwrap_or(plane.origin);
                self.tool = Tool::Shell {
                    id,
                    point,
                    normal: plane.normal,
                };
                self.face = face_area(doc, kernel, id, face);
                self.sketch_face = self.face;
            }
            Tool::Measure { first, second } => {
                // Worked out where the press lands, not where the last hover was.
                let (viewport, reach) = self.reach;
                self.measure_hover =
                    measure_point(pos, view, display, doc, kernel, viewport, reach);
                let Some((point, _)) = self.measure_hover else {
                    self.error = Some("Point at a body or the ground to measure.".into());
                    return;
                };
                self.tool = match (first, second) {
                    // A second click on the same point (a double-click) changes nothing.
                    (Some(first), None) if distance(first, point) < 1e-9 => return,
                    (_, Some(second)) if distance(second, point) < 1e-9 => return,
                    (Some(first), None) => Tool::Measure {
                        first: Some(first),
                        second: Some(point),
                    },
                    _ => Tool::Measure {
                        first: Some(point),
                        second: None,
                    },
                };
            }
            Tool::CombinePick { first } => {
                let Some((id, _)) = camera::pick(display, pos) else {
                    self.error = Some("Click on a body.".into());
                    return;
                };
                self.tool = match first {
                    Some(target) if target != id => Tool::Combine {
                        target,
                        tool: id,
                        op: BooleanOp::Union,
                    },
                    _ => Tool::CombinePick { first: Some(id) },
                };
                self.committed = Some(first.unwrap_or(id));
            }
            Tool::TransformPick { .. } | Tool::Move { .. } | Tool::Rotate { .. } => {
                let Some((id, _)) = camera::pick(display, pos) else {
                    if let Tool::TransformPick { .. } = self.tool {
                        self.error = Some("Click on a body.".into());
                    }
                    return;
                };
                self.status = None;
                self.tool = match self.tool {
                    Tool::TransformPick { rotate: true } => Tool::Rotate {
                        id,
                        axis: 2,
                        angle: 0.,
                    },
                    Tool::Rotate { axis, .. } => Tool::Rotate {
                        id,
                        axis,
                        angle: 0.,
                    },
                    _ => Tool::Move {
                        id,
                        offset: [0.; 3],
                    },
                };
                self.committed = Some(id);
            }
            _ => {}
        }
    }

    /// The Undo and Redo buttons, menu items and ⌘Z.
    ///
    /// A tool that is still open (say the fillet panel before Enter) already
    /// shows its result, so Undo treats that result as the newest step: it is
    /// applied the way Enter would and then taken back, which leaves it ready
    /// for Redo. Undo never skips past it to the step before. An open edit
    /// that can't be made is simply closed. With nothing shown yet (a tool
    /// that is only picking), Undo is the ordinary Undo.
    pub fn undo_or_redo(&mut self, doc: &mut Document, kernel: &crate::engine_setting::Kernel, undo: bool) {
        if !undo {
            self.cancel();
            doc.redo();
            return;
        }
        let depth = doc.history_depth();
        // A line still being clicked out is on screen too: finish it first.
        let drawn_line = matches!(self.tool, Tool::SketchLine { .. }) && self.sketch_points.len() >= 2;
        let shown = drawn_line || self.shows_an_edit(doc, kernel);
        if shown {
            let status = self.status.clone();
            if drawn_line {
                self.finish_line(doc);
            } else {
                self.commit(doc, kernel);
            }
            self.status = status;
        }
        let drawing = self.mid_gesture();
        self.cancel();
        if doc.history_depth() > depth || !shown && !drawing {
            doc.undo();
        }
    }

    /// Half-way through drawing (a box's base clicked, a circle's centre
    /// placed): Undo stops that drawing and goes no further.
    fn mid_gesture(&self) -> bool {
        match self.tool {
            Tool::Corner { .. } | Tool::Extrude { .. } => true,
            Tool::SketchCircle { centre, .. } | Tool::SketchPolygon { centre, .. } => centre.is_some(),
            Tool::SketchArc { centre, .. } => centre.is_some(),
            Tool::SketchRect { start, .. } => start.is_some(),
            Tool::SketchLine { .. } | Tool::SketchSpline { .. } => !self.sketch_points.is_empty(),
            _ => false,
        }
    }

    /// True when the open tool shows a change the scene does not have yet.
    fn shows_an_edit(&self, doc: &Document, kernel: &crate::engine_setting::Kernel) -> bool {
        let now: Vec<_> = doc.ids().zip(doc.bodies()).map(|(id, b)| (id, b.clone())).collect();
        if self.preview(doc, kernel).into_iter().any(|shown| !now.contains(&shown)) {
            return true;
        }
        // A chosen edit that can't be made still counts: it is closed, not skipped.
        matches!(
            self.tool,
            Tool::OffsetSolid { .. } | Tool::Fillet { .. } | Tool::Hole(_) | Tool::OffsetFace { .. }
                | Tool::RemoveFace { .. } | Tool::Pattern { .. }
        )
    }

    /// Apply the tool. A new undo step is named after the tool's message
    /// ("Moved by (5, 0, 0) mm"), for the History panel.
    pub fn commit(&mut self, doc: &mut Document, kernel: &crate::engine_setting::Kernel) {
        let depth = doc.history_depth();
        let before = self.status.take();
        self.commit_step(doc, kernel);
        match &self.status {
            Some(message) if doc.history_depth() > depth => doc.name_last_step(step_name(message)),
            Some(_) => {}
            None => self.status = before,
        }
    }

    fn commit_step(&mut self, doc: &mut Document, kernel: &crate::engine_setting::Kernel) {
        // Letting go of the fillet size handle only sets the size: Enter applies.
        if let Some(GripDrag::Size { .. }) = self.grip_drag {
            self.grip_drag = None;
            return;
        }
        if let Tool::OffsetOutline { picked: true } = self.tool {
            return self.commit_outline(doc);
        }
        if let Tool::Move { .. } | Tool::Rotate { .. } = self.tool {
            return self.commit_motion(doc, kernel);
        }
        if let Tool::DragHandle {
            index,
            which,
            from,
            to,
            ..
        } = self.tool
        {
            self.tool = Tool::Select;
            if distance(from, to) > 1e-9 {
                // Sketch constraints follow the moved point; it stays where it was put.
                match crate::constraints::constrained(doc, handle_swaps(doc, index, which, from, to), &[to]) {
                    Ok(swaps) => match doc.replace_curves(swaps) {
                        Ok(()) => self.status = Some("Moved a sketch point".into()),
                        Err(e) => self.error = Some(e.into()),
                    },
                    Err(e) => self.error = Some(e),
                }
            }
            self.selected_curve = Some(index);
            return;
        }
        if let Some((id, pieces)) = self.split_pieces(doc, kernel) {
            let result = pieces.and_then(|plan| {
                plan.validate(kernel)?;
                if let Some(pin) = plan.pin {
                    let source = doc.body_info(id);
                    let (other, pin_id) = doc.split_with_pin(id, plan.low, plan.high, pin).map_err(str::to_owned)?;
                    // Keep the original half's name unchanged, so Undo also
                    // restores the original live body's existing metadata.
                    for (new_id, suffix) in [(other, "other half"), (pin_id, "alignment pin")] {
                        let mut info = doc.body_info(new_id);
                        info.name = format!("{} · {suffix}", source.name);
                        info.layer = source.layer;
                        doc.set_body_info(new_id, info);
                    }
                    Ok("Split into two socketed bodies and a separate pin")
                } else {
                    doc.split(id, plan.low, plan.high).map_err(str::to_owned)?;
                    Ok("Split into two bodies")
                }
            });
            match result {
                Ok(message) => {
                    self.cancel();
                    self.committed = Some(id);
                    self.status = Some(message.into());
                }
                Err(e) => self.error = Some(e),
            }
            return;
        }
        if let (Tool::Pattern { id: source }, Some(copies)) = (self.tool, self.pattern_copies(doc, kernel)) {
            let result = copies.and_then(|copies| {
                for copy in &copies {
                    kernel.check(copy)?;
                }
                let source_info = doc.body_info(source);
                // Like Duplicate, keep the source's layer except for PCB
                // members: copied shapes are plain parts, not live board pieces.
                let layer = if crate::board::is_board_piece(doc, source) {
                    cad_model::PARTS_LAYER
                } else {
                    source_info.layer
                };
                let mut names: std::collections::HashSet<_> = doc.ids()
                    .map(|id| doc.body_info(id).name).collect();
                let ids = doc.add_all(copies);
                let mut serial = 1;
                for &copy in &ids {
                    let name = loop {
                        let name = format!("{} copy {serial}", source_info.name);
                        serial += 1;
                        if names.insert(name.clone()) { break name; }
                    };
                    doc.set_body_info(copy, cad_model::ItemInfo { name, visible: true, layer });
                }
                Ok(ids)
            });
            match result {
                Ok(ids) => {
                    for &copy in &ids {
                        doc.copy_texture(source, copy);
                    }
                    self.status = Some(format!(
                        "Made {} cop{}",
                        ids.len(),
                        if ids.len() == 1 { "y" } else { "ies" }
                    ));
                    self.error = None;
                }
                Err(error) => self.error = Some(error),
            }
            return;
        }
        if let Tool::Combine { target, tool, op } = self.tool {
            let Some((_, candidate)) = self.candidate(doc) else {
                return;
            };
            let names = (doc.body_info(target).name, doc.body_info(tool).name);
            let result = candidate.and_then(|body| {
                kernel.check(&body)?;
                doc.combine(target, tool, body).map_err(str::to_owned)
            });
            match result {
                Ok(()) => {
                    self.cancel();
                    self.committed = Some(target);
                    self.status = Some(match op {
                        BooleanOp::Union => format!("Joined {} into {}", names.1, names.0),
                        BooleanOp::Subtract => format!("Cut {} out of {}", names.1, names.0),
                        BooleanOp::Intersect => {
                            format!("Kept where {} and {} overlap", names.0, names.1)
                        }
                    });
                }
                Err(error) => self.error = Some(error),
            }
            return;
        }
        if let Some(result) = self.extrude_operation(doc) {
            let op = self.extrude_op;
            let result = result.and_then(|(id, body)| {
                kernel.check(&body)?;
                doc.modify(id, body).map_err(str::to_owned)?;
                Ok(id)
            });
            // On failure the extrusion stays open, so the operation or body can change.
            match result {
                Ok(id) => {
                    let name = doc.body_info(id).name;
                    self.committed = Some(id);
                    self.cancel();
                    self.status = Some(match op {
                        ExtrudeOp::Join => format!("Joined the extrusion into {name}"),
                        ExtrudeOp::Cut => format!("Cut the extrusion out of {name}"),
                        _ => format!("Kept where the extrusion overlaps {name}"),
                    });
                }
                Err(error) => self.error = Some(error),
            }
            return;
        }
        if let Some(candidate) = self.new_body(doc, kernel) {
            let result = candidate.and_then(|body| {
                kernel.check(&body)?;
                let id = doc.next_body_id();
                doc.add(body);
                Ok(id)
            });
            match result {
                Ok(id) => {
                    self.committed = Some(id);
                    self.cancel();
                    self.status = Some("Extruded a new body".into());
                }
                Err(error) => self.error = Some(error),
            }
            return;
        }
        if let Some((id, candidate)) = self.checked_candidate(doc, kernel) {
            let result = candidate.and_then(|body| {
                kernel.check(&body)?;
                doc.modify(id, body).map_err(str::to_owned)
            });
            match result {
                Ok(()) => {
                    self.committed = Some(id);
                    if let Tool::OffsetSolid { distance, .. } = self.tool {
                        self.status = Some(format!("Offset {} by {:+} mm per side",
                            doc.body_info(id).name, distance));
                    }
                    if matches!(self.tool, Tool::Hole(_)) {
                        if let Some(status) = self.hole_status() {
                            self.status = Some(status);
                        }
                    }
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
            kernel.check(&body)?;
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

    /// Moves or turns one part on a circuit board, as one undo step, and stays
    /// on the part (it has a new body once the board is rebuilt).
    fn commit_part_motion(&mut self, doc: &mut Document, kernel: &dyn cad_plop::Plop) {
        let Some((id, motion)) = self.tool_motion(doc) else {
            return;
        };
        let (new, reference) = match crate::board::move_part(doc, kernel, id, &motion) {
            Ok(moved) => moved,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        self.committed = Some(new);
        self.error = None;
        if new == id {
            // Only a lift off the board: the part stays where it was.
            self.status = Some(format!("{reference} only slides along the board, so it stays put"));
            match &mut self.tool {
                Tool::Move { offset, .. } => *offset = [0.; 3],
                Tool::Rotate { angle, .. } => *angle = 0.,
                _ => {}
            }
            return;
        }
        match &mut self.tool {
            Tool::Move { id, offset } => {
                self.status = Some(format!(
                    "Moved {reference} by {} mm",
                    format_point(motion.point([0.; 3]))
                ));
                *id = new;
                *offset = [0.; 3];
            }
            Tool::Rotate { id, axis, angle } => {
                self.status = Some(format!(
                    "Turned {reference} {}° about {}",
                    round(*angle),
                    AXES[*axis]
                ));
                *id = new;
                *angle = 0.;
            }
            _ => {}
        }
    }

    /// Applies a move or turn as one undo step and stays on the same body, ready
    /// for the next one.
    pub(super) fn commit_motion(&mut self, doc: &mut Document, kernel: &dyn cad_plop::Plop) {
        let candidate = self.candidate(doc);
        self.grip_drag = None;
        let Some((id, result)) = candidate else {
            return;
        };
        // A part on a circuit board moves on its own: its place in the board
        // file changes and the board is rebuilt.
        if crate::board::is_board_piece(doc, id) && self.board_motion(doc).is_none() {
            return self.commit_part_motion(doc, kernel);
        }
        // Moving the Board moves the whole board: every piece gets the same motion.
        let whole_board = self.board_motion(doc);
        let result = result.and_then(|body| {
            kernel.check(&body)?;
            match &whole_board {
                Some((_, motion)) => {
                    let mut changes = vec![(id, body)];
                    for (other, piece) in crate::board::pieces(doc) {
                        if other != id {
                            changes.push((other, piece.moved(motion).map_err(str::to_owned)?));
                        }
                    }
                    doc.modify_all(changes).map_err(str::to_owned)
                }
                None => doc.modify(id, body).map_err(str::to_owned),
            }
        });
        match result {
            Ok(()) => {
                self.committed = Some(id);
                self.error = None;
                let what = if whole_board.is_some() { "the circuit board " } else { "" };
                match &mut self.tool {
                    Tool::Move { offset, .. } => {
                        self.status = Some(format!("Moved {what}by {} mm", format_point(*offset)));
                        *offset = [0.; 3];
                    }
                    Tool::Rotate { axis, angle, .. } => {
                        self.status = Some(format!(
                            "Turned {what}{}° about {}",
                            round(*angle),
                            AXES[*axis]
                        ));
                        *angle = 0.;
                    }
                    _ => {}
                }
            }
            Err(error) => self.error = Some(error),
        }
    }
}

fn endpoint_within_snap_reach(
    point: Point,
    endpoint: Point,
    view: View,
    viewport: [f32; 2],
    threshold: f32,
) -> bool {
    let screen = |p: Point| {
        let p = view.project(p);
        [p[0] * viewport[0] * 0.5, p[1] * viewport[1] * 0.5]
    };
    let a = screen(point);
    let b = screen(endpoint);
    (a[0] - b[0]).hypot(a[1] - b[1]) <= threshold
}

#[cfg(test)]
mod endpoint_snap_tests {
    use super::*;
    use crate::camera::Camera;

    #[test]
    fn endpoint_snap_uses_the_viewport_reach() {
        let view = View::new(&[], &Camera::default(), 1.5);
        let viewport = [1200., 800.];
        let endpoint = [0., 0., 0.];
        let close = [0.01, 0., 0.];
        let distant = [10., 0., 0.];

        assert!(endpoint_within_snap_reach(
            close, endpoint, view, viewport, 12.
        ));
        assert!(!endpoint_within_snap_reach(
            distant, endpoint, view, viewport, 12.
        ));
        assert!(endpoint_within_snap_reach(
            endpoint, endpoint, view, viewport, 0.
        ));
    }
}
