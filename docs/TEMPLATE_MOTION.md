# Template motion

Open a template from File → New from Template. Click a moving body in Body or Face mode to open it. Click again to close it, or use Open all and Close all.

A scene can mark a body with a motion parameter. Body references use the same # numbering as other scene parameters.

```text
param motion #1 slide 0 -1 0 134
param motion #1 hinge 0 0 1 6.3 0 40 -100
```

The slide takes an axis and a distance in millimetres. The hinge takes an axis, a pivot in scene coordinates and an angle in degrees. Axes are normalized. The scene geometry is the closed position. Motion is a viewport preview and does not change the saved geometry or exported parts.

GRIDHAUS uses its existing drawer keyframes. Hinged door demonstrates a pivoted motion.
