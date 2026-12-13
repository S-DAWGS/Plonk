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
        let cx = Context { bodies: all.len() };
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
                    if ui.button("Reset layout").clicked() {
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
            ui.separator();
            let open = self.layout.is_open(group);
            ui.horizontal(|ui| {
                let arrow = if open { "▾" } else { "▸" };
                let title = egui::RichText::new(format!("{arrow} {}", group.name())).strong();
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
        }
    }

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
                    let low = solid.facts.lower;
                    let high = solid.facts.upper;
                    egui::Grid::new("overall").show(ui, |ui| {
                        for (i, name) in ["Width", "Depth", "Height"].into_iter().enumerate() {
                            ui.label(name);
                            ui.label(format!("{:.3}", (high[i] - low[i]).max(0.)));
                            ui.end_row();
                        }
                    });
                    ui.weak("Shaped by its outline or other steps, so it isn't resized here.");
                }
                Err(e) => {
                    ui.colored_label(egui::Color32::LIGHT_RED, e);
                }
            }
            return;
        }
        ui.strong("Size (mm)");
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
        if let Some([x, y, z]) = shape.balance_point() {
            ui.strong("Balance point (mm)");
            ui.label(format!("X {x:.3} · Y {y:.3} · Z {z:.3}"));
            ui.checkbox(&mut self.show_balance_dot, "Show balance dot")
                .on_hover_text("Assumes uniform density.");
        }
        ui.separator();
        ui.strong("Faces");
        ui.label(format!(
            "{} planar · {} curved",
            facts.planar_faces,
            facts.faces - facts.planar_faces
        ));
        if let Some(label) = self.face_label() {
            ui.label(label);
        }
        if self.face.is_some_and(|(_, surface)| surface == Surface::Plane) {
            if let Some((_, face)) = self.selected_face() {
                let area = shape.mesh.mesh.triangles.iter()
                    .zip(&shape.mesh.mesh.triangle_faces)
                    .filter(|(_, owner)| **owner == face)
                    .map(|(tri, _)| {
                        let points = tri.map(|i| shape.mesh.mesh.vertices[i]);
                        cad_model::triangle_area(points[0], points[1], points[2])
                    })
                    .sum::<f64>();
                ui.strong("Approximate face area");
                ui.label(format!("{area:.2} mm²"));
            }
        }
        if let Some(label) = self.edge.and_then(|edge| edge.label(doc, kernel)) {
            ui.label(label);
        }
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
