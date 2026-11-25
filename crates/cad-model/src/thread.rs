use crate::Point;

/// Single-start, truncated 60° printable thread in a right-handed cylindrical frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thread {
    pub start: Point,
    pub axis: Point,
    /// Unit radial direction at zero screw phase.
    pub radial: Point,
    pub diameter: f64,
    pub pitch: f64,
    pub length: f64,
    /// Diametral allowance on the internal thread only, in mm.
    pub clearance: f64,
    pub internal: bool,
    pub left: bool,
}

impl Thread {
    pub const METRIC_COARSE: [(f64, f64); 16] = [
        (3., 0.5),
        (3.5, 0.6),
        (4., 0.7),
        (4.5, 0.75),
        (5., 0.8),
        (6., 1.),
        (7., 1.),
        (8., 1.25),
        (9., 1.25),
        (10., 1.5),
        (11., 1.5),
        (12., 1.75),
        (14., 2.),
        (16., 2.),
        (18., 2.5),
        (20., 2.5),
    ];

    pub fn numbers(self) -> [f64; 13] {
        let [x, y, z] = self.start;
        let [dx, dy, dz] = self.axis;
        let [rx, ry, rz] = self.radial;
        [
            x,
            y,
            z,
            dx,
            dy,
            dz,
            rx,
            ry,
            rz,
            self.diameter,
            self.pitch,
            self.length,
            self.clearance,
        ]
    }

    pub fn depth(self) -> f64 {
        3_f64.sqrt() * self.pitch * 5. / 16.
    }

    pub fn minor_radius(self) -> f64 {
        self.diameter / 2. - self.depth()
            + if self.internal {
                self.clearance / 2.
            } else {
                0.
            }
    }

    pub fn validate(self) -> Result<(), &'static str> {
        let dot = |a: Point, b: Point| a.into_iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
        if !self.numbers().into_iter().all(f64::is_finite)
            || (dot(self.axis, self.axis) - 1.).abs() > 1e-9
            || (dot(self.radial, self.radial) - 1.).abs() > 1e-9
            || dot(self.axis, self.radial).abs() > 1e-9
        {
            return Err(
                "Thread needs finite dimensions and perpendicular unit axis and radial vectors",
            );
        }
        if self.pitch < 0.1
            || self.diameter / 2. <= self.depth() + self.pitch / 32.
            || self.length < self.pitch
            || self.length / self.pitch > 32.
            || self.clearance < 0.
            || self.clearance > self.pitch
        {
            return Err("Use a pitch of at least 0.1 mm, 1–32 turns, a positive root, and clearance no larger than the pitch");
        }
        Ok(())
    }
}
