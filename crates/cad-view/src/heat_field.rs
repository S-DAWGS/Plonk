//! Background enclosure solve and interactive temperature slices for Simulate.
use cad_model::{Body, BodyId, Document, Mesh};
use cad_plop::Plop;
use cad_sim::{
    convection::{self, Field, Settings},
    external::index,
};
use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use glam::DVec3;
use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slice {
    Top,
    Side,
}

impl Slice {
    fn axes(self) -> [usize; 3] {
        match self {
            Self::Top => [0, 1, 2],
            Self::Side => [0, 2, 1],
        }
    }

    fn normal_label(self) -> &'static str {
        match self {
            Self::Top => "Z",
            Self::Side => "Y",
        }
    }
}

type Scene = Vec<(BodyId, Body)>;

pub(super) struct Panel {
    enclosure: Option<BodyId>,
    watts: HashMap<BodyId, f64>,
    ambient: f64,
    conductivity: f64,
    pcb: Option<BodyId>,
    pcb_conductivity: f64,
    resolution: usize,
    slice: Slice,
    layer: Option<usize>,
    probe: Option<[usize; 3]>,
    scene: Scene,
    run: crate::sim_job::SimRun<Inputs, ResultField>,
}

/// Everything a finished solve depends on, for "No changes since last run".
#[derive(PartialEq)]
struct Inputs {
    scene: Scene,
    enclosure: BodyId,
    watts: Vec<(usize, u64)>,
    numbers: [u64; 3],
    pcb: Option<BodyId>,
    resolution: usize,
}

impl Panel {
    pub(super) fn verdict(&self) -> Option<crate::sim_hub::Verdict> {
        let field = &self.run.fresh()?.field;
        let hottest = field.temperature_c[cell_index(field, field.hottest_cell)];
        Some(crate::sim_hub::heat_field_verdict(f64::from(hottest), field.converged))
    }
}

