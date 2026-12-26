use cad_model::{Body, BodyId, Document, FaceId, Feature, Surface, Thread};
use cad_occt::{OcctKernel, ThreadSite};

#[derive(Default)]
pub struct Panel {
    settings: Option<Settings>,
    open: bool,
    error: Option<String>,
}

struct Settings {
    target: (BodyId, FaceId),
    stock: Body,
    site: ThreadSite,
    preset: Option<usize>,
    thread: Thread,
    far_end: bool,
}

impl Settings {
    fn new(target: (BodyId, FaceId), stock: Body, site: ThreadSite) -> Self {
        let mut thread = Thread {
            start: site.start,
            axis: site.axis,
            radial: site.radial,
            diameter: 2. * site.radius,
            pitch: 1.,
            length: site.length,
            clearance: 0.2,
            internal: site.internal,
            left: false,
        };
        let score = |diameter, pitch| {
            let candidate = Thread {
                diameter,
                pitch,
                ..thread
            };
            let error = if site.internal {
                candidate.minor_radius() - site.radius
            } else {
                diameter / 2. - site.radius
            };
            if site.internal && error < -0.01 {
                error.abs() + 100.
            } else {
                error.abs()
            }
        };
        let preset = Thread::METRIC_COARSE
            .iter()
            .enumerate()
            .map(|(i, &(d, p))| (i, score(d, p)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, e)| *e <= if site.internal { 0.35 } else { 0.01 })
            .map(|(i, _)| i);
        if let Some(i) = preset {
            (thread.diameter, thread.pitch) = Thread::METRIC_COARSE[i];
        } else if site.internal {
            thread.diameter += 2. * thread.depth() - thread.clearance;
        }
        Self {
            target,
            stock,
            site,
            preset,
            thread,
            far_end: false,
        }
    }

    fn recipe(&self) -> Result<Thread, &'static str> {
        let mut thread = self.thread;
        if self.far_end {
            thread.start =
                std::array::from_fn(|i| self.site.start[i] + self.site.axis[i] * self.site.length);
            thread.axis = self.site.axis.map(|d| -d);
        }
        thread.validate()?;
        if thread.length > self.site.length + 1e-6 {
            return Err("Thread length exceeds the selected cylinder");
        }
        if thread.internal && self.site.radius > thread.minor_radius() + 0.01 {
            return Err("The pilot hole is too large for this thread. Use a smaller hole or a larger thread.");
        }
        if !thread.internal && (self.site.radius - thread.diameter / 2.).abs() > 0.01 {
            return Err("Match the external major diameter to the selected cylinder.");
        }
        Ok(thread)
    }

    fn commit(&self, doc: &mut Document, kernel: &OcctKernel) -> Result<(), String> {
        let id = self.target.0;
        if doc.is_body_locked(id) {
            return Err("Unlock the selected body first.".into());
        }
        let new = self.stock.with_feature(Feature::Thread(self.recipe()?))?;
        let result = kernel.evaluate(&new);
        let evaluated = result.as_ref().as_ref().map_err(Clone::clone)?;
        if !evaluated.mesh.manifold {
            return Err("The threaded solid did not produce a closed print mesh.".into());
        }
        doc.modify(id, new)?;
        doc.name_last_step("Create thread");
        Ok(())
    }
}

impl Panel {
    pub fn open(&mut self) {
        self.open = true;
        self.error = None;
    }

