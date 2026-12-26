//! Heat panel: a quick estimate of how hot a printed enclosure gets.
//!
//! Each visible body is either part of the box (its walls) or something inside
//! it that gives off heat. The box's size and wall thickness are measured from
//! the model; you type the watts, vents, fan and room temperature. The engine is
//! `cad_sim::thermal`; this file turns the document into its inputs and shows
//! the answer: temperatures, where the heat goes, warm-up and cool-down curves,
//! and a warning when the print material would soften.
use crate::print_profile::Material;
use crate::simulation::input;
use cad_model::{BodyId, Document, Point};
use crate::engine_setting::Kernel;
use cad_sim::thermal::{Curve, Enclosure, Estimate, Source, Vents, Wall};
use egui::{Color32, Pos2, Sense, Stroke, Vec2};
use std::collections::HashMap;

/// Electronics soak up roughly this much heat per volume (J/m³·K): between
/// circuit board and silicon.
const PART_HEAT_CAPACITY: f64 = 1.7e6;
const CFM_TO_M3_S: f64 = 0.000_471_947;
/// Simple vent-area heuristic: treat the combined openings as supporting air
/// moving at 2 m/s before they begin to restrict the fan.
const VENT_HEURISTIC_SPEED_M_S: f64 = 2.;

fn estimated_fan_flow_cfm(rated_cfm: f64, low_vents_mm2: f64, high_vents_mm2: f64) -> f64 {
    let rated = if rated_cfm.is_finite() { rated_cfm.max(0.) } else { 0. };
    let area_m2 = [low_vents_mm2, high_vents_mm2]
        .into_iter()
        .filter(|area| area.is_finite())
        .map(|area| area.max(0.) * 1e-6)
        .sum::<f64>();
    rated.min(area_m2 * VENT_HEURISTIC_SPEED_M_S / CFM_TO_M3_S)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// Walls of the box.
    Box,
    /// Something inside that gives off heat (0 W is fine: it still takes room).
    Inside,
    Ignore,
}

/// Results for the inputs they were worked out from.
struct Solved {
    case: Enclosure,
    ids: Vec<BodyId>,
    /// Outside size of the box (mm).
    size_mm: Point,
    result: Result<(Estimate, Curve, Curve, Estimate), String>,
}

pub struct Panel {
    roles: HashMap<BodyId, Role>,
    watts: HashMap<BodyId, f64>,
    ambient_c: f64,
    target_c: f64,
    low_vents_mm2: f64,
    high_vents_mm2: f64,
    vent_rise_mm: f64,
    fan_cfm: f64,
    wind_m_s: f64,
    solved: Option<Solved>,
    /// Why the model can't be estimated as it is.
    problem: Option<String>,
    /// Centre and temperature of each heat source, for the viewport labels.
    labels: Vec<(Point, f64)>,
    /// Result of the last "Save curve as CSV…".
    csv_message: Option<String>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            roles: HashMap::new(),
            watts: HashMap::new(),
            // A Singapore room without air-con.
            ambient_c: 30.,
            target_c: 60.,
            low_vents_mm2: 0.,
            high_vents_mm2: 0.,
            vent_rise_mm: 0.,
            // Gives a useful starting comparison; makers can enter the fan's rating.
            fan_cfm: 30.,
            wind_m_s: 0.,
            solved: None,
            problem: None,
            labels: Vec::new(),
            csv_message: None,
        }
    }
}

/// Shown bodies can be assigned a thermal role; validate participating geometry before estimating.
fn candidates(doc: &Document) -> Vec<BodyId> {
    doc.ids().filter(|&id| doc.is_body_shown(id)).collect()
}

/// Facts measured from one actual evaluated part. Box walls need volume and
/// bounds; heat sources additionally need the actual meshed surface area.
struct Measured {
    low: Point,
    high: Point,
    volume_mm3: f64,
    surface_mm2: f64,
}

fn measure(doc: &Document, kernel: &Kernel, id: BodyId, inside: bool) -> Result<Measured, String> {
    let body = &doc.bodies()[doc.index_of(id).ok_or("A heat part no longer exists")?];
    let name = doc.body_info(id).name;
    let evaluated = kernel.evaluate(body);
    let actual = evaluated.as_ref().as_ref()
        .map_err(|problem| format!("Heat estimate cannot evaluate {name}: {problem}"))?;
    let facts = &actual.facts;
    let invalid = || format!("Heat estimate cannot measure {name}: its actual geometry is invalid or empty.");
    if !facts.valid || !facts.volume.is_finite() || facts.volume <= 0.
        || actual.mesh.mesh.triangles.is_empty()
        || (0..3).any(|i| !facts.lower[i].is_finite() || !facts.upper[i].is_finite()
            || facts.upper[i] <= facts.lower[i])
    {
        return Err(invalid());
    }
    let surface_mm2 = if inside {
        let mesh = &actual.mesh.mesh;
        let area: f64 = mesh.triangles.iter().map(|t| {
            let [a, b, c] = t.map(|i| glam::DVec3::from_array(mesh.vertices[i]));
            0.5 * (b - a).cross(c - a).length()
        }).sum();
        if !area.is_finite() || area <= 0. {
            return Err(invalid());
        }
        area
    } else {
        0.
    };
    Ok(Measured { low: facts.lower, high: facts.upper, volume_mm3: facts.volume, surface_mm2 })
}

impl Panel {
    /// First guess at who is who: the biggest body, and any body about as wide
    /// (a lid), make the box; everything else sits inside.
    fn guess_roles(&mut self, doc: &Document) {
        let ids = candidates(doc);
        self.roles.retain(|id, _| ids.contains(id));
        if ids.iter().all(|id| self.roles.contains_key(id)) {
            return;
        }
        let footprint = |id: BodyId| {
            let s = doc.bodies()[doc.index_of(id).unwrap()].size();
            s[0] * s[1]
        };
        let biggest = ids
            .iter()
            .copied()
            .filter(|&id| !crate::board::is_board_piece(doc, id))
            .map(footprint)
            .fold(0., f64::max);
        for &id in &ids {
            self.roles.entry(id).or_insert(
                if !crate::board::is_board_piece(doc, id) && footprint(id) >= 0.7 * biggest {
                    Role::Box
                } else {
                    Role::Inside
                },
            );
        }
    }