impl Panel {
    /// The solved field as a saveable sheet; none until it has run.
    pub(super) fn sheet(
        &self,
        doc: &Document,
        verdict: Option<&crate::sim_hub::Verdict>,
    ) -> Option<crate::sim_export::Sheet> {
        let result = self.run.result.as_ref()?.as_ref().ok()?;
        let owner_name = |owner: usize| match self.scene.get(owner.wrapping_sub(1)) {
            Some((id, _)) if owner > 0 => doc.body_info(*id).name,
            _ => "Air".into(),
        };
        let watts: Vec<(String, f64)> = self
            .scene
            .iter()
            .filter_map(|(id, _)| Some((doc.body_info(*id).name, *self.watts.get(id)?)))
            .filter(|(_, w)| *w > 0.)
            .collect();
        Some(field_sheet(
            result,
            self.ambient,
            self.conductivity,
            self.pcb_conductivity,
            self.resolution,
            &watts,
            &owner_name,
            self.probe,
            verdict,
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn field_sheet(
    result: &ResultField,
    ambient_c: f64,
    wall_w_mk: f64,
    pcb_w_mk: f64,
    resolution: usize,
    watts: &[(String, f64)],
    owner_name: &dyn Fn(usize) -> String,
    probe: Option<[usize; 3]>,
    verdict: Option<&crate::sim_hub::Verdict>,
) -> crate::sim_export::Sheet {
    use crate::sim_export::{num, ramp_legend, Sheet};
    let field = &result.field;
    let lowest = field.temperature_c.iter().copied().fold(f32::INFINITY, f32::min);
    let hottest = field.temperature_c[cell_index(field, field.hottest_cell)];
    let [hx, hy, hz] = result.grid.center_mm(field.hottest_cell).to_array();
    let mut sheet = Sheet::new("Heat field")
        .input("Room temperature", ambient_c, 1, "°C")
        .input("Wall conductivity", wall_w_mk, 3, "W/m·K")
        .input("Circuit board conductivity", pcb_w_mk, 3, "W/m·K")
        .input("Grid resolution", resolution as f64, 0, "cells");
    for (name, w) in watts {
        sheet = sheet.input(&format!("Power: {name}"), *w, 2, "W");
    }
    sheet = sheet
        .result("Hottest point", f64::from(hottest), 1, "°C")
        .result("Hottest point X", hx, 1, "mm")
        .result("Hottest point Y", hy, 1, "mm")
        .result("Hottest point Z", hz, 1, "mm")
        .result("Coolest point", f64::from(lowest), 1, "°C")
        .result("Heat escaping through vents", field.vent_heat_w, 2, "W")
        .result("Solver steps", f64::from(field.steps), 0, "")
        .result("Still changing per check", f64::from(field.residual_c), 3, "°C")
        .result_text("Settled", if field.converged { "yes" } else { "no" })
        .verdict(verdict)
        .legend(ramp_legend(
            "Temperature",
            crate::units::celsius(f64::from(lowest)),
            crate::units::celsius(f64::from(hottest)),
            |t| {
                let c = heat_color(t);
                [c.r(), c.g(), c.b()]
            },
        ));
    let mut rows: Vec<Vec<String>> = field
        .owners
        .iter()
        .map(|o| vec![format!("Mean and peak: {}", owner_name(o.owner)), String::new(), String::new(), String::new(), num(o.mean_c, 1), num(o.max_c, 1)])
        .collect();
    let cell_row = |label: &str, cell: [usize; 3]| {
        let [x, y, z] = result.grid.center_mm(cell).to_array();
        vec![label.to_string(), num(x, 1), num(y, 1), num(z, 1), num(f64::from(field.temperature_c[cell_index(field, cell)]), 1), String::new()]
    };
    rows.push(cell_row("Hottest point", field.hottest_cell));
    if let Some(cell) = probe {
        rows.push(cell_row("Pinned probe", cell));
    }
    sheet = sheet.points(
        "Points and bodies",
        &["Point", "X (mm)", "Y (mm)", "Z (mm)", "Temperature or mean (°C)", "Peak (°C)"],
        rows,
    );
    sheet
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            enclosure: None,
            watts: HashMap::new(),
            ambient: 30.,
            conductivity: convection::PLA_W_M_K,
            pcb: None,
            pcb_conductivity: convection::FR4_W_M_K,
            resolution: 30,
            slice: Slice::Top,
            layer: None,
            probe: None,
            scene: Vec::new(),
            run: Default::default(),
        }
    }
}

impl Panel {
    pub(super) fn hide(&mut self) {
        self.run.abandon();
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, doc: &Document, kernel: &dyn Plop) {
        let visible = || {
            doc.ids()
                .zip(doc.bodies())
                .filter(|(id, _)| doc.is_body_shown(*id))
        };
        let pcb = crate::board::substrate(doc);
        if pcb != self.pcb || !visible().eq(self.scene.iter().map(|(id, body)| (*id, body))) {
            self.pcb = pcb;
            self.scene = visible().map(|(id, body)| (id, body.clone())).collect();
            let contains = |id| self.scene.iter().any(|(body, _)| *body == id);
            self.watts.retain(|&id, _| contains(id));
            if !self.enclosure.is_some_and(contains)
                || self
                    .enclosure
                    .is_some_and(|id| crate::board::is_board_piece(doc, id))
            {
                let candidates = self
                    .scene
                    .iter()
                    .filter(|(id, _)| !crate::board::is_board_piece(doc, *id));
                self.enclosure = candidates
                    .max_by(|(_, a), (_, b)| {
                        let area = |body: &Body| {
                            let [x, y, _] = body.size();
                            x * y
                        };
                        area(a).total_cmp(&area(b))
                    })
                    .map(|(id, _)| *id);
            }
            self.invalidate();
        }
        ui.weak("Steady temperature inside a voxelized enclosure. Z is up.");
        let mut changed = false;
        egui::Grid::new("heat-field-settings").show(ui, |ui| {
            ui.label("Enclosure");
            egui::ComboBox::from_id_source("heat-field-enclosure")
                .selected_text(
                    self.enclosure
                        .map(|id| doc.body_info(id).name)
                        .unwrap_or_else(|| "No visible solid".into()),
                )
                .show_ui(ui, |ui| {
                    for (id, _) in self
                        .scene
                        .iter()
                        .filter(|(id, _)| !crate::board::is_board_piece(doc, *id))
                    {
                        let id = *id;
                        changed |= ui
                            .selectable_value(&mut self.enclosure, Some(id), doc.body_info(id).name)
                            .changed();
                    }
                });
            ui.end_row();
            ui.label("Ambient");
            changed |= ui
                .add(
                    egui::DragValue::new(&mut self.ambient)
                        .clamp_range(-40. ..=100.)
                        .suffix(" °C"),
                )
                .changed();
            ui.end_row();
            ui.label("Wall material");
            egui::ComboBox::from_id_source("heat-field-material")
                .selected_text(if self.conductivity == convection::PLA_W_M_K {
                    "PLA"
                } else {
                    "PETG"
                })
                .show_ui(ui, |ui| {
                    for (label, value) in [
                        ("PLA · 0.13 W/m·K", convection::PLA_W_M_K),
                        ("PETG · 0.20 W/m·K", convection::PETG_W_M_K),
                    ] {
                        changed |= ui
                            .selectable_value(&mut self.conductivity, value, label)
                            .changed();
                    }
                });
            ui.end_row();
            if self
                .pcb
                .is_some_and(|board| self.scene.iter().any(|(id, _)| *id == board))
            {
                ui.label("PCB conductivity");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.pcb_conductivity)
                            .suffix(" W/m·K")
                            .speed(0.05)
                            .clamp_range(0.01..=100.),
                    )
                    .changed();
                ui.end_row();
            }
            ui.label("Cells along longest side");
            changed |= ui
                .add(egui::DragValue::new(&mut self.resolution).clamp_range(12..=96))
                .changed();
            ui.end_row();
        });

        if self
            .pcb
            .is_some_and(|board| self.scene.iter().any(|(id, _)| *id == board))
        {
            ui.weak("PCB heat uses the selected bulk conductivity. Touching voxels share heat. Copper traces and solder interfaces aren’t resolved.");
        }
        ui.collapsing("Heat sources", |ui| {
            egui::Grid::new("heat-field-power").show(ui, |ui| {
                for &(id, _) in &self.scene {
                    if Some(id) == self.enclosure {
                        continue;
                    }
                    ui.label(doc.body_info(id).name);
                    let power = self.watts.entry(id).or_default();
                    changed |= ui
                        .add(
                            egui::DragValue::new(power)
                                .clamp_range(0. ..=100.)
                                .speed(0.05)
                                .suffix(" W"),
                        )
                        .changed();
                    ui.end_row();
                }
            });
        });
        let setup = self.setup_items(doc);
        if let Some(fix) = crate::sim_setup::show(ui, &setup) {
            self.apply_fix(fix);
            changed = true;
        }
        if changed {
            self.invalidate();
        }
        ui.weak("The grid includes all visible solids. Hide anything outside the enclosure. Resolve the thinnest wall and vent.");
        self.run.show(ui, "Solving heat");
        if !self.run.busy() {
            if let Some(id) = self.enclosure {
                if ui
                    .add_enabled(
                        !crate::sim_setup::blocked(&setup),
                        egui::Button::new("Solve temperature field"),
                    )
                    .clicked()
                {
                    let key = self.inputs(id);
                    if self.run.needs_run(&key) {
                        self.probe = None;
                        self.layer = None;
                        match self.prepare(id, kernel) {
                            Ok(work) => self.run.launch(
                                "cascade-heat-field",
                                key,
                                convection::MAX_STEPS,
                                {
                                    let ctx = ui.ctx().clone();
                                    move || ctx.request_repaint()
                                },
                                move |control| work.run(control),
                            ),
                            Err(error) => self.run.fail(error),
                        }
                    }
                }
            }
        }
        match &self.run.result {
            Some(Ok(result)) => show_result(
                ui,
                doc,
                &self.scene,
                result,
                &mut self.slice,
                &mut self.layer,
                &mut self.probe,
            ),
            Some(Err(error)) => {
                ui.colored_label(Color32::LIGHT_RED, error);
            }
            None => {}
        }
    }

