# Getting started with Plonk

Plonk models in millimetres. Start with a block, sketch on a flat face, and build up the details with cuts, bosses and fillets. The bottom bar tells you what to click next and reports save paths or modeling errors.

## Open a part on your Mac

If you have **Plonk.app**, open it and press **⌘O** to pick a `.cadscene` file from the included `examples` folder.

If you are running from source, open Terminal at the checkout root, the folder with `Cargo.toml`, and paste:

```sh
~/.cargo/bin/cargo run --locked -p cad-view -- examples/parts/four-hole-mounting-plate.cadscene
```

For a blank scene, omit the path after `--`. The first build compiles Open CASCADE and needs CMake. The viewer needs a graphical macOS session with Metal.

Use **4** to select a whole body, **3** for a face or **2** for an edge. The inspector shows the body dimensions and volume. Face and Edge modes also describe the selected surface or edge. Drag empty space to orbit and scroll to zoom. Press **F** to reset the camera. The arrows in the corner identify X, Y and Z. Blue, teal and sand faces help you read a part's orientation. Curved faces use terracotta.

### Hand-drill hole coordinates

Select a flat face, open the command palette, and choose **Export Hole Coordinates as CSV…**. The CSV lists each round hole's centre in millimetres from the lower-left corner of the face outline, plus its diameter. Use the coordinates to mark a hand-drilled enclosure layout; polygonal openings are omitted.
In Face mode, select a flat face to see its approximate area in mm² in the Inspector. Use it to estimate gasket or adhesive material size; curved faces do not show an area.

Select a CAD solid and turn on **Show balance dot** in the Inspector to see where it would balance at uniform density. The X, Y and Z coordinates are in scene millimetres.
In the camera dropdown beside **View plane**, choose **Pin this view** to save or replace your close-up, then choose **Recall pinned view** to return to it. The pin lasts until you open another scene or quit Plonk.

## Tools and shortcuts

Choose **All tools → Customise toolbar → Left** to dock the toolbar as a compact column along the left edge of the canvas.

Toolbar layouts: in **Customise Toolbar…**, pick **Full**, **Printing** or **Electronics** under Layouts, or press ⌘K and choose **Layout: Printing**. To keep your own, set the toolbar up, type a name and choose **Save as layout**. Layouts are plain text files in the `layouts` folder of Plonk's data folder (the same format as `toolbar.txt`), so you can edit them; **Export layout…** and **Import layout…** share one with a friend. The three built-in layouts are always there. Untick a group under **Tool groups on the toolbar** (or **Show on toolbar** in its All tools submenu) to hide it from the toolbar; its tools stay in All tools and ⌘K. **Reset to default** returns to Full and keeps your saved layouts. A layout file that can't be read is skipped, with a note in the window.

In **Customise toolbar**, use **Move a tool to another group** to place any shelf tool in a different group. Pinned tools can be reordered with the arrows, and the same choices are saved in `toolbar.txt` and named layout files. Each group lists up to eight tools before **More tools** opens its overflow. Under **Reset a group**, choose a group to restore its built-in tools and order; use **Undo** in the note to restore the previous shelf. When importing a layout, unknown tool names are listed and skipped while known tools are kept.

Open Sketch, Create, Modify or Transform in the toolbar, or press a shortcut with the viewport focused. Use **Apply** or **Enter** to commit when the tool offers it. Use **Esc** to cancel and return to Select.

While a sketch tool is active, the tool panel lists the area and perimeter of each closed sketch profile in millimetres. Open sketch lines are ignored; dimensions update when the sketch geometry changes.

| Tool | Key | How to use it |
|---|---|---|
| Select | Esc | Click a face to select its body. Click empty space to clear the selection. |
| Line | I | Click to place points on a flat face or the XY plane. Click the first point again to close the outline, or press Enter to finish an open line. |
| Circle | C | Click the centre and a point on the circle. For an exact circle, type its radius in the tool panel. |
| Arc | A | Click the centre, start point and end point. The arc goes counter-clockwise from start to end. |
| Extrude | E (X also works) | Click inside a closed sketch profile. Move along the arrow or type a signed distance. A freestanding sketch makes a solid. On a body, a positive distance adds material and a negative distance cuts a pocket. |
| Revolve | V | Pick a closed sketch and two points on its axis. Set the angle and apply. |
| Loft | J | Pick closed sketches in order and apply. The sections are joined with straight transitions. |
| Sweep | Toolbar or ⌘K | Choose a closed profile on a plane perpendicular to the path’s start. Choose a named open sketch path and apply. |
| Pipe | Toolbar or ⌘K | Choose a named open sketch path and enter outside diameter and wall thickness. A wall of zero creates a solid rod. |
| Sketch Rectangle | ⇧R | Sketch a closed rectangle on the active plane. |
| Polygon | ⇧P | Choose 3–64 sides in the tool panel, click the centre, then click a point at the outer radius. The tool adds one closed sketch profile; type its radius in the panel for an exact size. |
| Pattern | N | Mirror, repeat in a row, or distribute copies around an axis. |
| Simulate | Toolbar or ⌘K | Solve wind around visible parts, preview an inlet, solve straight-pipe flow, run a tension case or estimate a body's tipping angle. |
| Block | R | Click opposite corners on the XY plane, then move vertically and click to finish. The panel accepts exact width, depth and signed height. |
| Pull | P | Press a flat outer face of an axis-aligned block, drag and release to resize along the face normal. |
| Hole | H | Click a flat face. Edit the centre or edge distances and the diameter, then apply a through-hole. Pick a screw preset (M2 to M5, clearance, tap or heat-set insert) to fill in the diameter for 3D printing. For a blind pocket, use Circle and Extrude. |

