//! Optional separate alignment pin and blind sockets for a CAD plane split.
//! Geometry and fit are checked before the model is edited.
use cad_model::{Body, BooleanOp, Curve, Feature, Point, Profile};
use cad_occt::OcctKernel;

pub(super) struct Settings {
    pub enabled: bool,
    pub diameter: f64,
    pub length: f64,
    /// Socket diameter minus pin diameter, not per-side gap.
    pub clearance: f64,
    /// Extra socket depth on each side beyond half the pin length.
    pub extra_depth: f64,
    /// Required material beyond the socket radius and back face.
    pub wall: f64,
    pub centre: Point,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            diameter: 4.,
            length: 10.,
            clearance: 0.2,
            extra_depth: 0.25,
            wall: 1.,
            centre: [0.; 3],
        }
    }
}

impl Settings {
    pub fn centre_on(&mut self, (low, high): (Point, Point)) {
        self.centre = std::array::from_fn(|i| low[i] * 0.5 + high[i] * 0.5);
    }

    pub fn plan(
        &self, low: Body, high: Body, bounds: (Point, Point), axis: usize, at: f64, source_volume: f64,
    ) -> Result<Plan, String> {
        let partition = Partition { bounds, axis, at, volume: source_volume };
        if !self.enabled {
            return Ok(Plan { low, high, pin: None, verification: None, partition });
        }
        let radius = (self.diameter + self.clearance) / 2.;
        let depth = self.length / 2. + self.extra_depth;
        if axis > 2 || !at.is_finite() || !self.centre.iter().all(|v| v.is_finite())
            || ![self.diameter, self.length, self.extra_depth, self.wall, radius, depth]
                .iter().all(|v| v.is_finite() && *v > 1e-9)
            || !self.clearance.is_finite()
            || !(radius + self.wall).is_finite() || !(depth + self.wall).is_finite()
        {
            return Err("Use finite positive pin/socket diameters, length, extra depth and wall.".into());
        }
        let mut centre = self.centre;
        centre[axis] = at;
        let cutter = socket(centre, axis, radius, depth)?;
        let cut_low = cut(&low, &cutter)?;
        let cut_high = cut(&high, &cutter)?;
        // Upright, beside the source's positive X bound (not collision checked
        // against other parts). The slicer may rearrange it.
        let pin_radius = self.diameter / 2.;
        let base = [bounds.1[0] + pin_radius + 5., bounds.0[1] + pin_radius, bounds.0[2]];
        let pin = cylinder(base, 2, pin_radius, self.length)?;
        Ok(Plan {
            low: cut_low,
            high: cut_high,
            pin: Some(pin),
            partition,
            verification: Some(Verification {
                plain: [low, high], centre, axis, radius, depth, wall: self.wall,
                pin_radius, pin_length: self.length,
            }),
        })
    }
}

pub(super) struct Plan {
    pub low: Body,
    pub high: Body,
    pub pin: Option<Body>,
    verification: Option<Verification>,
    partition: Partition,
}

struct Partition {
    bounds: (Point, Point),
    axis: usize,
    at: f64,
    volume: f64,
}

struct Verification {
    plain: [Body; 2],
    centre: Point,
    axis: usize,
    radius: f64,
    depth: f64,
    wall: f64,
    pin_radius: f64,
    pin_length: f64,
}

fn cylinder(base: Point, axis: usize, radius: f64, height: f64) -> Result<Body, String> {
    let mut normal = [0.; 3];
    normal[axis] = 1.;
    Body::extrude_profile(Profile {
        curves: vec![Curve::Circle { centre: base, normal, radius }],
        normal,
    }, height).map_err(str::to_owned)
}

fn socket(mut centre: Point, axis: usize, radius: f64, depth: f64) -> Result<Body, String> {
    centre[axis] -= depth;
    cylinder(centre, axis, radius, 2. * depth)
}

fn cut(body: &Body, cutter: &Body) -> Result<Body, String> {
    body.drawn().with_feature(Feature::Boolean {
        op: BooleanOp::Subtract,
        body: Box::new(cutter.clone()),
    }).map_err(str::to_owned)
}

