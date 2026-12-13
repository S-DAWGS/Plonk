//! Scene-local mesh references. They never enter the OCCT or export body lists.
#[path = "scan_mesh.rs"]
pub(crate) mod mesh;

use crate::camera::View;
use cad_model::{Body, BooleanOp, Curve, Document, Feature, Point, Profile};
use cad_occt::OcctKernel;
use egui::{Color32, Pos2, Rect};
use std::{fs::File, io::BufReader, path::Path};

struct Reference {
    name: String,
    mesh: mesh::Mesh,
    declared: Option<Point>,
    warning: Option<String>,
}

pub struct Scans {
    items: Vec<Reference>,
    selected: usize,
    layer: Option<usize>,
    clearance: f64,
    wall: f64,
    case: CaseOptions,
    measuring: bool,
    points: [Option<Point>; 2],
    error: Option<String>,
}

impl Default for Scans {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            selected: 0,
            layer: None,
            clearance: 1.,
            wall: 2.,
            case: CaseOptions::default(),
            measuring: false,
            points: [None; 2],
            error: None,
        }
    }
}

#[cfg(target_os = "macos")]
pub fn choose(
    window: &winit::window::Window,
    events: winit::event_loop::EventLoopProxy<crate::AppEvent>,
) {
    let dialog = rfd::AsyncFileDialog::new()
        .set_parent(window)
        .add_filter(
            "Select a scan and its optional JSON",
            &["obj", "ply", "json"],
        )
        .pick_files();
    // AppKit presents a sheet on the main thread. Wait off-thread so dismissing
    // it never re-enters the winit handler while the handler is still running.
    std::thread::spawn(move || {
        if let Some(files) = pollster::block_on(dialog) {
            let paths = files.iter().map(|file| file.path().to_owned()).collect();
            let _ = events.send_event(crate::AppEvent::Scan(paths));
        }
    });
}

impl Scans {
    #[cfg(any(target_os = "macos", test))]
    pub fn import_paths(
        &mut self,
        paths: &[std::path::PathBuf],
        doc: &mut Document,
        camera: &mut crate::camera::Camera,
    ) -> String {
        let mut meshes = paths.iter().filter(|path| {
            path.extension()
                .and_then(|value| value.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("obj") || ext.eq_ignore_ascii_case("ply")
                })
        });
        let Some(path) = meshes.next() else {
            return "Select an OBJ or PLY mesh.".into();
        };
        if meshes.next().is_some() {
            return "Select one OBJ or PLY mesh and its optional JSON sidecar.".into();
        }
        let sidecar = path.with_extension("json");
        if paths.iter().any(|p| p != path && p != &sidecar) {
            return "Select the JSON with the same base name as the mesh.".into();
        }
        match self.load(path, &sidecar, doc, camera) {
            Ok(()) => format!(
                "Imported {} on Scans  ·  locked reference",
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
            Err(e) => format!("Couldn't import scan: {e}"),
        }
    }

    fn load(
        &mut self,
        path: &Path,
        sidecar: &Path,
        doc: &mut Document,
        camera: &mut crate::camera::Camera,
    ) -> Result<(), String> {
        let mesh = mesh::Mesh::read(
            BufReader::new(File::open(path).map_err(|e| e.to_string())?),
            path.extension().and_then(|s| s.to_str()).unwrap_or(""),
        )?;
        let (declared, warning) = match read_scan_sidecar(sidecar, 64 * 1024) {
            Ok(size) => (size, None),
            Err(error) => (None, Some(error)),
        };
        *camera = crate::camera::Camera {
            focus: Some((
                std::array::from_fn(|i| (mesh.low[i] + mesh.high[i]) * 0.5),
                mesh.size().into_iter().fold(1., f64::max) * 0.64,
            )),
            ..Default::default()
        };
        self.selected = self.items.len();
        self.items.push(Reference {
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            mesh,
            declared,
            warning,
        });
        let layer = self
            .layer
            .or_else(|| doc.layers().iter().position(|l| l.name == "Scans"))
            .unwrap_or_else(|| doc.add_layer("Scans"));
        self.layer = Some(layer);
        if let Some(group) = doc.layer_mut(layer) {
            group.visible = true;
            group.locked = true;
        }
        self.measuring = false;
        self.points = [None; 2];
        Ok(())
    }

