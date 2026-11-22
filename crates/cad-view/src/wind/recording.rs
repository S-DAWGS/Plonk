use super::{Diagnostic, Shapes, Tunnel};
use crate::camera::{Line, View};
use cad_sim::external::{Failure, Field, FlowSample};
use glam::{DVec3, Vec3};
use std::{
    sync::atomic::{AtomicBool, AtomicU32},
    time::{Duration, Instant},
};

pub(super) struct Recording {
    pub(super) frames: Vec<Frame>,
    bounds: (DVec3, DVec3),
    body_velocity: DVec3,
    tunnel: Tunnel,
    pub(super) failure: Option<Diagnostic>,
    pub(super) force_centres: Vec<DVec3>,
    pub(super) elapsed: f64,
    pub(super) density_deviation: f32,
    pub(super) reynolds: f64,
    pub(super) spacing: f64,
    pub(super) shape: [usize; 3],
    pub(super) steps: u32,
    pub(super) wall_time: Duration,
}

pub(super) struct Frame {
    time: f64,
    pub(super) paths: Vec<Vec<Sample>>,
    tracers: Vec<Option<Sample>>,
    field: Field,
}

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub(super) point: DVec3,
    pub(super) speed_ratio: f32,
}

struct Particle {
    seed: Vec3,
    position: Option<Vec3>,
}

pub(super) fn solve(
    tunnel: Tunnel,
    shapes: Shapes,
    cancel: &AtomicBool,
    progress: &AtomicU32,
) -> Result<Recording, Diagnostic> {
    let start = Instant::now();
    let owners = tunnel
        .rasterize(&shapes, cancel)
        .map_err(Diagnostic::message)?;
    let force_centres = if owners.contains(&(shapes.len() + 1)) {
        Vec::new()
    } else {
        shapes
            .iter()
            .map(|mesh| {
                let lo = mesh.iter().flatten().copied().reduce(DVec3::min).unwrap();
                let hi = mesh.iter().flatten().copied().reduce(DVec3::max).unwrap();
                (lo + hi) * 0.5
            })
            .collect()
    };
    let (lo, hi) = tunnel.display_bounds();
    let mut low = DVec3::splat(f64::INFINITY);
    let mut high = DVec3::splat(f64::NEG_INFINITY);
    for x in [lo.x, hi.x] {
        for y in [lo.y, hi.y] {
            for z in [lo.z, hi.z] {
                let point = tunnel.to_world(Vec3::new(x, y, z));
                low = low.min(point);
                high = high.max(point);
            }
        }
    }

    let mut particles = Vec::new();
    for i in 1..9 {
        for j in 1..7 {
            let seed = Vec3::new(
                lo.x + 0.15,
                lo.y + (hi.y - lo.y) * i as f32 / 9.,
                lo.z + (hi.z - lo.z) * j as f32 / 7.,
            );
            for layer in 0..3 {
                let phase = (layer as f32 + ((i * 7 + j * 3) % 11) as f32 / 11.) / 3.;
                let position = seed + Vec3::X * ((hi.x - seed.x) * phase);
                particles.push(Particle {
                    seed,
                    position: Some(position),
                });
            }
        }
    }
    let speed_per_cell = (tunnel.settings.speed_m_s * 1000. / tunnel.spacing) as f32;
    let mut frames: Vec<Frame> = Vec::new();

    let mut density_deviation: f32 = 0.;
    let result = tunnel
        .settings
        .run_labeled(
            owners,
            cancel,
            progress,
            tunnel.settings.steps.div_ceil(30),
            |field| {
                density_deviation = density_deviation.max(field.max_density_deviation);
                let mut tracers = Vec::with_capacity(particles.len());
                for particle in &mut particles {
                    particle.position = match (particle.position, frames.last()) {
                        (Some(point), Some(before)) => {
                            advect(&before.field, &field, point, speed_per_cell, lo, hi)
                        }
                        (Some(point), None) if field.sample(point.to_array()).is_some() => {
                            Some(point)
                        }
                        _ => Some(particle.seed),
                    };
                    tracers.push(particle.position.and_then(|position| {
                        let velocity = field.sample(position.to_array()).map(Vec3::from_array)?;
                        Some(Sample {
                            point: tunnel.to_world(position),
                            speed_ratio: velocity.length(),
                        })
                    }));
                }
                frames.push(Frame {
                    time: field.elapsed_s,
                    paths: streamlines(&field, &tunnel, lo, hi),
                    tracers,
                    field,
                });
            },
        )
        .map_err(|failure| match failure {
            Failure::AtCell { cell, .. } => {
                let [x, y, z] = cell.map(|axis| axis as f32);
                Diagnostic {
                    text: failure.to_string(),
                    point: Some(tunnel.to_world(Vec3::new(x, y, z))),
                    speed_hint: {
                        let speed = (tunnel.settings.speed_m_s * 0.5)
                            .max(tunnel.settings.speed_range()[0] * 1.01);
                        (speed < tunnel.settings.speed_m_s).then_some(speed)
                    },
                }
            }
            Failure::Setup(message) => Diagnostic::message(message),
        });
    let failure = match result {
        Ok(()) => None,
        Err(error) if error.point.is_some() && !frames.is_empty() => Some(error),
        Err(error) => return Err(error),
    };
    let elapsed = if failure.is_some() {
        frames.last().unwrap().time.min(tunnel.duration)
    } else {
        tunnel.duration
    };

    Ok(Recording {
        bounds: (low, high),
        body_velocity: if tunnel.moving {
            tunnel.axes[0] * (-tunnel.settings.speed_m_s * 1000.)
        } else {
            DVec3::ZERO
        },
        // The last lattice step can land just past the requested time. Keep it
        // for interpolation and end playback at the exact requested timestamp.
        elapsed,
        failure,
        force_centres,
        frames,
        density_deviation,
        reynolds: tunnel.reynolds,
        spacing: tunnel.spacing,
        shape: tunnel.settings.shape,
        steps: tunnel.settings.steps,
        wall_time: start.elapsed(),
        tunnel,
    })
}

