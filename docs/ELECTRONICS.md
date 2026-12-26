# Electronics

Draw a circuit, test it, lay it out on a board and see the board in 3D,
ready for a case. Open **Electronics → Schematic** (or press F8). **← 3D
Design** goes back to modelling.

## Adding parts

Press **A** over the sheet, or click **+ Add part**. Type a part name
("esp32"), an everyday word ("thermometer", "float", "buck") or a pin
name ("SDA" finds the PCA9685). Pick with ↑ ↓ and press Enter: the part
lands where the pointer was.

The library on the right is sorted into shelves: resistors and
capacitors, LEDs, diodes and transistors, chips and boards, sensors,
motors/pumps/heaters, and connectors and power. Every part has its real
pins and its real size, so it comes out the right size on the board and
in 3D.

When a named module is selected on the board, Plonk compares its pin names
and order with other named modules on the board. A different pin count, an
unnamed pin, or a different name at the same pin position is shown in the
part details. This is a quick check before layout; it does not prove that two
connectors physically mate or that their electrical ratings are suitable.

## Connector fit in an enclosure

In **3D Design → Enclosure tools → Cable openings**, choose **Rectangle** and
set the opening size. The **Connector fit** section compares that opening with
the selected connector's library courtyard (its board footprint envelope) and
shows the per-side clearance or interference. The comparison assumes the
connector is centred and aligned with the opening; rotate the part or opening
as needed, and leave extra room for the physical plug and printing tolerances.

The film developer parts are all in there too: ESP32-WROOM-32 DevKitC,
PCA9685 servo driver, MG90S servo, JGA25-370 gear motor, Pololu TB6612FNG
carrier, R385 pump, 12 V heater, 30 A and D4184 MOSFET modules, DS18B20
probe, A3144 hall sensor, Mean Well LRS-200-12, XL4015 buck converter,
inline fuse and a through-hole resistor.

## Editing

- **Drag** a part to move it. Its wires follow and bend around other
  pins, so moving never joins nets by accident.
- **R** turns the selected part, **F** flips it. If a turn would join
  wires that aren't connected, the wires switch to net labels instead;
  if that still can't work, Plonk refuses and says why.
- **⌫** removes the selected part or wire, **⌘D** duplicates, **⌘Z** and
  **⇧⌘Z** undo and redo.
- **Arrow keys** nudge the selected part by one grid step, or five with
  Shift.

Click a part to see its card: what it is, its size, its ratings, whether
**Test circuit** checks it, and every pin with the net it's on.

### Used for

Give any part a **Used for** name on its card, such as "Fixer pump" or
"Dev tank valve". The name shows under the part on the sheet, in the parts
list, in the board's KiCad file (as a "Used for" property) and on the part's
3D block ("PS1 · 12 V supply (12V)").

## Wires

Press **W** for the wire tool.

| Key | While drawing a wire |
|---|---|
| Click | Start, then add a bend |
| Space | Swap which way the next corner goes |
| ⌫ | Take back the last bend |
| Enter or double-click | Finish (clicking a pin or a wire also finishes) |
| Esc | Cancel the wire |

You can still press on one pin and let go on another for a quick wire.

Wires that cross without connecting hop over each other with a small
bridge. Wherever wires do join there's a dot: at a T, where three or more
wire ends meet, or where you placed a junction with **J**. A crossing with
a dot is joined; a crossing with a bridge isn't.

In **Select**, click a wire to trace its net in amber, including branches
and pins connected by matching labels. You can also hover over a pin in
a part's card to trace its net. Click empty space to clear a wire trace.

### Colours

Click a wire and pick a colour on its card. The colour goes on the whole
connection, so a net is never half one colour and half another, and wires
you add to it later take its colour. **Clear** puts it back.

**Auto colours** (toolbar, or **C**) colours everything else by name:
ground grey, power warm (12 V red, 5 V orange, 3.3 V yellow, VCC and
friends red), and each signal its own colour, the same one every time.
Colours you picked yourself win.

## Parts list