    pub fn inspector(&mut self, ui: &mut egui::Ui, doc: &mut Document, kernel: &OcctKernel) {
        if self.items.is_empty() {
            return;
        }
        ui.separator();
        crate::units::section_header(ui, "Scans");
        let mut visible = self.visible(doc);
        ui.horizontal(|ui| {
            if ui.checkbox(&mut visible, "Show layer").changed() {
                if let Some(layer) = self.layer.and_then(|i| doc.layer_mut(i)) {
                    layer.visible = visible;
                }
            }
            ui.label("Locked references");
        });
        let selection = self.selected;
        egui::ComboBox::from_id_source("reference scans")
            .selected_text(&self.items[selection].name)
            .show_ui(ui, |ui| {
                for (i, scan) in self.items.iter().enumerate() {
                    ui.selectable_value(&mut self.selected, i, &scan.name);
                }
            });
        if selection != self.selected || !visible {
            self.points = [None; 2];
            self.measuring = false;
        }
        let reference = &self.items[self.selected];
        let dimensions = reference.mesh.size();
        ui.label(format!("Mesh size  {}", dimensions_text(dimensions)));
        if let Some(size) = reference.declared {
            ui.label(format!("Scanner size  {}", dimensions_text(size)));
            if size
                .iter()
                .zip(dimensions)
                .any(|(&a, b)| (a - b).abs() > 0.1_f64.max(a * 0.02))
            {
                ui.colored_label(
                    Color32::GOLD,
                    "Scale mismatch. Check units before making a box.",
                );
            }
        }
        if let Some(warning) = &reference.warning {
            ui.colored_label(Color32::GOLD, warning);
        }
        let remove = ui
            .horizontal(|ui| {
                ui.add_enabled_ui(visible, |ui| {
                    ui.toggle_value(&mut self.measuring, "Measure scan");
                });
                ui.button("Remove reference").clicked()
            })
            .inner;
        match self.points {
            [Some(a), Some(b)] => {
                let distance = glam::DVec3::from_array(a).distance(glam::DVec3::from_array(b));
                ui.label(format!("Point to point  {} mm", format_mm(distance)));
            }
            [Some(_), None] if self.measuring => {
                ui.label("Click the second scan point.");
            }
            _ if self.measuring => {
                ui.label("Click a scan point in the viewport.");
            }
            _ => {}
        }
        ui.collapsing("Box around scan", |ui| {
            ui.horizontal(|ui| {
                ui.label("Clearance");
                ui.add(
                    egui::DragValue::new(&mut self.clearance)
                        .speed(0.1)
                        .clamp_range(0.0..=1000.)
                        .suffix(" mm"),
                );
            });
            ui.horizontal(|ui| {
                ui.label("Wall");
                ui.add(
                    egui::DragValue::new(&mut self.wall)
                        .speed(0.1)
                        .clamp_range(0.01..=1000.)
                        .suffix(" mm"),
                );
            });
            ui.checkbox(&mut self.case.lid, "Lid that drops in")
                .on_hover_text("A flat lid with a lip that fits inside the top, printed beside the box");
            ui.horizontal_wrapped(|ui| {
                ui.label("Cable hole");
                ui.selectable_value(&mut self.case.cable, None, "None");
                for (k, name) in CABLE_SIDES.iter().enumerate() {
                    ui.selectable_value(&mut self.case.cable, Some(k), *name);
                }
            });
            if self.case.cable.is_some() {
                ui.horizontal(|ui| {
                    ui.label("Size");
                    ui.add(egui::DragValue::new(&mut self.case.cable_d).speed(0.1).clamp_range(1.0..=100.).suffix(" mm"));
                    ui.label("up from the floor");
                    ui.add(egui::DragValue::new(&mut self.case.cable_z).speed(0.1).clamp_range(0.0..=1000.).suffix(" mm"));
                });
            }
            let label = if self.case.lid || self.case.cable.is_some() { "Create case" } else { "Create open-top box" };
            if ui.button(label).clicked() {
                let gap = crate::calibration::current().fit_gap.map_or(0.2, |g| g / 2.);
                self.error = match case_around(
                    reference.mesh.low,
                    reference.mesh.high,
                    self.clearance,
                    self.wall,
                    self.case,
                    gap,
                ) {
                    Ok(pieces) => {
                        let bad = pieces
                            .iter()
                            .find_map(|(_, b)| kernel.evaluate(b).as_ref().as_ref().err().cloned());
                        match bad {
                            Some(error) => Some(error),
                            None => {
                                for (name, body) in pieces {
                                    let id = doc.next_body_id();
                                    doc.add(body);
                                    let mut info = doc.body_info(id);
                                    info.name = name;
                                    doc.set_body_info(id, info);
                                }
                                self.measuring = false;
                                None
                            }
                        }
                    }
                    Err(error) => Some(error.into()),
                };
            }
            if let Some(error) = &self.error {
                ui.colored_label(Color32::LIGHT_RED, error);
            }
        });
        if remove {
            self.items.remove(self.selected);
            self.selected = self.selected.min(self.items.len().saturating_sub(1));
            self.points = [None; 2];
            self.error = None;
            self.measuring = false;
        }
    }

