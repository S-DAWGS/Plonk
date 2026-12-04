# Native scene render checks

The P is an extruded editable CAD scene. The drilled block is a separate fixture.

Build from this worktree:
    CARGO_TARGET_DIR="$HOME/PROJECTS/cad-workbench-drill-fillet-stl/target" cargo build -p cad-view --release

Render without opening a window:
    cad-view --render render-fixtures/plonk-p.cadscene plonk-p-top.png --view top --background F18B68 --body 262A30 --size 1024
    cad-view --render render-fixtures/drilled-block.cadscene drilled.png --view iso --background transparent --body 262A30 --size 512

The offscreen image shares the viewport's wgpu body shader and ignores all UI,
grid, sketches, construction lines, selections, simulation and X-ray overlays.
Top and isometric camera views are orthographic. Default size is 1024 square;
default face colours are the theme's direction colours and background is dark.
Explicit colours are hexadecimal sRGB. Transparent backgrounds support antialiased
edges and straight-alpha PNG. Render dimensions are bounded at 4096 pixels.
