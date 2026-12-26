# Contributing to Plonk

## Build on Apple silicon

Install [Rustup](https://rustup.rs/), Xcode Command Line Tools, and CMake.
Run these commands from the checkout root:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
xcode-select -p
cmake --version
rustup toolchain install --no-self-update
rustup show active-toolchain
cargo test --workspace --release --locked
```

The first build downloads the locked source dependencies and builds Open
CASCADE. Keep the same target directory for later builds. If you override
`CARGO_TARGET_DIR`, use the same directory when testing and packaging. Do
not add `--offline` on a fresh checkout unless its dependencies are cached.

Open a known-good part:

```sh
cargo run --release --locked -p cad-view -- examples/parts/four-hole-mounting-plate.cadscene
```

## Before a pull request

- Describe the behavior that changed and how you checked it. For a fix,
  include a regression test where possible.
- Keep behavior changes separate from moves and formatting-only edits.
  Coordinate before making overlapping changes in `cad-view/src/main.rs`.
- Keep existing scene files readable. When changing save or export, test
  saving, reopening and exporting a fixture, not just loading it.
- Keep the normal test suite runnable without Cura or a GPU session.
  Explain every new ignored test and keep generated output out of tracked
  fixture paths.

The Mac workflow runs the locked release suite on pull requests and manual
runs. Formatting is reported without blocking. Clippy runs on manual
workflow runs during the rollout; run it locally on the code you changed.
Format new code and avoid mixing a repository-wide format pass with other
changes.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --release --locked --all-targets
```

The workflow also runs [cargo-deny](https://github.com/EmbarkStudios/cargo-deny)
with `deny.toml`. Licenses, banned crates and crate sources must pass;
RustSec advisories are reported without blocking. When adding or upgrading
a dependency, run it locally. Use a recent cargo-deny: 0.21 reads the
current advisory database, 0.18 cannot.

```sh
cargo deny check
```

## Additional checks

For direct slicing changes, install the supported CuraEngine 5.13.0 through
UltiMaker Cura in `/Applications` or `~/Applications`, then run:

```sh
cargo test --locked --release -p cad-view 'print::tests::' -- --ignored --test-threads=1
```

For render or icon changes, run the offscreen check on a Mac with Metal:

```sh
cargo test --locked --release -p cad-view render_studio::tests::renders_the_native_icon_part -- --exact --ignored
```

Do not run every ignored test together; some intentionally generate
example files. Before distributing a package, test a clean app launch,
then sketch, extrude, save, reopen, and export a part on a test Mac.
