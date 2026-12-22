//! Rigid motions of whole bodies: a rotation about a world axis through a pivot,
//! followed by a shift. Moving a body moves its whole recipe (outline, holes,
//! fillets, extrusions), so the kernel rebuilds it exactly in the new place.
use super::{Block, Body, Curve, Feature, Placement, Point, Profile};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    rotation: [[f64; 3]; 3],
    pivot: Point,
    shift: Point,
}

const IDENTITY: [[f64; 3]; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

impl Motion {
    pub fn translation(shift: Point) -> Self {
        Self {
            rotation: IDENTITY,
            pivot: [0.; 3],
            shift,
        }
    }

    /// Turn `degrees` counter-clockwise about world axis `axis` (0 X, 1 Y, 2 Z)
    /// through `pivot`. Quarter turns use exact 0 and ±1.
    pub fn rotation(axis: usize, degrees: f64, pivot: Point) -> Self {
        let quarter = degrees / 90.;
        let (c, s) = if (quarter - quarter.round()).abs() < 1e-12 {
            match (quarter.round() as i64).rem_euclid(4) {
                0 => (1., 0.),
                1 => (0., 1.),
                2 => (-1., 0.),
                _ => (0., -1.),
            }
        } else {
            let r = degrees.to_radians();
            (r.cos(), r.sin())
        };
        let rotation = match axis {
            0 => [[1., 0., 0.], [0., c, -s], [0., s, c]],
            1 => [[c, 0., s], [0., 1., 0.], [-s, 0., c]],
            _ => [[c, -s, 0.], [s, c, 0.], [0., 0., 1.]],
        };
        Self {
            rotation,
            pivot,
            shift: [0.; 3],
        }
    }

    /// Reflect across the plane perpendicular to world axis `axis` at `at`.
    pub fn mirror(axis: usize, at: f64) -> Self {
        let mut rotation = IDENTITY;
        rotation[axis][axis] = -1.;
        let mut pivot = [0.; 3];
        pivot[axis] = at;
        Self {
            rotation,
            pivot,
            shift: [0.; 3],
        }
    }

    /// The motion as a matrix and shift: p' = R p + t.
    pub fn placement(&self) -> Placement {
        let r = self.rotation;
        let t = self.point([0.; 3]);
        [
            r[0][0], r[0][1], r[0][2], r[1][0], r[1][1], r[1][2], r[2][0], r[2][1], r[2][2], t[0],
            t[1], t[2],
        ]
    }

    pub fn from_placement(p: Placement) -> Self {
        Self {
            rotation: [[p[0], p[1], p[2]], [p[3], p[4], p[5]], [p[6], p[7], p[8]]],
            pivot: [0.; 3],
            shift: [p[9], p[10], p[11]],
        }
    }

    /// `self` followed by `next`.
    pub fn then(&self, next: &Motion) -> Self {
        let (a, b) = (self.rotation, next.rotation);
        let mut rotation = [[0.; 3]; 3];
        for (i, row) in rotation.iter_mut().enumerate() {
            for (j, value) in row.iter_mut().enumerate() {
                *value = 0. + (0..3).map(|k| b[i][k] * a[k][j]).sum::<f64>();
            }
        }
        Self {
            rotation,
            pivot: [0.; 3],
            shift: next.point(self.point([0.; 3])),
        }
    }

    /// True for a mirror image (left and right swap).
    pub fn reflects(&self) -> bool {
        let r = self.rotation;
        let det = r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1])
            - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
            + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0]);
        det < 0.
    }

    pub fn is_translation(&self) -> bool {
        self.rotation == IDENTITY
    }

    /// A direction, rotated but not shifted. `0. +` keeps zero components positive.
    pub fn vector(&self, v: Point) -> Point {
        let r = self.rotation;
        [0, 1, 2].map(|i| 0. + r[i][0] * v[0] + r[i][1] * v[1] + r[i][2] * v[2])
    }

    /// Where a moved point came from (the rotation is never a shear).
    pub fn unmoved(&self, p: Point) -> Point {
        let d: Point = std::array::from_fn(|i| p[i] - self.shift[i] - self.pivot[i]);
        std::array::from_fn(|i| (0..3).map(|j| self.rotation[j][i] * d[j]).sum::<f64>() + self.pivot[i])
    }

    pub fn point(&self, p: Point) -> Point {
        let d = [0, 1, 2].map(|i| p[i] - self.pivot[i]);
        let r = self.vector(d);
        [0, 1, 2].map(|i| 0. + r[i] + self.pivot[i] + self.shift[i])
    }
}

