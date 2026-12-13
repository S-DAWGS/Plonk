//! Spur gears: an involute tooth profile, extruded into a body.
//!
//! The profile is a closed polyline around the origin (counter-clockwise, in
//! the XY plane). Teeth are cut thinner by the backlash so printed gears mesh.
use cad_model::{Body, BodyId, BooleanOp, Curve, Document, Feature, ItemInfo, Profile};
use cad_occt::OcctKernel;
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Module: pitch diameter per tooth, mm.
    pub module: f64,
    pub teeth: u32,
    pub face_width: f64,
    /// Pressure angle, degrees.
    pub pressure_angle: f64,
    /// Bore diameter, mm (0 = no bore).
    pub bore: f64,
    /// Print clearance: how much thinner each tooth is at the pitch circle, mm.
    pub backlash: f64,
    /// Teeth on the mating gear (only for the centre distance).
    pub mate_teeth: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            module: 1.,
            teeth: 20,
            face_width: 6.,
            pressure_angle: 20.,
            bore: 5.,
            backlash: 0.1,
            mate_teeth: 40,
        }
    }
}

pub fn pitch_diameter(module: f64, teeth: u32) -> f64 {
    module * teeth as f64
}

pub fn outside_diameter(module: f64, teeth: u32) -> f64 {
    module * (teeth as f64 + 2.)
}

pub fn root_diameter(module: f64, teeth: u32) -> f64 {
    module * (teeth as f64 - 2.5)
}

/// Distance between the axles of two meshing gears.
pub fn centre_distance(module: f64, teeth: u32, mate: u32) -> f64 {
    module * (teeth + mate) as f64 / 2.
}

fn inv(a: f64) -> f64 {
    a.tan() - a
}

fn check(s: &Settings) -> Result<(), String> {
    if !(s.module.is_finite() && s.module > 0.) {
        return Err("Module must be above 0 mm.".into());
    }
    if s.teeth < 8 {
        return Err("A gear needs at least 8 teeth.".into());
    }
    if !(s.face_width.is_finite() && s.face_width > 0.) {
        return Err("Face width must be above 0 mm.".into());
    }
    if !(10. ..=30.).contains(&s.pressure_angle) {
        return Err("Pressure angle should be between 10° and 30°.".into());
    }
    if !(s.backlash.is_finite() && s.backlash >= 0. && s.backlash < s.module) {
        return Err("Clearance must be 0 or more, and less than the module.".into());
    }
    if !(s.bore.is_finite() && s.bore >= 0.) {
        return Err("Bore can't be negative.".into());
    }
    if s.bore > 0. && s.bore / 2. + 0.5 > root_diameter(s.module, s.teeth) / 2. {
        return Err("The bore is too big: it leaves under 0.5 mm of gear below the teeth.".into());
    }
    Ok(())
}

/// The closed outline of the toothed disc, as points counter-clockwise.
pub fn outline(s: &Settings) -> Result<Vec<[f64; 2]>, String> {
    check(s)?;
    let z = s.teeth as f64;
    let alpha = s.pressure_angle.to_radians();
    let r = s.module * z / 2.;
    let rb = r * alpha.cos();
    let ra = s.module * (z / 2. + 1.);
    let rf = s.module * (z / 2. - 1.25);
    // Half the tooth's angular thickness at the pitch circle, after backlash.
    let half = (PI * s.module / 2. - s.backlash) / (2. * r);
    // Angle from the tooth's centre line to its flank, at radius rho.
    let offset = |rho: f64| half + inv(alpha) - inv((rb / rho).min(1.).acos());
    let start = rf.max(rb);
    if offset(ra) <= 0.01 {
        return Err("The teeth would come to a point. Use less clearance or more teeth.".into());
    }
    const STEPS: usize = 10;
    let flank: Vec<(f64, f64)> = (0..=STEPS)
        .map(|i| {
            let rho = start + (ra - start) * i as f64 / STEPS as f64;
            (rho, offset(rho))
        })
        .collect();
    let polar = |rho: f64, a: f64| [rho * a.cos(), rho * a.sin()];
    let pitch = 2. * PI / z;
    let mut points = Vec::new();
    for t in 0..s.teeth {
        let c = t as f64 * pitch;
        // Up the right flank (from the root if the involute starts above it).
        if rf < start {
            points.push(polar(rf, c - flank[0].1));
        }
        for &(rho, o) in &flank {
            points.push(polar(rho, c - o));
        }
        for &(rho, o) in flank.iter().rev() {
            points.push(polar(rho, c + o));
        }
        if rf < start {
            points.push(polar(rf, c + flank[0].1));
        }
        // Along the root circle to the next tooth.
        let from = c + flank[0].1;
        let to = c + pitch - flank[0].1;
        if to > from {
            for k in 1..4 {
                points.push(polar(rf, from + (to - from) * k as f64 / 4.));
            }
        }
    }
    Ok(points)
}

