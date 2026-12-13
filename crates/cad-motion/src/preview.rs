//! The "Release on wheels" panel: mass, rolling direction, Release, Play/Pause,
//! Replay, a scrubber, and readouts. It never touches the document: the viewport
//! shows the picked body moved by [`PreviewOutput::offset_mm`], and Reset (or
//! closing the panel) puts it back where it was.
use crate::{ForceSample, MotionError, MotionState, ReleaseMotion, RollingDirection};
use egui::{Color32, RichText};

/// What the panel needs each frame.
pub struct PreviewInput<'a> {
    /// Name of the body the user picked, or `None` when nothing is picked.
    pub body: Option<&'a str>,
    /// Recorded forces on that body, in time order (see the crate docs for units).
    pub samples: &'a [ForceSample],
}

/// What the viewport should do this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewOutput {
    /// Temporary world offset of the picked body, mm. `[0, 0, 0]` before Release
    /// and after Reset. Apply it to the drawn copy only, never to the document.
    pub offset_mm: [f64; 3],
    /// True while playing: ask for another frame so the motion keeps going.
    pub animating: bool,
}

/// State of the panel, kept between frames.
pub struct ReleasePreview {
    mass_g: f64,
    heading_deg: f64,
    motion: Option<ReleaseMotion>,
    playhead_s: f64,
    playing: bool,
    /// Clock reading of the last frame, to advance the playhead in real time.
    last_clock: Option<f64>,
    error: Option<String>,
    target_speed_m_s: f64,
    target_distance_mm: f64,
}

impl Default for ReleasePreview {
    fn default() -> Self {
        Self {
            mass_g: 100.,
            heading_deg: 0.,
            motion: None,
            playhead_s: 0.,
            playing: false,
            last_clock: None,
            error: None,
            target_speed_m_s: 0.1,
            target_distance_mm: 50.,
        }
    }
}

impl ReleasePreview {
    /// Work out the motion from the samples and start playing from rest.
    pub fn release(&mut self, samples: &[ForceSample]) -> Result<(), MotionError> {
        let direction = RollingDirection::from_degrees(self.heading_deg)?;
        let motion = ReleaseMotion::compute(self.mass_g, direction, samples);
        self.error = motion.as_ref().err().map(ToString::to_string);
        let motion = motion?;
        self.motion = Some(motion);
        self.playhead_s = 0.;
        self.playing = true;
        self.last_clock = None;
        Ok(())
    }

    pub fn play_pause(&mut self) {
        if let Some(motion) = &self.motion {
            if !self.playing && self.playhead_s >= motion.duration_s() {
                self.playhead_s = 0.;
            }
            self.playing = !self.playing;
            self.last_clock = None;
        }
    }

    /// Back to the moment of release and play again.
    pub fn replay(&mut self) {
        if self.motion.is_some() {
            self.playhead_s = 0.;
            self.playing = true;
            self.last_clock = None;
        }
    }

    /// Jump to `elapsed_s` and pause there.
    pub fn scrub(&mut self, elapsed_s: f64) {
        if let Some(motion) = &self.motion {
            self.playhead_s = elapsed_s.clamp(0., motion.duration_s());
            self.playing = false;
        }
    }

    /// Move the playhead on by `dt_s` while playing; stops at the end of the recording.
    pub fn advance(&mut self, dt_s: f64) {
        let Some(motion) = &self.motion else {
            return;
        };
        if self.playing && dt_s.is_finite() && dt_s > 0. {
            self.playhead_s = (self.playhead_s + dt_s).min(motion.duration_s());
            if self.playhead_s >= motion.duration_s() {
                self.playing = false;
            }
        }
    }

