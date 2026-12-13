//! Enclosure toolkit: the everyday parts of a printed box, as features to add to
//! a body.
//!
//! - **Screw bosses**: for self-tapping screws, heat-set inserts or through-bolts,
//!   on a face, at its centre or in its four corners.
//! - **Lid holes**: clearance holes in the lid, right above the bosses.
//! - **Lid lip**: a rim under the lid that drops inside the box opening.
//! - **Vents**: a row of rounded slots through a wall.
//! - **Mounting slot**: a single rounded slot at a chosen spot on a face.
//! - **Snap-fit clip**: a cantilever hook that stands off a wall and catches a lid.
//! - **Cut-outs**: a USB-C cable opening, a round cable hole or a rectangle.
//!
//! Sizes that depend on the printer (clearance holes, the lip's gap) come from
//! the print profile's [`Allowance`]. Every function returns features; the caller
//! adds them to a body in one undo step.
use crate::Allowance;
use cad_model::{Body, BooleanOp, Curve, FaceId, Feature, Mesh, Point, Profile};
use glam::DVec3;

/// A flat face: its middle, outward normal, two in-plane directions and how far
/// it reaches along them. `u` and `v` follow the world axes where they can, so
/// "left" and "up" mean what you'd expect on a box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FacePlane {
    pub centre: Point,
    pub normal: Point,
    pub u: Point,
    pub v: Point,
    /// Half the face's size along `u` and `v` (mm).
    pub half: [f64; 2],
}

impl FacePlane {
    /// Face `face` of `mesh`, whose outward normal is `normal` (from the kernel).
    pub fn of(mesh: &Mesh, face: FaceId, normal: Point) -> Option<Self> {
        let n = DVec3::from_array(normal).try_normalize()?;
        // The first world axis that isn't the normal's main direction, made flat.
        let main = n.abs().max_element();
        let pick = [DVec3::X, DVec3::Y, DVec3::Z]
            .into_iter()
            .find(|axis| axis.dot(n).abs() < main - 1e-9 || axis.dot(n).abs() < 0.5)?;
        let u = (pick - n * pick.dot(n)).normalize();
        let v = n.cross(u);
        let points: Vec<DVec3> = mesh
            .triangles
            .iter()
            .zip(&mesh.triangle_faces)
            .filter(|(_, f)| **f == face)
            .flat_map(|(t, _)| t.map(|i| DVec3::from_array(mesh.vertices[i])))
            .collect();
        let first = *points.first()?;
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &points {
            for (i, axis) in [u, v].into_iter().enumerate() {
                let along = (*p - first).dot(axis);
                lo[i] = lo[i].min(along);
                hi[i] = hi[i].max(along);
            }
        }
        let middle = first + u * (lo[0] + hi[0]) / 2. + v * (lo[1] + hi[1]) / 2.;
        Some(Self {
            centre: middle.to_array(),
            normal: n.to_array(),
            u: u.to_array(),
            v: v.to_array(),
            half: [(hi[0] - lo[0]) / 2., (hi[1] - lo[1]) / 2.],
        })
    }

    /// The point `[a, b]` mm from the middle, along `u` and `v`.
    pub fn at(&self, [a, b]: [f64; 2]) -> Point {
        let (c, u, v) = (vec(self.centre), vec(self.u), vec(self.v));
        (c + u * a + v * b).to_array()
    }

    /// The four corners, `inset` mm in from each edge.
    pub fn corners(&self, inset: f64) -> Vec<[f64; 2]> {
        let [a, b] = [self.half[0] - inset, self.half[1] - inset];
        vec![[-a, -b], [a, -b], [a, b], [-a, b]]
    }
}

