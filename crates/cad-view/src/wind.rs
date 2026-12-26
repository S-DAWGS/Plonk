//! Wind tunnel controls and visualization of the solved velocity field.
mod forces;
mod inspection;
mod recording;
use cad_plop::Plop;
use recording::{solve, Recording};

use crate::{
    camera::{Line, View},
    simulation::input,
};
use cad_model::{Body, BodyId, Document};
use cad_sim::external::{Settings, MAX_STEPS};
use egui::{Color32, RichText};
use glam::{DVec3, Vec3};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};

const AIR_VISCOSITY: f64 = 1.50e-5;
type Triangle = [DVec3; 3];
type Shapes = Vec<Vec<Triangle>>;
type Scene = Vec<(BodyId, Body)>;

#[derive(Clone, Copy, PartialEq)]
struct Case {
    speed: f64,
    yaw: f64,
    pitch: f64,
    resolution: usize,
    duration: f64,
    moving: bool,
}

struct Tunnel {
    axes: [DVec3; 3],
    origin: DVec3,
    spacing: f64,
    body_min: Vec3,
    body_max: Vec3,
    settings: Settings,
    reynolds: f64,
    duration: f64,
    moving: bool,
}

impl Tunnel {
    fn new(case: Case, shapes: &Shapes) -> Result<Self, Diagnostic> {
        if ![case.speed, case.yaw, case.pitch, case.duration]
            .into_iter()
            .all(f64::is_finite)
            || case.speed <= 0.
        {
            return Err(Diagnostic::message(
                "Enter finite angles and a positive speed.",
            ));
        }
        if !(1.0..=5.0).contains(&case.duration) {
            return Err(Diagnostic::message(
                "Set a preview duration from 1 to 5 seconds.",
            ));
        }
        // In the part frame still air arrives opposite its direction of travel.
        let [yaw, pitch] = if case.moving {
            [case.yaw + 180., -case.pitch]
        } else {
            [case.yaw, case.pitch]
        };
        let (sy, cy) = yaw.to_radians().sin_cos();
        let (sp, cp) = pitch.to_radians().sin_cos();
        let axes = [
            DVec3::new(cp * cy, cp * sy, sp),
            DVec3::new(-sy, cy, 0.),
            DVec3::new(-sp * cy, -sp * sy, cp),
        ];
        let mut low = DVec3::splat(f64::INFINITY);
        let mut high = DVec3::splat(f64::NEG_INFINITY);
        for &point in shapes.iter().flatten().flatten() {
            let local = DVec3::from_array(axes.map(|axis| axis.dot(point)));
            low = low.min(local);
            high = high.max(local);
        }
        let span = (high - low).max_element();
        if !span.is_finite() || span <= 0. {
            return Err(Diagnostic::message(
                "Open a scene with a visible solid to run the air solver.",
            ));
        }

        let spacing = span / case.resolution as f64;
        // A small fractional offset keeps sample rays away from exact CAD seams.
        let origin = low - span * DVec3::new(1.25, 1., 1.) - spacing * 0.03125;
        let end = high + span * DVec3::new(2.4, 1., 1.);
        let shape = ((end - origin) / spacing)
            .to_array()
            .map(|n| n.ceil() as usize + 1);
        let reynolds = case.speed * span * 0.001 / AIR_VISCOSITY;
        let mut settings = Settings {
            shape,
            spacing_m: spacing * 0.001,
            speed_m_s: case.speed,
            viscosity_m2_s: AIR_VISCOSITY,
            steps: 0,
        };
        let [min_speed, max_speed] = settings.speed_range();
        if !(min_speed..=max_speed).contains(&case.speed) {
            let explanation = if case.speed > max_speed {
                "This speed is too high for the cell size. Numerical damping is too weak near τ = 0.5."
            } else {
                "This speed is too low for the current time step and viscosity."
            };
            return Err(Diagnostic {
                text: format!("{explanation} At {:.3} m/s with {spacing:.2} mm cells, Re is {reynolds:.0} and τ is {:.6}. Allowed τ is 0.510–2.500. For this setup, use {:.4}–{:.4} m/s.",
                    case.speed, settings.tau(), min_speed, max_speed),
                point: None,
                speed_hint: Some(if case.speed > max_speed { max_speed * 0.5 } else { min_speed * 2. }),
            });
        }
        settings.steps = (case.duration / settings.step_seconds()).ceil() as u32;
        if settings.steps > MAX_STEPS {
            let speed = case.speed * f64::from(MAX_STEPS) / f64::from(settings.steps);
            return Err(Diagnostic {
                text: format!("{:.2} s at this speed and cell size needs {} steps. This preview allows {MAX_STEPS}. Shorten the recording or lower the speed.",
                    case.duration, settings.steps),
                point: None,
                speed_hint: (speed * 0.9 >= min_speed).then_some(speed * 0.9),
            });
        }
        Ok(Self {
            axes,
            origin,
            spacing,
            body_min: ((low - origin) / spacing).as_vec3(),
            body_max: ((high - origin) / spacing).as_vec3(),
            settings,
            reynolds,
            duration: case.duration,
            moving: case.moving,
        })
    }

