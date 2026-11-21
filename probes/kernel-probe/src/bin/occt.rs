use kernel_probe::{Fixture, Kernel, Observation};
use opencascade::primitives::Shape;
use opencascade_sys as sys;

#[cxx::bridge]
mod ffi {
    struct Facts {
        valid: bool,
        mesh_closed: bool,
        version: u32,
        faces: u32,
        planes: u32,
        cylinders: u32,
        samples: u32,
        error: f64,
        raw_edges: u32,
        lines: u32,
        circles: u32,
        other: u32,
    }
    unsafe extern "C++" {
        include!("query.hpp");
        type TopoDS_Shape = opencascade_sys::topo_ds::TopoDS_Shape;
        fn probe_cut(stock: &TopoDS_Shape, tool: &TopoDS_Shape) -> Result<UniquePtr<TopoDS_Shape>>;
        fn probe_inspect(s: &TopoDS_Shape, x: f64, y: f64) -> Result<Facts>;
    }
}
type Handle = cxx::UniquePtr<sys::topo_ds::TopoDS_Shape>;
fn raw(shape: Shape) -> Result<Handle, String> {
    // The high-level crate owns a private shape handle. Use lossless binary BREP
    // interchange to acquire the sys handle without depending on its memory layout.
    let file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    shape
        .write_brep_bin(file.path())
        .map_err(|e| format!("{e:?}"))?;
    let raw = sys::bin_tools::read(file.path().to_string_lossy().into_owned());
    if raw.is_null() {
        Err("could not load BREP".into())
    } else {
        Ok(raw)
    }
}
struct Occt;
impl Kernel for Occt {
    type Solid = Handle;
    fn stock() -> Result<Handle, String> {
        raw(Shape::box_with_dimensions(20., 10., 8.))
    }
    fn cut(stock: &Handle, f: Fixture) -> Result<Option<Handle>, String> {
        let tool = raw(Shape::cylinder(
            glam::DVec3::new(f.x, f.y, f.z),
            2.,
            glam::DVec3::Z,
            f.length,
        ))?;
        match ffi::probe_cut(stock, &tool) {
            Ok(result) if !result.is_null() => Ok(Some(result)),
            Ok(_) => Ok(None),
            Err(e) => {
                eprintln!("OCCT Boolean exception: {e}");
                Ok(None)
            }
        }
    }
    fn stock_volume(stock: &Handle) -> Result<f64, String> {
        let mut props = sys::g_prop::GProps_new();
        sys::b_rep_g_prop::BRepGProp::VolumeProperties(stock, props.pin_mut(), true, true, false);
        Ok(props.Mass())
    }
    fn observe(s: &Handle, f: Fixture) -> Result<Observation, String> {
        let a = ffi::probe_inspect(s, f.x, f.y).map_err(|e| e.to_string())?;
        eprintln!("OCCT version hex={:06x}", a.version);
        Ok(Observation {
            valid: a.valid,
            faces: a.faces as usize,
            planes: a.planes as usize,
            cylinders: a.cylinders as usize,
            samples: a.samples as usize,
            max_radius_error: a.error,
            raw_edges: a.raw_edges as usize,
            lines: a.lines as usize,
            circles: a.circles as usize,
            other_edges: a.other as usize,
            volume: Self::stock_volume(s)?,
            coarse_volume: None,
            closed_mesh: a.mesh_closed,
        })
    }
}
fn main() -> std::process::ExitCode {
    kernel_probe::run::<Occt>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tangent_contact_and_positive_wall_thickness() {
        let stock = Occt::stock().unwrap();
        for (x, manifold) in [(2.0, false), (2.01, true)] {
            let fixture = Fixture {
                x,
                ..kernel_probe::CENTER
            };
            let cut = Occt::cut(&stock, fixture).unwrap().unwrap();
            let result = Occt::observe(&cut, fixture).unwrap();
            assert!(result.valid);
            assert!((result.volume - kernel_probe::EXPECTED).abs() <= 1e-6);
            assert_eq!(result.closed_mesh, manifold, "cutter centre x={x}");
        }
    }
}
