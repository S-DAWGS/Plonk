# Local diagnostics

Plonk stores small JSON Lines logs in the diagnostics directory inside its macOS Application Support data. Logs stay on the Mac. They contain event names, outcomes, timings and counts, not filenames, model geometry or Cura output. Operation IDs link related events within a single session file. Logs rotate at 512 KiB and retain up to eight files, including those held by live sessions. Plonk keeps working if logs cannot be written.

- `frame`: one sampled redraw per second of activity, measured on the CPU through the renderer callback. It is not GPU completion time.
- `peak_memory`: Mac process resident-memory high-water mark in bytes, sampled by the log writer during activity and at quit. It excludes the Cura child and is not a GPU memory measurement.
- `surface`: rendering errors, including surface loss, timeout and memory exhaustion. Repeated recoverable errors are rate-limited.
- `cura_preview` and `cura_slice`: worker duration and outcome for preview and G-code export.
- `scene_save` and `version_write`: separate outcomes for writing the document and keeping history. The main save can succeed even if the history copy fails.
- `scene_open`, `step_import`, `schematic_save`, `autosave` and `recovery`: local file operation outcomes. A conflict means a competing save or a file changed on disk; use Save As to keep your current edits separately.

For a performance comparison, use a release build, the same scene and window size, and the same display mode. The `frame_cost` test measures warmed CPU projection and picking, not a full frame. Use Instruments for GPU and memory profiling. Only share diagnostics you choose to share.