    fn to_local(&self, point: DVec3) -> DVec3 {
        (DVec3::from_array(self.axes.map(|axis| axis.dot(point))) - self.origin) / self.spacing
    }

    fn to_world(&self, point: Vec3) -> DVec3 {
        let local = point.as_dvec3() * self.spacing + self.origin;
        self.axes[0] * local.x + self.axes[1] * local.y + self.axes[2] * local.z
    }

    fn display_bounds(&self) -> (Vec3, Vec3) {
        let span = (self.body_max - self.body_min).max_element();
        (
            self.body_min - span * Vec3::new(0.6, 0.26, 0.26),
            self.body_max + span * Vec3::new(1.05, 0.26, 0.26),
        )
    }

    fn rasterize(&self, shapes: &Shapes, cancel: &AtomicBool) -> Result<Vec<usize>, &'static str> {
        let [nx, ny, nz] = self.settings.shape;
        let mut solid = vec![0; nx * ny * nz];
        for (body, triangles) in shapes.iter().enumerate() {
            let mut hits = vec![Vec::<f64>::new(); ny * nz];
            for (i, triangle) in triangles.iter().enumerate() {
                if i % 1024 == 0 && cancel.load(Relaxed) {
                    return Err("Solve cancelled.");
                }
                let [a, b, c] = triangle.map(|p| self.to_local(p));
                let u = b - a;
                let v = c - a;
                let det = u.y * v.z - u.z * v.y;
                if det.abs() < 1e-12 {
                    continue;
                }
                let lo = a.min(b).min(c).ceil();
                let hi = a.max(b).max(c).floor();
                for z in lo.z as usize..=(hi.z as usize).min(nz - 1) {
                    for y in lo.y as usize..=(hi.y as usize).min(ny - 1) {
                        let dy = y as f64 - a.y;
                        let dz = z as f64 - a.z;
                        let s = (dy * v.z - dz * v.y) / det;
                        let t = (u.y * dz - u.z * dy) / det;
                        if s >= -1e-10 && t >= -1e-10 && s + t <= 1. + 1e-10 {
                            hits[z * ny + y].push(a.x + s * u.x + t * v.x);
                        }
                    }
                }
            }
            let mut interior_samples = 0;
            for (row, crossings) in hits.iter_mut().enumerate() {
                crossings.sort_unstable_by(f64::total_cmp);
                crossings.dedup_by(|a, b| (*a - *b).abs() < 1e-8);
                if crossings.len() % 2 != 0 {
                    return Err(
                        "A solid could not be sampled on this grid. Try a different direction.",
                    );
                }
                for pair in crossings.chunks_exact(2) {
                    let range = pair[0].ceil() as usize..(pair[1].ceil() as usize).min(nx);
                    interior_samples += range.len();
                    for x in range {
                        let cell = &mut solid[row * nx + x];
                        *cell = if *cell == 0 {
                            body + 1
                        } else {
                            shapes.len() + 1
                        };
                    }
                }
            }
            if interior_samples == 0 {
                return Err("A visible solid is too small to resolve on this grid.");
            }
        }
        Ok(solid)
    }
}

