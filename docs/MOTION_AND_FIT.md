# Motion Studio and Fit Check

Branch `motion-fit` (from `main` 06a952f). For motion Studio
and the geometry side of Fit Check. Slicer integration, print profiles, fit
coupons and export menus stay as they are.

## What ships

- **Motion Studio** (⇧M or ⌘K "Motion Studio"): give the selected part a hinge or a
  slider, set its axis, pivot and limits, then play, scrub or jump to results.
  - Live readout: clearance to the nearest part, or where it collides.
  - Range check over the whole motion, rerun whenever anything changes:
    - the tightest gap when the part moves freely;
    - the first collision, narrowed down to a millionth of the range;
    - which part it hits, and where.
  - Playback stops at the first collision unless "Pass through collisions" is on.
- **Fit Check** (⌘K "Fit Check"): pick two faces, save them as a named check, and
  enter measured diameters (boss and hole) or a measured gap.
  - Shows the gap as modelled, the gap to expect, and a verdict.
- **Demo**: `examples/switch-enclosure.cadscene`, a two-piece switch box.
  - The lid's rib catches the screw boss at 11.66° while closing.
  - The switch knob slides with 0.25 mm all round.
  - Regenerate with `cargo test -p cad-view write_switch_enclosure_example -- --ignored`.

## The Rust API (`crates/cad-fit`)

```rust
use cad_fit::{check, check_against, sweep, Part, Joint};

let lid = Part::new(lid_id, &kernel.shared_mesh(&lid_body));   // or Part::posed(id, mesh, &pose)
let base = Part::new(base_id, &kernel.shared_mesh(&base_body));

let report = check(&[lid, base]);
report.clearance;   // Option<Clearance { mm, points: [a, b], parts: [BodyId; 2] }>
report.collisions;  // Vec<Collision { location, parts: [BodyId; 2] }>

let result = sweep(lid_id, &lid_mesh, &Joint::Hinge { pivot, axis, from: 100., to: 0. }, &others, 120);
result.first_collision; // Option<FirstCollision { value, collisions }>
result.tightest;        // Option<(value, Clearance)>
```

- Touching is 0 mm clearance, not a collision. A collision means one part cuts into
  the other.
- Accuracy: meshes are within 0.005 mm of the true surface, so clearances are good
  to about 0.01 mm.
- Speed: sweeping the demo lid through 100 positions takes about 5 ms (release build).
- `FitCheck::evaluate` gives a `FitReport`: design clearance, feature kinds (boss,
  hole, flat), predicted gap and verdict.
- `Study` holds a scene's joints and fit checks and reads/writes them as text.
- `cargo run --release -p cad-fit --example switch_enclosure` prints all of it for
  the demo.

## Shared wiring (merge together)

These touch files outside the two dedicated modules (`motion_studio.rs`,
`fit_check.rs`) and the new crate:

1. **Scene format version 15** (`cad-io`): new `study …` lines, plus `Document::study()`
   / `set_study()` in `cad-model`. If another branch also needs a new format version, agree
   on the number first.
2. **Posed bodies** (`camera.rs`, `body.wgsl`, `display_mesh.rs`):
   - `View::posed()` moves a body for drawing and picking without rebuilding it.
   - `BodyCamera` gained a `model` matrix. Any code that builds a `BodyCamera` or
     edits `body.wgsl` needs it.
3. **main.rs**:
   - study state, re-read when a scene is opened or recovered;
   - the Motion/Fit side panel branch;
   - two new `Request`s;
   - the `model_view` composition (simulation, then placement, then motion);
   - overlay lines;
   - redraw while playing.
4. **commands.rs / modeling.rs**:
   - `Request::MotionStudio` (⇧M) and `Request::FitCheck`.
   - `mac_menu.m` has no entries for these yet. Suggest View → Motion Studio
     and View → Fit Check.
5. **Done since**:
   - Cura handoff and direct G-code export (`print.rs`) are merged.
   - **Print profiles** (`print_profile.rs`): the Ender-3 with PLA or PETG, at Fine,
     Standard or Draft. Each material carries a fit `Allowance`, which Fit Check now
     uses for its verdicts.
   - **Fit coupons** (`cad_fit::coupon`): "Make fit coupon" on a saved check adds a
     plate of holes (or slots) and a bar of pegs (or tabs). It has five gaps, 0.1 mm
     apart, around the designed one, and the notch marks the tightest end. Each
     gap is verified against its label, and the coupon slices in CuraEngine.
   - **Menus**: View → Motion Studio and View → Fit Check.
6. **Still open**:
   - Study edits aren't undo steps and don't mark the file as changed.
   - The chosen print profile isn't remembered between launches.
