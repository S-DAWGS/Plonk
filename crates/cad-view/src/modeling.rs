//! The modelling tools: what each tool is, its state, and the results it builds.
//!
//! The rest lives next door, split by job:
//! - `input.rs`: mouse moves, presses and Enter while a tool is active
//! - `drawing.rs`: what a tool draws over the viewport
//! - `panel.rs`: toolbar, status bar hints and the options panel
//! - `curve_edits.rs`: sketch curve helpers (handles, trimming, round corners)
use crate::camera::{self, Projection, View};
use crate::shape_tools::{ShapeKind, ShapeTool};
use crate::snapping::{self, SnapKind, Snapped, Target};
use cad_model::{
    closed_loop_perimeter, closed_loops, Body, BodyId, BooleanOp, Curve, Document, FaceId, Feature, Motion, Point, Profile,
};
use crate::engine_setting::Kernel;
use cad_occt::{OcctKernel, Plane};
use cad_plop::Plop;
use egui::{Color32, Pos2, Stroke};

mod blind_hole;
mod curve_edits;
mod dimensions;
mod drawing;
mod gizmo;
mod hole_presets;
mod input;
mod insert_ui;
mod panel;
mod quick;
mod split_pin;
#[cfg(test)]
mod tests;

use curve_edits::{curve_near, handle_swaps, handles, round_corner, trim_interval, trim_pieces};
use gizmo::{Grip, GripDrag};

const AXES: [&str; 3] = ["X", "Y", "Z"];
const AXIS_COLOURS: [Color32; 3] = [
    Color32::from_rgb(226, 92, 88),
    Color32::from_rgb(110, 196, 112),
    Color32::from_rgb(98, 150, 236),
];

/// Snap steps offered in the toolbar, in millimetres.
pub const SNAP_STEPS: [f64; 4] = [0.5, 1., 2., 5.];

/// Grid snapping for every value that comes from the mouse. Holding Shift flips it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snap {
    pub on: bool,
    pub step: f64,
    pub shift: bool,
}

impl Default for Snap {
    fn default() -> Self {
        Self {
            on: true,
            step: 1.,
            shift: false,
        }
    }
}

impl Snap {
    pub fn active(self) -> bool {
        self.on != self.shift
    }

    /// Round to the step when snapping; trim float noise so 0.1 steps stay clean.
    pub fn apply(self, value: f64) -> f64 {
        if self.active() {
            ((value / self.step).round() * self.step * 1e9).round() / 1e9 + 0.
        } else {
            value
        }
    }
}

/// A hole being placed on one planar face. `uv` are the centre's world coordinates
/// along the two axes that span the face, so a top face shows X and Y.
#[derive(Clone, Copy, Debug)]
struct HolePlacement {
    id: BodyId,
    plane: Plane,
    axes: [usize; 2],
    uv: [f64; 2],
    /// The face the hole starts on, for the face grid and edge distances.
    area: Option<FaceArea>,
}

/// A flat face's extent along its two in-plane world axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceArea {
    owner: (BodyId, FaceId),
    plane: Plane,
    axes: [usize; 2],
    low: [f64; 2],
    high: [f64; 2],
}

impl FaceArea {
    /// The 3D point on the face plane with in-plane coordinates `uv`.
    fn point(&self, uv: [f64; 2]) -> Point {
        let [a, b] = self.axes;
        let c = 3 - a - b;
        let (o, n) = (self.plane.origin, self.plane.normal);
        let mut p = [0.; 3];
        p[a] = uv[0];
        p[b] = uv[1];
        p[c] = o[c] - (n[a] * (p[a] - o[a]) + n[b] * (p[b] - o[b])) / n[c];
        p
    }
}

/// The extent of face `face` of body `id`, if it is flat.
fn face_area(doc: &Document, kernel: &OcctKernel, id: BodyId, face: FaceId) -> Option<FaceArea> {
    let body = &doc.bodies()[doc.index_of(id)?];
    let evaluated = kernel.evaluate(body);
    let solid = evaluated.as_ref().as_ref().ok()?;
    let plane = solid.mesh.planes.get(face.0).copied().flatten()?;
    let (low, high) = snapping::face_bounds(&solid.mesh.mesh, face)?;
    let axes = snapping::plane_axes(plane.normal);
    Some(FaceArea {
        owner: (id, face),
        plane,
        axes,
        low: axes.map(|a| low[a]),
        high: axes.map(|a| high[a]),
    })
}

/// Merge the pieces of one grid line inside the face triangles. Gaps remain
/// across holes or concave boundaries, and internal triangle seams disappear.
fn face_grid_intervals(triangles: &[[[f64; 2]; 3]], axis: usize, at: f64) -> Vec<(f64, f64)> {
    let other = 1 - axis;
    let mut spans = Vec::new();
    for triangle in triangles {
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        for (a, b) in triangle.iter().zip(triangle.iter().cycle().skip(1)) {
            let da = a[axis] - at;
            let db = b[axis] - at;
            if da == 0. {
                low = low.min(a[other]);
                high = high.max(a[other]);
            }
            if da * db < 0. {
                let crossing = a[other] + (b[other] - a[other]) * (da / (da - db));
                low = low.min(crossing);
                high = high.max(crossing);
            }
        }
        if high > low {
            spans.push((low, high));
        }
    }
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (low, high) in spans {
        if let Some(last) = merged.last_mut().filter(|last| low <= last.1 + 1e-8) {
            last.1 = last.1.max(high);
        } else {
            merged.push((low, high));
        }
    }
    merged
}

impl HolePlacement {
    /// `point` is already snapped; the fields allow exact values afterwards.
    fn new(id: BodyId, plane: Plane, point: Point, area: Option<FaceArea>) -> Self {
        let axes = snapping::plane_axes(plane.normal);
        let uv = axes.map(|axis| point[axis]);
        Self {
            id,
            plane,
            axes,
            uv,
            area,
        }
    }

    /// The centre on the face plane: the two in-plane coordinates, the third solved
    /// from the plane equation.
    fn centre(&self) -> Point {
        let [a, b] = self.axes;
        let c = 3 - a - b;
        let (o, n) = (self.plane.origin, self.plane.normal);
        let mut p = [0.; 3];
        p[a] = self.uv[0];
        p[b] = self.uv[1];
        p[c] = o[c] - (n[a] * (p[a] - o[a]) + n[b] * (p[b] - o[b])) / n[c];
        p
    }

    /// Into the material: the face's inward normal.
    fn inward(&self) -> Point {
        // `0. - v` rather than `-v` so a zero component is stored as 0, not -0.
        self.plane.normal.map(|v| 0. - v)
    }

    fn feature(&self, diameter: f64) -> Feature {
        Feature::Hole {
            centre: self.centre(),
            // `0. - v` rather than `-v` so a zero component is stored as 0, not -0.
            direction: self.plane.normal.map(|v| 0. - v),
            diameter,
        }
    }
}

/// An edge of a committed body: straight, or curved (circles, arcs, splines).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgePick {
    id: BodyId,
    start: Point,
    end: Point,
    /// The point halfway along the edge's parameter, which tells curved edges apart.
    mid: Point,
    curved: bool,
    /// Points along the edge, for drawing it.
    path: [Point; 17],
}

impl EdgePick {
    fn from_edge(id: BodyId, edge: &cad_plop::Edge) -> Self {
        let points = &edge.points;
        let (start, end) = (points[0], points[points.len() - 1]);
        let curved = edge.kind != cad_plop::EdgeKind::Line;
        let mid = if curved {
            points[points.len() / 2]
        } else {
            [0, 1, 2].map(|i| 0.5 * (start[i] + end[i]))
        };
        let path = std::array::from_fn(|k| {
            let at = k as f64 / 16. * (points.len() - 1) as f64;
            let (i, f) = (at.floor() as usize, at.fract());
            let j = (i + 1).min(points.len() - 1);
            [0, 1, 2].map(|c| points[i][c] + (points[j][c] - points[i][c]) * f)
        });
        Self {
            id,
            start,
            end,
            mid,
            curved,
            path,
        }
    }

    fn length(&self) -> f64 {
        self.path.windows(2).map(|w| distance(w[0], w[1])).sum()
    }
}

fn format_point(p: Point) -> String {
    format!("({}, {}, {})", round(p[0]), round(p[1]), round(p[2]))
}

/// Trim floating-point noise for display only.
fn round(v: f64) -> f64 {
    (v * 1e6).round() / 1e6 + 0.
}

#[derive(Clone, Copy)]
struct Rectangle {
    base: [f64; 3],
    width: f64,
    depth: f64,
}
impl Rectangle {
    fn between(a: [f64; 2], b: [f64; 2]) -> Self {
        Self {
            base: [a[0].min(b[0]), a[1].min(b[1]), 0.],
            width: (b[0] - a[0]).abs(),
            depth: (b[1] - a[1]).abs(),
        }
    }
}

/// The low and high pieces of a body split by a plane.
type PreviewBodies = (Vec<(BodyId, Body)>, Option<(BodyId, Point)>);
type SplitPieces = Result<split_pin::Plan, String>;

/// What a finished extrusion does. Auto keeps the usual rule: on a body's face,
/// out joins and in cuts; anywhere else it makes a new body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExtrudeOp {
    #[default]
    Auto,
    New,
    Join,
    Cut,
    /// Keep only where the extrusion and the body overlap.
    Intersect,
}

impl ExtrudeOp {
    pub const ALL: [Self; 5] = [Self::Auto, Self::New, Self::Join, Self::Cut, Self::Intersect];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::New => "New body",
            Self::Join => "Join",
            Self::Cut => "Cut",
            Self::Intersect => "Intersect",
        }
    }

    /// The Boolean step for the operations that change another body.
    fn boolean(self) -> Option<BooleanOp> {
        match self {
            Self::Join => Some(BooleanOp::Union),
            Self::Cut => Some(BooleanOp::Subtract),
            Self::Intersect => Some(BooleanOp::Intersect),
            Self::Auto | Self::New => None,
        }
    }
}