    fn setup_items(&self, doc: &Document) -> Vec<crate::sim_setup::Missing> {
        let sources = self
            .scene
            .iter()
            .filter(|(id, _)| Some(*id) != self.enclosure && !crate::board::is_board_piece(doc, *id))
            .map(|(id, _)| {
                (
                    id.number(),
                    doc.body_info(*id).name,
                    self.watts.get(id).copied().unwrap_or(0.),
                )
            })
            .collect();
        crate::sim_setup::heat_field(&crate::sim_setup::HeatFieldInput {
            solids: self.scene.len(),
            enclosure: self.enclosure.map(|id| id.number()),
            sources,
            ambient_c: self.ambient,
            wall_w_mk: self.conductivity,
        })
    }

    fn apply_fix(&mut self, fix: crate::sim_setup::Fix) {
        use crate::sim_setup::Fix;
        match fix {
            Fix::SetAmbient(c) => self.ambient = c,
            Fix::SetWallConductivity(k) => self.conductivity = k,
            Fix::SetWatts(n, w) => {
                if let Some((id, _)) = self.scene.iter().find(|(id, _)| id.number() == n) {
                    self.watts.insert(*id, w);
                }
            }
            _ => {}
        }
    }

    fn invalidate(&mut self) {
        self.run.abandon();
        self.run.mark_stale();
    }

