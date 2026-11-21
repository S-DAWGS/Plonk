//! Run identical fixture dimensions through the installed FreeCAD Open CASCADE bindings.
use std::{
    env,
    path::PathBuf,
    process::{Command, ExitCode},
};

const PROBE: &str = r#"
import FreeCAD, Part
stock = Part.makeBox(20, 10, 8)
tool = Part.makeCylinder(2, 10, FreeCAD.Vector(10, 5, -1))
cut = stock.cut(tool)
print("Open CASCADE", Part.OCC_VERSION)
for name, shape in [("box", stock), ("cylinder", tool), ("cut", cut)]:
    vertices, triangles = shape.tessellate(0.01)
    print(name, "volume", shape.Volume, "solids", len(shape.Solids),
          "faces", [type(f.Surface).__name__ for f in shape.Faces],
          "edges", len(shape.Edges), "mesh", len(vertices), len(triangles))
assert cut.isValid() and len(cut.Solids) == 1
assert any(isinstance(f.Surface, Part.Cylinder) for f in cut.Faces)
assert abs(cut.Volume - (1600 - 32 * __import__("math").pi)) < 1e-9
"#;

fn main() -> ExitCode {
    let resources = env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/Applications/FreeCAD.app/Contents/Resources"));
    match Command::new(resources.join("bin/python"))
        .env("PYTHONPATH", resources.join("lib"))
        .args(["-c", PROBE])
        .status()
    {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) => {
            eprintln!("Open CASCADE probe failed with {status}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("Could not start FreeCAD Python: {error}");
            ExitCode::FAILURE
        }
    }
}