    /// The engine's inputs, measured from the model.
    fn case(
        &self,
        doc: &Document,
        kernel: &crate::engine_setting::Kernel,
        material: &Material,
    ) -> Result<(Enclosure, Vec<BodyId>, Point, Vec<Point>), String> {
        let ids = candidates(doc);
        let walls: Vec<_> = ids
            .iter()
            .copied()
            .filter(|id| self.roles.get(id) == Some(&Role::Box))
            .collect();
        let inside: Vec<_> = ids
            .iter()
            .copied()
            .filter(|id| self.roles.get(id) == Some(&Role::Inside))
            .collect();
        if walls.is_empty() {
            return Err("Mark at least one body as the box.".into());
        }
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        let mut solid = 0.;
        for id in walls {
            let wall = measure(doc, kernel, id, false)?;
            for i in 0..3 {
                low[i] = low[i].min(wall.low[i]);
                high[i] = high[i].max(wall.high[i]);
            }
            solid += wall.volume_mm3 * 1e-9;
        }
        let size = [0, 1, 2].map(|i| (high[i] - low[i]) * 1e-3);
        let area = 2. * (size[0] * size[1] + size[0] * size[2] + size[1] * size[2]);
        if size.iter().any(|s| !s.is_finite() || *s <= 0.) || !area.is_finite()
            || area <= 0. || !solid.is_finite() || solid <= 0.
        {
            return Err("The box's actual dimensions or volume cannot be measured.".into());
        }
        // Walls are thin: their volume over the outside area is the thickness.
        // On a shallow box, the half-height cap takes priority.
        let thickness = (solid / area).max(0.0004).min(0.5 * size[2]);
        let inner: f64 = size.iter().map(|s| (s - 2. * thickness).max(0.)).product();
        let mut sources = Vec::new();
        let mut centres = Vec::new();
        let mut taken = 0.;
        for &id in &inside {
            let part = measure(doc, kernel, id, true)?;
            centres.push([0, 1, 2].map(|i| 0.5 * part.low[i] + 0.5 * part.high[i]));
            let volume = part.volume_mm3 * 1e-9;
            taken += volume;
            sources.push(Source {
                name: doc.body_info(id).name,
                power_w: self.watts.get(&id).copied().unwrap_or(0.),
                area_m2: part.surface_mm2 * 1e-6,
                height_m: (part.high[2] - part.low[2]) * 1e-3,
                capacity_j_k: volume * PART_HEAT_CAPACITY,
            });
        }
        let case = Enclosure {
            ambient_c: self.ambient_c,
            height_m: size[2],
            air_m3: (inner - taken).max(inner * 0.1),
            wall: Wall {
                area_m2: area,
                thickness_m: thickness,
                conductivity_w_mk: material.conductivity_w_mk,
                density_kg_m3: material.density_kg_m3,
                heat_capacity_j_kgk: material.heat_capacity_j_kgk,
                emissivity: 0.9,
            },
            sources,
            vents: Vents {
                low_m2: self.low_vents_mm2 * 1e-6,
                high_m2: self.high_vents_mm2 * 1e-6,
                rise_m: self.vent_rise_mm * 1e-3,
            },
            fan_m3_s: estimated_fan_flow_cfm(
                self.fan_cfm,
                self.low_vents_mm2,
                self.high_vents_mm2,
            ) * CFM_TO_M3_S,
            wind_m_s: self.wind_m_s,
        };
        Ok((case, inside, [0, 1, 2].map(|i| high[i] - low[i]), centres))
    }

    /// What is still missing before the estimate means anything.
    fn setup_items(&self, doc: &Document) -> Vec<crate::sim_setup::Missing> {
        let ids = candidates(doc);
        let footprint = |id: BodyId| {
            let s = doc.bodies()[doc.index_of(id).unwrap()].size();
            s[0] * s[1]
        };
        let likely_box = ids
            .iter()
            .copied()
            .filter(|&id| !crate::board::is_board_piece(doc, id))
            .max_by(|&a, &b| footprint(a).total_cmp(&footprint(b)))
            .map(|id| id.number());
        let bodies = ids
            .iter()
            .filter_map(|&id| {
                let role = *self.roles.get(&id)?;
                Some(crate::sim_setup::HeatBody {
                    number: id.number(),
                    name: doc.body_info(id).name,
                    is_box: role == Role::Box,
                    is_inside: role == Role::Inside,
                    watts: self.watts.get(&id).copied().unwrap_or(0.),
                })
            })
            .collect();
        crate::sim_setup::heat(&crate::sim_setup::HeatInput {
            bodies,
            ambient_c: self.ambient_c,
            limit_c: self.target_c,
            likely_box,
        })
    }

    fn apply_fix(&mut self, fix: crate::sim_setup::Fix) {
        use crate::sim_setup::Fix;
        match fix {
            Fix::SetAmbient(c) => self.ambient_c = c,
            Fix::SetWatts(n, w) => {
                if let Some(id) = self.roles.keys().copied().find(|id| id.number() == n) {
                    self.watts.insert(id, w);
                }
            }
            Fix::MakeBox(n) => {
                if let Some(id) = self.roles.keys().copied().find(|id| id.number() == n) {
                    self.roles.insert(id, Role::Box);
                }
            }
            _ => {}
        }
    }

    /// Solve again only when an input changed.
    fn update(&mut self, doc: &Document, kernel: &Kernel, material: &Material) {
        let (case, ids, size_mm, centres) = match self.case(doc, kernel, material) {
            Ok(found) => found,
            Err(problem) => {
                self.solved = None;
                self.labels.clear();
                self.problem = Some(problem);
                return;
            }
        };
        self.problem = None;
        if let Some(solved) = self.solved.as_mut().filter(|s| s.case == case && s.ids == ids) {
            // A source can move without changing the lumped thermal model's
            // inputs. Keep the computed temperatures, but their labels must
            // follow the current evaluated geometry (and the displayed box
            // dimensions must reflect the current outside bounds).
            solved.size_mm = size_mm;
            self.labels = heat_labels(&solved.result, &centres);
            return;
        }
        let result = solve_pair(&case);
        self.labels = heat_labels(&result, &centres);
        self.solved = Some(Solved {
            case,
            ids,
            size_mm,
            result,
        });
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        kernel: &crate::engine_setting::Kernel,
        material: &Material,
        airflow_speed: Option<f64>,
    ) {
        self.guess_roles(doc);
        ui.weak("Quick estimate: how hot the box and the parts inside get.");
        let setup = self.setup_items(doc);
        if let Some(fix) = crate::sim_setup::show(ui, &setup) {
            self.apply_fix(fix);
        }
        ui.add_space(4.);
        ui.strong("Bodies");
        egui::Grid::new("heat-bodies")
            .num_columns(3)
            .min_col_width(40.)
            .show(ui, |ui| {
                for id in candidates(doc) {
                    let role = self.roles.entry(id).or_insert(Role::Inside);
                    ui.add(egui::Label::new(doc.body_info(id).name).truncate(true));
                    egui::ComboBox::from_id_source(("heat-role", id.number()))
                        .width(78.)
                        .selected_text(match role {
                            Role::Box => "Box",
                            Role::Inside => "Inside",
                            Role::Ignore => "Ignore",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(role, Role::Box, "Box");
                            ui.selectable_value(role, Role::Inside, "Inside");
                            ui.selectable_value(role, Role::Ignore, "Ignore");
                        });
                    if *role == Role::Inside {
                        let watts = self.watts.entry(id).or_insert(0.);
                        ui.add(
                            egui::DragValue::new(watts)
                                .suffix(" W")
                                .speed(0.05)
                                .clamp_range(0. ..=200.)
                                .max_decimals(2),
                        );
                    } else {
                        ui.label("");
                    }
                    ui.end_row();
                }
            });
        ui.add_space(4.);
        egui::Grid::new("heat-settings")
            .num_columns(2)
            .min_col_width(98.)
            .show(ui, |ui| {
                input(ui, "Room", &mut self.ambient_c, " °C", 0.5);
                input(ui, "Low vents", &mut self.low_vents_mm2, " mm²", 1.);
                input(ui, "High vents", &mut self.high_vents_mm2, " mm²", 1.);
                input(ui, "Part temperature limit", &mut self.target_c, " °C", 0.5);
            });
        crate::calm::advanced(ui, "heat-airflow", |ui| {
            egui::Grid::new("heat-airflow")
                .num_columns(2)
                .min_col_width(98.)
                .show(ui, |ui| {
                    input(ui, "Vent height apart", &mut self.vent_rise_mm, " mm", 0.5);
                    input(ui, "Fan rated", &mut self.fan_cfm, " CFM", 0.1);
                    ui.label("Estimated fan flow");
                    ui.weak(format!(
                        "{:.1} CFM (2 m/s vent-area heuristic)",
                        estimated_fan_flow_cfm(
                            self.fan_cfm,
                            self.low_vents_mm2,
                            self.high_vents_mm2,
                        )
                    ));
                    input(ui, "Wind outside", &mut self.wind_m_s, " m/s", 0.05);
                });
        });
        for value in [
            &mut self.low_vents_mm2,
            &mut self.high_vents_mm2,
            &mut self.vent_rise_mm,
            &mut self.fan_cfm,
            &mut self.wind_m_s,
        ] {
            *value = value.max(0.);
        }
        if let Some(speed) = airflow_speed.filter(|&s| s != self.wind_m_s) {
            if ui
                .small_button(format!("Use the airflow run's {speed:.2} m/s"))
                .clicked()
            {
                self.wind_m_s = speed;
            }
        }
        ui.weak(format!(
            "Walls: {} ({} W/m·K). Vents only draw air with some above others.",
            material.name, material.conductivity_w_mk
        ));
        self.update(doc, kernel, material);
        ui.separator();
        if let Some(problem) = &self.problem {
            ui.colored_label(Color32::LIGHT_RED, problem);
        }
        let Some(solved) = &self.solved else {
            return;
        };
        match &solved.result {
            Err(error) => {
                ui.colored_label(Color32::LIGHT_RED, error);
            }
            Ok((estimate, warm, cool, no_fan)) => {
                results(
                    ui,
                    solved,
                    estimate,
                    warm,
                    cool,
                    no_fan,
                    material,
                    self.target_c,
                    &mut self.csv_message,
                );
            }
        }
    }

