use cad_occt::OcctKernel;
use std::{env, fs, io, process::ExitCode};
fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let usage = "usage: cad-cli <check|export-obj|normalize> SCENE\n       cad-cli export-stl SCENE OUT.stl\n       cad-cli check-stl FILE.stl";
    if let [cmd, file] = args.as_slice() {
        if cmd == "check-stl" {
            let bytes = fs::read(file).map_err(|e| format!("{}: {e}", file.to_string_lossy()))?;
            let c = cad_io::check_stl(&cad_io::read_stl(&bytes)?);
            println!(
                "{} triangles, bounds ({}, {}, {}) to ({}, {}, {}) mm, closed={} oriented={} volume={:.6} mm³",
                c.triangles, c.low[0], c.low[1], c.low[2], c.high[0], c.high[1], c.high[2],
                c.closed, c.oriented, c.volume
            );
            return if c.closed && c.oriented && c.volume > 0. {
                Ok(())
            } else {
                Err("STL is not a closed, consistently oriented, positive-volume surface".into())
            };
        }
    }
    if let [cmd, path, out] = args.as_slice() {
        if cmd == "export-stl" {
            let doc = cad_io::decode(
                &fs::read_to_string(path)
                    .map_err(|e| format!("{}: {e}", path.to_string_lossy()))?,
            )?;
            let kernel = OcctKernel::default();
            for (index, body) in doc.bodies().iter().enumerate() {
                if let Err(error) = kernel.evaluate(body).as_ref() {
                    return Err(format!("Body {}: {error}", index + 1));
                }
            }
            let mut bytes = Vec::new();
            let count = cad_io::write_stl(&doc, &kernel, &mut bytes).map_err(|e| e.to_string())?;
            fs::write(out, &bytes).map_err(|e| format!("{}: {e}", out.to_string_lossy()))?;
            let t = kernel.tolerance();
            println!(
                "Wrote {count} triangles to {} (mesh tolerance {} mm, {} rad)",
                out.to_string_lossy(),
                t.linear,
                t.angular
            );
            return Ok(());
        }
    }
    let [cmd, path] = args.as_slice() else {
        return Err(usage.into());
    };
    let doc = cad_io::decode(
        &fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.to_string_lossy()))?,
    )?;
    let out = io::stdout().lock();
    let kernel = OcctKernel::default();
    match cmd.to_str() {
        Some("check") => {
            println!("{} bodies", doc.bodies().len());
            for (index, body) in doc.bodies().iter().enumerate() {
                match kernel.evaluate(body).as_ref() {
                    Err(error) => return Err(format!("Body {}: {error}", index + 1)),
                    Ok(solid) => {
                        let (f, mesh) = (&solid.facts, &solid.mesh);
                        println!(
                            "Body {}: Open CASCADE {} solids={} valid={} volume={:.9} mm³ \
                             faces={} planar={} cylindrical={} other={} \
                             edges line={} circle={} other={} \
                             mesh vertices={} triangles={} manifold={}",
                            index + 1,
                            f.version,
                            f.solids,
                            f.valid,
                            f.volume,
                            f.faces,
                            f.planar_faces,
                            f.cylindrical_faces,
                            f.other_faces,
                            f.line_edges,
                            f.circle_edges,
                            f.other_edges,
                            mesh.mesh.vertices.len(),
                            mesh.mesh.triangles.len(),
                            mesh.manifold
                        );
                    }
                }
            }
            Ok(())
        }
        Some("export-obj") => cad_io::write_obj(&doc, &kernel, out).map_err(|e| e.to_string()),
        Some("normalize") => cad_io::encode(&doc, out).map_err(|e| e.to_string()),
        _ => Err(usage.into()),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
