use crate::selection::EdgeHit;
use cad_plop::Plop;
use cad_model::{Body, BodyId, Document, FaceId, Feature, Point, Surface};
use cad_occt::OcctKernel;

#[derive(Default)]
pub struct Inspector {
    selected: Option<BodyId>,
    /// More bodies selected with Shift-click or a box, after `selected`.
    extra: Vec<BodyId>,
    align: crate::align::Panel,
    mold: crate::mold::Panel,
    gear: crate::gear::Panel,
    battery_holder: crate::battery_holder::Panel,
    cable_clips: crate::toolbox::CableClipPanel,
    text: crate::text::Panel,
    measured: crate::measured_scale::Panel,
    face: Option<(FaceId, Surface)>,
    edge: Option<EdgeHit>,
    /// More edges picked with Shift-click or a box in Edge mode, after `edge`.
    more_edges: Vec<EdgeHit>,
    fields: [String; 3],
    show_balance_dot: bool,
    history: crate::history::History,
    layout: crate::inspector_groups::Layout,
    /// Save the group layout to inspector.txt when it changes (off in tests).
    persist: bool,
    request: Option<crate::modeling::Request>,
    open_sizes: bool,
}

impl Inspector {
    pub fn index(&self, doc: &Document) -> Option<usize> {
        doc.index_of(self.selected?)
    }

    pub fn select(&mut self, doc: &Document, hit: Option<((BodyId, FaceId), Surface)>) {
        self.extra.clear();
        self.selected = hit
            .map(|((id, _), _)| id)
            .filter(|&id| doc.index_of(id).is_some());
        self.reset(doc);
        self.face = hit.map(|((_, face), surface)| (face, surface));
    }

    pub fn select_body(&mut self, doc: &Document, id: BodyId) {
        self.extra.clear();
        self.selected = Some(id);
        self.reset(doc);
    }

    pub fn select_edge(&mut self, doc: &Document, hit: Option<EdgeHit>) {
        self.extra.clear();
        self.selected = hit.map(|edge| edge.body);
        self.reset(doc);
        self.edge = hit;
    }

    pub fn selected_face(&self) -> Option<(BodyId, FaceId)> {
        Some((self.selected?, self.face?.0))
    }

    pub fn single_face(&self) -> Option<(BodyId, FaceId)> {
        self.selected_face().filter(|_| self.extra.is_empty())
    }

    /// The picked face's surface (flat, cylinder…), if a face is picked.
    pub fn selected_surface(&self) -> Option<Surface> {
        self.face.map(|(_, surface)| surface)
    }

    pub fn selected_edge(&self) -> Option<EdgeHit> {
        self.edge
    }

    /// Every selected edge: the first one, then the others.
    pub fn selected_edges(&self) -> Vec<EdgeHit> {
        self.edge
            .into_iter()
            .chain(self.more_edges.iter().copied())
            .collect()
    }

    /// Shift-click in Edge mode: add an edge, or take it out if it is selected.
    pub fn toggle_edge(&mut self, doc: &Document, hit: EdgeHit) {
        if self.edge.is_none() {
            return self.select_edge(doc, Some(hit));
        }
        if self.edge == Some(hit) {
            self.edge = (!self.more_edges.is_empty()).then(|| self.more_edges.remove(0));
            self.selected = self.edge.map(|e| e.body);
        } else if let Some(at) = self.more_edges.iter().position(|&e| e == hit) {
            self.more_edges.remove(at);
        } else {
            self.more_edges.push(hit);
        }
    }

    /// Box select in Edge mode: add edges (without taking any out).
    pub fn add_edges(&mut self, doc: &Document, hits: &[EdgeHit]) {
        for &hit in hits {
            if !self.selected_edges().contains(&hit) {
                self.toggle_edge(doc, hit);
            }
        }
    }

    pub fn selected(&self) -> Option<BodyId> {
        self.selected
    }

    pub fn balance_dot(
        &self,
        shown: &[(BodyId, Body)],
        kernel: &dyn cad_plop::Plop,
    ) -> Option<(BodyId, Point)> {
        let selected = self.selected.filter(|_| self.show_balance_dot)?;
        let (_, body) = shown.iter().find(|(id, _)| *id == selected)?;
        let facts = kernel.facts(body).ok()?;
        Some((selected, balance_point(&facts)?))
    }

    pub fn delete(&mut self, doc: &mut Document) {
        for id in self.all(doc) {
            doc.delete(id);
        }
        self.select(doc, None);
    }

    /// Every selected body that still exists: the first one, then the others.
    pub fn all(&self, doc: &Document) -> Vec<BodyId> {
        self.selected
            .into_iter()
            .chain(self.extra.iter().copied())
            .filter(|&id| doc.index_of(id).is_some())
            .collect()
    }

    /// Shift-click: add a body to the selection, or take it out if it is in it.
    pub fn toggle_body(&mut self, doc: &Document, id: BodyId) {
        if self.selected.is_none() {
            return self.select_body(doc, id);
        }
        if self.selected == Some(id) {
            self.selected = (!self.extra.is_empty()).then(|| self.extra.remove(0));
            self.reset(doc);
        } else if let Some(at) = self.extra.iter().position(|&e| e == id) {
            self.extra.remove(at);
        } else {
            self.extra.push(id);
        }
    }