    fn inputs(&self, enclosure: BodyId) -> Inputs {
        let mut watts: Vec<_> = self
            .watts
            .iter()
            .map(|(id, w)| (id.number(), w.to_bits()))
            .collect();
        watts.sort_unstable();
        Inputs {
            scene: self.scene.clone(),
            enclosure,
            watts,
            numbers: [
                self.ambient.to_bits(),
                self.conductivity.to_bits(),
                self.pcb_conductivity.to_bits(),
            ],
            pcb: self.pcb,
            resolution: self.resolution,
        }
    }

    fn prepare(&self, enclosure: BodyId, kernel: &dyn Plop) -> Result<Work, String> {
        // OCCT and its mesh cache stay on the UI thread, as in Airflow.
        let mut meshes = Vec::with_capacity(self.scene.len());
        let mut watts = vec![0.];
        let mut materials = vec![None];
        for (id, body) in &self.scene {
            let facts = kernel.facts(body)?;
            let mesh = kernel.mesh(body)?;
            if !facts.valid || !facts.manifold {
                return Err(
                    "The temperature field needs closed meshes for the enclosure and its contents."
                        .into(),
                );
            }
            meshes.push(TriangleMesh::new(&mesh)?);
            materials.push((Some(*id) == self.pcb).then_some(self.pcb_conductivity));
            watts.push(if *id == enclosure {
                0.
            } else {
                self.watts.get(id).copied().unwrap_or_default()
            });
        }
        let grid = Grid::new(&meshes, self.resolution)?;
        let settings = Settings {
            shape: grid.shape,
            spacing_m: grid.spacing_mm * 0.001,
            ambient_c: self.ambient,
            wall_conductivity_w_m_k: self.conductivity,
            steps: convection::MAX_STEPS,
        };
        Ok(Work {
            grid,
            meshes,
            watts,
            materials,
            settings,
        })
    }
}

/// Everything the background thread needs, built on the UI thread.
struct Work {
    grid: Grid,
    meshes: Vec<TriangleMesh>,
    watts: Vec<f64>,
    materials: Vec<Option<f64>>,
    settings: Settings,
}

impl Work {
    fn run(self, control: &crate::sim_job::Control) -> Result<ResultField, String> {
        let Self {
            grid,
            meshes,
            watts,
            materials,
            settings,
        } = self;
        let result = grid
            .voxelize(&meshes, control.cancel_flag())
            .and_then(|owners| {
                settings
                    .run_with_materials(
                        &owners,
                        &watts,
                        &materials,
                        control.cancel_flag(),
                        control.progress_cell(),
                    )
                    .map(|field| ResultField { field, grid })
                    .map_err(|error| error.to_string())
            });
        match result {
            Err(_) if control.cancelled() => Err(crate::sim_job::CANCELLED.into()),
            other => other,
        }
    }
}

struct ResultField {
    field: Field,
    grid: Grid,
}

struct TriangleMesh {
    vertices: Vec<DVec3>,
    triangles: Vec<[usize; 3]>,
    min: DVec3,
    max: DVec3,
}

