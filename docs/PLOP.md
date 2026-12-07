# Plop

Plop is Plonk's own engine. It starts as a layer in front of Open CASCADE
(OCCT) and takes over jobs from it one at a time, so Plonk keeps working at
every step.

Status: piece 1 of 4 done. Plop lives on the `plop` branch until it is a good
replacement for `main`. Releases are merged into `plop` to keep it current.

## Pieces

Each piece is rewritten in Rust in `crates/cad-plop`. It must give the same
answers as the code it replaces, checked against OCCT on every example scene.
OCCT's own source is never copied: Plonk is MIT and OCCT is LGPL.

1. **Mesh weld and edge check** (done). OCCT still makes the triangles for each
   face. Plop joins corners within 1e-8 mm into shared vertices and counts open,
   overused and collapsed edges. This moved from C++ (`occt.cpp`) to
   `cad_plop::weld`. On all 31 example scenes the meshes are byte-identical to
   before, and welding takes about half the time. A triangle with a NaN or
   infinite corner is now dropped, and the mesh counts as not manifold.
2. **The seam.** A `Plop` trait around `OcctKernel::evaluate`, so the UI stops
   naming OCCT. See Step 1 below.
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

Today the UI calls OCCT directly. On 623ca81, 46 files in `cad-view`
reference it, and there is no shared kernel interface.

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