    /// Box select: add bodies (without taking any out).
    pub fn add_bodies(&mut self, doc: &Document, ids: &[BodyId]) {
        for &id in ids {
            if !self.all(doc).contains(&id) {
                self.toggle_body(doc, id);
            }
        }
    }

    pub fn face_label(&self) -> Option<String> {
        let (id, surface) = self.face?;
        let description = match surface {
            Surface::Plane => "plane".to_string(),
            Surface::Cylinder { radius } => format!("cylinder, Ø{} · R{radius} mm", 2. * radius),
            Surface::Other => "other surface".to_string(),
        };
        Some(format!("Face {} · {description}", id.0 + 1))
    }

    /// Unfold the Make a mold section (the ⌘K command).
    pub fn open_mold(&mut self) {
        self.mold.unfold = true;
    }

    /// Unfold the Spur gear section (the ⌘K command).
    pub fn open_gear(&mut self) {
        self.gear.unfold = true;
    }

    /// Unfold the Battery holder section (the ⌘K command).
    pub fn open_battery_holder(&mut self) {
        self.battery_holder.unfold = true;
    }

    /// Unfold the Cable clips section (the ⌘K command).
    pub fn open_cable_clips(&mut self) {
        self.cable_clips.unfold = true;
    }

    /// Unfold the Text section (the ⌘K command).
    pub fn open_text(&mut self) {
        self.text.unfold = true;
    }

    pub fn reset(&mut self, doc: &Document) {
        self.face = None;
        self.edge = None;
        self.more_edges.clear();
        if let Some(index) = self.index(doc) {
            self.fields = doc.bodies()[index].size().map(|value| value.to_string());
        }
    }