| Fillet | L | Point to a straight edge until it highlights, click it, then set the radius. If the radius fails, try the smaller value shown by the tool. |
| Chamfer | K | Pick a straight edge and set the bevel distance. |
| Shell | W | Pick a flat face to leave open and set the wall thickness. The panel shows the face normal as X/Y/Z components; click **Copy** to reuse the direction in a sketch or another CAD tool. |
| Move | M | Select a body and drag an axis arrow, or type X, Y and Z offsets and press Enter. |
| Centre on Origin | Shift+C | Select an unlocked body, then move its bounding-box centre to X = 0 and Y = 0 at its current height. Undo with Z. |
| Rotate | T | Select a body, pick its axis and turn it with the ±90° buttons or a typed angle. The turn pivots about the body's centre. To change its overall size with Pull, do that before turning it. |
| Combine | U | Pick the body to keep and then the other body. Choose Union, Subtract or Intersect and apply. Use Swap to change which body is the starting solid. |
| Measure | D | Pick two points. Read the total distance and its X, Y and Z components. Start another measurement with the next click. |
| Grid | G | Show or hide the workplane and planar face grids. In Face mode (3), hover or select a flat face. The grid follows the face up to its edges and holes. |
| Snap | Canvas menu, Shift | Choose a grid step of 0.5, 1, 2 or 5 mm. Nearby corners, midpoints and centres can provide precise placement. Turn **Snap to grid** off for free placement, or hold Shift to temporarily flip the Snap setting. |
| Export STL | File → Export → STL | Choose where to save the binary STL in millimetres, then read the closure, orientation and volume check in the status bar. |
| Export Body Name Manifest | File → Export → Body Name Manifest… | Save a CSV listing each visible body’s stable number and name, including names with commas, quotes or Unicode. |
| Export sketch profile | Select a curve in the sketch, then choose **File → Export → Sketch as SVG…** | Saves that closed profile as SVG with millimetre dimensions at 1:1 scale. Also available in ⌘K as **Export sketch as SVG**. |
| Export sketch outline | Select a curve in a sketch, then File → Export → Sketch Outline as SVG… | Saves closed sketch contours as a 1:1 SVG with millimetre dimensions. Open contours are skipped. |
| Inspect print layers | Slice & Export → Preview → Slice preview | Click **First layer** to jump to the bottom, or choose a layer with the slider and tick **This layer only** to isolate its toolpaths. **Print Z** shows the nozzle height in millimetres. |
| Compare print setups | 3D Print → Preview | Click **Slice preview**, then **Pin slice**. Change the tilt or print settings in **Prepare**, then slice again in **Preview** to compare print time, total filament and support weight. |
| Check bed clearance | 3D Print → Prepare | Select a printer bed to see the smallest edge margin for the centred print. A zero margin touches an edge; a negative margin means the part exceeds the bed. |

When drawing a Line or Spline, click within the endpoint snap reach of the first point to close the profile. This avoids leaving a tiny gap that would prevent extrusion.
| Save Scene Snapshot | S | Save the editable scene as a numbered `.cadscene` snapshot. |
| Export OBJ | O | Write an OBJ mesh snapshot. Set the units to millimetres if the importing app asks. |
| Import OBJ | Command palette → Import OBJ… | OBJ has no reliable unit declaration. Choose millimetres or inches in the import prompt before adding the mesh; inch coordinates are multiplied by 25.4. |
| Import DXF | File → Import → DXF as Sketch… | Choose a layer in the import popup. Only its lines, arcs, circles and polylines become one editable sketch; entities without a layer name are treated as layer `0`. |
| Undo / Redo | Z / Y | Step backwards or forwards through model edits. |
| Test block | B | Add a 12 mm test cube. |
| Reset view | F | Restore the default camera. |
| Delete | Backspace | Delete a selected whole body. Use Z to bring it back. |
| Selection mode | 1 / 2 / 3 / 4 | Switch between Sketch, Edge, Face and Body. Select a straight edge before starting Fillet or Chamfer to use it directly. |
| Commands | ⌘K | Search by name or keyword. Use ↑ / ↓ and Enter to run a result, or Esc to close. |
| Open / Save / Save As | ⌘O / ⌘S / ⇧⌘S | Use the macOS file dialogs. |
| Import / Export STEP | ⇧I / ⇧E | Exchange exact solids with other CAD apps. |
| Import SVG as Sketch | File → Import → SVG as Sketch… | Turn a simple logo or cut-out outline into an editable sketch in millimetres. It reads rectangles, circles, ellipses, lines, polygons and paths (curves become short straight lines). Set the size in the SVG with mm, cm or in, or px (96 px = 1 inch). Move and scale are kept; rotated shapes, text, images and styles are skipped, and the status bar says how many. |

### Importing a scanned mesh

Choose **File → Import STL** or drop an STL file into the 3D view. STL coordinates are interpreted as millimetres. After import, the status bar reports the mesh's X, Y and Z bounds and its longest overall dimension; use these dimensions to check scan scale before positioning the part.

### Mesh orientation hints

After importing a mesh, Plonk compares its bounding-box dimensions with the Z axis. If Z is not the tallest axis, the status message suggests checking whether the part arrived on its side. Similar-sized bounds are reported as unclear. This is only a hint: Plonk does not rotate imported geometry automatically, so inspect the part and orient it yourself before editing.

