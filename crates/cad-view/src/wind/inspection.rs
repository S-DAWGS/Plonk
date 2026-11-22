//! Cross-sections and a part-fixed probe for recorded wind-tunnel results.
use super::recording::Recording;
use crate::camera::{Line, View};
use cad_sim::external::FlowSample;
use egui::{pos2, vec2, Color32, Pos2, Rect, Sense, Stroke};
use glam::Vec3;
use std::fmt::Write as _;

// Shared physical reference for pressure readouts, approximately 20 °C air.
use cad_sim::external::AIR_DENSITY_KG_M3;
const SOLID: Color32 = Color32::from_rgb(31, 36, 44);
const MARKER: Color32 = Color32::from_rgb(255, 126, 224);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Slice {
    #[default]
    Top,
    Side,
}

impl Slice {
    fn axes(self) -> (usize, usize) {
        match self {
            Self::Top => (1, 2),
            Self::Side => (2, 1),
        }
    }

    fn point(self, along: f32, across: f32, cut: f32) -> Vec3 {
        let mut point = Vec3::ZERO;
        let (vertical, normal) = self.axes();
        point.x = along;
        point[vertical] = across;
        point[normal] = cut;
        point
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Variable {
    #[default]
    Speed,
    Pressure,
}

impl Variable {
    fn value(self, sample: FlowSample) -> f32 {
        match self {
            Self::Speed => Vec3::from_array(sample.velocity_ratio).length(),
            Self::Pressure => sample.pressure_coefficient,
        }
    }

    fn color(self, sample: FlowSample) -> Color32 {
        let ratio = self.value(sample);
        let (a, b, mix) = match self {
            Self::Speed if ratio < 1. => (0, 1, ratio.clamp(0., 1.)),
            Self::Speed => (1, 2, ((ratio - 1.) / 0.5).clamp(0., 1.)),
            Self::Pressure if ratio < 0. => (3, 4, (1. + ratio).clamp(0., 1.)),
            Self::Pressure => (4, 0, ratio.clamp(0., 1.)),
        };
        let rgb = |i: usize| {
            [
                [255., 145., 48.],
                [50., 145., 236.],
                [70., 235., 198.],
                [55., 100., 225.],
                [83., 92., 108.],
            ][i]
        };
        let light = Vec3::from_array(rgb(a)).lerp(Vec3::from_array(rgb(b)), mix);
        Color32::from_rgb(light.x as u8, light.y as u8, light.z as u8)
    }

    fn draw_legend(self, ui: &mut egui::Ui) {
        let ([min, mid, max], labels) = match self {
            Self::Speed => ([0., 1., 1.5], ["0", "1× inlet", "1.5×+"]),
            Self::Pressure => ([-1., 0., 1.], ["Cp ≤ −1", "0", "≥ +1"]),
        };
        let width = (ui.available_width() - 10.).max(80.);
        let (bar, _) = ui.allocate_exact_size(vec2(width, 5.), Sense::hover());
        let painter = ui.painter_at(bar);
        let step = width / 48.;
        for i in 0..48 {
            let value = min + (max - min) * i as f32 / 47.;
            let color = self.color(FlowSample {
                velocity_ratio: [value, 0., 0.],
                pressure_coefficient: value,
            });
            painter.rect_filled(
                Rect::from_min_size(bar.min + vec2(i as f32 * step, 0.), vec2(step + 0.25, 5.)),
                0.,
                color,
            );
        }
        let (labels_rect, _) = ui.allocate_exact_size(vec2(width, 13.), Sense::hover());
        for (x, label, align) in [
            (labels_rect.left(), labels[0], egui::Align2::LEFT_CENTER),
            (
                labels_rect.left() + width * (mid - min) / (max - min),
                labels[1],
                egui::Align2::CENTER_CENTER,
            ),
            (labels_rect.right(), labels[2], egui::Align2::RIGHT_CENTER),
        ] {
            ui.painter().text(
                pos2(x, labels_rect.center().y),
                align,
                label,
                egui::FontId::proportional(11.),
                ui.visuals().text_color(),
            );
        }
    }
}

pub(super) struct Inspector {
    pub(super) open: bool,
    slice: Slice,
    variable: Variable,
    point: Vec3,
    copied: bool,
}

impl Default for Inspector {
    fn default() -> Self {
        Self {
            open: false,
            slice: Slice::Top,
            variable: Variable::Speed,
            point: Vec3::new(0.80, 0.50, 0.50),
            copied: false,
        }
    }
}

impl Inspector {
    pub(super) fn show(&mut self, ui: &mut egui::Ui, recording: &Recording, time: f64) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.variable, Variable::Speed, "Speed");
            ui.selectable_value(&mut self.variable, Variable::Pressure, "Pressure");
            ui.separator();
            ui.selectable_value(&mut self.slice, Slice::Top, "Top");
            ui.selectable_value(&mut self.slice, Slice::Side, "Side");
        });
        let (vertical, normal) = self.slice.axes();
        let cut = recording.slice_mm(normal, self.point[normal]);
        let cut_label = match self.slice {
            Slice::Top => "Height",
            Slice::Side => "Crosswind",
        };
        let slider = ui.add(
            egui::Slider::new(&mut self.point[normal], 0.0..=1.0)
                .show_value(false)
                .text(format!("{cut_label} {cut:+.1} mm")),
        );

        if slider.changed() {
            self.copied = false;
        }
        let width = (ui.available_width() - 10.).max(80.);
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, width * 0.44), Sense::click_and_drag());
        if response.clicked() || response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.point.x = ((pointer.x - rect.left()) / rect.width()).clamp(0., 1.);
                self.point[vertical] = ((rect.bottom() - pointer.y) / rect.height()).clamp(0., 1.);
                self.copied = false;
            }
        }

        let painter = ui.painter_at(rect);
        let size = vec2(rect.width() / 56., rect.height() / 24.);
        for y in 0..24 {
            for x in 0..56 {
                let point = self.slice.point(
                    (x as f32 + 0.5) / 56.,
                    1. - (y as f32 + 0.5) / 24.,
                    self.point[normal],
                );
                let color = recording
                    .measure(point, time)
                    .map_or(SOLID, |sample| self.variable.color(sample));
                let corner = rect.min + vec2(x as f32 * size.x, y as f32 * size.y);
                painter.rect_filled(
                    Rect::from_min_size(corner, size + vec2(0.30, 0.30)),
                    0.,
                    color,
                );
            }
        }
        let marker = pos2(
            rect.left() + self.point.x * rect.width(),
            rect.bottom() - self.point[vertical] * rect.height(),
        );
        painter.circle_stroke(marker, 5.5, Stroke::new(3.5, Color32::from_rgb(29, 16, 31)));
        painter.circle_stroke(marker, 5.5, Stroke::new(1.7, MARKER));
        self.variable.draw_legend(ui);
        ui.weak("Wind left to right · click to move probe");

        let [x, y, z] = recording.position(self.point, time).to_array();
        if let Some(sample) = recording.measure(self.point, time) {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{:.4} m/s   Δp {:+.5} Pa",
                        speed_ms(recording, sample),
                        pressure_pa(recording, sample)
                    ))
                    .color(MARKER)
                    .strong(),
                );
                if ui
                    .small_button(if self.copied { "Copied" } else { "Copy CSV" })
                    .on_hover_text("Copy probe position, speed and pressure for every timestamp")
                    .clicked()
                {
                    ui.output_mut(|output| output.copied_text = probe_csv(recording, self.point));
                    self.copied = true;
                }
            });
            ui.weak(format!("X {x:.1} · Y {y:.1} · Z {z:.1} mm"));
            ui.label(format!(
                "Along wind {:+.4} m/s · Cp {:+.2}",
                f64::from(sample.velocity_ratio[0]) * recording.reference_speed(),
                sample.pressure_coefficient
            ));
            history(ui, recording, self.point, self.variable, time);
        } else {
            ui.label(
                egui::RichText::new("Probe inside solid")
                    .color(MARKER)
                    .strong(),
            );
            ui.weak("Place the probe in a coloured fluid cell to measure it.");
        }
    }

    pub(super) fn marker(&self, recording: &Recording, view: View, time: f64) -> [Line; 2] {
        let [x, y, _] = view.project(recording.position(self.point, time).to_array());
        [([0.012, 0.], [-0.012, 0.]), ([0., 0.010], [0., -0.010])].map(|(a, b)| Line {
            a: [x + a[0], y + a[1], 0.],
            b: [x + b[0], y + b[1], 0.],
            color: [1., 0.49, 0.88],
            width: 2.,
            bias: 0.,
        })
    }
}