fn vec(p: Point) -> DVec3 {
    DVec3::from_array(p)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screw {
    M2,
    M2_5,
    M3,
    M4,
    M5,
}

impl Screw {
    pub const ALL: [Screw; 5] = [Screw::M2, Screw::M2_5, Screw::M3, Screw::M4, Screw::M5];

    pub fn diameter(self) -> f64 {
        match self {
            Screw::M2 => 2.,
            Screw::M2_5 => 2.5,
            Screw::M3 => 3.,
            Screw::M4 => 4.,
            Screw::M5 => 5.,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Screw::M2 => "M2",
            Screw::M2_5 => "M2.5",
            Screw::M3 => "M3",
            Screw::M4 => "M4",
            Screw::M5 => "M5",
        }
    }

    /// A hole the screw passes through freely: its size plus the profile's room.
    pub fn clearance_hole(self, allowance: Allowance) -> f64 {
        round(self.diameter() + 2. * allowance.tight_below + 0.2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fastening {
    /// The screw cuts its own thread in the plastic.
    SelfTap,
    /// A brass insert melted in with a soldering iron (CNC Kitchen-style sizes).
    HeatSetInsert,
    /// The screw passes through and a nut holds it (or it's a spacer).
    Through,
}

impl Fastening {
    pub const ALL: [Fastening; 3] = [
        Fastening::SelfTap,
        Fastening::HeatSetInsert,
        Fastening::Through,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Fastening::SelfTap => "Self-tapping",
            Fastening::HeatSetInsert => "Heat-set insert",
            Fastening::Through => "Through",
        }
    }
}

/// A screw boss: a post with a hole in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Boss {
    pub screw: Screw,
    pub fastening: Fastening,
    /// From the face to the top of the post (mm).
    pub height: f64,
}

impl Boss {
    /// The hole: diameter and depth from the top (mm). Through holes go all the way.
    pub fn hole(&self, allowance: Allowance) -> (f64, f64) {
        let d = self.screw.diameter();
        match self.fastening {
            // Rule of thumb for printed plastic: about 80% of the screw size.
            Fastening::SelfTap => (
                match self.screw {
                    Screw::M2 => 1.6,
                    Screw::M2_5 => 2.0,
                    Screw::M3 => 2.5,
                    Screw::M4 => 3.3,
                    Screw::M5 => 4.2,
                },
                (3. * d).min(self.height),
            ),
            // Insert hole and length, plus 1 mm below for the plastic it pushes down.
            Fastening::HeatSetInsert => {
                let (hole, length): (f64, f64) = match self.screw {
                    Screw::M2 => (3.2, 4.0),
                    Screw::M2_5 => (3.6, 4.6),
                    Screw::M3 => (4.0, 5.7),
                    Screw::M4 => (5.6, 8.1),
                    Screw::M5 => (6.4, 9.5),
                };
                (hole, (length + 1.).min(self.height))
            }
            Fastening::Through => (self.screw.clearance_hole(allowance), self.height),
        }
    }

    /// The post's outside diameter: at least 2.2 × the screw, and 1.6 mm of wall
    /// round the hole.
    pub fn outside(&self, allowance: Allowance) -> f64 {
        let (hole, _) = self.hole(allowance);
        let size = (2.2 * self.screw.diameter()).max(hole + 3.2);
        (size * 2.).ceil() / 2.
    }
}

/// Bosses standing on `face` at each of `spots` (mm from its middle).
pub fn bosses(
    face: &FacePlane,
    spots: &[[f64; 2]],
    boss: &Boss,
    allowance: Allowance,
) -> Result<Vec<Feature>, String> {
    if !above(boss.height, 0.5) {
        return Err("A boss needs to be taller than 0.5 mm".into());
    }
    let (hole, depth) = boss.hole(allowance);
    let radius = boss.outside(allowance) / 2.;
    let n = vec(face.normal);
    let mut features = Vec::new();
    for &spot in spots {
        let base = vec(face.at(spot));
        // Start half a millimetre inside the face so the post fuses with it.
        let post = prism(&circle(base - n * 0.5, n, radius), n, boss.height + 0.5)?;
        features.push(union(post));
        let top = base + n * boss.height;
        let reach = if boss.fastening == Fastening::Through {
            // All the way through the face below, too.
            boss.height + 20.
        } else {
            depth
        };
        let bore = prism(&circle(top + n * 1., -n, hole / 2.), -n, reach + 1.)?;
        features.push(subtract(bore));
    }
    Ok(features)
}

/// Clearance holes through a lid, along `direction`, at each world point.
pub fn lid_holes(
    points: &[Point],
    direction: Point,
    screw: Screw,
    allowance: Allowance,
) -> Result<Vec<Feature>, String> {
    let n = vec(direction)
        .try_normalize()
        .ok_or("The holes need a direction")?;
    let radius = screw.clearance_hole(allowance) / 2.;
    points
        .iter()
        .map(|p| prism(&circle(vec(*p) - n * 100., n, radius), n, 200.).map(subtract))
        .collect()
}

/// Gap between the lid's lip and the box wall: halfway between tight and loose.
pub fn lip_gap(allowance: Allowance) -> f64 {
    round((allowance.tight_below + allowance.loose_above) / 2.)
}

/// A rim under `lid` that drops into the opening of `base`, a box shelled open
/// at the top. `width` is the rim's wall, `depth` how far it reaches below the
/// box's top edge (mm). It hangs from the lid's underside, which sits on or above
/// that edge (ribs and the like may hang lower; they don't count).
pub fn lip(
    base: &Body,
    lid: &Body,
    width: f64,
    depth: f64,
    allowance: Allowance,
) -> Result<Feature, String> {
    let wall = base
        .features()
        .iter()
        .find_map(|f| match f {
            Feature::Shell {
                normal, thickness, ..
            } if normal[2] > 0.99 => Some(*thickness),
            _ => None,
        })
        .ok_or("The lip needs a box that's hollowed out with its top face open (Shell)")?;
    // The box's own block, not its full recipe: cutting tools (a slot through a
    // wall, say) poke out past the walls and would make the opening look bigger.
    let low = base.origin();
    let size = base.size();
    let high = [0, 1, 2].map(|i| low[i] + size[i]);
    let gap = lip_gap(allowance);
    let lid_low = lid.origin();
    let outer = [
        low[0] + wall + gap,
        low[1] + wall + gap,
        high[0] - wall - gap,
        high[1] - wall - gap,
    ];
    let inner = [
        outer[0] + width,
        outer[1] + width,
        outer[2] - width,
        outer[3] - width,
    ];
    if inner[2] <= inner[0] || inner[3] <= inner[1] {
        return Err("The box opening is too small for a lip that wide".into());
    }
    let rim = high[2];
    let underside = lid_low[2].max(rim);
    // Half a millimetre into the lid, so the two fuse.
    let top = underside + 0.5;
    let bottom = rim - depth;
    let block = |r: [f64; 4], z0: f64, z1: f64| {
        Body::extrude_rectangle([r[0], r[1], z0], r[2] - r[0], r[3] - r[1], z1 - z0)
            .map_err(str::to_owned)
    };
    let ring = block(outer, bottom, top)?
        .with_feature(subtract(block(inner, bottom - 1., top + 1.)?))
        .map_err(str::to_owned)?;
    Ok(union(ring))
}

/// Where a printed PLA beam starts to risk cracking: bending strain, in percent.
pub const PLA_STRAIN_LIMIT_PCT: f64 = 4.;

/// A cantilever snap hook: a beam `length` × `thickness` × `width` standing off
/// the face, with a hook of overhang `hook` (mm) across its tip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapFit {
    pub length: f64,
    pub thickness: f64,
    pub width: f64,
    pub hook: f64,
}

impl Default for SnapFit {
    fn default() -> Self {
        Self {
            length: 8.,
            thickness: 1.2,
            width: 5.,
            hook: 0.8,
        }
    }
}

impl SnapFit {
    /// Estimated bending strain (%) when the tip is pushed back by the hook's
    /// overhang.
    pub fn strain_percent(&self) -> f64 {
        snap_strain_percent(self.length, self.thickness, self.hook)
    }

    /// True when the strain is above what printed PLA takes.
    pub fn too_strained(&self) -> bool {
        self.strain_percent() > PLA_STRAIN_LIMIT_PCT
    }
}

/// Bending strain (%) of a rectangular cantilever deflected by `deflection`
/// at its tip: ε = 1.5 · t · h / L².
pub fn snap_strain_percent(length: f64, thickness: f64, deflection: f64) -> f64 {
    150. * thickness * deflection / (length * length)
}

/// A snap hook standing off `face` at `at` (mm from its middle). The beam's
/// thickness runs along `u`, its width along `v`, and the hook points along `+u`.
/// The hook block is as long (along the normal) as the beam is thick.
pub fn snap_fit(face: &FacePlane, at: [f64; 2], snap: &SnapFit) -> Result<Vec<Feature>, String> {
    let SnapFit {
        length: l,
        thickness: t,
        width: w,
        hook: h,
    } = *snap;
    if !above(l, 2. * t) || !above(t, 0.4) || !above(w, 1.) || !above(h, 0.1) {
        return Err("A clip needs a beam longer than twice its thickness (at least 0.4 mm), 1 mm wide, with a hook over 0.1 mm".into());
    }
    let (n, u, v) = (vec(face.normal), vec(face.u), vec(face.v));
    let base = vec(face.at(at));
    // Start half a millimetre inside the face so the beam fuses with it.
    let beam_outline = rounded_rectangle(base - n * 0.5, u, v, [t, w], 0., n);
    let beam = prism(&beam_outline, n, l + 0.5)?;
    // The hook sits at the tip, overlapping the beam by 0.2 mm so they fuse.
    let reach = h + 0.2;
    let centre = base + u * (t / 2. - 0.2 + reach / 2.) + n * (l - t / 2.) - v * (w / 2.);
    let hook_outline = rounded_rectangle(centre, u, n, [reach, t], 0., v);
    let hook = prism(&hook_outline, v, w)?;
    Ok(vec![union(beam), union(hook)])
}

/// A row of rounded slots through a wall, across its middle.
pub fn vents(
    face: &FacePlane,
    count: usize,
    width: f64,
    length: f64,
    depth: f64,
) -> Result<Vec<Feature>, String> {
    if count == 0 || !above(width, 0.2) || !above(length, width - 1e-9) {
        return Err("Vents need at least one slot, wider than 0.2 mm and longer than wide".into());
    }
    // As much solid between slots as each slot is wide.
    let pitch = 2. * width;
    let span = pitch * (count - 1) as f64 + width;
    if span > 2. * face.half[0] - 2. || length > 2. * face.half[1] - 2. {
        return Err(format!(
            "{count} slots need {span:.1} × {length:.1} mm; the face is {:.1} × {:.1} mm",
            2. * face.half[0],
            2. * face.half[1]
        ));
    }
    (0..count)
        .map(|k| {
            let a = -span / 2. + width / 2. + pitch * k as f64;
            cut(face, [a, 0.], [width, length], width / 2., depth)
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotDirection {
    Horizontal,
    Vertical,
}

/// A rounded mounting slot, centred at `at` mm from the face's middle.
pub fn mounting_slot(
    face: &FacePlane,
    at: [f64; 2],
    width: f64,
    length: f64,
    direction: SlotDirection,
    depth: f64,
) -> Result<Feature, String> {
    if !above(width, 0.2) || !above(length, width) || !length.is_finite() {
        return Err("The slot needs a width over 0.2 mm and a length greater than its width".into());
    }
    let size = match direction {
        SlotDirection::Horizontal => [length, width],
        SlotDirection::Vertical => [width, length],
    };
    if (0..2).any(|i| !at[i].is_finite() || at[i].abs() + size[i] / 2. > face.half[i]) {
        return Err("Move the slot or make it smaller so it fits on the face".into());
    }
    cut(face, at, size, width / 2., depth)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cutout {
    /// Room for a USB-C cable's plug, not just the socket: 12.5 × 7 mm.
    UsbC,
    Round {
        diameter: f64,
    },
    Rectangle {
        width: f64,
        height: f64,
    },
}

impl Cutout {
    /// Width along `u`, height along `v`, corner radius (mm).
    pub fn size(self) -> (f64, f64, f64) {
        match self {
            Cutout::UsbC => (12.5, 7., 2.),
            Cutout::Round { diameter } => (diameter, diameter, diameter / 2.),
            Cutout::Rectangle { width, height } => (width, height, 0.),
        }
    }
}

/// An opening through a wall, `at` mm from the face's middle.
pub fn cutout(
    face: &FacePlane,
    at: [f64; 2],
    shape: Cutout,
    depth: f64,
) -> Result<Feature, String> {
    let (w, h, r) = shape.size();
    if !(above(w, 0.2) && above(h, 0.2)) {
        return Err("The opening needs a size".into());
    }
    cut(face, at, [w, h], r, depth)
}

/// A standard connector opening, sized for the socket itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    UsbC,
    MicroUsb,
    UsbA,
    BarrelJack,
    Audio35,
}

impl Port {
    pub const ALL: [Port; 5] = [
        Port::UsbC,
        Port::MicroUsb,
        Port::UsbA,
        Port::BarrelJack,
        Port::Audio35,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Port::UsbC => "USB-C",
            Port::MicroUsb => "Micro-USB",
            Port::UsbA => "USB-A",
            Port::BarrelJack => "DC barrel jack",
            Port::Audio35 => "3.5 mm audio",
        }
    }

    /// Plug size (width, height, corner radius) in mm, before clearance.
    pub fn table(self) -> (f64, f64, f64) {
        match self {
            Port::UsbC => (8.94, 3.26, 3.26 / 2.),
            Port::MicroUsb => (7.5, 2.5, 0.5),
            Port::UsbA => (12.5, 5.12, 0.),
            Port::BarrelJack => (8., 8., 4.),
            Port::Audio35 => (6., 6., 3.),
        }
    }
}

/// Width (along u), height (along v) and corner radius of a port's opening:
/// the table size plus `clearance` on every side, turned 90 degrees if `rotated`.
pub fn port_outline(port: Port, clearance: f64, rotated: bool) -> (f64, f64, f64) {
    let (w, h, r) = port.table();
    let (w, h, r) = (w + 2. * clearance, h + 2. * clearance, r + clearance);
    if rotated {
        (h, w, r)
    } else {
        (w, h, r)
    }
}

/// A connector opening through a wall, `at` mm from the face's middle.
pub fn port_cutout(
    face: &FacePlane,
    at: [f64; 2],
    port: Port,
    clearance: f64,
    rotated: bool,
    depth: f64,
) -> Result<Feature, String> {
    if !clearance.is_finite() || !(0. ..=5.).contains(&clearance) {
        return Err("Clearance should be between 0 and 5 mm".into());
    }
    let (w, h, r) = port_outline(port, clearance, rotated);
    cut(face, at, [w, h], r, depth)
}

/// A rounded-rectangle hole `size` (along u, v) going `depth` mm into the face.
fn cut(
    face: &FacePlane,
    at: [f64; 2],
    size: [f64; 2],
    radius: f64,
    depth: f64,
) -> Result<Feature, String> {
    if !above(depth, 0.) {
        return Err("The cut needs a depth".into());
    }
    let n = vec(face.normal);
    // From just outside the face, inward.
    let start = vec(face.at(at)) + n * 0.5;
    let outline = rounded_rectangle(start, vec(face.u), vec(face.v), size, radius, -n);
    prism(&outline, -n, depth + 0.5).map(subtract)
}

/// A rectangle `size` centred on `centre` in the plane of `u` and `v`, corners
/// rounded by `radius`, running counter-clockwise about `normal`.
fn rounded_rectangle(
    centre: DVec3,
    u: DVec3,
    v: DVec3,
    size: [f64; 2],
    radius: f64,
    normal: DVec3,
) -> Vec<Curve> {
    let (hu, hv) = (size[0] / 2., size[1] / 2.);
    let r = radius.clamp(0., hu.min(hv));
    // Counter-clockwise about `normal`: swap v if u × v points the other way.
    let v = if u.cross(v).dot(normal) > 0. { v } else { -v };
    let p = |a: f64, b: f64| (centre + u * a + v * b).to_array();
    if r < 1e-9 {
        let corners = [p(-hu, -hv), p(hu, -hv), p(hu, hv), p(-hu, hv)];
        return (0..4)
            .map(|i| Curve::Line {
                a: corners[i],
                b: corners[(i + 1) % 4],
            })
            .collect();
    }
    let (a, b) = (hu - r, hv - r);
    let n = normal.to_array();
    let mut curves = Vec::new();
    let arc = |cu: f64, cv: f64, from: [f64; 2], to: [f64; 2]| Curve::Arc {
        centre: p(cu, cv),
        normal: n,
        start: p(from[0], from[1]),
        end: p(to[0], to[1]),
    };
    let line = |from: [f64; 2], to: [f64; 2]| Curve::Line {
        a: p(from[0], from[1]),
        b: p(to[0], to[1]),
    };
    // Bottom edge, bottom-right corner, right edge, and so on round.
    if a > 1e-9 {
        curves.push(line([-a, -hv], [a, -hv]));
    }
    curves.push(arc(a, -b, [a, -hv], [hu, -b]));
    if b > 1e-9 {
        curves.push(line([hu, -b], [hu, b]));
    }
    curves.push(arc(a, b, [hu, b], [a, hv]));
    if a > 1e-9 {
        curves.push(line([a, hv], [-a, hv]));
    }
    curves.push(arc(-a, b, [-a, hv], [-hu, b]));
    if b > 1e-9 {
        curves.push(line([-hu, b], [-hu, -b]));
    }
    curves.push(arc(-a, -b, [-hu, -b], [-a, -hv]));
    curves
}

fn circle(centre: DVec3, normal: DVec3, radius: f64) -> Vec<Curve> {
    vec![Curve::Circle {
        centre: centre.to_array(),
        normal: normal.to_array(),
        radius,
    }]
}

/// `outline` swept `distance` along `direction`.
fn prism(outline: &[Curve], direction: DVec3, distance: f64) -> Result<Body, String> {
    Body::extrude_profile(
        Profile {
            curves: outline.to_vec(),
            normal: direction.normalize().to_array(),
        },
        distance,
    )
    .map_err(str::to_owned)
}

fn union(body: Body) -> Feature {
    Feature::Boolean {
        op: BooleanOp::Union,
        body: Box::new(body),
    }
}

fn subtract(body: Body) -> Feature {
    Feature::Boolean {
        op: BooleanOp::Subtract,
        body: Box::new(body),
    }
}

/// `v > min`, and false for a size that isn't a number at all.
fn above(v: f64, min: f64) -> bool {
    v > min
}

fn round(v: f64) -> f64 {
    (v * 1000.).round() / 1000.
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, demo, Part};
    use cad_model::{Document, Tessellator};
    use cad_occt::OcctKernel;
    use glam::DQuat;
    use std::f64::consts::PI;

    const PLA: Allowance = Allowance {
        tight_below: 0.10,
        loose_above: 0.40,
    };

    fn volume(kernel: &OcctKernel, body: &Body) -> f64 {
        let evaluated = kernel.evaluate(body);
        let e = evaluated
            .as_ref()
            .as_ref()
            .unwrap_or_else(|e| panic!("{e}"));
        e.facts.volume
    }

    fn with(body: &Body, features: Vec<Feature>) -> Body {
        features
            .into_iter()
            .fold(body.clone(), |b, f| b.with_feature(f).unwrap())
    }

    /// The demo base's inside floor (z = 2) and front wall (y = 0).
    fn floor() -> FacePlane {
        FacePlane {
            centre: [30., 20., 2.],
            normal: [0., 0., 1.],
            u: [1., 0., 0.],
            v: [0., 1., 0.],
            half: [28., 18.],
        }
    }

    #[test]
    fn face_planes_follow_the_world_axes() {
        let kernel = OcctKernel::default();
        let (doc, _) = demo::switch_enclosure();
        let lid = &doc.bodies()[1];
        let evaluated = kernel.evaluate(lid);
        let solid = evaluated.as_ref().as_ref().unwrap();
        // The lid's top face.
        let (index, plane) = solid
            .mesh
            .planes
            .iter()
            .enumerate()
            .find_map(|(i, p)| p.filter(|p| p.normal[2] > 0.99).map(|p| (i, p)))
            .unwrap();
        let face = FacePlane::of(&solid.mesh.mesh, FaceId(index), plane.normal).unwrap();
        assert_eq!((face.u, face.v), ([1., 0., 0.], [0., 1., 0.]));
        assert!((face.half[0] - 30.).abs() < 1e-9 && (face.half[1] - 20.).abs() < 1e-9);
        assert!((face.centre[2] - (demo::LID_BOTTOM + 2.)).abs() < 1e-9);
    }

    #[test]
    fn corner_bosses_add_exactly_their_posts_minus_their_holes() {
        let kernel = OcctKernel::default();
        // A plain 60 × 40 × 25 box, 2 mm walls, open on top.
        let base = &Body::extrude_rectangle([0.; 3], 60., 40., 25.)
            .unwrap()
            .with_feature(Feature::Shell {
                point: [30., 20., 25.],
                normal: [0., 0., 1.],
                thickness: 2.,
            })
            .unwrap();
        let boss = Boss {
            screw: Screw::M3,
            fastening: Fastening::HeatSetInsert,
            height: 10.,
        };
        let (hole, depth) = boss.hole(PLA);
        assert_eq!((hole, depth, boss.outside(PLA)), (4.0, 6.7, 7.5));
        let face = floor();
        let spots = face.corners(boss.outside(PLA) / 2. + 1.);
        let bossed = with(base, bosses(&face, &spots, &boss, PLA).unwrap());
        let r = boss.outside(PLA) / 2.;
        let added = 4. * (PI * r * r * 10. - PI * (hole / 2.).powi(2) * depth);
        let grew = volume(&kernel, &bossed) - volume(&kernel, base);
        assert!((grew - added).abs() / added < 0.005, "{grew} vs {added}");
    }

    #[test]
    fn lid_holes_and_lip_fit_the_box() {
        let kernel = OcctKernel::default();
        let (doc, _) = demo::switch_enclosure();
        let (base, lid) = (&doc.bodies()[0], &doc.bodies()[1]);
        // M3 clearance for PLA: 3.4 mm.
        assert_eq!(Screw::M3.clearance_hole(PLA), 3.4);
        let points = [[6., 6., 27.], [54., 6., 27.]];
        let drilled = with(
            lid,
            lid_holes(&points, [0., 0., -1.], Screw::M3, PLA).unwrap(),
        );
        let lost = volume(&kernel, lid) - volume(&kernel, &drilled);
        let expected = 2. * PI * 1.7 * 1.7 * 2.;
        assert!(
            (lost - expected).abs() / expected < 0.005,
            "{lost} vs {expected}"
        );

        // With a lip the lid still shuts: 0.25 mm to the walls, no collisions.
        assert_eq!(lip_gap(PLA), 0.25);
        let lidded = drilled
            .with_feature(lip(base, &drilled, 1.2, 2., PLA).unwrap())
            .unwrap();
        let parts: Vec<Part> = [base.clone(), lidded]
            .iter()
            .zip(doc.ids())
            .map(|(b, id)| Part::new(id, &kernel.shared_mesh(b)))
            .collect();
        let report = check(&parts);
        // (The demo lid's rib still sits in the boss: that's the demo's mistake.)
        let walls = report.clearance.unwrap();
        assert!(walls.mm <= 0.25 + 1e-6);
        let base_only = Document::from_bodies(vec![
            base.clone(),
            Body::extrude_rectangle([0., 0., demo::LID_BOTTOM], 60., 40., 2.).unwrap(),
        ]);
        let plain_lid = &base_only.bodies()[1];
        let lipped = plain_lid
            .with_feature(lip(base, plain_lid, 1.2, 2., PLA).unwrap())
            .unwrap();
        let pair = [
            Part::new(base_only.id_at(0).unwrap(), &kernel.shared_mesh(base)),
            Part::new(base_only.id_at(1).unwrap(), &kernel.shared_mesh(&lipped)),
        ];
        let shut = check(&pair);
        assert!(shut.collisions.is_empty(), "{:?}", shut.collisions);
        assert!(
            (shut.clearance.unwrap().mm - 0.25).abs() < 0.01,
            "{}",
            shut.clearance.unwrap().mm
        );
        // A plain block has no opening for a lip.
        assert!(lip(plain_lid, base, 1.2, 2., PLA).is_err());
    }

    #[test]
    fn snap_strain_matches_the_beam_formula() {
        // 1.5 · 1.2 · 0.8 / 64 = 2.25 %.
        let snap = SnapFit::default();
        assert!((snap.strain_percent() - 2.25).abs() < 1e-12);
        assert!(!snap.too_strained());
        // Stubby and thick goes past PLA's limit: 1.5 · 2 · 1 / 25 = 12 %.
        assert!((snap_strain_percent(5., 2., 1.) - 12.).abs() < 1e-12);
        assert!(SnapFit {
            length: 5.,
            thickness: 2.,
            hook: 1.,
            ..snap
        }
        .too_strained());
        // Doubling the length quarters the strain.
        assert!((snap_strain_percent(16., 1.2, 0.8) - 0.5625).abs() < 1e-12);
    }

    #[test]
    fn a_snap_hook_adds_its_beam_and_hook_and_reaches_out_by_its_length() {
        let kernel = OcctKernel::default();
        let block = Body::extrude_rectangle([0.; 3], 60., 40., 25.).unwrap();
        let top = FacePlane {
            centre: [30., 20., 25.],
            normal: [0., 0., 1.],
            u: [1., 0., 0.],
            v: [0., 1., 0.],
            half: [30., 20.],
        };
        let snap = SnapFit::default();
        let clipped = with(&block, snap_fit(&top, [5., -3.], &snap).unwrap());
        let added =
            snap.length * snap.thickness * snap.width + snap.hook * snap.thickness * snap.width;
        let grew = volume(&kernel, &clipped) - volume(&kernel, &block);
        assert!((grew - added).abs() / added < 0.005, "{grew} vs {added}");
        let highest = |b: &Body| {
            kernel
                .shared_mesh(b)
                .vertices
                .iter()
                .map(|p| p[2])
                .fold(f64::MIN, f64::max)
        };
        assert!((highest(&clipped) - highest(&block) - snap.length).abs() < 1e-6);
        // A beam that's too short for its thickness is refused.
        assert!(snap_fit(&top, [0., 0.], &SnapFit { length: 2., ..snap }).is_err());
    }

    #[test]
    fn vents_and_a_usb_c_opening_cut_the_wall() {
        let kernel = OcctKernel::default();
        let (doc, _) = demo::switch_enclosure();
        let base = &doc.bodies()[0];
        // Right wall, outside face: x = 60, facing +X; 2 mm thick.
        let right = FacePlane {
            centre: [60., 20., 12.5],
            normal: [1., 0., 0.],
            u: [0., 1., 0.],
            v: [0., 0., 1.],
            half: [20., 12.5],
        };
        let vented = with(base, vents(&right, 5, 2., 12., 2.).unwrap());
        let slot = 2. * 10. + PI * 1. * 1.;
        let lost = volume(&kernel, base) - volume(&kernel, &vented);
        assert!(
            (lost - 5. * slot * 2.).abs() / (5. * slot * 2.) < 0.005,
            "{lost}"
        );
        // Too many to fit.
        assert!(vents(&right, 30, 2., 12., 2.).is_err());

        let opened = base
            .with_feature(cutout(&right, [0., 3.], Cutout::UsbC, 2.).unwrap())
            .unwrap();
        let area = 12.5 * 7. - (4. - PI) * 2. * 2.;
        let lost = volume(&kernel, base) - volume(&kernel, &opened);
        assert!((lost - area * 2.).abs() / (area * 2.) < 0.005, "{lost}");
        let round = base
            .with_feature(cutout(&right, [0., 0.], Cutout::Round { diameter: 6. }, 2.).unwrap())
            .unwrap();
        let lost = volume(&kernel, base) - volume(&kernel, &round);
        assert!(
            (lost - PI * 9. * 2.).abs() / (PI * 9. * 2.) < 0.005,
            "{lost}"
        );
    }

    #[test]
    fn mounting_slot_has_the_requested_size_and_direction_on_flat_and_tilted_faces() {
        let kernel = OcctKernel::default();
        let thickness = 2.;
        let offset = [5., -3.];
        for angle in [0., 0.6] {
            let rotation = DQuat::from_rotation_x(angle);
            let normal = rotation * DVec3::Z;
            let centre = DVec3::new(8., -4., 10.);
            let corners = [[-15., -15.], [15., -15.], [15., 15.], [-15., 15.]]
                .map(|[x, y]| (centre + rotation * DVec3::new(x, y, -thickness)).to_array());
            let outline: [Curve; 4] = std::array::from_fn(|i| Curve::Line {
                a: corners[i],
                b: corners[(i + 1) % 4],
            });
            let panel = prism(&outline, normal, thickness).unwrap();
            let evaluated = kernel.evaluate(&panel);
            let solid = evaluated.as_ref().as_ref().unwrap();
            let (index, plane) = solid
                .mesh
                .planes
                .iter()
                .enumerate()
                .find_map(|(i, p)| {
                    p.filter(|p| vec(p.normal).dot(normal) > 0.99)
                        .map(|p| (i, p))
                })
                .unwrap();
            let face = FacePlane::of(&solid.mesh.mesh, FaceId(index), plane.normal).unwrap();

            for (direction, half) in [
                (SlotDirection::Horizontal, [6., 2.]),
                (SlotDirection::Vertical, [2., 6.]),
            ] {
                let cut = mounting_slot(&face, offset, 4., 12., direction, thickness).unwrap();
                let Feature::Boolean { body: tool, .. } = &cut else {
                    panic!("Expected a slot cutting tool");
                };
                let removed = panel
                    .with_feature(Feature::Boolean {
                        op: BooleanOp::Intersect,
                        body: tool.clone(),
                    })
                    .unwrap();
                let slotted = panel.with_feature(cut).unwrap();
                let lost = volume(&kernel, &panel) - volume(&kernel, &slotted);
                let expected = ((12. - 4.) * 4. + PI * 2_f64.powi(2)) * thickness;
                assert!(
                    (lost - expected).abs() < 0.005 * expected,
                    "{lost} vs {expected}"
                );

                let evaluated = kernel.evaluate(&removed);
                let mesh = &evaluated.as_ref().as_ref().unwrap().mesh.mesh;
                let mut low = DVec3::splat(f64::INFINITY);
                let mut high = DVec3::splat(f64::NEG_INFINITY);
                // Measure the removed material in the panel's own frame.
                for vertex in &mesh.vertices {
                    let local = rotation.inverse() * (vec(*vertex) - centre);
                    low = low.min(local);
                    high = high.max(local);
                }
                let expected_low = DVec3::new(offset[0] - half[0], offset[1] - half[1], -thickness);
                let expected_high = DVec3::new(offset[0] + half[0], offset[1] + half[1], 0.);
                assert!(
                    low.abs_diff_eq(expected_low, 0.02),
                    "{angle} {direction:?}: {low}"
                );
                assert!(
                    high.abs_diff_eq(expected_high, 0.02),
                    "{angle} {direction:?}: {high}"
                );
            }
        }
    }

    #[test]
    fn mounting_slot_rejects_invalid_dimensions_and_offsets() {
        let face = floor();
        let slot = |at, width, length, depth| {
            mounting_slot(&face, at, width, length, SlotDirection::Horizontal, depth)
        };
        assert!(slot([0., 0.], 0., 12., 2.).is_err());
        assert!(slot([0., 0.], 4., 4., 2.).is_err());
        assert!(slot([0., 0.], 4., f64::INFINITY, 2.).is_err());
        assert!(slot([23., 0.], 4., 12., 2.).is_err());
        assert!(slot([0., f64::NAN], 4., 12., 2.).is_err());
        assert!(slot([0., 0.], 4., 12., 0.).is_err());
    }

    #[test]
    fn port_table_and_outline() {
        assert_eq!(port_outline(Port::UsbC, 0.3, false), (9.54, 3.86, 1.93));
        let (w, h, _) = port_outline(Port::UsbA, 0.3, true);
        assert!((w - 5.72).abs() < 1e-9 && (h - 13.1).abs() < 1e-9);
        let (w, h, r) = port_outline(Port::BarrelJack, 0.3, false);
        assert_eq!((w, h, r), (8.6, 8.6, 4.3));
        assert!(Port::ALL.iter().all(|p| p.table().0 > 0.));
    }

    #[test]
    fn usb_c_port_cuts_the_wall_and_undoes() {
        let kernel = OcctKernel::default();
        let (mut doc, _) = demo::switch_enclosure();
        let id = doc.id_at(0).unwrap();
        let base = doc.bodies()[0].clone();
        let right = FacePlane {
            centre: [60., 20., 12.5],
            normal: [1., 0., 0.],
            u: [0., 1., 0.],
            v: [0., 0., 1.],
            half: [20., 12.5],
        };
        let feature = port_cutout(&right, [0., 3.], Port::UsbC, 0.3, false, 2.).unwrap();
        let opened = base.with_feature(feature).unwrap();
        let (w, h) = (8.94 + 0.6, 3.26 + 0.6);
        let area = (w - h) * h + PI * h * h / 4.;
        let lost = volume(&kernel, &base) - volume(&kernel, &opened);
        assert!((lost - area * 2.).abs() / (area * 2.) < 0.005, "{lost}");
        // The hole's rim on the outside face spans the opening's box.
        let mesh = kernel.shared_mesh(&opened);
        let rim: Vec<_> = mesh
            .vertices
            .iter()
            .filter(|p| (p[0] - 60.).abs() < 1e-6 && (p[1] - 20.).abs() < 9. && (p[2] - 12.5).abs() < 9.)
            .collect();
        let span = |i: usize| {
            let lo = rim.iter().map(|p| p[i]).fold(f64::MAX, f64::min);
            let hi = rim.iter().map(|p| p[i]).fold(f64::MIN, f64::max);
            hi - lo
        };
        assert!((span(1) - w).abs() < 0.01, "{}", span(1));
        assert!((span(2) - h).abs() < 0.01, "{}", span(2));
        // Rotated swaps the box.
        let turned = port_outline(Port::UsbC, 0.3, true);
        assert_eq!((turned.0, turned.1), (h, w));
        assert!(port_cutout(&right, [0., 0.], Port::UsbC, -1., false, 2.).is_err());

        // One undo step puts the body back.
        let before = doc.history_depth();
        doc.modify(id, opened).unwrap();
        assert_eq!(doc.history_depth(), before + 1);
        doc.undo();
        assert_eq!(doc.bodies()[0], base);
    }
}