Terminal launches write snapshots into the launch directory. Finder launches write to `~/Documents/CAD Workbench`. The status bar shows the filename. Save a scene to keep editing it later. STL and OBJ are for sharing the triangle mesh with another app.

## File menu: Import and Export

File has two submenus. **File > Import** holds STEP, STL, Scan, DXF, XY CSV, SVG and KiCad Board. **File > Export** holds STL, 3MF, STEP, USDZ, Render (PNG), Face as DXF, KiCad Board, Open in Cura and Slice & Export. On Windows and Linux the File menu in the top bar has the same two submenus.

One name everywhere: a tool has the same name on the toolbar, in ⌘K and in the menus (Title Case, British spelling). The old name still finds it in ⌘K. For example, **Block** is the solid you pull up from a rectangle on the ground (search "rectangle"), **Sketch Rectangle** draws the flat outline, **Pull** was Pull face, **Round Corner** was Round sketch corner, **Split** was Split body by plane, **Simulate** was Simulation preview, **Mold** was Make a mold, and **Text** was Add text. **Fit Test** is now **Fit Check** and **Enclosure tools** is now **Enclosure Tools**.

Native menu commands are also searchable with ⌘K, including themes, panels, workspaces, Roadmap, geometry engine and Scan import. Use ⌘K for **New from Template…**, print texture settings and print tools; Surface Texture is grouped under **File → Export**. Quit and the command palette itself are not palette commands.

### Your own keyboard shortcuts

Choose **View → Keyboard Shortcuts…** (or press ⌘K and type "shortcuts"). Every command is listed with its key. Type in the search box to narrow the list, click a key, then press the new combination. If another command already uses it, Plonk asks "already used by Extrude. Replace?". **Clear** removes a key, **Reset** puts one command back, **Reset all to default** undoes everything. Esc cancels while recording.

Your changes are saved in `shortcuts.txt` in Plonk's data folder (`~/Library/Application Support/Plonk`), one line per changed command, so you can edit or share it:

```
Extrude = E
Export STL… = Cmd+Shift+E
Sweep = None
```

Lines Plonk can't understand are skipped and listed at the top of the window. Shortcuts never fire while you type in a text box. Cmd+K and Space are kept by Plonk.

## Import a DXF drawing

Choose **File → Import → DXF as Sketch…**. Plonk reads the drawing's `$INSUNITS` header when available. For a non-millimetre unit hint, confirm whether to scale the drawing to millimetres; choosing **No** keeps its numeric coordinates unchanged. DXF files without a recognized unit declaration are imported at 1:1, so check a known dimension before building from them.

## Area and perimeter of a sketch

Draw a closed shape (a rectangle, circle, closed polyline, or lines and arcs that meet end to end) and the side panel shows its size, for example **Area 1,250.0 mm² · Perimeter 150.0 mm**. It appears under **Tool** while a tool is active and under **Inspector** otherwise. With several shapes you also get a count such as **3 closed shapes**. A shape drawn inside another counts as a hole and is taken off the area. The second line, **≈ 1.25 cm³ per mm of thickness**, is the material in a cut-out 1 mm thick, handy for estimating. Open sketches show nothing.

## Import measured coordinates

Choose **File → Import → XY CSV as Sketch…** and select a CSV with one X,Y pair per row, in millimetres. An optional `X,Y` header and blank lines are allowed. Each coordinate becomes a 1 mm diameter circular marker on the XY plane, so the centres preserve the spreadsheet coordinates and remain editable as sketch geometry. The import is limited to 1 MiB and 50,000 coordinate rows.

## Organize bodies and sketches

The outliner on the left starts with **Parts** and **Sketches**. Use **+ Layer** for more groups. Click a body name to select it and use the layer dropdown on a row to move the item.

- Click an **eye** to toggle an item or a whole layer. Hidden geometry is also excluded from viewport picking and snapping.
- Click a layer's **lock** to protect its items from selection while keeping visible items available for snapping.
- Double-click a name to rename the layer, body or sketch. Outliner changes are saved in the scene independently of the Z/Y model history.

Open `layered-spacers.cadscene` to try unlocking **Reference spacer** and showing **Sketches**.

## Check a sketch perimeter

Choose **Extrude** to see the number of closed sketch outlines and their combined perimeter in millimetres. Circles and circular arcs are included; open sketch strokes do not add to the total.

## Make your first part

Make a drilled mounting plate with one rounded corner. Use `four-hole-mounting-plate.cadscene` as a reference for the finished plate's size and bolt pattern.

