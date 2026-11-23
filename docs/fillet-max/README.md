# Rims that should meet flush

Block 30 × 20 × 10 mm (10 mm thick in Z). Both rims of the front face (y = 0, at
z = 10 and z = 0) are rounded with the same size. They meet exactly at 5 mm.

## Where the strip came from

Measured on the Open CASCADE solid: the height of the flat front face left between
the two rounds (`OcctKernel::flat_strip`), not the drawn edge lines.

| Size on both rims | Fillet | Chamfer |
|---|---|---|
| 5 (exact meeting) | kernel refuses | kernel refuses |
| 4.99999 | strip 0.000020 mm | strip 0.000020 mm |
| 4.999 | 0.002 mm | 0.002 mm |
| 4.95 | **0.100 mm** | 0.100 mm |
| 4.9 | 0.200 mm | 0.200 mm |

Rounding one rim and then the other gives the same results as rounding both together.

- **Kernel:** Open CASCADE refuses the exact meeting, for fillets and chamfers alike.
- **Radius field:** dragging moves in 0.1 mm steps (4.9 or 5.0). The field showed
  at most 3 decimals, so 4.999998 looked like 5.000. A typed 4.95 leaves 0.1 mm.
- **Old hint:** "Largest that works" searched only to 1% and offered 4.96 mm (0.04 mm
  left with the top rim at 5 mm).
- **Preview:** not a cause. It evaluates exactly the number that Apply commits.

## The fix

- **Max** next to Radius / Distance: the largest size Open CASCADE builds on all the
  chosen edges together, found by bisection to 1e-7 mm with the same checks as
  Apply. The typed size is kept ("Requested", with a "Use … mm" button).
- The panel shows "Flat strip left", measured on the previewed solid.
- Length fields show up to 9 decimals, so a value is never displayed rounded.
- The failure hint uses the same precise search, also for chamfers and several edges.

## Results (both rims together, 5 mm requested)

| | Requested | Applied (largest verified) | Flat strip left |
|---|---|---|---|
| Fillet | 5 mm | 4.999999180 mm | 0.000001639 mm |
| Chamfer | 5 mm | 4.999992922 mm | 0.000014156 mm |

The front face still exists in the solid as that sliver; Open CASCADE won't remove
it entirely.

In the app, rounding the bottom rim after a 5 mm top rim: requested 5 mm, applied
4.999998417 mm, flat strip 0.000002 mm.

Close-ups: `before-4.95.svg` and `after-max.svg` (cross-sections at x = 15 mm; the
flat face in red). Regenerate them with:

```bash
CLOSEUP_DIR=$PWD/docs/fillet-max ~/.cargo/bin/cargo test -p cad-occt closeups -- --ignored
```
