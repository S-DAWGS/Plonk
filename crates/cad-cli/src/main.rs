use cad_occt::OcctKernel;
use std::{env, fs, io, path::Path, process::ExitCode};
fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let usage = "usage: cad-cli <check|export-obj|normalize> SCENE\n       cad-cli export-stl SCENE OUT.stl\n       cad-cli check-stl FILE.stl\n       cad-cli export-face-dxf SCENE BODY NX NY NZ OUT.dxf";
    if let [cmd, path, body, nx, ny, nz, out] = args.as_slice() {
        if cmd == "export-face-dxf" {
            return export_face_dxf(path, body, [nx, ny, nz], out);
        }
    }
    if let [cmd, file] = args.as_slice() {
        if cmd == "check-stl" {
            let bytes = fs::read(file).map_err(|e| format!("{}: {e}", file.to_string_lossy()))?;
            let c = cad_io::check_stl(&cad_io::read_stl(&bytes)?);
            println!(
                "{} triangles, bounds ({}, {}, {}) to ({}, {}, {}) mm, closed={} oriented={} volume={:.6} mm³",
                c.triangles, c.low[0], c.low[1], c.low[2], c.high[0], c.high[1], c.high[2],
                c.closed, c.oriented, c.volume
            );
            return if c.printable() {
                Ok(())
            } else if let Some(issue) = c.shell_issue {
                Err(format!("STL {issue}"))
            } else {
                Err("STL is not a closed, consistently oriented, positive-volume surface".into())
            };
        }
    }
    if let [cmd, path, out] = args.as_slice() {
        if cmd == "export-stl" {
            let doc = cad_io::read_scene(Path::new(path))?;
            let kernel = OcctKernel::default();
            evaluate_all(&doc, &kernel)?;
            let (bytes, check) = cad_io::prepare_stl(&doc, &kernel)?;
            let count = check.triangles;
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
    let doc = cad_io::read_scene(Path::new(path))?;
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
        Some("export-obj") => {
            evaluate_all(&doc, &kernel)?;
            cad_io::write_obj(&doc, &kernel, out).map_err(|e| e.to_string())
        }
        Some("normalize") => cad_io::encode(&doc, out).map_err(|e| e.to_string()),
        _ => Err(usage.into()),
    }
}
/// Fail on the first body Open CASCADE cannot build. Mesh exports would otherwise
/// write the viewport's stand-in box as if it were the part.
fn evaluate_all(doc: &cad_model::Document, kernel: &OcctKernel) -> Result<(), String> {
    for (index, body) in doc.bodies().iter().enumerate() {
        if let Err(error) = kernel.evaluate(body).as_ref() {
            return Err(format!("Body {}: {error}", index + 1));
        }
    }
    Ok(())
}
/// Write the flat face of body BODY (1-based) facing (NX, NY, NZ) as a 1:1 DXF in mm.
fn export_face_dxf(
    path: &std::ffi::OsStr,
    body: &std::ffi::OsStr,
    normal: [&std::ffi::OsString; 3],
    out: &std::ffi::OsStr,
) -> Result<(), String> {
    let doc = cad_io::read_scene(Path::new(path))?;
    let number = |s: &std::ffi::OsStr| {
        s.to_string_lossy()
            .parse::<f64>()
            .map_err(|_| format!("{} is not a number", s.to_string_lossy()))
    };
    let index = number(body)? as usize;
    let body = doc
        .bodies()
        .get(index.wrapping_sub(1))
        .ok_or(format!("there is no body {index}"))?;
    let direction = [number(normal[0])?, number(normal[1])?, number(normal[2])?];
    let kernel = OcctKernel::default();
    let evaluated = kernel.evaluate(body);
    let evaluated = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
    let face = evaluated
        .face_facing(direction)
        .ok_or("no flat face points that way")?;
    let boundary = evaluated.solid()?.face_boundary(face)?;
    let Some(loops) = boundary.exact_loops() else {
        let list: Vec<String> = boundary
            .unsupported()
            .iter()
            .map(|(l, kind, _)| format!("{kind} in loop {}", l + 1))
            .collect();
        return Err(format!(
            "Not written: DXF lines, arcs and circles can't hold these edges exactly: {}",
            list.join(", ")
        ));
    };
    let normal = evaluated.mesh.planes[face].unwrap().normal;
    let (text, s) = cad_io::write_face_dxf(&loops, normal);
    fs::write(out, text).map_err(|e| format!("{}: {e}", out.to_string_lossy()))?;
    println!(
        "Wrote face {face} ({} × {} mm, {} hole{}): {} lines, {} arcs, {} circles to {}",
        s.width,
        s.height,
        s.holes,
        if s.holes == 1 { "" } else { "s" },
        s.lines,
        s.arcs,
        s.circles,
        out.to_string_lossy()
    );
    Ok(())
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