1. Open the gallery plate using the Terminal command above. Click the top face and note the **48 × 32 × 5 mm** size and four Ø4 mm holes. Open a second viewer from the same checkout without a scene path to start your own plate.
2. Press **R** and click two opposite corners on the XY grid. The corners can be approximate because you will enter the exact size next.
3. Set **Width** to **48**, **Depth** to **32** and **Height** to **5** in the tool panel. Click **Extrude**. Select the top and check the starting volume is **7,680 mm³**.
4. Press **H** and click the top face. Set **Diameter** to **4** and place the centre **6 mm** from the low X and low Y edges with the **X− edge** and **Y− edge** fields. Apply the cut.
5. Repeat **H** three times. Use **6 mm** from the high X and low Y edges for the second hole, high X and high Y for the third, and low X and high Y for the fourth. Select the plate and check the volume is about **7,428.673 mm³**.
6. Press **P**, drag the top face upwards and release. Check that the new height and volume appear in the inspector. Press **Z** to restore the plate to **5 mm** thick.
7. Press **L**, hover over a vertical outside edge and click when it highlights. Set **Radius** to **1 mm** and apply. Press **Z** and **Y** once each to see the sharp and rounded versions.
8. Press **D** and click two hole centres using the centre markers. For two holes in the same row, the distance should be **36 mm** along X. Press **Esc** to return to Select.
9. In the outliner, double-click the body's name and call it **Mounting plate**. Press **S** with the viewport focused and note the scene path in the status bar.
10. Choose **File → Export → STL…**, choose a location for the STL and look for a closed, oriented mesh in the report. Open the file in your slicer and check that the overall dimensions are **48 × 32 × 5 mm**.

## Spur gear

Press ⌘K, choose **Spur gear**, set the module, teeth, face width, bore and print clearance in the Inspector, then click **Add gear** to get a gear body (for example "Gear m1 z20") with its pitch diameter and the centre distance to a mating gear shown.

## Battery holder

Press ⌘K, choose **Battery holder**, pick the cell (AA, AAA, 18650 or CR2032 coin), how many (1 to 8) and side by side or end to end (coin cells are side by side only). Wall, print clearance, contact slot and wire hole can stay as they are. The Inspector shows the finished size, for example "Holder 35.4 × 56.5 × 16.9 mm". Click **Add holder** to get one open-top body with a pocket per cell, a thin slot at each end for a spring or flat contact plate, and a wire exit hole. Undo removes it in one step.

## Cable clips

Press ⌘K and choose **Cable clips**. Set the cable diameter, number of clips, centre spacing and clip depth, then click **Add cable clips**. The opening is 78% of the cable diameter so the cable can press into the snap; leave at least 1 mm between adjacent clip walls. The default four-clip row suits a compact HDB desk setup for common USB and power leads. Each clip is a separate body, and the whole row is one undo step. Position the row on a separate screw-on mounting strip or desk bracket before exporting for printing.

## Browse the gallery

## Read an Excellon drill pattern

The CAD I/O library can read common ASCII Excellon drill files with `METRIC` or
`INCH` units, tool diameter declarations and X/Y drill coordinates. It returns
each hole centre in millimetres together with its tool number and diameter, so
an app workflow can turn the locations into editable holes for an enclosure.
Binary drill files and Excellon variants without a units declaration are not
supported.

All files below are in `examples/parts/`. Each one has a volume calculation directly below the scene header.

| File | What to look for |
|---|---|
| `four-hole-mounting-plate.cadscene` | A rectangular plate with four through-holes |
| `filleted-l-bracket.cadscene` | An L-shaped profile swept into a single solid and rounded along an outer edge |
| `bearing-boss.cadscene` | A circular boss extruded onto a plate with a bore through both |
| `stepped-shaft.cadscene` | Two coaxial circular profiles extruded along X |
| `keyed-vise-jaw.cadscene` | A Boolean union for a raised lip and a subtraction for a keyway |
| `sideways-pivot-block.cadscene` | A 90°-turned part with a bore along X |
| `sensor-cap-pocket.cadscene` | A blind pocket cut from a circle sketch |
| `layered-spacers.cadscene` | Named bodies, a locked reference and a hidden sketch |
| `sensor-riser.cadscene` | A rectangle extruded below its starting plane |
| `gasket-blank.cadscene` | A blank with editable circle, line and arc guides |

## Revolve and Loft from sketches

Open `examples/profile-tools/sketches/bushing-section.cadscene`. Press **V**, choose **Use profile** or click inside the outline, then set the axis points to **(0, 0, 0)** and **(20, 0, 0)**. You can click the points on the sketch plane or use **Enter exact axis points**. With **360°**, the preview should read **1,413.717 mm³**. Apply to make a flanged bushing with a Ø6 mm bore.

Open `examples/profile-tools/sketches/adapter-sections.cadscene`. Press **J** and use **Add section** for each of the two profiles, starting with the base at **Z = 0 mm** and ending at **Z = 12 mm**. The preview should read **1,960.354 mm³**. Apply to make a tapered adapter. To sketch your own sections at different elevations, use **Workplane → +** in the Outliner. Create named XY planes at offsets **0 mm** and **12 mm**. Switch between them and draw a circle on each with **C**, then Loft the two profiles. **Auto** returns to picking the sketch plane from the face or ground under the first click. The saved scene keeps both workplanes and the active selection.

Both tools add one body and keep the source sketches. Undo removes the solid in one step. The finished examples sit one folder above the practice sketches.

## Sweep a pipe elbow

Open `examples/profile-tools/sketches/pipe-elbow-path.cadscene`. Choose **Pipe**, select **Elbow centreline**, enter **8 mm** outside diameter and **1 mm** wall, then apply. The closed solid should measure **518.154 mm³**. Sweep and Pipe accept open paths made from lines and arcs whose segments meet with matching tangents.

## Move, float or hide panels

Every side panel (Layers, Inspector, Simulation) has a small **⋯** button at the top. Choose **Dock left**, **Dock right**, **Float** (a window you can drag and resize) or **Hide**. To bring a hidden panel back, use View → Layers or Inspector (or ⌘K "Layers" or "Inspector"). Your choices and panel widths are saved in `panels.txt` in the Plonk data folder, one line per panel, for example `Inspector right 320` or `Layers float 40 80 280 500`. Calm Mode hides the panels and brings them back where they were. View → **Reset Panel Layout** (or ⌘K "Reset Panel Layout") puts everything back to the default.