impl Curve {
    pub fn moved(&self, m: &Motion) -> Self {
        match *self {
            Self::Line { a, b } => Self::Line {
                a: m.point(a),
                b: m.point(b),
            },
            Self::Bezier { a, c1, c2, b } => Self::Bezier {
                a: m.point(a),
                c1: m.point(c1),
                c2: m.point(c2),
                b: m.point(b),
            },
            Self::Circle {
                centre,
                normal,
                radius,
            } => Self::Circle {
                centre: m.point(centre),
                normal: m.vector(normal),
                radius,
            },
            // A mirror turns counter-clockwise into clockwise, so the ends swap.
            Self::Arc {
                centre,
                normal,
                start,
                end,
            } => {
                let (start, end) = if m.reflects() {
                    (end, start)
                } else {
                    (start, end)
                };
                Self::Arc {
                    centre: m.point(centre),
                    normal: m.vector(normal),
                    start: m.point(start),
                    end: m.point(end),
                }
            }
        }
    }
}

impl Profile {
    pub fn moved(&self, m: &Motion) -> Self {
        Self {
            curves: self
                .curves
                .iter()
                .map(|c| {
                    let moved = c.moved(m);
                    if m.reflects() && matches!(moved, Curve::Arc { .. }) {
                        moved.reversed()
                    } else {
                        moved
                    }
                })
                .collect(),
            normal: m.vector(self.normal),
        }
    }
}

impl Feature {
    pub fn moved(&self, m: &Motion) -> Result<Self, &'static str> {
        Ok(match self {
            Self::Thread(t) => Self::Thread(crate::Thread {
                start: m.point(t.start),
                axis: m.vector(t.axis),
                radial: m.vector(t.radial),
                left: t.left ^ m.reflects(),
                ..*t
            }),
            Self::Hole {
                centre,
                direction,
                diameter,
            } => Self::Hole {
                centre: m.point(*centre),
                direction: m.vector(*direction),
                diameter: *diameter,
            },
            Self::Fillet { start, end, radius } => Self::Fillet {
                start: m.point(*start),
                end: m.point(*end),
                radius: *radius,
            },
            Self::Extrude { profile, distance } => Self::Extrude {
                profile: profile.moved(m),
                distance: *distance,
            },
            Self::Chamfer {
                start,
                end,
                distance,
            } => Self::Chamfer {
                start: m.point(*start),
                end: m.point(*end),
                distance: *distance,
            },
            Self::Shell {
                point,
                normal,
                thickness,
            } => Self::Shell {
                point: m.point(*point),
                normal: m.vector(*normal),
                thickness: *thickness,
            },
            Self::Push {
                point,
                normal,
                distance,
            } => Self::Push {
                point: m.point(*point),
                normal: m.vector(*normal),
                distance: *distance,
            },
            Self::Draft {
                point,
                normal,
                direction,
                neutral,
                angle,
            } => Self::Draft {
                point: m.point(*point),
                normal: m.vector(*normal),
                direction: m.vector(*direction),
                neutral: m.point(*neutral),
                angle: *angle,
            },
            Self::RemoveFace { point } => Self::RemoveFace {
                point: m.point(*point),
            },
            Self::OffsetFace { point, distance } => Self::OffsetFace {
                point: m.point(*point),
                distance: *distance,
            },
            Self::Round { edges, size, bevel } => Self::Round {
                edges: edges.iter().map(|e| e.map(|p| m.point(p))).collect(),
                size: *size,
                bevel: *bevel,
            },
            Self::Boolean { op, body } => Self::Boolean {
                op: *op,
                body: Box::new(body.moved(m)?),
            },
        })
    }
}

/// Counter-clockwise rectangle at height `z`.
fn rectangle(origin: Point, size: Point, z: f64) -> Profile {
    let [x, y, _] = origin;
    let [w, d, _] = size;
    let c = [[x, y, z], [x + w, y, z], [x + w, y + d, z], [x, y + d, z]];
    Profile {
        curves: (0..4)
            .map(|i| Curve::Line {
                a: c[i],
                b: c[(i + 1) % 4],
            })
            .collect(),
        normal: [0., 0., 1.],
    }
}