#[derive(Debug)]
struct Diagnostic {
    text: String,
    point: Option<DVec3>,
    speed_hint: Option<f64>,
}

impl Diagnostic {
    fn message(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            point: None,
            speed_hint: None,
        }
    }
}

struct Job {
    receive: Receiver<Result<Recording, Diagnostic>>,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicU32>,
    steps: u32,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
    }
}

struct Playback {
    time: f64,
    last_tick: Option<f64>,
    playing: bool,
    streamlines: bool,
    follow: bool,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            time: 0.,
            last_tick: None,
            playing: true,
            streamlines: true,
            follow: false,
        }
    }
}

impl Playback {
    fn transport(&mut self, ui: &mut egui::Ui, field: &Recording) {
        let now = ui.input(|input| input.time);
        if self.playing {
            if let Some(last) = self.last_tick.replace(now) {
                let next = self.time + (now - last).clamp(0., 0.12);
                if field.failure.is_some() || field.elapsed == 0. {
                    self.time = next.min(field.elapsed);
                    self.playing = next < field.elapsed;
                } else {
                    self.time = next.rem_euclid(field.elapsed);
                }
            }
        }
        let (toggle, replay, scrubbed) =
            crate::theme::transport(ui, self.playing, &mut self.time, field.elapsed);
        if toggle {
            if !self.playing && self.time >= field.elapsed {
                self.time = 0.;
            }
            self.playing = !self.playing && field.elapsed > 0.;
            self.last_tick = None;
        }
        if replay {
            self.time = 0.;
            self.playing = field.elapsed > 0.;
            self.last_tick = None;
        }
        if scrubbed {
            self.playing = false;
            self.last_tick = None;
        }
    }

    fn display_options(&mut self, ui: &mut egui::Ui, moving: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.streamlines, "Streamlines");
            if moving {
                ui.checkbox(&mut self.follow, "Follow part");
            }
        });
    }
}

pub struct Panel {
    case: Case,
    last: Option<(Case, Scene)>,
    job: Option<Job>,
    cancelled: bool,
    field: Option<Recording>,
    error: Option<Diagnostic>,
    playback: Playback,
    inspector: inspection::Inspector,
    show_forces: bool,
    force_owner: usize,
    release_open: bool,
    release_owner: Option<BodyId>,
    release: cad_motion::ReleasePreview,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            case: Case {
                speed: 0.08,
                yaw: 90.,
                pitch: 0.,
                resolution: 12,
                duration: 1.,
                moving: false,
            },
            last: None,
            job: None,
            cancelled: false,
            field: None,
            error: None,
            playback: Playback::default(),
            inspector: inspection::Inspector::default(),
            show_forces: false,
            force_owner: 1,
            release_open: false,
            release_owner: None,
            release: cad_motion::ReleasePreview::default(),
        }
    }
}