impl TriangleMesh {
    fn new(mesh: &Mesh) -> Result<Self, String> {
        let vertices: Vec<_> = mesh
            .vertices
            .iter()
            .copied()
            .map(DVec3::from_array)
            .collect();
        if vertices.is_empty() || vertices.iter().any(|p| !p.is_finite()) {
            return Err("A visible body has no finite vertices.".into());
        }
        let min = vertices
            .iter()
            .copied()
            .fold(DVec3::splat(f64::INFINITY), DVec3::min);
        let max = vertices
            .iter()
            .copied()
            .fold(DVec3::splat(f64::NEG_INFINITY), DVec3::max);
        Ok(Self {
            vertices,
            triangles: mesh.triangles.clone(),
            min,
            max,
        })
    }
}

#[derive(Clone, Copy)]
struct Grid {
    shape: [usize; 3],
    first_center_mm: DVec3,
    spacing_mm: f64,
}

impl Grid {
    fn new(meshes: &[TriangleMesh], resolution: usize) -> Result<Self, String> {
        let (min, max) = meshes.iter().fold(
            (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)),
            |(min, max), mesh| (min.min(mesh.min), max.max(mesh.max)),
        );
        let size = max - min;
        let spacing_mm = size.max_element() / resolution as f64;
        let shape = (size / spacing_mm)
            .to_array()
            .map(|span| span.round() as usize);
        if shape.iter().product::<usize>() > 100_000 {
            return Err("This grid has more than 100,000 cells. Lower the resolution.".into());
        }
        if shape.iter().any(|&axis| axis < 3) {
            return Err("This enclosure is too thin at the current grid resolution.".into());
        }
        // Centre the cubic cells in the bounds. Offset the Y/Z scan rays slightly
        // so triangulation vertices on a sample plane do not double-count a hit.
        let half = DVec3::from_array(shape.map(|n| (n - 1) as f64 * 0.5));
        let first_center_mm =
            (min + max) * 0.5 - spacing_mm * (half - DVec3::new(0.000_011, 0.000_017, 0.000_031));
        Ok(Self {
            shape,
            first_center_mm,
            spacing_mm,
        })
    }

    fn center_mm(self, cell: [usize; 3]) -> DVec3 {
        self.first_center_mm + self.spacing_mm * DVec3::from_array(cell.map(|c| c as f64))
    }

    fn voxelize(self, meshes: &[TriangleMesh], stop: &AtomicBool) -> Result<Vec<usize>, String> {
        let [nx, ny, nz] = self.shape;
        let mut owners = vec![0; nx * ny * nz];
        for (id, mesh) in meshes.iter().enumerate() {
            let mut hits = vec![Vec::new(); ny * nz];
            for (i, triangle) in mesh.triangles.iter().enumerate() {
                if i % 256 == 0 && stop.load(Relaxed) {
                    return Err("Thermal solve cancelled.".into());
                }
                let [a, b, c] =
                    triangle.map(|i| (mesh.vertices[i] - self.first_center_mm) / self.spacing_mm);
                let (u, v) = (b - a, c - a);
                let determinant = u.y * v.z - u.z * v.y;
                if determinant.abs() <= 1e-12 {
                    continue;
                }
                let low = a.min(b).min(c).ceil();
                let high = a.max(b).max(c).floor();
                for z in low.z.max(0.) as isize..=(high.z as isize).min(nz as isize - 1) {
                    for y in low.y.max(0.) as isize..=(high.y as isize).min(ny as isize - 1) {
                        let (dy, dz) = (y as f64 - a.y, z as f64 - a.z);
                        let s = (dy * v.z - dz * v.y) / determinant;
                        let t = (u.y * dz - u.z * dy) / determinant;
                        if s >= -1e-10 && t >= -1e-10 && s + t <= 1. + 1e-10 {
                            hits[z as usize * ny + y as usize].push(a.x + s * u.x + t * v.x);
                        }
                    }
                }
            }
            let mut filled = 0;
            for (row, crossings) in hits.iter_mut().enumerate() {
                crossings.sort_unstable_by(f64::total_cmp);
                crossings.dedup_by(|a, b| (*a - *b).abs() < 1e-8);
                if crossings.len() % 2 != 0 {
                    return Err("A closed solid could not be voxelized at this resolution. Try a different cell count.".into());
                }
                for pair in crossings.chunks_exact(2) {
                    let range =
                        (pair[0].ceil() as usize).min(nx)..(pair[1].ceil() as usize).min(nx);
                    for x in range {
                        let cell = &mut owners[row * nx + x];
                        if *cell != 0 {
                            return Err("Two solids occupy the same cell. Resolve the overlap or increase the grid resolution.".into());
                        }
                        *cell = id + 1;
                        filled += 1;
                    }
                }
            }
            if filled == 0 {
                return Err(
                    "A visible solid is too thin to resolve. Increase the grid resolution.".into(),
                );
            }
        }
        Ok(owners)
    }
}