// Edge picks carry a short drawing path; the tool stays a small Copy value anyway.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Default)]
enum Tool {
    ProfileSolid,
    #[default]
    Select,
    /// Polyline; its points so far live in `Modeling::sketch_points`.
    SketchLine {
        plane: Option<Plane>,
    },
    SketchCircle {
        plane: Option<Plane>,
        centre: Option<Point>,
    },
    SketchArc {
        plane: Option<Plane>,
        centre: Option<Point>,
        start: Option<Point>,
    },
    /// Choosing a closed sketch profile to extrude.
    ExtrudePick,
    /// Setting the distance for `Modeling::extrude`.
    SketchExtrude {
        anchor: [f32; 2],
        /// Clip-space cursor movement per millimetre along the profile normal.
        per_mm: [f32; 2],
        distance: f64,
    },
    Rectangle,
    Corner {
        start: [f64; 2],
        end: [f64; 2],
    },
    Extrude {
        profile: Rectangle,
        anchor: f32,
        height: f64,
    },
    PickFace,
    HolePick,
    Hole(HolePlacement),
    FilletPick {
        hover: Option<EdgePick>,
    },
    Fillet {
        edge: EdgePick,
        hover: Option<EdgePick>,
    },
    /// Dragging one flat outer face of a block along its outward normal.
    DragFace {
        id: BodyId,
        axis: usize,
        positive: bool,
        anchor: [f32; 2],
        /// Clip-space movement of the cursor per millimetre along the normal.
        per_mm: [f32; 2],
        offset: f64,
    },
    /// Choosing a body to move (or, with `rotate`, to turn).
    TransformPick {
        rotate: bool,
    },
    /// Moving a body by `offset` (drag the gizmo, or type the numbers).
    Move {
        id: BodyId,
        offset: Point,
    },
    /// Translating a body until its support point reaches a picked plane.
    PlaceOnFace {
        id: BodyId,
        offset: Option<Point>,
    },
    /// Turning a body `angle` degrees about a world axis through its centre.
    Rotate {
        id: BodyId,
        axis: usize,
        angle: f64,
    },
    /// Measuring the straight distance between two picked points.
    Measure {
        first: Option<Point>,
        second: Option<Point>,
    },
    OffsetSolidPick,
    OffsetSolid { id: BodyId, distance: f64 },
    /// Offset outline: click a closed sketch shape (`picked` once one is chosen;
    /// the shape itself is kept in `Modeling::outline`).
    OffsetOutline {
        picked: bool,
    },
    /// Choosing a face to delete (or, with `offset`, to offset).
    FacePointPick {
        offset: bool,
    },
    /// Deleting the face of `id` through `point`, healing the solid.
    RemoveFace {
        id: BodyId,
        point: Point,
    },
    /// Dragging the face of `id` through `point` along `normal`; neighbours follow.
    OffsetFace {
        id: BodyId,
        point: Point,
        anchor: [f32; 2],
        per_mm: [f32; 2],
        offset: f64,
    },
    /// Rectangle tool on a body's flat face: the second corner, in that face's plane.
    FaceCorner {
        plane: Plane,
        start: Point,
        end: Point,
    },
    /// Dragging any flat face of a shaped body straight out or in.
    PushFace {
        id: BodyId,
        point: Point,
        normal: Point,
        anchor: [f32; 2],
        per_mm: [f32; 2],
        offset: f64,
    },
    /// Sketch rectangle from two opposite corners on a plane.
    SketchRect {
        plane: Option<Plane>,
        start: Option<Point>,
    },
    /// Regular polygon from its centre and one corner.
    SketchPolygon {
        plane: Option<Plane>,
        centre: Option<Point>,
    },
    /// Choosing a body to mirror or repeat.
    PatternPick,
    /// Mirroring or repeating body `id` (settings in `Modeling::pattern`).
    Pattern {
        id: BodyId,
    },
    /// Smooth spline through clicked points (kept in `Modeling::sketch_points`).
    SketchSpline {
        plane: Option<Plane>,
    },
    /// Click the piece of a sketch curve to cut away (up to where others cross it).
    Trim {
        hover: Option<(usize, f64)>,
    },
    /// Click where two sketch lines meet to round the corner with an arc.
    RoundCorner,
    /// Dragging handle `which` of sketch curve `index` from `from` to `to`, in the
    /// plane through `from` with `normal`.
    DragHandle {
        index: usize,
        which: usize,
        from: Point,
        to: Point,
        normal: Point,
    },
    /// Choosing a body to split.
    SplitPick,
    /// Splitting body `id` by a plane across an axis (settings in `Modeling`).
    Split {
        id: BodyId,
    },
    /// Choosing a flat side face to draft.
    DraftPick,
    /// Drafting the face of `id` through `point` with outward `normal`.
    Draft {
        id: BodyId,
        point: Point,
        normal: Point,
    },
    /// Choosing the flat face to leave open when hollowing a body.
    ShellPick,
    /// Hollowing body `id`, opening the face through `point` facing `normal`.
    Shell {
        id: BodyId,
        point: Point,
        normal: Point,
    },
    /// Choosing the two bodies to combine; `first` is the one that is kept.
    CombinePick {
        first: Option<BodyId>,
    },
    /// Combining `tool` into `target`.
    Combine {
        target: BodyId,
        tool: BodyId,
        op: BooleanOp,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PatternKind {
    Mirror,
    Row,
    /// Rows of rows: `count` along `axis`, `count2` along `axis2`.
    Grid,
    Circle,
}

/// Pattern defaults and the mirror guide refer to the actual current world
/// extent. Open imported meshes may still be copied, so use their evaluated
/// bounds without requiring solid validity; never guess from a failed CAD build.
fn pattern_bounds(doc: &Document, kernel: &Kernel, id: BodyId) -> Option<(Point, Point)> {
    if !doc.is_body_shown(id) || doc.is_body_locked(id) { return None; }
    let body = &doc.bodies()[doc.index_of(id)?];
    let evaluated = kernel.evaluate(body);
    let actual = evaluated.as_ref().as_ref().ok()?;
    let f = &actual.facts;
    if !body.is_mesh() && (!f.valid || f.solids == 0) { return None; }
    (0..3).all(|i| {
        f.lower[i].is_finite() && f.upper[i].is_finite() && f.upper[i] >= f.lower[i]
            && (f.upper[i] - f.lower[i] + 5.).is_finite()
    }).then_some((f.lower, f.upper))
}

fn default_pattern_spacing((low, high): (Point, Point), axis: usize) -> f64 {
    high[axis] - low[axis] + 5.
}

/// Settings of the pattern tool, kept between uses.
#[derive(Clone, Copy, Debug)]
struct PatternSettings {
    kind: PatternKind,
    axis: usize,
    /// Mirror plane position along the axis.
    at: f64,
    /// Bodies in a row or circle, the original included.
    count: usize,
    spacing: f64,
    /// A grid's second direction, how many along it, and how far apart.
    axis2: usize,
    count2: usize,
    spacing2: f64,
    /// A circle turns about the axis through this point.
    centre: Point,
    /// Union the copies into the original instead of making new bodies.
    join: bool,
}

/// Something the toolbar asks the app to do with the document or files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Copy the selected body and start moving the copy (⌘D).
    Duplicate,
    /// Select every visible, unlocked body (⌘A).
    SelectAll,
    /// Keep the scene as a named version (⌥⌘S).
    SaveVersion,
    Open,
    ClearRecentFiles,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    NewFromTemplate,
    Save,
    SaveAs,
    ExportStl,
    Export3mf,
    ExportManifest,
    ExportPartsReport,
    OpenCura,
    SlicePrint,
    ExportStep,
    ExportUsdz,
    /// Write the selected flat face's outline and holes as a 1:1 DXF.
    ExportFaceDxf,
    ExportSketchSvg,
    ExportDrillTemplate,
    ExportHoleCoordinatesCsv,
    ExportSketchOutlineSvg,
    CommandPalette,
    Simulation,
    ExplodedView,
    BenchbrickPlumbing,
    Animate,
    /// Turn the 3D Print workspace on or off.
    PrintWorkspace,
    SurfaceTexture,
    ImportStep,
    ImportStl,
    ImportObj,
    /// Read a DXF drawing's lines, arcs, circles and polylines as a sketch.
    ImportDxf,
    /// Read spreadsheet X,Y coordinates as circular sketch markers.
    ImportCsv,
    /// Read a simple SVG's shapes and paths as a sketch, in millimetres.
    ImportSvg,
    /// Add a KiCad `.kicad_pcb` board in 3D and keep its file with the scene.
    ImportKicad,
    /// Write the scene's board back out as a `.kicad_pcb` file.
    ExportKicad,
    /// Open or close Motion Studio (hinges, sliders, clearance while moving).
    MotionStudio,
    /// Open or close Fit Check (saved gaps between faces, measured sizes).
    FitCheck,
    /// Open or close the enclosure tools (bosses, lid lip, vents, openings).
    Enclosure,
    /// Start the pattern tool (it needs the document to size itself).
    Undo,
    Redo,
}

#[derive(Default)]
pub struct ToolbarControls {
    pub layers: bool,
    pub inspector: bool,
}

pub struct Modeling {
    shape_tool: Option<ShapeTool>,
    tool: Tool,
    error: Option<String>,
    /// Last diameter and radius entered, reused by the next hole or fillet.
    diameter: f64,
    /// The Hole tool makes a heat-set insert hole of this size (an index into
    /// `cad_fit::inserts::INSERTS`) instead of a plain through-hole.
    insert: Option<usize>,
    /// Flat-bottom round pocket, instead of a through-hole or heat-set insert.
    blind_hole: bool,
    blind_depth: f64,
    blind_allowance: f64,
    /// The insert hole's diameter, starting at the chart size and typeable.
    insert_hole: f64,
    /// The last wall check: where it was measured, and what it found.
    insert_check: Option<insert_ui::WallCheck>,
    radius: f64,
    /// Largest working radius found after a fillet failed: (failed radius, result).
    hint: Option<(u64, Option<f64>)>,
    /// Result of the last save or export, shown in the Model window.
    pub status: Option<String>,
    hover_hole: Option<HolePlacement>,
    pub committed: Option<BodyId>,
    pub snap: Snap,
    /// Ground grid visibility (G).
    pub grid: bool,
    /// Last snapped cursor position and its result, reused by the next press there.
    snapped: Option<([f32; 2], Snapped)>,
    /// Points of the polyline being drawn.
    sketch_points: Vec<Point>,
    /// The flat face being worked on (hovered or chosen), for the face grid.
    face: Option<FaceArea>,
    /// The face a sketch was started on, kept until the sketch ends.
    sketch_face: Option<FaceArea>,
    /// Every snap point on the current plane, drawn as markers.
    markers: Vec<Target>,
    /// The closed profile under the cursor while choosing what to extrude.
    extrude_hover: Option<Profile>,
    /// The profile being extruded (its normal points away from the host face, if
    /// any) and the body it was sketched on.
    extrude: Option<(Profile, Option<BodyId>)>,
    /// Radius typed for the circle being drawn.
    sketch_radius: f64,
    /// The gizmo handle under the cursor: a move arrow or plane square, a turn
    /// ring, or the fillet radius handle.
    grip_hover: Option<Grip>,
    /// The last tool started, for Space to start it again.
    pub last_command: Option<crate::commands::Action>,
    /// The gizmo handle being dragged.
    grip_drag: Option<GripDrag>,
    /// Point under the cursor for the measure tool, and what it snapped to.
    measure_hover: Option<(Point, Option<SnapKind>)>,
    /// Viewport size in pixels and snap reach from the last hover, for presses.
    reach: ([f32; 2], f32),
    /// The edge tool bevels (chamfer) instead of rounding (fillet).
    chamfer: bool,
    /// Last chamfer distance and shell wall thickness entered.
    chamfer_distance: f64,
    thickness: f64,
    /// A file or history action asked for from the toolbar, for the app to carry out.
    request: Option<Request>,
    /// Extra edges for one fillet or chamfer step (Shift-click to add).
    more_edges: Vec<EdgePick>,
    /// Closed sketch shapes inside the one being extruded: they become holes.
    extrude_holes: Vec<Profile>,
    /// What the extrusion being set up will do, and the body picked for a
    /// Join, Cut or Intersect (otherwise the one it starts on or runs into).
    extrude_op: ExtrudeOp,
    extrude_target: Option<BodyId>,
    /// Sides of the next sketch polygon.
    polygon_sides: usize,
    /// Typed sizes for the tools that draw by two clicks: a rectangle's width
    /// and depth (or height on a wall).
    typed_size: [f64; 2],
    /// Typed next segment of a sketch line: length and angle from the plane's
    /// first axis, in degrees.
    line_length: f64,
    line_angle: f64,
    pattern: PatternSettings,
    /// The sketch curve selected with the Select tool (Backspace deletes it).
    pub selected_curve: Option<usize>,
    /// A second sketch curve, Shift-clicked, for two-curve constraints.
    pub paired_curve: Option<usize>,
    /// Section view: the axis the model is cut across, through its middle.
    pub section: Option<usize>,
    /// Where the section cuts, in mm along its axis (None: through the middle).
    pub section_at: Option<f64>,
    /// Keep the high side instead of the low side.
    pub section_flip: bool,
    /// Selection box being dragged, in clip coordinates.
    pub box_rect: Option<([f32; 2], [f32; 2])>,
    corner_radius: f64,
    /// Face edges that couldn't go into a DXF, drawn in red until the next action.
    pub dxf_problems: Vec<Vec<Point>>,
    /// After Max: the size the user had typed, and the largest verified size applied.
    max_applied: Option<(f64, f64)>,
    /// Offset outline: the chosen shape, the distance (+ out, − in) and the kernel's
    /// result for the distance it was worked out at.
    outline: Option<Profile>,
    outline_distance: f64,
    outline_preview: Option<(f64, Result<Vec<Curve>, String>)>,
    split_axis: usize,
    split_at: f64,
    split_pin: split_pin::Settings,
    draft_angle: f64,
    draft_axis: usize,
    /// Draft pivots at the top of the body instead of the bottom.
    draft_top: bool,
    /// The Tab box for typing exact values, when open.
    quick: Option<quick::Quick>,
    /// A text field had the keyboard last frame (Tab then belongs to it).
    keyboard_busy: bool,
    /// Touch mode's Values key asked for the Tab box.
    want_values: bool,
    /// A number key that opened the Tab box, waiting to go into its first value.
    typed_seed: Option<String>,
}

impl Default for Modeling {
    fn default() -> Self {
        Self {
            shape_tool: None,
            tool: Tool::default(),
            error: None,
            diameter: 4.,
            insert: None,
            blind_hole: false,
            blind_depth: 4.2,
            blind_allowance: 1.,
            insert_hole: cad_fit::inserts::INSERTS[cad_fit::inserts::DEFAULT].hole,
            insert_check: None,
            radius: 1.,
            hint: None,
            status: None,
            hover_hole: None,
            committed: None,
            snap: Snap::default(),
            grid: true,
            snapped: None,
            sketch_points: Vec::new(),
            sketch_radius: 5.,
            face: None,
            sketch_face: None,
            markers: Vec::new(),
            extrude_hover: None,
            extrude: None,
            grip_hover: None,
            last_command: None,
            grip_drag: None,
            measure_hover: None,
            reach: ([1., 1.], 0.),
            chamfer: false,
            chamfer_distance: 1.,
            thickness: 2.,
            request: None,
            more_edges: Vec::new(),
            extrude_holes: Vec::new(),
            extrude_op: ExtrudeOp::Auto,
            extrude_target: None,
            polygon_sides: 6,
            typed_size: [20., 10.],
            line_length: 10.,
            line_angle: 0.,
            pattern: PatternSettings {
                kind: PatternKind::Mirror,
                axis: 0,
                at: 0.,
                count: 4,
                spacing: 20.,
                axis2: 1,
                count2: 3,
                spacing2: 20.,
                centre: [0.; 3],
                join: false,
            },
            selected_curve: None,
            paired_curve: None,
            section: None,
            section_at: None,
            section_flip: false,
            box_rect: None,
            corner_radius: 2.,
            dxf_problems: Vec::new(),
            max_applied: None,
            outline: None,
            outline_distance: 2.,
            outline_preview: None,
            split_axis: 2,
            split_at: 0.,
            split_pin: split_pin::Settings::default(),
            draft_angle: 5.,
            draft_axis: 2,
            draft_top: false,
            quick: None,
            keyboard_busy: false,
            want_values: false,
            typed_seed: None,
        }
    }
}

impl Modeling {
    pub fn hole(&mut self) {
        self.cancel();
        self.status = None;
        self.hover_hole = None;
        self.tool = Tool::HolePick;
        self.error = None;
    }
    pub fn fillet(&mut self) {
        self.cancel();
        self.status = None;
        self.hover_hole = None;
        self.tool = Tool::FilletPick { hover: None };
        self.error = None;
        self.chamfer = false;
        self.max_applied = None;
        self.more_edges.clear();
    }
    pub fn rect_sketch(&mut self) {
        self.cancel();
        self.tool = Tool::SketchRect {
            plane: None,
            start: None,
        };
    }
    pub fn offset_solid_tool(&mut self, selected: Option<BodyId>) {
        self.cancel();
        self.status = None;
        self.tool = match selected {
            Some(id) => Tool::OffsetSolid { id, distance: 1. },
            None => Tool::OffsetSolidPick,
        };
    }

