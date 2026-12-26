//! Holes for heat-set inserts: brass nuts melted into a print with a soldering
//! iron so screws grip properly.
//!
//! The hole is a little smaller than the insert, so the brass melts in and
//! grips. A 45° lead-in at the top helps the insert start straight, and the
//! hole goes deeper than the insert so the melted plastic has somewhere to go.
//! Sizes follow the common CNC Kitchen-style inserts. They're starting points:
//! check your insert's packet, and the hole size can be typed in.
use cad_model::{Body, BooleanOp, Curve, Feature, Mesh, Point, Profile, ProfileSolid};
use glam::DVec3;

/// One insert size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Insert {
    pub name: &'static str,
    /// Screw size, mm.
    pub screw: f64,
    /// Insert length, mm.
    pub length: f64,
    /// Recommended hole diameter, mm.
    pub hole: f64,
    /// Outside diameter of the insert's knurls, mm.
    pub outside: f64,
}

pub const INSERTS: [Insert; 9] = [
    Insert { name: "M2 × 3", screw: 2., length: 3., hole: 3.2, outside: 3.6 },
    Insert { name: "M2.5 × 4", screw: 2.5, length: 4., hole: 3.6, outside: 4.6 },
    Insert { name: "M3 × 3 short", screw: 3., length: 3., hole: 4.0, outside: 4.6 },
    Insert { name: "M3 × 5.7", screw: 3., length: 5.7, hole: 4.0, outside: 4.6 },
    Insert { name: "M4 × 4 short", screw: 4., length: 4., hole: 5.6, outside: 6.3 },
    Insert { name: "M4 × 8.1", screw: 4., length: 8.1, hole: 5.6, outside: 6.3 },
    Insert { name: "M5 × 5.8 short", screw: 5., length: 5.8, hole: 6.4, outside: 7.1 },
    Insert { name: "M5 × 9.5", screw: 5., length: 9.5, hole: 6.4, outside: 7.1 },
    Insert { name: "M6 × 12.7", screw: 6., length: 12.7, hole: 8.0, outside: 8.7 },
];

/// The default pick: M3 × 5.7, the one most hobby projects use.
pub const DEFAULT: usize = 3;

/// Extra depth below the insert for melted plastic, mm.
pub const RELIEF: f64 = 1.;
/// Size of the 45° lead-in at the top, mm.
pub const LEAD_IN: f64 = 0.5;

impl Insert {
    /// How deep the hole goes.
    pub fn depth(&self) -> f64 {
        self.length + RELIEF
    }

    /// The plastic you want around the insert so it doesn't crack or bulge
    /// when it's melted in: about half the insert's width, at least 1.6 mm.
    pub fn min_wall(&self) -> f64 {
        (self.outside * 0.5).max(1.6)
    }
}

fn unit(v: DVec3) -> DVec3 {
    v.normalize_or_zero()
}

/// Any unit vector square to `d`.
fn across(d: DVec3) -> DVec3 {
    let helper = if d.z.abs() < 0.9 { DVec3::Z } else { DVec3::X };
    unit(d.cross(helper))
}

/// The cutter: a solid of revolution shaped like the hole (lead-in, bore,
/// melt room), starting a little above the face so the cut is clean.
/// `centre` is on the face and `into` points into the material.
pub fn cutter(centre: Point, into: Point, hole: f64, depth: f64) -> Result<Body, &'static str> {
    if !(hole > 0.5 && depth > 0.5) {
        return Err("The insert hole needs a size and a depth.");
    }
    let c = DVec3::from_array(centre);
    let d = unit(DVec3::from_array(into));
    if d == DVec3::ZERO {
        return Err("The face has no direction.");
    }
    let e = across(d);
    let lift = 0.5;
    let r = hole / 2.;
    let lead = LEAD_IN.min(depth / 4.);
    // (radius, depth) corners of half the hole's cross-section, going round.
    let corners = [
        (0., -lift),
        (r + lead + lift, -lift),
        (r, lead),
        (r, depth),
        (0., depth),
    ];
    let points: Vec<Point> = corners
        .iter()
        .map(|&(radius, t)| (c + e * radius + d * t).to_array())
        .collect();
    let curves = (0..points.len())
        .map(|i| Curve::Line {
            a: points[i],
            b: points[(i + 1) % points.len()],
        })
        .collect();
    let profile = Profile {
        curves,
        normal: d.cross(e).normalize().to_array(),
    };
    Body::from_profile_solid(ProfileSolid::Revolve {
        profile,
        axis_start: (c - d * lift).to_array(),
        axis_end: (c + d * depth).to_array(),
        degrees: 360.,
    })
}

