# CasCADe

A native CAD workbench for macOS, written in Rust. Use the viewport to create and edit solid models.

## Run on your Mac

Extract the source archive into a development folder and open a terminal in the directory containing Cargo.toml. Use a stable Rust toolchain with Cargo. The project was built with Rust 1.92 on Apple silicon. Cargo fetches locked dependencies on the first build. A graphical desktop with a Metal-capable adapter is needed for the viewer.

```sh
cargo run --locked -p cad-view
```

The top toolbar contains the modeling tools and their shortcuts, a Grid toggle (G) and a Snap toggle with its step (0.1 to 10 mm). Rectangle corners, extrude height, pulled faces and hole centres snap to the step; near an edge end, an edge midpoint or a circle centre they jump onto it (a yellow marker names it), and lining up with one locks that axis along a dotted guide. Hold Shift to place freely. With Grid enabled, Face mode (3) shows a grid clipped to the flat face under the pointer or the selected face. Hole and the sketch tools add amber centre lines and show snap points as markers (square for corners, triangle for edge midpoints, circle for centres, crossed circle for the middle of the face). A hole being placed shows its distance to the nearest edges, and the panel lets you type the distance to each edge (X−, X+, Y−, Y+). Line (I), Circle (C) and Arc (A) sketch on the flat face under the first click, or on the ground grid: Line places points and closes when you click its first point again (Enter finishes an open line), Circle takes a centre and a point or a typed radius, and Arc takes a centre, a start and an end, counter-clockwise. Sketch curves snap to each other and to the part, undo as one step per shape, and are saved as `line`, `circle` and `arc` lines in CADScene 6. Extrude (X) turns a closed sketch shape (a circle, or lines and arcs that join end to end) into a solid: click inside the shape, move along the arrow or type a distance, then click or press Enter. A shape on a part's face adds material when pulled out (a boss) and cuts when pushed in (a pocket); anywhere else it makes a new body. CADScene 7 stores these as `prism` bodies and `extrude` features with their `seg` outline lines. The outliner on the left lists layers (Parts and Sketches to start, ➕ Layer for more) with the bodies and sketches on each. The eye shows or hides an item or a whole layer; hidden items are not drawn, picked or snapped to. The lock keeps a layer's items visible and snappable but not selectable. Click a body's name to select it, double-click any name to rename it, and use the small dropdown to move an item to another layer. These settings are not undo steps but are saved (CADScene 8 `layer`, `meta` and `sketch` lines). The ground grid adapts to the zoom and fades out towards the edge; every B-rep edge is drawn as a thin line, and the face under the pointer brightens. Dimensions follow the cursor while drawing and pulling. Planar faces use blue for Z, teal for Y and sand for X. Curved surfaces use terracotta, and a gold outline marks the selected body. The inspector on the right shows dimensions, volume and face information.