impl Body {
    /// The body as a profile, a distance and features, the form that survives any
    /// rotation.
    fn general(&self) -> Result<Self, &'static str> {
        let drawn = self.drawn();
        let Some((base, height)) = drawn.extrusion() else {
            return Ok(drawn);
        };
        let mut body =
            Body::extrude_profile(rectangle(drawn.origin(), drawn.size(), base[2]), height)?;
        for feature in drawn.features() {
            body = body.with_feature(feature.clone())?;
        }
        Ok(body)
    }

    /// The same body, moved. Shifts keep the body's kind (a moved block can still be
    /// pulled); rotations rebuild it from its outline.
    pub fn moved(&self, m: &Motion) -> Result<Self, &'static str> {
        if let Self::ImportedMesh { facets, placement, .. } = self {
            return Self::placed_mesh(facets.clone(), Motion::from_placement(*placement).then(m).placement());
        }
        if let Self::ProfileSolid {
            recipe, features, ..
        } = self
        {
            let mut body = Self::from_profile_solid(recipe.moved(m))?;
            for feature in features {
                body = body.with_feature(feature.moved(m)?)?;
            }
            return Ok(body);
        }
        if let Self::Imported {
            block,
            step,
            placement,
            features,
        } = self
        {
            // The STEP solid keeps its own coordinates; only its placement changes.
            let (o, s) = (block.origin, block.size);
            let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for corner in 0..8 {
                let p = m.point([0, 1, 2].map(|i| o[i] + s[i] * ((corner >> i) & 1) as f64));
                for i in 0..3 {
                    low[i] = low[i].min(p[i]);
                    high[i] = high[i].max(p[i]);
                }
            }
            return Ok(Self::Imported {
                block: Block {
                    origin: low,
                    size: [0, 1, 2].map(|i| high[i] - low[i]),
                },
                step: step.clone(),
                placement: Motion::from_placement(*placement).then(m).placement(),
                features: features
                    .iter()
                    .map(|f| f.moved(m))
                    .collect::<Result<_, _>>()?,
            });
        }
        if m.is_translation() {
            let shift = |b: &Block| Block {
                origin: m.point(b.origin),
                size: b.size,
            };
            return Ok(match self {
                Self::Box(b) => Self::Box(shift(b)),
                Self::RectPrism {
                    block,
                    reversed,
                    features,
                } => Self::RectPrism {
                    block: shift(block),
                    reversed: *reversed,
                    features: features
                        .iter()
                        .map(|f| f.moved(m))
                        .collect::<Result<_, _>>()?,
                },
                // The hole is stored relative to the block, so it follows.
                Self::DrilledBox { block, hole } => Self::DrilledBox {
                    block: shift(block),
                    hole: *hole,
                },
                Self::ProfileSolid { .. } => unreachable!("profile solids are handled above"),
                Self::Extruded {
                    block,
                    profile,
                    distance,
                    features,
                } => Self::Extruded {
                    block: shift(block),
                    profile: profile.moved(m),
                    distance: *distance,
                    features: features
                        .iter()
                        .map(|f| f.moved(m))
                        .collect::<Result<_, _>>()?,
                },
                Self::Imported { .. } | Self::ImportedMesh { .. } => unreachable!("handled above"),
            });
        }
        let Self::Extruded {
            profile,
            distance,
            features,
            ..
        } = self.general()?
        else {
            unreachable!("general() always gives an extruded body")
        };
        let mut body = Body::extrude_profile(profile.moved(m), distance)?;
        for feature in &features {
            body = body.with_feature(feature.moved(m)?)?;
        }
        Ok(body)
    }

    /// Centre of the body's bounding box, the default pivot for rotations.
    pub fn centre(&self) -> Point {
        let (low, high) = self.bounds();
        [0, 1, 2].map(|i| 0.5 * (low[i] + high[i]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarter_turns_are_exact_and_shifts_keep_the_kind() {
        let m = Motion::rotation(2, 90., [0.; 3]);
        assert_eq!(m.point([1., 0., 0.]), [0., 1., 0.]);
        assert_eq!(
            Motion::rotation(0, -90., [0.; 3]).point([0., 1., 0.]),
            [0., 0., -1.]
        );
        let block = Body::extrude_rectangle([0.; 3], 20., 10., 8.)
            .unwrap()
            .with_feature(Feature::Hole {
                centre: [10., 5., 8.],
                direction: [0., 0., -1.],
                diameter: 4.,
            })
            .unwrap();
        let moved = block.moved(&Motion::translation([5., -2., 3.])).unwrap();
        assert!(moved.extrusion().is_some(), "still a rectangle prism");
        assert_eq!(
            (moved.origin(), moved.size()),
            ([5., -2., 3.], [20., 10., 8.])
        );
        assert_eq!(
            moved.features()[0],
            Feature::Hole {
                centre: [15., 3., 11.],
                direction: [0., 0., -1.],
                diameter: 4.
            }
        );
        // Standing the block up on its end: 90 degrees about Y through its centre.
        let turned = block
            .moved(&Motion::rotation(1, 90., block.centre()))
            .unwrap();
        assert!(turned.profile().is_some());
        let size = turned.size();
        assert!(
            (size[0] - 8.).abs() < 1e-9
                && (size[1] - 10.).abs() < 1e-9
                && (size[2] - 20.).abs() < 1e-9
        );
        let Feature::Hole { direction, .. } = &turned.features()[0] else {
            panic!()
        };
        assert_eq!(*direction, [-1., 0., 0.]);
    }
}
