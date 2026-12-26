//! Export committed solid meshes as a metre-scale, Y-up asset for AR Quick Look.
use crate::scratch::Scratch;
use cad_model::{BodyId, Document, Mesh, Point};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
    process::Command,
    rc::Rc,
};

pub fn export(
    doc: &Document,
    selection: &[BodyId],
    kernel: &dyn cad_plop::Plop,
    path: &Path,
) -> Result<usize, String> {
    let usdzip = Path::new("/usr/bin/usdzip");
    if !cfg!(target_os = "macos") || !usdzip.is_file() {
        return Err("USDZ export requires the macOS usdzip tool.".into());
    }
    let meshes = visible_meshes(doc, selection, kernel)?;
    let placement = Placement::from_meshes(&meshes)?;
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let scratch = Scratch::new(directory).map_err(|error| error.to_string())?;
    let stage =
        File::create(scratch.path().join("model.usda")).map_err(|error| error.to_string())?;
    let mut stage = BufWriter::new(stage);
    write_stage(&mut stage, &meshes, placement)
        .and_then(|()| stage.flush())
        .map_err(|error| error.to_string())?;
    let package = Command::new(usdzip)
        .current_dir(scratch.path())
        .args(["--arkitAsset", "model.usda", "model.usdz"])
        .output()
        .map_err(|error| format!("Could not start usdzip: {error}"))?;
    let generated = scratch.path().join("model.usdz");
    if !package.status.success() || !generated.is_file() {
        let diagnostics = String::from_utf8_lossy(&package.stderr);
        return Err(format!(
            "usdzip could not package the model ({}): {}",
            package.status,
            diagnostics.trim()
        ));
    }
    fs::rename(generated, path).map_err(|error| format!("Could not save the USDZ: {error}"))?;
    Ok(meshes.len())
}

