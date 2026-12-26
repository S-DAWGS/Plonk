# What's New

How this file works: a group is a line starting with `## `. An item is a line starting
with `### `, then one plain line saying what it does, then `Try it:` with the clicks.
An optional `Show me:` line names a ⌘K command exactly as it appears in the palette;
the "Show me" button runs it. Edit this file, rebuild, and the window shows your words.

## Interface

### Start from a template
Pick a ready-made design such as a box, a hinged door or a drawer, then change its sizes with sliders.
Try it: File → New from Template…, choose one and move a slider.
Show me: New from Template…

### Undo goes back one step
Undo while a tool is open now takes back what that tool shows, not the step before it.
Try it: Make a box, start a fillet, then press ⌘Z. The box stays.

### Move your whole workspace
Save your theme, shortcuts, toolbar and panel settings as one text file, and load them on another Mac.
Try it: Press ⌘, then click Export workspace… at the bottom.
Show me: Settings…

### Live control switch
Let other programs on your Mac read the open document, add boxes and undo. It's off until you turn it on.
Try it: Press ⌘, type "live control" and tick Let local tools connect.
Show me: Settings…

### Calm Mode
Hide every panel and toolbar so only your model is left.
Try it: Press the \ key. Press it again to bring everything back.
Show me: Calm Mode

### Settings in one place
A searchable window for theme, canvas, toolbar, engine and print settings, with a Reset on every row.
Try it: Press ⌘, and type "dark".
Show me: Settings…

### Your own keyboard shortcuts
Give any command a key you like. Your choices are saved in a plain text file you can share.
Try it: View → Keyboard Shortcuts…, click the key next to Extrude and press a new combination.
Show me: Keyboard Shortcuts…

### Toolbar layouts
Switch between Full, Printing and Electronics toolbars, or save your own.
Try it: Open the All tools grid, then Customise Toolbar… and pick Printing.
Show me: Customise Toolbar…

### Simple or Full detail
Simple keeps long panels short by tucking the advanced fields under "More…".
Try it: View → Detail → Simple, then open Enclosure tools.
Show me: Detail: Simple

### Inspector groups
The Inspector is split into groups you can fold, pin and reorder. Plonk remembers how you left them.
Try it: Select a body, click the arrow next to Print, then Pin.

### Every menu item is on ⌘K
Whatever is in a menu can also be found by typing its name in the command palette.
Try it: Press ⌘K and type "theme", then choose Sakura.
Show me: Theme: Sakura

### Floating and docked panels
Panels can float, dock left or right, or hide.
Try it: Click ⋯ on Layers and choose Float, then drag it.
Show me: Layers

### Edit your own theme
Change the accent and other colours live, then save your theme to use again.
Try it: Press ⌘, then Look, then Theme, then Edit theme…

### Sketch grid steps
Snap sketch points to a metric grid such as 1, 2 or 5 mm.
Try it: Open the Canvas menu and choose 2 mm, then draw a point.
Show me: Show Grid

### Sketch polygon tool
Draw a regular polygon from its centre and one corner.
Try it: Click Polygon, click the centre, then click the outer point.
Show me: Sketch Polygon

### Sketch area and perimeter
Closed sketch shapes show their area and perimeter, and endpoints snap shut when you get close.
Try it: Click Line, place three points, then click near the first one.
Show me: Line

### Face area and normal
Click a flat face to read its area, and copy its direction with one click.
Try it: Press 3, click a flat face and read the Inspector.

## Printing

### Print textures
Give a part one of nine surface patterns, with a live preview. The pattern goes into the exported print file.
Try it: Select one body, press ⌘K and type "texture".
Show me: Surface Texture…

### Overhang map
Colour the faces by angle so you can see where a print needs support.
Try it: Open 3D Print → Prepare and look at the overhang estimate.
Show me: 3D Print

### Bed margins
See how close your part sits to each edge of the printer bed.
Try it: Open 3D Print → Prepare and pick a printer bed.
Show me: 3D Print

### Cost, time and finishing
Slice previews show filament cost in SGD for each part, a done-by time, and a note when a print will run overnight.
Try it: Select several bodies, open 3D Print and click Slice preview.
Show me: 3D Print

### Print batches
Change the Copies field to see the filament and cost for the whole batch.
Try it: Open 3D Print, slice, then change Copies.
Show me: Slice & Export…

### Material notes and spool check
Pick PLA, PETG, ABS or Nylon for temperature and drying reminders, and check the grams left on your spool.
Try it: Open 3D Print → Prepare and choose PETG.
Show me: 3D Print

