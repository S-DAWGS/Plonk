# Findings at 8ac73d6

Run the reproduction commands from the checkout root. They use the existing `cad-cli` commands.

## Combined STL for the original bracket fails closure

**Files**

`examples/bracket.cadscene`, `crates/cad-io/src/stl.rs` (`write_stl` and `check_stl`)

**Reproduce**

```sh
bracket_stl="$(mktemp /tmp/cascade-bracket.XXXXXX)"
~/.cargo/bin/cargo run -q -p cad-cli -- export-stl examples/bracket.cadscene "$bracket_stl"
~/.cargo/bin/cargo run -q -p cad-cli -- check-stl "$bracket_stl"
```

**Expected**

A successful export reports a closed, oriented mesh, or the exporter reports why these two touching bodies cannot be exported as one printable mesh.

**Actual**

Export exits successfully with 24 triangles. The reread exits 1 with `closed=false oriented=false`, despite matching the kernel volume of 14,976 mm³. Each body exports as a closed, oriented mesh by itself. The welded scene mesh uses the shared edge from (0, 0, 5) to (0, 32, 5) four times. The regression suite checks each body's mesh and the aggregate volume and allows the scene-level topology failure for this fixture. Combine the two bodies with Union before exporting a one-piece bracket.

## Normalizing a layered legacy drilled box writes an unreadable scene

**File**

`crates/cad-io/src/lib.rs` (`decode` and `write_body`)

**Reproduce**

```sh
layered_drill="$(mktemp /tmp/cascade-layered-drill.XXXXXX)"
cat > "$layered_drill" <<'SCENE'
cadscene 8 mm
layer 1 0 Parts
drilled-box 0 0 0 20 10 8 10 5 -1 2 10
meta 0 1 Drilled block
SCENE
~/.cargo/bin/cargo run -q -p cad-cli -- check "$layered_drill"
~/.cargo/bin/cargo run -q -p cad-cli -- normalize "$layered_drill" > "$layered_drill.normalized"
~/.cargo/bin/cargo run -q -p cad-cli -- check "$layered_drill.normalized"
```

**Expected**

The normalized version 8 scene reopens with the same drilled body and layer metadata.

**Actual**

The first check passes with one valid 1,499.469035 mm³ solid. Normalizing writes the relative form `drilled-box 0 0 0 20 10 8 0.5 0.5 2` under the version 8 header. The reader expects eleven numbers for `drilled-box` in version 8, so the second check exits 1 with `line 3: expected box x y z width depth height`. The version 8 gallery scene uses boxes to exercise layers and metadata.

## Scene header placement

`decode` in `crates/cad-io/src/lib.rs` reads the first line as the version header before skipping comments. Moving a gallery description above the header makes `cad-cli check` exit 1 with the supported header list. The gallery keeps the title and hand calculation immediately after the required header.