    pub fn cancel_measure(&mut self) {
        self.measuring = false;
    }

    fn visible(&self, doc: &Document) -> bool {
        self.layer
            .and_then(|i| doc.layers().get(i))
            .is_some_and(|layer| layer.visible)
    }

    pub fn click(&mut self, p: Pos2, rect: Rect, view: View, doc: &Document) -> bool {
        if !self.measuring || !self.visible(doc) || !rect.contains(p) {
            return false;
        }
        let Some(scan) = self.items.get(self.selected) else {
            return false;
        };
        let mut nearest: Option<(Point, f32, f32)> = None;
        for &point in &scan.mesh.points {
            let projected = view.project(point);
            let distance = to_screen(rect, projected).distance(p);
            if !(0.0..1.0).contains(&projected[2]) || distance > 14. {
                continue;
            }
            if nearest.is_none_or(|(_, d, z)| {
                distance < d - 0.5 || ((distance - d).abs() <= 0.5 && projected[2] < z)
            }) {
                nearest = Some((point, distance, projected[2]));
            }
        }
        if let Some((point, _, _)) = nearest {
            self.points = match self.points {
                [Some(a), None] => [Some(a), Some(point)],
                _ => [Some(point), None],
            };
        }
        true
    }

    pub fn draw(&self, ctx: &egui::Context, rect: Rect, view: View, doc: &Document) {
        if self.items.is_empty() || !self.visible(doc) {
            return;
        }
        let painter = ctx
            .layer_painter(egui::LayerId::background())
            .with_clip_rect(rect);
        let mut faces = Vec::new();
        let mut mesh = egui::Mesh::default();
        for scan in &self.items {
            // Cap display complexity. Measurement still uses all original vertices.
            let step = scan.mesh.triangles.len().div_ceil(100_000).max(1);
            let projected: Vec<_> = scan.mesh.points.iter().map(|&p| view.project(p)).collect();
            if scan.mesh.triangles.is_empty() {
                for &p in projected
                    .iter()
                    .step_by(projected.len().div_ceil(35_000).max(1))
                {
                    if (0.0..1.0).contains(&p[2]) {
                        painter.circle_filled(
                            to_screen(rect, p),
                            1.4,
                            Color32::from_rgba_unmultiplied(95, 220, 220, 145),
                        );
                    }
                }
            }
            for triangle in scan.mesh.triangles.iter().step_by(step) {
                let [a, b, c] = triangle.map(|i| projected[i]);
                if [a, b, c].iter().any(|p| !(0.0..1.0).contains(&p[2])) {
                    continue;
                }
                let normal = (glam::Vec3::from(b) - glam::Vec3::from(a))
                    .cross(glam::Vec3::from(c) - glam::Vec3::from(a))
                    .normalize_or_zero();
                let light = normal.dot(glam::Vec3::new(-0.3, 0.4, 0.86)).abs();
                let color =
                    Color32::from_rgba_unmultiplied(67, (110. + 95. * light) as u8, 209, 98);
                faces.push((a[2] + b[2] + c[2], [a, b, c], color));
            }
        }
        faces.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        for (_, triangle, color) in faces {
            let base = mesh.vertices.len() as u32;
            for p in triangle {
                mesh.colored_vertex(to_screen(rect, p), color);
            }
            mesh.add_triangle(base, base + 1, base + 2);
        }
        if !mesh.is_empty() {
            painter.add(egui::Shape::mesh(mesh));
        }
        let marks = self
            .points
            .map(|point| point.map(|p| to_screen(rect, view.project(p))));
        if let [Some(a), Some(b)] = marks {
            painter.line_segment([a, b], (2.0, Color32::GOLD));
        }
        for p in marks.into_iter().flatten() {
            painter.circle_filled(p, 4., Color32::GOLD);
        }
        if self.measuring
            && ctx
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| rect.contains(p))
        {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
    }
}

