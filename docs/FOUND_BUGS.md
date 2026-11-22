# Findings from the example regression suite

CasCADe 0.5.1 resolves the two export and codec defects found at `8ac73d6`. The scene header still belongs on the first line.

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

**At `8ac73d6`**

Export exits successfully with 24 triangles. The reread exits 1 with `closed=false oriented=false`, despite matching the kernel volume of 14,976 mm³. Each body exports as a closed, oriented mesh by itself. The welded scene mesh uses the shared edge from (0, 0, 5) to (0, 32, 5) four times. The regression suite checks each body's mesh and the aggregate volume and records the raw scene-level topology failure.

**CasCADe 0.5.1**

The CLI and Mac app validate the serialized mesh before writing. The original bracket reports the closed-mesh requirement immediately. Combining its two bodies with Union produces a closed and oriented STL with a volume of **14,976 mm³**.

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

**At `8ac73d6`**

The first check passes with one valid 1,499.469035 mm³ solid. Normalizing writes the relative form `drilled-box 0 0 0 20 10 8 0.5 0.5 2` under the version 8 header. The reader expects eleven numbers for `drilled-box` in version 8, so the second check exits 1 with `line 3: expected box x y z width depth height`.

**CasCADe 0.5.1**

Layered scenes accept both the legacy 11-number cutter and the 9-number relative bore. The reproduction normalizes and reopens with the same bore and its layer name. The codec test also covers the version 9–12 headers.

## Scene header placement

`decode` in `crates/cad-io/src/lib.rs` reads the first line as the version header before skipping comments. Moving a gallery description above the header makes `cad-cli check` exit 1 with the supported header list. The gallery keeps the title and hand calculation immediately after the required header.
