use super::{Body, FaceId, Mesh, Point, Surface};
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cylinder {
    origin: Point,
    radius: f64,
    length: f64,
}
impl Cylinder {
    pub fn new(origin: Point, radius: f64, length: f64) -> Result<Self, &'static str> {
        Body::new(origin, [radius, radius, length])?;
        Ok(Self {
            origin,
            radius,
            length,
        })
    }

    pub fn parameters(self) -> (Point, f64, f64) {
        (self.origin, self.radius, self.length)
    }

    pub fn volume(self) -> f64 {
        PI * self.radius.powi(2) * self.length
    }
}

/// Through-all along local +Z. Centre coordinates are fractions of width and depth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThroughHole {
    centre: [f64; 2],
    radius: f64,
}

impl ThroughHole {
    pub fn centre(&self) -> [f64; 2] {
        self.centre
    }
    pub fn radius(&self) -> f64 {
        self.radius
    }
}

impl Body {
    pub fn cutter(&self) -> Option<Cylinder> {
        let Self::DrilledBox { block, hole } = self else {
            return None;
        };
        let [x, y, z] = block.origin;
        let [w, d, h] = block.size;
        // A full-height cylinder also works with coplanar end caps in OCCT.
        Some(Cylinder {
            origin: [x + hole.centre[0] * w, y + hole.centre[1] * d, z],
            radius: hole.radius,
            length: h,
        })
    }

    pub fn resized(&self, size: Point) -> Result<Self, &'static str> {
        self.reshaped(self.origin(), size)
    }

    /// The same kind of body over a new block, keeping its hole or features.
    pub fn reshaped(&self, origin: Point, size: Point) -> Result<Self, &'static str> {
        let stock = Self::new(origin, size)?;
        match self {
            Self::Box(_) => Ok(stock),
            Self::RectPrism {
                reversed, features, ..
            } => {
                let Self::Box(block) = stock else {
                    unreachable!()
                };
                // Points on a moved face move with it; everything else stays put.
                let old = (self.origin(), self.size());
                let new = (block.origin, block.size);
                Ok(Self::RectPrism {
                    block,
                    reversed: *reversed,
                    features: features.iter().map(|f| f.remapped(old, new)).collect(),
                })
            }
            Self::DrilledBox { hole, .. } => stock.drill_through(hole.centre, hole.radius),
            Self::ImportedMesh { .. } => Err("STL meshes cannot be resized by their faces"),
            Self::Extruded { .. } | Self::ProfileSolid { .. } | Self::Imported { .. } => {
                Err("Use Pull to change a flat face on this body")
            }
        }
    }

    pub fn drill_through(self, centre: [f64; 2], radius: f64) -> Result<Self, &'static str> {
        let Self::Box(block) = self else {
            return Err("body already has a bore");
        };
        let fits = centre.iter().enumerate().all(|(axis, fraction)| {
            let origin = block.origin[axis];
            let c = origin + fraction * block.size[axis];
            origin < c - radius
                && c - radius < c
                && c < c + radius
                && c + radius < origin + block.size[axis]
        });
        if !fits {
            return Err("hole must fit strictly inside the box walls");
        }
        Ok(Self::DrilledBox {
            block,
            hole: ThroughHole { centre, radius },
        })
    }

    /// Import a legacy absolute through-cutter as a relative feature.
    pub fn subtract(&self, cutter: Cylinder) -> Result<Self, &'static str> {
        let [x, y, z] = self.origin();
        let [w, d, h] = self.size();
        let [cx, cy, cz] = cutter.origin;
        if cz > z || cz + cutter.length < z + h {
            return Err("cut must pass through both caps");
        }
        self.clone()
            .drill_through([(cx - x) / w, (cy - y) / d], cutter.radius)
    }

    pub fn volume(&self) -> f64 {
        let [w, d, h] = self.size();
        let opening = self
            .cutter()
            .map_or(0.0, |cutter| PI * cutter.radius.powi(2));
        (w * d - opening) * h
    }

    /// Returns counts of planar faces, cylindrical faces, straight edges and circular edges.
    /// The cylindrical face is periodic, with its seam omitted from physical edge counts.
    pub fn boundary_counts(&self) -> (usize, usize, usize, usize) {
        if self.cutter().is_some() {
            (6, 1, 12, 2)
        } else {
            (6, 0, 12, 0)
        }
    }
}