Launching without a filename opens a blank XY grid with Rectangle active. Click opposite corners, move vertically and click to extrude. The cursor snaps to millimetres. The tool panel also accepts dimensions and signed extrusion height. With Pull face (P), press any flat outer face of a block, drag it along its direction and release to commit; holes and fillets on a moved face move with it. Hole (H): click a flat face, adjust the centre (shown in the face plane, e.g. X and Y on the top) and the diameter, then Apply or Enter for a through-all cut along the face's inward normal. Fillet (L): hover a straight edge until it highlights, click it, enter a radius and Apply; an impossible radius shows the OCCT error and the largest radius that works on that edge. Move (M): click a body (or select it first), then drag one of the red, green or blue arrows to slide it along X, Y or Z with snapping, or type offsets and press Enter. Rotate (T): pick X, Y or Z, then use the ±90° buttons or type an angle and press Enter; the body turns about its centre, holes and fillets included. Each move or turn is one undo step. A turned body is stored by its outline, so Pull no longer works on it. Combine (U): click the body to keep, then the other one, choose Union, Subtract or Intersect (Swap flips which is kept) and Apply; the preview shows the volume, and bodies that don't touch or overlap are refused with a reason. The second body's whole recipe is stored inside the first (scene version 9, `begin union` ... `end`), so holes and fillets can follow and one undo splits them again. Measure (D): click two points; corners, edge middles, centres and face centres snap, and the panel shows the distance with its X, Y and Z parts. Chamfer (K): like Fillet, but cuts a flat bevel of the distance you type. Shell (W): click the flat face to leave open and set the wall thickness to hollow the body into a box or cup. The File menu (and ⌘O, ⌘S, ⇧⌘S) opens and saves scene files through the normal Mac dialogs; the window title shows the file name and a dot while there are unsaved changes. Export STEP (⇧E or File menu) writes exact solids of the visible bodies in millimetres for Fusion, FreeCAD, Onshape or a machine shop. Undo and Redo also have toolbar buttons. The Inspector edits the size of plain blocks and shows the overall size of anything shaped further (turned, combined, hollowed, or made from a sketch). Pull (P) now works on any flat face of any body: plain blocks still resize, and turned, combined, hollowed, sketched or imported bodies have the face swept straight out or in. Hole (H) works on any flat face too. Pattern (N): Mirror across a plane on X, Y or Z (Low side, Middle or High side, or a typed position), or repeat in a Row (count and spacing) or a Circle (count and centre); copies are new bodies in one undo step, or tick Join to union them into the original. Rect (J) and Polygon (V) sketch on faces or the ground; closed shapes drawn inside another become holes when you extrude it (a washer), or islands left standing when you extrude it into a pocket. With Select, click a sketch line to select it and Backspace deletes it. Fillet and Chamfer take several edges in one step: Shift-click more edges of the same body. Import STEP (⇧I or File menu) adds each solid of a STEP file as a body that moves, turns, combines and takes holes like any other; the STEP data is stored inside the scene file. Viewport: right- or middle-drag pans (two fingers pan on a trackpad, pinch zooms, the mouse wheel zooms); 5 Top, 6 Front, 7 Right, 8 Iso views; 9 switches perspective and flat views; . zooms to the selection and F resets; Shift+X cycles a section view across X, Y and Z. Fillet and Chamfer now take curved edges (circles, arcs, spline edges) and follow smoothly connected edges automatically. Sketch: Shift+S draws a smooth spline through clicked points (click the first point to close it); in Sketch mode (1) a selected line or spline shows square handles to drag, and joined ends move together; Shift+T trims the piece of a curve between crossings; Shift+A rounds the corner where two lines meet. In Body mode (4), Shift-click adds or removes bodies and Shift-drag draws a selection box; Shift+H hides the selection, Shift+F isolates it, Shift+G shows everything. Shift+K splits a body by a plane across X, Y or Z into two bodies; Shift+D drafts (tilts) a flat side face by an angle about the bottom or top of the body. Scene files with splines, curved-edge rounds or drafts are written as version 13. Export STL (E) asks where to save, then writes a binary STL in millimetres, re-reads it and reports its bounds, closure, orientation and volume against the kernel. While a tool is active, a press on a body goes to the tool, a drag on empty space orbits, and a click on empty space still goes to the tool. Escape cancels the active tool without touching history. Z and Y undo and redo. To rebuild the Finder application on macOS, run `scripts/package-macos.sh`; it builds the app icon from `assets/icon.png` (redraw it with `python3 scripts/make-icon.py`). Finder launches save scene and OBJ snapshots in `~/Documents/CAD Workbench`.

For the original bracket, launch with `examples/bracket.cadscene`. The sample has a 60 × 32 × 5 mm base and a separate 6 × 32 × 28 mm upright resting on the base. Drag with the left mouse button to orbit and scroll to zoom. Press **B** to add a 12 mm cube, **Backspace** to delete the selected body, **Z** to undo an edit, **Y** to redo, and **F** to fit. **S** saves the edited scene and **O** exports OBJ. Each save gets a fresh numbered filename in the launch directory. The bottom status bar reports the filename or error. Click a body to highlight it and see its dimensions and the picked face in the inspector. A cylindrical face also reports its radius in millimetres. Type a dimension to preview it, then press Enter or Apply to commit. Escape or Cancel discards the preview. Clicking empty viewport space clears selection. Drag at least four logical pixels to orbit without changing selection. Edits live in memory until saved.

### Construction workplanes

Use **Workplane → +** in the Outliner to name an XY, XZ or YZ plane and set its signed offset in millimetres. Select a plane to draw lines, circles and arcs on it. Choose **Auto** to sketch on a picked flat face or the XY ground again. Workplanes and the active selection are saved in CADScene 11. The Rectangle block tool continues to draw on the XY ground.

