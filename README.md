# Plonk

**A CAD app made for the Mac.**

No subscription, no account. Your files stay on your Mac.

## Install

Plonk runs on Apple silicon Macs (M1 or newer).

### Download the macOS preview

1. Open [Plonk's GitHub Releases](https://github.com/S-DAWGS/Plonk/releases) and choose the preview you want.
2. Under **Assets**, download the ZIP ending in `-macOS-arm64.zip`. GitHub's **Source code (zip)** is not the app.
3. Unzip it, drag **Plonk.app** into **Applications**, and open it from there.

To update, quit Plonk first, then replace the app in Applications with the new copy.

The current preview isn't notarized. If macOS blocks it, you can build and install your own copy using the steps below.

### Build from source

**1. Get the tools (once).** Open Terminal and run these three lines one at a time. The CMake line needs [Homebrew](https://brew.sh).

```sh
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
brew install cmake
```

**2. Install Plonk.** In Terminal, go into this folder and run:

```sh
sh scripts/package-macos.sh && sh scripts/install-macos.sh
```

The first time takes a while (it builds the 3D geometry engine). When it's done, Plonk is in Applications and on your Dock. Open it like any other app.

**To update,** quit Plonk and run step 2 again. It's much quicker after the first time.

New here? The [user guide](docs/USER_GUIDE.md) walks you through your first part.

## Features

* **Modelling** — sketch on any face, then extrude, revolve, loft, sweep and pipe. Holes, fillets, chamfers, shells, drafts, Booleans, mirrors and patterns. Press **Tab** mid-tool to type exact sizes.
* **Design smarter** — named sizes (`wall = 2`) and sums like `wall*2` in any box, sketch constraints, and a full history with saved versions.
* **Make it real** — heat-set insert holes (M2–M6), printable threads (M3–M20), raised or cut text in your Mac's fonts, two-part molds and enclosures.
* **3D printing** — slice with CuraEngine and watch the real toolpaths build layer by layer, with time, grams and cost in S$. Plonk finds the best way up and learns your printer from a test kit.
* **Check before you print** — Fit Check, Motion Studio for hinges and sliders, section view, and stress, airflow and heat simulation.
* **Strength check** — estimate how print-layer direction affects strength. Verify critical parts with physical tests.
* **Electronics** — schematics with a circuit tester, board layout, KiCad export and Gerbers for JLCPCB. The board shows up in 3D, ready for a case. ([guide](docs/ELECTRONICS.md))
* **Scan and share** — scan real objects with an iPhone's LiDAR ([`apps/ios-scan`](apps/ios-scan/README.md)), export USDZ for AR, and animate parts.
* **Extras** — ⌘K command search, Touch mode, adjustable panel transparency, autosave with crash recovery, and STL, 3MF and STEP export.

## Made with Plonk

<img src="docs/made-with-plonk/door-button-holder.png" alt="Blue 3D-printed door button holder mounted on a black modular hose clamp" width="320">

**Door button holder** · Dec 2026

Designed in Plonk! It holds an automatic door button and
mounts onto a modular hose clamp. The first print's connector came out the
wrong size, so a bit of polymorph (mouldable plastic) fixed the fit. That's
what sparked the idea for a universal scaling tool in Plonk.

## Try it

Open any file in [`examples/`](examples): a mounting plate, threaded fits, a switch enclosure, a USB LED board and more.

| Key | Does | Key | Does |
|---|---|---|---|
| ⌘K | Search all commands | Tab | Type exact values |
| R / E / P | Rectangle, Extrude, Pull | H / L / K / W | Hole, Fillet, Chamfer, Shell |
| I / C / A | Line, circle, arc | M / T | Move, Rotate |
| N | Mirror and pattern | D | Measure |
| 1 2 3 4 | Pick sketches, edges, faces, bodies | 5 6 7 8 | Top, front, right, iso |
| ⌘D | Duplicate | ⌘Z / ⇧⌘Z | Undo / redo |

More guides: [Electronics](docs/ELECTRONICS.md) · [Threads](docs/THREADS.md) · [Print strength](docs/PRINT_STRENGTH.md) · [Motion and fit](docs/MOTION_AND_FIT.md) · [Simulation](docs/SIMULATION.md) · [Stress](docs/STRESS_ANALYSIS.md) · [Airflow](docs/AIRFLOW_ANALYSIS.md) · [Heat](docs/THERMAL.md)

### View a part straight on

Open **View plane** beside the viewport axes and choose **+X**, **−X**, **+Y**, **−Y**, **+Z**, or **−Z**. Plonk switches to a flat orthographic view and keeps your framing. Choose **Return to orbit** or drag on empty space to restore your previous projection. The sketch workplane stays where it is.

## Privacy

Plonk works offline and keeps everything on your Mac.

* No account and no cloud. Scenes, autosaves and settings live in your files and in `~/Library/Application Support/Plonk`.
* Slicing runs the CuraEngine from your own Cura install, on your Mac.
* [Local diagnostics](docs/local-diagnostics.md) record timings and outcomes only, never filenames or geometry, and never leave your Mac unless you share them.

## Contributing

Plonk is written in Rust ([why Rust?](docs/WHY_RUST.md)), one crate per part of the app:

| Crate | What it does |
|---|---|
| `cad-model` | Bodies, sketches, steps, sizes, undo |
| `cad-occt` | Exact 3D geometry through Open CASCADE |
| `cad-io` | Scene files, STL, 3MF, OBJ, DXF |
| `cad-view` | The Mac app: viewport, tools and panels |
| `cad-fit` | Fit Check, Motion Studio, inserts, enclosures |
| `cad-sim` | Stress, airflow and heat |
| `cad-motion` | Hinges and sliders |
| `cad-pcb` / `cad-sch` | Circuit boards and schematics |
| `cad-cli` | Command-line checks and exports |

To run straight from the source while you work on it:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo run --release --locked -p cad-view -- examples/parts/four-hole-mounting-plate.cadscene
```

Run the tests with `cargo test --workspace --release --locked`. [CONTRIBUTING.md](CONTRIBUTING.md) covers setup checks and when to run the Cura and Metal tests.

## License

Plonk's own source and docs are under the [MIT License](LICENSE). [Third-party components and fonts](THIRD_PARTY_NOTICES.md) keep their own licenses. The source build steps are for building your own copy, not for redistributing a packaged app.

## Credits

Designed and built by Sol. Thanks to the [Open CASCADE](https://github.com/Open-Cascade-SAS/OCCT), [egui](https://github.com/emilk/egui), [wgpu](https://wgpu.rs/) and [winit](https://github.com/rust-windowing/winit) contributors. Direct slicing uses [UltiMaker CuraEngine](https://github.com/Ultimaker/CuraEngine) from your own Cura installation.