    fn candidate(&self, body: &Body) -> Result<Body, &'static str> {
        let mut size = body.size();
        for (index, text) in self.fields.iter().enumerate() {
            size[index] = text
                .trim()
                .parse()
                .map_err(|_| "Enter a number in millimetres")?;
            if !size[index].is_finite() || size[index] <= 0.0 {
                return Err("Dimensions must be finite and greater than zero");
            }
        }
        body.resized(size)
    }

    /// The bodies to draw: only the shown ones are copied, with the dimension
    /// preview substituted for the selected body.
    pub fn shown_preview(&self, doc: &Document) -> Vec<(BodyId, Body)> {
        let selected = self.index(doc);
        doc.ids()
            .zip(doc.bodies())
            .filter(|&(id, _)| doc.is_body_shown(id))
            .map(|(id, body)| {
                let candidate = (selected.is_some() && selected == doc.index_of(id))
                    .then(|| self.candidate(body).ok())
                    .flatten();
                (id, candidate.unwrap_or_else(|| body.clone()))
            })
            .collect()
    }

    #[cfg(test)]
    pub fn preview(&self, doc: &Document) -> Vec<Body> {
        let mut bodies = doc.bodies().to_vec();
        if let Some(index) = self.index(doc) {
            if let Ok(candidate) = self.candidate(&bodies[index]) {
                bodies[index] = candidate;
            }
        }
        bodies
    }

    fn commit(&mut self, doc: &mut Document) {
        if let Some(index) = self.index(doc) {
            if let Ok(candidate) = self.candidate(&doc.bodies()[index]) {
                doc.resize(self.selected.unwrap(), candidate.size())
                    .expect("validated resize");
                self.reset(doc);
            }
        }
    }

    /// Load the saved group layout and keep saving it when it changes.
    pub fn use_saved_layout(&mut self) {
        self.layout = crate::inspector_groups::Layout::load();
        self.persist = true;
    }

    fn save_layout(&self) {
        if self.persist {
            self.layout.save();
        }
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, doc: &mut Document, kernel: &OcctKernel) {
        use crate::inspector_groups::{sections_in, section_applies, Context};
        let all = self.all(doc);
        let selected = self.selected.filter(|&id| doc.index_of(id).is_some());
        let template_sizes = crate::params::Params::read(doc).ui.len();
        let cx = Context { bodies: all.len(), template_sizes };
        let before = self.layout.clone();
        ui.horizontal(|ui| {
            ui.weak("Groups");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button("⋯", |ui| {
                    if ui.button("Expand all").clicked() {
                        self.layout.expand_all();
                        ui.close_menu();
                    }
                    if ui.button("Collapse all").clicked() {
                        self.layout.collapse_all();
                        ui.close_menu();
                    }
                    if ui.button("Reset Inspector layout").clicked() {
                        self.layout.reset();
                        ui.close_menu();
                    }
                });
            });
        });
        if selected.is_none() {
            ui.weak("Select a body to inspect it.");
        }
        for group in self.layout.visible(cx) {
            let count = sections_in(group).filter(|&s| section_applies(s, cx)).count();
            ui.separator();
            let open = self.layout.is_open(group);
            ui.horizontal(|ui| {
                let title = egui::RichText::new(crate::inspector_groups::header(group, open, count)).strong();
                if ui.add(egui::Button::new(title).frame(false)).clicked() {
                    self.layout.set_open(group, !open);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let pinned = self.layout.is_pinned(group);
                    if ui
                        .selectable_label(pinned, "Pin")
                        .on_hover_text("Keep this group showing even when it has nothing for the selection.")
                        .clicked()
                    {
                        self.layout.set_pinned(group, !pinned);
                    }
                });
            });
            if !open {
                continue;
            }
            let mut any = false;
            for section in sections_in(group) {
                if !section_applies(section, cx) {
                    continue;
                }
                if any {
                    ui.separator();
                }
                any = true;
                self.draw_section(ui, doc, kernel, section, selected, &all);
            }
            if !any {
                ui.weak("Nothing here for this selection.");
            }
        }
        if self.layout != before {
            self.save_layout();
        }
    }

    fn draw_section(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &OcctKernel,
        section: crate::inspector_groups::Section,
        selected: Option<BodyId>,
        all: &[BodyId],
    ) {
        use crate::inspector_groups::Section;
        match section {
            Section::Align => {
                self.align.ui(ui, doc, kernel, all);
            }
            Section::Size => self.draw_body(ui, doc, kernel),
            Section::Measurements => self.draw_measurements(ui, doc, kernel),
            Section::Gear => self.gear.ui(ui, doc, kernel),
            Section::BatteryHolder => self.battery_holder.ui(ui, doc, kernel),
            Section::CableClips => self.cable_clips.ui(ui, doc, kernel),
            Section::Mold => {
                if let Some(id) = selected {
                    self.mold.ui(ui, doc, kernel, id);
                }
            }
            Section::Text => {
                if let Some(id) = selected {
                    self.text.ui(ui, doc, kernel, id);
                }
            }
            Section::MeasuredScale => {
                if let Some(id) = selected {
                    self.measured.ui(ui, doc, id);
                }
            }
            Section::History => {
                if let Some(id) = selected {
                    if self.history.ui(ui, doc, kernel, id) {
                        self.reset(doc);
                    }
                }
            }
            Section::Texture => {
                if let Some(id) = selected {
                    let texture = doc.texture(id);
                    let summary = texture_summary(texture.map(|t| (t.pattern.label(), t.depth)), crate::calm::is_full(ui.ctx()));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(summary);
                        if ui.button("Edit texture…").clicked() {
                            self.request = Some(crate::modeling::Request::SurfaceTexture);
                        }
                    });
                }
            }
            Section::TemplateSizes => {
                let count = crate::params::Params::read(doc).ui.len();
                if count > 0 {
                    ui.horizontal(|ui| {
                        ui.label(format!("Template sizes: {count}"));
                        if ui.button("Open Sizes").clicked() {
                            self.open_sizes = true;
                        }
                    });
                }
            }
        }
    }

    pub fn take_request(&mut self) -> Option<crate::modeling::Request> { self.request.take() }
    pub fn take_open_sizes(&mut self) -> bool { std::mem::take(&mut self.open_sizes) }

    fn draw_measurements(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &OcctKernel) {
        let Some(index) = self.index(doc) else { return };
        match kernel.evaluate(&doc.bodies()[index]).as_ref() {
            Ok(solid) => self.metrics(ui, solid, doc, kernel),
            Err(e) => {
                ui.colored_label(egui::Color32::LIGHT_RED, e);
            }
        }
    }

    fn draw_body(&mut self, ui: &mut egui::Ui, doc: &mut Document, kernel: &OcctKernel) {
        let ctx = ui.ctx().clone();
        let (enter, escape) = ctx.input(|input| {
            (
                input.key_pressed(egui::Key::Enter),
                input.key_pressed(egui::Key::Escape),
            )
        });
        let Some(index) = self.index(doc) else {
            ui.weak("Select a body to inspect it.");
            return;
        };
        let body = &doc.bodies()[index];
        // Only a block (with its holes and fillets) is set by its size. Bodies made
        // from an outline, turned, combined or hollowed show their overall size.
        let sized = body.profile().is_none()
            && body.profile_solid().is_none()
            && !matches!(body, Body::Imported { .. } | Body::ImportedMesh { .. })
            && !body.features().iter().any(|f| {
                matches!(
                    f,
                    Feature::Boolean { .. }
                        | Feature::Shell { .. }
                        | Feature::Push { .. }
                        | Feature::Draft { .. }
                )
            });
        if !sized {
            ui.strong("Overall size (mm)");
            match kernel.evaluate(body).as_ref() {
                Ok(solid) => {
                    overall_dimensions(ui, &solid.facts);
                    ui.weak("Shaped by its outline or other steps, so it isn't resized here.");
                    if let Some(lines) = crate::shape_tools::committed_pipe_sizing(body, solid) {
                        ui.collapsing("Pipe route sizing", |ui| {
                            crate::shape_tools::draw_pipe_sizing(ui, &lines);
                        });
                    }
                }
                Err(e) => {
                    ui.colored_label(egui::Color32::LIGHT_RED, e);
                }
            }
            return;
        }
        // These editable fields describe the recipe's base block, not material
        // added or reshaped by later features. Show committed evaluated bounds
        // separately so a boss extending beyond the block is not overlooked.
        let featured_block = !body.features().is_empty();
        ui.strong(if featured_block { "Base size (mm)" } else { "Size (mm)" });
        egui::Grid::new("dimensions").show(ui, |ui| {
            for (name, value) in ["Width", "Depth", "Height"]
                .into_iter()
                .zip(&mut self.fields)
            {
                ui.label(name);
                ui.add(egui::TextEdit::singleline(value).desired_width(66.0));
                ui.end_row();
            }
        });
        let candidate = self.candidate(&doc.bodies()[index]);
        if let Err(error) = candidate.as_ref() {
            ui.colored_label(egui::Color32::LIGHT_RED, *error);
        }
        let changed = candidate.as_ref() != Ok(&doc.bodies()[index]);
        ui.horizontal(|ui| {
            let apply = ui.add_enabled(changed && candidate.is_ok(), egui::Button::new("Apply"));
            let cancel = ui.add_enabled(changed, egui::Button::new("Cancel"));
            if escape || cancel.clicked() {
                self.reset(doc);
                ctx.memory_mut(|mem| {
                    if let Some(id) = mem.focused() {
                        mem.surrender_focus(id);
                    }
                });
            } else if candidate.is_ok() && (enter || apply.clicked()) {
                self.commit(doc);
                ctx.memory_mut(|mem| {
                    if let Some(id) = mem.focused() {
                        mem.surrender_focus(id);
                    }
                });
            }
        });
        // Re-read the index: Apply may have replaced the body.
        if featured_block {
            if let Some(index) = self.index(doc) {
                let shape = kernel.evaluate(&doc.bodies()[index]);
                ui.separator();
                match shape.as_ref() {
                    Ok(solid) if solid.facts.valid => {
                        ui.strong("Committed overall size (mm)");
                        overall_dimensions(ui, &solid.facts);
                    }
                    Ok(_) => {
                        ui.strong("Committed overall size (mm)");
                        ui.colored_label(egui::Color32::LIGHT_RED, "Overall size unavailable: invalid solid.");
                    }
                    Err(e) => {
                        ui.label("Committed overall size unavailable");
                        ui.colored_label(egui::Color32::LIGHT_RED, e);
                    }
                }
            }
        }
    }

    fn metrics(
        &mut self,
        ui: &mut egui::Ui,
        shape: &cad_occt::Evaluated,
        doc: &Document,
        kernel: &OcctKernel,
    ) {
        let facts = &shape.facts;
        ui.strong("Volume");
        ui.label(format!("{:.3} mm³", facts.volume));
        let full = crate::calm::is_full(ui.ctx());
        let shown = |line| full || !crate::inspector_groups::full_only(
            crate::inspector_groups::Section::Measurements,
            line,
        );
        if shown("balance point") {
            if let Some([x, y, z]) = shape.balance_point() {
                ui.strong("Balance point (mm)");
                ui.label(format!("X {x:.3} · Y {y:.3} · Z {z:.3}"));
                ui.checkbox(&mut self.show_balance_dot, "Show balance dot")
                    .on_hover_text("Assumes uniform density.");
            }
        }
        if shown("face counts") {
            ui.separator();
            ui.strong("Faces");
            ui.label(format!("{} planar · {} curved", facts.planar_faces, facts.faces - facts.planar_faces));
            if let Some(label) = self.face_label() { ui.label(label); }
            if shown("face area") && self.face.is_some_and(|(_, surface)| surface == Surface::Plane) {
                if let Some((_, face)) = self.selected_face() {
                    let area = shape.mesh.mesh.triangles.iter()
                        .zip(&shape.mesh.mesh.triangle_faces)
                        .filter(|(_, owner)| **owner == face)
                        .map(|(tri, _)| {
                            let points = tri.map(|i| shape.mesh.mesh.vertices[i]);
                            cad_model::triangle_area(points[0], points[1], points[2])
                        }).sum::<f64>();
                    ui.strong("Approximate face area");
                    ui.label(format!("{area:.2} mm²"));
                }
            }
            if let Some(label) = self.edge.and_then(|edge| edge.label(doc, kernel)) { ui.label(label); }
        }
    }
}