fn to_screen(rect: Rect, [x, y, _]: [f32; 3]) -> Pos2 {
    egui::pos2(
        rect.center().x + x * rect.width() * 0.5,
        rect.center().y - y * rect.height() * 0.5,
    )
}

fn format_mm(value: f64) -> String {
    format!("{value:.3}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn dimensions_text(p: Point) -> String {
    format!(
        "{} × {} × {} mm",
        format_mm(p[0]),
        format_mm(p[1]),
        format_mm(p[2])
    )
}

fn read_scan_sidecar(path: &Path, max_bytes: u64) -> Result<Option<Point>, String> {
    // Open first: a sandbox can allow looking at the file but refuse reading it,
    // and the limited reader below no longer says which error it was.
    match File::open(path) {
        Ok(_) => cad_io::read_text_limited(path, max_bytes)
            .map_err(|error| format!("Couldn't read scan JSON: {error}"))
            .and_then(|text| declared_size(&text).map(Some).map_err(str::to_owned)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            Err("Select the OBJ or PLY and its JSON together to check scale.".into())
        }
        Err(error) => Err(format!("Couldn't read scan JSON: {error}")),
    }
}

/// The documented scanner sidecar has one size_mm array. Other fields are
/// optional and may be extended without changing desktop import.
fn declared_size(text: &str) -> Result<Point, &'static str> {
    let raw = text
        .split_once("\"size_mm\"")
        .and_then(|(_, body)| body.trim_start().strip_prefix(':'))
        .and_then(|body| body.trim_start().strip_prefix('['))
        .and_then(|body| body.split_once(']'))
        .map(|(size, _)| size)
        .ok_or("Scan JSON has no size_mm array")?;
    let problem = "Scan JSON needs three finite, nonnegative dimensions in mm";
    let mut numbers = raw.split(',');
    let mut size = [0.; 3];
    for dimension in &mut size {
        *dimension = numbers
            .next()
            .and_then(|part| part.trim().parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.)
            .ok_or(problem)?;
    }
    if numbers.next().is_some() {
        return Err(problem);
    }
    Ok(size)
}

const CABLE_SIDES: [&str; 4] = ["Front", "Back", "Left", "Right"];

/// What to add to the box around a scan.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CaseOptions {
    lid: bool,
    /// Which wall gets a round cable hole (an index into `CABLE_SIDES`).
    cable: Option<usize>,
    cable_d: f64,
    /// The hole's centre, up from the inside floor.
    cable_z: f64,
}

