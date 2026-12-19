# GRIDHAUS drawer cell

Choose **File → New from Template → GRIDHAUS drawer cell**. The template panel
controls width, height, depth, drawer count, pull style and open amount.
Width snaps to 120 mm and height to 80 mm. The default is 120 × 80 × 200 mm.

Choose **Animate → Play open cycle** to preview all drawers together. Each
drawer travels 67% of the depth in one second and returns in one second.
The timeline can also be scrubbed. The open amount slider sets the saved
geometry's position from closed to fully extended.

The carcass has 6 mm walls and a 6 mm back, with Ø6.3 × 4.2 mm blind magnet
ports on both sides. Rails are part of the carcass and the drawer grooves
allow 0.3 mm clearance. The overlay fronts have 2 mm edge reveals and a
3 mm front fillet. The scoop is cut into the top edge. The bar option is
integral to the drawer solid and shown in brass colour in the viewport.
Separate hardware export and multi-material assignment are not provided.

The template has been checked in the geometry kernel. Print fit, strength
and magnet retention have not been verified physically. Larger sizes can
exceed a 240 mm print bed. Split or resize those parts before printing.

For a development build, `templates/` is read directly. The macOS packaging
script copies these scenes into the app's Resources folder.