### Generators for makers
Battery holders for AA, AAA, 18650 and CR2032 cells, and rows of cable clips.
Try it: Press ⌘K, type "battery", set the size and add it.
Show me: Battery Holder

### Drip lip
Add a dimensioned drip lip along an edge to shed water.
Try it: Click Solid tools, then Drip lip, set the edge and apply.
Show me: Drip Lip

### Connector fit
Enclosure tools warn you when a connector opening is too tight.
Try it: Open Enclosure tools, pick a connector under Connector fit and set the opening.
Show me: Enclosure Tools

## Electronics

### One file for everything
The schematic now saves inside your scene, next to the 3D design and the board. ⌘S saves all of it, and an older scene brings in its .cassch file by itself.
Try it: Open the schematic, add a part, then press ⌘S.
Show me: Electronics: Schematic

### Guided circuit test
Press T in a schematic to test it. You see loads per supply, polarity hints for LEDs, and reminders such as chip decoupling.
Try it: Open a schematic and click Test circuit.
Show me: Electronics: Schematic

### Helpers for common parts
Resistor colour bands, a voltage divider, LED resistor power warnings, a pull-up estimator and an RC response calculator.
Try it: In a schematic, click a resistor or LED and read its helper lines.
Show me: Electronics: Schematic

### Power checks
Battery voltage sag, copper wire voltage drop, servo stall current, a battery pack sizer and connector polarity checks.
Try it: Open a schematic with a battery, click Test circuit and enter the numbers.
Show me: Electronics: Schematic

### Board checks
Trace width calculator, courtyard spacing, pin pitch and pin-order checks on the board.
Try it: Open Electronics → Board and select a part.
Show me: Electronics: Board Editor

### Parts list and netlist
Save the parts list and the netlist as CSV, with a wire count and a breadboard jumper estimate.
Try it: Open a schematic, then Parts list, then Save CSV…
Show me: Electronics: Schematic

## Simulation

### Simulation overview
One list of every analysis with its status, a coloured verdict line, and an "Out of date" mark after you edit.
Try it: Open the Simulation panel and read the list at the top.
Show me: Simulate

### Guided setup
When something is missing, a short list tells you what and offers a one-click fix.
Try it: Simulation → Heat with a part inside a box, then click "Give … some watts".
Show me: Simulate

### Plain-language assumptions
Each analysis says what it assumes, and has hand-calculation checks behind it.
Try it: Open any Simulation tab and hover the "?" beside the grey "Assumes" line.
Show me: Simulate

### Cancel and reuse
Cancel a long solve and keep your old result. Solving again with nothing changed is instant.
Try it: Simulation → Heat Field → Solve, then Cancel.
Show me: Simulate

### Heat and cooling
Compare enclosure temperatures with and without a fan, estimate fan flow from vent area, and save the warm-up curve as CSV.
Try it: Simulation → Heat, set a part's watts and enter a fan rating.
Show me: Simulate

### Strength and sag
Quick estimates for bracket and beam sag, buckling of a rod, and the natural frequency of a cantilever.
Try it: Simulation → Stress and use the quick beam comparison.
Show me: Simulate

### Airflow, pipes and motion
Check inlet clearance, compare fan presets, see pipe flow in practical units, find tipping angle and rolling time.
Try it: Simulation → Airflow and click Gentle, then Strong.
Show me: Simulate

## Import/Export

### Menus tidied
File now has Import and Export submenus.
Try it: File → Import → DXF as Sketch.
Show me: Import DXF as Sketch…

### SVG and DXF
Bring in SVG and DXF drawings (with a unit check and layer picker), and export sketches at 1:1 size.
Try it: File → Import → DXF as Sketch, choose a layer and click Import layer.
Show me: Import SVG as Sketch…

### Coordinates and holes
Import an XY CSV as sketch markers, import drill files, and export the centres of holes as a CSV.
Try it: File → Import → XY CSV as Sketch…
Show me: Import XY CSV as Sketch…

### Meshes
STL and OBJ imports show their size, ask for millimetres or inches, and hint at orientation. Scale a mesh to a measured size from the Inspector.
Try it: File → Import → STL… and choose a file.
Show me: Import STL…

### Reports and labels
Save a parts report with size, volume and PLA weight, and a list of body names for print labels.
Try it: File → Export → Body name manifest…
Show me: Export Parts Report (CSV)…

## Engine

### Choose your geometry engine
Switch between Open CASCADE and Plop, Plonk's own engine in early testing. Everything looks the same.
Try it: View → Geometry Engine → Plop (Experimental).
Show me: Geometry Engine: Plop (Experimental)
