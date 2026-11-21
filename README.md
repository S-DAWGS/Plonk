# casCADe

A native CAD workbench for macOS, written in Rust. Use the viewport to create and edit solid models.

## Run on your Mac

Extract the source archive into a development folder and open a terminal in the directory containing Cargo.toml. Use a stable Rust toolchain with Cargo. The project was built with Rust 1.92 on Apple silicon. Cargo fetches locked dependencies on the first build. A graphical desktop with a Metal-capable adapter is needed for the viewer.

```sh
cargo run --locked -p cad-view
```

The top toolbar contains the modeling tools and their shortcuts. Dimensions follow the cursor while drawing and pulling. Planar faces use blue for Z, teal for Y and sand for X. Curved surfaces use terracotta, and a gold outline marks the selected body. The inspector on the right shows dimensions, volume and face information.

Launching without a filename opens a blank XY grid with Rectangle active. Click opposite corners, move vertically and click to extrude. The cursor snaps to millimetres. The tool panel also accepts dimensions and signed extrusion height. With Pull face (P), press any flat outer face of a block, drag it along its direction and release to commit; holes and fillets on a moved face move with it. Hole (H): click a flat face, adjust the centre (shown in the face plane, e.g. X and Y on the top) and the diameter, then Apply or Enter for a through-all cut along the face's inward normal. Fillet (L): hover a straight edge until it highlights, click it, enter a radius and Apply; an impossible radius shows the OCCT error and the largest radius that works on that edge. Export STL (E) writes a binary STL in millimetres, re-reads it and reports its bounds, closure, orientation and volume against the kernel. While a tool is active, a press on a body goes to the tool, a drag on empty space orbits, and a click on empty space still goes to the tool. Escape cancels the active tool without touching history. Z and Y undo and redo. To rebuild the Finder application on macOS, run `scripts/package-macos.sh`. Finder launches save scene and OBJ snapshots in `~/Documents/CAD Workbench`.

For the original bracket, launch with `examples/bracket.cadscene`. The sample has a 60 × 32 × 5 mm base and a separate 6 × 32 × 28 mm upright resting on the base. Drag with the left mouse button to orbit and scroll to zoom. Press **B** to add a 12 mm cube, **Backspace** to delete the selected body, **Z** to undo an edit, **Y** to redo, and **F** to fit. **S** saves the edited scene and **O** exports OBJ. Each save gets a fresh numbered filename in the launch directory. The bottom status bar reports the filename or error. Click a body to highlight it and see its dimensions and the picked face in the inspector. A cylindrical face also reports its radius in millimetres. Type a dimension to preview it, then press Enter or Apply to commit. Escape or Cancel discards the preview. Clicking empty viewport space clears selection. Drag at least four logical pixels to orbit without changing selection. Edits live in memory until saved.

### Run without a display

```sh
cargo run --locked -p cad-cli -- check examples/bracket.cadscene
cargo run --locked -p cad-cli -- export-obj examples/bracket.cadscene > bracket.obj
cargo run --locked -p cad-cli -- normalize examples/bracket.cadscene
```

The sample produces two OBJ objects, 16 vertices and 24 outward-facing triangles. OBJ coordinates are written in millimetres. Set that unit explicitly in software that asks. The two bodies have independent topology.

### Edit the sample

The first line of a box-only scene is `cadscene 1 mm`. Each `box` line gives the lower corner X, Y, Z followed by width, depth and height. Coordinates are right-handed with Z up. Sizes must be finite and positive. Blank lines and lines starting with a hash are accepted after the header. This project format is independent of the reference application's native format.

```text
cadscene 1 mm
box 0 0 0 60 32 5
box 0 0 5 6 32 28
```

For drilled scenes the writer uses `cadscene 3 mm`. A `drilled-box` line appends the centre fractions along X and Y, then radius in millimetres. The hole follows the block through its full height. The reader also accepts version 2 scenes with an absolute cutter.

Pass the filename to the viewer to reopen it.

```sh
cargo run --locked -p cad-view -- examples/bracket.cadscene
```

## Where to make changes

| Crate | Responsibility | Current implementation |
|---|---|---|
| cad-model | Geometry, document mutations and undo/redo | Validated f64 cuboids, analytic dimensions, explicit tessellator, oriented triangle meshes |
| cad-io | Scene and exchange codecs | Versioned text scene, OBJ export, line-level errors |
| cad-view | Desktop interaction, projection and rendering | winit, orthographic camera, depth-tested wgpu rendering, keyboard editing and snapshot output |
| cad-cli | Headless validation and exchange | Check, normalize and export through the same model and I/O used by the viewer |
| cad-occt | Open CASCADE adapter | Builds bundled OCCT 7.8.1, evaluates drilled boxes as exact B-rep cuts, reports topology and volume, tessellates, caches one result per body recipe |

The model and I/O crates use the Rust standard library. cad-occt is the only crate that touches OCCT. Its first build compiles OCCT from source with CMake (about 7 minutes on an M4) into `target/OCCT`; later builds reuse it. `.cargo/config.toml` lets Homebrew CMake 4 accept OCCT's old `cmake_minimum_required`. Boxes and drilled boxes reuse their cached OCCT meshes. Each viewport triangle identifies its body and face. Treat it as a reference implementation for small scenes. Domain state belongs in cad-model. Display triangles and vertex colours are derived data. Keep drawing, file parsing and desktop events outside future exact-geometry operations.

## Verification

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run --locked -p cad-view -- --smoke examples/bracket.cadscene
cargo run --locked -p cad-view -- --smoke examples/drilled-block.cadscene
cargo run --locked -p cad-view -- --smoke examples/drilled-offset.cadscene
cargo run --locked -p cad-view -- --smoke examples/mounting-block.cadscene
cargo run --locked -p cad-cli -- export-stl examples/mounting-block.cadscene mounting-block.stl
cargo run --locked -p cad-cli -- check-stl mounting-block.stl
```

Each smoke command presents one frame and exits. The bracket reports `Presented 24 triangles from 2 bodies`. These checks require a graphical session. For an interaction check, run the viewer normally, press B, Z, Y, S and O, then reopen the saved scene and check it has three bodies. Source evidence and implementation status are in [REFERENCE.md](REFERENCE.md).
