"""Measure a face DXF with FreeCAD's own DXF importer (independent of CasCADe).

Run:  /Applications/FreeCAD.app/Contents/Resources/bin/freecadcmd -c \
        "DXF='docs/face-dxf/mounting-plate-top.dxf'; exec(open('docs/face-dxf/measure_freecad.py').read())"
"""
import FreeCAD
import Import
import Part

doc = FreeCAD.newDocument("measure")
Import.readDXF(DXF, doc.Name)
doc.recompute()
edges = [e for o in doc.Objects if hasattr(o, "Shape") for e in o.Shape.Edges]
circles, others = [], []
for e in edges:
    curve = e.Curve
    if isinstance(curve, Part.Circle) and e.isClosed():
        circles.append(e)
    else:
        others.append(e)
perimeter = sum(e.Length for e in others)
box = Part.Compound(others).BoundBox
print(f"file: {DXF}")
print(f"reader: FreeCAD {'.'.join(FreeCAD.Version()[:3])} Import.readDXF")
print(f"outline: {len(others)} edges, kinds {sorted({type(e.Curve).__name__ for e in others})}")
print(f"outline size: {box.XLength:.9f} x {box.YLength:.9f} mm")
print(f"perimeter: {perimeter:.9f} mm (expected 200)")
for i, c in enumerate(sorted(circles, key=lambda c: (round(c.Curve.Center.y, 6), c.Curve.Center.x))):
    centre = c.Curve.Center
    print(
        f"hole {i + 1}: diameter {2 * c.Curve.Radius:.9f} mm, centre ({centre.x:.9f}, {centre.y:.9f}),"
        f" edge distances x {centre.x - box.XMin:.9f} / {box.XMax - centre.x:.9f},"
        f" y {centre.y - box.YMin:.9f} / {box.YMax - centre.y:.9f}"
    )
xs = sorted(c.Curve.Center.x for c in circles)
ys = sorted(c.Curve.Center.y for c in circles)
print(f"hole centre spacing: {xs[-1] - xs[0]:.9f} x {ys[-1] - ys[0]:.9f} mm (expected 50 x 30)")
