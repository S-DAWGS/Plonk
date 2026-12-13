# Heat estimate

**Simulate → Heat** estimates how hot a printed enclosure and the parts inside it
get, while you edit. It answers "is this safe?", not "exactly how hot?".

## Using it

1. Open a scene with a box, for example `examples/switch-enclosure.cadscene`.
2. **Simulate → Heat.** Each body is marked **Box** (its walls), **Inside**
   (a part in the box) or **Ignore**. The biggest body, and anything about as
   wide (a lid), starts as Box.
3. Type each Inside part's power in watts. Take it from the datasheet: a
   regulator drops `(V_in − V_out) × current`, and a microcontroller board is
   usually 0.1–0.5 W.
4. Set the room temperature (30 °C by default), vents, fan and wind.
   - **Vents** only move air when some are higher than others: warm air leaves
     at the top and cool air comes in at the bottom (the chimney effect). Enter
     the total open area of each and how far apart they are in height.
   - **Fan** in CFM, as printed on the fan.
   - **Wind outside:** after an Airflow run, a button offers that run's speed.
5. Read the results. The panel shows:
   - the air, the wall (inside and outside) and every part, in °C, also labelled
     on the parts in the viewport;
   - where the heat leaves: air on the walls, infrared, vents and fan;
   - a warning when the inside comes within 10 °C of where the print material
     softens, or passes it (PLA about 55 °C, PETG about 70 °C, taken from the
     print profile's material);
   - a warning when a part passes 125 °C;
   - the warm-up and cool-down chart, and how long the box takes to warm up and
     to lose its heat.
   - Set **Part temperature limit** to see when the hottest part is estimated to reach it after switch-on, marked on the warm-up curve.

## How it works

The box becomes a small heat network, solved like an electric circuit:
temperature is voltage, heat flow is current, each wall or air film is a
resistor and each part's heat storage is a capacitor (`cad-sim/src/thermal.rs`).

| Path | Formula |
| --- | --- |
| Part → inside air | Still-air convection on a vertical surface, h = 1.42 (ΔT / L)^¼ W/m²·K |
| Part → walls | Infrared, ε = 0.9 |
| Air → wall → outside | The same convection, then conduction through the wall, k·A / t |
| Outside wall → room | Still-air convection combined with wind (h = 3.85 √(v / L)), plus infrared |
| Vents | Chimney flow Q = 0.6 · A · √(2 g H ΔT / T); a fan's flow is added |

The film coefficients depend on the temperatures, so the steady answer is
re-solved until it stops changing. Warm-up and cool-down step through time with
implicit Euler, which stays stable for any step size.

Measured from the model: the box's outside size and area (from its bounds),
wall thickness (wall volume ÷ outside area), air volume, and each part's
surface area, height and heat capacity (volume × 1.7 MJ/m³·K).

## Checks

`cargo test -p cad-sim thermal` and `cargo test -p cad-view thermal`:

- one heater and one wall: the settled temperature and the 63.2% point after one
  time constant match the hand answer;
- resistances in a row add up;
- all the heat that goes in comes out (convection + infrared + airflow = power,
  to 10⁻⁶ W), and heat always runs from hot to cold;
- a small sealed box sheds 8–14 W/m²·K from its outside surface, about half of
  it as infrared, the usual range for small boxes in still air;
- vents, a fan and wind each cool it, and vents with no height between them do
  nothing;
- warm-up ends where the steady answer says, and cool-down returns to the room;
- on the switch enclosure the box and knob are sorted correctly, the 2 mm walls
  measure as 1.8–3.5 mm, and PETG walls come out slightly cooler than PLA.

In the app, the switch enclosure with a 1 W knob in a 30 °C room gives:

| Case | Inside air | Notes |
| --- | ---: | --- |
| Sealed | 48.1 °C | Within 10 °C of PLA softening |
| 60 mm² low and high vents, 15 mm apart | 46.7 °C | 0.19 L/min, 6% of the heat |
| 10 W, sealed | 126 °C | PLA softening warning |

The box reaches 90% of its rise after about 10 minutes, and has lost 90% of it
about 12 minutes after switching off.

## Limits

- Expect the temperature **rise** within about ±30%.
- Parts lose heat only into the air and by infrared. Real parts pass most of
  their heat into the circuit board, so a small hot part reads far too hot until
  its board (or a heatsink) is modelled as an Inside body. The panel warns
  above 125 °C.
- The air inside is one temperature. Hot spots and air swirling inside the box
  are for the detailed 3D model (`convection.rs`).
- Walls are treated as solid plastic. Sparse infill insulates more.
- Outside wind is a single speed along the walls, not the Airflow field itself.