fn advect(
    before: &Field,
    after: &Field,
    mut position: Vec3,
    speed_per_cell: f32,
    lo: Vec3,
    hi: Vec3,
) -> Option<Vec3> {
    let distance = (after.elapsed_s - before.elapsed_s) as f32 * speed_per_cell;
    // The checked solver speed is below four times the free-stream component.
    // Substep to keep a tracer from crossing a cell between velocity samples.
    let count = (distance / 0.075).ceil().max(1.) as u32;
    let step = distance / count as f32;
    let velocity = |point: Vec3, fraction: f32| {
        let a = Vec3::from_array(before.sample(point.to_array())?);
        let b = Vec3::from_array(after.sample(point.to_array())?);
        Some(a.lerp(b, fraction))
    };
    for i in 0..count {
        let v = velocity(position, i as f32 / count as f32)?;
        let midpoint = position + 0.5 * step * v;
        position += step * velocity(midpoint, (i as f32 + 0.5) / count as f32)?;
        if !position.cmpgt(lo).all() || !position.cmplt(hi).all() {
            return None;
        }
    }
    Some(position)
}

fn streamlines(field: &Field, tunnel: &Tunnel, lo: Vec3, hi: Vec3) -> Vec<Vec<Sample>> {
    let mut paths = Vec::new();
    for i in 1..8 {
        for j in 1..6 {
            let y = i as f32 / 8.;
            let z = j as f32 / 6.;
            let seed = Vec3::new(
                lo.x + 0.1,
                lo.y + (hi.y - lo.y) * y,
                lo.z + (hi.z - lo.z) * z,
            );
            let path = streamline(field, tunnel, seed, lo, hi);
            if path.len() >= 3 {
                paths.push(path);
            }
        }
    }
    let center = (tunnel.body_min + tunnel.body_max) * 0.5;
    for y in [-1., 0., 1.] {
        let seed = Vec3::new(tunnel.body_max.x + 1.6, center.y + y, center.z);
        if field.sample(seed.to_array()).is_some_and(|v| v[0] < -0.02) {
            let path = streamline(field, tunnel, seed, lo, hi);
            if path.len() >= 3 {
                paths.push(path);
            }
        }
    }
    paths
}