    /// Offset outline: a closed sketch shape grown or shrunk into a new sketch.
    pub fn outline_tool(&mut self) {
        self.cancel();
        self.status = None;
        self.outline = None;
        self.outline_preview = None;
        self.tool = Tool::OffsetOutline { picked: false };
    }

    /// The offset of the chosen shape at the current distance, worked out once.
    fn outline_result(&mut self) -> Option<&Result<Vec<Curve>, String>> {
        let profile = self.outline.as_ref()?;
        let d = self.outline_distance;
        if self.outline_preview.as_ref().is_none_or(|(at, _)| *at != d) {
            let result = if !d.is_finite() || d == 0. {
                Err("Enter a finite, nonzero offset.".into())
            } else if let [Curve::Circle { centre, normal, radius }] = profile.curves.as_slice() {
                let circle = Curve::Circle { centre: *centre, normal: *normal, radius: radius + d };
                circle.validate()
                    .map(|_| vec![circle])
                    .map_err(|_| "That offset makes the circle too small.".into())
            } else {
                cad_occt::offset_outline(profile, d).and_then(|b| {
                    b.exact_loops()
                        .map(|loops| loops.concat())
                        .ok_or_else(|| "The offset has curves a sketch can't hold".to_string())
                })
            };
            self.outline_preview = Some((d, result));
        }
        self.outline_preview.as_ref().map(|(_, r)| r)
    }

    /// Add the offset outline as a new sketch, then pick the next shape.
    fn commit_outline(&mut self, doc: &mut Document) {
        let Some(Ok(curves)) = self.outline_result().cloned() else {
            return;
        };
        let d = self.outline_distance;
        match doc.sketch(curves) {
            Ok(()) => {
                let distance = self.outline_distance;
                self.outline_tool();
                self.outline_distance = distance;
                self.status = Some(format!(
                    "Added an outline {} mm {}",
                    round(d.abs()),
                    if d > 0. { "outside" } else { "inside" }
                ));
            }
            Err(e) => self.error = Some(e.into()),
        }
    }

    /// Delete a face and heal the solid (`offset` false), or offset a face.
    pub fn face_tool(&mut self, offset: bool) {
        self.cancel();
        self.status = None;
        self.tool = Tool::FacePointPick { offset };
    }

    pub fn spline(&mut self) {
        self.cancel();
        self.tool = Tool::SketchSpline { plane: None };
    }
    pub fn trim_tool(&mut self) {
        self.cancel();
        self.tool = Tool::Trim { hover: None };
    }
    pub fn corner_tool(&mut self) {
        self.cancel();
        self.tool = Tool::RoundCorner;
    }
    pub fn draft_tool(&mut self) {
        self.cancel();
        self.tool = Tool::DraftPick;
    }
    /// Split a body by a plane; starts on `selected` when given.
    pub fn split_tool(&mut self, doc: &Document, selected: Option<BodyId>, kernel: &Kernel) {
        self.cancel();
        self.tool = Tool::SplitPick;
        self.split_pin = split_pin::Settings::default();
        if let Some(id) = selected {
            self.choose_split_body(doc, id, kernel);
        }
    }
    fn choose_split_body(&mut self, doc: &Document, id: BodyId, kernel: &Kernel) {
        let Some(index) = doc.index_of(id) else {
            return;
        };
        let (low, high) = split_pin::source_bounds(kernel, &doc.bodies()[index]).unwrap_or_else(|_| doc.bodies()[index].bounds());
        self.split_at = round(0.5 * (low[self.split_axis] + high[self.split_axis]));
        self.split_pin.centre_on((low, high));
        self.tool = Tool::Split { id };
    }

    /// The plane shown in the viewport must span the same evaluated source as the cut.
    /// The controls/preview already evaluate this recipe; source_bounds reuses the
    /// kernel result by recipe rather than tessellating the source again each frame.
    fn split_plane_ring(&self, doc: &Document, kernel: &Kernel) -> Option<[Point; 5]> {
        let Tool::Split { id } = self.tool else { return None; };
        if self.split_axis >= 3 || !self.split_at.is_finite()
            || !doc.is_body_shown(id) || doc.is_body_locked(id) { return None; }
        let body = doc.bodies().get(doc.index_of(id)?)?;
        if body.is_mesh() { return None; }
        let (mut low, mut high) = split_pin::source_bounds(kernel, body).ok()?;
        for i in 0..3 {
            low[i] -= 4.;
            high[i] += 4.;
        }
        let axis = self.split_axis;
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let corner = |a: bool, b: bool| {
            let mut p = [0.; 3];
            p[axis] = self.split_at;
            p[u] = if a { high[u] } else { low[u] };
            p[v] = if b { high[v] } else { low[v] };
            p
        };
        Some([corner(false, false), corner(true, false), corner(true, true),
            corner(false, true), corner(false, false)])
    }

    /// The two pieces of the body being split: the low side, then the high side.
    fn split_pieces(&self, doc: &Document, kernel: &Kernel) -> Option<(BodyId, SplitPieces)> {
        let Tool::Split { id } = self.tool else {
            return None;
        };
        let body = &doc.bodies()[doc.index_of(id)?];
        if body.is_mesh() {
            return Some((id, Err("Split needs a CAD solid. Imported STL splitting and pin sockets are not supported; use a slicer's mesh Cut tool.".into())));
        }
        if !doc.is_body_shown(id) || doc.is_body_locked(id) {
            return Some((id, Err("Choose a visible, unlocked solid to split.".into())));
        }
        let bounds = match split_pin::source_bounds(kernel, body) {
            Ok(bounds) => bounds,
            Err(error) => return Some((id, Err(error))),
        };
        let source_volume = kernel.evaluate(body).as_ref().as_ref().ok()?.facts.volume;
        if self.split_axis >= 3 || !self.split_at.is_finite() {
            return Some((id, Err("Choose a finite split plane.".into())));
        }
        let piece = |remove_high: bool| {
            let cut = half_space(bounds, self.split_axis, self.split_at, remove_high)
                .ok_or("The plane must cross the body")?;
            body.drawn()
                .with_feature(Feature::Boolean {
                    op: BooleanOp::Subtract,
                    body: Box::new(cut),
                })
                .map_err(str::to_owned)
        };
        Some((id, piece(true).and_then(|low| {
            self.split_pin.plan(low, piece(false)?, bounds, self.split_axis, self.split_at, source_volume)
        })))
    }

    /// Start dragging a handle of the selected sketch curve if `pos` is on one.
    pub fn grab_handle(
        &mut self,
        pos: [f32; 2],
        view: View,
        doc: &Document,
        viewport: [f32; 2],
    ) -> bool {
        let Some(index) = self.selected_curve else {
            return false;
        };
        let Some(curve) = doc.curves().get(index) else {
            return false;
        };
        let px = |p: Point| {
            let [x, y, _] = view.project(p);
            [x * viewport[0] * 0.5, y * viewport[1] * 0.5]
        };
        let cursor = [pos[0] * viewport[0] * 0.5, pos[1] * viewport[1] * 0.5];
        let Some((which, from)) = handles(curve)
            .into_iter()
            .enumerate()
            .map(|(k, p)| (k, p, px(p)))
            .filter(|(_, _, q)| (q[0] - cursor[0]).hypot(q[1] - cursor[1]) <= 9.)
            .map(|(k, p, _)| (k, p))
            .next()
        else {
            return false;
        };
        // Drag in the sketch's plane; a lone straight line drags in the ground plane.
        let sketch: Vec<Curve> = doc
            .curves()
            .iter()
            .enumerate()
            .filter(|(i, _)| doc.curve_sketch(*i) == doc.curve_sketch(index))
            .map(|(_, c)| *c)
            .collect();
        let normal = cad_model::curves_normal(&sketch).unwrap_or([0., 0., 1.]);
        self.tool = Tool::DragHandle {
            index,
            which,
            from,
            to: from,
            normal,
        };
        true
    }

    pub fn polygon(&mut self) {
        self.cancel();
        self.tool = Tool::SketchPolygon {
            plane: None,
            centre: None,
        };
    }
    /// Mirror or repeat a body; starts on `selected` when given.
    pub fn pattern(&mut self, doc: &Document, selected: Option<BodyId>, kernel: &Kernel) {
        self.cancel();
        self.status = None;
        self.tool = Tool::PatternPick;
        if let Some(id) = selected {
            self.choose_pattern_body(doc, id, kernel);
        }
    }
    fn choose_pattern_body(&mut self, doc: &Document, id: BodyId, kernel: &Kernel) {
        let Some(bounds) = pattern_bounds(doc, kernel, id) else {
            self.error = Some("Could not read the actual bounds of that body. Pick a valid visible unlocked body.".into());
            return;
        };
        let p = &mut self.pattern;
        p.at = bounds.1[p.axis];
        p.spacing = default_pattern_spacing(bounds, p.axis);
        if p.axis2 == p.axis { p.axis2 = (p.axis + 1) % 3; }
        p.spacing2 = default_pattern_spacing(bounds, p.axis2);
        self.error = None;
        self.tool = Tool::Pattern { id };
    }

    /// Copies made by the pattern tool.
    fn pattern_result(&self, doc: &Document, kernel: Option<&Kernel>) -> Option<(BodyId, Result<Vec<Body>, String>)> {
        let Tool::Pattern { id } = self.tool else {
            return None;
        };
        let Some(body) = doc.index_of(id).and_then(|i| doc.bodies().get(i)) else {
            return Some((id, Err("That pattern source is no longer in the scene.".into())));
        };
        // The source was editable when picked, but may have been hidden,
        // locked or removed while this tool remained active.
        if !doc.is_body_shown(id) || doc.is_body_locked(id) {
            return Some((id, Err("Pick a visible, unlocked pattern source.".into())));
        }
        let p = self.pattern;
        if body.is_mesh() {
            if p.join {
                return Some((id, Err("STL meshes can be copied but not joined as CAD solids.".into())));
            }
            let count = match p.kind {
                PatternKind::Mirror => 1,
                PatternKind::Row | PatternKind::Circle => p.count.saturating_sub(1),
                PatternKind::Grid => p.count.max(1).saturating_mul(p.count2.max(1)) - 1,
            };
            let additional = body.mesh_triangle_count().saturating_mul(count);
            if let Err(error) = doc.check_mesh_budget(additional) {
                return Some((id, Err(error.into())));
            }
        }
        let motions: Vec<Motion> = match p.kind {
            PatternKind::Mirror => vec![Motion::mirror(p.axis, p.at)],
            PatternKind::Row => (1..p.count.max(1))
                .map(|k| {
                    let mut shift = [0.; 3];
                    shift[p.axis] = p.spacing * k as f64;
                    Motion::translation(shift)
                })
                .collect(),
            PatternKind::Grid => (0..p.count.max(1))
                .flat_map(|i| (0..p.count2.max(1)).map(move |j| (i, j)))
                .filter(|&(i, j)| (i, j) != (0, 0))
                .map(|(i, j)| {
                    let mut shift = [0.; 3];
                    shift[p.axis] += p.spacing * i as f64;
                    shift[p.axis2] += p.spacing2 * j as f64;
                    Motion::translation(shift)
                })
                .collect(),
            PatternKind::Circle => (1..p.count.max(1))
                .map(|k| Motion::rotation(p.axis, 360. * k as f64 / p.count as f64, p.centre))
                .collect(),
        };
        if motions.is_empty() {
            return Some((id, Err("Make at least 2 in the pattern".into())));
        }
        // A separate row/grid only changes world position. As in the exact
        // Move preview, place the checked B-rep and mesh rather than repeat
        // every feature for every copy. A refused placement falls back to the
        // original recipe/evaluation path; mirrors, turns, joins, mesh imports
        // and board pieces retain their existing behavior.
        let rigid = kernel.filter(|kernel| {
            !p.join && matches!(p.kind, PatternKind::Row | PatternKind::Grid)
                && !body.is_mesh() && !crate::board::is_board_piece(doc, id)
                && kernel.evaluate(body).as_ref().as_ref().is_ok_and(|solid| {
                    solid.facts.valid && solid.facts.solids > 0 && solid.mesh.checked_print_triangles().is_some()
                    && solid.facts.volume.is_finite() && solid.facts.volume > 0.
                })
        });
        let copies = motions
            .iter()
            .map(|m| {
                if let Some(kernel) = rigid {
                    if let Ok(moved) = kernel.translated(body, m.point([0.; 3])) {
                        return Ok(moved);
                    }
                }
                body.moved(m).map_err(str::to_owned)
            })
            .collect::<Result<Vec<_>, String>>();
        Some((id, copies))
    }

    /// The pattern tool's copies joined into the original, as one body.
    fn pattern_joined(&self, doc: &Document) -> Option<(BodyId, Result<Body, String>)> {
        if !self.pattern.join {
            return None;
        }
        let (id, copies) = self.pattern_result(doc, None)?;
        Some((
            id,
            copies.and_then(|copies| {
                let body = doc.index_of(id).and_then(|i| doc.bodies().get(i))
                    .ok_or("That pattern source is no longer in the scene.")?;
                copies
                    .into_iter()
                    .try_fold(body.drawn(), |joined, copy| {
                        joined.with_feature(Feature::Boolean {
                            op: BooleanOp::Union,
                            body: Box::new(copy),
                        })
                    })
                    .map_err(str::to_owned)
            }),
        ))
    }