fn show_result(
    ui: &mut egui::Ui,
    doc: &Document,
    scene: &Scene,
    result: &ResultField,
    slice: &mut Slice,
    layer: &mut Option<usize>,
    probe: &mut Option<[usize; 3]>,
) {
    let field = &result.field;
    ui.separator();
    if !field.converged {
        ui.colored_label(
            Color32::YELLOW,
            format!(
                "Step limit reached · still changing {:.3} °C per check.",
                field.residual_c
            ),
        );
    }
    let hottest = field.hottest_cell;
    let range = [
        field
            .temperature_c
            .iter()
            .copied()
            .fold(f32::INFINITY, f32::min),
        field.temperature_c[cell_index(field, hottest)],
    ];
    let [x, y, z] = result.grid.center_mm(hottest).to_array();
    ui.strong(format!("Hottest point {}", crate::units::celsius(f64::from(range[1]))));
    ui.label(format!("X {x:.1} · Y {y:.1} · Z {z:.1} mm"));
    if field.vent_heat_w > 0.005 {
        ui.weak(format!(
            "Heat escaping through vents {:.2} W",
            field.vent_heat_w
        ));
    }
    let select_axes = ui
        .horizontal(|ui| {
            let top = ui.selectable_value(slice, Slice::Top, "Top").changed();
            let side = ui.selectable_value(slice, Slice::Side, "Side").changed();
            if ui.small_button("Jump to hottest").clicked() {
                *layer = Some(hottest[slice.axes()[2]]);
            }
            top || side
        })
        .inner;
    if select_axes {
        *layer = None;
    }
    let [horizontal, vertical, normal] = slice.axes();
    let layer = layer.get_or_insert(hottest[normal]);
    ui.add(egui::Slider::new(layer, 0..=(field.shape[normal] - 1)).text(slice.normal_label()));
    let sample = slice_image(
        ui,
        field,
        [horizontal, vertical, normal],
        *layer,
        range,
        probe,
    );
    let offset = result.grid.first_center_mm[normal] + *layer as f64 * result.grid.spacing_mm;
    ui.weak(format!(
        "{} = {offset:.2} mm · {:.2} mm cells",
        slice.normal_label(),
        result.grid.spacing_mm,
    ));
    let width = ui.available_width();
    let (legend, painter) = ui.allocate_painter(Vec2::new(width, 5.), Sense::hover());
    for step in 0..48 {
        let fraction = step as f32 / 47.;
        let left = legend.rect.left() + step as f32 / 48. * width;
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(left, legend.rect.top()),
                Vec2::new(width / 48. + 0.5, 5.),
            ),
            0.,
            heat_color(fraction),
        );
    }
    ui.horizontal(|ui| {
        ui.weak(crate::units::celsius(f64::from(range[0])));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.weak(crate::units::celsius(f64::from(range[1])));
        });
    });
    if let Some(cell) = sample {
        let value = field.temperature_c[cell_index(field, cell)];
        let [x, y, z] = result.grid.center_mm(cell).to_array();
        ui.label(format!("Probe {value:.1} °C · ({x:.1}, {y:.1}, {z:.1}) mm"));
    } else {
        ui.weak("Hover to probe or click to pin the temperature.");
    }
    ui.collapsing("Mean and peak by body", |ui| {
        egui::Grid::new("temperature-field-owners").show(ui, |ui| {
            ui.strong("Body");
            ui.strong("Mean °C");
            ui.strong("Peak °C");
            ui.end_row();
            for owner in &field.owners {
                let name = if owner.owner == 0 {
                    "Air".into()
                } else {
                    doc.body_info(scene[owner.owner - 1].0).name
                };
                ui.label(name);
                ui.label(format!("{:.1}", owner.mean_c));
                ui.label(format!("{:.1}", owner.max_c));
                ui.end_row();
            }
        });
    });
}