fn streamline(field: &Field, tunnel: &Tunnel, mut pos: Vec3, lo: Vec3, hi: Vec3) -> Vec<Sample> {
    let velocity = |p: Vec3| field.sample(p.to_array()).map(Vec3::from_array);
    let mut path = Vec::new();
    for _ in 0..200 {
        let Some(v) = velocity(pos) else {
            break;
        };
        let speed = v.length();
        path.push(Sample {
            point: tunnel.to_world(pos),
            speed_ratio: speed,
        });
        if speed < 0.025 {
            break;
        }
        let Some(mid) = velocity(pos + 0.2 * v / speed) else {
            break;
        };
        let next = pos + 0.4 * mid.normalize_or_zero();
        if !next.cmpgt(lo).all() || !next.cmplt(hi).all() {
            break;
        }
        pos = next;
    }
    path
}

impl Recording {
    pub(super) fn offset(&self, time: f64) -> DVec3 {
        self.body_velocity * time
    }

    pub(super) fn fit(&self, view: View, time: f64, follow: bool) -> View {
        let (lo, hi) = self.bounds;
        if follow {
            let offset = self.offset(time);
            return view
                .including_bounds(lo.to_array(), hi.to_array())
                .following(offset);
        }
        // Frame the entire sweep so a fixed camera can show the part move.
        let travel = self.offset(self.elapsed);
        view.including_bounds(
            lo.min(lo + travel).to_array(),
            hi.max(hi + travel).to_array(),
        )
    }

    fn bracket(&self, time: f64) -> (&Frame, &Frame, f64) {
        if let [only] = self.frames.as_slice() {
            return (only, only, 0.);
        }
        let hi = self
            .frames
            .partition_point(|frame| frame.time < time)
            .clamp(1, self.frames.len() - 1);
        let (a, b) = (&self.frames[hi - 1], &self.frames[hi]);
        (a, b, ((time - a.time) / (b.time - a.time)).clamp(0., 1.))
    }

    pub(super) fn force_local(&self, owner: usize, time: f64) -> DVec3 {
        let (a, b, fraction) = self.bracket(time);
        let at = |frame: &Frame| {
            DVec3::from_array(frame.field.force_n(owner).expect("rasterized owner"))
        };
        at(a).lerp(at(b), fraction)
    }

    pub(super) fn force_world(&self, owner: usize, time: f64) -> DVec3 {
        let [drag, side, lift] = self.force_local(owner, time).to_array();
        let [x, y, z] = self.tunnel.axes;
        x * drag + y * side + z * lift
    }

    pub(super) fn force_arrow_length(&self) -> f64 {
        f64::from((self.tunnel.body_max - self.tunnel.body_min).max_element()) * self.spacing * 0.65
    }

    pub(super) fn force_history(&self, owner: usize) -> Vec<cad_motion::ForceSample> {
        self.sample_times()
            .map(|time_s| cad_motion::ForceSample {
                time_s,
                force_n: self.force_world(owner, time_s).to_array(),
            })
            .collect()
    }

    pub(super) fn reference_speed(&self) -> f64 {
        self.tunnel.settings.speed_m_s
    }

    fn lattice_point(&self, normalized: Vec3) -> Vec3 {
        let (lo, hi) = self.tunnel.display_bounds();
        lo + (hi - lo) * normalized
    }

    pub(super) fn position(&self, normalized: Vec3, time: f64) -> DVec3 {
        self.tunnel.to_world(self.lattice_point(normalized)) + self.offset(time)
    }

    pub(super) fn slice_mm(&self, axis: usize, fraction: f32) -> f32 {
        let (lo, hi) = self.tunnel.display_bounds();
        let center = (self.tunnel.body_min + self.tunnel.body_max) * 0.5;
        (lo[axis] + (hi[axis] - lo[axis]) * fraction - center[axis]) * self.spacing as f32
    }

