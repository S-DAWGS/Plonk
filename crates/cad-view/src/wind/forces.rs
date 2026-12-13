use super::Recording;
use crate::camera::{Line, View};
use egui::{pos2, vec2, Color32, Sense, Stroke};
use glam::{DVec3, Vec2};

const DRAG: Color32 = Color32::from_rgb(255, 183, 94);
const SIDE: Color32 = Color32::from_rgb(109, 216, 255);
const LIFT: Color32 = Color32::from_rgb(203, 164, 255);

/// Time from rest under a constant force to reach a positive speed or distance.
/// `None` means the force cannot move toward that target.
pub(super) fn constant_force_time(
    force_n: f64,
    mass_g: f64,
    target: f64,
    distance: bool,
) -> Option<f64> {
    if !force_n.is_finite()
        || force_n <= 0.
        || !mass_g.is_finite()
        || mass_g <= 0.
        || !target.is_finite()
        || target <= 0.
    {
        return None;
    }
    let acceleration = force_n / (mass_g / 1000.);
    let time = if distance {
        (2. * (target / 1000.) / acceleration).sqrt()
    } else {
        target / acceleration
    };
    time.is_finite().then_some(time)
}

pub(super) fn show(ui: &mut egui::Ui, field: &Recording, owner: usize, name: &str, time: f64) {
    if field.force_centres.is_empty() {
        ui.weak("Bodies share grid cells. Separate them to measure individual forces.");
        return;
    }
    let [drag, side, lift] = (field.force_local(owner, time) * 1e6).to_array();
    ui.weak(format!("{name} · Estimated forces (µN)"));
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(DRAG, format!("Drag {drag:+.2}"));
        ui.colored_label(SIDE, format!("Side {side:+.2}"));
        ui.colored_label(LIFT, format!("Lift {lift:+.2}"));
    });
    let (response, painter) = ui.allocate_painter(vec2(ui.available_width(), 65.), Sense::hover());
    let rect = response.rect;
    let samples: Vec<_> = field
        .sample_times()
        .map(|t| (t, field.force_local(owner, t)))
        .collect();
    let limit = samples
        .iter()
        .map(|(_, f)| f.abs().max_element())
        .fold(1e-15, f64::max);
    let plot = |t: f64, value: f64| {
        pos2(
            rect.left() + rect.width() * (t / field.elapsed.max(f64::EPSILON)) as f32,
            rect.center().y - rect.height() * 0.46 * (value / limit) as f32,
        )
    };
    painter.line_segment(
        [plot(0., 0.), plot(field.elapsed, 0.)],
        Stroke::new(1., Color32::GRAY),
    );
    for (axis, color) in [DRAG, SIDE, LIFT].into_iter().enumerate() {
        let points = samples.iter().map(|(t, f)| plot(*t, f[axis])).collect();
        painter.add(egui::Shape::line(points, Stroke::new(1.5, color)));
        painter.circle_filled(plot(time, field.force_local(owner, time)[axis]), 2.5, color);
    }
    ui.weak("Drag follows the wind. Arrow length is scaled to the recording.");
}

pub(super) fn arrow(
    field: &Recording,
    view: View,
    owner: usize,
    time: f64,
    offset: DVec3,
) -> Vec<Line> {
    let Some(&centre) = field.force_centres.get(owner - 1) else {
        return Vec::new();
    };
    let force = field.force_world(owner, time);
    let maximum = field
        .sample_times()
        .map(|t| field.force_local(owner, t).length())
        .fold(0., f64::max);
    if maximum <= 1e-15 {
        return Vec::new();
    }
    let origin = centre + offset;
    let endpoint = origin + force * (field.force_arrow_length() / maximum);
    let [x, y, _] = view.project(origin.to_array());
    let [tx, ty, _] = view.project(endpoint.to_array());
    let tail = Vec2::new(x, y);
    let tip = Vec2::new(tx, ty);
    let delta = tip - tail;
    if delta.length() < 0.002 {
        return Vec::new();
    }
    let back = -delta.normalize() * (delta.length() * 0.24).min(0.025);
    let side = Vec2::new(-back.y, back.x) * 0.55;
    let line = |a: Vec2, b: Vec2| Line {
        a: [a.x, a.y, 0.],
        b: [b.x, b.y, 0.],
        color: [1., 0.72, 0.37],
        width: 3.,
        bias: 0.,
    };
    vec![
        line(tail, tip),
        line(tip, tip + back + side),
        line(tip, tip + back - side),
    ]
}

#[cfg(test)]
mod tests {
    use super::constant_force_time;

    #[test]
    fn constant_force_estimate_matches_rest_motion_equations() {
        // 100 g under 10 mN gives 0.1 m/s²: 1 s to 0.1 m/s and 1 s to 50 mm.
        assert!((constant_force_time(0.010, 100., 0.1, false).unwrap() - 1.).abs() < 1e-12);
        assert!((constant_force_time(0.010, 100., 50., true).unwrap() - 1.).abs() < 1e-12);
    }

    #[test]
    fn zero_or_opposing_force_has_no_positive_target_estimate() {
        assert_eq!(constant_force_time(0., 100., 1., false), None);
        assert_eq!(constant_force_time(-0.01, 100., 1., true), None);
    }
}
