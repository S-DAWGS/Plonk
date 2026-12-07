# Security

Plonk is a desktop app with no server, account or network connection. Its main risk is opening a file someone else made, so that's where its checks are.

## Reporting a problem

Please report security problems privately, not in a public issue. On GitHub, use **Report a vulnerability** on the repository's Security tab. Include the Plonk version, your macOS version, and how to reproduce it. Please don't share a harmful file publicly.

Fixes go to the `main` branch. There are no older supported releases yet.

## What Plonk protects against

- **Large or deeply nested files.** Scene files over 256 MB, more than 128 MB of imported STEP text, or Booleans nested more than 64 deep are refused before any geometry work starts. Standalone DXF and schematic files are capped at 16 MiB, KiCad boards at 32 MiB (with a separate nesting limit), and optional scan metadata at 64 KiB.
- **Lost work.** Saves write to a temporary file first and swap it in, so a crash never leaves a half-written scene. Autosaves are kept for recovery, and another Plonk window can't recover or delete work that's still open.
- **Stuck slicing.** CuraEngine runs from your own Cura install, on your Mac, with time limits. A slice that runs too long is stopped.

## What stays on your Mac

- Scenes, autosaves, settings and [local diagnostics](docs/local-diagnostics.md) are stored in your files and in `~/Library/Application Support/Plonk`.
- Diagnostics record timings and outcomes, never filenames or geometry. Share them only if you choose to.

## Good habits

- Open files from people you trust. In particular, STEP import passes files to the native Open CASCADE parser in the app process; the scene-file limits do not isolate that parser.
- Keep macOS and Cura up to date.