## Calm mode and Detail level

**Calm mode** hides every side panel, toolbar and the status bar so only your model is left, with a small hint at the bottom. Press `\`, choose View → Calm Mode, or press ⌘K and type "calm". Press it again and every panel comes back exactly as you left it.

**Detail: Simple / Full** (View → Detail, or ⌘K "Detail") keeps long panels short. In Simple, advanced fields (print tilt angles, custom bed names, printer calibration, airflow and fan settings in the heat panel, part price in the schematic card, lid lip, mounting slot and snap-fit clip in Enclosure Tools) sit under a "More…" line. Full shows everything. Nothing is removed.

Both choices are saved in `ui.txt` in the app's data folder (`calm on` / `detail simple`), so they survive a restart. You can edit or share the file.

## Print a part

After slicing in **3D Print**, the preview shows print time, filament weight and an estimated cost in SGD, such as "About S$1.84 (filament S$1.60, power S$0.24)". Edit the filament price per kg (default S$25), printer watts (default 120 W) and electricity price per kWh (default S$0.30) under it; Plonk remembers them next time. Enter the filament remaining on your spool in **Filament left on spool (g)** to check whether the job fits. Plonk warns when the spool is short or the estimated remainder is below the 10 g reserve.

The print profile also shows a reminder for warm rooms (30 °C and above) to watch first-layer adhesion. It is informational; Plonk keeps the selected material's bed target in the Cura settings unchanged.

Under the cost, **Start at** shows when the print will finish, such as "Done by about 2:45 AM tomorrow (Sun)", from your computer's clock. It starts from **Now**; choose **A set time** and enter an hour and minute (24-hour) to see when it would finish if you start then. If that time has already passed today, Plonk uses tomorrow. When the finish falls between 11 PM and 7 AM you also get "Finishes overnight — check your printer is safe to leave."
In **3D Print → Prepare**, enable **Remember material used** to save the filament type and the nozzle and bed temperatures you used. Choose PLA, PETG or ABS and enter the temperatures from your printer or slicer. The note is optional and is remembered with the print profile; it does not change the slicing preset.

The preview also has a **Spool exposure reminder** for PETG or nylon. Choose the material and set the ambient relative humidity to get a rough suggested time to dry an exposed spool (the default is 80% RH). This is a practical nudge, not a moisture measurement or an exact prediction; dry the filament sooner if printing results show moisture-related problems.

## Scale a mesh to a measured size

If a scanned or downloaded STL comes in the wrong size, select it and open **Scale to measured size** in the Inspector. It shows the size now (W × D × H). Pick the side you measured (**X width**, **Y depth** or **Z height**; the longest side is picked for you), type the real length in mm, such as 42.0 from your calipers, and click **Scale to measured size**. The whole body scales evenly, so its shape stays the same. It scales around its own centre, and a body sitting on the bed stays on the bed. Lengths of 0 or less, or over 10 m, are refused. ⌘Z undoes it in one step.

After slicing in **3D Print**, the preview shows print time, filament weight and an estimated cost in SGD, such as "About S$1.84 (filament S$1.60, power S$0.24)". Edit the filament price per kg (default S$25), printer watts (default 120 W) and electricity price per kWh (default S$0.30) under it; Plonk remembers them next time.

In **Prepare**, choose **New custom bed…** to enter your printer's usable width, depth and height in millimetres, then save it with a name. This works for common hobby printers in Singapore too; enter the dimensions for your exact model and usable build area. **Prepare** estimates the edge margins if the part is centred; after slicing, **Preview** reports margins for the actual sliced placement. A negative margin means that side extends beyond the entered bed. The check does not rotate the part for you.

In **3D Print → Prepare**, Plonk shows a quick filament estimate for a 5 mm brim to help plan extra bed adhesion. Adjust the brim width or select **Brim disabled**; the estimate uses the rectangular XY outline and 0.4 mm line width, so irregular outlines may use less filament than shown. This estimate is for planning and does not change the slicer's skirt setting.

### Check overhangs before slicing

In **3D Print → Preview**, tick **Show overhangs**. The model's faces are outlined green (fine), yellow (borderline) or red (needs support), measured from the way the part sits on the bed. Faces lying on the bed are never counted. Drag **Limit** (default 45°) to change how far a face may lean from vertical; yellow covers the next 15°, red is beyond that. The panel says, for example, "Overhang area 320 mm² (4% of the surface) — supports suggested", or "No steep overhangs". Turn the part in **Prepare** and watch the colours change.

When several bodies are sliced together, the preview also estimates each part's filament weight and cost. The slicer reports filament for the full job, so Plonk allocates that estimate by each body's solid volume; per-part values are approximate and their costs add up to the total filament cost.

To estimate a batch, enter the number of copies beside the cost estimate. The preview scales total filament, print time and estimated cost from the current slice; the part, support and skirt breakdown remains per print. Blank, zero or invalid copy counts are treated as one.

## Export a parts report (CSV)

Choose **File → Export → Parts Report (CSV)…** (or press ⌘K and type "parts report") to save a spreadsheet with one row per body: name, layer, width, depth and height in mm, volume in cm³, surface area in cm², and an estimated PLA weight in grams (1.24 g/cm³), plus a hidden yes/no column and a TOTAL row at the end. Hidden bodies are included. Surface area is measured from the display mesh, so curved parts are a close estimate. Open it in Numbers, Excel or Google Sheets to send to a maker space or to compare two designs.

In **3D Print → Prepare**, the overhang estimate reports the steepest downward-facing mesh triangle relative to vertical. Faces over 45° are flagged as likely to need supports; confirm support settings in your slicer, since this quick estimate does not account for bridges or neighboring geometry.

## Add a hex nut pocket

Select an undrilled flat face on the nut side of a lid, bracket or mounting
tab. Open **Enclosure Tools** with **⌘K**, then expand **Hex nut pocket** and
choose **M3**, **M4** or **M5**. Set the width across flats, depth and offsets
from the face centre as needed, then click **Cut nut pocket**. The recess
holds the nut while the matching screw hole goes through the whole body.
Leave enough material beside and below the pocket to support the nut.
Undo removes both cuts together.

## Preview stress or flow

### Compare a flat bridge thickness

In **Simulation → Stress**, expand **Quick beam comparison** before setting up a
full solve. Enter the unsupported span, bar width, estimated centre load,
material Young’s modulus and first thickness. Plonk compares that thickness
with four larger candidates using the simply supported rectangular-beam
formula. This is a starting-size estimate: printed infill, walls, layer
direction, supports and the actual contact area can change stiffness. Use the
full stress solve to examine a particular model and load setup.

Open `examples/drilled-block.cadscene` and choose **Simulation → Airflow → Run airflow**. The default case shows one second of airflow at 0.08 m/s. Press **Pause** and drag the timeline to compare how the air moves at different times. Turn off **Streamlines** to watch only the moving air tracers.

Choose **Moving part** to translate the model through still air. Set its speed and heading, then run again. Use the default fixed camera to see how far it goes or turn on **Follow part** to examine the flow close to the model. At 0.08 m/s the part travels 80 mm in one second.

If the solver stops, read the measured reason in the side panel. A red marker identifies the cell when a running calculation fails. The suggested speed button applies a new input for you to run.

Choose **Release on wheels** after a fixed-part airflow run to replay the recorded force on a level surface. Enter the printed part's mass and rolling direction. The preview starts from rest and uses only force along that direction; an opposing force pushes backwards. This ideal estimate ignores wheel inertia, friction and rolling resistance, and only covers the recorded airflow duration.

1. Choose **Inlet** and select **Air** or **Water** to visualize a circular inlet.
2. Click **Show preview** to see the default inlet. Use **Pick inlet** to place it and **Pick target** to aim at a surface or the active grid plane. The target sets travel distance as well as direction. Press **Esc** if you want to cancel a pick.
3. Type exact inlet XYZ coordinates, yaw from +X, pitch from the XY plane, and speed in m/s. Set the inlet diameter and travel distance in millimetres. The animation shows straight incident paths through open space up to their first contact with visible solids. Playback is slowed for readability.
4. With the preview shown, check the clearance note below the direction. A wall within one inlet diameter is flagged with its distance; otherwise the note reports the unobstructed distance along the centreline, up to the travel distance. This is a quick visual check and does not account for fan blades, airflow turbulence or the full inlet opening.
2. For a quick fan comparison, choose **Gentle · 1.5 m/s** or **Strong · 3 m/s**. The preview estimates inlet airflow in L/min from the circular inlet area and speed. This is a simple comparison, not a measured fan rating or pressure calculation.
3. Click **Show preview** to see the default inlet. Use **Pick inlet** to place it and **Pick target** to aim at a surface or the active grid plane. The target sets travel distance as well as direction. Press **Esc** if you want to cancel a pick.
4. Type exact inlet XYZ coordinates, yaw from +X, pitch from the XY plane, and speed in m/s. Set the inlet diameter and travel distance in millimetres. The animation shows straight incident paths through open space up to their first contact with visible solids. Playback is slowed for readability.
5. Choose **Pipe** to calculate a laminar velocity profile using speed, flow rate or pressure drop and the fluid properties. Choose **Stress** for the tension case.
4. Choose **Pipe** to calculate a laminar velocity profile using speed, flow rate or pressure drop and the fluid properties. Set **90° bends** to estimate fitting losses; each bend uses a fixed loss coefficient K = 0.9. This is a rough estimate because actual losses depend on elbow geometry. Choose **Stress** for the tension case.

Click **Simulation** or find it with **⌘K**. Run the reference tension case to see **50 MPa** and **0.025 mm** stretch. Run the default water case to see roughly **17 Pa** of pressure drop. The [simulation notes](SIMULATION.md) describe inputs, assumptions and the published benchmarks.

Choose **Simulation → Flex** to estimate the first bending frequency of a rectangular cantilever before printing a prototype. Enter its length, width, thickness, Young’s modulus and density, plus any mass at the tip. The estimate assumes a uniform beam, small deflection and an ideal clamp; printed material direction, supports and joints can shift the real frequency.

### See every simulation at a glance

Open **Simulation**. At the top, **Simulations** lists every analysis with what it tells you, what it needs, and a status: **Not run**, **Up to date** or **Out of date** (you changed the scene after the last result). Press **Run** or **Open** to jump to that tab. Fit check, Motion and Circuit sit in their own workspaces, so their rows tell you where to find them.

Each tab ends with one coloured line: green is OK, amber is close to a limit, red is a problem, for example "Too hot: regulator 78 °C, over the 70 °C limit". The text always states the limit it used.

### Estimate enclosure heat

Open **Simulation → Heat** with the enclosure and its contents visible. Mark the
box walls as **Box**, assign each heat source its wattage, then enter the
proposed fan rating in **Fan (CFM)**. The results show peak temperature with
the fan and with fan airflow set to zero, using the same model, heat load,
vents and room temperature. The warm-up and cool-down chart follows the fan
case. This is a rough estimate for simple shapes and still room air, not a
replacement for measuring a finished enclosure.

## Estimate enclosure cooling

In the heat estimate panel, enter the fan's rated airflow and the low and high
vent areas. **Estimated fan flow** applies a simple vent-area heuristic: the
combined opening area is treated as supporting air at 2 m/s, and the estimate
is capped at the fan's rating. Small vents can therefore lower the cooling
estimate even when the fan rating is high. This is a rough sizing aid; real
airflow also depends on vent shape, filters, grilles and the fan's pressure
curve.
Pipe results show pressure drop in Pa and kPa, and flow in L/min and m³/s, so you can read small water-line values without converting them by hand. These are display conversions of the same laminar pipe result.

Click **Simulation** or find it with **⌘K**. Run the reference tension case to see **50 MPa** and **0.025 mm** stretch. Run the default water case to see roughly **17 Pa** (or **0.017 kPa**) of pressure drop. The [simulation notes](SIMULATION.md) describe inputs, assumptions and the published benchmarks.

## Check a servo supply

Servos (MG90S, SG90, MG996R) pull far more current when they stall than when they run, and a USB power bank or a 7805 often browns out on that spike. In the Schematic, place your servos, type the model in each servo's value (MG90S, SG90 or MG996R), and put the supply's max current in its value, like `2A` or `500mA` (USB-C, barrel jack, battery, 7805 and AMS1117 also have a built-in rating). Press Test circuit. You get one line: either "OK at running (0.6 A of 2 A)", or a warning that the stall peak, with all servos stalling at once, is more than the supply. If the max current is 0 or missing, the line asks you to set it.

## Check a track's width

In the circuit board editor, open **Trace width** in the **Board** side panel. Enter the **Current** in amps, pick the **Copper** weight (most hobby fabs use 1 oz) and the allowed **Heat rise**, then choose **Outer layer** or **Inner layer**. It shows the narrowest safe track and a slightly wider suggestion, for example 1 A at 10 °C on 1 oz outer copper gives about **0.30 mm minimum, 0.40 mm suggested**. If the board's default track width is thinner, an amber warning says so. Pick a net under **Check net** to count its tracks that are too narrow. The numbers come from the IPC-2221 formula, which is a good guide for hobby boards.

## Resistor colour bands

Open the schematic and click a resistor. Under **Colour bands** the panel shows the 4-band and 5-band code for its value as coloured swatches, such as "brown black orange gold = 10 kΩ ±5%". A value that can't be written exactly in 4 bands (like 1.234k) says so. To read a loose resistor from your bag, choose **4 bands** or **5 bands** under **Read colour bands**, pick each colour from the drop-downs (first band on the left) and read the value. Click **Use this value** to put it in the selected resistor's Value box. Undo takes it back in one step.

## Save the heat warm-up as a spreadsheet

Open **Simulation → Heat**, mark your parts as **Inside** and give one some watts. Under the warm-up chart, click **Save curve as CSV…** and pick a place. The file (default `warmup.csv`) opens in Numbers or Excel. It has the columns `time_s`, `time_min`, the hottest part and the air inside in °C (one decimal), then the room temperature. Plonk then says, for example, "Saved 120 rows to warmup.csv".

### Tipping estimate

Open **Simulation → Tipping** and select one solid. The displayed angle estimates when gravity alone would tip a uniform-density body over the nearest edge of its axis-aligned XY bounding footprint. It is a rough geometry estimate: desks have friction, real parts flex, and cable pulls or added components can move the centre of mass substantially. Do not treat it as a safety rating.

## See what a simulation is missing

Open **Simulation** and pick a tab (Airflow, Stress, Heat, Heat Field, Flex, Tipping) or open the schematic's **Circuit test**. If something is needed first, a gold "Before this can run:" list appears at the top, for example "Give the chip some watts under Heat sources". Where Plonk has a safe starting value, a small button sits next to the line ("Try 1 W", "Use 30 °C (Singapore room)", "Use PLA", "Set 330 Ω"); one click fills it in. Run buttons stay greyed while something essential is missing.

The room temperature starts at 30 °C in Heat and Heat Field, like a Singapore room without air-con. It is a panel setting and is not saved inside the scene. A room value you typed is kept as long as it makes sense (below your part limit).

In **Stress**, expand **Quick bracket sag estimate** for a fast cantilever check. Enter the unsupported span, tip load, rectangular width and vertical thickness, plus Young’s modulus in MPa. The result uses the Euler–Bernoulli estimate `δ = 4 P L³ / (E b h³)` and reports tip deflection in mm. It assumes a uniform, isotropic rectangular beam fixed at one end, a point load at the tip and small deflection; it does not model printed layer direction, joints or local bracket geometry.

Choose **Buckling** for a quick Euler estimate of a slender circular rod or post. Select the part, enter its unsupported length, diameter and Young’s modulus, then choose the end condition. The result is an ideal elastic critical load in newtons, not a strength rating; it does not account for print anisotropy, crookedness, creep, eccentric loading or material failure.

# Drip lip

Use **Drip lip** from the Solid tools to preview a simple constant-thickness profile along a chosen edge location. Set the edge start (X, Y, Z), length, projection, downturn and thickness, then apply the generated geometry. This creates a geometric starting point for a rain shield; it does not establish fit, print strength or weatherproofing.

## Stop or reuse a long solve

Heat Field, Stress and Airflow take a few seconds or more, so they run in the background. While one runs you see a bar with a label such as "Solving heat… 40 %", and a **Cancel** button. Cancel stops it within a moment. In Heat Field the previous result stays on screen and Plonk says "Cancelled. Showing the previous result." Press the solve button again with nothing changed since the last finished run and the stored result comes back at once with "No changes since last run." Change any input (watts, grid cells, material, the model itself) and it solves again; if you change something and then change it back, the old result is still reused. In Heat Field, after you change an input the old picture stays visible, marked "Out of date", until you solve again. In Stress, a changed input clears the old result so you never read a stale overlay.

## What each simulation assumes

Every tab in **Simulation**, plus **Circuit test**, **Motion Studio** and **Fit Check**, shows a small grey "Assumes:" line under its title. It says in one line what the analysis takes for granted and how far to trust it. Hover the **?** for two or three more lines. The full write-up for each one is in [SIMULATION.md](SIMULATION.md).

## Save simulation results

Every simulation tab with a result has a **Save results…** menu under its verdict line.

- **CSV** saves the inputs, the key results with units, the verdict line, and a table of points where the tab has them (heat sources, heat-field hottest point and probe, stress weak spots, airflow forces, inlet paths). Open it in Numbers or Excel. The file is named like "My box – Heat results.csv".
- **PNG** saves the current view with a caption (verdict and key results) and a colour key under it. Result colours painted on the part are not in the picture yet.

The heat warm-up curve keeps its own **Save curve as CSV…** button.

## Inspector groups

The Inspector is split into groups: **Shape**, **Size & position**, **Print**, **Electronics**, **Analysis** and **Other**. Click a group's name to open or close it. Shape and Size & position start open; the rest start closed. Only groups that have something for what you've selected are shown; a closed group shows how many sections it contains for that selection. Click **Pin** on a group to keep it showing even when it's empty. Simple detail keeps the main measurements visible; Full adds balance and face details. The **⋯** menu at the top of the Inspector has **Expand all**, **Collapse all** and **Reset Inspector layout** (which also unpins). Your choices are remembered in `inspector.txt` in the Plonk data folder, one line per group such as `Print open` or `Shape closed pinned`. You can edit or share that file; if it can't be read, the starting layout is used.

## Settings

Press ⌘, (or Plonk > Settings…, or ⌘K and type "settings") to open one window with the settings that used to be scattered around: theme, panel opacity, touch mode, grid and snap, toolbar, geometry engine, print material and cost. Each row has a short explanation, its control and a Reset button. Type in the search box to filter, for example "dark" finds Theme and "sgd" finds the cost rows. Open settings folder shows the plain text files (toolbar.txt, theme.txt and others) that you can edit or share. Settings are still saved in the same files as before.

Use Export workspace… to save the current settings files together as one text file with sections such as `[toolbar.txt]`. Import workspace… writes known sections back to the settings folder, skips and lists unknown sections, and saves a backup first. Restart Plonk after importing so every setting reloads. Reset everything to default backs up the saved settings and custom themes before removing them; restart Plonk to apply the defaults. Open settings folder reveals the folder in Finder.

### Live control

Live control lets other programs on your Mac read the open document, add boxes and undo, for example through the server in `tools/plonk-mcp`. It's off until you turn it on: press ⌘, type "live control" and tick **Let local tools connect**. A "Live control on" sign with a **Turn off** button stays in the window while it's on. Any program running under your account can use it, so turn it off when you're done. Plonk remembers the choice, and Export workspace… leaves it out. More in [live-control.md](live-control.md).

## Make your own colour theme

Open Settings (⌘,), find Theme in the Look group and click Edit Theme… (or press ⌘K and type "edit theme"). Change Background, Panel, Text, Accent, Selection, Grid, Viewport background, Warning, Error or the model face colours with the colour pickers; the app updates as you go. A small orange warning appears if the text is hard to read on the panel or background (contrast below 4.5:1). Type a name and click Save as… to keep it.

Your themes are plain text files in the app data folder, `themes/<name>.txt`, for example:

```
based on = Sakura
accent = #3a8ee6
text = #222222
```

Any colour you leave out, or write wrongly, comes from the theme named in `based on`. Your themes appear in the Settings theme list and in ⌘K as "Theme: <name>". The View > Theme menu keeps the built-in themes. Use Import… and Export… in the editor to share a theme file, and Delete to remove one you saved. The built-in theme names can't be reused.

## What's New

Help → What's New (or ⌘K, "What's New") lists the features of this build in groups: Interface, Printing, Electronics, Simulation, Import/Export and Engine. Each one has a plain line, a "Try it" hint and, where a ⌘K command exists, a "Show me" button that runs it. The window opens by itself once after an update and not again until the next build. The words come from `docs/WHATS_NEW.md`, which you can edit.

With one body selected, Print shows its texture pattern and offers **Edit texture…**, which opens the existing Surface Texture window. Full detail also shows the texture depth. Shape shows **Template sizes** when the scene has template controls; **Open Sizes** switches the Layers panel to its Sizes tab. Overall dimensions use compact millimetre values such as `60 mm` and `60.5 mm`.