impl Panel {
    pub fn timeline(&mut self, ctx: &egui::Context, viewport: egui::Rect) -> bool {
        let Some(field) = &self.field else {
            return false;
        };
        if self.release_open && self.release.duration_s().is_none() {
            return false;
        }
        crate::theme::glass(
            ctx,
            "simulation-timeline",
            egui::Align2::CENTER_BOTTOM,
            egui::pos2(viewport.center().x, viewport.bottom() - 14.),
            (viewport.width() - 24.).clamp(190., 600.),
            |ui| {
                if self.release_open {
                    self.release.tick(ui.input(|i| i.time));
                    if let (Some(end), Some(state)) =
                        (self.release.duration_s(), self.release.state())
                    {
                        let mut time = state.elapsed_s;
                        let (toggle, replay, scrubbed) =
                            crate::theme::transport(ui, self.release.is_playing(), &mut time, end);
                        if toggle {
                            self.release.play_pause();
                        }
                        if replay {
                            self.release.replay();
                        }
                        if scrubbed {
                            self.release.scrub(time);
                        }
                    }
                } else {
                    self.playback.transport(ui, field);
                }
            },
        );
        true
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        kernel: &dyn Plop,
        inlet_angles: Option<[f64; 2]>,
        selected: Option<BodyId>,
    ) {
        if !self.inspector.open && !self.release_open {
            crate::units::section_header(ui, "Air around the part");
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.case.moving, false, "Wind past part");
                ui.selectable_value(&mut self.case.moving, true, "Moving part");
            });
            if self.case.moving {
                ui.weak("Constant-speed translation through still air.");
            }
            egui::Grid::new("wind-settings")
                .min_col_width(95.)
                .show(ui, |ui| {
                    let label = if self.case.moving {
                        "Part speed"
                    } else {
                        "Air speed"
                    };
                    input(ui, label, &mut self.case.speed, " m/s", 0.005);
                    input(ui, "Yaw (+X)", &mut self.case.yaw, "°", 0.5);
                    input(ui, "Pitch (XY)", &mut self.case.pitch, "°", 0.5);
                    ui.label("Duration");
                    ui.add(
                        egui::DragValue::new(&mut self.case.duration)
                            .clamp_range(1.0..=5.0)
                            .speed(0.1)
                            .suffix(" s"),
                    );
                    ui.end_row();
                    ui.label("Grid");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.case.resolution, 12, "Draft");
                        ui.selectable_value(&mut self.case.resolution, 16, "Fine");
                    });
                    ui.end_row();
                });
            if let Some([yaw, pitch]) = inlet_angles {
                if !self.case.moving && ui.button("Use inlet direction").clicked() {
                    self.case.yaw = yaw;
                    self.case.pitch = pitch;
                }
            }
        }
        let visible = || {
            doc.ids()
                .zip(doc.bodies())
                .filter(|(id, _)| doc.is_body_shown(*id))
        };
        if self.last.as_ref().is_some_and(|(case, scene)| {
            let mut previous = scene.iter();
            *case != self.case
                || !visible().all(|(id, body)| {
                    previous
                        .next()
                        .is_some_and(|(old_id, old_body)| id == *old_id && body == old_body)
                })
                || previous.next().is_some()
        }) {
            self.close_release();
            self.last = None;
            self.job = None;
            self.field = None;
            self.error = None;
            self.inspector = inspection::Inspector::default();
            ui.ctx().request_repaint();
        }
        if let Some(job) = &self.job {
            match job.receive.try_recv() {
                Ok(Ok(field)) => {
                    self.field = Some(field);
                    self.playback = Playback::default();
                    self.job = None;
                }
                Ok(Err(error)) => {
                    self.error = Some(error);
                    self.job = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.error = Some(Diagnostic::message("The solver stopped unexpectedly."));
                    self.job = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if let Some((_, scene)) = &self.last {
            self.force_owner = selected
                .and_then(|id| scene.iter().position(|(candidate, _)| *candidate == id))
                .map_or(1, |index| index + 1);
        }
        let force_body = self
            .last
            .as_ref()
            .and_then(|(_, scene)| scene.get(self.force_owner - 1))
            .map(|(id, _)| *id);
        let body_name = force_body.map(|id| doc.body_info(id).name);
        if self.release_open {
            if ui.small_button("Back to airflow").clicked() {
                self.close_release();
                return;
            }
            if self.release_owner != force_body {
                self.release.reset();
                self.release_owner = force_body;
            }
            if let Some(field) = &self.field {
                let samples = field.force_history(self.force_owner);
                self.release.ui(
                    ui,
                    cad_motion::PreviewInput {
                        body: body_name.as_deref(),
                        samples: &samples,
                    },
                );
                ui.weak("Replays forces recorded with the body held in place.");
                if field.failure.is_some() {
                    ui.colored_label(
                        Color32::LIGHT_RED,
                        format!("Airflow recording ends at {:.3} s.", field.elapsed),
                    );
                }
            }
            return;
        }
        if let Some(field) = &self.field {
            if let Some(error) = &field.failure {
                ui.colored_label(Color32::LIGHT_RED, &error.text);
                ui.weak(format!(
                    "Recording ends at {:.3} s, the last valid sample.",
                    field.elapsed
                ));
            }
            ui.checkbox(&mut self.show_forces, "Aerodynamic forces");
        }

        if let Some(field) = self.field.as_ref().filter(|_| self.inspector.open) {
            ui.horizontal(|ui| {
                crate::units::section_header(ui, "Inspect airflow");
                if ui.small_button("Back to setup").clicked() {
                    self.inspector.open = false;
                    ui.ctx().request_repaint();
                }
            });
            self.playback.display_options(ui, self.case.moving);
            ui.separator();
            if self.show_forces {
                forces::show(
                    ui,
                    field,
                    self.force_owner,
                    body_name.as_deref().unwrap_or("Body"),
                    self.playback.time,
                );
            }
            self.inspector.show(ui, field, self.playback.time);
            return;
        }

        ui.add_space(4.);
        let setup = crate::sim_setup::wind(visible().count(), self.case.speed);
        if let Some(crate::sim_setup::Fix::SetWindSpeed(v)) = crate::sim_setup::show(ui, &setup) {
            self.case.speed = v;
        }
        if let Some(job) = &self.job {
            let progress = job.progress.load(Relaxed);
            let fraction = (progress as f32 / job.steps as f32).clamp(0., 1.);
            ui.add(
                egui::ProgressBar::new(fraction).text(if progress == 0 {
                    "Preparing wind tunnel…".to_string()
                } else {
                    crate::sim_job::label("Solving airflow", fraction)
                }),
            );
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            if ui.button("Cancel").clicked() {
                self.job = None;
                self.cancelled = true;
            }
        } else if ui
            .add_enabled(
                !crate::sim_setup::blocked(&setup),
                egui::Button::new(
                    RichText::new("Run airflow")
                        .color(ui.visuals().selection.stroke.color)
                        .strong(),
                )
                .fill(ui.visuals().selection.bg_fill),
            )
            .clicked()
        {
            let scene: Scene = visible().map(|(id, body)| (id, body.clone())).collect();
            self.field = None;
            self.error = None;
            self.cancelled = false;
            match self.start(kernel, &scene) {
                Ok(job) => self.job = Some(job),
                Err(error) => self.error = Some(error),
            }
            self.last = Some((self.case, scene));
        }
        if self.cancelled && self.job.is_none() {
            ui.weak("Cancelled.");
        }
        if let Some(error) = &self.error {
            ui.colored_label(Color32::LIGHT_RED, &error.text);
            if error.point.is_some() {
                ui.weak("The red marker shows the first failing cell.");
            }
            if let Some(speed) = error.speed_hint {
                if ui.button(format!("Set speed to {speed:.4} m/s")).clicked() {
                    self.case.speed = speed;
                    self.error = None;
                }
            }
        }
        if let Some(field) = &self.field {
            ui.separator();
            if ui.button("Inspect airflow").clicked() {
                self.inspector.open = true;
                self.playback.playing = false;
                self.playback.last_tick = None;
                ui.ctx().request_repaint();
            }
            if !self.case.moving
                && !field.force_centres.is_empty()
                && field.elapsed > 0.
                && ui.button("Release on wheels").clicked()
            {
                self.playback.playing = false;
                self.playback.last_tick = None;
                self.release_open = true;
            }
            self.playback.display_options(ui, self.case.moving);
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(Color32::from_rgb(255, 180, 106), "Slower");
                ui.colored_label(Color32::LIGHT_BLUE, "Free stream");
                ui.colored_label(Color32::from_rgb(127, 241, 217), "Faster");
            });
            if self.show_forces {
                forces::show(
                    ui,
                    field,
                    self.force_owner,
                    body_name.as_deref().unwrap_or("Body"),
                    self.playback.time,
                );
            }
            let [nx, ny, nz] = field.shape;
            ui.label(format!(
                "Re {:.0} · {:.2} mm grid",
                field.reynolds, field.spacing
            ));
            ui.weak(format!(
                "{nx} × {ny} × {nz} · {} steps in {:.2} s",
                field.steps,
                field.wall_time.as_secs_f64()
            ));
            ui.weak(format!(
                "{:.1}% peak density variation",
                100. * field.density_deviation
            ));
            if self.case.moving {
                ui.label(format!(
                    "Part travel {:.1} mm",
                    field.offset(self.playback.time).length()
                ));
                ui.weak("Colours show air speed relative to the part.");
            }
        }
    }

    fn start(&self, kernel: &dyn Plop, scene: &Scene) -> Result<Job, Diagnostic> {
        let shapes: Shapes = scene
            .iter()
            .map(|(_, body)| {
                let facts = kernel.facts(body).map_err(Diagnostic::message)?;
                let mesh = kernel.mesh(body).map_err(Diagnostic::message)?;
                if !facts.valid || !facts.manifold {
                    return Err(Diagnostic::message(
                        "Airflow needs visible solids with closed triangle meshes.",
                    ));
                }
                Ok(mesh
                    .triangles
                    .iter()
                    .map(|tri| tri.map(|i| DVec3::from_array(mesh.vertices[i])))
                    .collect())
            })
            .collect::<Result<_, Diagnostic>>()?;
        let tunnel = Tunnel::new(self.case, &shapes)?;
        let (sender, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicU32::new(0));
        let (stop, completed) = (Arc::clone(&cancel), Arc::clone(&progress));
        let steps = tunnel.settings.steps + tunnel.settings.warmup_steps();
        std::thread::Builder::new()
            .name("cascade-wind".into())
            .spawn(move || {
                let _ = sender.send(solve(tunnel, shapes, &stop, &completed));
            })
            .map_err(|error| Diagnostic::message(format!("Could not start the solver. {error}")))?;
        Ok(Job {
            receive,
            cancel,
            progress,
            steps,
        })
    }

    pub fn close_release(&mut self) {
        self.release_open = false;
        self.release_owner = None;
        self.release.reset();
    }

    pub fn rolling(&self) -> Option<(BodyId, DVec3)> {
        let body = self.release_owner?;
        self.release.state()?;
        Some((body, DVec3::from_array(self.release.offset_mm())))
    }

    /// Air speed of the last finished run, if there is one (m/s).
    pub fn recorded_speed(&self) -> Option<f64> {
        self.field.as_ref()?;
        self.last.as_ref().map(|(case, _)| case.speed)
    }

    /// The last run as a saveable sheet: settings, the air speed and, where
    /// bodies have their own grid cells, the force on each body at the end.
    pub(crate) fn sheet(&self, doc: &Document, verdict: Option<&crate::sim_hub::Verdict>) -> Option<crate::sim_export::Sheet> {
        use crate::sim_export::{num, Sheet};
        let field = self.field.as_ref()?;
        let (case, scene) = self.last.as_ref()?;
        let mut sheet = Sheet::new("Airflow")
            .input("Air speed", case.speed, 3, "m/s")
            .input("Wind direction (yaw)", case.yaw, 1, "°")
            .input("Wind pitch", case.pitch, 1, "°")
            .input("Grid resolution", case.resolution as f64, 0, "")
            .input("Duration", case.duration, 2, "s")
            .input_text("Part moving", if case.moving { "yes" } else { "no" })
            .result("Recorded duration", field.elapsed, 3, "s")
            .result("Frames", field.sample_times().count() as f64, 0, "")
            .verdict(verdict);
        if !field.force_centres.is_empty() {
            let rows = scene
                .iter()
                .enumerate()
                .map(|(i, (id, _))| {
                    let [drag, side, lift] = (field.force_local(i + 1, field.elapsed) * 1e6).to_array();
                    vec![doc.body_info(*id).name, num(drag, 3), num(side, 3), num(lift, 3)]
                })
                .collect();
            sheet = sheet.points(
                "Estimated force on each body at the end of the run",
                &["Body", "Drag (µN)", "Side (µN)", "Lift (µN)"],
                rows,
            );
        }
        Some(sheet)
    }

    /// One plain line once a run has finished or failed.
    pub fn verdict(&self) -> Option<crate::sim_hub::Verdict> {
        use crate::sim_hub::{Level, Verdict};
        if self.error.is_some() && self.field.is_none() {
            return Some(Verdict::new(Level::Bad, "Airflow run failed: see the message above"));
        }
        let speed = self.recorded_speed()?;
        Some(Verdict::new(Level::Ok, format!("OK: airflow recorded at {speed:.2} m/s")))
    }

    pub fn redraw(&self) -> bool {
        self.job.is_some()
            || self.field.is_some() && self.playback.playing
            || self.release.is_playing()
    }

    pub fn moving(&self) -> bool {
        self.field.is_some() && self.case.moving
    }

    pub fn offset(&self) -> DVec3 {
        self.field
            .as_ref()
            .map_or(DVec3::ZERO, |field| field.offset(self.playback.time))
    }

    pub fn fit(&self, view: View) -> View {
        if let Some(field) = &self.field {
            let framed = field.fit(view, self.playback.time, self.playback.follow);
            if let Some((_, offset)) = self.rolling() {
                let centre = field.force_centres[self.force_owner - 1];
                // Keep the camera framing stable while the part stays in view.
                let point = (centre + offset).to_array();
                return framed.including_bounds(point, point);
            }
            return framed;
        }
        self.error
            .as_ref()
            .and_then(|error| error.point)
            .map_or(view, |point| {
                view.including_bounds(point.to_array(), point.to_array())
            })
    }

    pub fn lines(&self, view: View) -> Vec<Line> {
        if let Some(field) = &self.field {
            if self.release_open {
                return self.release.state().map_or_else(Vec::new, |state| {
                    forces::arrow(
                        field,
                        view,
                        self.force_owner,
                        state.elapsed_s,
                        DVec3::from_array(self.release.offset_mm()),
                    )
                });
            }
            let mut lines = field.lines(view, self.playback.time, self.playback.streamlines);
            if self.inspector.open {
                lines.extend(self.inspector.marker(field, view, self.playback.time));
            }
            if self.show_forces {
                lines.extend(forces::arrow(
                    field,
                    view,
                    self.force_owner,
                    self.playback.time,
                    field.offset(self.playback.time),
                ));
            }
            if let Some(point) = field.failure.as_ref().and_then(|error| error.point) {
                lines.extend(failure_marker(
                    view,
                    point + field.offset(self.playback.time),
                ));
            }
            return lines;
        }
        let Some(point) = self.error.as_ref().and_then(|error| error.point) else {
            return Vec::new();
        };
        failure_marker(view, point).into()
    }
}