fn pressure_pa(recording: &Recording, sample: FlowSample) -> f64 {
    0.5 * AIR_DENSITY_KG_M3
        * recording.reference_speed().powi(2)
        * f64::from(sample.pressure_coefficient)
}

fn speed_ms(recording: &Recording, sample: FlowSample) -> f64 {
    recording.reference_speed() * f64::from(Vec3::from_array(sample.velocity_ratio).length())
}

fn history(ui: &mut egui::Ui, recording: &Recording, point: Vec3, variable: Variable, time: f64) {
    let values: Vec<_> = recording
        .sample_times()
        .filter_map(|t| {
            recording
                .measure(point, t)
                .map(|s| (t as f32, variable.value(s)))
        })
        .collect();
    let (rect, _) = ui.allocate_exact_size(
        vec2((ui.available_width() - 10.).max(80.), 39.),
        Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    let (lo, hi) = values
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), &(_, v)| {
            (min.min(v), max.max(v))
        });
    let middle = (lo + hi) * 0.5;
    let span = (hi - lo).max(0.01);
    let x = |t| rect.left() + rect.width() * t / recording.elapsed as f32;
    let y = |v| rect.center().y - rect.height() * 0.8 * (v - middle) / span;
    let path: Vec<Pos2> = values.iter().map(|&(t, v)| pos2(x(t), y(v))).collect();
    painter.rect_filled(rect, 4., SOLID);
    if path.len() > 1 {
        painter.add(egui::Shape::line(path, Stroke::new(1.3, MARKER)));
    }
    painter.vline(
        x(time as f32),
        rect.y_range(),
        Stroke::new(1., Color32::WHITE),
    );
    match variable {
        Variable::Speed => ui.weak(format!(
            "History {:.4}–{:.4} m/s",
            f64::from(lo) * recording.reference_speed(),
            f64::from(hi) * recording.reference_speed()
        )),
        Variable::Pressure => ui.weak(format!("History Cp {lo:+.3} to {hi:+.3}")),
    };
}