pub(super) fn mesh(body: &Body, cutter: Cylinder) -> Mesh {
    let [x, y, z] = body.origin();
    let [w, d, h] = body.size();
    let [cx, cy, _] = cutter.origin;
    let corners = [[x, y], [x + w, y], [x + w, y + d], [x, y + d]];
    let mut vertices = Vec::new();
    // Sample every outer side separately so all four corners appear exactly once.
    for side in 0..4 {
        let [ax, ay] = corners[side];
        let [bx, by] = corners[(side + 1) % 4];
        for step in 0..48 {
            let t = f64::from(step) / 48.0;
            let ox = ax + (bx - ax) * t;
            let oy = ay + (by - ay) * t;
            let dx = ox - cx;
            let dy = oy - cy;
            let length = dx.hypot(dy);
            let ix = cx + cutter.radius * (dx / length);
            let iy = cy + cutter.radius * (dy / length);
            vertices.extend([[ox, oy, z], [ix, iy, z], [ox, oy, z + h], [ix, iy, z + h]]);
        }
    }
    let count = vertices.len() / 4;
    let mut triangles = Vec::new();
    let mut triangle_faces = Vec::new();
    for index in 0..count {
        let [a, b, c, d] = [0, 1, 2, 3].map(|offset| 4 * index + offset);
        let [e, f, g, h] = [0, 1, 2, 3].map(|offset| 4 * ((index + 1) % count) + offset);
        let side = 2 + index / 48;
        triangle_faces.extend([0, 0, 1, 1, side, side, 6, 6].map(FaceId));
        triangles.extend([
            [a, b, f],
            [a, f, e],
            [c, g, h],
            [c, h, d],
            [a, e, g],
            [a, g, c],
            [b, d, h],
            [b, h, f],
        ]);
    }
    let mut faces = vec![Surface::Plane; 6];
    faces.push(Surface::Cylinder {
        radius: cutter.radius,
    });
    Mesh {
        faces,
        triangle_faces,
        vertices,
        triangles,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BoxKernel, Tessellator};
    use std::collections::BTreeMap;

    #[test]
    fn cut_has_analytic_volume_and_closed_oriented_mesh() {
        let stock = Body::new([0.; 3], [20., 10., 8.]).unwrap();
        let tool = Cylinder::new([10., 5., -1.], 2., 10.).unwrap();
        assert_eq!(stock.volume(), 1600.);
        assert!((tool.volume() - 40. * PI).abs() < 1e-10);
        let drilled = stock.subtract(tool).unwrap();
        assert_eq!(drilled.boundary_counts(), (6, 1, 12, 2));
        assert!((drilled.volume() - (1600. - 32. * PI)).abs() < 1e-9);
        assert!(stock
            .subtract(Cylinder::new([10., 5., 1.], 2., 10.).unwrap())
            .is_err());
        assert_eq!(stock.volume(), 1600.);
        assert_eq!(stock.subtract(tool).unwrap(), drilled);
        let mesh = BoxKernel.tessellate(&drilled);
        let mut edges = BTreeMap::new();
        let mut volume = 0.;
        for [i, j, k] in mesh.triangles {
            for edge in [(i, j), (j, k), (k, i)] {
                *edges.entry(edge).or_insert(0) += 1;
            }
            let [a, b, c] = [i, j, k].map(|i| mesh.vertices[i]);
            volume += (a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.;
        }
        assert!(edges
            .iter()
            .all(|(&(a, b), &count)| count == 1 && edges.get(&(b, a)) == Some(&1)));
        assert!((volume - drilled.volume()).abs() < 0.1, "{volume}");
        println!(
            "analytic {:.12} mm³; mesh {:.12} mm³",
            drilled.volume(),
            volume
        );
    }
}