fn polygon(points: &[[f64; 2]], z: f64) -> Profile {
    let n = points.len();
    Profile {
        curves: (0..n)
            .map(|i| Curve::Line {
                a: [points[i][0], points[i][1], z],
                b: [points[(i + 1) % n][0], points[(i + 1) % n][1], z],
            })
            .collect(),
        normal: [0., 0., 1.],
    }
}

/// The gear as one body: toothed disc, bore cut through.
pub fn build(s: &Settings) -> Result<Body, String> {
    let points = outline(s)?;
    let disc = Body::extrude_profile(polygon(&points, 0.), s.face_width).map_err(str::to_owned)?;
    if s.bore <= 0. {
        return Ok(disc);
    }
    let tool = Body::extrude_profile(
        Profile {
            curves: vec![Curve::Circle {
                centre: [0., 0., -1.],
                normal: [0., 0., 1.],
                radius: s.bore / 2.,
            }],
            normal: [0., 0., 1.],
        },
        s.face_width + 2.,
    )
    .map_err(str::to_owned)?;
    disc.drawn()
        .with_feature(Feature::Boolean { op: BooleanOp::Subtract, body: Box::new(tool) })
        .map_err(str::to_owned)
}

pub fn gear_name(s: &Settings) -> String {
    format!("Gear m{} z{}", s.module, s.teeth)
}

/// Add the gear as one new body (one undo step).
pub fn add(doc: &mut Document, kernel: &OcctKernel, s: &Settings) -> Result<BodyId, String> {
    let body = build(s)?;
    match kernel.evaluate(&body).as_ref() {
        Ok(solid) if solid.facts.valid => {}
        _ => return Err("The gear came out invalid. Try different numbers.".into()),
    }
    let ids = doc.add_all(vec![body]);
    let id = ids[0];
    let mut info: ItemInfo = doc.body_info(id);
    info.name = gear_name(s);
    doc.set_body_info(id, info);
    doc.name_last_step(gear_name(s));
    Ok(id)
}

#[derive(Default)]
pub struct Panel {
    /// Unfold the section on the next draw (the Spur gear command).
    pub unfold: bool,
    settings: Option<Settings>,
    message: Option<Result<String, String>>,
}