fn texture_summary(texture: Option<(&str, f64)>, full: bool) -> String {
    match texture {
        None => "Texture: none".into(),
        Some((pattern, depth)) if full => format!("Texture: {pattern} · {}", crate::units::mm(depth)),
        Some((pattern, _)) => format!("Texture: {pattern}"),
    }
}

/// Where a built CAD solid balances at uniform density, in world millimetres.
/// Imported meshes (no solids) and bodies without a usable volume have none.
pub(crate) fn balance_point(facts: &cad_plop::Facts) -> Option<Point> {
    let point = facts.volume_centroid;
    (facts.solids > 0
        && facts.volume.is_finite()
        && facts.volume > 0.
        && point.iter().all(|v| v.is_finite()))
    .then_some(point)
}

/// The evaluated bounds must be finite and ordered; never substitute recipe sizes
/// or silently clamp an invalid bound to zero.
fn overall_dimensions(ui: &mut egui::Ui, facts: &crate::engine_setting::ShapeFacts) {
    let dimensions: [f64; 3] = std::array::from_fn(|i| facts.upper[i] - facts.lower[i]);
    if dimensions.iter().any(|d| !d.is_finite() || *d < 0.) {
        ui.colored_label(egui::Color32::LIGHT_RED, "Overall size unavailable: invalid bounds.");
        return;
    }
    egui::Grid::new("overall").show(ui, |ui| {
        for (name, dimension) in ["Width", "Depth", "Height"].into_iter().zip(dimensions) {
            ui.label(name);
            ui.label(crate::units::mm(dimension));
            ui.end_row();
        }
    });
}