    /// Forget the release: the body goes back to its original pose.
    pub fn reset(&mut self) {
        self.motion = None;
        self.playhead_s = 0.;
        self.playing = false;
        self.last_clock = None;
        self.error = None;
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// The body's state at the playhead, once released.
    pub fn state(&self) -> Option<MotionState> {
        self.motion.as_ref().map(|m| m.at(self.playhead_s))
    }

    /// Temporary world offset of the body, mm; zero until released.
    pub fn offset_mm(&self) -> [f64; 3] {
        self.state().map_or([0.; 3], |s| s.offset_mm)
    }

    pub fn set_mass_g(&mut self, grams: f64) {
        self.mass_g = grams;
    }

    /// Rolling heading in degrees from +X towards +Y.
    pub fn set_heading_deg(&mut self, degrees: f64) {
        self.heading_deg = degrees;
    }

    pub fn duration_s(&self) -> Option<f64> {
        self.motion.as_ref().map(ReleaseMotion::duration_s)
    }

    pub fn tick(&mut self, clock: f64) {
        if self.playing {
            if let Some(last) = self.last_clock {
                self.advance(clock - last);
            }
            self.last_clock = Some(clock);
        } else {
            self.last_clock = None;
        }
    }

    /// Draw the panel. Call once per frame inside any `egui::Ui` (a side panel or
    /// window), then move the picked body by the returned offset when drawing.
    pub fn ui(&mut self, ui: &mut egui::Ui, input: PreviewInput) -> PreviewOutput {
        ui.heading("Release on wheels");
        match input.body {
            Some(name) => ui.label(format!("Body   {name}")),
            None => ui.label(RichText::new("Pick a body first").weak()),
        };
        ui.horizontal(|ui| {
            ui.label("Mass");
            ui.add(
                egui::DragValue::new(&mut self.mass_g)
                    .speed(1.)
                    .clamp_range(0.001..=1.0e7)
                    .suffix(" g"),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Roll");
            for (name, degrees) in [("+X", 0.), ("−X", 180.), ("+Y", 90.), ("−Y", -90.)] {
                if ui
                    .selectable_label(self.heading_deg == degrees, name)
                    .clicked()
                {
                    self.heading_deg = degrees;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Heading");
            ui.add(
                egui::DragValue::new(&mut self.heading_deg)
                    .speed(1.)
                    .clamp_range(-180.0..=180.0)
                    .suffix("°"),
            )
            .on_hover_text("Along the ground: 0° is +X, 90° is +Y");
        });
        let ready = input.body.is_some();
        if ui
            .add_enabled(ready, egui::Button::new("Release"))
            .on_hover_text("Let the body roll from rest under the recorded forces")
            .clicked()
        {
            let _ = self.release(input.samples);
        }
        if let Some(error) = &self.error {
            ui.colored_label(Color32::LIGHT_RED, error);
        }

        if let Some(duration) = self.motion.as_ref().map(ReleaseMotion::duration_s) {
            ui.separator();
            if ui.small_button("Reset pose").clicked() {
                self.reset();
            }
            if let Some(state) = self.state() {
                egui::Grid::new("release readouts")
                    .min_col_width(72.)
                    .show(ui, |ui| {
                        for (label, value) in [
                            ("Elapsed", format!("{:.2} s", state.elapsed_s)),
                            ("Speed", format!("{:.3} m/s", state.speed_m_s)),
                            ("Travel", format!("{:.1} mm", state.travel_mm)),
                        ] {
                            ui.add(egui::Label::new(label).wrap(false));
                            ui.add(egui::Label::new(value).wrap(false));
                            ui.end_row();
                        }
                    });
                if state.finished {
                    ui.label(
                        RichText::new(format!(
                            "The force recording ends at {duration:.2} s, so the motion stops there."
                        ))
                        .weak(),
                    );
                }
            }
            ui.horizontal(|ui| {
                ui.label("Estimate target");
                ui.add(
                    egui::DragValue::new(&mut self.target_speed_m_s)
                        .speed(0.01)
                        .clamp_range(0.001..=100.)
                        .suffix(" m/s"),
                );
            });
            ui.label(
                target_estimate(self.motion.as_ref().unwrap(), self.target_speed_m_s, false)
                    .map_or_else(
                        || "Target speed is not reached during this recording.".to_owned(),
                        |t| format!("Target speed in {t:.2} s"),
                    ),
            );
            ui.horizontal(|ui| {
                ui.label("Or travel");
                ui.add(
                    egui::DragValue::new(&mut self.target_distance_mm)
                        .speed(1.)
                        .clamp_range(0.1..=1.0e7)
                        .suffix(" mm"),
                );
            });
            ui.label(
                target_estimate(self.motion.as_ref().unwrap(), self.target_distance_mm, true)
                    .map_or_else(
                        || "Target distance is not reached during this recording.".to_owned(),
                        |t| format!("Target distance in {t:.2} s"),
                    ),
            );
        }
        ui.separator();
        ui.label(
            RichText::new(
                "Assumes an ideal level track: no rolling resistance or friction, wheel inertia \
                 ignored, starts at rest. Only the force along the rolling direction moves it.",
            )
            .weak()
            .small(),
        );
        PreviewOutput {
            offset_mm: self.offset_mm(),
            animating: self.playing,
        }
    }
}

fn target_estimate(motion: &crate::ReleaseMotion, target: f64, distance: bool) -> Option<f64> {
    let reached = |time: f64| {
        let state = motion.at(time);
        if distance {
            state.travel_mm >= target
        } else {
            state.speed_m_s >= target
        }
    };
    let end = motion.duration_s();
    let mut lo = 0.;
    for step in 1..=1000 {
        let hi = end * step as f64 / 1000.;
        if reached(hi) {
            let (mut a, mut b) = (lo, hi);
            for _ in 0..48 {
                let mid = (a + b) * 0.5;
                if reached(mid) {
                    b = mid;
                } else {
                    a = mid;
                }
            }
            return Some((a + b) * 0.5);
        }
        lo = hi;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(force_x: f64, end: f64) -> Vec<ForceSample> {
        (0..=20)
            .map(|k| ForceSample {
                time_s: end * f64::from(k) / 20.,
                force_n: [force_x, 0., 0.],
            })
            .collect()
    }

    #[test]
    fn target_estimates_match_constant_force_analytic_motion() {
        let motion = ReleaseMotion::compute(
            100., RollingDirection::from_degrees(0.).unwrap(), &push(0.010, 2.),
        ).unwrap();
        assert!((target_estimate(&motion, 0.1, false).unwrap() - 1.).abs() < 1e-8);
        assert!((target_estimate(&motion, 50., true).unwrap() - 1.).abs() < 1e-8);
    }

    #[test]
    fn zero_or_opposing_force_does_not_claim_a_positive_target() {
        for force in [0., -0.010] {
            let motion = ReleaseMotion::compute(
                100., RollingDirection::from_degrees(0.).unwrap(), &push(force, 2.),
            ).unwrap();
            assert_eq!(target_estimate(&motion, 0.1, false), None);
            assert_eq!(target_estimate(&motion, 50., true), None);
        }
    }

    #[test]
    fn replay_after_scrubbing_gives_the_same_positions() {
        let mut preview = ReleasePreview::default();
        preview.release(&push(0.01, 1.)).unwrap();
        assert!(preview.is_playing());
        preview.advance(0.3);
        let played = preview.offset_mm();
        preview.scrub(0.9);
        assert!(!preview.is_playing());
        preview.scrub(0.3);
        assert_eq!(preview.offset_mm(), played);
        preview.replay();
        assert_eq!(preview.offset_mm(), [0.; 3]);
        preview.advance(0.3);
        assert_eq!(preview.offset_mm(), played);
        // Playing past the end stops at the end.
        preview.advance(5.);
        let end = preview.state().unwrap();
        assert!(end.finished && !preview.is_playing());
        assert!((end.travel_mm - 50.).abs() < 1e-9);
        // Play at the end starts again from the release.
        preview.play_pause();
        assert!(preview.is_playing());
        assert_eq!(preview.state().unwrap().elapsed_s, 0.);
    }

    #[test]
    fn reset_restores_the_original_pose() {
        let mut preview = ReleasePreview::default();
        preview.set_heading_deg(90.);
        preview.release(&push(0.0, 1.)).unwrap();
        preview.scrub(1.);
        preview.reset();
        assert_eq!(preview.offset_mm(), [0.; 3]);
        assert!(preview.state().is_none());
    }

    #[test]
    fn bad_input_shows_a_readable_message() {
        let mut preview = ReleasePreview::default();
        preview.set_mass_g(0.);
        let e = preview.release(&push(0.01, 1.)).unwrap_err();
        assert!(e.to_string().contains("grams"));
        assert_eq!(preview.offset_mm(), [0.; 3]);
        preview.set_mass_g(100.);
        let mut late = push(0.01, 1.);
        late[5].time_s = late[4].time_s;
        assert!(preview
            .release(&late)
            .unwrap_err()
            .to_string()
            .contains("must increase"));
    }

    #[test]
    fn the_panel_draws_and_reports_the_offset() {
        let ctx = egui::Context::default();
        let mut preview = ReleasePreview::default();
        preview.release(&push(0.01, 1.)).unwrap();
        preview.scrub(1.);
        let samples = push(0.01, 1.);
        let mut out = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                out = Some(preview.ui(
                    ui,
                    PreviewInput {
                        body: Some("Body 1"),
                        samples: &samples,
                    },
                ));
            });
        });
        let out = out.unwrap();
        assert!((out.offset_mm[0] - 50.).abs() < 1e-9 && !out.animating);
    }
}