pub(super) fn source_bounds(kernel: &OcctKernel, body: &Body) -> Result<(Point, Point), String> {
    let evaluated = kernel.evaluate(body);
    let solid = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
    let facts = &solid.facts;
    if !facts.valid || facts.solids == 0 || !facts.volume.is_finite() || facts.volume <= 0.
        || (0..3).any(|i| !facts.lower[i].is_finite() || !facts.upper[i].is_finite() || facts.lower[i] >= facts.upper[i])
    {
        return Err("The source does not have valid solid bounds.".into());
    }
    Ok((facts.lower, facts.upper))
}

fn solid_volume(kernel: &OcctKernel, body: &Body) -> Result<f64, String> {
    let evaluated = kernel.evaluate(body);
    let solid = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
    let facts = &solid.facts;
    if !facts.valid || facts.solids != 1 || !facts.volume.is_finite() || facts.volume <= 0. || solid.mesh.checked_print_triangles().is_none() {
        return Err("Expected one valid closed solid.".into());
    }
    Ok(facts.volume)
}

fn near_volume(got: f64, want: f64) -> bool {
    got.is_finite() && want.is_finite() && got > 0. && want > 0.
        && (got - want).abs() <= want * 1e-5
}

impl Plan {
    pub fn validate(&self, kernel: &OcctKernel) -> Result<(), String> {
        let partition = &self.partition;
        let plain = match &self.verification {
            Some(check) => [&check.plain[0], &check.plain[1]],
            None => [&self.low, &self.high],
        };
        let mut total = 0.;
        // OCCT bounds may include a small modeling tolerance. The actual
        // pieces must still lie on opposite sides of the cutting plane.
        let epsilon = 1e-6 + (0..3).map(|i| partition.bounds.1[i] - partition.bounds.0[i])
            .fold(0., f64::max) * 1e-8;
        for (side, piece) in plain.into_iter().enumerate() {
            let bounds = source_bounds(kernel, piece).map_err(|_| "The plane must cut through the body".to_owned())?;
            let evaluated = kernel.evaluate(piece);
            let facts = &evaluated.as_ref().as_ref().map_err(Clone::clone)?.facts;
            let axis = partition.axis;
            if (side == 0 && bounds.1[axis] > partition.at + epsilon)
                || (side == 1 && bounds.0[axis] < partition.at - epsilon)
            {
                return Err("The cut did not separate the source at the selected plane.".into());
            }
            total += facts.volume;
        }
        if !near_volume(total, partition.volume) {
            return Err("The split did not conserve the source volume.".into());
        }
        let Some(check) = &self.verification else { return Ok(()); };
        let guard_r = check.radius + check.wall;
        let guard_depth = check.depth + check.wall;
        let guard = socket(check.centre, check.axis, guard_r, guard_depth)?;
        let expected_guard = std::f64::consts::PI * guard_r.powi(2) * guard_depth;
        let expected_socket = std::f64::consts::PI * check.radius.powi(2) * check.depth;
        for (side, (plain, piece)) in ["first", "second"].into_iter()
            .zip(check.plain.iter().zip([&self.low, &self.high]))
        {
            let before = solid_volume(kernel, plain)
                .map_err(|e| format!("The {side} split half did not build as one closed solid: {e}"))?;
            // A guard cut extends both radially and deeper than the real
            // socket by the requested wall. Requiring its full cylindrical
            // volume to be present conservatively rejects breakout, hollow
            // regions, thin back walls and off-edge pin positions.
            let guard_cut = cut(plain, &guard).and_then(|candidate| solid_volume(kernel, &candidate));
            let room = guard_cut.ok().is_some_and(|v| near_volume(before - v, expected_guard));
            if !room {
                return Err(format!("Not enough material around or behind the {side} socket for the requested wall. Move the pin or reduce its diameter or depth."));
            }
            let after = solid_volume(kernel, piece)
                .map_err(|e| format!("The {side} socket did not produce one closed solid: {e}"))?;
            if !near_volume(before - after, expected_socket) {
                return Err(format!("The {side} socket is not a complete blind round hole. Move the pin and try again."));
            }
        }
        let pin = self.pin.as_ref().ok_or("The separate pin did not build.")?;
        let volume = solid_volume(kernel, pin)?;
        if source_bounds(kernel, pin)?.0[0] <= partition.bounds.1[0] + epsilon {
            return Err("The separate pin overlaps the source bounds.".into());
        }
        if !near_volume(volume, std::f64::consts::PI * check.pin_radius.powi(2) * check.pin_length) {
            return Err("The separate pin did not build at the specified dimensions.".into());
        }
        Ok(())
    }
}