    /// One plain line on the last estimate; none until a part has watts.
    pub fn verdict(&self, material: &Material) -> Option<crate::sim_hub::Verdict> {
        use crate::sim_hub::{heat_verdict, softening_verdict};
        let (estimate, ..) = self.solved.as_ref()?.result.as_ref().ok()?;
        let case = &self.solved.as_ref()?.case;
        if case.sources.iter().map(|s| s.power_w).sum::<f64>() <= 0. {
            return None;
        }
        let (source, &hottest) = case
            .sources
            .iter()
            .zip(&estimate.sources_c)
            .max_by(|a, b| a.1.total_cmp(b.1))?;
        let limit = heat_verdict(&source.name, hottest, self.target_c);
        let touching = estimate.wall_inside_c.max(estimate.air_c);
        Some(limit.worst(softening_verdict(material.name, touching, material.softens_c)))
    }

    /// The last estimate as a saveable sheet; none until it has run.
    pub(crate) fn sheet(
        &self,
        material: &Material,
        verdict: Option<&crate::sim_hub::Verdict>,
    ) -> Option<crate::sim_export::Sheet> {
        let solved = self.solved.as_ref()?;
        let (estimate, ..) = solved.result.as_ref().ok()?;
        Some(estimate_sheet(&solved.case, estimate, self.target_c, self.fan_cfm, material, verdict))
    }

    /// Temperature labels on the heat sources in the viewport.
    pub fn draw_labels(&self, ctx: &egui::Context, bounds: egui::Rect, view: crate::camera::View) {
        let painter = ctx
            .layer_painter(egui::LayerId::background())
            .with_clip_rect(bounds);
        let ambient = self.ambient_c;
        for &(centre, t) in &self.labels {
            let [x, y, _] = view.project(centre);
            let at = Pos2::new(
                bounds.center().x + x * bounds.width() * 0.5,
                bounds.center().y - y * bounds.height() * 0.5,
            );
            let colour = heat_colour(t, ambient);
            painter.circle(at, 6., colour, Stroke::new(1.5, Color32::WHITE));
            let text = crate::units::celsius(t);
            let galley =
                painter.layout_no_wrap(text, egui::FontId::proportional(13.), Color32::WHITE);
            let rect =
                egui::Rect::from_min_size(at + Vec2::new(10., -10.), galley.size()).expand(4.);
            painter.rect_filled(rect, 4., Color32::from_black_alpha(190));
            painter.galley(rect.min + Vec2::splat(4.), galley, Color32::WHITE);
        }
    }
}

/// Blue at room temperature, through yellow, to red 40 K above it.
fn heat_labels(result: &Result<(Estimate, Curve, Curve, Estimate), String>, centres: &[Point]) -> Vec<(Point, f64)> {
    match result {
        Ok((estimate, ..)) => centres.iter().copied().zip(estimate.sources_c.iter().copied()).collect(),
        Err(_) => Vec::new(),
    }
}

fn heat_colour(t: f64, ambient: f64) -> Color32 {
    let x = ((t - ambient) / 40.).clamp(0., 1.) as f32;
    let mix = |a: [u8; 3], b: [u8; 3], f: f32| {
        Color32::from_rgb(
            (a[0] as f32 + (b[0] as f32 - a[0] as f32) * f) as u8,
            (a[1] as f32 + (b[1] as f32 - a[1] as f32) * f) as u8,
            (a[2] as f32 + (b[2] as f32 - a[2] as f32) * f) as u8,
        )
    };
    let (cool, warm, hot) = ([90, 150, 235], [245, 205, 80], [235, 70, 60]);
    if x < 0.5 {
        mix(cool, warm, x * 2.)
    } else {
        mix(warm, hot, (x - 0.5) * 2.)
    }
}

/// Keep geometry, heat load and room conditions identical between comparisons.
fn solve_pair(case: &Enclosure) -> Result<(Estimate, Curve, Curve, Estimate), String> {
    let estimate = case.steady()?;
    let span = case.settling_scale_s();
    let (warm, cool) = case.temperature_curves(span, 120)?;
    let mut no_fan_case = case.clone();
    no_fan_case.fan_m3_s = 0.;
    let no_fan = no_fan_case.steady()?;
    Ok((estimate, warm, cool, no_fan))
}

fn peak_temperature(estimate: &Estimate) -> f64 {
    estimate.hottest_c()
}

struct Crossing {
    time_s: f64,
    end_sample: usize,
    fraction: f64,
}

fn first_crossing(curve: &Curve, target_c: f64) -> Option<Crossing> {
    let mut samples = curve
        .times_s
        .iter()
        .copied()
        .zip(curve.hottest_c.iter().copied());
    let (mut previous_s, mut previous_c) = samples.next()?;
    if previous_c >= target_c {
        return Some(Crossing {
            time_s: previous_s,
            end_sample: 0,
            fraction: 0.,
        });
    }
    for (index, (time_s, temp_c)) in samples.enumerate() {
        if temp_c >= target_c {
            let fraction = (target_c - previous_c) / (temp_c - previous_c);
            return Some(Crossing {
                time_s: if fraction == 1. {
                    time_s
                } else {
                    previous_s + fraction * (time_s - previous_s)
                },
                end_sample: index + 1,
                fraction,
            });
        }
        (previous_s, previous_c) = (time_s, temp_c);
    }
    None
}