    /// True when topology changed and the old face selection should be cleared.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &OcctKernel,
        target: Option<(BodyId, FaceId)>,
    ) -> bool {
        let candidate = target.and_then(|(id, face)| {
            let body = doc.bodies().get(doc.index_of(id)?)?;
            let solid = kernel.evaluate(body);
            let solid = solid.as_ref().as_ref().ok()?;
            matches!(
                solid.mesh.mesh.faces.get(face.0),
                Some(Surface::Cylinder { .. })
            )
            .then(|| {
                (
                    (id, face),
                    body,
                    self.open.then(|| solid.solid().and_then(|s| s.thread_site(face))),
                )
            })
        });
        let Some((target, stock, site)) = candidate else {
            self.settings = None;
            if self.open {
                ui.label("Thread · Select a cylindrical face in Face mode.");
                if ui.small_button("Cancel thread").clicked() {
                    self.open = false;
                }
            }
            return false;
        };
        if !self.open {
            if ui.button("Thread…").clicked() {
                self.open();
            }
            return false;
        }
        ui.separator();
        let site = match site.expect("open panel") {
            Ok(site) => site,
            Err(error) => {
                ui.label(error);
                if ui.small_button("Close Thread").clicked() {
                    self.open = false;
                }
                return false;
            }
        };
        if self
            .settings
            .as_ref()
            .is_none_or(|s| s.target != target || &s.stock != stock)
        {
            self.settings = Some(Settings::new(target, stock.clone(), site));
            self.error = None;
        }
        let settings = self.settings.as_mut().unwrap();
        ui.strong(if settings.site.internal {
            "Internal thread"
        } else {
            "External thread"
        });
        let before = settings.preset;
        let name = |index: usize| {
            let (d, p) = Thread::METRIC_COARSE[index];
            format!("M{d} × {p}")
        };
        egui::ComboBox::from_id_source("thread-size")
            .selected_text(before.map_or_else(|| "Custom".into(), name))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut settings.preset, None, "Custom");
                for i in 0..Thread::METRIC_COARSE.len() {
                    ui.selectable_value(&mut settings.preset, Some(i), name(i));
                }
            });
        if let Some(i) = settings.preset.filter(|_| before != settings.preset) {
            (settings.thread.diameter, settings.thread.pitch) = Thread::METRIC_COARSE[i];
        }
        let thread = &mut settings.thread;
        if settings.preset.is_none() {
            dimension(ui, "Major diameter", &mut thread.diameter);
            dimension(ui, "Pitch", &mut thread.pitch);
        }
        dimension(ui, "Length", &mut thread.length);
        if site.internal {
            dimension(ui, "Diametral clearance", &mut thread.clearance);
            ui.weak(format!(
                "Pilot diameter at most {:.3} mm",
                2. * thread.minor_radius()
            ));
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut thread.left, false, "Right-hand");
            ui.selectable_value(&mut thread.left, true, "Left-hand");
        });
        ui.checkbox(&mut settings.far_end, "Start from opposite end");
        ui.weak("Flat crests and roots · 45° lead-in");
        let ready = settings.recipe();
        if let Err(error) = ready {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        let apply = ui
            .add_enabled(
                ready.is_ok() && !doc.is_body_locked(target.0),
                egui::Button::new("Create thread"),
            )
            .clicked();
        if ui.small_button("Cancel thread").clicked() {
            self.open = false;
            self.settings = None;
            self.error = None;
            return false;
        }
        if apply {
            match settings.commit(doc, kernel) {
                Ok(()) => {
                    self.open = false;
                    self.settings = None;
                    self.error = None;
                    return true;
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        false
    }
}

fn dimension(ui: &mut egui::Ui, label: &str, value: &mut f64) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(value).suffix(" mm").speed(0.05));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_fit::{collisions, FeatureRef, FitCheck, Part, Pose, Verdict};
    use glam::{DMat3, DVec3};
    use std::f64::consts::{PI, TAU};

    fn volume_between(lo: f64, hi: f64, height: impl Fn(f64) -> f64) -> f64 {
        let count = 10_000;
        let dr = (hi - lo) / f64::from(count);
        (0..count)
            .map(|i| {
                let r = lo + (f64::from(i) + 0.5) * dr;
                TAU * r * height(r) * dr
            })
            .sum()
    }

    #[test]
    fn inspector_can_create_a_left_hand_custom_thread_from_the_far_end() {
        let kernel = crate::test_engine::kernel();
        let profile = cad_model::Profile {
            normal: [0., 1., 0.],
            curves: vec![cad_model::Curve::Circle {
                centre: [3., 4., 5.],
                normal: [0., 1., 0.],
                radius: 3.15,
            }],
        };
        let stock = Body::extrude_profile(profile, 6.2).unwrap();
        let evaluated = kernel.evaluate(&stock);
        let evaluated = evaluated.as_ref().as_ref().unwrap();
        let face = evaluated
            .mesh
            .mesh
            .faces
            .iter()
            .position(|face| matches!(face, Surface::Cylinder { .. }))
            .unwrap();
        let site = evaluated.solid().unwrap().thread_site(FaceId(face)).unwrap();
        assert!(!site.internal);
        assert!((site.radius - 3.15).abs() < 1e-8 && (site.length - 6.2).abs() < 1e-8);
        let mut doc = Document::default();
        doc.add(stock.clone());
        let mut settings =
            Settings::new((doc.id_at(0).unwrap(), FaceId(face)), stock.clone(), site);
        settings.thread.pitch = 0.83;
        settings.thread.length = 3.4;
        settings.thread.left = true;
        settings.far_end = true;
        let recipe = settings.recipe().unwrap();
        assert_eq!(recipe.axis, site.axis.map(|d| -d));
        settings.commit(&mut doc, &kernel).unwrap();
        assert_eq!(
            doc.bodies()[0].features().last(),
            Some(&Feature::Thread(recipe))
        );
        assert!(doc.undo());
        assert_eq!(doc.bodies(), &[stock]);
        assert!(doc.redo());
        assert_eq!(
            doc.bodies()[0].features().last(),
            Some(&Feature::Thread(recipe))
        );
    }

    #[test]
    fn m8_recipe_round_trips_and_mates_as_it_turns() {
        let fixture = include_str!("../../../examples/threads/m8-fit.cadscene");
        let doc = cad_io::decode(fixture).unwrap();
        let mut file = Vec::new();
        cad_io::encode(&doc, &mut file).unwrap();
        let saved = std::str::from_utf8(&file).unwrap();
        assert!(saved.starts_with("cadscene 18 mm\n"));
        assert_eq!(doc.bodies(), cad_io::decode(saved).unwrap().bodies());
        assert!(cad_io::decode(&saved.replacen("cadscene 18 mm", "cadscene 17 mm", 1)).is_err());

        let kernel = crate::test_engine::kernel();
        let [bolt, nut] = [0, 1].map(|i| kernel.evaluate(&doc.bodies()[i]));
        let [bolt, nut] = [&bolt, &nut].map(|result| result.as_ref().as_ref().unwrap());
        for item in [bolt, nut] {
            assert!(item.facts.valid);
            assert_eq!(item.facts.solids, 1);
            assert_eq!(item.facts.closed_shells, 1);
            assert!(
                item.mesh.manifold,
                "print mesh: unmatched {}, overused {}, collapsed {}",
                item.mesh.unmatched_edges, item.mesh.overused_edges, item.mesh.collapsed_edges
            );
        }
        // In each axial cross-section, the groove subtends its profile width / pitch.
        // Integrate that angular fraction over radius, including the 45° entry.
        let pitch = 1.25;
        let over = pitch / 32.;
        let root = 4. - 3_f64.sqrt() * 5. * pitch / 16.;
        let head_area = 3_f64.sqrt() * 13_f64.powi(2) / 2.;
        let bolt_height = |r: f64| 7.5 - (r - (root - over)).max(0.);
        let expected_bolt = head_area * 3.
            + PI * (root - over).powi(2) * 7.5
            + volume_between(root - over, root, bolt_height)
            + volume_between(root, 4., |r| {
                bolt_height(r) * (1. - 2. * (pitch / 8. + (r - root) / 3_f64.sqrt()) / pitch)
            });
        let nut_minor = root + 0.1;
        let nut_major = 4.1;
        let void = PI * nut_minor.powi(2) * 5.
            + volume_between(nut_minor, nut_major, |r| {
                let lead = nut_major + over - r;
                lead + (5. - lead) * 2. * (pitch / 16. + (nut_major - r) / 3_f64.sqrt()) / pitch
            })
            + volume_between(nut_major, nut_major + over, |r| nut_major + over - r);
        let expected_nut = head_area * 5. - void;
        for (actual, expected) in [
            (bolt.facts.volume, expected_bolt),
            (nut.facts.volume, expected_nut),
        ] {
            assert!(
                (actual / expected - 1.).abs() < 0.02,
                "{actual} vs {expected}"
            );
        }

        let [bolt_id, nut_id] = [0, 1].map(|i| doc.id_at(i).unwrap());
        let part = Part::new(bolt_id, &bolt.mesh.mesh);
        let mut clearance = f64::INFINITY;
        for quarter in [0., 1., 2., 3., 4., 5., 6.] {
            let turns = quarter / 4.;
            let pose = Pose {
                rotation: DMat3::from_rotation_z(TAU * turns),
                shift: DVec3::Z * (turns * pitch),
            };
            let moving = Part::posed(nut_id, &nut.mesh.mesh, &pose);
            assert!(
                collisions(&part, &moving).is_empty(),
                "collision at {turns} turns"
            );
            let check = FitCheck::new(
                "M8 mating faces",
                FeatureRef {
                    body: bolt_id,
                    point: [4., 0., 2.5],
                },
                FeatureRef {
                    body: nut_id,
                    point: pose.apply(DVec3::new(4.1, 0., 2.5)).to_array(),
                },
            );
            let result = check.evaluate([&part, &moving]).unwrap();
            assert!(!result.overlapping && result.verdict != Verdict::Interference);
            assert!(result.design.mm > 0.);
            clearance = clearance.min(cad_fit::clearance(&part, &moving).unwrap().mm);
        }
        let overlap = bolt
            .solid().unwrap()
            .common(nut.solid().unwrap())
            .unwrap()
            .facts()
            .unwrap()
            .volume;
        assert!(overlap < 1e-6);
        println!("M8 bolt {:.6} vs {:.6} mm³, nut {:.6} vs {:.6} mm³, seven poses minimum gap {:.6} mm, overlap {:.9} mm³",
            bolt.facts.volume, expected_bolt, nut.facts.volume, expected_nut, clearance, overlap);
    }
}
