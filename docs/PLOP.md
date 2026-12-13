# Plop

Plop is Plonk's own engine. It starts as a layer in front of Open CASCADE
(OCCT) and takes over jobs from it one at a time, so Plonk keeps working at
every step.

Status: piece 1 of 4 done, piece 2 started. Plop is merged into `main` as an
experimental choice: Open CASCADE stays the default, and View > Geometry Engine >
Plop (Experimental) switches to it.

## Pieces

Each piece is rewritten in Rust in `crates/cad-plop`. It must give the same
answers as the code it replaces, checked against OCCT on every example scene.
OCCT's own source is never copied: Plonk is MIT and OCCT is LGPL.

1. **Mesh weld and edge check** (done). OCCT still makes the triangles for each
   face. Plop joins corners within 1e-8 mm into shared vertices and counts open,
   overused and collapsed edges. `cad_plop::weld` is a Rust copy of the C++
   weld in `occt.cpp`, which stays the default. On all 31 example scenes the meshes are byte-identical to
   the C++ weld's: `every_example_scene_meshes_the_same_with_either_engine`
   in `cad-view` checks this on every run.
   Speed (`weld_speed` in `cad-view/src/weld_speed_tests.rs`, skipped in normal
   runs; three release runs on an Apple M4 on 8 Dec 2026, with another build
   running):
   - Weld alone, all 37 example bodies (67,356 triangles): C++ 36–37 ms, Plop
     7.1–7.3 ms, so Plop is about 5× faster.
   - Weld alone at 20× finer detail (813,020 triangles): C++ 595–647 ms, Plop
     155–209 ms, about 3–4× faster.
   - Full rebuild of all 31 scenes (shape, triangles and weld): C++ weld
     1.95–2.01 s, Plop 1.90–1.95 s, about 3% faster. The weld is a small part
     of a rebuild; Open CASCADE making the shapes and triangles is most of it.
   One known difference: a triangle with a NaN or infinite corner is dropped by
   Plop, and the mesh counts as not manifold. The C++ weld's behaviour for such
   corners is undefined. Real shapes should never produce them.
2. **The seam** (started). A `Plop` trait around `OcctKernel::evaluate`, so the
   UI stops naming OCCT. See Step 1 below.
3. **Straight-sided extrudes** in pure Rust, checked against OCCT.
4. **2D outline offset**, checked against OCCT.

## Why

- **Identity.** Plonk runs on its own engine, not just a wrapper around
  someone else's.
- **Plonk's niche.** The jobs Plonk cares most about, like 3D printing, scans
  and lattices, happen on meshes, where OCCT is weakest.
- **Builds.** Every OCCT change means a slow C++ build through FFI. Rust code
  in Plop builds in seconds.

## What Plop is not

Plop is not a from-scratch replacement for OCCT. Exact solid modelling
(booleans, fillets, offsets, STEP) has decades of work behind it, and OCCT
keeps doing those jobs until there is a strong reason to change.

## Plan

### Step 1: the seam

Before the seam, the UI called OCCT directly: on 623ca81, 46 files in
`cad-view` referenced it, with no shared kernel interface.

First slice (done):
- `cad_plop::Plop` asks an engine for one body's mesh. `OcctKernel` is the
  first engine behind it.
- `cad_plop::Shown` lets drawing code use any `Plop` engine. A body the engine
  can't build still shows its plain analytic shape, with the error logged, as
  before.
