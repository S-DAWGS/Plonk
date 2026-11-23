# Export face as DXF

Click a flat face (Face selection, key 3), then choose **File → Export face as DXF…**
or search "dxf" in ⌘K. The outer perimeter and every hole go into a DXF, drawn in the
face's own plane at 1:1 in millimetres:

- **Geometry:** lines, arcs and circles are read exactly from the Open CASCADE
  B-rep, not from the display mesh.
- **Layers:** the outline goes on layer `OUTLINE`, the holes on layer `HOLES`.
- **Units:** R12 ASCII DXF with `$INSUNITS` = 4 (mm).
- **Position:** the drawing's X axis runs along the outline's longest straight edge,
  so a tilted or turned part still lies square on the sheet. The lower-left corner is
  at (0, 0).
- **Unsupported curves:** if any edge is something else (an ellipse, a spline, ...),
  nothing is written. Those edges turn red in the viewport and the status line says
  what they are and why.

From Terminal:

```bash
cad-cli export-face-dxf SCENE BODY NX NY NZ OUT.dxf
```

This writes the flat face of body BODY (counting from 1) whose outward normal points
along (NX, NY, NZ).

## Test: 60 × 40 mm mounting plate, four Ø4 mm holes 5 mm from the edges

Fixtures are in `examples/fixtures/`:

| Fixture | What it is |
|---|---|
| `mounting-plate.cadscene` | Flat 60 × 40 × 3 mm plate with four Ø4 through-holes. |
| `mounting-plate-tilted.cadscene` | The same plate turned 30° about X, then 20° about Z, then lifted 15 mm. |
| `mounting-plate-rounded.cadscene` | The flat plate with 5 mm rounded corners, to exercise arcs. |

The DXFs here were measured with FreeCAD 1.1.3's own DXF importer (`Import.readDXF`),
which shares no code with CasCADe (`measure_freecad.py`). The full output is in
`measurements.txt`.

| | Flat | Tilted | Rounded corners |
|---|---|---|---|
| Outline size | 60.000000000 × 40.000000000 mm | 60.000000000 × 40.000000000 mm | 60.000000000 × 40.000000000 mm |
| Perimeter | 200.000000000 mm | 200.000000000 mm | 191.415926536 mm (= 200 − 40 + 10π) |
| Hole diameters | 4 × 4.000000000 mm | 4 × 4.000000000 mm | 4 × 4.000000000 mm |
| Hole to nearest edges | 5.000000000 mm each way | 5.000000000 mm each way | 5.000000000 mm each way |
| Centre spacing | 50.000000000 × 30.000000000 mm | 50.000000000 × 30.000000000 mm | 50.000000000 × 30.000000000 mm |

In the app, exporting the tilted plate's top face gave a file byte-identical to
`mounting-plate-tilted-top.dxf`. A spline-shaped part was refused, with its four
Bézier edges shown in red.

To measure again:

```bash
/Applications/FreeCAD.app/Contents/Resources/bin/freecadcmd -c "DXF='docs/face-dxf/mounting-plate-tilted-top.dxf'; exec(open('docs/face-dxf/measure_freecad.py').read())"
```
