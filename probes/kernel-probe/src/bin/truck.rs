use kernel_probe::{Fixture, Kernel, Observation};
use std::collections::HashSet;
// Explicit import wins over the glob below, which also exports a one-argument `Result`.
use std::result::Result;
use truck_meshalgo::{analyzers::*, filters::*, tessellation::*};
use truck_modeling::*;

struct Truck;
fn mesh(solid: &Solid, tol: f64) -> Result<(f64, bool), String> {
    let tess = solid
        .triangulation(tol)
        .collect_option()
        .ok_or("unmeshed face")?;
    let volume = tess.volume();
    let mut poly = tess.to_polygon();
    poly.put_together_same_attrs(1e-8);
    Ok((volume, poly.shell_condition() == ShellCondition::Closed))
}
impl Kernel for Truck {
    type Solid = Solid;
    fn stock() -> Result<Solid, String> {
        let v = builder::vertex(Point3::origin());
        let e = builder::tsweep(&v, Vector3::unit_x() * 20.);
        let f = builder::tsweep(&e, Vector3::unit_y() * 10.);
        Ok(builder::tsweep(&f, Vector3::unit_z() * 8.))
    }
    fn cut(stock: &Solid, f: Fixture) -> Result<Option<Solid>, String> {
        let start = builder::vertex(Point3::new(f.x + 2., f.y, f.z));
        let rim = builder::rsweep(
            &start,
            Point3::new(f.x, f.y, f.z),
            Vector3::unit_z(),
            Rad(std::f64::consts::TAU),
        );
        let disk = builder::try_attach_plane(&[rim]).map_err(|e| format!("{e:?}"))?;
        let mut tool = builder::tsweep(&disk, Vector3::unit_z() * f.length);
        tool.not();
        Ok(truck_shapeops::and(stock, &tool, 0.001))
    }
    fn stock_volume(stock: &Solid) -> Result<f64, String> {
        Ok(mesh(stock, 0.001)?.0)
    }
    fn observe(solid: &Solid, f: Fixture) -> Result<Observation, String> {
        let (coarse, coarse_closed) = mesh(solid, 0.001)?;
        let (fine, fine_closed) = mesh(solid, 0.0001)?;
        let mut o = Observation {
            volume: fine,
            coarse_volume: Some(coarse),
            closed_mesh: coarse_closed && fine_closed,
            valid: solid.boundaries().len() == 1
                && solid.boundaries()[0].shell_condition() == ShellCondition::Closed,
            ..Default::default()
        };
        for face in solid.face_iter() {
            o.faces += 1;
            let surface = face.surface();
            if matches!(surface, Surface::Plane(_)) {
                o.planes += 1;
                continue;
            }
            // Truck 0.6 exposes NURBS/revolution surface variants but no Cylinder tag.
            // Still sample bounded surfaces to report independent geometric evidence.
            let ranges = match &surface {
                Surface::NurbsSurface(s) => s.range_tuple(),
                Surface::BSplineSurface(s) => s.range_tuple(),
                Surface::RevolutedCurve(s) => s.range_tuple(),
                Surface::Plane(_) => unreachable!(),
            };
            let ((u0, u1), (v0, v1)) = ranges;
            for i in 0..9 {
                for j in 0..9 {
                    let p = surface.subs(
                        u0 + (u1 - u0) * f64::from(i) / 8.,
                        v0 + (v1 - v0) * f64::from(j) / 8.,
                    );
                    let error = ((p.x - f.x).hypot(p.y - f.y) - 2.).abs();
                    o.max_radius_error = if error.is_finite() {
                        o.max_radius_error.max(error)
                    } else {
                        f64::INFINITY
                    };
                    o.samples += 1;
                }
            }
        }
        let mut ids = HashSet::new();
        for edge in solid.edge_iter() {
            if !ids.insert(edge.id()) {
                continue;
            }
            o.raw_edges += 1;
            match edge.curve() {
                Curve::Line(_) => o.lines += 1,
                _ => o.other_edges += 1,
            }
        }
        Ok(o)
    }
}
fn main() -> std::process::ExitCode {
    kernel_probe::run::<Truck>()
}