#[allow(clippy::too_many_arguments)] // plain UI plumbing; a struct would add noise
fn results(
    ui: &mut egui::Ui,
    solved: &Solved,
    e: &Estimate,
    warm: &Curve,
    cool: &Curve,
    no_fan: &Estimate,
    material: &Material,
    target_c: f64,
    csv_message: &mut Option<String>,
) {
    let case = &solved.case;
    let power: f64 = case.sources.iter().map(|s| s.power_w).sum();
    ui.strong(format!(
        "Peak temperature: no fan {:.1} °C  ·  with fan ({:.0} CFM) {:.1} °C",
        peak_temperature(no_fan), case.fan_m3_s / CFM_TO_M3_S, peak_temperature(e)
    ));
    ui.strong(format!(
        "Air inside {:.1} °C  ·  walls {:.1} °C inside, {:.1} °C outside",
        e.air_c, e.wall_inside_c, e.wall_outside_c
    ));
    for (source, t) in case.sources.iter().zip(&e.sources_c) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.), Sense::hover());
            ui.painter()
                .circle_filled(rect.center(), 5., heat_colour(*t, case.ambient_c));
            ui.label(format!(
                "{}  {:.1} °C  ({} W)",
                source.name, t, source.power_w
            ));
        });
    }
    ui.weak(format!(
        "Measured: {:.0} × {:.0} × {:.0} mm box, {:.1} mm walls, {:.0} cm³ of air",
        solved.size_mm[0],
        solved.size_mm[1],
        solved.size_mm[2],
        case.wall.thickness_m * 1e3,
        case.air_m3 * 1e6,
    ));
    // Electronics are usually rated to about 125 °C.
    for (source, &t) in case.sources.iter().zip(&e.sources_c) {
        if t > 125. {
            ui.colored_label(
                Color32::from_rgb(240, 90, 80),
                format!(
                    "⚠ {} reaches {t:.0} °C: it's too small to lose {} W into the air by itself. Real parts pass most of their heat into the circuit board or a heatsink, so add the board as an Inside body, or a heatsink.",
                    source.name, source.power_w
                ),
            );
        }
    }
    // Softening: the inside of the wall and anything touching it.
    let touching = e.wall_inside_c.max(e.air_c);
    if touching >= material.softens_c {
        ui.colored_label(
            Color32::from_rgb(240, 90, 80),
            format!(
                "⚠ {} softens at about {:.0} °C and the inside reaches {:.0} °C. Use PETG, add vents or a fan, or lower the power.",
                material.name, material.softens_c, touching
            ),
        );
    } else if touching >= material.softens_c - 10. {
        ui.colored_label(
            Color32::from_rgb(240, 190, 80),
            format!(
                "Within 10 °C of where {} softens ({:.0} °C). Fine for a while; tight on a hot day.",
                material.name, material.softens_c
            ),
        );
    } else if power > 0. {
        ui.colored_label(
            Color32::from_rgb(120, 200, 130),
            format!(
                "{} stays well below its softening point ({:.0} °C).",
                material.name, material.softens_c
            ),
        );
    }
    if power > 0. {
        let p = e.paths;
        ui.label(format!(
            "Heat leaves by: air on the walls {:.0}%  ·  infrared {:.0}%  ·  vents and fan {:.0}%",
            100. * p.convection_w / power,
            100. * p.radiation_w / power,
            100. * p.airflow_w / power,
        ));
        if e.airflow_m3_s > 0. {
            ui.weak(format!(
                "{:.2} L/min of air through the box",
                e.airflow_m3_s * 60_000.
            ));
        }
    } else {
        ui.weak("Give a part some watts to see how it warms up.");
    }
    if !case.sources.is_empty() {
        ui.add_space(4.);
        let crossing = first_crossing(warm, target_c);
        let tc = crate::units::celsius(target_c);
        ui.label(match crossing.as_ref().map(|hit| hit.time_s) {
            Some(0.) => format!("The hottest part is already at or above {tc} at switch-on."),
            Some(seconds) => {
                let elapsed = if seconds < 90. {
                    format!("{seconds:.1} s")
                } else {
                    format!("{:.1} min", seconds / 60.)
                };
                format!("The hottest part is estimated to reach {tc} {elapsed} after switch-on.")
            }
            None => format!("The hottest part stays below {tc} during the simulated warm-up."),
        });
        ui.label("Switched on, then off: how far each has got to its settled temperature");
        chart(ui, warm, cool, case.ambient_c, crossing);
        if ui.small_button("Save curve as CSV…").clicked() {
            let hottest = case
                .sources
                .iter()
                .zip(&e.sources_c)
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map_or("Hottest part".to_string(), |(s, _)| {
                    format!("{} (hottest)", s.name)
                });
            let text = curve_csv(
                &warm.times_s,
                &[(hottest, &warm.hottest_c[..]), ("Air inside".into(), &warm.air_c[..])],
                case.ambient_c,
            );
            if let Some(message) = save_csv(&text, warm.times_s.len()) {
                *csv_message = Some(message);
            }
        }
        if let Some(message) = csv_message.as_ref() {
            ui.weak(message);
        }
    }
    if power > 0. {
        let minutes = |s: Option<f64>| {
            s.map_or("—".into(), |s| {
                if s < 90. {
                    format!("{s:.0} s")
                } else {
                    format!("{:.0} min", s / 60.)
                }
            })
        };
        ui.weak(format!(
            "The box is 90% warm after {}, and holds its heat: 90% cooled {} after switching off.",
            minutes(warm.air_time_to(0.9)),
            minutes(cool.air_time_to(0.9)),
        ));
    }
    ui.weak("Estimate for still room air and simple shapes: expect the rise within about ±30%.");
}

/// Inputs, results and one row per heat source for "Save results…". The
/// warm-up curve keeps its own "Save curve as CSV…" button.
fn estimate_sheet(
    case: &Enclosure,
    estimate: &Estimate,
    limit_c: f64,
    fan_cfm: f64,
    material: &Material,
    verdict: Option<&crate::sim_hub::Verdict>,
) -> crate::sim_export::Sheet {
    use crate::sim_export::{num, Sheet};
    let rows = case
        .sources
        .iter()
        .zip(&estimate.sources_c)
        .map(|(s, t)| vec![s.name.clone(), num(s.power_w, 2), num(*t, 1)])
        .collect();
    let p = estimate.paths;
    Sheet::new("Heat")
        .input("Room temperature", case.ambient_c, 1, "°C")
        .input("Part temperature limit", limit_c, 1, "°C")
        .input_text("Wall material", material.name)
        .input("Wall conductivity", material.conductivity_w_mk, 3, "W/m·K")
        .input("Total power", case.sources.iter().map(|s| s.power_w).sum(), 2, "W")
        .input("Low vents", case.vents.low_m2 * 1e6, 0, "mm²")
        .input("High vents", case.vents.high_m2 * 1e6, 0, "mm²")
        .input("Vent height apart", case.vents.rise_m * 1000., 1, "mm")
        .input("Fan rated", fan_cfm, 1, "CFM")
        .input("Wind outside", case.wind_m_s, 2, "m/s")
        .result("Hottest point", estimate.hottest_c(), 1, "°C")
        .result("Air inside", estimate.air_c, 1, "°C")
        .result("Inside wall", estimate.wall_inside_c, 1, "°C")
        .result("Outside wall", estimate.wall_outside_c, 1, "°C")
        .result("Air through the box", estimate.airflow_m3_s * 60_000., 2, "L/min")
        .result("Heat leaving by wall convection", p.convection_w, 2, "W")
        .result("Heat leaving by infrared", p.radiation_w, 2, "W")
        .result("Heat leaving by vents and fan", p.airflow_w, 2, "W")
        .verdict(verdict)
        .points("Heat sources", &["Part", "Power (W)", "Temperature (°C)"], rows)
}