impl Default for CaseOptions {
    fn default() -> Self {
        Self { lid: true, cable: None, cable_d: 8., cable_z: 5. }
    }
}

/// The box, cut for a cable if asked, and a drop-in lid beside it: the lid's
/// lip is `gap` smaller than the opening on every side so it slides in.
fn case_around(
    low: Point,
    high: Point,
    clearance: f64,
    wall: f64,
    o: CaseOptions,
    gap: f64,
) -> Result<Vec<(String, Body)>, &'static str> {
    let mut case = box_around(low, high, clearance, wall)?;
    let edge = clearance + wall;
    let (lo, hi) = (low.map(|v| v - edge), high.map(|v| v + edge));
    if let Some(side) = o.cable {
        // Normal out of that wall, and a point on its outside.
        let (normal, at) = match side {
            0 => ([0., -1., 0.], [(lo[0] + hi[0]) / 2., lo[1], 0.]),
            1 => ([0., 1., 0.], [(lo[0] + hi[0]) / 2., hi[1], 0.]),
            2 => ([-1., 0., 0.], [lo[0], (lo[1] + hi[1]) / 2., 0.]),
            _ => ([1., 0., 0.], [hi[0], (lo[1] + hi[1]) / 2., 0.]),
        };
        let z = lo[2] + wall + o.cable_z;
        if z + o.cable_d / 2. > hi[2] || z - o.cable_d / 2. < lo[2] + wall - 1e-9 {
            return Err("The cable hole doesn't fit up that wall. Make it smaller or lower.");
        }
        let centre = [at[0] + normal[0], at[1] + normal[1], z];
        let profile = Profile {
            curves: vec![Curve::Circle { centre, normal, radius: o.cable_d / 2. }],
            normal,
        };
        let cutter = Body::extrude_profile(profile, -(wall + 2.))?;
        case = case.with_feature(Feature::Boolean { op: BooleanOp::Subtract, body: Box::new(cutter) })?;
    }
    let mut out = vec![("Case".to_owned(), case)];
    if o.lid {
        let size = [hi[0] - lo[0], hi[1] - lo[1]];
        // Beside the box along X, lying flat with its lip up.
        let x = hi[0] + 10.;
        let plate = Body::new([x, lo[1], 0.], [size[0], size[1], wall])?.drawn();
        let inside = [size[0] - 2. * wall - 2. * gap, size[1] - 2. * wall - 2. * gap];
        let lip_wall = 1.6_f64.min(inside[0] / 4.).min(inside[1] / 4.);
        if inside[0] <= 2. * lip_wall || inside[1] <= 2. * lip_wall {
            return Err("The box is too small for a lid lip.");
        }
        let lip_at = [x + wall + gap, lo[1] + wall + gap, wall];
        let lip = Body::new(lip_at, [inside[0], inside[1], 3.])?.drawn().with_feature(Feature::Boolean {
            op: BooleanOp::Subtract,
            body: Box::new(Body::new(
                [lip_at[0] + lip_wall, lip_at[1] + lip_wall, wall - 0.5],
                [inside[0] - 2. * lip_wall, inside[1] - 2. * lip_wall, 4.],
            )?.drawn()),
        })?;
        let lid = plate.with_feature(Feature::Boolean { op: BooleanOp::Union, body: Box::new(lip) })?;
        out.push(("Lid".to_owned(), lid));
    }
    Ok(out)
}