### Revolve, Loft and selection

**V** revolves a closed sketch around two points in its plane. Enter a signed angle up to 360°, preview the solid, then apply. **J** lofts consecutive closed sketches into one solid with straight transitions between sections. If sketches overlap in the viewport, add the sections in order from the profile dropdown. CADScene 10 saves the exact profiles and axis or section order, and earlier scenes still open.

Use **2**, **3**, or **4** to pick an edge, face, or whole body. A selected straight edge can start a Fillet or Chamfer. Open **Commands** with **⌘K** to search tools and file commands by name.

Try the finished models in `examples/profile-tools/`, or open the sketch-only scenes in `examples/profile-tools/sketches/` to build them yourself. See the [user guide](docs/USER_GUIDE.md#revolve-and-loft-from-sketches) for the walkthroughs.

### Sweep, Pipe and simulation

**Sweep** carries a closed section perpendicular to the start of an open sketch path. **Pipe** creates a circular sweep with optional wall thickness. Paths may contain tangent lines and arcs. CADScene 12 keeps the section and path. Open the elbow practice sketch in `examples/profile-tools/sketches/` to try Pipe.

Use **Shift+C** on an unlocked body to center its bounds on the XY origin in one undoable move, preserving its height. **Simulation** opens a dock with a low-speed wind tunnel, an animated inlet preview, straight-pipe flow and tensile stress. In **Airflow**, run the solver to see air deflect around visible solids. Pick an inlet and aim at a point on the model, then set the incoming speed in m/s. See [simulation notes](docs/SIMULATION.md) for assumptions, tests and published references.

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

## Animate a model

Open the **Animate** tab and pick a body. Click **Lift** or **Spin**, then **Play** (or Space). For a custom animation, drag the timeline to a time, drag the body or type its X/Y/Z offsets and rotations, and click **Save pose**. Repeat at another time. Dragging empty space orbits the view. **Start** returns to time zero, **Loop** repeats playback, and **+1 s** extends the timeline. Use the arrows beside the keyframe count to jump between poses.

CADScene 16 saves each body's keyframes with the model. Playback changes the display only, so you can return to **Model** and keep editing the same geometry. Try `examples/animation.cadscene` for a lift-and-turn sequence. The animation uses independent rigid body poses and is edited separately from Motion Studio.

## Preview a model in iPhone AR

On macOS, use **File → Export → USDZ for iPhone AR** or search for **USDZ** in the command palette. The export includes selected visible solids, or all visible solids when nothing is selected. It keeps their dimensions and relative positions, centres the footprint and sets the lowest point on the floor. Sketches and motion previews are excluded.

AirDrop the USDZ to your iPhone, open it in Files, and choose **AR** in Quick Look. Move the iPhone to find a surface. For a size comparison, keep the default scale and avoid pinching the model. The export requires macOS's built-in `usdzip` tool.

## Printing from macOS

Use **File → Export → Open in Cura** (also in command search) to open the selected visible solids as an STL in the installed UltiMaker Cura. Clear the selection to send all visible solids. Choose your actual printer, material, nozzle, and quality preset in Cura. Touching solids with a non-manifold STL must be sent separately or joined before export.

**File → Export → Slice & Export** is a direct G-code preview for CuraEngine 5.13.0 and the stock Creality Ender-3 / Ender-3 v2 with a 0.4 mm nozzle. Choose the material (PLA 205 / 60 °C or PETG 235 / 80 °C) and quality (Fine 0.12, Standard 0.2 or Draft 0.28 mm layers; the first layer is always 0.2 mm). It uses 20% infill, a skirt, and no supports. The material also sets Fit Check's verdicts (PLA: tight under 0.10 mm, loose over 0.40 mm; PETG: 0.15 and 0.50 mm). The part keeps its CAD orientation and is centred on the plate. Edit the model and repeat the command to slice with the same settings. Open the saved G-code in Cura to inspect the layer preview before using it. For another printer, nozzle, material, or profile, use **Open in Cura**. Neither command uploads or starts a print.

To verify the direct path with the installed engine, run `cargo test -p cad-view --release slice_drilled_block_with_installed_cura -- --ignored --nocapture`.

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
