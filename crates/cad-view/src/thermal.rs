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
use cad_occt::OcctKernel;
use cad_sim::thermal::{Curve, Enclosure, Estimate, Source, Vents, Wall};
use egui::{Color32, Pos2, Sense, Stroke, Vec2};
use std::collections::HashMap;

/// Electronics soak up roughly this much heat per volume (J/m³·K): between
/// circuit board and silicon.
const PART_HEAT_CAPACITY: f64 = 1.7e6;
const CFM_TO_M3_S: f64 = 0.000_471_947;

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
    result: Result<(Estimate, Curve, Curve), String>,
}

pub struct Panel {
    roles: HashMap<BodyId, Role>,
    watts: HashMap<BodyId, f64>,
    ambient_c: f64,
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
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            roles: HashMap::new(),
            watts: HashMap::new(),
            // A Singapore room without air-con.
            ambient_c: 30.,
            low_vents_mm2: 0.,
            high_vents_mm2: 0.,
            vent_rise_mm: 0.,
            fan_cfm: 0.,
            wind_m_s: 0.,
            solved: None,
            problem: None,
            labels: Vec::new(),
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

fn measure(doc: &Document, kernel: &OcctKernel, id: BodyId, inside: bool) -> Result<Measured, String> {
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
        kernel: &OcctKernel,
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
        if 0.5 * size[2] < 0.0004 {
            return Err("The box is too shallow for the 0.4 mm minimum wall estimate (needs at least 0.8 mm outside height).".into());
        }
        let thickness = (solid / area).clamp(0.0004, 0.5 * size[2]);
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
            fan_m3_s: self.fan_cfm * CFM_TO_M3_S,
            wind_m_s: self.wind_m_s,
        };
        Ok((case, inside, [0, 1, 2].map(|i| high[i] - low[i]), centres))
    }

    /// Solve again only when an input changed.
    fn update(&mut self, doc: &Document, kernel: &OcctKernel, material: &Material) {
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
        let result = case.steady().and_then(|estimate| {
            let span = case.settling_scale_s();
            Ok((
                estimate,
                case.warm_up(span, 120)?,
                case.cool_down(span, 120)?,
            ))
        });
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
        kernel: &OcctKernel,
        material: &Material,
        airflow_speed: Option<f64>,
    ) {
        self.guess_roles(doc);
        ui.weak("Quick estimate: how hot the box and the parts inside get.");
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
                input(ui, "Vent height apart", &mut self.vent_rise_mm, " mm", 0.5);
                input(ui, "Fan", &mut self.fan_cfm, " CFM", 0.1);
                input(ui, "Wind outside", &mut self.wind_m_s, " m/s", 0.05);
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
            Ok((estimate, warm, cool)) => results(ui, solved, estimate, warm, cool, material),
        }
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
            let text = format!("{t:.0} °C");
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
fn heat_labels(result: &Result<(Estimate, Curve, Curve), String>, centres: &[Point]) -> Vec<(Point, f64)> {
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

fn results(
    ui: &mut egui::Ui,
    solved: &Solved,
    e: &Estimate,
    warm: &Curve,
    cool: &Curve,
    material: &Material,
) {
    let case = &solved.case;
    let power: f64 = case.sources.iter().map(|s| s.power_w).sum();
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
        ui.add_space(4.);
        ui.label("Switched on, then off: how far each has got to its settled temperature");
        chart(ui, warm, cool, case.ambient_c);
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
    } else {
        ui.weak("Give a part some watts to see temperatures.");
    }
    ui.weak("Estimate for still room air and simple shapes: expect the rise within about ±30%.");
}

/// The warm-up curve, then the cool-down curve after it, each drawn as how far
/// it has got (0% at room temperature, 100% settled), so a tiny hot part and
/// the slow box air share one chart.
fn chart(ui: &mut egui::Ui, warm: &Curve, cool: &Curve, ambient: f64) {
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
            let rise = (settled - ambient).max(1e-9);
            painter.add(egui::Shape::line(
                curve
                    .times_s
                    .iter()
                    .zip(values)
                    .map(|(&s, &t)| point(offset + s, (t - ambient) / rise))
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print_profile::MATERIALS;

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
            let kernel = OcctKernel::with_engine(engine);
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
            let kernel = OcctKernel::with_engine(engine);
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
    fn heat_rejects_a_box_too_shallow_for_estimated_wall_thickness_without_panicking() {
        let doc = Document::from_bodies(vec![cad_model::Body::new([0.; 3], [20., 20., 0.6]).unwrap()]);
        let mut panel = Panel::default();
        panel.roles.insert(doc.id_at(0).unwrap(), Role::Box);
        let kernel = OcctKernel::default();
        assert!(panel.case(&doc, &kernel, &MATERIALS[0]).is_err());
    }

    #[test]
    fn scene_replacement_resets_heat_roles_and_watts_for_reused_body_ids() {
        use cad_model::Body;
        let (old, _) = cad_fit::demo::switch_enclosure();
        let kernel = OcctKernel::default();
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
            let kernel = OcctKernel::with_engine(engine);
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
            let kernel = OcctKernel::with_engine(engine);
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
        let kernel = OcctKernel::default();
        let mut panel = Panel::default();
        panel.guess_roles(&doc);
        let roles: Vec<_> = doc.ids().map(|id| panel.roles[&id]).collect();
        // Base and lid are the box; the small knob sits inside.
        assert_eq!(roles, [Role::Box, Role::Box, Role::Inside]);
        let knob = doc.id_at(2).unwrap();
        panel.watts.insert(knob, 0.5);
        panel.update(&doc, &kernel, &MATERIALS[0]);
        let solved = panel.solved.as_ref().unwrap();
        // The demo's walls are 2 mm; bosses and ribs add a little.
        let wall_mm = solved.case.wall.thickness_m * 1e3;
        assert!((1.8..3.5).contains(&wall_mm), "{wall_mm} mm");
        let (estimate, warm, _) = solved.result.as_ref().unwrap();
        assert!(estimate.sources_c[0] > estimate.air_c && estimate.air_c > 30.);
        assert!(warm.time_to(0.9).is_some());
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
}