fn probe_csv(recording: &Recording, point: Vec3) -> String {
    let mut csv = String::from("time_s,world_x_mm,world_y_mm,world_z_mm,speed_relative_to_part_m_s,along_wind_m_s,pressure_delta_pa,pressure_coefficient\n");
    for time in recording.sample_times() {
        let Some(sample) = recording.measure(point, time) else {
            continue;
        };
        let [x, y, z] = recording.position(point, time).to_array();
        writeln!(
            csv,
            "{time:.8},{x:.7},{y:.7},{z:.7},{:.8},{:.8},{:.10},{:.8}",
            speed_ms(recording, sample),
            f64::from(sample.velocity_ratio[0]) * recording.reference_speed(),
            pressure_pa(recording, sample),
            sample.pressure_coefficient
        )
        .unwrap();
    }
    csv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_and_side_maps_sample_the_intended_cut() {
        assert_eq!(Slice::Top.point(0.2, 0.3, 0.4), Vec3::new(0.2, 0.3, 0.4));
        assert_eq!(Slice::Side.point(0.2, 0.3, 0.4), Vec3::new(0.2, 0.4, 0.3));
    }

    #[test]
    fn probe_csv_matches_the_measurement_and_exact_recording_endpoint() {
        use super::super::{recording, Case, Panel, Tunnel};
        use cad_model::{Body, BoxKernel, Tessellator};
        use glam::DVec3;
        use std::sync::atomic::{AtomicBool, AtomicU32};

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
        let recording =
            recording::solve(tunnel, shapes, &AtomicBool::new(false), &AtomicU32::new(0)).unwrap();
        let point = Inspector::default().point;
        let csv = probe_csv(&recording, point);
        let first = csv.lines().nth(1).unwrap();
        let last = csv.lines().last().unwrap();
        let parse =
            |line: &str| -> Vec<f64> { line.split(',').map(|s| s.parse().unwrap()).collect() };
        let first = parse(first);
        let last = parse(last);
        assert!(csv.lines().count() >= 25);
        assert_eq!((first[0], last[0]), (0., 1.));
        assert!((last[2] - first[2] - 80.).abs() < 1e-6);
        let sample = recording.measure(point, recording.elapsed).unwrap();
        assert!((last[4] - speed_ms(&recording, sample)).abs() < 1e-8);
        assert!((last[6] - pressure_pa(&recording, sample)).abs() < 1e-9);
    }
}
