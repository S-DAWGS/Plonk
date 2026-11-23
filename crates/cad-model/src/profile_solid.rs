use super::{Block, Body, BooleanOp, Curve, Feature, Motion, Point, Profile};

/// Exact input curves for a solid made from one or more closed profiles.
#[derive(Clone, Debug, PartialEq)]
pub enum ProfileSolid {
    Revolve {
        profile: Profile,
        axis_start: Point,
        axis_end: Point,
        degrees: f64,
    },
    Loft {
        sections: Vec<Profile>,
    },
    Sweep {
        profile: Profile,
        path: Vec<Curve>,
    },
}

fn dot(a: Point, b: Point) -> f64 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}

fn cross([x, y, z]: Point, [a, b, c]: Point) -> Point {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}

fn tangent(curve: &Curve, end: Point) -> Result<Point, &'static str> {
    let direction = match *curve {
        Curve::Line { a, b } => sub(b, a),
        Curve::Arc { centre, normal, .. } => cross(normal, sub(end, centre)),
        Curve::Circle { .. } => return Err("The sweep path must be open."),
        Curve::Bezier { a, c1, c2, b } => {
            if sub(end, a).iter().all(|v| v.abs() < 1e-9) {
                sub(c1, a)
            } else {
                sub(b, c2)
            }
        }
    };
    let length = dot(direction, direction).sqrt();
    if !length.is_finite() || length < 1e-9 {
        return Err("Sweep path segment has no usable tangent.");
    }
    Ok(direction.map(|value| value / length))
}

/// First point and unit tangent of an open, ordered chain of tangent curves.
pub fn sweep_start(path: &[Curve]) -> Result<(Point, Point), &'static str> {
    let first = path.first().ok_or("Select an open path.")?;
    let (start, _) = first.ends().ok_or("The sweep path must be open.")?;
    let direction = tangent(first, start)?;
    let mut previous: Option<(Point, Point)> = None;
    for curve in path {
        curve.validate()?;
        let (a, b) = curve.ends().ok_or("The sweep path must be open.")?;
        if let Some((point, incoming)) = previous {
            let gap = sub(point, a);
            if dot(gap, gap) > 1e-12 || dot(incoming, tangent(curve, a)?) < 1. - 1e-8 {
                return Err("Sweep path segments must join end to end with matching tangents.");
            }
        }
        previous = Some((b, tangent(curve, b)?));
    }
    let gap = sub(previous.expect("path is nonempty").0, start);
    if dot(gap, gap) <= 1e-12 {
        return Err("The sweep path must be open.");
    }
    Ok((start, direction))
}

fn section_points(profile: &Profile) -> Result<Vec<Point>, &'static str> {
    profile.validate()?;
    let points = profile.outline();
    let [first, ..] = points.as_slice() else {
        return Err("Select a closed planar profile");
    };
    if !profile.normal.into_iter().all(f64::is_finite)
        || points.len() < 3
        || profile.area() <= 1e-12
        || points
            .iter()
            .any(|&p| dot(sub(p, *first), profile.normal).abs() > 1e-6)
    {
        return Err("Select a closed planar profile with nonzero area");
    }
    Ok(points)
}