fn failure_marker(view: View, point: DVec3) -> [Line; 2] {
    let [x, y, _] = view.project(point.to_array());
    let marker = |dx, dy| Line {
        a: [x - dx, y - dy, 0.],
        b: [x + dx, y + dy, 0.],
        color: [1., 0.21, 0.28],
        width: 3.5,
        bias: 0.,
    };
    [marker(0.018, 0.018), marker(0.018, -0.018)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::{BoxKernel, Tessellator};
    use cad_sim::external;

    #[test]
    fn drilled_block_retains_an_open_bore_and_solves() {
        let doc = cad_io::decode(include_str!("../../../examples/drilled-block.cadscene")).unwrap();
        let kernel = crate::test_engine::kernel();
        let evaluated = kernel.evaluate(&doc.bodies()[0]);
        let mesh = &evaluated.as_ref().as_ref().unwrap().mesh.mesh;
        let shapes = vec![mesh
            .triangles
            .iter()
            .map(|tri| tri.map(|i| DVec3::from_array(mesh.vertices[i])))
            .collect()];
        let case = Case {
            yaw: 0.,
            pitch: 90.,
            ..Panel::default().case
        };
        let tunnel = Tunnel::new(case, &shapes).unwrap();
        let cancel = AtomicBool::new(false);
        let mask = tunnel.rasterize(&shapes, &cancel).unwrap();
        let cell = |p| {
            let [x, y, z] = tunnel
                .to_local(DVec3::from_array(p))
                .round()
                .to_array()
                .map(|i| i as usize);
            external::index(tunnel.settings.shape, x, y, z)
        };
        assert_eq!(mask[cell([10., 5., 4.])], 0);
        assert_eq!(mask[cell([5., 5., 4.])], 1);
        let field = solve(tunnel, shapes, &cancel, &AtomicU32::new(0)).unwrap();
        let last = field.frames.last().unwrap();
        assert!(last.paths.len() >= 32, "{}", last.paths.len());
        assert_eq!(field.elapsed, 1.);
        assert!(field.frames.len() >= 20);
        assert!(last.paths.iter().flatten().any(|s| s.speed_ratio < 0.65));
    }

    #[test]
    fn moving_part_travels_80_mm_in_one_second_at_default_speed() {
        let mesh = BoxKernel.tessellate(&Body::new([0.; 3], [20., 10., 8.]).unwrap());
        let shapes = vec![mesh
            .triangles
            .iter()
            .map(|tri| tri.map(|i| DVec3::from_array(mesh.vertices[i])))
            .collect()];
        let case = Case {
            moving: true,
            ..Panel::default().case
        };
        let tunnel = Tunnel::new(case, &shapes).unwrap();
        assert!((tunnel.axes[0] + DVec3::Y).length() < 1e-12);
        let field = solve(
            tunnel,
            shapes.clone(),
            &AtomicBool::new(false),
            &AtomicU32::new(0),
        )
        .unwrap();
        assert!((field.offset(1.) - DVec3::Y * 80.).length() < 1e-9);
        assert_eq!(field.elapsed, 1.);
        let error = Tunnel::new(Case { speed: 6., ..case }, &shapes)
            .err()
            .unwrap();
        assert!(error.text.contains("Re is 8000") && error.text.contains("τ is 0.50029"));
        assert!(error.point.is_none() && error.speed_hint.unwrap() < 0.1);
    }

    #[test]
    fn opposing_wind_angles_run_on_a_rotated_lattice() {
        let body = Body::new([0.; 3], [20., 10., 8.]).unwrap();
        let mesh = BoxKernel.tessellate(&body);
        let shapes = vec![mesh
            .triangles
            .iter()
            .map(|tri| tri.map(|i| DVec3::from_array(mesh.vertices[i])))
            .collect()];
        for yaw in [-135., 135.] {
            let case = Case {
                yaw,
                pitch: 37.,
                ..Panel::default().case
            };
            let tunnel = Tunnel::new(case, &shapes).unwrap();
            let mask = tunnel.rasterize(&shapes, &AtomicBool::new(false)).unwrap();
            assert!(mask.into_iter().filter(|owner| *owner != 0).count() > 200);
        }
        let mut forces = Vec::new();
        let mut travel = Vec::new();
        for yaw in [0., 180.] {
            let case = Case {
                yaw,
                pitch: 0.,
                ..Panel::default().case
            };
            let tunnel = Tunnel::new(case, &shapes).unwrap();
            let cancel = AtomicBool::new(false);
            let mask = tunnel.rasterize(&shapes, &cancel).unwrap();
            assert!(mask.into_iter().filter(|inside| *inside != 0).count() > 200);
            let field = solve(tunnel, shapes.clone(), &cancel, &AtomicU32::new(0)).unwrap();
            assert!(field.failure.is_none());
            let force = field.force_world(1, field.elapsed);
            assert!(force.is_finite());
            forces.push(force);
            let motion = cad_motion::ReleaseMotion::compute(
                0.01,
                cad_motion::RollingDirection::from_degrees(0.).unwrap(),
                &field.force_history(1),
            )
            .unwrap();
            assert_eq!(motion.duration_s(), 1.);
            assert_eq!(motion.at(0.).travel_mm, 0.);
            travel.push(motion.at(1.).travel_mm);
        }
        println!("Forward and reverse forces in N: {forces:?}");
        println!("Forward and reverse travel at 0.01 g in mm: {travel:?}");
        assert!(travel[0] > 0. && travel[1] < 0.);
        assert!((travel[0] + travel[1]).abs() < 0.02 * travel[0]);
        assert!(forces[0].x > 0. && forces[1].x < 0.);
        assert!((forces[0].x + forces[1].x).abs() < 0.02 * forces[0].x);
        assert!(forces.iter().all(|f| f.y.hypot(f.z) < 0.02 * f.x.abs()));
    }
}
