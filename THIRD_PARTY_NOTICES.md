# Third-party notices

Plonk's original source and documentation are MIT-licensed. Third-party
software, fonts, and materials retain their own licenses. This file describes
the source checkout; it is not the complete notice bundle for an executable.

## Geometry and interface

- [Open CASCADE Technology 7.8.1](https://github.com/Open-Cascade-SAS/OCCT/tree/V7_8_1)
  by Open Cascade SAS and contributors provides the geometry kernel. Cargo
  obtains its source via [occt-sys 7.8.1](https://crates.io/crates/occt-sys/7.8.1).
  See [LGPL 2.1](https://github.com/Open-Cascade-SAS/OCCT/blob/V7_8_1/LICENSE_LGPL_21.txt)
  and the [Open CASCADE exception](https://github.com/Open-Cascade-SAS/OCCT/blob/V7_8_1/OCCT_LGPL_EXCEPTION.txt).
  Plonk's standard macOS build links OCCT statically.
- [egui](https://github.com/emilk/egui), [wgpu](https://github.com/gfx-rs/wgpu),
  and [winit](https://github.com/rust-windowing/winit) provide the interface,
  renderer, and window and input handling. See the locked crate versions in
  [Cargo.lock](Cargo.lock) and the corresponding upstream notices.
- The egui rendering dependency epaint includes default fonts with separate
  notices: Hack, Noto Emoji, Ubuntu Light, and the emoji icon font. See the
  [notices in the epaint 0.27.2 source package](https://docs.rs/crate/epaint/0.27.2/source/fonts/).
  Plonk can also use fonts already installed by macOS; it does not ship
  copies of those system fonts.
- The optional kernel probe can use [Truck](https://github.com/ricosjp/truck)
  (Apache-2.0) and the [opencascade Rust bindings](https://crates.io/crates/opencascade).
  These probe dependencies are separate from the shipped Plonk app.

## Printing, electronics, and the iPhone companion

- [UltiMaker CuraEngine](https://github.com/Ultimaker/CuraEngine/blob/main/LICENSE)
  (AGPL-3.0) is invoked as a separate executable from the user's Cura
  installation. Plonk does not bundle Cura, CuraEngine, or Cura's printer presets.
- Plonk reads and writes KiCad interchange files and uses standard KiCad
  footprint names. Any material taken from the official
  [KiCad libraries](https://www.kicad.org/libraries/license/) retains those terms.
- The iPhone scanner uses Apple's ARKit and RealityKit frameworks provided
  by the platform SDK.

## Before distributing a binary

Review the exact artifact, its native libraries, and the notices for the Rust
crates and embedded fonts it actually includes. The MIT license does not
replace the Open CASCADE license. For the statically linked Mac build, verify
the applicable [LGPL 2.1 section 6 requirements](https://github.com/Open-Cascade-SAS/OCCT/blob/V7_8_1/LICENSE_LGPL_21.txt#L1586),
including the notices, corresponding source, and a working way to rebuild or
relink against a modified OCCT library. The local packaging script is not a
complete public binary distribution bundle.
