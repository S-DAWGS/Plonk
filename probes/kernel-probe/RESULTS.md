# Kernel probe results

Apple M4 Mac, macOS 27.0, 21 November 2026. Cargo 1.92.0 from ~/.cargo/bin, Homebrew CMake 4.3.1. Run from a clean temporary target directory with `python3 probes/kernel-probe/run.py`.

**Recommendation: adopt Open CASCADE.** The baseline and offset cuts give one OCCT solid, a typed cylindrical face, two circular rims and the expected volume. For the tangent cut, OCCT returns a valid solid whose welded triangle mesh has a non-manifold contact edge. Truck meets the measured volume tolerance but its probe fails the typed-topology and mesh-closure criteria. The acceptance policy permits Truck to reject the coplanar cut.

| Check | Open CASCADE 7.8.1 | Truck 0.6 |
|---|---|---|
| Binding | opencascade 0.3.0 + opencascade-sys builtin, plus 120 physical lines of C++ and header glue | truck-modeling 0.6.0, truck-shapeops 0.4.0, truck-meshalgo 0.4.0 |
| Licence | LGPL-2.1, OCCT linked statically | Apache-2.0 |
| Cold build | 301 s for OCCT, then 2 s for the probe | 18 s |
| Release binary | 9,822,960 bytes | 1,837,040 bytes |
| Probe runtime | 0.44 s | 22.6 s |
| Kernel stages passed | 33 of 34 | 15 of 30 |
| Cut is one valid closed solid (centred and offset hole) | Pass | Pass |
| Faces: 6 planes + exactly 1 typed cylinder, 81 samples within 1e-7 mm of r = 2 | Pass. 7 faces, radius error 4.4e-16 mm | Fail. 9 faces: the bore is 3 untyped revolved faces. All samples lie within 2.4e-15 mm of r = 2 |
| Edges: 12 lines + 2 circles, seam excluded | Pass. 15 raw edges | Fail. 21 raw: 15 lines (3 seams) and 6 untyped arcs |
| Volume vs 1600 − 32π mm³ | Pass. Mass properties, error 2.3e-13 mm³ | Pass. Mesh volume, error 0.027 mm³ at 0.001 mm, 0.0045 mm³ at 0.0001 mm |
| Closed, oriented tessellation | Pass, except the tangent case | Fail in every case |
| Coplanar caps (cutter z 0 to 8) | Valid solid, correct volume | Refused (`and` returns None) |
| Cutter tangent to the left wall | Valid solid, correct volume | Valid solid, correct volume |
| Stock intact after edge cases | 1600 mm³ (1599.9999999999995) | 1600 mm³ |
| Repeat of the fixture cut | Identical | Volume differs in the last digit (about 1e-13 mm³) |

The FreeCAD reference (`cargo run --locked -p cad-model --example compare_occt`) agrees with the in-process OCCT volume to the last digit.

## Reading the failures

- **OCCT tangent tessellation.** With the cutter at (2, 5), the cylinder touches the left wall along (0, 5, 0) to (0, 5, 8) mm. After welding on the existing 1e-8 mm grid, that one segment has four incident triangles, two in each direction. There are zero unmatched, misoriented or collapsed edges. The oriented incidences balance, but a manifold boundary requires exactly two triangles at an edge. The B-rep passes OCCT validity and the volume check. Moving the centre to (2.01, 5) leaves a 0.01 mm wall and the mesh passes the same check. Keep the manifold check for mesh consumers and report it separately from solid validity.
- **Truck faces and edges.** The sampled points meet the radius tolerance. The probe cannot identify the curved faces or rims by a dedicated cylinder or circle type. Recognising a cylinder would need our own surface fitting. This is a representation gap, but it counts against Truck for the M4 face and edge picking work.
- **Truck repeat.** The probe compares floating-point values exactly. A tolerance of about 1e-9 mm³ would pass it.
- **Truck closed mesh.** The closure check failed after the 1e-8 mm vertex merge. The underlying cause has not been diagnosed.

## Build fixes found while running the probe

| Symptom | Class | Fix |
|---|---|---|
| `Compatibility with CMake < 3.5 has been removed` | ENV: Homebrew CMake 4 vs OCCT 7.8.1 | `.cargo/config.toml` sets `CMAKE_POLICY_VERSION_MINIMUM = "3.5"` |
| About 6,000 CMake `configure_file ... No such file or directory` errors | Probe bug | `build.rs` and opencascade-sys both called `occt_sys::build_occt()` into one directory at the same time. `build.rs` no longer builds OCCT. `run.py` builds the `occt-prebuild` member first |
| 11 compile errors in `truck-probe` | Probe bug | `use truck_modeling::*` exported a one-argument `Result`. `src/bin/truck.rs` now imports `std::result::Result` explicitly |
| Homebrew `cargo` fails to start (missing libllhttp) | ENV | `run.py` already uses ~/.cargo/bin/cargo |

The runner classifies recognised infrastructure diagnostics as ENV and Rust or native source diagnostics as BINDING. An unfamiliar build diagnostic is explicitly marked unclassified under the BINDING build phase. Compiler output remains visible. OCCT prebuild and probe compilation share a 30-minute deadline.

A second Truck run passed 17/30 stages. Both repeat comparisons passed on that run, accounting for the difference from 15/30 in the earlier table. The recommendation and geometric acceptance thresholds are unchanged. The verification prebuild completed cold in 7 min 29 s. The resulting OCCT executable measured 9,873,248 bytes, ran in 0.04 s after compilation and reproduced 33/34 stages. Truck measured 1,837,040 bytes and took 63.69 s while OCCT was compiling. Host load differed between runs. The dedicated tangent/control regression, four acceptance tests, two runner-reporting tests and 11 main workspace tests passed.

## Reproduce

```bash
cd ~/PROJECTS/cad-workbench && python3 probes/kernel-probe/run.py
```

Expect about 5 minutes for the OCCT build, then the stage lines for each backend. The run exits 1 because of the failures listed above.