fn cell_index(field: &Field, [x, y, z]: [usize; 3]) -> usize {
    index(field.shape, x, y, z)
}

fn slice_image(
    ui: &mut egui::Ui,
    field: &Field,
    [horizontal, vertical, normal]: [usize; 3],
    layer: usize,
    range: [f32; 2],
    probe: &mut Option<[usize; 3]>,
) -> Option<[usize; 3]> {
    let [cols, rows] = [field.shape[horizontal], field.shape[vertical]];
    let size = (ui.available_width() / cols as f32).min(190. / rows as f32);
    let (response, painter) = ui.allocate_painter(
        Vec2::new(size * cols as f32, size * rows as f32),
        Sense::click(),
    );
    let center = |cell: [usize; 3]| {
        Pos2::new(
            response.rect.left() + size * (cell[horizontal] as f32 + 0.5),
            response.rect.bottom() - size * (cell[vertical] as f32 + 0.5),
        )
    };
    let mut cell = [0; 3];
    cell[normal] = layer;
    for v in 0..rows {
        cell[vertical] = v;
        for u in 0..cols {
            cell[horizontal] = u;
            let temperature = field.temperature_c[cell_index(field, cell)];
            let fraction = (temperature - range[0]) / (range[1] - range[0]).max(0.001);
            painter.rect_filled(
                Rect::from_center_size(center(cell), Vec2::splat(size + 0.4)),
                0.,
                heat_color(fraction),
            );
        }
    }
    let hot = field.hottest_cell;
    if hot[normal] == layer {
        painter.circle_stroke(center(hot), size.max(4.), Stroke::new(1.5, Color32::WHITE));
    }
    let hovered = response.hover_pos().map(|pos| {
        cell[horizontal] = (((pos.x - response.rect.left()) / size) as usize).min(cols - 1);
        cell[vertical] = (((response.rect.bottom() - pos.y) / size) as usize).min(rows - 1);
        cell
    });
    if response.clicked() {
        *probe = hovered;
    }
    if let Some(pinned) = probe.filter(|c| c[normal] == layer) {
        painter.rect_stroke(
            Rect::from_center_size(center(pinned), Vec2::splat(size + 2.)),
            0.,
            Stroke::new(1.5, Color32::WHITE),
        );
    }
    hovered.or(*probe)
}