    /// Select the sketch curve near the cursor with the Select tool. True if found.
    pub fn pick_curve(
        &mut self,
        pos: [f32; 2],
        view: View,
        doc: &Document,
        viewport: [f32; 2],
    ) -> bool {
        let px = |p: Point| {
            let [x, y, _] = view.project(p);
            [x * viewport[0] * 0.5, y * viewport[1] * 0.5]
        };
        let cursor = [pos[0] * viewport[0] * 0.5, pos[1] * viewport[1] * 0.5];
        let mut best: Option<(f32, usize)> = None;
        for (index, curve) in doc.curves().iter().enumerate() {
            let Some(sketch) = doc.curve_sketch(index) else {
                continue;
            };
            if !doc.is_sketch_shown(sketch) || doc.is_sketch_locked(sketch) {
                continue;
            }
            let points: Vec<[f32; 2]> = curve.samples().into_iter().map(px).collect();
            for w in points.windows(2) {
                let (a, b) = (w[0], w[1]);
                let ab = [b[0] - a[0], b[1] - a[1]];
                let len2 = (ab[0] * ab[0] + ab[1] * ab[1]).max(1e-6);
                let t = (((cursor[0] - a[0]) * ab[0] + (cursor[1] - a[1]) * ab[1]) / len2)
                    .clamp(0., 1.);
                let d = (cursor[0] - a[0] - ab[0] * t).hypot(cursor[1] - a[1] - ab[1] * t);
                if d <= 8. && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, index));
                }
            }
        }
        let picked = best.map(|(_, index)| index);
        if self.snap.shift && self.selected_curve.is_some() && picked.is_some() && picked != self.selected_curve {
            // Shift-click: a second curve, for Parallel and the like.
            self.paired_curve = picked;
            return true;
        }
        self.selected_curve = picked;
        self.paired_curve = None;
        self.selected_curve.is_some()
    }
    /// Bevel an edge: the fillet tool's edge picking with a flat cut.
    pub fn chamfer(&mut self) {
        self.fillet();
        self.chamfer = true;
    }
    /// Start the fillet or chamfer on edges picked in Edge mode. They must all be
    /// on one body: the first edge's. Edges on other bodies are left out.
    pub fn use_selected_edges(
        &mut self,
        doc: &Document,
        kernel: &dyn cad_plop::Plop,
        hits: &[crate::selection::EdgeHit],
    ) {
        let Some(first) = hits.first() else {
            return;
        };
        let Some(index) = doc.index_of(first.body) else {
            return;
        };
        if !doc.is_body_shown(first.body) || doc.is_body_locked(first.body) {
            return;
        }
        let Ok(edges) = kernel.edges(&doc.bodies()[index]) else {
            return;
        };
        let mut picks = hits
            .iter()
            .filter(|hit| hit.body == first.body)
            .filter_map(|hit| edges.get(hit.index))
            .map(|edge| EdgePick::from_edge(first.body, edge));
        let Some(edge) = picks.next() else {
            return;
        };
        self.more_edges = picks.collect();
        self.tool = Tool::Fillet { edge, hover: None };
        let skipped = hits.len() - 1 - self.more_edges.len();
        if skipped > 0 {
            self.status = Some(format!(
                "Left out {skipped} edges on other bodies: one body at a time"
            ));
        }
    }

    /// The body and edges (ends and middle) chosen in the fillet or chamfer tool.
    fn fillet_edges(&self) -> Option<(BodyId, Vec<[Point; 3]>)> {
        let Tool::Fillet { edge, .. } = self.tool else {
            return None;
        };
        let edges = std::iter::once(edge)
            .chain(self.more_edges.iter().copied())
            .map(|e| [e.start, e.end, e.mid])
            .collect();
        Some((edge.id, edges))
    }

    /// Max: set the size to the largest one Open CASCADE verifies on all the chosen
    /// edges together, keeping the typed size to go back to.
    fn apply_max(&mut self, doc: &Document, kernel: &dyn Plop) {
        let Some((id, edges)) = self.fillet_edges() else {
            return;
        };
        let Some(index) = doc.index_of(id) else {
            return;
        };
        let body = &doc.bodies()[index];
        let (low, high) = body.bounds();
        let upper = (0..3).map(|i| high[i] - low[i]).fold(0., f64::max);
        let typed = match self.max_applied {
            Some((typed, max)) if self.size() == max => typed,
            _ => self.size(),
        };
        match gizmo::largest_round(kernel, body, &edges, self.chamfer, upper) {
            Some(max) => {
                *self.size_mut() = max;
                self.max_applied = Some((typed, max));
                self.error = None;
            }
            None => self.error = Some("No size works on these edges together.".into()),
        }
    }

    fn size(&self) -> f64 {
        if self.chamfer {
            self.chamfer_distance
        } else {
            self.radius
        }
    }

    fn size_mut(&mut self) -> &mut f64 {
        if self.chamfer {
            &mut self.chamfer_distance
        } else {
            &mut self.radius
        }
    }

    /// Hollow a body, leaving one flat face open.
    pub fn shell(&mut self) {
        self.cancel();
        self.status = None;
        self.tool = Tool::ShellPick;
    }
    /// Ask the app for a file or history action, as the toolbar does.
    pub fn ask(&mut self, request: Request) {
        self.request = Some(request);
    }
    /// A newer explicit opening request must take priority over a prepared template.
    pub fn has_scene_open_request(&self) -> bool {
        matches!(self.request, Some(Request::Open | Request::NewFromTemplate))
    }

    /// The toolbar's file or history request, once.
    pub fn take_request(&mut self) -> Option<Request> {
        self.request.take()
    }

    /// The body that would replace a committed one if the current tool were applied.
    fn candidate(&self, doc: &Document) -> Option<(BodyId, Result<Body, String>)> {
        if matches!(self.tool, Tool::SketchExtrude { .. } | Tool::Extrude { .. })
            && self.extrude_op != ExtrudeOp::Auto
        {
            return match self.extrude_operation(doc)? {
                Ok((id, body)) => Some((id, Ok(body))),
                Err(_) => None,
            };
        }
        if let Tool::OffsetSolid { id, distance } = self.tool {
            let candidate = if !doc.is_body_shown(id) || doc.is_body_locked(id) {
                Err("Pick a visible, unlocked body.".into())
            } else if let Some(body) = doc.index_of(id).and_then(|i| doc.bodies().get(i)) {
                body.offset_solid(distance).map_err(str::to_owned)
            } else {
                Err("That body is no longer in the scene.".into())
            };
            return Some((id, candidate));
        }
        if let Tool::Draft { id, point, normal } = self.tool {
            let body = &doc.bodies()[doc.index_of(id)?];
            let mut direction = [0.; 3];
            direction[self.draft_axis] = 1.;
            let (low, high) = body.bounds();
            let mut neutral = [0.; 3];
            neutral[self.draft_axis] = if self.draft_top {
                high[self.draft_axis]
            } else {
                low[self.draft_axis]
            };
            let drafted = body.drawn().with_feature(Feature::Draft {
                point,
                normal,
                direction,
                neutral,
                angle: self.draft_angle,
            });
            return Some((id, drafted.map_err(str::to_owned)));
        }
        if let Some(joined) = self.pattern_joined(doc) {
            return Some(joined);
        }
        let face_step = match self.tool {
            Tool::RemoveFace { id, point } => Some((id, Feature::RemoveFace { point })),
            Tool::OffsetFace {
                id, point, offset, ..
            } if offset != 0. => Some((
                id,
                Feature::OffsetFace {
                    point,
                    distance: offset,
                },
            )),
            Tool::OffsetFace { .. } => return None,
            _ => None,
        };
        if let Some((id, feature)) = face_step {
            let body = &doc.bodies()[doc.index_of(id)?];
            return Some((
                id,
                body.drawn().with_feature(feature).map_err(str::to_owned),
            ));
        }
        if let Tool::PushFace {
            id,
            point,
            normal,
            offset,
            ..
        } = self.tool
        {
            if offset == 0. {
                return None;
            }
            let body = &doc.bodies()[doc.index_of(id)?];
            let pushed = body.drawn().with_feature(Feature::Push {
                point,
                normal,
                distance: offset,
            });
            return Some((id, pushed.map_err(str::to_owned)));
        }
        if let (Tool::SketchExtrude { distance, .. }, Some((profile, Some(host)))) =
            (self.tool, self.extrude.clone())
        {
            if distance == 0. {
                return None;
            }
            let body = &doc.bodies()[doc.index_of(host)?];
            let mut result = body
                .drawn()
                .with_feature(Feature::Extrude { profile, distance });
            // Holes go through a boss; islands stay standing in a pocket.
            let op = if distance > 0. {
                BooleanOp::Subtract
            } else {
                BooleanOp::Union
            };
            for hole in &self.extrude_holes {
                result = result.and_then(|b| {
                    let prism = Body::extrude_profile(hole.clone(), distance)?;
                    b.with_feature(Feature::Boolean {
                        op,
                        body: Box::new(prism),
                    })
                });
            }
            return Some((host, result.map_err(str::to_owned)));
        }
        if let Tool::Combine { target, tool, op } = self.tool {
            let other = doc.bodies()[doc.index_of(tool)?].clone();
            let body = &doc.bodies()[doc.index_of(target)?];
            let combined = body.drawn().with_feature(Feature::Boolean {
                op,
                body: Box::new(other),
            });
            return Some((target, combined.map_err(str::to_owned)));
        }
        if let Tool::Move { .. } | Tool::PlaceOnFace { .. } | Tool::Rotate { .. } = self.tool {
            let (id, motion) = self.tool_motion(doc)?;
            let body = &doc.bodies()[doc.index_of(id)?];
            return Some((id, body.moved(&motion).map_err(str::to_owned)));
        }
        if let Tool::DragFace {
            id,
            axis,
            positive,
            offset,
            ..
        } = self.tool
        {
            let body = &doc.bodies()[doc.index_of(id)?];
            let (mut origin, mut size) = (body.origin(), body.size());
            size[axis] += offset;
            if !positive {
                origin[axis] -= offset;
            }
            let moved = body
                .reshaped(origin, size)
                .map_err(|_| "The face cannot move past the opposite face.".to_string());
            return Some((id, moved));
        }
        let (id, feature) = match self.tool {
            // Nothing to preview until the distance moves off zero.
            Tool::SketchExtrude { distance: 0.0, .. } => return None,
            Tool::SketchExtrude { distance, .. } => {
                let (profile, Some(host)) = self.extrude.clone()? else {
                    return None;
                };
                (host, Feature::Extrude { profile, distance })
            }
            Tool::Hole(place) if self.blind_hole => {
                let feature = blind_hole::feature(place, self.diameter, self.blind_depth);
                match feature {
                    Ok(feature) => {
                        if !doc.is_body_shown(place.id) || doc.is_body_locked(place.id) {
                            return Some((place.id, Err("Pick a visible, unlocked body.".into())));
                        }
                        (place.id, feature)
                    }
                    Err(error) => return Some((place.id, Err(error))),
                }
            }
            Tool::Hole(place) => match self.insert {
                Some(i) => {
                    let insert = cad_fit::inserts::INSERTS[i];
                    match cad_fit::inserts::feature(
                        place.centre(),
                        place.inward(),
                        self.insert_hole,
                        insert.depth(),
                    ) {
                        Ok(feature) => (place.id, feature),
                        Err(error) => return Some((place.id, Err(error.into()))),
                    }
                }
                None => (place.id, place.feature(self.diameter)),
            },
            Tool::Fillet { edge, .. } if !self.more_edges.is_empty() || edge.curved => (
                edge.id,
                Feature::Round {
                    edges: std::iter::once(edge)
                        .chain(self.more_edges.iter().copied())
                        .map(|e| [e.start, e.end, e.mid])
                        .collect(),
                    size: if self.chamfer {
                        self.chamfer_distance
                    } else {
                        self.radius
                    },
                    bevel: self.chamfer,
                },
            ),
            Tool::Fillet { edge, .. } if self.chamfer => (
                edge.id,
                Feature::Chamfer {
                    start: edge.start,
                    end: edge.end,
                    distance: self.chamfer_distance,
                },
            ),
            Tool::Fillet { edge, .. } => (
                edge.id,
                Feature::Fillet {
                    start: edge.start,
                    end: edge.end,
                    radius: self.radius,
                },
            ),
            Tool::Shell { id, point, normal } => (
                id,
                Feature::Shell {
                    point,
                    normal,
                    thickness: self.thickness,
                },
            ),
            _ => return None,
        };
        let body = &doc.bodies()[doc.index_of(id)?];
        // A plain box becomes a drawn block so it can take the feature.
        Some((
            id,
            body.drawn().with_feature(feature).map_err(str::to_owned),
        ))
    }

    /// The blind pocket's preview and Apply must pass the same material
    /// allowance check; an ordinary shallow Boolean cut alone is not proof
    /// that the floor and sides are intact.
    fn checked_candidate(&self, doc: &Document, kernel: &Kernel) -> Option<(BodyId, Result<Body, String>)> {
        let (id, candidate) = self.candidate(doc)?;
        if let Tool::Hole(place) = self.tool {
            if self.blind_hole {
                return Some((id, candidate.and_then(|body| {
                    let source = doc.index_of(id).and_then(|i| doc.bodies().get(i))
                        .ok_or("That body is no longer in the scene.")?;
                    blind_hole::validate(kernel, source, &body, place, self.diameter, self.blind_depth, self.blind_allowance)?;
                    Ok(body)
                })));
            }
        }
        Some((id, candidate))
    }

    /// A rigid drag can draw the original mesh at a translated position.
    /// Exact previews are still needed before operations such as section cuts.
    pub fn viewport_preview(
        &self,
        doc: &Document,
        kernel: &OcctKernel,
        allow_mesh_move: bool,
    ) -> PreviewBodies {
        if let Tool::Move { id, .. } = self.tool {
            // A whole board moves together, so it takes the exact preview. A
            // part on its own slides along the board.
            let offset = match self.tool_motion(doc) {
                Some((_, motion)) if motion.is_translation() => motion.point([0.; 3]),
                _ => [0.; 3],
            };
            if allow_mesh_move
                && self.board_motion(doc).is_none()
                && self.grip_drag.is_some()
                && offset != [0.; 3]
                && offset.iter().all(|value| value.is_finite())
                && doc.index_of(id).is_some()
            {
                return (
                    doc.ids()
                        .zip(doc.bodies())
                        .filter(|&(id, _)| doc.is_body_shown(id))
                        .map(|(id, body)| (id, body.clone()))
                        .collect(),
                    Some((id, offset)),
                );
            }
        }
        (self.preview(doc, kernel), None)
    }

    /// Keep a long Move preview inside the shared depth range without changing
    /// the framing or rebuilding the mesh during a drag.
    pub fn move_depth_view(
        &self,
        view: View,
        doc: &Document,
        shown: &[(BodyId, Body)],
        translation: Option<(BodyId, Point)>,
        kernel: &OcctKernel,
    ) -> View {
        let Tool::Move { id, offset } = self.tool else {
            return view;
        };
        if offset == [0.; 3] {
            return view;
        }
        // Moving a board piece also moves the substrate and its siblings.
        // Extend depth for all their shown geometry, not only the picked
        // component. The hidden parts have already been removed from shown.
        let board = crate::board::is_board_piece(doc, id);
        shown.iter()
            .filter(|(other, _)| *other == id || board && crate::board::is_board_piece(doc, *other))
            .fold(view, |view, (other, body)| {
                // Recipe bounds can omit material grown by an Extrude, Push,
                // or OffsetFace. Use the same cached evaluated geometry as
                // the rendered body, or the analytic stand-in on failure.
                let evaluated = kernel.evaluate(body);
                let (low, high) = match evaluated.as_ref() {
                    Ok(result) => (result.facts.lower, result.facts.upper),
                    Err(_) => body.bounds(),
                };
                match translation {
                    Some((moved, shift)) if moved == *other => view.including_depth_bounds(
                        std::array::from_fn(|i| low[i] + shift[i]),
                        std::array::from_fn(|i| high[i] + shift[i]),
                    ),
                    // Exact previews are already in their translated positions.
                    _ => view.including_depth_bounds(low, high),
                }
            })
    }

    pub fn move_mesh_view(body: BodyId, view: View, translation: Option<(BodyId, Point)>) -> View {
        match translation {
            Some((id, offset)) if id == body => view.following(-glam::DVec3::from_array(offset)),
            _ => view,
        }
    }

    /// Bodies to display: the committed ones, with a valid hole or fillet preview
    /// substituted. Nothing here touches history.
    pub fn preview(&self, doc: &Document, kernel: &OcctKernel) -> Vec<(BodyId, Body)> {
        let mut bodies: Vec<(BodyId, Body)> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        // Assembly, section, and motion views still need an exact moved recipe,
        // but rigid translation need not rebuild its cuts/fillets/tessellation.
        // Use the existing evaluated B-rep placement for a valid CAD source.
        // Mesh-only imports, boards and unsuccessful placement use the usual
        // candidate/evaluate path and its error behavior instead.
        let placed_move = match self.tool {
            Tool::Move { id, offset } if offset != [0.; 3]
                && offset.iter().all(|v| v.is_finite()) && !crate::board::is_board_piece(doc, id) => {
                doc.index_of(id).and_then(|i| {
                    let source = &doc.bodies()[i];
                    if source.is_mesh() { return None; }
                    let evaluated = kernel.evaluate(source);
                    if !evaluated.as_ref().as_ref().is_ok_and(|solid| solid.facts.valid && solid.facts.solids > 0) {
                        return None;
                    }
                    kernel.translated(source, offset).ok().map(|body| (id, Ok(body)))
                })
            }
            _ => None,
        };
        if let Some((id, Ok(body))) = placed_move.or_else(|| self.checked_candidate(doc, kernel)) {
            if kernel.evaluate(&body).is_ok() {
                bodies[doc.index_of(id).unwrap()].1 = body;
                // The second body of a combine becomes part of the first.
                if let Tool::Combine { tool, .. } = self.tool {
                    bodies.retain(|(id, _)| *id != tool);
                }
            }
        }
        // Moving or turning the Board shows every part going with it.
        if let Some((id, motion)) = self.board_motion(doc) {
            for (other, body) in &mut bodies {
                if *other != id && crate::board::is_board_piece(doc, *other) {
                    if let Ok(moved) = body.moved(&motion) {
                        *body = moved;
                    }
                }
            }
        }
        if let Some(Ok(body)) = self.new_body(doc, kernel) {
            if kernel.evaluate(&body).is_ok() {
                bodies.push((doc.next_body_id(), body));
            }
        }
        if let Some((id, Ok(plan))) = self.split_pieces(doc, kernel) {
            if !kernel.evaluate(&plan.low).is_ok() || !kernel.evaluate(&plan.high).is_ok() {
                return bodies;
            }
            bodies[doc.index_of(id).unwrap()].1 = plan.low;
            // Shown a little apart so the cut is visible.
            let mut gap = [0.; 3];
            gap[self.split_axis] = 1.5;
            if let Ok(apart) = plan.high.moved(&Motion::translation(gap)) {
                if kernel.evaluate(&apart).is_ok() {
                    bodies.push((doc.next_body_id(), apart));
                }
            }
            if let Some(pin) = plan.pin {
                if kernel.evaluate(&pin).is_ok() {
                    bodies.push((doc.later_body_id(1), pin));
                }
            }
        }
        if let Some(Ok(copies)) = self.pattern_copies(doc, kernel) {
            for (k, copy) in copies.into_iter().enumerate() {
                if kernel.evaluate(&copy).is_ok() {
                    bodies.push((doc.later_body_id(k), copy));
                }
            }
        }
        bodies
    }

    /// Include the actual solid preview in the depth range, not the old sketch
    /// or host bounds. All bodies and grid lines must use the same depth scale.
    pub fn extrusion_view(
        &self,
        view: View,
        shown: &[(BodyId, Body)],
        kernel: &OcctKernel,
    ) -> View {
        if !matches!(
            self.tool, Tool::SketchExtrude { .. } | Tool::Extrude { .. } | Tool::OffsetSolid { .. }
        ) {
            return view;
        }
        shown.iter().fold(view, |view, (_, body)| {
            match kernel.evaluate(body).as_ref() {
                Ok(result) => view.including_depth_bounds(result.facts.lower, result.facts.upper),
                Err(_) => view,
            }
        })
    }

    /// A new body from extruding a sketch that is not on any body's face.
    fn new_body(&self, doc: &Document, kernel: &Kernel) -> Option<Result<Body, String>> {
        if let Some(tool) = &self.shape_tool {
            return tool.checked_candidate(doc, kernel);
        }
        let Tool::SketchExtrude { .. } = self.tool else {
            return None;
        };
        let hosted = matches!(self.extrude, Some((_, Some(_))));
        match self.extrude_op {
            ExtrudeOp::Auto if hosted => None,
            ExtrudeOp::Auto | ExtrudeOp::New => Some(self.swept()?.map_err(str::to_owned)),
            ExtrudeOp::Join | ExtrudeOp::Cut | ExtrudeOp::Intersect => None,
        }
    }

    /// The solid the current extrusion sweeps out on its own, holes included.
    fn swept(&self) -> Option<Result<Body, &'static str>> {
        match self.tool {
            Tool::SketchExtrude { distance, .. } if distance != 0. => {
                let (profile, _) = self.extrude.clone()?;
                let mut body = Body::extrude_profile(profile, distance);
                for hole in &self.extrude_holes {
                    body = body.and_then(|b| {
                        let prism = Body::extrude_profile(hole.clone(), distance)?;
                        b.with_feature(Feature::Boolean {
                            op: BooleanOp::Subtract,
                            body: Box::new(prism),
                        })
                    });
                }
                Some(body)
            }
            Tool::Extrude { profile, height, .. } if height != 0. => Some(Body::extrude_rectangle(
                profile.base,
                profile.width,
                profile.depth,
                height,
            )),
            _ => None,
        }
    }

    /// The body a Join, Cut or Intersect works on: the one picked, else the
    /// body the sketch was drawn on, else the first body the extrusion reaches.
    pub(super) fn extrude_target(&self, doc: &Document) -> Option<BodyId> {
        let usable = |id: BodyId| {
            doc.index_of(id).is_some() && doc.is_body_shown(id) && !doc.is_body_locked(id)
        };
        if let Some(id) = self.extrude_target.filter(|&id| usable(id)) {
            return Some(id);
        }
        if let Tool::SketchExtrude { .. } = self.tool {
            let host = self.extrude.as_ref().and_then(|(_, host)| *host);
            let face = self.sketch_face.map(|area| area.owner.0);
            if let Some(id) = host.or(face).filter(|&id| usable(id)) {
                return Some(id);
            }
        }
        let (low, high) = self.swept()?.ok()?.bounds();
        doc.ids().zip(doc.bodies()).find_map(|(id, body)| {
            let (l, h) = body.bounds();
            let overlaps = (0..3).all(|i| l[i] < high[i] - 1e-9 && low[i] < h[i] - 1e-9);
            (overlaps && usable(id)).then_some(id)
        })
    }

    /// A Join, Cut or Intersect of the current extrusion with its target body.
    /// None when the operation doesn't change another body or there is nothing
    /// to extrude yet.
    fn extrude_operation(&self, doc: &Document) -> Option<Result<(BodyId, Body), String>> {
        let op = self.extrude_op.boolean()?;
        let swept = self.swept()?;
        let Some(id) = self.extrude_target(doc) else {
            return Some(Err(format!(
                "The extrusion doesn't reach a body to {}. Make it longer, or pick a body.",
                self.extrude_op.label().to_lowercase()
            )));
        };
        let target = &doc.bodies()[doc.index_of(id)?];
        let result = swept.and_then(|swept| {
            target.drawn().with_feature(Feature::Boolean { op, body: Box::new(swept) })
        });
        Some(result.map(|body| (id, body)).map_err(str::to_owned))
    }

    /// New bodies from the pattern tool when its copies stay separate.
    fn pattern_copies(&self, doc: &Document, kernel: &Kernel) -> Option<Result<Vec<Body>, String>> {
        if self.pattern.join {
            return None;
        }
        self.pattern_result(doc, Some(kernel)).map(|(_, copies)| copies)
    }

    /// Track the straight edge under the cursor while the fillet tool is active.
    #[allow(clippy::too_many_arguments)]
    pub fn hover(
        &mut self,
        pos: [f32; 2],
        view: View,
        display: &Projection,
        doc: &Document,
        kernel: &OcctKernel,
        viewport: [f32; 2],
        threshold_px: f32,
    ) {
        self.snapped = None;
        self.face = None;
        self.markers.clear();
        self.grip_hover = None;
        self.measure_hover = None;
        self.reach = (viewport, threshold_px);
        if self.shape_tool.as_ref().is_some_and(ShapeTool::direct_pipe_active) {
            self.measure_hover = pipe_point(pos, view, display, doc, kernel, viewport, threshold_px);
            return;
        }
        if let Tool::PlaceOnFace { id, .. } = self.tool {
            let target = self.placement_target(id, pos, view, display, doc, kernel);
            if let Some((area, point, offset)) = target {
                self.face = Some(area);
                self.snapped = Some((pos, point));
                self.tool = Tool::PlaceOnFace {
                    id,
                    offset: Some(offset),
                };
            } else {
                self.tool = Tool::PlaceOnFace { id, offset: None };
            }
            return;
        }
        if let Tool::Measure { .. } = self.tool {
            self.measure_hover =
                measure_point(pos, view, display, doc, kernel, viewport, threshold_px);
        }
        if self.grip_drag.is_none() {
            self.grip_hover = self.grip_at(pos, view, doc, viewport, threshold_px);
        }
        let placing = self.placing();
        if placing {
            let mut targets = snapping::targets(doc, kernel);
            // Points of the polyline in progress, so it can be closed exactly.
            targets.extend(self.sketch_points.iter().map(|&point| Target {
                point,
                kind: SnapKind::Endpoint,
            }));
            let snap = self.snap;
            let on = |origin: Point, normal: Point| {
                snapping::on_plane(
                    pos,
                    view,
                    origin,
                    normal,
                    &targets,
                    viewport,
                    threshold_px,
                    snap,
                )
            };
            let under =
                camera::pick(display, pos).and_then(|(id, face)| face_area(doc, kernel, id, face));
            match self.tool {
                // Over a body's flat face the rectangle starts on that face.
                Tool::Rectangle if under.is_some() => {
                    let plane = sketch_plane_at(pos, display, doc, kernel);
                    self.face = under;
                    self.markers = snapping::on_plane_targets(&targets, plane.origin, plane.normal);
                    self.snapped = on(plane.origin, plane.normal).map(|s| (pos, s));
                }
                Tool::FaceCorner { plane, .. } => {
                    self.markers = snapping::on_plane_targets(&targets, plane.origin, plane.normal);
                    if let Some(s) = on(plane.origin, plane.normal) {
                        if let Tool::FaceCorner { end, .. } = &mut self.tool {
                            *end = s.point;
                        }
                        self.snapped = Some((pos, s));
                    }
                }
                Tool::Rectangle | Tool::Corner { .. } => {
                    self.markers = snapping::on_plane_targets(&targets, [0.; 3], [0., 0., 1.]);
                    if let Some(s) = on([0.; 3], [0., 0., 1.]) {
                        if let Tool::Corner { end, .. } = &mut self.tool {
                            *end = [s.point[0], s.point[1]];
                        }
                        self.snapped = Some((pos, s));
                    }
                }
                Tool::Hole(place) => {
                    self.face = place.area;
                    self.markers = snapping::on_plane_targets(
                        &targets,
                        place.plane.origin,
                        place.plane.normal,
                    );
                    self.snapped = on(place.plane.origin, place.plane.normal).map(|s| (pos, s))
                }
                Tool::SketchLine { .. }
                | Tool::SketchCircle { .. }
                | Tool::SketchArc { .. }
                | Tool::SketchRect { .. }
                | Tool::SketchPolygon { .. }
                | Tool::SketchSpline { .. } => {
                    let plane = self
                        .sketch_plane()
                        .unwrap_or_else(|| sketch_plane_at(pos, display, doc, kernel));
                    self.face = if doc.active_workplane().is_some() {
                        None
                    } else if self.sketch_plane().is_some() {
                        self.sketch_face
                    } else {
                        under
                    };
                    self.markers = snapping::on_plane_targets(&targets, plane.origin, plane.normal);
                    self.snapped = on(plane.origin, plane.normal).map(|s| (pos, s));
                }
                _ => {
                    let found = camera::pick(display, pos).and_then(|(id, face)| {
                        let body = &doc.bodies()[doc.index_of(id)?];
                        let eval = kernel.evaluate(body);
                        let plane = eval
                            .as_ref()
                            .as_ref()
                            .ok()?
                            .mesh
                            .planes
                            .get(face.0)
                            .copied()
                            .flatten()?;
                        let s = on(plane.origin, plane.normal)?;
                        Some((
                            HolePlacement::new(
                                id,
                                plane,
                                s.point,
                                face_area(doc, kernel, id, face),
                            ),
                            s,
                        ))
                    });
                    self.hover_hole = found.as_ref().map(|(place, _)| *place);
                    if let Some(place) = self.hover_hole {
                        self.face = place.area;
                        self.markers = snapping::on_plane_targets(
                            &targets,
                            place.plane.origin,
                            place.plane.normal,
                        );
                    }
                    self.snapped = found.map(|(_, s)| (pos, s));
                }
            }
        }
        if matches!(self.tool, Tool::ExtrudePick) {
            self.extrude_hover = profile_under(pos, view, doc);
        }
        if let Tool::Trim { hover } = &mut self.tool {
            *hover = curve_near(pos, view, doc, viewport);
        }
        if let Tool::FilletPick { hover } | Tool::Fillet { hover, .. } = &mut self.tool {
            *hover = edge_under(pos, view, display, doc, kernel, viewport, threshold_px);
        }
    }
    /// The hover snap result for exactly this cursor position, if any.
    fn snapped_at(&self, pos: [f32; 2]) -> Option<&Snapped> {
        self.snapped
            .as_ref()
            .filter(|(at, _)| *at == pos)
            .map(|(_, s)| s)
    }

    pub fn rectangle(&mut self) {
        self.cancel();
        self.status = None;
        self.hover_hole = None;
        self.tool = Tool::Rectangle;
        self.error = None;
    }
    pub fn pull(&mut self) {
        self.cancel();
        self.status = None;
        self.hover_hole = None;
        self.tool = Tool::PickFace;
        self.error = None;
    }
    /// Leave the current tool. Never touches the document or its history.
    pub fn cancel(&mut self) {
        self.tool = Tool::Select;
        self.shape_tool = None;
        self.error = None;
        self.hint = None;
        self.sketch_points.clear();
        self.face = None;
        self.sketch_face = None;
        self.markers.clear();
        self.snapped = None;
        self.extrude_hover = None;
        self.extrude = None;
        self.measure_hover = None;
        self.grip_hover = None;
        self.grip_drag = None;
        self.more_edges.clear();
        self.extrude_holes.clear();
        self.extrude_op = ExtrudeOp::Auto;
        self.extrude_target = None;
        self.selected_curve = None;
        self.box_rect = None;
        self.dxf_problems.clear();
    }

    /// Measure tool: the distance between two points.
    pub fn measure_tool(&mut self) {
        self.cancel();
        self.status = None;
        self.tool = Tool::Measure {
            first: None,
            second: None,
        };
    }

    /// Combine tool. `selected`, if given, is the body that is kept.
    pub fn combine(&mut self, selected: Option<BodyId>) {
        self.cancel();
        self.status = None;
        self.tool = Tool::CombinePick { first: selected };
    }

    /// The move or turn being previewed: which body, and how it moves. A part on a circuit board only
    /// slides and turns along the board, so its motion is kept in the board.
    pub(crate) fn tool_motion(&self, doc: &Document) -> Option<(BodyId, Motion)> {
        let (id, motion) = self.raw_motion(doc)?;
        match crate::board::part_alone(doc, id, &motion) {
            Some(alone) => Some((id, alone)),
            None => Some((id, motion)),
        }
    }

    /// A move or turn that takes the whole circuit board along: the Board
    /// itself, or a part turned about an axis that would tilt it.
    pub(crate) fn board_motion(&self, doc: &Document) -> Option<(BodyId, Motion)> {
        let (id, motion) = self.raw_motion(doc)?;
        (crate::board::is_board_piece(doc, id)
            && crate::board::part_alone(doc, id, &motion).is_none())
        .then_some((id, motion))
    }

    fn raw_motion(&self, doc: &Document) -> Option<(BodyId, Motion)> {
        match self.tool {
            Tool::Move { id, offset } if offset != [0.; 3] => {
                Some((id, Motion::translation(offset)))
            }
            Tool::Rotate { id, axis, angle } if angle % 360. != 0. => {
                let body = &doc.bodies()[doc.index_of(id)?];
                Some((id, Motion::rotation(axis, angle, body.centre())))
            }
            _ => None,
        }
    }

    /// Move tool. Starts on `selected` when given, otherwise asks for a body.
    pub fn move_body(&mut self, selected: Option<BodyId>) {
        self.cancel();
        self.status = None;
        self.tool = match selected {
            Some(id) => Tool::Move {
                id,
                offset: [0.; 3],
            },
            None => Tool::TransformPick { rotate: false },
        };
    }
    fn place_on_face(&mut self, id: BodyId) {
        self.cancel();
        self.status = None;
        self.tool = Tool::PlaceOnFace { id, offset: None };
    }

    pub fn placing_body(&self) -> bool {
        matches!(self.tool, Tool::PlaceOnFace { .. })
    }

    pub fn clear_placement_hover(&mut self) -> bool {
        let Tool::PlaceOnFace { offset, .. } = &mut self.tool else {
            return false;
        };
        if offset.take().is_none() {
            return false;
        }
        self.face = None;
        self.snapped = None;
        true
    }

    /// Shift the rendered mesh during hover, without evaluating a new solid.
    pub fn placement_view(&self, body: BodyId, view: View) -> View {
        match self.tool {
            Tool::PlaceOnFace {
                id,
                offset: Some(offset),
            } if id == body => view.following(-glam::DVec3::from_array(offset)),
            _ => view,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn placement_target(
        &self,
        moving: BodyId,
        pos: [f32; 2],
        view: View,
        display: &Projection,
        doc: &Document,
        kernel: &OcctKernel,
    ) -> Option<(FaceArea, Snapped, Point)> {
        let ((id, face), _) = camera::nearest_face(display, pos, |(id, _)| id != moving)?;
        if display.locked.contains(&id) || doc.is_body_locked(moving) {
            return None;
        }
        let area = face_area(doc, kernel, id, face)?;
        let normal = glam::DVec3::from_array(area.plane.normal);
        let raw = view.on_plane(pos, area.plane.origin, area.plane.normal)?;
        // Use precisely the coordinates the face grid uses. At the edge or a hole,
        // keep the point under the cursor if rounding would leave this face.
        let snapped = area.point(area.axes.map(|axis| self.snap.apply(raw[axis])));
        let projected = view.project(snapped);
        let on_face = camera::nearest_face(display, [projected[0], projected[1]], |owner| {
            owner == area.owner
        })
        .is_some();
        let point = if self.snap.active() && on_face {
            snapped
        } else {
            raw
        };
        let body = &doc.bodies()[doc.index_of(moving)?];
        let evaluated = kernel.evaluate(body);
        let solid = evaluated.as_ref().as_ref().ok()?;
        let centre = glam::DVec3::from_array(body.centre());
        let low = solid
            .mesh
            .mesh
            .vertices
            .iter()
            .map(|&p| (glam::DVec3::from_array(p) - centre).dot(normal))
            .reduce(f64::min)?;
        let anchor = centre + low * normal;
        let offset = (glam::DVec3::from_array(point) - anchor).to_array();
        Some((
            area,
            Snapped {
                point,
                kind: None,
                guides: Vec::new(),
            },
            offset,
        ))
    }

    /// Rotate tool. Starts on `selected` when given, otherwise asks for a body.
    pub fn rotate_body(&mut self, selected: Option<BodyId>) {
        self.cancel();
        self.status = None;
        self.tool = match selected {
            Some(id) => Tool::Rotate {
                id,
                axis: 2,
                angle: 0.,
            },
            None => Tool::TransformPick { rotate: true },
        };
    }

    /// Centre and arrow length of the body being moved, where it would be now.
    fn arrows(&self, doc: &Document) -> Option<(Point, f64)> {
        let (id, offset) = match self.tool {
            Tool::Move { id, offset, .. } => (id, offset),
            Tool::Rotate { id, .. } => (id, [0.; 3]),
            _ => return None,
        };
        let body = &doc.bodies()[doc.index_of(id)?];
        let c = body.centre();
        let size = body.size();
        let length = 0.5 * size[0].max(size[1]).max(size[2]) + 12.;
        Some(([0, 1, 2].map(|i| c[i] + offset[i]), length))
    }

    /// True when a press here should go to the tool at once rather than orbit:
    /// the cursor is on a gizmo handle.
    pub fn grabs(&self) -> bool {
        self.grip_drag.is_none() && self.grip_hover.is_some()
    }

    pub fn profile_solid(&mut self, kind: ShapeKind) {
        self.cancel();
        self.status = None;
        self.shape_tool = Some(ShapeTool::new(kind));
        self.tool = Tool::ProfileSolid;
    }

    pub fn extrude_sketch(&mut self) {
        self.cancel();
        self.tool = Tool::ExtrudePick;
    }

    pub fn line(&mut self) {
        self.cancel();
        self.tool = Tool::SketchLine { plane: None };
    }
    pub fn circle(&mut self) {
        self.cancel();
        self.tool = Tool::SketchCircle {
            plane: None,
            centre: None,
        };
    }
    pub fn arc(&mut self) {
        self.cancel();
        self.tool = Tool::SketchArc {
            plane: None,
            centre: None,
            start: None,
        };
    }

    pub fn uses_ground_grid(&self) -> bool {
        matches!(
            self.tool,
            Tool::Rectangle | Tool::Corner { .. } | Tool::Extrude { .. }
        )
    }

    pub fn workplane_changed(&mut self) {
        if self.sketch_plane().is_some() {
            self.cancel();
        }
        self.snapped = None;
        self.sketch_face = None;
        self.markers.clear();
    }

    fn sketch_plane(&self) -> Option<Plane> {
        match self.tool {
            Tool::SketchLine { plane }
            | Tool::SketchCircle { plane, .. }
            | Tool::SketchArc { plane, .. }
            | Tool::SketchRect { plane, .. }
            | Tool::SketchPolygon { plane, .. }
            | Tool::SketchSpline { plane } => plane,
            _ => None,
        }
    }

    /// Tools that place points on a plane, with snapping, markers and the face grid.
    fn placing(&self) -> bool {
        matches!(
            self.tool,
            Tool::Rectangle
                | Tool::Corner { .. }
                | Tool::FaceCorner { .. }
                | Tool::HolePick
                | Tool::Hole(_)
        ) || self.sketching()
    }

    /// Grid on the face being worked on: lines at multiples of the snap step (the
    /// same positions snapping uses), heavier every fifth, and amber centre lines.
    pub fn face_lines(
        &self,
        doc: &Document,
        kernel: &OcctKernel,
        selection: Option<(BodyId, FaceId)>,
        view: View,
    ) -> Vec<camera::Line> {
        if !self.grid {
            return Vec::new();
        }
        let tool_face = match self.tool {
            Tool::Hole(place) => place.area,
            _ if self.placing() || self.placing_body() => self.face,
            _ => None,
        };
        let area = tool_face.or_else(|| {
            let (id, face) = selection?;
            face_area(doc, kernel, id, face)
        });
        let Some(area) = area else {
            return Vec::new();
        };
        let (id, face) = area.owner;
        let Some(body) = doc
            .index_of(id)
            .filter(|_| doc.is_body_shown(id))
            .map(|i| &doc.bodies()[i])
        else {
            return Vec::new();
        };
        let evaluated = kernel.evaluate(body);
        let Ok(solid) = evaluated.as_ref() else {
            return Vec::new();
        };
        let mesh = &solid.mesh.mesh;
        let triangles: Vec<_> = mesh
            .triangles
            .iter()
            .zip(&mesh.triangle_faces)
            .filter(|&(_, &owner)| owner == face)
            .map(|(indices, _)| indices.map(|i| area.axes.map(|a| mesh.vertices[i][a])))
            .collect();
        let (lo, hi) = (area.low, area.high);
        let mut lines = Vec::new();
        let mut push = |axis: usize, at, color, width, bias| {
            for (start, end) in face_grid_intervals(&triangles, axis, at) {
                let (mut a, mut b) = ([at; 2], [at; 2]);
                a[1 - axis] = start;
                b[1 - axis] = end;
                lines.push(camera::Line {
                    a: view.project(area.point(a)),
                    b: view.project(area.point(b)),
                    color,
                    width,
                    bias,
                });
            }
        };
        let extent = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        let mut step = self.snap.step;
        while extent / step > 60. {
            step *= 5.;
        }
        // A small face should still show several divisions at large snap settings.
        if !self.placing_body() {
            step = step.min(extent / 4.);
        }
        if step > 0. {
            for axis in 0..2 {
                let first = (lo[axis] / step).ceil() as i64;
                let last = (hi[axis] / step).floor() as i64;
                for n in first..=last {
                    let at = n as f64 * step;
                    if at <= lo[axis] + 1e-9 || at >= hi[axis] - 1e-9 {
                        continue;
                    }
                    if n % 5 == 0 {
                        push(axis, at, [0.10, 0.16, 0.23], 1.3, 0.0008);
                    } else {
                        push(axis, at, [0.17, 0.23, 0.30], 0.9, 0.0008);
                    }
                }
            }
        }
        let centre = if tool_face.is_some() {
            [0.98, 0.74, 0.30]
        } else {
            [0.55, 0.76, 0.99]
        };
        for axis in 0..2 {
            push(axis, 0.5 * (lo[axis] + hi[axis]), centre, 1.1, 0.0009);
        }
        lines
    }

    fn sketching(&self) -> bool {
        matches!(
            self.tool,
            Tool::SketchLine { .. }
                | Tool::SketchCircle { .. }
                | Tool::SketchArc { .. }
                | Tool::SketchRect { .. }
                | Tool::SketchPolygon { .. }
                | Tool::SketchSpline { .. }
        )
    }

    /// Commit the spline through the points clicked so far.
    pub fn finish_spline(&mut self, doc: &mut Document, closed: bool) {
        let curves = cad_model::spline_through(&self.sketch_points, closed);
        if curves.is_empty() {
            self.error = Some("Click at least two points for a spline.".into());
            return;
        }
        match doc.sketch(curves) {
            Ok(()) => {
                self.spline();
                self.status = Some(if closed {
                    "Added a closed spline".into()
                } else {
                    "Added a spline".into()
                });
            }
            Err(e) => self.error = Some(e.into()),
        }
    }

    /// Add a closed shape of lines as one sketch and start the same tool again.
    fn add_shape(&mut self, doc: &mut Document, corners: Vec<Point>, label: &str) {
        let curves = (0..corners.len())
            .map(|i| Curve::Line {
                a: corners[i],
                b: corners[(i + 1) % corners.len()],
            })
            .collect();
        match doc.sketch(curves) {
            Ok(()) => {
                if matches!(self.tool, Tool::SketchRect { .. }) {
                    self.rect_sketch();
                } else {
                    self.polygon();
                }
                self.status = Some(format!("Added {label}"));
            }
            Err(e) => self.error = Some(e.into()),
        }
    }

    /// Commit the polyline drawn so far (two or more points) as one undo step.
    pub fn finish_line(&mut self, doc: &mut Document) {
        let segments: Vec<Curve> = self
            .sketch_points
            .windows(2)
            .map(|w| Curve::Line { a: w[0], b: w[1] })
            .collect();
        if segments.is_empty() {
            self.error = Some("Click at least two points for a line.".into());
            return;
        }
        let count = segments.len();
        match doc.sketch(segments) {
            Ok(()) => {
                self.line();
                self.status = Some(format!(
                    "Added {count} line{}",
                    if count == 1 { "" } else { "s" }
                ));
            }
            Err(e) => self.error = Some(e.into()),
        }
    }

    fn add_curve(&mut self, doc: &mut Document, curve: Curve, label: &str) {
        match doc.sketch(vec![curve]) {
            Ok(()) => {
                match self.tool {
                    Tool::SketchCircle { .. } => self.circle(),
                    _ => self.arc(),
                }
                self.status = Some(format!("Added {label}"));
            }
            Err(e) => self.error = Some(e.into()),
        }
    }
    pub fn active(&self) -> bool {
        !matches!(self.tool, Tool::Select)
    }
    pub fn dragging(&self) -> bool {
        (matches!(
            self.tool,
            Tool::DragFace { .. }
                | Tool::PushFace { .. }
                | Tool::OffsetFace { .. }
                | Tool::DragHandle { .. }
        ) || self.grip_drag.is_some())
            && !self.typing()
    }
}

/// A status message cut down to a History step name: its first sentence,
/// without any detail after a colon. "Duplicated Board. Drag it away…" →
/// "Duplicated Board".
pub fn step_name(message: &str) -> String {
    let line = message.lines().next().unwrap_or("");
    let line = line.split(". ").next().unwrap_or(line);
    let line = line.split(": ").next().unwrap_or(line);
    line.trim().trim_end_matches('.').to_owned()
}

/// How long body `id` is along `axis`: the distance a draft's tilt acts over.
pub(super) fn draft_span(doc: &Document, id: BodyId, axis: usize) -> Option<f64> {
    let (low, high) = doc.bodies()[doc.index_of(id)?].bounds();
    let span = high[axis] - low[axis];
    (span > 1e-9).then_some(span)
}

/// How far a face tilted `angle` degrees moves over `span` mm.
pub(super) fn draft_shift(angle: f64, span: f64) -> f64 {
    span * angle.to_radians().tan()
}

/// The tilt, in degrees, that moves a face `shift` mm over `span` mm (capped
/// at the Draft tool's ±44.9°).
pub(super) fn draft_angle_for(shift: f64, span: f64) -> f64 {
    (shift / span).atan().to_degrees().clamp(-44.9, 44.9)
}

/// A measured length to the micrometre, without trailing zeros.
fn millimetres(v: f64) -> String {
    let text = format!("{:.3}", v);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The point under the cursor on face `face` of body `id`, and the face's outward
/// normal there, from the body's mesh.
fn face_point(
    pos: [f32; 2],
    view: View,
    doc: &Document,
    kernel: &OcctKernel,
    id: BodyId,
    face: FaceId,
) -> Option<(Point, Point)> {
    let body = &doc.bodies()[doc.index_of(id)?];
    let evaluated = kernel.evaluate(body);
    let mesh = &evaluated.as_ref().as_ref().ok()?.mesh.mesh;
    let mut best: Option<(f32, Point, Point)> = None;
    for (t, f) in mesh.triangles.iter().zip(&mesh.triangle_faces) {
        if *f != face {
            continue;
        }
        let p = t.map(|i| mesh.vertices[i]);
        let q = p.map(|v| view.project(v));
        let (ab, ac) = (
            [q[1][0] - q[0][0], q[1][1] - q[0][1]],
            [q[2][0] - q[0][0], q[2][1] - q[0][1]],
        );
        let area = ab[0] * ac[1] - ab[1] * ac[0];
        if area.abs() < 1e-12 {
            continue;
        }
        let ap = [pos[0] - q[0][0], pos[1] - q[0][1]];
        let b = (ap[0] * ac[1] - ap[1] * ac[0]) / area;
        let c = (ab[0] * ap[1] - ab[1] * ap[0]) / area;
        let a = 1. - b - c;
        if a < -1e-4 || b < -1e-4 || c < -1e-4 {
            continue;
        }
        let depth = a * q[0][2] + b * q[1][2] + c * q[2][2];
        if best.is_some_and(|(d, ..)| d <= depth) {
            continue;
        }
        let (a, b, c) = (f64::from(a), f64::from(b), f64::from(c));
        let point = [0, 1, 2].map(|i| a * p[0][i] + b * p[1][i] + c * p[2][i]);
        let n = cross(
            [0, 1, 2].map(|i| p[1][i] - p[0][i]),
            [0, 1, 2].map(|i| p[2][i] - p[0][i]),
        );
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        best = Some((depth, point, n.map(|v| v / l)));
    }
    best.map(|(_, point, normal)| (point, normal))
}

/// Unit vector along world axis `axis`, made to lie in the plane with `normal`.
fn in_plane(normal: Point, axis: usize) -> Point {
    let mut e = [0.; 3];
    e[axis] = 1.;
    let along = (0..3).map(|i| e[i] * normal[i]).sum::<f64>();
    let v = [0, 1, 2].map(|i| e[i] - along * normal[i]);
    let length = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    v.map(|x| x / length)
}

fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Corners of a rectangle with opposite corners `a` and `b`, its sides along the
/// plane's own axes (X and Y on the ground). `None` when it has no area.
fn rect_corners(a: Point, b: Point, normal: Point) -> Option<[Point; 4]> {
    let [first, _] = snapping::plane_axes(normal);
    let u = in_plane(normal, first);
    let v = cross(normal, u);
    let d = [0, 1, 2].map(|i| b[i] - a[i]);
    let (du, dv) = (
        (0..3).map(|i| d[i] * u[i]).sum::<f64>(),
        (0..3).map(|i| d[i] * v[i]).sum::<f64>(),
    );
    if du.abs() < 1e-9 || dv.abs() < 1e-9 {
        return None;
    }
    let at = |s: f64, t: f64| [0, 1, 2].map(|i| a[i] + u[i] * s + v[i] * t);
    Some([at(0., 0.), at(du, 0.), at(du, dv), at(0., dv)])
}

/// Corners of a regular polygon with `sides` sides around `centre`, one at `corner`.
fn polygon_corners(
    centre: Point,
    corner: Point,
    normal: Point,
    sides: usize,
) -> Option<Vec<Point>> {
    let r = distance(centre, corner);
    if r < 1e-9 || !(3..=64).contains(&sides) {
        return None;
    }
    let u = [0, 1, 2].map(|i| (corner[i] - centre[i]) / r);
    let v = cross(normal, u);
    Some(
        (0..sides)
            .map(|k| {
                let t = std::f64::consts::TAU * k as f64 / sides as f64;
                [0, 1, 2].map(|i| centre[i] + r * (t.cos() * u[i] + t.sin() * v[i]))
            })
            .collect(),
    )
}

/// A length as typed: up to 9 decimals, trailing zeros dropped, so 4.999998435
/// never shows as 5.0 and 5 shows as 5.
fn exact_mm(v: f64) -> String {
    let text = format!("{v:.9}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// Which way a face points, in words: an axis direction when it lines up with one.
fn facing(normal: Point) -> String {
    let names = [("+X", "−X"), ("+Y", "−Y"), ("+Z top", "−Z bottom")];
    for (axis, (plus, minus)) in names.iter().enumerate() {
        if (normal[axis].abs() - 1.).abs() < 1e-9 {
            return if normal[axis] > 0. { plus } else { minus }.to_string();
        }
    }
    format!("({})", format_point(normal))
}

/// The point to measure to under the cursor: the nearest visible snap point within
/// reach, else the point on the flat face under the cursor, else the ground.
#[allow(clippy::too_many_arguments)]
fn measure_point(
    pos: [f32; 2],
    view: View,
    display: &Projection,
    doc: &Document,
    kernel: &crate::engine_setting::Kernel,
    viewport: [f32; 2],
    threshold_px: f32,
) -> Option<(Point, Option<SnapKind>)> {
    resolve_point(pos, view, display, doc, kernel, viewport, threshold_px, false)
}

/// Direct pipe construction picks are stricter than measurement: locked
/// or unavailable displayed geometry cannot supply a point or reveal an
/// inferred ground point behind it.
#[allow(clippy::too_many_arguments)]
fn pipe_point(
    pos: [f32; 2], view: View, display: &Projection, doc: &Document, kernel: &Kernel,
    viewport: [f32; 2], threshold_px: f32,
) -> Option<(Point, Option<SnapKind>)> {
    if pipe_pose_active(view, display) { return None; }
    resolve_point(pos, view, display, doc, kernel, viewport, threshold_px, true)
}

fn pipe_pose_active(view: View, display: &Projection) -> bool {
    view.has_nonidentity_pose() || display.bodies.iter().any(|body| body.view.has_nonidentity_pose())
}

#[allow(clippy::too_many_arguments)]
fn resolve_point(
    pos: [f32; 2], view: View, display: &Projection, doc: &Document, kernel: &Kernel,
    viewport: [f32; 2], threshold_px: f32, editable_only: bool,
) -> Option<(Point, Option<SnapKind>)> {
    let front = if editable_only { camera::frontmost_face(display, pos) } else { None };
    if editable_only && front.is_some_and(|((id, _), _)| doc.index_of(id).is_none() || !doc.is_body_shown(id) || doc.is_body_locked(id)) {
        return None;
    }
    let px = |c: [f32; 2]| [c[0] * viewport[0] * 0.5, c[1] * viewport[1] * 0.5];
    let cursor = px(pos);
    let mut best: Option<(f32, Target)> = None;
    let targets = if editable_only { snapping::editable_targets(doc, kernel) } else { snapping::targets(doc, kernel) };
    for target in targets {
        if editable_only && !target.point.iter().all(|v| v.is_finite()) { continue; }
        let [x, y, z] = view.project(target.point);
        if editable_only && (!x.is_finite() || !y.is_finite() || !(0. ..=1.).contains(&z) || x.abs() > 1. || y.abs() > 1.) {
            continue;
        }
        let p = px([x, y]);
        let d = (p[0] - cursor[0]).hypot(p[1] - cursor[1]);
        if d > threshold_px.max(8.) || best.is_some_and(|(b, _)| b <= d) {
            continue;
        }
        // Points hidden behind a face don't count.
        let blocker = if editable_only { camera::frontmost_face(display, [x, y]) } else { camera::pick_with_depth(display, [x, y]) };
        if blocker.is_some_and(|(_, depth)| z > depth + 1e-3) {
            continue;
        }
        best = Some((d, target));
    }
    if let Some((_, target)) = best {
        return Some((target.point, Some(target.kind)));
    }
    if editable_only && curve_edits::locked_curve_near(pos, view, doc, viewport) { return None; }
    let picked = if editable_only { front.map(|(hit, _)| hit) } else { camera::pick(display, pos) };
    if let Some((id, face)) = picked {
        let body = &doc.bodies()[doc.index_of(id)?];
        if editable_only && !kernel.facts(body).ok()?.valid { return None; }
        let mesh = kernel.mesh(body).ok()?;
        let (origin, normal) = flat_face_plane(&mesh, face)?;
        return view.on_plane(pos, origin, normal).map(|p| (p, None));
    }
    view.on_xy(pos).map(|[x, y]| ([x, y, 0.], None))
}

/// A point and the outward unit normal of a flat face, read from the mesh: its
/// largest triangle, so a sliver can't tilt the answer. `None` when the face
/// isn't flat or has no triangles.
fn flat_face_plane(mesh: &cad_model::Mesh, face: FaceId) -> Option<(Point, Point)> {
    if mesh.faces.get(face.0) != Some(&cad_model::Surface::Plane) {
        return None;
    }
    let mut best: Option<(f64, Point, Point)> = None;
    for (tri, &owner) in mesh.triangles.iter().zip(&mesh.triangle_faces) {
        if owner != face {
            continue;
        }
        let [a, b, c] = tri.map(|i| mesh.vertices[i]);
        let (u, v) = ([0, 1, 2].map(|i| b[i] - a[i]), [0, 1, 2].map(|i| c[i] - a[i]));
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let twice_area = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if twice_area > 1e-12 && best.as_ref().is_none_or(|(m, ..)| twice_area > *m) {
            best = Some((twice_area, a, n.map(|x| x / twice_area)));
        }
    }
    best.map(|(_, origin, normal)| (origin, normal))
}

/// Dimension lines from a hole centre to the nearer face edge along each in-plane axis.
fn draw_edge_distances(
    painter: &egui::Painter,
    screen: &dyn Fn(Point) -> Pos2,
    area: FaceArea,
    uv: [f64; 2],
) {
    let amber = Color32::from_rgb(250, 190, 80);
    let stroke = Stroke::new(1.2, amber);
    for k in 0..2 {
        let (to_low, to_high) = (uv[k] - area.low[k], area.high[k] - uv[k]);
        let (gap, edge) = if to_low <= to_high {
            (to_low, area.low[k])
        } else {
            (to_high, area.high[k])
        };
        if gap <= 1e-9 {
            continue;
        }
        let mut end = uv;
        end[k] = edge;
        let (a, b) = (screen(area.point(uv)), screen(area.point(end)));
        painter.line_segment([a, b], stroke);
        // A short tick across the line where it meets the edge.
        let along = (b - a).normalized();
        let across = egui::vec2(-along.y, along.x) * 5.;
        painter.line_segment([b - across, b + across], stroke);
        // The label sits near the edge, on a dark chip so it reads over the grid.
        let galley = painter.layout_no_wrap(
            format!("{} mm", round(gap)),
            egui::FontId::monospace(11.),
            amber,
        );
        let centre = a + (b - a) * 0.78 + across * 2.4;
        let rect = egui::Rect::from_center_size(centre, galley.size() + egui::vec2(8., 4.));
        painter.rect_filled(rect, 3., Color32::from_rgba_unmultiplied(18, 24, 32, 225));
        painter.galley(rect.min + egui::vec2(4., 2.), galley, amber);
    }
}

/// The smallest closed sketch profile containing the cursor on its plane.
fn profile_under(pos: [f32; 2], view: View, doc: &Document) -> Option<Profile> {
    closed_loops(&doc.visible_curves())
        .into_iter()
        .filter(|profile| {
            let origin = profile.outline()[0];
            view.on_plane(pos, origin, profile.normal)
                .is_some_and(|hit| profile.contains(hit))
        })
        .min_by(|a, b| a.area().total_cmp(&b.area()))
}

fn centroid(profile: &Profile) -> Point {
    let points = profile.outline();
    let n = points.len() as f64;
    [0, 1, 2].map(|i| points.iter().map(|p| p[i]).sum::<f64>() / n)
}

/// If the profile lies on a flat face of a body, that body and the profile with
/// its normal pointing out of the face. Otherwise no host and the profile as drawn.
fn host_face(profile: Profile, doc: &Document, kernel: &OcctKernel) -> (Profile, Option<BodyId>) {
    let at = centroid(&profile);
    for (id, body) in doc.ids().zip(doc.bodies()) {
        if !doc.is_body_shown(id) {
            continue;
        }
        let evaluated = kernel.evaluate(body);
        let Ok(solid) = evaluated.as_ref() else {
            continue;
        };
        for (face, plane) in solid.mesh.planes.iter().enumerate() {
            let Some(plane) = plane else { continue };
            let aligned: f64 = (0..3).map(|i| plane.normal[i] * profile.normal[i]).sum();
            let offset: f64 = (0..3)
                .map(|i| (at[i] - plane.origin[i]) * plane.normal[i])
                .sum();
            if (aligned.abs() - 1.).abs() > 1e-9 || offset.abs() > 1e-6 {
                continue;
            }
            let Some((low, high)) = snapping::face_bounds(&solid.mesh.mesh, FaceId(face)) else {
                continue;
            };
            if (0..3).all(|i| at[i] >= low[i] - 1e-6 && at[i] <= high[i] + 1e-6) {
                let profile = Profile {
                    normal: plane.normal,
                    ..profile
                };
                return (profile, Some(id));
            }
        }
    }
    (profile, None)
}

fn distance(a: Point, b: Point) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

/// The plane a sketch starts on: the flat face under the cursor, else the ground.
fn sketch_plane_at(
    pos: [f32; 2],
    display: &Projection,
    doc: &Document,
    kernel: &OcctKernel,
) -> Plane {
    if let Some(workplane) = doc.active_workplane() {
        return Plane {
            origin: workplane.origin(),
            normal: workplane.normal(),
        };
    }
    let ground = Plane {
        origin: [0.; 3],
        normal: [0., 0., 1.],
    };
    camera::pick(display, pos)
        .and_then(|(id, face)| {
            let body = &doc.bodies()[doc.index_of(id)?];
            let evaluated = kernel.evaluate(body);
            evaluated
                .as_ref()
                .as_ref()
                .ok()?
                .mesh
                .planes
                .get(face.0)
                .copied()
                .flatten()
        })
        .unwrap_or(ground)
}

fn plane_label(plane: Option<Plane>) -> String {
    match plane {
        None => "picked by the first click".into(),
        Some(p) if p.normal == [0., 0., 1.] && p.origin[2] == 0. => "ground (XY)".into(),
        Some(p) => format!(
            "normal ({}, {}, {})",
            round(p.normal[0]),
            round(p.normal[1]),
            round(p.normal[2])
        ),
    }
}

/// The straight OCCT edge nearest the cursor, within `threshold_px` on screen and not
/// hidden behind the face under the cursor. Edges come from the B-rep topology, so
/// mesh triangle diagonals are never candidates.
pub fn edge_under(
    pos: [f32; 2],
    view: View,
    display: &Projection,
    doc: &Document,
    kernel: &dyn cad_plop::Plop,
    viewport: [f32; 2],
    threshold_px: f32,
) -> Option<EdgePick> {
    let surface = camera::pick_with_depth(display, pos).map(|(_, depth)| depth);
    let px = |p: [f32; 3]| [p[0] * viewport[0] * 0.5, p[1] * viewport[1] * 0.5];
    let cursor = px([pos[0], pos[1], 0.]);
    let mut best: Option<(f32, f32, EdgePick)> = None;
    for (id, body) in doc.ids().zip(doc.bodies()) {
        if !doc.is_body_shown(id) || doc.is_body_locked(id) {
            continue;
        }
        let Ok(edges) = kernel.edges(body) else {
            continue;
        };
        for edge in &edges {
            // Nearest point of the edge's polyline to the cursor, on screen.
            let mut nearest: Option<(f32, f32)> = None;
            for w in edge.points.windows(2) {
                let (a, b) = (view.project(w[0]), view.project(w[1]));
                let (pa, pb) = (px(a), px(b));
                let d = [pb[0] - pa[0], pb[1] - pa[1]];
                let length2 = d[0] * d[0] + d[1] * d[1];
                let t = if length2 > 0. {
                    (((cursor[0] - pa[0]) * d[0] + (cursor[1] - pa[1]) * d[1]) / length2)
                        .clamp(0., 1.)
                } else {
                    0.
                };
                let near = [pa[0] + d[0] * t - cursor[0], pa[1] + d[1] * t - cursor[1]];
                let here = (near[0].hypot(near[1]), a[2] + (b[2] - a[2]) * t);
                if nearest.is_none_or(|(nd, _)| here.0 < nd) {
                    nearest = Some(here);
                }
            }
            let Some((distance, depth)) = nearest else {
                continue;
            };
            // An edge deeper than the face under the cursor is hidden behind it.
            if distance > threshold_px || surface.is_some_and(|front| depth > front + 0.01) {
                continue;
            }
            let better = best.is_none_or(|(bd, bz, _)| {
                distance < bd - 0.5 || (distance <= bd + 0.5 && depth < bz)
            });
            if better {
                best = Some((distance, depth, EdgePick::from_edge(id, edge)));
            }
        }
    }
    best.map(|(_, _, edge)| edge)
}

/// A box covering one side of the plane across `axis` at `at`, with room to spare
/// around `bounds`: the high side when `remove_high`, else the low side. `None` when
/// the plane misses the bounds.
pub fn half_space(bounds: (Point, Point), axis: usize, at: f64, remove_high: bool) -> Option<Body> {
    let (low, high) = bounds;
    if at <= low[axis] + 1e-9 || at >= high[axis] - 1e-9 {
        return None;
    }
    let margin = 10. + (0..3).map(|i| high[i] - low[i]).fold(0., f64::max);
    let mut origin = low.map(|v| v - margin);
    let mut size = [0, 1, 2].map(|i| high[i] - low[i] + 2. * margin);
    if remove_high {
        origin[axis] = at;
        size[axis] = high[axis] + margin - at;
    } else {
        size[axis] = at - origin[axis];
    }
    Body::new(origin, size).ok()
}

/// How far the shown bodies reach along `axis`, for the section slider.
pub fn section_range(doc: &Document, axis: usize) -> Option<(f64, f64)> {
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for (id, body) in doc.ids().zip(doc.bodies()) {
        if doc.is_body_shown(id) {
            let (l, h) = body.bounds();
            low = low.min(l[axis]);
            high = high.max(h[axis]);
        }
    }
    (high > low).then_some((low, high))
}

/// Section view: every body cut across `axis` at `at` mm (through the middle of
/// them all when `None`), one side removed so the inside shows: the high side,
/// or the low side when `flip`.
pub fn sectioned(
    bodies: Vec<(BodyId, Body)>,
    axis: usize,
    at: Option<f64>,
    flip: bool,
    kernel: &OcctKernel,
) -> Vec<(BodyId, Body)> {
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for (_, body) in &bodies {
        let (l, h) = body.bounds();
        for i in 0..3 {
            low[i] = low[i].min(l[i]);
            high[i] = high[i].max(h[i]);
        }
    }
    let at = at.unwrap_or(0.5 * (low[axis] + high[axis]));
    bodies
        .into_iter()
        .filter_map(|(id, body)| {
            let bounds = body.bounds();
            let gone = if flip {
                bounds.1[axis] <= at
            } else {
                bounds.0[axis] >= at
            };
            if gone {
                return None;
            }
            let Some(cut) = half_space(bounds, axis, at, !flip) else {
                return Some((id, body));
            };
            let cut = body
                .drawn()
                .with_feature(Feature::Boolean {
                    op: BooleanOp::Subtract,
                    body: Box::new(cut),
                })
                .ok()?;
            Some(if kernel.evaluate(&cut).is_ok() {
                (id, cut)
            } else {
                (id, body)
            })
        })
        .collect()
}

/// Bodies with a displayed vertex inside the screen box. Retain document
/// order and do not select a body that was hidden, locked or deleted since drawing.
pub fn bodies_in_box(
    a: [f32; 2],
    b: [f32; 2],
    displayed: &Projection,
    doc: &Document,
) -> Vec<BodyId> {
    let hits = displayed.bodies_in_box(a, b);
    doc.ids()
        .filter(|id| hits.contains(id) && doc.is_body_shown(*id) && !doc.is_body_locked(*id))
        .collect()
}