/// The feature that cuts an insert hole into a body.
pub fn feature(centre: Point, into: Point, hole: f64, depth: f64) -> Result<Feature, &'static str> {
    Ok(Feature::Boolean {
        op: BooleanOp::Subtract,
        body: Box::new(cutter(centre, into, hole, depth)?),
    })
}

/// How much plastic there is around a planned insert hole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Check {
    /// Thinnest wall between the hole and the outside, mm.
    pub wall: f64,
    /// How deep the hole can go before it comes out the other side, mm.
    pub room: f64,
}

/// Nearest hit of a ray on the mesh, or infinity.
fn cast(vertices: &[Point], triangles: &[[usize; 3]], from: DVec3, dir: DVec3) -> f64 {
    let mut best = f64::INFINITY;
    for tri in triangles {
        let [a, b, c] = tri.map(|i| DVec3::from_array(vertices[i]));
        let (e1, e2) = (b - a, c - a);
        let p = dir.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-12 {
            continue;
        }
        let s = from - a;
        let u = s.dot(p) / det;
        if !(-1e-9..=1. + 1e-9).contains(&u) {
            continue;
        }
        let q = s.cross(e1);
        let v = dir.dot(q) / det;
        if v < -1e-9 || u + v > 1. + 1e-9 {
            continue;
        }
        let t = e2.dot(q) / det;
        if t > 1e-6 && t < best {
            best = t;
        }
    }
    best
}

/// Measure the plastic around a hole `hole` wide and `depth` deep at `centre`,
/// going `into` the body whose surface is `mesh` (the body before the cut).
pub fn check(mesh: &Mesh, centre: Point, into: Point, hole: f64, depth: f64) -> Check {
    check_surface(&mesh.vertices, &mesh.triangles, centre, into, hole, depth)
}

/// Measure an already checked indexed surface without copying the raw mesh.
pub fn check_surface(vertices: &[Point], triangles: &[[usize; 3]], centre: Point, into: Point, hole: f64, depth: f64) -> Check {
    let c = DVec3::from_array(centre);
    let d = unit(DVec3::from_array(into));
    let e = across(d);
    let f = d.cross(e);
    let mut wall = f64::INFINITY;
    for t in [0.4, depth / 2., (depth - 0.2).max(0.4)] {
        let from = c + d * t;
        for k in 0..32 {
            let angle = k as f64 / 32. * std::f64::consts::TAU;
            let dir = e * angle.cos() + f * angle.sin();
            wall = wall.min(cast(vertices, triangles, from, dir) - hole / 2.);
        }
    }
    let room = cast(vertices, triangles, c + d * 0.01, d) + 0.01;
    Check { wall, room }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Tessellator;
    use cad_occt::OcctKernel;

    #[test]
    fn sizes_are_sensible() {
        for i in INSERTS {
            assert!(i.hole > i.screw && i.hole < i.outside, "{}", i.name);
            assert!(i.min_wall() >= 1.6);
        }
        assert_eq!(INSERTS[DEFAULT].name, "M3 × 5.7");
    }

    #[test]
    fn the_hole_is_the_insert_size_with_room_below() {
        let kernel = OcctKernel::default();
        let block = Body::extrude_rectangle([0.; 3], 20., 20., 15.).unwrap().drawn();
        let insert = INSERTS[DEFAULT];
        let cut = block
            .with_feature(feature([10., 10., 15.], [0., 0., -1.], insert.hole, insert.depth()).unwrap())
            .unwrap();
        let volume = |b: &Body| kernel.evaluate(b).as_ref().as_ref().unwrap().facts.volume;
        let removed = volume(&block) - volume(&cut);
        let r = insert.hole / 2.;
        let bore = std::f64::consts::PI * r * r * insert.depth();
        // The bore plus a little for the lead-in.
        assert!(removed > bore * 0.98 && removed < bore * 1.15, "{removed} vs {bore}");
    }

    #[test]
    fn the_check_finds_thin_walls_and_shallow_bodies() {
        let kernel = OcctKernel::default();
        let block = Body::extrude_rectangle([0.; 3], 20., 20., 15.).unwrap();
        let mesh = kernel.shared_mesh(&block);
        let i = INSERTS[DEFAULT];
        // In the middle of the top: 10 mm to each side.
        let middle = check(&mesh, [10., 10., 15.], [0., 0., -1.], i.hole, i.depth());
        assert!((middle.wall - (10. - i.hole / 2.)).abs() < 0.05, "{middle:?}");
        assert!((middle.room - 15.).abs() < 0.05);
        // 3 mm from the edge: under 1 mm of plastic.
        let edge = check(&mesh, [3., 10., 15.], [0., 0., -1.], i.hole, i.depth());
        assert!(edge.wall < i.min_wall(), "{edge:?}");
    }
}