fn heat_color(fraction: f32) -> Color32 {
    const STOPS: [[u8; 3]; 5] = [
        [26, 23, 94],
        [38, 86, 163],
        [25, 160, 152],
        [246, 157, 56],
        [255, 244, 170],
    ];
    let slot = fraction.clamp(0., 1.) * (STOPS.len() - 1) as f32;
    let lower = (slot as usize).min(STOPS.len() - 2);
    let mix = slot - lower as f32;
    let [r, g, b] = std::array::from_fn(|i| {
        (f32::from(STOPS[lower][i]) * (1. - mix) + f32::from(STOPS[lower + 1][i]) * mix) as u8
    });
    Color32::from_rgb(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = "\
cadscene 15 mm
extrude-rect 0 0 0 60 40 30
begin subtract
extrude-rect 2 2 2 56 36 26
end
meta 0 1 Enclosure
extrude-rect 22 12 12 16 16 6
meta 0 1 Heater
";

    #[test]
    fn scene_replacement_resets_heat_field_job_and_source_assignments() {
        let doc = cad_io::decode(FIXTURE).unwrap();
        let scene: Scene = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let enclosure = scene[0].0;
        let heater = scene[1].0;
        let mut simulation = crate::simulation::Panel::default();
        simulation.heat_field.scene = scene;
        simulation.heat_field.enclosure = Some(enclosure);
        simulation.heat_field.watts.insert(heater, 1.);
        // A real launched worker that only ends when it is cancelled.
        let (control_sender, control_receiver) = std::sync::mpsc::channel();
        let key = Inputs { scene: Vec::new(), enclosure, watts: Vec::new(), numbers: [0; 3], pcb: None, resolution: 1 };
        simulation.heat_field.run.launch("heat-field-test", key, 1, || {}, move |control| {
            let _ = control_sender.send(control.clone());
            while !control.cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(crate::sim_job::CANCELLED.into())
        });
        let control: crate::sim_job::Control = control_receiver.recv().unwrap();
        let mut player = crate::template_motion::Player::default();
        let mut meshes = crate::template_meshes::TemplateMeshes::default();
        crate::reset_scene_simulations_if_replaced(false, &mut simulation, &mut player, &mut meshes, false);
        assert!(simulation.heat_field.run.busy());
        assert!(!control.cancelled());
        assert_eq!(simulation.heat_field.watts[&heater], 1.);
        crate::reset_scene_simulations_if_replaced(true, &mut simulation, &mut player, &mut meshes, false);
        assert!(control.cancelled(), "replacing the document did not cancel its Heat Field work");
        assert!(!simulation.heat_field.run.busy());
        assert!(simulation.heat_field.scene.is_empty());
        assert!(simulation.heat_field.watts.is_empty());
        assert!(simulation.heat_field.enclosure.is_none());
    }

    #[test]
    fn enclosure_scene_runs_in_background_and_preserves_owners() {
        let doc = cad_io::decode(FIXTURE).unwrap();
        let scene: Scene = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let enclosure = scene[0].0;
        let heater = scene[1].0;
        let panel = Panel {
            scene,
            watts: HashMap::from([(heater, 1.)]),
            ..Panel::default()
        };
        let result = panel
            .prepare(enclosure, &crate::test_engine::kernel())
            .unwrap()
            .run(&crate::sim_job::Control::new(convection::MAX_STEPS))
            .unwrap();
        assert_eq!(result.field.shape, [30, 20, 15]);
        assert!(result.field.converged);
        let hot = result.field.hottest_cell;
        assert!((11..19).contains(&hot[0]));
        assert!((6..14).contains(&hot[1]));
        assert!((6..9).contains(&hot[2]));
        assert_eq!(result.field.owners[2].owner, 2);
        assert!((result.field.owners[2].max_c - 109.).abs() < 0.1);
        assert_eq!(Slice::Top.axes(), [0, 1, 2]);
        assert_eq!(Slice::Side.axes(), [0, 2, 1]);

        let ctx = egui::Context::default();
        let mut slice = Slice::Top;
        let mut layer = None;
        let mut probe = Some(hot);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show_result(
                    ui,
                    &doc,
                    &panel.scene,
                    &result,
                    &mut slice,
                    &mut layer,
                    &mut probe,
                );
            });
        });
        assert!(!output.shapes.is_empty());
        assert_eq!(layer, Some(hot[2]));
        assert_eq!(probe, Some(hot));

        let verdict = crate::sim_hub::heat_field_verdict(f64::from(result.field.temperature_c[cell_index(&result.field, hot)]), true);
        let csv = field_sheet(
            &result, 30., 0.13, 0.3, 30, &[("Heater".into(), 1.)],
            &|owner| if owner == 0 { "Air".into() } else { format!("Body {owner}") },
            Some(hot), Some(&verdict),
        )
        .to_csv("Box");
        assert!(csv.contains("Section,Name,Value,Unit\r\n"));
        assert!(csv.contains("Input,Power: Heater,1.00,W\r\n"));
        assert!(csv.contains("Result,Hottest point,"));
        assert!(csv.contains(",°C\r\n"));
        assert!(csv.contains("Verdict,"));
        assert!(csv.contains("Pinned probe,"));
        assert!(csv.contains("Mean and peak: Air,"));
    }

    #[test]
    #[ignore = "timing: run on its own in a release build"]
    fn perf_heat_field_solve_on_an_enclosure() {
        let doc = cad_io::decode(FIXTURE).unwrap();
        let scene: Scene = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        let enclosure = scene[0].0;
        let heater = scene[1].0;
        let panel = Panel {
            scene,
            watts: HashMap::from([(heater, 1.)]),
            ..Panel::default()
        };
        let kernel = crate::test_engine::kernel();
        crate::perf_timing_tests::report("heat field solve (30x20x15 grid, whole job)", || {
            let result = panel
                .prepare(enclosure, &kernel)
                .unwrap()
                .run(&crate::sim_job::Control::new(convection::MAX_STEPS))
                .unwrap();
            assert!(result.field.converged);
        });
    }
}