fn visible_meshes(
    doc: &Document,
    selection: &[BodyId],
    kernel: &dyn cad_plop::Plop,
) -> Result<Vec<Rc<Mesh>>, String> {
    let meshes = doc
        .ids()
        .zip(doc.bodies())
        .filter(|(id, _)| {
            doc.is_body_shown(*id) && (selection.is_empty() || selection.contains(id))
        })
        .map(|(id, body)| {
            let mesh = kernel
                .mesh(body)
                .map_err(|error| format!("{}: {error}", doc.body_info(id).name))?;
            match doc.texture(id) {
                Some(_) => doc.print_mesh(id, (*mesh).clone()).map(Rc::new),
                None => Ok(mesh),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if meshes.is_empty() {
        return Err(
            "Select a visible solid or clear the selection to export all visible solids.".into(),
        );
    }
    Ok(meshes)
}

#[derive(Clone, Copy)]
struct Placement {
    centre: [f64; 2],
    floor: f64,
}

impl Placement {
    fn from_meshes(meshes: &[Rc<Mesh>]) -> Result<Self, String> {
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for mesh in meshes {
            if mesh.triangles.is_empty() {
                return Err("A solid has no surface triangles.".into());
            }
            for vertex in &mesh.vertices {
                for i in 0..3 {
                    if !vertex[i].is_finite() {
                        return Err("A solid contains a non-finite mesh vertex.".into());
                    }
                    low[i] = low[i].min(vertex[i]);
                    high[i] = high[i].max(vertex[i]);
                }
            }
        }
        Ok(Self {
            centre: [0, 1].map(|i| low[i] * 0.5 + high[i] * 0.5),
            floor: low[2],
        })
    }

    fn point(self, [x, y, z]: Point) -> Point {
        // A right-handed rotation from CAD's Z-up coordinates to RealityKit's
        // Y-up coordinates. The origin is the centre of the model's footprint.
        [
            (x - self.centre[0]) / 1000.,
            (z - self.floor) / 1000.,
            (self.centre[1] - y) / 1000.,
        ]
    }
}

fn write_stage(mut out: impl Write, meshes: &[Rc<Mesh>], placement: Placement) -> io::Result<()> {
    write!(out, "#usda 1.0\n(\n    defaultPrim = \"Model\"\n    metersPerUnit = 1\n    upAxis = \"Y\"\n)\n\ndef Xform \"Model\"\n{{\n")?;
    for (number, mesh) in meshes.iter().enumerate() {
        writeln!(out, "    def Mesh \"Body_{}\" (\n        prepend apiSchemas = [\"MaterialBindingAPI\"]\n    )\n    {{", number + 1)?;
        writeln!(out, "        uniform token subdivisionScheme = \"none\"")?;
        writeln!(out, "        uniform token orientation = \"rightHanded\"")?;
        writeln!(out, "        rel material:binding = </Model/CADMaterial>")?;
        writeln!(out, "        point3f[] points = [")?;
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for vertex in &mesh.vertices {
            let [x, y, z] = placement.point(*vertex);
            for (i, value) in [x, y, z].into_iter().enumerate() {
                low[i] = low[i].min(value);
                high[i] = high[i].max(value);
            }
            writeln!(out, "            ({x:.10}, {y:.10}, {z:.10}),")?;
        }
        let [lx, ly, lz] = low;
        let [hx, hy, hz] = high;
        writeln!(out, "        ]\n        float3[] extent = [({lx:.10}, {ly:.10}, {lz:.10}), ({hx:.10}, {hy:.10}, {hz:.10})]")?;
        writeln!(out, "        int[] faceVertexCounts = [")?;
        for group in mesh.triangles.chunks(24) {
            write!(out, "            ")?;
            for _ in group {
                write!(out, "3, ")?;
            }
            writeln!(out)?;
        }
        writeln!(out, "        ]\n        int[] faceVertexIndices = [")?;
        for [a, b, c] in &mesh.triangles {
            writeln!(out, "            {a}, {b}, {c},")?;
        }
        writeln!(out, "        ]\n    }}")?;
    }
    write!(
        out,
        r#"    def Material "CADMaterial"
    {{
        token outputs:surface.connect = </Model/CADMaterial/Surface.outputs:surface>
        def Shader "Surface"
        {{
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor = (0.21, 0.48, 0.72)
            float inputs:roughness = 0.46
            token outputs:surface
        }}
    }}
}}
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Body;

    #[test]
    fn metre_scale_and_orientation_survive_selection() {
        let mut doc = Document::from_bodies(vec![
            Body::new([100., -80., 20.], [100., 40., 30.]).unwrap(),
            Body::new([0.; 3], [5.; 3]).unwrap(),
        ]);
        let ids: Vec<_> = doc.ids().collect();
        let mut hidden = doc.body_info(ids[1]);
        hidden.visible = false;
        doc.set_body_info(ids[1], hidden);
        let kernel = crate::test_engine::kernel();
        let meshes = visible_meshes(&doc, &[], &kernel).unwrap();
        assert_eq!(meshes.len(), 1);
        assert!(visible_meshes(&doc, &ids[1..], &kernel).is_err());
        let placement = Placement::from_meshes(&meshes).unwrap();
        assert_eq!(placement.point([100., -80., 20.]), [-0.05, 0., 0.02]);
        assert_eq!(placement.point([200., -40., 50.]), [0.05, 0.03, -0.02]);
        let mut stage = Vec::new();
        write_stage(&mut stage, &meshes, placement).unwrap();
        let stage = String::from_utf8(stage).unwrap();
        assert!(stage.contains("metersPerUnit = 1"));
        assert!(stage.contains("upAxis = \"Y\""));
        assert!(stage.contains("[(\u{2d}0.0500000000, 0.0000000000, -0.0200000000), (0.0500000000, 0.0300000000, 0.0200000000)]"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires Apple's usdzip and usdchecker tools"]
    fn package_passes_arkit_validation() {
        let dir = Scratch::new(&std::env::temp_dir()).unwrap();
        let path = dir.path().join("drilled block.usdz");
        let doc = cad_io::decode(include_str!("../../../examples/drilled-block.cadscene")).unwrap();
        let count = export(&doc, &[], &crate::test_engine::kernel(), &path).unwrap();
        assert_eq!(count, 1);
        let result = Command::new("/usr/bin/usdchecker")
            .args(["--arkit", "--strict"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        if let Some(output) = std::env::var_os("CASCADE_AR_TEST_OUTPUT") {
            let test = Document::from_bodies(vec![Body::new([0.; 3], [100., 40., 30.]).unwrap()]);
            export(&test, &[], &crate::test_engine::kernel(), Path::new(&output)).unwrap();
        }
    }
}