/// The lid opening is the top face. The same thickness offsets every other face.
fn box_around(low: Point, high: Point, clearance: f64, wall: f64) -> Result<Body, &'static str> {
    if !(clearance.is_finite() && clearance >= 0. && wall.is_finite() && wall > 0.) {
        return Err("Use nonnegative clearance and a positive wall thickness");
    }
    let inside: Point = std::array::from_fn(|i| high[i] - low[i] + 2. * clearance);
    let edge = clearance + wall;
    let outer = Body::new(low.map(|v| v - edge), inside.map(|d| d + 2. * wall))?.drawn();
    outer.with_feature(Feature::Shell {
        point: [
            (low[0] + high[0]) / 2.,
            (low[1] + high[1]) / 2.,
            high[2] + edge,
        ],
        normal: [0., 0., 1.],
        thickness: wall,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn a_case_has_a_cable_hole_and_a_lid_that_drops_in() {
        let kernel = OcctKernel::default();
        let volume = |b: &Body| kernel.evaluate(b).as_ref().as_ref().unwrap().facts.volume;
        let (low, high) = ([-41., -25., 0.], [41., 25., 18.]);
        let plain = box_around(low, high, 1., 2.).unwrap();
        let options = CaseOptions { lid: true, cable: Some(1), cable_d: 8., cable_z: 5. };
        let pieces = case_around(low, high, 1., 2., options, 0.2).unwrap();
        assert_eq!(pieces.len(), 2);
        // The cable hole takes a round plug out of one 2 mm wall.
        let hole = volume(&plain) - volume(&pieces[0].1);
        let plug = std::f64::consts::PI * 16. * 2.;
        assert!((hole - plug).abs() < 0.5, "{hole} vs {plug}");
        // The lid's lip is 0.2 mm in from the opening on every side.
        let lid = kernel.evaluate(&pieces[1].1);
        let facts = &lid.as_ref().as_ref().unwrap().facts;
        assert_eq!(facts.solids, 1);
        let (lo, hi) = crate::mold::bounds(&kernel, &pieces[1].1).unwrap();
        assert!((hi[2] - lo[2] - 5.).abs() < 1e-6, "plate 2 + lip 3");
        // Too big a hole for the wall is refused.
        let huge = CaseOptions { cable_d: 40., ..options };
        assert!(case_around(low, high, 1., 2., huge, 0.2).is_err());
    }

    #[test]
    fn unreadable_scan_sidecar_suggests_selecting_it_with_the_scan() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("scan.json");
        std::fs::write(&path, r#"{"size_mm":[82,50,18]}"#).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads mode-000 files anyway, so only check when the OS refuses.
        let refused = File::open(&path).is_err();
        let result = read_scan_sidecar(&path, 1024);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        if refused {
            assert_eq!(
                result,
                Err("Select the OBJ or PLY and its JSON together to check scale.".into())
            );
        }
    }

    #[test]
    fn optional_scan_sidecar_respects_its_byte_budget() {
        let scratch = crate::scratch::Scratch::new(&std::env::temp_dir()).unwrap();
        let path = scratch.path().join("scan.json");
        let json = r#"{"device":"iPhone","size_mm":[82,50,18]}"#;
        let limit = json.len() as u64;
        assert_eq!(read_scan_sidecar(&path, limit), Ok(None));
        std::fs::write(&path, json).unwrap();
        assert_eq!(read_scan_sidecar(&path, limit), Ok(Some([82., 50., 18.])));
        let error = read_scan_sidecar(&path, limit - 1).unwrap_err();
        assert!(error.starts_with("Couldn't read scan JSON:"));
        assert!(error.contains("larger than"));
    }

    #[test]
    fn obj_matches_sidecar_without_rescaling() {
        let mut scans = Scans::default();
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/scans/controller.obj");
        let mut camera = crate::camera::Camera::default();
        let mut doc = Document::default();
        let message =
            scans.import_paths(&[path.with_extension("json"), path], &mut doc, &mut camera);
        assert!(message.starts_with("Imported controller.obj"));
        assert!(doc.bodies().is_empty());
        let layer = &doc.layers()[scans.layer.unwrap()];
        assert_eq!(layer.name, "Scans");
        assert!(layer.locked);
        let reference = &scans.items[0];
        assert_eq!(reference.mesh.size(), [82., 50., 18.]);
        assert_eq!(reference.mesh.low, [-41., -25., 0.]);
        assert_eq!(reference.declared, Some([82., 50., 18.]));
        assert_eq!(reference.mesh.triangles.len(), 12);
        let view = View::new(&[], &camera, 1.);
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800., 800.));
        scans.measuring = true;
        for p in [[-41., -25., 18.], [41., -25., 18.]] {
            assert!(scans.click(to_screen(rect, view.project(p)), rect, view, &doc));
        }
        assert_eq!(
            scans.points,
            [Some([-41., -25., 18.]), Some([41., -25., 18.])]
        );
    }

    #[test]
    fn obj_supports_relative_indices_and_rejects_missing_vertices() {
        let points = "v 0 0 0\nv 1 0 0\nv 0 1 0\n";
        let input = format!("{points}f -3/9 -2//3 -1\n");
        let parsed = mesh::Mesh::read(Cursor::new(input), "OBJ").unwrap();
        assert_eq!(parsed.triangles, [[0, 1, 2]]);
        let input = format!("{points}f 1 2 4\n");
        assert!(mesh::Mesh::read(Cursor::new(input), "obj").is_err());
    }

    #[test]
    fn ply_reads_ascii_and_both_binary_encodings() {
        let declarations = "\nelement vertex 3\nproperty float y\nproperty float x\nproperty float z\nproperty uchar red\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n";
        let ascii =
            format!("ply\nformat ascii 1.0{declarations}0 0 0 88\n0 82 0 90\n50 0 0 91\n3 0 1 2\n");
        let test = |bytes| {
            let parsed = mesh::Mesh::read(Cursor::new(bytes), "ply").unwrap();
            assert_eq!(parsed.size(), [82., 50., 0.]);
            assert_eq!(parsed.triangles, [[0, 1, 2]]);
        };
        test(ascii.into_bytes());
        for (encoding, little) in [("binary_little_endian", true), ("binary_big_endian", false)] {
            let mut file = format!("ply\nformat {encoding} 1.0{declarations}").into_bytes();
            for position in [[0_f32, 0., 0.], [0., 82., 0.], [50., 0., 0.]] {
                for x in position {
                    file.extend(if little {
                        x.to_le_bytes()
                    } else {
                        x.to_be_bytes()
                    });
                }
                file.push(255);
            }
            file.push(3);
            for index in [0_u32, 1, 2] {
                file.extend(if little {
                    index.to_le_bytes()
                } else {
                    index.to_be_bytes()
                });
            }
            test(file);
        }
    }

    #[test]
    fn enclosure_has_clearance_and_two_mm_walls() {
        let body = box_around([-41., -25., 0.], [41., 25., 18.], 1., 2.).unwrap();
        assert_eq!(body.bounds(), ([-44., -28., -3.], [44., 28., 21.]));
        let kernel = OcctKernel::default();
        let evaluated = kernel.evaluate(&body);
        let result = evaluated.as_ref().as_ref().unwrap();
        let facts = &result.facts;
        let interior_planes = [
            [-42., 0., 8.],
            [42., 0., 8.],
            [0., -26., 8.],
            [0., 26., 8.],
            [0., 0., -1.],
        ];
        for (axis, point) in [0, 0, 1, 1, 2].into_iter().zip(interior_planes) {
            assert!(result
                .mesh
                .planes
                .iter()
                .flatten()
                .any(|plane| plane.normal[axis].abs() > 0.99
                    && (plane.origin[axis] - point[axis]).abs() < 1e-7));
        }
        assert!(facts.valid);
        assert_eq!(facts.solids, 1);
        assert_eq!(facts.closed_shells, 1);
        let expected = 88. * 56. * 24. - 84. * 52. * 22.;
        assert!((facts.volume - expected).abs() < 1e-6);
        assert!(box_around([0.; 3], [10., 10., 0.], 0., 2.).is_ok());
        assert!(box_around([0.; 3], [10.; 3], -1., 2.).is_err());
    }
}
