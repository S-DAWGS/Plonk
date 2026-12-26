# Templates

A template is an ordinary `.cadscene` with a title and a few friendly sliders.
Someone who has never used CAD opens it with **File › New from Template**,
drags "Width" or "Hole size", watches the part rebuild, saves their own copy
and exports an STL.

## Phase 1: the file format

Templates use `param` lines, which every build from scene version 18 keeps,
so no new file version is needed.

```text
param template | Mounting plate | A flat plate with four screw holes. Fits \#8 screws.
param value hole 4
param value thick 5
param link hole #0 step 1
param link thick #0 step 0
param ui thick 3 12 0.5 mm 5 | Thickness | How thick the plate is
param ui hole 3 8 0.5 mm 4 | Hole size | Pick 3.4 for M3 screws
```

| Line | Meaning |
| --- | --- |
| `template \| Title \| Description` | Marks the scene as a template, for the gallery. The description is optional. |
| `ui NAME MIN MAX STEP UNIT DEFAULT \| Label \| Help` | A slider for the parameter `NAME`. The help is optional. |

- **Units.** `UNIT` is `mm`, `cm`, `in`, `°`, or `x` for a plain count. `MIN`, `MAX`,
  `STEP` and `DEFAULT` are written in that unit (`ui width 4 20 0.5 cm 8` is
  4–20 cm), but `value` lines and the part itself stay in mm.
- **Steps.** A slider snaps to `MIN + k × STEP`. A `STEP` of `0` doesn't snap.
- **Escaping text.** Text after a `|` writes `\` `|` `#` and line breaks as
  `\\` `\|` `\#` `\n`. Older builds treat any `#3`-style word in a `param` line as a
  body number: they renumber it when saving, or drop the line if there's no such
  body. Escaping `#` stops that.
- **Bad lines.** A `ui` line that doesn't make sense (min above max, an unknown
  unit, a default outside the range, no label, a repeated name) isn't shown as a
  slider. It's kept in the file exactly as written.
- **Order.** Plonk writes lines in this order: template, values, links, sliders,
  then anything else. A file already in that order saves back byte for byte.

### The engine (`crates/cad-view/src/params.rs`)

| Call | Does |
| --- | --- |
| `Params::read(doc).template` | Title and description, if the scene is a template |
| `Params::read(doc).ui` | The sliders, in file order (`label`, `help`, `min`, `max`, `step`, `unit`, `default`) |
| `params.ui_value(name)` | The slider's current value in its shown unit (its default if there's no `value` line) |
| `params.set_ui(name, shown)` | Clamps and snaps, converts to mm, sets the value. Returns the value it used |
| `params.reset()` | Every slider back to its default |
| `params.commit(doc, kernel, name)` | Rebuild every linked body as **one** undo step, or `Err` and change nothing |
| `LiveEdit::begin / update / finish / cancel` | A slider drag: `update` rebuilds as the slider moves; `finish` leaves exactly one undo step; a size that won't build is refused with a plain message and the last good size stays |
| `Unit::suffix()` | Text to show after the number (empty for a count) |

### What a Phase 1 slider can drive

A link drives the one main number of one History step: an extrude or push
distance, a hole's Ø, a fillet's R, a shell's wall, a draft angle, a thread
length. Several steps can follow the same parameter (all four holes on
`hole`). Phase 1 **can't** do these:

- Change a box's own width, depth or height. That's its starting shape, not
  a step. Use a **Push face** step for thickness or height instead.
- Move a hole or a rounded edge. Steps find their place by coordinates, so
  widening a plate leaves its holes where they were.

Width and depth sliders come with Phase 2.

## Phase 2 (design, not built): one size drives many numbers

### The line

```text
param expr #0 base width = len
param expr #0 step 2 centre.x = len - 8
param expr #0 step 3 start.x = len
param expr #0 step 3 end.x = len
```

`expr #BODY STEP FIELD = formula`. `STEP` is `step K` (as in `link`) or `base`
for the starting shape. The formula uses the same sums as number boxes
(`(len - 2*wall) / 2`) and may only name `value` parameters. It can't use another
`expr`, so there are no loops.

### Fields

| Step | Fields |
| --- | --- |
| `base` of a box | `x` `y` `z` (corner), `width` `depth` `height` |
| `base` of an extruded outline | `distance` |
| Hole | `centre.x/y/z`, `diameter` |
| Fillet, Chamfer | `start.x/y/z`, `end.x/y/z`, `radius` / `distance` |
| Push, Offset face, Shell, Draft | `point.x/y/z`, and the main number |
| Round (several edges) | `edge1.start.x` … per edge, `size` |

`link NAME #B step K` keeps working. It means `expr #B step K <main field> = NAME`.
A field can't have both a link and an expr: adding one replaces the other.

The edge and point fields matter. A fillet finds its edge by the edge's end
points, so when `len` widens the plate, the fillet's `start.x` and `end.x` must
follow, or the rebuild can't find the edge. The template author writes these
lines. A later "follow the base" helper could write them automatically.

### Pattern counts

Today a pattern is a one-off tool. It makes copies (or unions them in) and
records no step, so there's no count to link. Linking counts needs a new
`Pattern` step in `cad-model` (kind, axis, count, spacing, kept on the body
like a hole). That's a format change with a scene-version bump, so it comes
as its own phase after expressions work. Then its fields are `count`,
`spacing`, `count2` and `spacing2`, with counts rounded to whole numbers and at
least 1.

### Undo

Expressions go through the same path as links. `Params::commit` works out
every driven field for every body, builds the new bodies, checks each with the
kernel, then calls `Document::change_params` once. That's one undo step holding
the param lines and every changed body. `LiveEdit` works unchanged, so a slider
drag is still one step.

### When a formula fails

Nothing is applied unless everything works:

1. **The formula can't be read** (typo, unknown name, divide by zero). The line is
   kept. The Parameters tab marks it "this formula doesn't work", naming the
   line. Commits that touch that body are refused with that message.
2. **The number makes no sense** (a negative width, a hole bigger than the part).
   The model's own checks refuse it. The slider says "can't be made at that
   size" and the last good size stays, as in Phase 1.
3. **The kernel can't build it.** Same as 2.

### Older files and older builds

- An `expr` line is a `param` line. Builds from v18 on keep unknown param lines
  and write them back, with body numbers mapped as usual. Formulas don't contain
  `#`, so nothing in them is mistaken for a body. No version bump.
- An older build won't evaluate expressions. If someone changes a value there,
  only plain links follow. When the newer build opens the file, it notices
  fields that don't match their formulas and offers **Update sizes** as one
  undo step. It doesn't change anything silently on open, because opening a
  file isn't an undo step.

### Suggested sessions

1. `expr` parsing, round-trip, `base` and hole-centre fields, through `commit`,
   with tests.
2. Edge and point fields (fillet, chamfer, round, push), and the "Update sizes"
   banner.
3. A `Pattern` step in `cad-model` (scene v20), then linking its count.
