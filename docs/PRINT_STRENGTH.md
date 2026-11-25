# Print strength

In **Simulate → Stress**, pick a face to clamp and a different face for the
load. Enter the total force in N and set its direction. Choose **3D print**.
Material and layer height follow the active print profile. Set the infill,
perimeter count, top and bottom layer count, and bed orientation to match your
slice. Defaults are 20% infill, two 0.4 mm perimeter lines, four skin layers,
and +Z build direction. These controls change the analysis. The print profile
controls the slice separately.

Use **Pick bed face** to choose the side resting on the bed, or enter a bed
axis or angles. Increasing grid resolution improves the representation of
thin features and holes. The solver reports when the grid misses a face or
disconnects the solid. Compare the gridded volume to the CAD volume.

**Solve stress** runs the current orientation and a second solve with the
bed tilt increased by 90° at the same yaw. Both use the same CAD geometry,
support and load direction in part coordinates. Results include the
force-direction displacement, estimated first failure, and factor of safety at
the applied load. Toggle **Deformed outline** and pick a scale to see the
motion exaggerated over the original shape. **von Mises** and **Tension**
show stress in MPa. The **Layer tension** map highlights regions above their
local bond limit. The gold marker shows the predicted first-failure cell.
A pink marker shows where the layer split check is highest when it exceeds the
bond limit.

## Material properties

| Printed filament | XY modulus | Z modulus | XY tensile strength | Default through-layer limit |
|---|---:|---:|---:|---:|
| PLA | 2,636 MPa | 2,000 MPa (assumed) | 46.6 MPa | 28.0 MPa |
| PETG | 1,472 MPa | 1,087 MPa | 31.9 MPa | 19.1 MPa |

- PLA XY inputs are from the 100%-infill printed coupons in the PolyLite PLA
  technical data sheet. Z modulus is an engineering assumption for this
  default, about 76% of the listed XY modulus. [PolyLite PLA TDS](https://www.poly-maker.jp/download/TDS/PolyLite_PLA_TDS_EN_V4.pdf)
- PETG XY and Z moduli and XY strength come from printed PolyLite PETG
  coupons. Its reported Z strength was 13.4 MPa (42% of XY). The PLA sheet
  reports 43.5 MPa (93% of XY). Bond strength varies with filament, printer
  and process, including outside the nominal 50–70% range. The model starts
  at 60% as a generic scenario. Enter a measured Z/XY ratio when available.
  [PolyLite PETG TDS](https://www.impresoras3d.com/wp-content/uploads/2025/02/Ficha-tecnica-PETG-PolyLite-Polymaker.pdf)
- Poisson and shear properties are modelling assumptions. The in-plane Poisson
  ratio is 0.30 and the cross couplings are reciprocal. In-plane shear is
  (E_{XY}/2.6); across-plane shear is (E_Z/2.6).

## Model and limits

CAD surface intersections seed a regular grid. Occupied cells are split
into six linear tetrahedra each. Near the surface, the equivalent solid skin
thickness goes from perimeter count × line width on vertical walls to skin
layer count × layer height on bed-facing and top surfaces. The transition
uses the squared cosine of the angle from surface normal to build axis. The
solver estimates the skin fraction of each voxel, including walls narrower
than one voxel and surfaces inside holes. For infill fraction (f), core
stiffness scales by (f^2) and core strength by (f). Mixed cells blend skin
and core by their volumes. These are homogenized approximations. The solver
supports 5–100% infill and does not resolve the slicer's individual paths.

The failure index compares local in-layer principal stress magnitude to the XY
limit, positive through-layer normal stress to the bond limit, negative
through-layer stress to the XY limit, and resultant out-of-plane shear to
the bond limit divided by (sqrt{3}). The compression and shear limits are
proxies. The first failure estimate scales the applied load by the reciprocal
of the highest element index. The separate layer split check uses only
positive normal stress across the layers. Von Mises is a display field for
comparing stress across the part. It does not drive the printed material's
failure estimate.

The model covers small-strain static loads. It does not simulate
crack growth, buckling, fatigue, creep, large deflections, or layer-by-layer
printing defects. Peak stresses near pointy features and restraints can be
mesh-sensitive. Use physical tests of the actual print to validate material
strength and fit a bond ratio. A chosen orientation can change support and bed
adhesion requirements when sliced.


## Numerical checks

| Fixture | Result |
|---|---|
| 100 × 10 × 10 mm isotropic cantilever, 10 N | 96 cells along the span and 57,600 tetrahedra gave 0.019151 mm deflection vs 0.020000 mm from $FL^3/(3EI)$, a 4.25% error. At 40 cells the error was 20.67%. |
| 60 × 12 × 10 mm PLA cantilever, 50 N, 20% infill | Predicted onset was 73.48 N with build Z and 45.08 N with build X. Peak normal layer tension was 0.314× and 1.109× of the respective local bond limits. |
| Extra material on the same PLA fixture with build Z | Deflection fell from 2.923 mm to 2.392 mm with four walls, and to 1.255 mm with 100% infill and two walls. |
| Drilled PETG block, 0.28 mm layers | Grid volume was 1,496.000 mm³ versus the analytical 1,499.469 mm³ (0.23% low). The bore remained empty and the support reaction balanced the 30 N load. |

These are numerical comparisons. The force estimates have yet to be checked
against failure loads from physical prints.