- `cad_plop::Engine` is `Occt` (Open CASCADE's C++ weld, the default) or
  `Plop` (Rust weld, experimental). Both run Open CASCADE for CAD solids.
  Imported STL meshes never use Open CASCADE with either choice, so the menu
  says "Open CASCADE for CAD Solids", not "Open CASCADE only".
- View > Geometry Engine picks one. The choice is saved in `engine.txt` in
  Plonk's application data folder (`cad-view/src/engine_setting.rs`); a
  missing or unknown file means Open CASCADE. Switching makes a fresh kernel,
  so no mesh from the other engine stays cached.
- The main viewport draws through `Shown`. Most other callers still use
  `OcctKernel` directly.
- Second slice (done): `flow.rs` (airflow lanes), `align.rs`, `print_preview.rs`
  and `modeling/insert_ui.rs` now take `&dyn Plop` and read meshes through
  `Plop::mesh` or `Shown`. They no longer name OCCT outside their tests. The
  trait did not need widening.
- Ratchet: `direct_open_cascade_uses_in_cad_view_do_not_grow`
  (`cad-view/src/plop_seam_tests.rs`) counts source lines in `cad-view` that
  name `cad_occt` or `OcctKernel`. It was 362 before this slice and is 354
  now, in 50 files (most are tests and code that still needs `evaluate`
  facts, edges or editing calls). The number may only go down.
- Third slice (done): `Plop::check(&Body) -> Result<(), String>` ("does this
  body build?", default: `mesh` without the mesh) was added. `constraints.rs`,
  `outliner.rs` and `history.rs` now take `&dyn Plop`, and so does the code
  they hand the kernel to: `sketch_solid::make`, `params.rs` (`Params::ui`,
  `commit`, `link_menu`) and `board::copy_as_one`. Uses went from 354 to 345.
  `animation.rs`, `mesh_import.rs`, `modeling/dimensions.rs` and `camera.rs`
  only name OCCT inside tests, which build a kernel and read its boolean
  counter or `evaluate` facts, so they stay as they are (`camera.rs` draws
  through `impl Tessellator` already). `offscreen.rs` was skipped: its
  render path builds a raw kernel and reads `evaluate` facts for the
  offscreen render.
  What is left: tests, plus code that needs facts, edges, editing calls or the
  boolean counter (the rest of `modeling/input.rs`, `offscreen.rs`). Suggested
  next slice: add `Plop::facts(&Body)`, then move the callers that only read
  facts.
- Fifth slice (done): `Plop::facts(&Body) -> Result<Facts, String>`. `Facts`
  and `CylinderFace` live in `cad-plop` (valid, solid/shell/face/edge counts,
  volume, volume centroid, lower and upper bounds, cylinders), so `cad-view`
  does not name `cad_occt` for them. `OcctKernel` fills it from the same cached
  build as `mesh`. Moved onto `&dyn Plop`: `mold.rs` (`bounds`, `make`,
  `check`, `ui`), `text.rs` (all signatures), `thermal.rs` (`volume_mm3`,
  `surface_mm2`) and `gear.rs` (`add`, `ui`), plus the facts reads in the
  `history.rs`, `scan.rs`, `mold.rs`, `text.rs` and `gear.rs` tests. Uses went
  from 332 to 317.
  What is left: code that reads the solid itself (`evaluate(..).solid()`),
  edges, editing calls or the boolean counter, plus most tests and
  `offscreen.rs`. Suggested next slice: add `Plop::edges(&Body)` and move the
  callers that only read edges (snapping, inspector).
- Sixth slice (done): catch-up after the later branches merged (the count had
  risen to 376 because features written before the seam named `OcctKernel`
  directly). Moved onto `&dyn Plop` with `mesh`, `check` and `facts`:
  `toolbox.rs` (cable clips), `battery_holder.rs`, `snapshot.rs`, `flow.rs`
  (centreline hit), `ar_export.rs`, `fit_check.rs`, `motion_studio.rs` and the
  remaining signatures in `thermal.rs`. Code that needs a `Tessellator` wraps
  the engine in `Shown`. Behaviour is the same. Uses went from 339 (after the
  merge) to 316.
- Seventh slice (done): `Plop::edges(&Body) -> Result<Vec<Edge>, String>`.
  `Edge` (kind `Line`, `Circle` or `Other`, plus its points in mm, and a
  `length()` along them) and `EdgeKind` live in `cad-plop`. `OcctKernel` converts
  its cached edges one for one, in the same order, so edge numbers stay the
  same. Moved onto `&dyn Plop`: `snapping.rs` (`targets`, which now also reads
  flat faces from the mesh's face kinds), `selection.rs` (`edge_at`,
  `edges_in_box`, `EdgeHit::label` and `outline`) and the edge picking in
  `modeling.rs` (`use_selected_edges`, `edge_under`, `EdgePick::from_edge`).
  Behaviour is the same. Uses went from 316 to 307.
  What is left: code that reads the solid itself, editing calls, the boolean
  counter, `measure_point`, `gizmo.rs`, most tests and `offscreen.rs` (slice 8
  below took the first two).
- Eighth slice (done): `measure_point` and the gizmo's fillet and chamfer size
  handle now take `&dyn Plop`. No new trait method was needed.
  - `measure_point` reads the flat face under the cursor from `Plop::mesh`
    (new pure helper `flat_face_plane` in `modeling.rs`: the largest triangle's
    corner and unit normal) instead of the kernel's cached plane. The ray hits
    the same plane, so the measured point is the same.
  - "Largest size that works" (`largest_round`, used by the gizmo cap and by
    the Max button) is now bisection in `modeling/gizmo.rs` that tests each size
    with `Plop::check`. Same steps as `OcctKernel::largest_round`, which stays
    for its own tests. Test: a fake engine that refuses rounds over 3 mm.
  - Uses went from 307 to 303.
  - `offscreen.rs` (1 line, `OcctKernel::default()` in the render command) does
    not need the raw kernel: it calls `evaluate` only to learn whether a body
    builds (that is `Plop::check`, but it needs the error text, which `check`
    gives) and passes the kernel to `project_scene_styled` as a `Tessellator`
    (`Shown(&engine)` does that). What it lacks is a way to make the engine:
    `cad-plop` cannot build an `OcctKernel` because `cad-occt` depends on it, so
    some one place in the app must own "make the engine for this `Engine`
    choice" and hand out `Box<dyn Plop>`. Do that with the engine setting (see
    below) and `offscreen.rs` becomes a 3-line edit. Left alone for now so the
    one construction point is designed once.

- Ninth slice (done): one construction point, `engine_setting.rs`.
  - `engine_setting::make_engine(Engine) -> Box<dyn Plop>` for code that only
    needs the trait, `make_kernel(Engine) -> Kernel` for the app's engine
    holder, and `Kernel`, a type alias for `OcctKernel`. `engine_setting.rs`
    is now the only non-test file that names Open CASCADE for this.
  - `main.rs` builds its kernel with `make_kernel` and names the type
    `engine_setting::Kernel` (its helpers still hand the kernel to files that
    want the concrete type, until those move). `engine_setting::choose` uses
    `make_kernel`.
  - `offscreen.rs` (the render command) uses `make_engine`, `Plop::check` and
    `Shown(&*engine)`; it no longer names Open CASCADE.
  - Uses went from 303 to 292. Same View > Geometry Engine behaviour.

- Tenth slice (done): the "does it build / what is its mesh / its facts"
  callers that only needed the four trait methods.
  - `scan.rs` (`inspector`), `shape_tools.rs` (`controls`), `print.rs`
    (`steepest_overhang`, with `Shown` so a failed build still falls back to
    the analytic mesh), `inspector.rs` (`balance_dot`), `simulation.rs`
    (`tipping_panel`) now take `&dyn Plop`. `calibration.rs` uses
    `Plop::check`.
  - New `inspector::balance_point(&Facts)`: the old `Evaluated::balance_point`
    rule (a built CAD solid with a positive, finite volume), using
    `solids > 0` for "is a CAD solid" because imported meshes have 0 solids.
  - Left on the concrete kernel on purpose: `wind.rs` and `heat_field.rs` read
    `mesh.manifold`, and `solid_summary` reads the version text; neither is in
    `Facts` yet. `modeling/input.rs`, `modeling/panel.rs`, `render_studio.rs`
    hand the kernel on or use editing calls.
  - Uses went from 292 to 287. Tests untouched except an import in `scan.rs`
    and `shape_tools.rs`.

- Eleventh slice (done): `Facts` gains `manifold` (the mesh is closed and
  every edge is shared by exactly two triangles) and `version` (the engine's
  name text for the solid, "STL" for an imported mesh). `OcctKernel` fills both
  from the build it already cached; no new work.
  - `wind.rs`, `heat_field.rs` (`start`, `show`) and `inspector::solid_summary`
    now take `&dyn Plop` and use `facts` plus `mesh`.
  - `enclosure.rs` (`apply_features`, `build_with_features`, now `check`) and
    `enclosure/nut_pocket.rs` (volume from `facts`) moved to `&dyn Plop`.
  - Editing calls (`shell`, `fillet`, `cut`, `placed`) are NOT on the trait yet:
    in `cad-occt` they act on `Solid`, an Open CASCADE handle, not a `Body`, so
    they have no engine-neutral signature. `nut_pocket` did not need them, only
    `facts` and `check`. Next step: decide the neutral shape type first.
  - Uses went from 287 to 275. Tests build `OcctKernel` as `cad_occt::OcctKernel`
    inline. New test: `facts_carry_the_manifold_flag_and_version_text`.

- Twelfth slice (done): one test-only helper, `test_engine.rs` in `cad-view`
  (`kernel()` and `type TestKernel`, both through `engine_setting::Kernel`).
  Test modules (and `modeling/tests.rs`) now call `crate::test_engine::kernel()`,
  `&TestKernel` and `engine_setting::make_kernel` instead of naming
  `OcctKernel`. Mechanical: test behaviour is the same.
  - Uses went from 275 to 82. The helper file itself has no direct lines.
  - Left in tests: `#[cfg(test)]` helper functions outside a test module
    (for example `print::fit`) and `weld_speed_tests.rs`.

### What's left (after slice 12: 82 lines)

Lines that name `cad_occt` or `OcctKernel` in `cad-view/src`; nearly all are
now program code. Tests go through `test_engine`. The per-file counts below
are from slice 11 and are now much lower for test-heavy files.

| File | Lines | What it needs |
|---|---|---|
| `modeling/tests.rs` | 0 | Done in slice 12 (`test_engine::kernel()`) |
| `print.rs` | 28 | `steepest_overhang` done in slice 10; the rest is `fit`/`solid_bounds`/`prepared` (pass the kernel to `mold::bounds` and others) and tests |
| `files.rs` | 17 | 1 in code; STEP import/export (`import_step`, `write_step`) and booleans: needs the file and combine calls on the trait |
| `modeling.rs` | 14 | `use` line, editing calls (`evaluate`, booleans, `suggest_round`) and tests |
| `inspector.rs` | 11 | `balance_dot` done in slice 10; `solid_summary` needs the version text and `manifold`, `metrics` needs the evaluated shape; the rest tests |
| `stress.rs`, `enclosure.rs` | 11 each | `evaluate` to get a surface (`mesh`), enclosure needs edit calls (`shell`, `fillet`, `cut`) |
| `board.rs`, `modeling/quick.rs` | 9, 8 | `evaluate` plus edit calls; mostly tests |
| `enclosure/nut_pocket.rs` | 7 | Edit calls (`cut`, `placed`) on the kernel |
| `box_links.rs`, `threads.rs`, `render_studio.rs`, `mold.rs`, `board_editor.rs` | 5 to 6 each | `threads.rs` needs `ThreadSite` and thread edits; `box_links.rs`, `mold.rs` need booleans and shell |
| ~22 more files | 1 to 4 each | Slice 10 moved `scan`, `shape_tools`, `simulation` (tipping). Left: `wind` and `heat_field` (need `manifold` on `Facts` or the mesh), `calibration` (passes the kernel to `text::apply`), `modeling/input` and `modeling/panel` (editing calls), and files that are mostly tests |
| `main.rs`, `engine_setting.rs` | 0 and 2 | Done in slice 9. `main.rs` still passes the concrete `Kernel` to files not yet moved; `engine_setting.rs` keeps the alias and the tests' construction |

Next sessions, in order of payoff:
1. (Done in slices 10 and 11: the read-only callers, `manifold` and `version` included.)
2. (Done in slice 9: `engine_setting::make_engine`.)
3. Widen the trait with the editing calls (`fillet`, `shell`, booleans,
   `placed`) and STEP files, then the remaining big files.
4. (Done in slice 12: tests use `test_engine`.)

1. Add a `crates/cad-plop` crate with a `Plop` trait that lists the jobs
   Plonk needs from an engine. Start from the API that `cad-occt` already
   has:
   - make: `cuboid`, `z_cylinder`, `axis_cylinder`, `profile_prism`
   - combine: `fuse`, `cut`, `common`, `unified`
   - edit: `fillet`, `chamfer`, `round`, `shell`, `push`, `offset_face`,
     `remove_face`, `draft`, `threaded`, `placed`
   - read: `edges`, `facts`, `face_boundary`, `tessellate`
   - files: `import_step`, `write_step`
2. Make `OcctKernel` the first engine behind that trait.
3. Move `cad-view` over to talk only to Plop, a few files per session.
   Plonk should behave exactly the same after each move.

Done when: `cad-view` has no direct OCCT calls and every test still passes.

### Step 2: Plop's own jobs

These are mesh-side jobs written in Rust inside `cad-plop`:

- print repair (closing holes, fixing normals, removing tiny shells)
- supports and hollowing
- lattices and infill shapes
- scan cleanup and decimation

### Step 3: later, maybe

- GPU versions of heavy mesh jobs in WGSL, next to `body.wgsl`
- user scripts on top of Plop (Rhai or Lua)
- revisit exact geometry only if OCCT clearly blocks something

## Language

**Rust**, in the same workspace, with no FFI. Good libraries to lean on:
`glam` / `nalgebra` (maths), `parry3d` (distance and collision), `rayon`
(multi-core).

Other options that were considered:
- **Zig** is the most interesting non-Rust choice, but it is young and needs
  FFI.
- **C++** is the industry standard, but it brings back the FFI and build
  pain.
- **Ruby, Python and JS** are too slow for an engine, though they could be
  fine for scripting later.

## Rules

- Plonk must build and pass all tests at the end of every session.
- Each step moves behaviour without changing it. New features come after.
- Don't change `occt-sys` build settings (that triggers a 30+ minute
  rebuild).