impl Panel {
    pub fn ui(&mut self, ui: &mut egui::Ui, doc: &mut Document, kernel: &OcctKernel) {
        egui::CollapsingHeader::new("Spur gear")
            .id_source("gear-panel")
            .open(std::mem::take(&mut self.unfold).then_some(true))
            .show(ui, |ui| {
                let s = self.settings.get_or_insert_with(Settings::default);
                let mm = |ui: &mut egui::Ui, label: &str, v: &mut f64, max: f64| {
                    ui.horizontal(|ui| {
                        ui.label(label);
                        ui.add(egui::DragValue::new(v).clamp_range(0.0..=max).speed(0.05));
                    });
                };
                mm(ui, "Module (mm)", &mut s.module, 20.);
                ui.horizontal(|ui| {
                    ui.label("Teeth");
                    ui.add(egui::DragValue::new(&mut s.teeth).clamp_range(8..=200));
                });
                mm(ui, "Face width (mm)", &mut s.face_width, 500.);
                mm(ui, "Pressure angle (°)", &mut s.pressure_angle, 30.);
                mm(ui, "Bore Ø (mm, 0 = none)", &mut s.bore, 500.);
                mm(ui, "Print clearance (mm)", &mut s.backlash, 5.);
                ui.horizontal(|ui| {
                    ui.label("Mating gear teeth");
                    ui.add(egui::DragValue::new(&mut s.mate_teeth).clamp_range(8..=400));
                });
                ui.weak(format!(
                    "Pitch Ø {:.2} mm · outside Ø {:.2} mm · centre distance to a {}-tooth gear {:.2} mm",
                    pitch_diameter(s.module, s.teeth),
                    outside_diameter(s.module, s.teeth),
                    s.mate_teeth,
                    centre_distance(s.module, s.teeth, s.mate_teeth)
                ));
                if ui.button("Add gear").clicked() {
                    let s = *s;
                    self.message = Some(add(doc, kernel, &s).map(|_| format!("Added {}", gear_name(&s))));
                }
                match &self.message {
                    Some(Ok(m)) => {
                        ui.weak(m);
                    }
                    Some(Err(e)) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, e);
                    }
                    None => {}
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn radius(p: [f64; 2]) -> f64 {
        p[0].hypot(p[1])
    }

    fn cross(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    }

    fn crosses(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
        let (d1, d2, d3, d4) = (cross(a, b, c), cross(a, b, d), cross(c, d, a), cross(c, d, b));
        d1 * d2 < 0. && d3 * d4 < 0.
    }

    #[test]
    fn diameters_and_centre_distance() {
        assert_eq!(pitch_diameter(1., 20), 20.);
        assert_eq!(pitch_diameter(2., 15), 30.);
        assert!((outside_diameter(1., 20) - 22.).abs() < 0.05);
        assert_eq!(centre_distance(1., 20, 40), 30.);
        assert_eq!(centre_distance(2., 20, 40), 60.);
    }

    #[test]
    fn profile_is_closed_simple_and_has_z_teeth() {
        for z in [8, 12, 20, 45] {
            let s = Settings { teeth: z, bore: 0., ..Settings::default() };
            let pts = outline(&s).unwrap();
            let n = pts.len();
            // Outside diameter matches m(z+2).
            let top = pts.iter().map(|&p| radius(p)).fold(0., f64::max);
            assert!((2. * top - outside_diameter(1., z)).abs() < 0.05, "z{z}: {top}");
            // Closed as a Profile: every segment joins the next, none are zero length.
            let profile = polygon(&pts, 0.);
            profile.validate().unwrap();
            // No two non-adjacent segments cross.
            for i in 0..n {
                for j in i + 2..n {
                    if i == 0 && j == n - 1 {
                        continue;
                    }
                    assert!(
                        !crosses(pts[i], pts[(i + 1) % n], pts[j], pts[(j + 1) % n]),
                        "z{z}: segments {i} and {j} cross"
                    );
                }
            }
            // Counter-clockwise.
            let area: f64 = (0..n)
                .map(|i| pts[i][0] * pts[(i + 1) % n][1] - pts[(i + 1) % n][0] * pts[i][1])
                .sum();
            assert!(area > 0.);
            // One cluster of points at the outside radius per tooth.
            let tip = |p: [f64; 2]| radius(p) > top - 1e-6;
            let clusters = (0..n).filter(|&i| tip(pts[i]) && !tip(pts[(i + n - 1) % n])).count();
            assert_eq!(clusters, z as usize, "z{z}");
        }
    }

    #[test]
    fn too_few_teeth_or_big_bore_is_refused() {
        assert!(outline(&Settings { teeth: 7, ..Settings::default() }).is_err());
        assert!(outline(&Settings { bore: 30., ..Settings::default() }).is_err());
    }

    #[test]
    fn solid_volume_sits_between_root_and_outside_cylinders() {
        let kernel = OcctKernel::default();
        let s = Settings { bore: 0., ..Settings::default() };
        let volume = |b: &Body| kernel.evaluate(b).as_ref().as_ref().unwrap().facts.volume;
        let gear = build(&s).unwrap();
        let v = volume(&gear);
        let cylinder = |d: f64| PI * d * d / 4. * s.face_width;
        assert!(v > cylinder(root_diameter(1., 20)), "{v}");
        assert!(v < cylinder(outside_diameter(1., 20)), "{v}");
        let bored = Settings { bore: 5., ..s };
        let with_bore = volume(&build(&bored).unwrap());
        assert!((v - with_bore - cylinder(5.)).abs() < 0.5, "{v} {with_bore}");
    }

    #[test]
    fn adding_a_gear_is_one_named_undo() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        let id = add(&mut doc, &kernel, &Settings::default()).unwrap();
        assert_eq!(doc.body_info(id).name, "Gear m1 z20");
        assert_eq!(doc.bodies().len(), 1);
        assert!(doc.undo());
        assert!(doc.bodies().is_empty());
    }
}
