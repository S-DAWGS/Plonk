# Plonk v0.1

**Plonk is a CAD app optimised for macOS.** Draw a part, check the fit, and get it ready to 3D print without jumping between apps.

No subscription and no account. Your files stay on your computer.

## What it does

**Model**
- Draw a rectangle and pull it up into a block. Push and pull any flat face.
- Sketch lines, circles, arcs, splines, rectangles and polygons on any face or on the ground.
- Extrude, revolve, loft, sweep and pipe sketches into solids.
- Holes, fillets, chamfers, shells, drafts, split, and union / subtract / intersect.
- Mirror, rows, grids and circles of copies.
- Press **Tab** while a tool runs to type exact sizes, with live dimension lines on the model.

**Design smarter**
- **Sizes:** name your numbers (`wall = 2`) and type sums like `wall*2` in any box. Link steps to a size and change it once.
- **Sketch constraints:** horizontal, vertical, parallel, perpendicular, equal, fixed lengths and radii.
- **History:** every step listed per body, with edit, remove, jump back, and saved versions.

**Make it real**
- **Heat-set insert holes** in M2 to M6, with a check that there's enough plastic around them.
- **Printable threads** for bolts and nuts, M3 to M20.
- **Text** raised or cut into any side, in your Mac's fonts.
- **Molds:** a two-part mold around any part, with pour hole, vents and alignment pins.
- **Enclosures:** screw posts, lid lips, vents and cable holes.

**3D printing**
- Slice with CuraEngine and watch the real toolpaths build layer by layer, with print time, grams and cost in S$.
- **Best way up:** tries every side on the bed and picks the one with the fewest supports.
- **Printer test kit:** print it once and Plonk learns your printer's real gaps and insert hole sizes.
- **Strength check:** how much load a printed part takes before it breaks, layer direction included.
- Export STL, 3MF and STEP, or open the part straight in Cura.

**Check before you print**
- **Fit Check** and **Motion Studio:** gaps between parts, and hinges or sliders moved through their range to find collisions.
- **Section view:** slide a cut through the model to see inside.
- **Simulation:** stress, airflow and heat inside a box.

**Electronics**
- Draw a schematic and test the circuit, with a categorised parts library and a part tester.
- Lay out the board, export to KiCad, and make Gerber files for JLCPCB.
- The board shows up in 3D, ready to design a case around.

**Scan and share**
- Scan real objects with an iPhone's LiDAR sensor (`apps/ios-scan`) and design a case around the scan.
- Export USDZ to see your model at real size in iPhone AR.
- Animate parts and play them back.

**Feels good to use**
- ⌘K to search every command.
- Touch mode for iPad-style use, adjustable panel transparency, a window that remembers its size, and autosave.

## Get started

You need an Apple silicon Mac, [Rustup](https://rustup.rs/), Xcode Command
Line Tools, and CMake on your PATH. The checkout pins Rust in
`rust-toolchain.toml`. Run from the checkout root:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo run --release --locked -p cad-view -- examples/parts/four-hole-mounting-plate.cadscene
```

The first build compiles Open CASCADE from source. Later builds can reuse
the same target directory. See [Contributing](CONTRIBUTING.md) for setup
checks, test commands, and when to run the Cura and Metal tests.

To make a proper Mac app (`Plonk.app`):

```sh
sh scripts/package-macos.sh
```

To install it in Applications and keep it in the Dock (quit Plonk first; run it
again after each update):

```sh
sh scripts/install-macos.sh
```

New to Plonk? The [user guide](docs/USER_GUIDE.md) walks you through your first part. Try the example files in [`examples/`](examples) too.

## Handy shortcuts

| Key | Does |
|---|---|
| ⌘K | Search all commands |
| Tab | Type exact values while a tool runs |
| R / E / P | Rectangle, Extrude, Pull face |
| H / L / K / W | Hole, Fillet, Chamfer, Shell |
| M / T | Move, Rotate |
| I / C / A | Sketch line, circle, arc |
| N | Mirror and pattern |
| D | Measure |
| 1 2 3 4 | Pick sketches, edges, faces or bodies |
| 5 6 7 8 | Top, front, right and iso views |
| ⌘D | Duplicate |
| ⌘Z / ⇧⌘Z | Undo / redo |

## More docs

- [User guide](docs/USER_GUIDE.md)
- [Threads](docs/THREADS.md) · [Print strength](docs/PRINT_STRENGTH.md) · [Motion and fit](docs/MOTION_AND_FIT.md)
- [Simulation](docs/SIMULATION.md) · [Stress](docs/STRESS_ANALYSIS.md) · [Airflow](docs/AIRFLOW_ANALYSIS.md) · [Heat](docs/THERMAL.md)
- [iPhone scanner](apps/ios-scan/README.md)

## How it's built

Plonk is written in Rust. Each part of the app lives in its own crate:

| Crate | What it does |
|---|---|
| `cad-model` | The model: bodies, sketches, steps, sizes, undo |
| `cad-occt` | Exact 3D geometry through Open CASCADE |
| `cad-io` | Scene files, STL, 3MF, OBJ, DXF |
| `cad-view` | The Mac app: viewport, tools and panels |
| `cad-fit` | Fit Check, Motion Studio, inserts and enclosure tools |
| `cad-sim` | Stress, airflow and heat |
| `cad-motion` | Hinges and sliders |
| `cad-pcb` / `cad-sch` | Circuit boards and schematics |
| `cad-cli` | Command-line checks and exports |

Run the tests:

```sh
cargo test --workspace --release --locked
```

## Credits

Designed and built by Sol. Plonk is built on [Open CASCADE Technology](https://dev.opencascade.org/) for its 3D geometry, with [egui](https://github.com/emilk/egui) and [wgpu](https://wgpu.rs/) for the interface and drawing.