impl ProfileSolid {
    fn bounds(&self) -> Result<Block, &'static str> {
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        let mut include = |point: Point| {
            for i in 0..3 {
                low[i] = low[i].min(point[i]);
                high[i] = high[i].max(point[i]);
            }
        };
        match self {
            Self::Revolve {
                profile,
                axis_start,
                axis_end,
                degrees,
            } => {
                let points = section_points(profile)?;
                let along = sub(*axis_end, *axis_start);
                let length = dot(along, along).sqrt();
                if !length.is_finite() || length <= 1e-7 {
                    return Err("Revolve needs two distinct finite axis points");
                }
                if !degrees.is_finite() || *degrees == 0. || degrees.abs() > 360. {
                    return Err("Revolve angle must be nonzero and within ±360°");
                }
                let axis = along.map(|x| x / length);
                if dot(axis, profile.normal).abs() > 1e-9
                    || dot(sub(*axis_start, points[0]), profile.normal).abs() > 1e-6
                {
                    return Err("Revolve axis must lie in the profile plane");
                }
                let [x, y, z] = axis;
                let [nx, ny, nz] = profile.normal;
                let side = [y * nz - z * ny, z * nx - x * nz, x * ny - y * nx];
                let mut sides = [false; 2];
                let angle = degrees.to_radians();
                for point in points {
                    let delta = sub(point, *axis_start);
                    let axial = dot(delta, axis);
                    let radial = dot(delta, side);
                    sides[0] |= radial < -1e-7;
                    sides[1] |= radial > 1e-7;
                    let centre: Point = std::array::from_fn(|i| axis_start[i] + axial * axis[i]);
                    // The cross product of the axis and side points along -normal.
                    let orbit = |theta: f64| {
                        std::array::from_fn(|i| {
                            centre[i]
                                + radial * (side[i] * theta.cos() - profile.normal[i] * theta.sin())
                        })
                    };
                    include(orbit(0.));
                    include(orbit(angle));
                    for (radial_axis, normal_axis) in side.into_iter().zip(profile.normal) {
                        let extremum = (-normal_axis).atan2(radial_axis);
                        for offset in -2..=2 {
                            let theta = extremum + f64::from(offset) * std::f64::consts::PI;
                            if theta >= angle.min(0.) && theta <= angle.max(0.) {
                                include(orbit(theta));
                            }
                        }
                    }
                }
                if sides[0] && sides[1] {
                    return Err("Revolve axis cannot cross the profile");
                }
            }
            Self::Sweep { profile, path } => {
                let points = section_points(profile)?;
                let (start, direction) = sweep_start(path)?;
                if dot(profile.normal, direction).abs() < 1. - 1e-8
                    || dot(sub(start, points[0]), profile.normal).abs() > 1e-6
                {
                    return Err("Sweep needs a profile perpendicular to the start of the path.");
                }
                let radius = points
                    .iter()
                    .map(|&p| {
                        let delta = sub(p, start);
                        dot(delta, delta).sqrt()
                    })
                    .fold(0., f64::max);
                // Conservative working bounds for the camera. The inspector measures the B-rep.
                for p in path.iter().flat_map(Curve::samples) {
                    include(p.map(|x| x - radius));
                    include(p.map(|x| x + radius));
                }
            }
            Self::Loft { sections } => {
                if sections.len() < 2 {
                    return Err("Loft needs at least two closed sections");
                }
                for section in sections {
                    for point in section_points(section)? {
                        include(point);
                    }
                }
            }
        }
        let Body::Box(block) = Body::new(low, sub(high, low))? else {
            unreachable!()
        };
        Ok(block)
    }

    pub(crate) fn moved(&self, motion: &Motion) -> Self {
        match self {
            Self::Revolve {
                profile,
                axis_start,
                axis_end,
                degrees,
            } => Self::Revolve {
                profile: profile.moved(motion),
                axis_start: motion.point(*axis_start),
                axis_end: motion.point(*axis_end),
                degrees: if motion.reflects() {
                    -*degrees
                } else {
                    *degrees
                },
            },
            Self::Sweep { profile, path } => Self::Sweep {
                profile: profile.moved(motion),
                path: path
                    .iter()
                    .map(|curve| {
                        let moved = curve.moved(motion);
                        if motion.reflects() && matches!(moved, Curve::Arc { .. }) {
                            moved.reversed()
                        } else {
                            moved
                        }
                    })
                    .collect(),
            },
            Self::Loft { sections } => Self::Loft {
                sections: sections.iter().map(|p| p.moved(motion)).collect(),
            },
        }
    }
}

impl Body {
    /// Make a round sweep, with an optional wall. Diameter is measured outside.
    pub fn round_sweep(path: Vec<Curve>, diameter: f64, wall: f64) -> Result<Self, &'static str> {
        let radius = diameter / 2.;
        if !radius.is_finite() || radius <= 0. || !wall.is_finite() || wall < 0. || wall >= radius {
            return Err("Use a positive outside diameter and a wall thinner than its radius.");
        }
        let (centre, normal) = sweep_start(&path)?;
        let section = |radius| Profile {
            normal,
            curves: vec![Curve::Circle {
                centre,
                normal,
                radius,
            }],
        };
        let outer = Body::from_profile_solid(ProfileSolid::Sweep {
            profile: section(radius),
            path: path.clone(),
        })?;
        if wall == 0. {
            Ok(outer)
        } else {
            let inner = Body::from_profile_solid(ProfileSolid::Sweep {
                profile: section(radius - wall),
                path,
            })?;
            outer.with_feature(Feature::Boolean {
                op: BooleanOp::Subtract,
                body: Box::new(inner),
            })
        }
    }

    pub fn from_profile_solid(recipe: ProfileSolid) -> Result<Self, &'static str> {
        let block = recipe.bounds()?;
        Ok(Self::ProfileSolid {
            block,
            recipe,
            features: Vec::new(),
        })
    }

    pub fn profile_solid(&self) -> Option<&ProfileSolid> {
        match self {
            Self::ProfileSolid { recipe, .. } => Some(recipe),
            _ => None,
        }
    }
}