/// The warm-up curve as CSV: `time_s`, `time_min`, one column per named
/// temperature (°C, 1 decimal), then the room temperature. Missing or NaN
/// values are left as empty cells.
fn curve_csv(times_s: &[f64], series: &[(String, &[f64])], ambient_c: f64) -> String {
    let mut out = String::from("time_s,time_min");
    for (name, _) in series {
        out.push(',');
        out.push_str(&cad_io::csv_field(name));
    }
    out.push_str(",ambient\r\n");
    let temp = |v: Option<f64>| match v {
        Some(v) if v.is_finite() => format!("{v:.1}"),
        _ => String::new(),
    };
    for (i, &t) in times_s.iter().enumerate() {
        out.push_str(&format!("{:.1},{:.2}", t, t / 60.));
        for (_, values) in series {
            out.push(',');
            out.push_str(&temp(values.get(i).copied()));
        }
        out.push(',');
        out.push_str(&temp(Some(ambient_c)));
        out.push_str("\r\n");
    }
    out
}

/// Ask where to save, then write the CSV. `None` when the dialog is cancelled.
fn save_csv(text: &str, rows: usize) -> Option<String> {
    let path = rfd::FileDialog::new()
        .set_title("Save warm-up curve")
        .set_file_name("warmup.csv")
        .add_filter("CSV", &["csv"])
        .save_file()?;
    let path = path.with_extension("csv");
    Some(match crate::recovery::write_export(&path, text.as_bytes(), None) {
        Ok(()) => format!(
            "Saved {rows} rows to {}",
            path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned()
            )
        ),
        Err(err) => format!("Could not save the curve: {err}"),
    })
}

