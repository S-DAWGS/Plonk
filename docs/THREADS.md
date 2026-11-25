# Printable threads

In **Model**, select the curved face of a round shaft or pilot hole. Open
**Thread…** in the Inspector or choose **Thread** from ⌘K. The tool detects
whether the face is outside or inside the solid.

- Choose a metric coarse size from M3 through M20, or enter a custom pitch
  and major diameter. For an external thread, make the shaft at the chosen
  major diameter first. For an internal thread, use a pilot hole at or
  below the displayed recipe's minor diameter.
- Set the length, choose right-hand or left-hand, and use **Start from
  opposite end** if the lead-in belongs at the other end of the cylinder.
- The default 0.20 mm allowance is diametral. It expands the female
  profile by 0.10 mm radially. The clearance normal to a sloped flank is
  smaller, so 0.20 mm is a starting point for a fit coupon.
- The feature supports full cylindrical faces and 1–32 turns. It saves as
  a version 18 scene recipe and can be undone, removed, or resized from the
  Inspector history.

The preset diameters and pitches use the metric coarse series. The
60° profile uses printable flat crests and roots, so its fit is defined by
this recipe and the entered allowance. [ISO 261, Table 2](https://cdn.standards.iteh.ai/samples/4165/ec50482690954e82931c52fdce3bc8bb/ISO-261-1998.pdf)

## Geometry and verification

OCCT builds the groove as a closed B-rep tool from helical edges on
cylindrical surfaces. It approximates the spatial edge curves to a target
tolerance of 0.0000001 mm. Short ruled spans are sewn together, trimmed to
the requested length and Boolean-cut together with the 45° lead-in. STEP
exports use the resulting B-rep. STL exports tessellate that solid.

[The M8 fit fixture](../examples/threads/m8-fit.cadscene) contains an
M8 × 1.25 hex-head bolt with 7.5 mm of thread and a 5 mm nut. With the
default allowance, OCCT reported one valid closed solid per body and both
print meshes were manifold.

| Solid | OCCT volume | Integrated profile volume |
|---|---:|---:|
| Bolt | 747.220700 mm³ | 747.220686 mm³ |
| Nut | 510.649463 mm³ | 510.649486 mm³ |

The reference integrates the angular groove fraction at each radius,
including the lead-in. Fit Check found zero collisions at seven
quarter-turn positions, each advancing by 0.3125 mm. The minimum
whole-part mesh gap was 0.047304 mm. The aligned B-rep intersection
volume was zero. A quarter-turn without the matching axial advance
produced a collision.

Physical fit and slicer support behavior depend on the orientation,
filament, and printer. The fixture has been checked numerically.