The **Parts list** tab counts everything by part and value ("8× MG90S
servo"), with each part's Used for name. **Copy as text** gives
tab-separated text that pastes straight into Numbers, Excel or Google
Sheets. **Save CSV…** saves the same grouped list as a `.csv` file, ready to
open in Numbers or share. Give a part a **Price (SGD)** on its card and the Parts list
shows the total for 1, 5 or 10 boards (parts left off the board are
skipped). Prices are saved as `price` lines, only when used, so older
versions of Plonk can't open schematics that have prices.
The list also estimates jumper wire as 10 cm per pin-to-pin connection on a breadboard; schematic path length is shown in grid units.

## Test circuit

**⚡ Test circuit** (or **T**) works out the DC voltage on every net and
checks each part against its ratings. Click a button symbol to press it
while testing. Parts the test can't model yet are listed on their card as
"Test circuit leaves this part out for now". Under the verdict, enter a
battery capacity (mAh) and how much of the time the circuit is on (%) to see
roughly how long it runs, like "About 18 h (110 mA average)".

LED symbols show a minus mark at the cathode. If the test finds the anode
below the cathode, the LED card warns that the LED is reversed and will stay
off; flip the symbol or swap its wires.

The **RC step response** calculator estimates how quickly a first-order RC
filter responds after a voltage step. Enter resistance in ohms and capacitance
in farads; it shows the time constant (τ = RC) and the estimated time to settle
within 1% of the final voltage (about 4.6τ). This is an ideal estimate and
does not infer component connections or include source and load resistance.

Enter a battery's **Internal resistance** in ohms to estimate voltage sag
under the simulated supply current. Plonk shows the voltage drop and estimated
loaded voltage using `V = I × R`; set the supply symbol's voltage to see the
loaded voltage. This is a simple estimate and does not model battery chemistry,
state of charge, wiring resistance or current limiting.

The test also estimates load current by net from its simulated part currents
and compares it with a supply's known current rating. Parts without a known
current rating are named in the summary; unknown ratings are not guessed.
This is a steady-state estimate, not a motor startup or stall-current check.

The test also gives a reminder when a chip or microcontroller with labelled
supply and ground pins has no capacitor connected across those nets. Place a
small ceramic capacitor near the chip (100 nF is a common starting point),
with one side on its supply net and the other on ground. This is a schematic
check; it does not measure physical distance or replace the chip's datasheet.

The **Lead pair** estimate uses the simulated supply current plus the one-way
cable length and copper conductor area you enter. It includes both outgoing
and return leads, so it reports the estimated round-trip resistance and voltage
drop. This is a copper-only estimate; connectors and other cable losses are
not included.

In **Multimeter**, choose **Red probe** and click a pin, then choose **Black probe** and click another pin to see the voltage between them. Press a button on the sheet to see the reading change, or click **Clear probes** to start over.

Electrical checks also compare the labelled power and ground nets on barrel jacks, USB-C power connectors, JST-PH two-pin connectors and two-pin terminal blocks with their common pin assignments. A clear reversal is shown in the checks list before sending the design to the board. Unlabelled and signal nets are left alone, so label connector nets (for example `5V` and `GND`) to get this check.

An LED's card has an **LED resistor** helper: set the supply, the LED's drop (it starts from the colour in the LED's value) and the current, and it picks the next E12 resistor up, with its colour bands and power rating. If a resistor is wired in series with the LED, one button sets its value (one undo).

The **Battery pack sizer** in **Test circuit** estimates pack voltage, amp-hours and watt-hours from one cell's voltage and capacity plus the series (S) and parallel (P) counts. Enter capacity in mAh per cell. These are nominal figures; real cell voltage and usable capacity vary with chemistry, load and state of charge.
Sensor, switch and chip cards also have a **Pull-up estimate** for I²C lines
and long button leads. Enter the supply voltage, input-high threshold,
input leakage and total bus capacitance. Plonk suggests the largest E12
resistor that stays within the leakage limit, then estimates its 30–70% RC
rise time. Treat this as a first pass: check the device's sink-current
rating and the bus timing limit before wiring it up.

The schematic sidebar also has a **Voltage divider** helper. Enter the supply and target output to see the unloaded divider voltage and three nearby E12 resistor pairs. Rtop goes from supply to output; Rbottom goes from output to ground. A connected load changes the output voltage, so use this as a starting point and account for the load when choosing values.

The helper estimates resistor heat from the rounded resistor value and actual current, then checks it against a simple 1/4 W rating. It warns when the estimate is over that rating; use a resistor with a higher stated rating for that circuit. Treat this as a guide, and check the actual part's datasheet, especially for small surface-mount resistors.

## Board and 3D

### Export a wiring list

In the **Schematic** toolbar, choose **Export netlist CSV…** and save the
file. It contains one row per connected pin with the net name, part reference
and pin number, ready to use as a wire-label or breadboard-build checklist.
Rows are sorted by net, part and pin. Fields containing commas, quotes or
line breaks are escaped using standard CSV quoting. Unconnected pins are not
included.

**Send to board →** puts every part on the circuit board and wires up the
pads. The first time, the parts are laid out in neat rows with connected
parts side by side. Parts added later go on biggest first, so the small
ones fill the gaps. If
the board is a plain rectangle and a part doesn't fit, the board grows to
fit and the status line says the new size. A board with a shaped outline is
left alone, and Plonk tells you which part has no room.

**Show in 3D** does the same, then opens the 3D Design view with the board
built: the board with its holes, and every part as a block at its real
size on the **Circuit board** layer.

From the **Board** tab you can route tracks and export Gerbers and
assembly files for JLCPCB. Drag a part's body to move it, whichever tool is
on; dragging from a pad still starts a track.

To take a part off the board, select it and press **⌫** (or Delete), or
right-click it → **Remove from board**. Tracks that only led to it go too
(a track that another one joins part-way along is only cut back to that
join, so the other parts stay connected), and ⌘Z puts it all back. A part from the schematic stays in the schematic,
left off the board: Send to board won't put it back. It's listed under
**Left off the board** in the Board tab; **Put back** returns it. In the
schematic, the part card's **On the board** box does the same.

Schematics with parts left off the board won't open in older versions of
Plonk.

The board shows what each part is for (its **Used for** name) under the
part, and in the part's card.

### Tidy

**Tidy** is on both the schematic and the board toolbar:

- **Spread out**: even rows across the space, connected parts side by side.
- **Compact**: parts packed close together in one block.

On the schematic, the wires are redrawn after the parts move. Every
connection stays exactly the same (Plonk checks), and colours, labels and
Used for names are kept. Where a clean wire can't be drawn, the two ends
get matching net labels instead. On the board, tracks are cleared if parts
move, since they'd no longer reach. Either way it's one step to undo.

On the board there's also **Tidy wiring**. It clears every track and via
and routes each connection again, so no tracks overlap. Parts stay where
they are. If a connection can't fit, the status line names it: move a part
to make room, or Spread out, and try again. One undo brings the old tracks
back.

### Using the board with your model

Select a board part to see its **Pin pitch** in the part details. This is the
smallest distance between two pad centres, which is handy for checking a
connector against a hand-built part. Footprints without two distinct pad
centres do not show a pitch.

In 3D, moving or turning the **Board** itself takes every part along, so
you can drop it into a case in one go. It keeps that place when you edit
the board later.

Moving a **part** moves just that part, sliding along the board, and
turning it about the board's up axis turns it on the spot. The board in
the Board tab follows, so you can keep moving parts there too. Tilting a
part off the board isn't possible, so that turns the whole board instead,
and a move straight up or down off the board leaves the part where it is.
Tracks stay put when a part moves; use Tidy wiring to reroute them.
Board edits keep KiCad-only items such as copper zones and silkscreen text in the exported board.

To cut a pocket for the board, join it to something, or export it, use
**Layers → Circuit board → Copy board as one part**. That adds the board
and all its parts as one ordinary solid on the Parts layer. The live board
stays as it is.

## Shortcuts

Press **?** on the sheet for this list.

| Key | Does |
|---|---|
| A | Add a part |
| V | Select and move |
| W | Draw a wire |
| L | Name a net with a label |
| J | Add or remove a junction dot |
| P | Place the library part |
| H | Pan (right- or middle-drag pans in any tool) |
| R / F | Turn / flip the selected part |
| ⌫ | Remove the selected part or wire |
| ← → ↑ ↓ | Nudge the selected part (Shift: 5×) |
| T | Test the circuit |
| C | Auto colours on or off |
| + / − / 0 | Zoom in / out / fit |
| Esc | Cancel, then deselect |
| ⌘Z ⇧⌘Z ⌘D ⌘S ⌘O | Undo, redo, duplicate, save the scene, import a schematic |

## Files

Your 3D design, circuit board and schematic all live in one file, the
`.cadscene`. ⌘S in any workspace saves all three, and autosave, version
history and save on quit cover the schematic too. The scene shows the
unsaved dot as soon as you change the schematic.

Opening an older scene with a schematic file of the same name next to it
(for example `Lamp.cadscene` and `Lamp.cassch`) brings that schematic in
once and says so on the status line. Save the scene to keep it inside.
The old `.cassch` file is left where it is.

In the Schematic toolbar, **Import…** brings in a `.cassch` file and
**Export…** saves the schematic on its own as a `.cassch` file, for
sharing. When you import a KiCad board or a Plonk schematic, the status
line lists any references renamed to fix duplicates or replace question
marks.

A scene with a schematic inside is saved as format 20; older versions of
Plonk can't open it. Use Export… to give someone on an older version just
the schematic. In a `.cassch` file, turned parts, Used for names and wire
colours are written only when you use them, so a plain schematic still
opens in older versions.

## Checking component spacing

In the PCB Board editor, use the **courtyard spacing** control in the right
panel to set the minimum gap in millimetres. Component pairs below that value
appear in the Close courtyards list, ordered from the smallest gap upward, and
their closest points are marked in red on the board. Touching or overlapping
courtyards are reported as a 0 mm gap. This check uses each footprint's
courtyard outline (or skips it when the footprint has none) and is a placement
aid for hand assembly, not a substitute for electrical clearance checks.