#[cfg(test)]
mod inspector_display_tests {
    #[test]
    fn overall_dimension_format_uses_compact_metric_values() {
        assert_eq!(crate::units::mm(60.), "60 mm");
        assert_eq!(crate::units::mm(60.5), "60.5 mm");
    }

    #[test]
    fn texture_summary_shows_none_simple_pattern_and_full_depth() {
        assert_eq!(super::texture_summary(None, false), "Texture: none");
        assert_eq!(super::texture_summary(Some(("knurl", 0.6)), false), "Texture: knurl");
        assert_eq!(super::texture_summary(Some(("knurl", 0.6)), true), "Texture: knurl · 0.6 mm");
    }

    #[test]
    fn template_size_row_is_hidden_without_params_and_counts_available_controls() {
        let no_template = crate::inspector_groups::Context::default();
        let with_template = crate::inspector_groups::Context { template_sizes: 1, ..no_template };
        assert!(!crate::inspector_groups::section_applies(crate::inspector_groups::Section::TemplateSizes, no_template));
        assert!(crate::inspector_groups::section_applies(crate::inspector_groups::Section::TemplateSizes, with_template));
    }
}

/// Inspector measurements come from the committed body's cached Open CASCADE solid.
pub fn solid_summary(body: &Body, kernel: &dyn Plop) -> Vec<String> {
    if let Body::ImportedMesh { facets, .. } = body {
        return vec![
            format!("Imported STL mesh: {} triangles", facets.triangles().len()),
            if facets.printable() { "Closed mesh for printing".into() }
            else { "Repair this mesh before printing".into() },
        ];
    }
    let yes_no = |flag: bool| if flag { "yes" } else { "no" };
    match kernel.facts(body).and_then(|f| kernel.mesh(body).map(|m| (f, m))) {
        Err(error) => vec![format!("Open CASCADE error: {error}")],
        Ok((f, mesh)) => {
            let f = &f;
            let mut faces = format!(
                "Faces {}: {} planar, {} cylindrical",
                f.faces, f.planar_faces, f.cylindrical_faces
            );
            if f.other_faces > 0 {
                faces += &format!(", {} other", f.other_faces);
            }
            vec![
                format!("Open CASCADE {} solid", f.version),
                format!("Volume {:.6} mm³", f.volume),
                faces,
                format!("Edges: {} line, {} circle", f.line_edges, f.circle_edges),
                format!("Valid solid: {}", yes_no(f.valid && f.solids == 1)),
                format!(
                    "Mesh manifold: {} ({} triangles)",
                    yes_no(f.manifold),
                    mesh.triangles.len()
                ),
            ]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine_setting::Kernel;

    #[test]
    fn a_face_with_another_selected_body_is_not_a_single_face() {
        let doc = cad_io::decode(cad_io::DEMO).unwrap();
        let mut inspector = Inspector::default();
        let face = (doc.id_at(0).unwrap(), FaceId(0));
        let other = doc.id_at(1).unwrap();
        inspector.select(&doc, Some((face, Surface::Plane)));
        assert_eq!(inspector.single_face(), Some(face));
        inspector.toggle_body(&doc, other);
        assert_eq!(inspector.single_face(), None);
        inspector.toggle_body(&doc, other);
        assert_eq!(inspector.single_face(), Some(face));
    }

    #[test]
    fn balance_dot_requires_an_enabled_visible_solid_selection() {
        let solid = Body::new([0.; 3], [2.; 3]).unwrap();
        let (a, b, c, d) = ([0.; 3], [2., 0., 0.], [0., 2., 0.], [0., 0., 2.]);
        let stl = Body::imported_mesh([[a, c, b], [a, b, d], [a, d, c], [b, c, d]]).unwrap();
        let kernel = crate::test_engine::kernel();
        let mesh = kernel.evaluate(&stl);
        assert!(mesh.as_ref().as_ref().unwrap().facts.volume > 0.);
        let doc = Document::from_bodies(vec![solid, stl]);
        let shown: Vec<_> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let mut inspector = Inspector::default();
        let solid_id = shown[0].0;

        inspector.select_body(&doc, solid_id);
        assert_eq!(inspector.balance_dot(&shown, &kernel), None);

        inspector.show_balance_dot = true;
        let (id, point) = inspector.balance_dot(&shown, &kernel).unwrap();
        assert_eq!(id, solid_id);
        assert!(point.into_iter().all(|v| (v - 1.).abs() < 1e-8));
        assert_eq!(inspector.balance_dot(&shown[1..], &kernel), None);

        inspector.select_body(&doc, shown[1].0);
        assert_eq!(inspector.balance_dot(&shown, &kernel), None);
    }

    #[test]
    fn bracket_preview_commit_cancel_and_export() {
        let mut doc = cad_io::decode(cad_io::DEMO).unwrap();
        let mut editor = Inspector::default();
        editor.select(
            &doc,
            Some(((doc.id_at(1).unwrap(), FaceId(0)), Surface::Plane)),
        );
        assert_eq!(editor.fields, ["6", "32", "28"]);
        let original_id = editor.selected;
        editor.fields[2] = "40".into();
        assert_eq!(editor.preview(&doc)[1].size()[2], 40.0);
        assert_eq!(doc.bodies()[1].size()[2], 28.0);
        editor.commit(&mut doc);
        assert!(doc.undo());
        assert_eq!(doc.bodies()[1].size()[2] + 5.0, 33.0);
        assert!(doc.redo());
        assert_eq!(doc.bodies()[1].size()[2] + 5.0, 45.0);
        assert_eq!(doc.id_at(1), original_id);
        editor.fields[2] = "50".into();
        assert_eq!(editor.preview(&doc)[1].size()[2], 50.0);
        editor.reset(&doc);
        for bad in ["0", "-1", "abc", "NaN", "inf", "1e-300"] {
            editor.fields[2] = bad.into();
            assert!(editor.candidate(&doc.bodies()[1]).is_err());
            editor.commit(&mut doc);
            assert_eq!(doc.bodies()[1].size()[2], 40.0);
        }
        let mut scene = Vec::new();
        cad_io::encode(&doc, &mut scene).unwrap();
        let reopened = cad_io::decode(std::str::from_utf8(&scene).unwrap()).unwrap();
        assert_eq!(reopened.bodies()[0].size(), [60., 32., 5.]);
        let mut obj = Vec::new();
        // Export both boxes through the same kernel as the viewport.
        cad_io::write_obj(&reopened, &crate::test_engine::kernel(), &mut obj).unwrap();
        let obj = std::str::from_utf8(&obj).unwrap();
        assert_eq!(
            obj.lines().filter(|line| line.starts_with("v ")).count(),
            16
        );
        assert_eq!(
            obj.lines().filter(|line| line.starts_with("f ")).count(),
            24
        );
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for line in obj
            .split_once("o Body_2\n")
            .unwrap()
            .1
            .lines()
            .filter_map(|line| line.strip_prefix("v "))
        {
            for (axis, number) in line.split_whitespace().enumerate() {
                let v: f64 = number.parse().unwrap();
                min[axis] = min[axis].min(v);
                max[axis] = max[axis].max(v);
            }
        }
        assert_eq!(min, [0., 0., 5.]);
        assert_eq!(max, [6., 32., 45.]);
        assert!(doc.undo());
        assert!(!doc.undo());
        doc.resize(original_id.unwrap(), [6., 32., 35.]).unwrap();
        assert!(!doc.redo());
    }

    fn drawn_labels(editor: &mut Inspector, doc: &mut Document, kernel: &Kernel) -> Vec<String> {
        fn labels(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.job.text.clone()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| labels(shape, out)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 1000.))),
            ..Default::default()
        };
        // Grid performs a sizing pass on the first frame; inspect the settled paint.
        let _ = ctx.run(raw_input.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| editor.draw_body(ui, doc, kernel));
        });
        let output = ctx.run(raw_input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| editor.draw_body(ui, doc, kernel));
        });
        let mut result = Vec::new();
        for clipped in &output.shapes {
            labels(&clipped.shape, &mut result);
        }
        result
    }

    #[test]
    fn saved_round_pipe_has_route_sizing_in_inspector() {
        use cad_model::{Curve, Motion};
        let path = vec![
            Curve::Line { a: [0.,0.,0.], b: [2.,0.,0.] },
            Curve::Arc { centre: [2.,5.,0.], normal: [0.,0.,1.], start: [2.,0.,0.], end: [7.,5.,0.] },
            Curve::Line { a: [7.,5.,0.], b: [7.,7.,0.] },
        ];
        let pipe = Body::round_sweep(path, 8., 1.).unwrap();
        let moved = pipe.moved(&Motion::rotation(2, 90., [0.; 3])).unwrap()
            .moved(&Motion::translation([20., 30., 5.])).unwrap();
        let direct = Body::round_sweep(vec![Curve::Line { a: [5.,5.,10.], b: [35.,5.,15.] }], 8., 1.).unwrap();
        let solid = Body::round_sweep(vec![Curve::Line { a: [5.,5.,10.], b: [35.,5.,15.] }], 8., 0.).unwrap();
        let spline = Body::round_sweep(vec![Curve::Bezier {
            a: [0.,0.,0.], c1: [10.,0.,0.], c2: [20.,5.,0.], b: [30.,5.,0.],
        }], 2., 0.25).unwrap();
        let doc = Document::from_bodies(vec![pipe, moved, direct, solid, spline]);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let mut reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(reopened.bodies(), doc.bodies());
        let before = reopened.bodies().to_vec();
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut editor = Inspector::default();
            for (index, expected_length, inside) in [
                (0, "Centreline length: 11.854 mm", "Inside diameter: 6.000 mm"),
                (1, "Centreline length: 11.854 mm", "Inside diameter: 6.000 mm"),
                (2, "Centreline length: 30.414 mm", "Inside diameter: 6.000 mm"),
                (3, "Centreline length: 30.414 mm", "Inside diameter: none (solid)"),
                (4, "Centreline length: exact length unavailable for this path", "Inside diameter: 1.500 mm"),
            ] {
                let evaluated = kernel.evaluate(&reopened.bodies()[index]);
                let actual = evaluated.as_ref().as_ref().unwrap();
                assert!(actual.facts.valid && actual.mesh.manifold);
                let report = crate::shape_tools::committed_pipe_sizing(&reopened.bodies()[index], actual).unwrap();
                assert_eq!(report[0], expected_length);
                assert_eq!(report[2], inside);
                assert!(report.contains(&format!("Solid volume: {:.3} mm³", actual.facts.volume)));
                editor.select_body(&reopened, reopened.id_at(index).unwrap());
                let labels = drawn_labels(&mut editor, &mut reopened, &kernel);
                assert!(labels.iter().any(|s| s == "Pipe route sizing"), "{engine:?} {index}: {labels:?}");
            }
            // Show and explicitly copy the rounded, rigidly moved, reopened
            // pipe using actual egui controls, without editing its recipe.
            editor.select_body(&reopened, reopened.id_at(1).unwrap());
            let ctx = egui::Context::default();
            let frame = |editor: &mut Inspector, doc: &mut Document, events: Vec<egui::Event>| {
                ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 1000.))),
                    events, ..Default::default()
                }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| editor.draw_body(ui, doc, &kernel)); })
            };
            fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() / 2.),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                    _ => None,
                }
            }
            let click = |editor: &mut Inspector, doc: &mut Document, label: &str| {
                let out = frame(editor, doc, vec![]);
                assert!(out.platform_output.copied_text.is_empty());
                let pos = out.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap_or_else(|| panic!("Missing {label}"));
                let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
                frame(editor, doc, vec![egui::Event::PointerMoved(pos), press(true)]);
                frame(editor, doc, vec![press(false)])
            };
            frame(&mut editor, &mut reopened, vec![]);
            click(&mut editor, &mut reopened, "Pipe route sizing");
            // Let the collapsing header settle before the button click.
            let mut out = frame(&mut editor, &mut reopened, vec![]);
            for _ in 0..20 { out = frame(&mut editor, &mut reopened, vec![]); }
            assert!(out.shapes.iter().any(|s| find(&s.shape, "Centreline length: 11.854 mm").is_some()));
            let copied = click(&mut editor, &mut reopened, "Copy pipe sizing").platform_output.copied_text;
            assert!(copied.contains("Centreline length: 11.854 mm"));
            assert!(copied.contains("Inside diameter: 6.000 mm"));
            assert!(copied.contains("cut allowance"));
            assert_eq!(reopened.bodies(), before);
            assert_eq!(reopened.history_depth(), 0);
        }
    }

    #[test]
    fn inspector_does_not_label_modified_or_ambiguous_sweeps_as_round_pipes() {
        use cad_model::{BooleanOp, Curve, Profile, ProfileSolid};
        let line = vec![Curve::Line { a: [0.,0.,0.], b: [30.,0.,0.] }];
        let rod = Body::round_sweep(line.clone(), 8., 0.).unwrap();
        let modified = rod.clone().with_feature(Feature::Boolean {
            op: BooleanOp::Union,
            body: Box::new(Body::extrude_rectangle([10.,-2.,2.], 5.,4.,5.).unwrap()),
        }).unwrap();
        let off_centre = Body::round_sweep(vec![Curve::Line { a: [0.,1.,0.], b: [30.,1.,0.] }], 2., 0.).unwrap();
        let ambiguous = rod.with_feature(Feature::Boolean { op: BooleanOp::Subtract, body: Box::new(off_centre) }).unwrap();
        let corners = [[0.,-2.,-2.], [0.,2.,-2.], [0.,2.,2.], [0.,-2.,2.]];
        let unrelated = Body::from_profile_solid(ProfileSolid::Sweep {
            profile: Profile {
                normal: [1.,0.,0.],
                curves: (0..4).map(|i| Curve::Line { a: corners[i], b: corners[(i+1)%4] }).collect(),
            },
            path: line,
        }).unwrap();
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut doc = Document::from_bodies(vec![modified.clone(), ambiguous.clone(), unrelated.clone()]);
            let mut editor = Inspector::default();
            for index in 0..3 {
                let actual = kernel.evaluate(&doc.bodies()[index]);
                let actual = actual.as_ref().as_ref().unwrap();
                assert!(actual.facts.valid && actual.mesh.manifold, "{engine:?} {index}");
                assert!(crate::shape_tools::committed_pipe_sizing(&doc.bodies()[index], actual).is_none());
                editor.select_body(&doc, doc.id_at(index).unwrap());
                assert!(drawn_labels(&mut editor, &mut doc, &kernel).iter().all(|s| s != "Pipe route sizing"));
            }
            assert_eq!(doc.history_depth(), 0);
        }
    }

    #[test]
    fn inspector_distinguishes_committed_overall_size_from_editable_base_size() {
        use cad_model::{Curve, Profile};
        let points = [[40., 0., 0.], [40., 30., 0.], [40., 30., 20.], [40., 0., 20.]];
        let extended = Body::new([0.; 3], [40., 30., 20.]).unwrap().drawn()
            .with_feature(Feature::Extrude {
                profile: Profile {
                    normal: [1., 0., 0.],
                    curves: (0..4).map(|i| Curve::Line { a: points[i], b: points[(i + 1) % 4] }).collect(),
                },
                distance: 100.,
            }).unwrap();
        let block = Body::new([0.; 3], [40., 30., 20.]).unwrap();
        let drilled = block.clone().drill_through([0.5, 0.5], 2.).unwrap();
        let z = [0., 0., 1.];
        let invalid = block.clone().drawn().with_feature(Feature::Extrude {
            profile: Profile { normal: z, curves: vec![Curve::Circle {
                centre: [60., 60., 20.], normal: z, radius: 2.,
            }] }, distance: 5.,
        }).unwrap();
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let evaluation = kernel.evaluate(&extended);
            assert!((evaluation.as_ref().as_ref().unwrap().facts.upper[0] - 140.).abs() < 1e-6);
            let mut doc = Document::from_bodies(vec![extended.clone(), block.clone(), drilled.clone(), invalid.clone()]);
            let mut editor = Inspector::default();
            editor.select_body(&doc, doc.id_at(0).unwrap());
            assert_eq!(editor.fields, ["40", "30", "20"]);
            // A draft base width must not silently change the displayed committed size.
            editor.fields[0] = "50".into();
            let labels = drawn_labels(&mut editor, &mut doc, &kernel);
            assert!(labels.contains(&"Base size (mm)".to_string()), "{labels:?}");
            assert!(labels.contains(&"Committed overall size (mm)".to_string()), "{labels:?}");
            assert!(labels.contains(&"140 mm".to_string()), "{labels:?}");
            assert!(std::rc::Rc::ptr_eq(&evaluation, &kernel.evaluate(&extended)));
            for i in [1, 2] {
                editor.select_body(&doc, doc.id_at(i).unwrap());
                let labels = drawn_labels(&mut editor, &mut doc, &kernel);
                assert!(labels.contains(&"Size (mm)".to_string()));
                assert!(!labels.contains(&"Base size (mm)".to_string()));
                assert!(!labels.contains(&"Committed overall size (mm)".to_string()));
            }
            assert!(kernel.evaluate(&invalid).is_err());
            editor.select_body(&doc, doc.id_at(3).unwrap());
            let labels = drawn_labels(&mut editor, &mut doc, &kernel);
            assert!(labels.contains(&"Committed overall size unavailable".to_string()), "{labels:?}");
            assert!(!labels.contains(&"40.000".to_string()));
            assert_eq!(doc.bodies(), &[extended.clone(), block.clone(), drilled.clone(), invalid.clone()]);
            assert_eq!(doc.history_depth(), 0);
        }
    }

    #[test]
    fn drilled_block_inspector_reports_the_occt_solid() {
        let doc = cad_io::decode(include_str!("../../../examples/drilled-block.cadscene")).unwrap();
        let kernel = crate::test_engine::kernel();
        let mut editor = Inspector::default();
        editor.select(
            &doc,
            Some(((doc.id_at(0).unwrap(), FaceId(0)), Surface::Plane)),
        );
        assert_eq!(editor.fields, ["20", "10", "8"]);
        let lines = solid_summary(&doc.bodies()[editor.index(&doc).unwrap()], &kernel);
        println!("{lines:#?}");
        assert_eq!(lines[0], "Open CASCADE 7.8.1 solid");
        assert_eq!(lines[1], "Volume 1499.469035 mm³");
        assert_eq!(lines[2], "Faces 7: 6 planar, 1 cylindrical");
        assert_eq!(lines[3], "Edges: 12 line, 2 circle");
        assert_eq!(lines[4], "Valid solid: yes");
        assert!(lines[5].starts_with("Mesh manifold: yes"), "{}", lines[5]);
        // Redrawing the inspector reads the cache.
        solid_summary(&doc.bodies()[0], &kernel);
        // OBJ export uses the same cached OCCT mesh, not the analytic one.
        let mut obj = Vec::new();
        cad_io::write_obj(&doc, &kernel, &mut obj).unwrap();
        let obj = std::str::from_utf8(&obj).unwrap();
        let cached = kernel.evaluate(&doc.bodies()[0]);
        let mesh = &cached.as_ref().as_ref().unwrap().mesh.mesh;
        assert_eq!(
            obj.lines().filter(|l| l.starts_with("v ")).count(),
            mesh.vertices.len()
        );
        assert_eq!(
            obj.lines().filter(|l| l.starts_with("f ")).count(),
            mesh.triangles.len()
        );
        assert_ne!(
            mesh.vertices.len(),
            768,
            "analytic bore mesh has 768 vertices"
        );
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in &mesh.vertices {
            for axis in 0..3 {
                low[axis] = low[axis].min(p[axis]);
                high[axis] = high[axis].max(p[axis]);
            }
        }
        assert_eq!((low, high), ([0., 0., 0.], [20., 10., 8.]));
        assert_eq!(kernel.booleans(), 1);
    }
}