    pub(super) fn measure(&self, normalized: Vec3, time: f64) -> Option<FlowSample> {
        let (a, b, fraction) = self.bracket(time);
        let point = self.lattice_point(normalized).to_array();
        let a = a.field.measure(point)?;
        let b = b.field.measure(point)?;
        let fraction = fraction as f32;
        Some(FlowSample {
            velocity_ratio: std::array::from_fn(|i| {
                a.velocity_ratio[i] + (b.velocity_ratio[i] - a.velocity_ratio[i]) * fraction
            }),
            pressure_coefficient: a.pressure_coefficient
                + (b.pressure_coefficient - a.pressure_coefficient) * fraction,
        })
    }

    pub(super) fn sample_times(&self) -> impl Iterator<Item = f64> + '_ {
        self.frames.iter().map(|frame| frame.time.min(self.elapsed))
    }

    pub(super) fn lines(&self, view: View, time: f64, show_streamlines: bool) -> Vec<Line> {
        let (a, b, fraction) = self.bracket(time);
        let offset = self.offset(time);
        let project = |p: DVec3| view.project(p.to_array());
        let mut lines = Vec::new();
        if show_streamlines {
            let frame = if fraction < 0.5 { a } else { b };
            for path in &frame.paths {
                for pair in path.windows(2) {
                    let color = speed_color((pair[0].speed_ratio + pair[1].speed_ratio) * 0.5);
                    lines.push(Line {
                        a: project(pair[0].point + offset),
                        b: project(pair[1].point + offset),
                        color: color.map(|c| c * 0.57),
                        width: 1.1,
                        bias: 0.,
                    });
                }
            }
        }

        let trace_times = [0.075, 0.05, 0.025, 0.].map(|ago: f64| (time - ago).max(0.));
        let trace_frames = trace_times.map(|instant| self.bracket(instant));
        let trace_offsets = trace_times.map(|instant| self.offset(instant));
        let max_link = (self.bounds.1 - self.bounds.0).length() * 0.25;
        for id in 0..a.tracers.len() {
            let Some(now) = tracer_at((a, b, fraction), id) else {
                continue;
            };
            let head = project(now.point + offset);
            let color = speed_color(now.speed_ratio);
            let trail = trace_frames.map(|frames| tracer_at(frames, id));
            for i in 0..trail.len() - 1 {
                let (Some(tail), Some(tip)) = (trail[i], trail[i + 1]) else {
                    continue;
                };
                // A recycled tracer re-enters upstream. Skip tails across a reset.
                if (tip.point - tail.point).length() < max_link
                    && trace_times[i] < trace_times[i + 1]
                {
                    lines.push(Line {
                        a: project(tail.point + trace_offsets[i]),
                        b: project(tip.point + trace_offsets[i + 1]),
                        color: color.map(|c| c * (0.45 + i as f32 * 0.17)),
                        width: 1.6,
                        bias: 0.,
                    });
                }
            }
            let [x, y, z] = head;
            lines.push(Line {
                a: [x - 0.002, y, z],
                b: [x + 0.002, y, z],
                color,
                width: 3.,
                bias: 0.,
            });
        }
        lines
    }
}

fn tracer_at((a, b, fraction): (&Frame, &Frame, f64), id: usize) -> Option<Sample> {
    match (a.tracers[id], b.tracers[id]) {
        (Some(a), Some(b)) => Some(Sample {
            point: a.point.lerp(b.point, fraction),
            speed_ratio: a.speed_ratio + (b.speed_ratio - a.speed_ratio) * fraction as f32,
        }),
        (a, b) => {
            if fraction < 0.5 {
                a
            } else {
                b
            }
        }
    }
}

fn speed_color(ratio: f32) -> [f32; 3] {
    let blue = Vec3::new(0.30, 0.70, 1.);
    let color = if ratio < 1. {
        blue.lerp(Vec3::new(1., 0.57, 0.24), ((1. - ratio) / 0.7).min(1.))
    } else {
        blue.lerp(Vec3::new(0.22, 0.96, 0.76), ((ratio - 1.) / 0.55).min(1.))
    };
    color.to_array()
}