/// The warm-up curve, then the cool-down curve after it, each drawn as how far
/// it has got (0% at room temperature, 100% settled), so a tiny hot part and
/// the slow box air share one chart.
fn chart(ui: &mut egui::Ui, warm: &Curve, cool: &Curve, ambient: f64, crossing: Option<Crossing>) {
    let (response, painter) =
        ui.allocate_painter(Vec2::new(ui.available_width(), 90.), Sense::hover());
    let rect = response.rect.shrink(4.);
    let span = warm.times_s.last().copied().unwrap_or(1.);
    let point = |time: f64, share: f64| {
        Pos2::new(
            rect.left() + rect.width() * (time / (2. * span)) as f32,
            rect.bottom() - rect.height() * share.clamp(0., 1.) as f32,
        )
    };
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1., Color32::GRAY),
    );
    let middle = rect.left() + rect.width() * 0.5;
    painter.line_segment(
        [
            Pos2::new(middle, rect.top()),
            Pos2::new(middle, rect.bottom()),
        ],
        Stroke::new(1., Color32::from_gray(90)),
    );
    let part = Color32::from_rgb(240, 120, 70);
    let air = Color32::LIGHT_BLUE;
    let share = |temp: f64, settled: f64| (temp - ambient) / (settled - ambient).max(1e-9);
    for (curve, offset) in [(warm, 0.), (cool, span)] {
        for (values, colour) in [(&curve.hottest_c, part), (&curve.air_c, air)] {
            // Settled temperature: the end of the warm-up, the start of the cool-down.
            let settled = if offset == 0. {
                values.last()
            } else {
                values.first()
            }
            .copied()
            .unwrap_or(ambient);
            painter.add(egui::Shape::line(
                curve
                    .times_s
                    .iter()
                    .zip(values)
                    .map(|(&s, &t)| point(offset + s, share(t, settled)))
                    .collect(),
                Stroke::new(2., colour),
            ));
        }
    }
    let label = |at: Pos2, text: String, colour: Color32| {
        painter.text(
            at,
            egui::Align2::LEFT_TOP,
            text,
            egui::FontId::proportional(11.),
            colour,
        );
    };
    label(
        rect.left_top() + Vec2::new(3., 2.),
        "settled".into(),
        Color32::GRAY,
    );
    label(
        Pos2::new(rect.left() + 3., rect.bottom() - 14.),
        format!("{ambient:.0} °C  on"),
        Color32::GRAY,
    );
    label(
        Pos2::new(middle + 3., rect.top() + 2.),
        format!("off at {:.0} min", span / 60.),
        Color32::GRAY,
    );
    // Legend low in the warm-up half, where the curves have already risen.
    label(
        Pos2::new(middle - 48., rect.bottom() - 30.),
        "■ part".into(),
        part,
    );
    label(
        Pos2::new(middle - 48., rect.bottom() - 16.),
        "■ air".into(),
        air,
    );
    if let Some(hit) = crossing {
        let settled = warm.hottest_c.last().copied().unwrap_or(ambient);
        let sample_share = |i| share(warm.hottest_c[i], settled).clamp(0., 1.);
        let before = sample_share(hit.end_sample.saturating_sub(1));
        let after = sample_share(hit.end_sample);
        let at = point(hit.time_s, before + hit.fraction * (after - before));
        painter.circle(at, 4., part, Stroke::new(1.5, ui.visuals().text_color()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print_profile::MATERIALS;

    fn warm_curve(times_s: &[f64], hottest_c: &[f64]) -> Curve {
        Curve {
            times_s: times_s.to_vec(),
            hottest_c: hottest_c.to_vec(),
            air_c: vec![40.; times_s.len()],
        }
    }

    fn crossing_time(warm: &Curve, target_c: f64) -> Option<f64> {
        first_crossing(warm, target_c).map(|hit| hit.time_s)
    }

    #[test]
    fn fan_flow_is_reduced_by_restricted_vents_and_recovers_with_larger_vents() {
        let restricted = estimated_fan_flow_cfm(30., 1_000., 1_000.);
        let roomy = estimated_fan_flow_cfm(30., 50_000., 50_000.);
        assert!(restricted < 30.);
        assert!(roomy > restricted);
        assert_eq!(roomy, 30.);
    }

    #[test]
    fn fan_flow_handles_zero_negative_and_non_finite_inputs() {
        assert_eq!(estimated_fan_flow_cfm(30., 0., 0.), 0.);
        assert_eq!(estimated_fan_flow_cfm(-1., 50_000., 50_000.), 0.);
        assert_eq!(estimated_fan_flow_cfm(f64::NAN, 50_000., 50_000.), 0.);
        assert_eq!(estimated_fan_flow_cfm(30., f64::INFINITY, -1.), 0.);
    }

    #[test]
    fn csv_has_header_and_one_decimal_rows() {
        let hot = [30., 41.26];
        let csv = curve_csv(&[0., 90.], &[("Chip".into(), &hot[..])], 30.);
        assert_eq!(
            csv,
            "time_s,time_min,Chip,ambient\r\n0.0,0.00,30.0,30.0\r\n90.0,1.50,41.3,30.0\r\n"
        );
    }

    #[test]
    fn csv_names_with_commas_and_quotes_are_escaped() {
        let v = [1.];
        let csv = curve_csv(&[0.], &[("A, B".into(), &v[..]), ("5\" fan".into(), &v[..])], 30.);
        assert!(csv.starts_with("time_s,time_min,\"A, B\",\"5\"\" fan\",ambient\r\n"));
    }

    #[test]
    fn csv_empty_curve_is_header_only() {
        assert_eq!(curve_csv(&[], &[("Chip".into(), &[][..])], 30.), "time_s,time_min,Chip,ambient\r\n");
    }

    #[test]
    fn csv_nan_is_an_empty_cell() {
        let v = [f64::NAN];
        let csv = curve_csv(&[0.], &[("Chip".into(), &v[..])], 30.);
        assert!(csv.ends_with("0.0,0.00,,30.0\r\n"));
    }

    #[test]
    fn heat_countdown_interpolates_between_samples() {
        let warm = warm_curve(&[0., 20.], &[40., 60.]);
        let hit = first_crossing(&warm, 50.).unwrap();
        assert_eq!(hit.time_s, 10.);
        assert_eq!(hit.end_sample, 1);
        assert_eq!(hit.fraction, 0.5);
    }

    #[test]
    fn heat_countdown_hits_exact_samples() {
        let warm = warm_curve(&[0., 10., 20.], &[40., 50., 60.]);
        assert_eq!(crossing_time(&warm, 50.), Some(10.));
        assert_eq!(crossing_time(&warm, 60.), Some(20.));
    }

    #[test]
    fn heat_countdown_starts_at_zero_for_limits_already_reached() {
        let warm = warm_curve(&[0., 20.], &[40., 60.]);
        assert_eq!(crossing_time(&warm, 40.), Some(0.));
        assert_eq!(crossing_time(&warm, 35.), Some(0.));
    }

    #[test]
    fn heat_countdown_stays_within_the_simulated_window() {
        let warm = warm_curve(&[0., 20.], &[40., 60.]);
        assert_eq!(crossing_time(&warm, 65.), None);
    }

    #[test]
    fn heat_countdown_uses_the_first_crossing() {
        let warm = warm_curve(&[0., 10., 20., 30.], &[40., 60., 40., 50.]);
        assert_eq!(crossing_time(&warm, 50.), Some(5.));
    }

    #[test]
    fn heat_countdown_marks_the_warm_up_line() {
        let warm = warm_curve(&[0., 10., 20.], &[40., 60., 50.]);
        let ctx = egui::Context::default();
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                chart(ui, &warm, &warm, 40., first_crossing(&warm, 50.));
            });
        });
        let line = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Path(path) => Some(&path.points),
                _ => None,
            })
            .unwrap();
        let marker = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) => Some(circle.center),
                _ => None,
            })
            .unwrap();
        assert!((marker - line[0].lerp(line[1], 0.5)).length() < 0.01);
    }

    #[test]
    fn a_box_flatter_than_the_thinnest_wall_is_measured_without_crashing() {
        let mut doc = Document::default();
        doc.add(cad_model::Body::new([0.; 3], [40., 40., 0.5]).unwrap());
        doc.add(cad_model::Body::new([10., 10., 0.], [5., 5., 0.4]).unwrap());
        let kernel = crate::test_engine::kernel();
        let mut panel = Panel::default();
        panel.roles.insert(doc.id_at(0).unwrap(), Role::Box);
        panel.roles.insert(doc.id_at(1).unwrap(), Role::Inside);
        let (case, _, _, _) = panel.case(&doc, &kernel, &MATERIALS[0]).unwrap();
        assert!((case.wall.thickness_m - 0.00025).abs() < 1e-12, "{}", case.wall.thickness_m);
    }

    #[test]
    fn heat_inputs_use_the_actual_extended_solids() {
        use cad_model::{Body, Curve, Feature, Profile};
        let wall_points = [[40., 0., 0.], [40., 30., 0.], [40., 30., 20.], [40., 0., 20.]];
        let wall = Body::new([0.; 3], [40., 30., 20.]).unwrap().drawn()
            .with_feature(Feature::Extrude { profile: Profile {
                normal: [1., 0., 0.],
                curves: (0..4).map(|i| Curve::Line { a: wall_points[i], b: wall_points[(i + 1) % 4] }).collect(),
            }, distance: 100. }).unwrap();
        let part_points = [[5., 5., 7.], [7., 5., 7.], [7., 7., 7.], [5., 7., 7.]];
        let part = Body::new([5.; 3], [2.; 3]).unwrap().drawn()
            .with_feature(Feature::Extrude { profile: Profile {
                normal: [0., 0., 1.],
                curves: (0..4).map(|i| Curve::Line { a: part_points[i], b: part_points[(i + 1) % 4] }).collect(),
            }, distance: 4. }).unwrap();
        assert_eq!(wall.bounds().1[0], 40.);
        assert_eq!(part.size()[2], 2.);
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            assert!((kernel.evaluate(&wall).as_ref().as_ref().unwrap().facts.upper[0] - 140.).abs() < 1e-6);
            assert!((kernel.evaluate(&part).as_ref().as_ref().unwrap().facts.upper[2] - 11.).abs() < 1e-6);
            let doc = Document::from_bodies(vec![wall.clone(), part.clone()]);
            let mut panel = Panel::default();
            panel.roles.insert(doc.id_at(0).unwrap(), Role::Box);
            panel.roles.insert(doc.id_at(1).unwrap(), Role::Inside);
            let (case, _, size, _) = panel.case(&doc, &kernel, &MATERIALS[0]).unwrap();
            assert!((size[0] - 140.).abs() < 1e-6, "{engine:?}: heat box used recipe bounds {size:?}");
            assert!((case.wall.area_m2 - 0.0152).abs() < 1e-9);
            assert!((case.wall.thickness_m - 84_000e-9 / 0.0152).abs() < 1e-9);
            assert!((case.sources[0].height_m - 0.006).abs() < 1e-9);
            assert!((case.sources[0].area_m2 - 56e-6).abs() < 1e-9);
            assert!((case.sources[0].capacity_j_k - 24e-9 * PART_HEAT_CAPACITY).abs() < 1e-9);
        }
    }

    #[test]
    fn heat_refuses_failed_part_geometry_until_repaired_or_excluded() {
        use cad_model::{Body, Curve, Feature, Profile};
        let invalid = |body: &Body| {
            let normal = [0., 0., 1.];
            body.clone().drawn().with_feature(Feature::Extrude { profile: Profile {
                normal, curves: vec![Curve::Circle { centre: [1000., 1000., 1000.], normal, radius: 2. }],
            }, distance: 5. }).unwrap()
        };
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let (mut doc, _) = cad_fit::demo::switch_enclosure();
            let mut panel = Panel::default();
            panel.guess_roles(&doc);
            let wall = doc.id_at(0).unwrap();
            let source = doc.id_at(2).unwrap();
            let original_wall = doc.bodies()[0].clone();
            let original_source = doc.bodies()[2].clone();
            for (id, name) in [(wall, "Housing walls"), (source, "Heated knob")] {
                let mut info = doc.body_info(id);
                info.name = name.into();
                doc.set_body_info(id, info);
            }
            panel.watts.insert(source, 0.5);
            panel.update(&doc, &kernel, &MATERIALS[0]);
            assert!(panel.solved.as_ref().unwrap().result.is_ok());
            assert_eq!(panel.labels.len(), 1);

            let broken = invalid(&original_wall);
            assert!(kernel.evaluate(&broken).is_err());
            doc.modify(wall, broken).unwrap();
            let depth = doc.history_depth();
            panel.update(&doc, &kernel, &MATERIALS[0]);
            assert!(panel.solved.is_none(), "{engine:?}: invalid assigned wall yielded a partial heat estimate");
            assert!(panel.problem.as_ref().unwrap().contains("Housing walls"));
            assert!(panel.labels.is_empty());
            assert_eq!(doc.history_depth(), depth);
            doc.modify(wall, original_wall).unwrap();

            let broken = invalid(&original_source);
            assert!(kernel.evaluate(&broken).is_err());
            doc.modify(source, broken).unwrap();
            panel.update(&doc, &kernel, &MATERIALS[0]);
            assert!(panel.solved.is_none(), "invalid heat source yielded a fallback estimate");
            assert!(panel.problem.as_ref().unwrap().contains("Heated knob"));
            assert!(panel.labels.is_empty());
            panel.roles.insert(source, Role::Ignore);
            assert!(panel.case(&doc, &kernel, &MATERIALS[0]).unwrap().0.sources.is_empty());
            panel.roles.insert(source, Role::Inside);
            let mut info = doc.body_info(source);
            info.visible = false;
            doc.set_body_info(source, info.clone());
            assert!(panel.case(&doc, &kernel, &MATERIALS[0]).unwrap().0.sources.is_empty());
            info.visible = true;
            doc.set_body_info(source, info);
            doc.modify(source, original_source).unwrap();
            let depth = doc.history_depth();
            panel.update(&doc, &kernel, &MATERIALS[0]);
            assert!(panel.solved.as_ref().unwrap().result.is_ok());
            assert!(panel.problem.is_none());
            assert_eq!(panel.labels.len(), 1);
            assert_eq!(panel.watts[&source], 0.5);
            assert_eq!(doc.history_depth(), depth);
        }
    }

    #[test]
    fn heat_measures_a_very_shallow_box_without_panicking() {
        let doc = Document::from_bodies(vec![cad_model::Body::new([0.; 3], [20., 20., 0.6]).unwrap()]);
        let mut panel = Panel::default();
        panel.roles.insert(doc.id_at(0).unwrap(), Role::Box);
        let kernel = Kernel::default();
        // The wall estimate is capped at half the box height, so this still measures.
        assert!(panel.case(&doc, &kernel, &MATERIALS[0]).is_ok());
    }

    #[test]
    fn scene_replacement_resets_heat_roles_and_watts_for_reused_body_ids() {
        use cad_model::Body;
        let (old, _) = cad_fit::demo::switch_enclosure();
        let kernel = Kernel::default();
        let mut simulation = crate::simulation::Panel::default();
        simulation.heat.guess_roles(&old);
        let old_heater = old.id_at(2).unwrap();
        simulation.heat.watts.insert(old_heater, 0.5);
        simulation.heat.update(&old, &kernel, &MATERIALS[0]);
        assert!(simulation.heat.solved.as_ref().unwrap().result.is_ok());
        assert_eq!(simulation.heat.roles[&old.id_at(1).unwrap()], Role::Box);
        let mut player = crate::template_motion::Player::default();
        let mut meshes = crate::template_meshes::TemplateMeshes::default();
        crate::reset_scene_simulations_if_replaced(false, &mut simulation, &mut player, &mut meshes, false);
        assert_eq!(simulation.heat.watts[&old_heater], 0.5);
        assert!(simulation.heat.solved.is_some());

        let new = Document::from_bodies(vec![
            Body::new([0.; 3], [60., 40., 30.]).unwrap(),
            Body::new([10., 10., 10.], [5.; 3]).unwrap(),
            Body::new([20., 10., 10.], [3.; 3]).unwrap(),
        ]);
        let mut bytes = Vec::new();
        cad_io::encode(&new, &mut bytes).unwrap();
        let new = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(new.id_at(2), Some(old_heater));
        crate::reset_scene_simulations_if_replaced(true, &mut simulation, &mut player, &mut meshes, false);
        simulation.heat.guess_roles(&new);
        assert_eq!(simulation.heat.roles[&new.id_at(1).unwrap()], Role::Inside,
            "new scene inherited the old lid's Box role by reused ID");
        assert!(simulation.heat.watts.is_empty(), "new scene inherited old heater power");
        assert!(simulation.heat.solved.is_none());
        assert!(simulation.heat.labels.is_empty());
        simulation.heat.update(&new, &kernel, &MATERIALS[0]);
        assert_eq!(simulation.heat.solved.as_ref().unwrap().case.sources.len(), 2);
        assert!(simulation.heat.solved.as_ref().unwrap().case.sources.iter().all(|source| source.power_w == 0.));
    }

    fn heat_label_scene() -> Document {
        cad_io::decode("cadscene 15 mm\nextrude-rect 0 0 0 60 40 30\nbegin subtract\nextrude-rect 2 2 2 56 36 26\nend\nmeta 0 1 Enclosure\nextrude-rect 8 8 8 8 8 8\nmeta 0 1 Heater\n").unwrap()
    }

    #[test]
    fn heat_label_follows_a_moved_source_without_resolving_unchanged_thermal_inputs() {
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut doc = heat_label_scene();
            let mut panel = Panel::default();
            panel.guess_roles(&doc);
            let source = doc.id_at(1).unwrap();
            panel.watts.insert(source, 0.5);
            panel.update(&doc, &kernel, &MATERIALS[0]);
            let solved = panel.solved.as_ref().unwrap();
            let baseline_case = solved.case.clone();
            let times = solved.result.as_ref().unwrap().1.times_s.as_ptr();
            let before = panel.labels[0];
            let body = doc.bodies()[1].moved(&cad_model::Motion::translation([8., 0., 0.])).unwrap();
            doc.modify(source, body).unwrap();
            let (moved_case, _, _, _) = panel.case(&doc, &kernel, &MATERIALS[0]).unwrap();
            assert_eq!(moved_case, baseline_case, "{engine:?}: rigid source translation should leave the measured thermal inputs unchanged");
            let depth = doc.history_depth();
            panel.update(&doc, &kernel, &MATERIALS[0]);
            assert_eq!(panel.labels.len(), 1);
            assert!((panel.labels[0].0[0] - (before.0[0] + 8.)).abs() < 1e-6,
                "{engine:?}: label stayed at {:?} after source moved from {:?}", panel.labels[0].0, before.0);
            assert_eq!(panel.labels[0].1, before.1);
            assert_eq!(panel.solved.as_ref().unwrap().result.as_ref().unwrap().1.times_s.as_ptr(), times,
                "unchanged thermal solution should be reused");
            assert_eq!(doc.history_depth(), depth);
        }
    }

    #[test]
    fn heat_label_uses_the_actual_extended_source_centre() {
        use cad_model::{Curve, Feature, Profile};
        for engine in [cad_plop::Engine::Occt, cad_plop::Engine::Plop] {
            let kernel = Kernel::with_engine(engine);
            let mut doc = heat_label_scene();
            let id = doc.id_at(1).unwrap();
            let points = [[8., 8., 16.], [16., 8., 16.], [16., 16., 16.], [8., 16., 16.]];
            let body = doc.bodies()[1].clone().drawn().with_feature(Feature::Extrude {
                profile: Profile { normal: [0., 0., 1.],
                    curves: (0..4).map(|i| Curve::Line { a: points[i], b: points[(i+1)%4] }).collect() },
                distance: 4.,
            }).unwrap();
            assert_eq!(body.centre()[2], 12.);
            let actual = kernel.evaluate(&body);
            let facts = &actual.as_ref().as_ref().unwrap().facts;
            let centre_z = (facts.lower[2] + facts.upper[2]) * 0.5;
            assert!((centre_z - 14.).abs() < 1e-6);
            doc.modify(id, body).unwrap();
            let mut panel = Panel::default();
            panel.guess_roles(&doc);
            panel.watts.insert(id, 0.5);
            panel.update(&doc, &kernel, &MATERIALS[0]);
            assert!(panel.solved.as_ref().unwrap().result.is_ok());
            assert_eq!(panel.labels.len(), 1);
            assert!((panel.labels[0].0[2] - centre_z).abs() < 1e-6,
                "{engine:?}: source label uses base centre {:?}, actual centre z {centre_z}", panel.labels[0].0);
        }
    }

    #[test]
    fn the_switch_box_is_measured_and_warms_its_knob() {
        let (doc, _) = cad_fit::demo::switch_enclosure();
        let kernel = crate::test_engine::kernel();
        let mut panel = Panel::default();
        panel.guess_roles(&doc);
        let roles: Vec<_> = doc.ids().map(|id| panel.roles[&id]).collect();
        // Base and lid are the box; the small knob sits inside.
        assert_eq!(roles, [Role::Box, Role::Box, Role::Inside]);
        let knob = doc.id_at(2).unwrap();
        panel.watts.insert(knob, 0.5);
        // A fan only moves air through vents; the default box has none, so
        // open some or the fan comparison would be equal by design.
        panel.low_vents_mm2 = 2_000.;
        panel.high_vents_mm2 = 2_000.;
        panel.update(&doc, &kernel, &MATERIALS[0]);
        let solved = panel.solved.as_ref().unwrap();
        assert!(solved.case.fan_m3_s > 0.);
        // The demo's walls are 2 mm; bosses and ribs add a little.
        let wall_mm = solved.case.wall.thickness_m * 1e3;
        assert!((1.8..3.5).contains(&wall_mm), "{wall_mm} mm");
        let (estimate, warm, cool, no_fan) = solved.result.as_ref().unwrap();
        assert!(estimate.sources_c[0] > estimate.air_c && estimate.air_c > 30.);
        assert!(warm.time_to(0.9).is_some());
        assert!(cool.time_to(0.9).is_some());
        assert!(peak_temperature(estimate) < peak_temperature(no_fan));
        assert!(cool.air_time_to(0.9) < {
            let mut case_without_fan = solved.case.clone();
            case_without_fan.fan_m3_s = 0.;
            let span = case_without_fan.settling_scale_s();
            case_without_fan
                .temperature_curves(span, 120)
                .unwrap()
                .1
                .air_time_to(0.9)
        });
        assert_eq!(panel.labels.len(), 1);
        let pla = estimate.air_c;
        // PETG walls conduct a little better: a touch cooler inside.
        panel.update(&doc, &kernel, &MATERIALS[1]);
        let petg = panel
            .solved
            .as_ref()
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .0
            .air_c;
        assert!(petg < pla, "{petg} vs {pla}");
    }

    #[test]
    fn paired_cases_change_only_fan_airflow_and_handle_no_heat_sources() {
        let mut case = Enclosure {
            ambient_c: 30.,
            height_m: 0.1,
            air_m3: 0.001,
            wall: Wall {
                area_m2: 0.06,
                thickness_m: 0.002,
                conductivity_w_mk: 0.2,
                density_kg_m3: 1200.,
                heat_capacity_j_kgk: 1500.,
                emissivity: 0.9,
            },
            sources: Vec::new(),
            vents: Vents::default(),
            fan_m3_s: 0.,
            wind_m_s: 0.,
        };
        let result = solve_pair(&case).unwrap();
        assert_eq!(peak_temperature(&result.0), peak_temperature(&result.3));
        assert!(result.0.sources_c.is_empty());
        case.fan_m3_s = 30. * CFM_TO_M3_S;
        case.sources.push(Source {
            name: "heater".into(),
            power_w: 5.,
            area_m2: 0.01,
            height_m: 0.02,
            capacity_j_k: 20.,
        });
        let (with_fan, _, fan_cool, without_fan) = solve_pair(&case).unwrap();
        assert_eq!(with_fan.sources_c.len(), without_fan.sources_c.len());
        assert!(peak_temperature(&with_fan) < peak_temperature(&without_fan));
        let material = &crate::print_profile::MATERIALS[0];
        let verdict = crate::sim_hub::heat_verdict("heater", with_fan.sources_c[0], 60.);
        let csv = estimate_sheet(&case, &with_fan, 60., 30., material, Some(&verdict)).to_csv("Box, lid");
        assert!(csv.starts_with("Scene,\"Box, lid\"\r\n"));
        assert!(csv.contains("Section,Name,Value,Unit\r\n"));
        assert!(csv.contains("Input,Room temperature,30.0,°C\r\n"));
        assert!(csv.contains("Result,Hottest point,"));
        assert!(csv.contains("Verdict,"));
        assert!(csv.contains("heater,5.00,"));
        let no_fan_case = Enclosure { fan_m3_s: 0., ..case.clone() };
        let no_fan_cool = no_fan_case
            .temperature_curves(no_fan_case.settling_scale_s(), 120)
            .unwrap()
            .1;
        assert!(fan_cool.air_time_to(0.9) < no_fan_cool.air_time_to(0.9));
    }

    /// Timing only: `cargo test --release -p cad-view perf_ -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing: run on its own in a release build"]
    fn perf_quick_heat_estimate_on_the_enclosure_example() {
        // The switch enclosure example: 60 x 40 x 27 mm box, 2 mm plastic, 3 W inside.
        let (w, d, h) = (0.060, 0.040, 0.027);
        let case = Enclosure {
            ambient_c: 25.,
            height_m: h,
            air_m3: w * d * h * 0.8,
            wall: Wall {
                area_m2: 2. * (w * d + w * h + d * h),
                thickness_m: 0.002,
                conductivity_w_mk: 0.2,
                density_kg_m3: 1240.,
                heat_capacity_j_kgk: 1800.,
                emissivity: 0.9,
            },
            sources: vec![Source {
                name: "regulator".into(),
                power_w: 3.,
                area_m2: 0.0004,
                height_m: 0.01,
                capacity_j_k: 2.,
            }],
            vents: Vents::default(),
            fan_m3_s: 0.,
            wind_m_s: 0.,
        };
        crate::perf_timing_tests::report("quick heat estimate (solve_pair)", || {
            std::hint::black_box(solve_pair(&case).unwrap());
        });
    }
}
