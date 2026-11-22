use crate::camera::{self, Projection, View};
use crate::shape_tools::{ShapeKind, ShapeTool};
use crate::snapping::{self, SnapKind, Snapped, Target};
use cad_model::{
    closed_loops, Body, BodyId, BooleanOp, Curve, Document, FaceId, Feature, Motion, Point, Profile,
};
use cad_occt::{EdgeKind, OcctKernel, Plane};
use egui::{Color32, Pos2, Stroke};

const AXES: [&str; 3] = ["X", "Y", "Z"];
const AXIS_COLOURS: [Color32; 3] = [
    Color32::from_rgb(226, 92, 88),
    Color32::from_rgb(110, 196, 112),
    Color32::from_rgb(98, 150, 236),
];

/// An axis arrow of the move tool being dragged.
#[derive(Clone, Copy)]
struct AxisDrag {
    axis: usize,
    anchor: [f32; 2],
    /// Clip-space movement of the cursor per millimetre along the axis.
    per_mm: [f32; 2],
    /// The offset along the axis when the drag began.
    start: f64,
}

/// Snap steps offered in the toolbar, in millimetres.
pub const SNAP_STEPS: [f64; 5] = [0.1, 0.5, 1., 5., 10.];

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

    fn feature(&self, diameter: f64) -> Feature {
        Feature::Hole {
            centre: self.centre(),
            // `0. - v` rather than `-v` so a zero component is stored as 0, not -0.
            direction: self.plane.normal.map(|v| 0. - v),
            diameter,
        }
    }
}

/// A straight topological edge of a committed body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgePick {
    id: BodyId,
    start: Point,
    end: Point,
}

impl EdgePick {
    fn length(&self) -> f64 {
        (0..3)
            .map(|i| (self.end[i] - self.start[i]).powi(2))
            .sum::<f64>()
            .sqrt()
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
    /// Moving a body by `offset`; `drag` while an axis arrow is held.
    Move {
        id: BodyId,
        offset: Point,
        drag: Option<AxisDrag>,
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
    Circle,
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
    /// A circle turns about the axis through this point.
    centre: Point,
    /// Union the copies into the original instead of making new bodies.
    join: bool,
}

/// Something the toolbar asks the app to do with the document or files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Open,
    Save,
    SaveAs,
    ExportStl,
    ExportStep,
    CommandPalette,
    Simulation,
    Center,
    Fillet,
    Chamfer,
    ImportStep,
    /// Start the pattern tool (it needs the document to size itself).
    Pattern(Option<BodyId>),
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
    /// The move tool's axis arrow under the cursor.
    axis_hover: Option<usize>,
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
    /// Sides of the next sketch polygon.
    polygon_sides: usize,
    pattern: PatternSettings,
    /// The sketch curve selected with the Select tool (Backspace deletes it).
    pub selected_curve: Option<usize>,
}

impl Default for Modeling {
    fn default() -> Self {
        Self {
            shape_tool: None,
            tool: Tool::default(),
            error: None,
            diameter: 4.,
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
            axis_hover: None,
            measure_hover: None,
            reach: ([1., 1.], 0.),
            chamfer: false,
            chamfer_distance: 1.,
            thickness: 2.,
            request: None,
            more_edges: Vec::new(),
            extrude_holes: Vec::new(),
            polygon_sides: 6,
            pattern: PatternSettings {
                kind: PatternKind::Mirror,
                axis: 0,
                at: 0.,
                count: 4,
                spacing: 20.,
                centre: [0.; 3],
                join: false,
            },
            selected_curve: None,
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
        self.more_edges.clear();
    }
    pub fn rect_sketch(&mut self) {
        self.cancel();
        self.tool = Tool::SketchRect {
            plane: None,
            start: None,
        };
    }
    pub fn polygon(&mut self) {
        self.cancel();
        self.tool = Tool::SketchPolygon {
            plane: None,
            centre: None,
        };
    }
    /// Mirror or repeat a body; starts on `selected` when given.
    pub fn pattern(&mut self, doc: &Document, selected: Option<BodyId>) {
        self.cancel();
        self.status = None;
        self.tool = Tool::PatternPick;
        if let Some(id) = selected {
            self.choose_pattern_body(doc, id);
        }
    }
    fn choose_pattern_body(&mut self, doc: &Document, id: BodyId) {
        let Some(index) = doc.index_of(id) else {
            return;
        };
        let (low, high) = doc.bodies()[index].bounds();
        let p = &mut self.pattern;
        p.at = high[p.axis];
        p.spacing = round(high[p.axis] - low[p.axis] + 5.);
        self.tool = Tool::Pattern { id };
    }

    /// Copies made by the pattern tool.
    fn pattern_result(&self, doc: &Document) -> Option<(BodyId, Result<Vec<Body>, String>)> {
        let Tool::Pattern { id } = self.tool else {
            return None;
        };
        let body = &doc.bodies()[doc.index_of(id)?];
        let p = self.pattern;
        let motions: Vec<Motion> = match p.kind {
            PatternKind::Mirror => vec![Motion::mirror(p.axis, p.at)],
            PatternKind::Row => (1..p.count.max(1))
                .map(|k| {
                    let mut shift = [0.; 3];
                    shift[p.axis] = p.spacing * k as f64;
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
        let copies = motions
            .iter()
            .map(|m| body.moved(m))
            .collect::<Result<Vec<_>, _>>()
            .map_err(str::to_owned);
        Some((id, copies))
    }

    /// The pattern tool's copies joined into the original, as one body.
    fn pattern_joined(&self, doc: &Document) -> Option<(BodyId, Result<Body, String>)> {
        if !self.pattern.join {
            return None;
        }
        let (id, copies) = self.pattern_result(doc)?;
        let body = &doc.bodies()[doc.index_of(id)?];
        Some((
            id,
            copies.and_then(|copies| {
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
        self.selected_curve = best.map(|(_, index)| index);
        self.selected_curve.is_some()
    }
    /// Bevel an edge: the fillet tool's edge picking with a flat cut.
    pub fn chamfer(&mut self) {
        self.fillet();
        self.chamfer = true;
    }
    pub fn use_selected_edge(
        &mut self,
        doc: &Document,
        kernel: &OcctKernel,
        hit: crate::selection::EdgeHit,
    ) {
        let Some(index) = doc.index_of(hit.body) else {
            return;
        };
        if !doc.is_body_shown(hit.body) || doc.is_body_locked(hit.body) {
            return;
        }
        let result = kernel.evaluate(&doc.bodies()[index]);
        let Some(edge) = result
            .as_ref()
            .as_ref()
            .ok()
            .and_then(|solid| solid.edges.get(hit.index))
        else {
            return;
        };
        if edge.kind == EdgeKind::Line {
            self.tool = Tool::Fillet {
                edge: EdgePick {
                    id: hit.body,
                    start: edge.points[0],
                    end: edge.points[1],
                },
                hover: None,
            };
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
    /// The toolbar's file or history request, once.
    pub fn take_request(&mut self) -> Option<Request> {
        self.request.take()
    }

    /// The body that would replace a committed one if the current tool were applied.
    fn candidate(&self, doc: &Document) -> Option<(BodyId, Result<Body, String>)> {
        if let Some(joined) = self.pattern_joined(doc) {
            return Some(joined);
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
        let motion = match self.tool {
            Tool::Move { id, offset, .. } if offset != [0.; 3] => {
                Some((id, Motion::translation(offset)))
            }
            Tool::Rotate { id, axis, angle } if angle % 360. != 0. => {
                let body = &doc.bodies()[doc.index_of(id)?];
                Some((id, Motion::rotation(axis, angle, body.centre())))
            }
            Tool::Move { .. } | Tool::PlaceOnFace { .. } | Tool::Rotate { .. } => return None,
            _ => None,
        };
        if let Some((id, motion)) = motion {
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
            Tool::Hole(place) => (place.id, place.feature(self.diameter)),
            Tool::Fillet { edge, .. } if !self.more_edges.is_empty() => (
                edge.id,
                Feature::Round {
                    edges: std::iter::once(edge)
                        .chain(self.more_edges.iter().copied())
                        .map(|e| [e.start, e.end])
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

    /// Bodies to display: the committed ones, with a valid hole or fillet preview
    /// substituted. Nothing here touches history.
    pub fn preview(&self, doc: &Document, kernel: &OcctKernel) -> Vec<(BodyId, Body)> {
        let mut bodies: Vec<(BodyId, Body)> = doc.ids().zip(doc.bodies().iter().cloned()).collect();
        if let Some((id, Ok(body))) = self.candidate(doc) {
            if kernel.evaluate(&body).is_ok() {
                bodies[doc.index_of(id).unwrap()].1 = body;
                // The second body of a combine becomes part of the first.
                if let Tool::Combine { tool, .. } = self.tool {
                    bodies.retain(|(id, _)| *id != tool);
                }
            }
        }
        if let Some(Ok(body)) = self.new_body(doc) {
            if kernel.evaluate(&body).is_ok() {
                bodies.push((doc.next_body_id(), body));
            }
        }
        if let Some(Ok(copies)) = self.pattern_copies(doc) {
            for (k, copy) in copies.into_iter().enumerate() {
                if kernel.evaluate(&copy).is_ok() {
                    bodies.push((doc.later_body_id(k), copy));
                }
            }
        }
        bodies
    }

    /// A new body from extruding a sketch that is not on any body's face.
    fn new_body(&self, doc: &Document) -> Option<Result<Body, String>> {
        if let Some(tool) = &self.shape_tool {
            return tool.candidate(doc);
        }
        let Tool::SketchExtrude { distance, .. } = self.tool else {
            return None;
        };
        if distance == 0. {
            return None;
        }
        let (profile, None) = self.extrude.clone()? else {
            return None;
        };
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
        Some(body.map_err(str::to_owned))
    }

    /// New bodies from the pattern tool when its copies stay separate.
    fn pattern_copies(&self, doc: &Document) -> Option<Result<Vec<Body>, String>> {
        if self.pattern.join {
            return None;
        }
        self.pattern_result(doc).map(|(_, copies)| copies)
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
        self.axis_hover = None;
        self.measure_hover = None;
        self.reach = (viewport, threshold_px);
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
        if let (Tool::Move { drag: None, .. }, Some((centre, length))) =
            (self.tool, self.arrows(doc))
        {
            // Nearest arrow within reach, measured on screen in pixels.
            let px = |p: Point| {
                let [x, y, _] = view.project(p);
                [x * viewport[0] * 0.5, y * viewport[1] * 0.5]
            };
            let cursor = [pos[0] * viewport[0] * 0.5, pos[1] * viewport[1] * 0.5];
            let a = px(centre);
            self.axis_hover = (0..3)
                .filter_map(|axis| {
                    let mut tip = centre;
                    tip[axis] += length;
                    let b = px(tip);
                    let ab = [b[0] - a[0], b[1] - a[1]];
                    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                    if len2 < 16. {
                        return None;
                    }
                    let t = (((cursor[0] - a[0]) * ab[0] + (cursor[1] - a[1]) * ab[1]) / len2)
                        .clamp(0.15, 1.);
                    let q = [a[0] + ab[0] * t, a[1] + ab[1] * t];
                    let d = (cursor[0] - q[0]).hypot(cursor[1] - q[1]);
                    (d <= threshold_px.max(8.)).then_some((axis, d))
                })
                .min_by(|x, y| x.1.total_cmp(&y.1))
                .map(|(axis, _)| axis);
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
                | Tool::SketchPolygon { .. } => {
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
        self.more_edges.clear();
        self.extrude_holes.clear();
        self.selected_curve = None;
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

    /// Move tool. Starts on `selected` when given, otherwise asks for a body.
    pub fn move_body(&mut self, selected: Option<BodyId>) {
        self.cancel();
        self.status = None;
        self.tool = match selected {
            Some(id) => Tool::Move {
                id,
                offset: [0.; 3],
                drag: None,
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
    /// the cursor is on one of the move tool's arrows.
    pub fn grabs(&self) -> bool {
        matches!(self.tool, Tool::Move { drag: None, .. }) && self.axis_hover.is_some()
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
            | Tool::SketchPolygon { plane, .. } => plane,
            _ => None,
        }
    }

    /// Tools that place points on a plane, with snapping, markers and the face grid.
    fn placing(&self) -> bool {
        matches!(
            self.tool,
            Tool::Rectangle | Tool::Corner { .. } | Tool::HolePick | Tool::Hole(_)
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
        )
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
        matches!(
            self.tool,
            Tool::DragFace { .. } | Tool::PushFace { .. } | Tool::Move { drag: Some(_), .. }
        )
    }

    pub fn motion(&mut self, pos: [f32; 2], view: View) {
        let snap = self.snap;
        match &mut self.tool {
            Tool::SketchExtrude {
                anchor,
                per_mm,
                distance,
            } => {
                let d = [pos[0] - anchor[0], pos[1] - anchor[1]];
                let along = (d[0] * per_mm[0] + d[1] * per_mm[1])
                    / (per_mm[0] * per_mm[0] + per_mm[1] * per_mm[1]);
                *distance = snap.apply(f64::from(along));
            }
            Tool::Corner { end, .. } => {
                if let Some(p) = view.on_xy(pos) {
                    *end = p.map(|v| snap.apply(v));
                }
            }
            Tool::Extrude { anchor, height, .. } => {
                *height = snap.apply(view.pull_distance(pos[1] - *anchor))
            }
            Tool::DragFace {
                anchor,
                per_mm,
                offset,
                ..
            } => {
                let d = [pos[0] - anchor[0], pos[1] - anchor[1]];
                let along = (d[0] * per_mm[0] + d[1] * per_mm[1])
                    / (per_mm[0] * per_mm[0] + per_mm[1] * per_mm[1]);
                *offset = snap.apply(f64::from(along));
            }
            Tool::PushFace {
                anchor,
                per_mm,
                offset,
                ..
            } => {
                let d = [pos[0] - anchor[0], pos[1] - anchor[1]];
                let along = (d[0] * per_mm[0] + d[1] * per_mm[1])
                    / (per_mm[0] * per_mm[0] + per_mm[1] * per_mm[1]);
                *offset = snap.apply(f64::from(along));
            }
            Tool::Move {
                offset,
                drag: Some(drag),
                ..
            } => {
                let d = [pos[0] - drag.anchor[0], pos[1] - drag.anchor[1]];
                let p = drag.per_mm;
                let along = (d[0] * p[0] + d[1] * p[1]) / (p[0] * p[0] + p[1] * p[1]);
                offset[drag.axis] = drag.start + snap.apply(f64::from(along));
            }
            _ => {}
        }
    }

    pub fn press(
        &mut self,
        pos: [f32; 2],
        view: View,
        display: &Projection,
        doc: &mut Document,
        kernel: &OcctKernel,
    ) {
        self.error = None;
        if let Tool::PlaceOnFace { id, .. } = self.tool {
            let Some((_, _, offset)) = self.placement_target(id, pos, view, display, doc, kernel)
            else {
                self.error = Some("Point at a flat face on another body".into());
                return;
            };
            if offset.iter().all(|value| value.abs() < 1e-9) {
                self.cancel();
                self.status = Some("Already on face".into());
                return;
            }
            self.tool = Tool::Move {
                id,
                offset,
                drag: None,
            };
            self.commit_motion(doc, kernel);
            if self.error.is_some() {
                self.tool = Tool::PlaceOnFace {
                    id,
                    offset: Some(offset),
                };
            } else {
                self.cancel();
                self.status = Some("Placed on face".into());
            }
            return;
        }
        if let Some(tool) = &mut self.shape_tool {
            tool.press(pos, view, doc, self.snap);
            return;
        }
        if self.sketching() {
            self.status = None;
            if self.sketch_plane().is_none() && doc.active_workplane().is_none() {
                self.sketch_face = camera::pick(display, pos)
                    .and_then(|(id, face)| face_area(doc, kernel, id, face));
            }
            let plane = self
                .sketch_plane()
                .unwrap_or_else(|| sketch_plane_at(pos, display, doc, kernel));
            let Some(point) = self.snapped_at(pos).map(|s| s.point).or_else(|| {
                snapping::on_plane(
                    pos,
                    view,
                    plane.origin,
                    plane.normal,
                    &[],
                    [1., 1.],
                    0.,
                    self.snap,
                )
                .map(|s| s.point)
            }) else {
                self.error = Some("Orbit so the sketch plane is not edge-on.".into());
                return;
            };
            let same = |a: Point, b: Point| distance(a, b) < 1e-9;
            match self.tool {
                Tool::SketchLine { .. } => {
                    self.tool = Tool::SketchLine { plane: Some(plane) };
                    match (self.sketch_points.first(), self.sketch_points.last()) {
                        // A repeated click on the last point does nothing.
                        (_, Some(&last)) if same(last, point) => {}
                        // Clicking the first point again closes the shape.
                        (Some(&first), _)
                            if same(first, point) && self.sketch_points.len() >= 3 =>
                        {
                            self.sketch_points.push(point);
                            self.finish_line(doc);
                        }
                        _ => self.sketch_points.push(point),
                    }
                }
                Tool::SketchCircle { centre: None, .. } => {
                    self.tool = Tool::SketchCircle {
                        plane: Some(plane),
                        centre: Some(point),
                    };
                }
                Tool::SketchCircle {
                    centre: Some(centre),
                    ..
                } => {
                    let radius = distance(centre, point);
                    if radius > 1e-9 {
                        self.sketch_radius = radius;
                        let curve = Curve::Circle {
                            centre,
                            normal: plane.normal,
                            radius,
                        };
                        self.add_curve(doc, curve, "a circle");
                    }
                }
                Tool::SketchArc { centre: None, .. } => {
                    self.tool = Tool::SketchArc {
                        plane: Some(plane),
                        centre: Some(point),
                        start: None,
                    };
                }
                Tool::SketchArc {
                    centre: Some(centre),
                    start: None,
                    ..
                } => {
                    if distance(centre, point) > 1e-9 {
                        self.tool = Tool::SketchArc {
                            plane: Some(plane),
                            centre: Some(centre),
                            start: Some(point),
                        };
                    }
                }
                Tool::SketchArc {
                    centre: Some(centre),
                    start: Some(start),
                    ..
                } => {
                    // The end lies on the circle, in the direction of the click.
                    let r = distance(centre, start);
                    let d = distance(centre, point);
                    if d > 1e-9 && !same(point, start) {
                        let end = [0, 1, 2].map(|i| centre[i] + (point[i] - centre[i]) * r / d);
                        let curve = Curve::Arc {
                            centre,
                            normal: plane.normal,
                            start,
                            end,
                        };
                        self.add_curve(doc, curve, "an arc");
                    }
                }
                Tool::SketchRect { start: None, .. } => {
                    self.tool = Tool::SketchRect {
                        plane: Some(plane),
                        start: Some(point),
                    };
                }
                Tool::SketchRect {
                    start: Some(start), ..
                } => {
                    if let Some(corners) = rect_corners(start, point, plane.normal) {
                        self.add_shape(doc, corners.to_vec(), "a rectangle");
                    }
                }
                Tool::SketchPolygon { centre: None, .. } => {
                    self.tool = Tool::SketchPolygon {
                        plane: Some(plane),
                        centre: Some(point),
                    };
                }
                Tool::SketchPolygon {
                    centre: Some(centre),
                    ..
                } => {
                    if let Some(corners) =
                        polygon_corners(centre, point, plane.normal, self.polygon_sides)
                    {
                        let label = format!("a {}-sided polygon", self.polygon_sides);
                        self.add_shape(doc, corners, &label);
                    }
                }
                _ => {}
            }
            return;
        }
        match self.tool {
            Tool::ExtrudePick => {
                let Some(profile) = profile_under(pos, view, doc) else {
                    self.error = Some(
                        "Click inside a closed sketch shape (draw one with Line, Circle or Arc)."
                            .into(),
                    );
                    return;
                };
                let (profile, host) = host_face(profile, doc, kernel);
                // Closed shapes inside this one, on its plane, become holes through it.
                self.extrude_holes = closed_loops(&doc.visible_curves())
                    .into_iter()
                    .filter(|inner| {
                        inner.area() < profile.area() - 1e-9
                            && inner.outline().iter().all(|p| {
                                profile.plane_distance(*p).abs() < 1e-6 && profile.contains(*p)
                            })
                    })
                    .map(|mut inner| {
                        inner.normal = profile.normal;
                        inner
                    })
                    .collect();
                let at = centroid(&profile);
                let ahead = [0, 1, 2].map(|i| at[i] + profile.normal[i]);
                let (a, b) = (view.project(at), view.project(ahead));
                let per_mm = [b[0] - a[0], b[1] - a[1]];
                if per_mm[0].hypot(per_mm[1]) < 1e-4 {
                    self.error = Some(
                        "The shape faces straight at you. Orbit a little, then pick it.".into(),
                    );
                    return;
                }
                self.extrude = Some((profile, host));
                self.extrude_hover = None;
                self.tool = Tool::SketchExtrude {
                    anchor: pos,
                    per_mm,
                    distance: 0.,
                };
            }
            Tool::SketchExtrude { distance, .. } => {
                if distance != 0. {
                    self.commit(doc, kernel);
                }
            }
            Tool::Rectangle | Tool::Corner { .. } => {
                let snap = self.snap;
                let hovered = self.snapped_at(pos).map(|s| [s.point[0], s.point[1]]);
                let Some(p) = hovered.or_else(|| view.on_xy(pos).map(|p| p.map(|v| snap.apply(v))))
                else {
                    self.error = Some("Orbit above the XY plane to draw.".into());
                    return;
                };
                if let Tool::Corner { start, .. } = self.tool {
                    let profile = Rectangle::between(start, p);
                    if profile.width == 0. || profile.depth == 0. {
                        self.error = Some("Choose a corner with both width and depth.".into());
                        return;
                    }
                    self.tool = Tool::Extrude {
                        profile,
                        anchor: pos[1],
                        height: 0.,
                    };
                } else {
                    self.tool = Tool::Corner { start: p, end: p };
                }
            }
            Tool::Extrude { .. } => {
                self.motion(pos, view);
                self.commit(doc, kernel);
            }
            Tool::HolePick | Tool::Hole(_) => {
                let Some((id, face)) = camera::pick(display, pos) else {
                    self.error = Some("Click a flat face of a body.".into());
                    return;
                };
                let Some(index) = doc.index_of(id) else {
                    return;
                };
                let body = &doc.bodies()[index];
                if body.extrusion().is_none() {
                    self.error =
                        Some("Holes apply to extruded bodies. Draw one with Rectangle (R).".into());
                    return;
                }
                let evaluated = kernel.evaluate(body);
                let plane = match evaluated.as_ref() {
                    Ok(solid) => solid.mesh.planes.get(face.0).copied().flatten(),
                    Err(e) => {
                        self.error = Some(e.clone());
                        return;
                    }
                };
                let Some(plane) = plane else {
                    // While placing, a click inside the previewed bore keeps the placement.
                    if !matches!(self.tool, Tool::Hole(_)) {
                        self.error = Some("Pick a flat face. Holes start on a planar face.".into());
                    }
                    return;
                };
                let on_face = |p: &Point| {
                    let d: f64 = (0..3)
                        .map(|i| (p[i] - plane.origin[i]) * plane.normal[i])
                        .sum();
                    d.abs() < 1e-6
                };
                let snapped = self
                    .snapped_at(pos)
                    .map(|s| s.point)
                    .filter(on_face)
                    .or_else(|| {
                        snapping::on_plane(
                            pos,
                            view,
                            plane.origin,
                            plane.normal,
                            &[],
                            [1., 1.],
                            0.,
                            self.snap,
                        )
                        .map(|s| s.point)
                    });
                let Some(point) = snapped else {
                    self.error = Some("Orbit so the face is not edge-on, then click it.".into());
                    return;
                };
                let area = face_area(doc, kernel, id, face);
                self.tool = Tool::Hole(HolePlacement::new(id, plane, point, area));
            }
            Tool::FilletPick { hover } | Tool::Fillet { hover, .. } => match hover {
                Some(edge) => {
                    self.hint = None;
                    match self.tool {
                        // Shift-click adds more edges of the same body to one step.
                        Tool::Fillet { edge: first, .. } if self.snap.shift => {
                            if edge.id == first.id
                                && edge != first
                                && !self.more_edges.contains(&edge)
                            {
                                self.more_edges.push(edge);
                            }
                        }
                        _ => {
                            self.more_edges.clear();
                            self.tool = Tool::Fillet { edge, hover: None };
                        }
                    }
                }
                // With an edge already chosen, a click elsewhere keeps it.
                None if matches!(self.tool, Tool::Fillet { .. }) => {}
                None => {
                    self.error = Some("Move onto a straight edge until it highlights.".into());
                }
            },
            Tool::PickFace => {
                let Some((id, face)) = camera::pick(display, pos) else {
                    self.error = Some("Press on a flat face of a body, then drag.".into());
                    return;
                };
                let Some(index) = doc.index_of(id) else {
                    return;
                };
                let body = &doc.bodies()[index];
                let evaluated = kernel.evaluate(body);
                let plane = match evaluated.as_ref() {
                    Ok(solid) => solid.mesh.planes.get(face.0).copied().flatten(),
                    Err(e) => {
                        self.error = Some(e.clone());
                        return;
                    }
                };
                // Only the six outer faces of the block can move: an axis-aligned plane
                // lying on the block's boundary.
                let outer = plane.and_then(|plane| {
                    let axis = (0..3).find(|&a| (plane.normal[a].abs() - 1.).abs() < 1e-9)?;
                    let positive = plane.normal[axis] > 0.;
                    let boundary =
                        body.origin()[axis] + if positive { body.size()[axis] } else { 0. };
                    ((plane.origin[axis] - boundary).abs() < 1e-9)
                        .then_some((plane, axis, positive))
                });
                // A plain block resizes; any other flat face is swept out or in.
                let block = matches!(
                    body,
                    Body::Box(_) | Body::RectPrism { .. } | Body::DrilledBox { .. }
                ) && !body.features().iter().any(|f| {
                    matches!(
                        f,
                        Feature::Boolean { .. }
                            | Feature::Shell { .. }
                            | Feature::Push { .. }
                            | Feature::Extrude { .. }
                    )
                });
                let Some((plane, axis, positive)) = outer.filter(|_| block) else {
                    let Some(plane) = plane else {
                        self.error = Some("Pull a flat face. Curved faces can't be pulled.".into());
                        return;
                    };
                    let at = view
                        .on_plane(pos, plane.origin, plane.normal)
                        .unwrap_or(plane.origin);
                    let ahead = [0, 1, 2].map(|i| at[i] + plane.normal[i]);
                    let (a, b) = (view.project(at), view.project(ahead));
                    let per_mm = [b[0] - a[0], b[1] - a[1]];
                    if per_mm[0].hypot(per_mm[1]) < 1e-4 {
                        self.error = Some(
                            "This face points straight at you. Orbit a little, then pull it."
                                .into(),
                        );
                        return;
                    }
                    self.tool = Tool::PushFace {
                        id,
                        point: at,
                        // `+ 0.` turns -0 into 0, so saved files read cleanly.
                        normal: plane.normal.map(|v| v + 0.),
                        anchor: pos,
                        per_mm,
                        offset: 0.,
                    };
                    return;
                };
                let at = view
                    .on_plane(pos, plane.origin, plane.normal)
                    .unwrap_or(plane.origin);
                let mut ahead = at;
                ahead[axis] += if positive { 1. } else { -1. };
                let (a, b) = (view.project(at), view.project(ahead));
                let per_mm = [b[0] - a[0], b[1] - a[1]];
                if per_mm[0].hypot(per_mm[1]) < 1e-4 {
                    self.error = Some(
                        "This face points straight at you. Orbit a little, then pull it.".into(),
                    );
                    return;
                }
                self.tool = Tool::DragFace {
                    id,
                    axis,
                    positive,
                    anchor: pos,
                    per_mm,
                    offset: 0.,
                };
            }
            Tool::Move {
                offset, drag: None, ..
            } if self.axis_hover.is_some() => {
                let axis = self.axis_hover.unwrap();
                let Some((centre, _)) = self.arrows(doc) else {
                    return;
                };
                let mut ahead = centre;
                ahead[axis] += 1.;
                let (a, b) = (view.project(centre), view.project(ahead));
                let per_mm = [b[0] - a[0], b[1] - a[1]];
                if per_mm[0].hypot(per_mm[1]) < 1e-4 {
                    self.error = Some("That arrow points straight at you. Orbit a little.".into());
                    return;
                }
                if let Tool::Move { drag, .. } = &mut self.tool {
                    *drag = Some(AxisDrag {
                        axis,
                        anchor: pos,
                        per_mm,
                        start: offset[axis],
                    });
                }
            }
            Tool::PatternPick | Tool::Pattern { .. } => {
                let Some((id, _)) = camera::pick(display, pos) else {
                    if let Tool::PatternPick = self.tool {
                        self.error = Some("Click the body to mirror or repeat.".into());
                    }
                    return;
                };
                self.choose_pattern_body(doc, id);
                self.committed = Some(id);
            }
            Tool::ShellPick | Tool::Shell { .. } => {
                let Some((id, face)) = camera::pick(display, pos) else {
                    if let Tool::ShellPick = self.tool {
                        self.error = Some("Click a flat face of a body.".into());
                    }
                    return;
                };
                let body = &doc.bodies()[doc.index_of(id).unwrap()];
                let evaluated = kernel.evaluate(body);
                let plane = evaluated
                    .as_ref()
                    .as_ref()
                    .ok()
                    .and_then(|e| e.mesh.planes.get(face.0).copied().flatten());
                let Some(plane) = plane else {
                    self.error = Some("Pick a flat face to leave open.".into());
                    return;
                };
                let point = view
                    .on_plane(pos, plane.origin, plane.normal)
                    .unwrap_or(plane.origin);
                self.tool = Tool::Shell {
                    id,
                    point,
                    normal: plane.normal,
                };
                self.face = face_area(doc, kernel, id, face);
                self.sketch_face = self.face;
            }
            Tool::Measure { first, second } => {
                // Worked out where the press lands, not where the last hover was.
                let (viewport, reach) = self.reach;
                self.measure_hover =
                    measure_point(pos, view, display, doc, kernel, viewport, reach);
                let Some((point, _)) = self.measure_hover else {
                    self.error = Some("Point at a body or the ground to measure.".into());
                    return;
                };
                self.tool = match (first, second) {
                    // A second click on the same point (a double-click) changes nothing.
                    (Some(first), None) if distance(first, point) < 1e-9 => return,
                    (_, Some(second)) if distance(second, point) < 1e-9 => return,
                    (Some(first), None) => Tool::Measure {
                        first: Some(first),
                        second: Some(point),
                    },
                    _ => Tool::Measure {
                        first: Some(point),
                        second: None,
                    },
                };
            }
            Tool::CombinePick { first } => {
                let Some((id, _)) = camera::pick(display, pos) else {
                    self.error = Some("Click on a body.".into());
                    return;
                };
                self.tool = match first {
                    Some(target) if target != id => Tool::Combine {
                        target,
                        tool: id,
                        op: BooleanOp::Union,
                    },
                    _ => Tool::CombinePick { first: Some(id) },
                };
                self.committed = Some(first.unwrap_or(id));
            }
            Tool::TransformPick { .. } | Tool::Move { .. } | Tool::Rotate { .. } => {
                let Some((id, _)) = camera::pick(display, pos) else {
                    if let Tool::TransformPick { .. } = self.tool {
                        self.error = Some("Click on a body.".into());
                    }
                    return;
                };
                self.status = None;
                self.tool = match self.tool {
                    Tool::TransformPick { rotate: true } => Tool::Rotate {
                        id,
                        axis: 2,
                        angle: 0.,
                    },
                    Tool::Rotate { axis, .. } => Tool::Rotate {
                        id,
                        axis,
                        angle: 0.,
                    },
                    _ => Tool::Move {
                        id,
                        offset: [0.; 3],
                        drag: None,
                    },
                };
                self.committed = Some(id);
            }
            _ => {}
        }
    }

    pub fn commit(&mut self, doc: &mut Document, kernel: &OcctKernel) {
        if let Tool::Move { .. } | Tool::Rotate { .. } = self.tool {
            return self.commit_motion(doc, kernel);
        }
        if let Some(copies) = self.pattern_copies(doc) {
            let result = copies.and_then(|copies| {
                for copy in &copies {
                    kernel
                        .evaluate(copy)
                        .as_ref()
                        .as_ref()
                        .map_err(Clone::clone)?;
                }
                Ok(doc.add_all(copies))
            });
            match result {
                Ok(ids) => {
                    self.status = Some(format!(
                        "Made {} cop{}",
                        ids.len(),
                        if ids.len() == 1 { "y" } else { "ies" }
                    ));
                    self.error = None;
                }
                Err(error) => self.error = Some(error),
            }
            return;
        }
        if let Tool::Combine { target, tool, op } = self.tool {
            let Some((_, candidate)) = self.candidate(doc) else {
                return;
            };
            let names = (doc.body_info(target).name, doc.body_info(tool).name);
            let result = candidate.and_then(|body| {
                kernel
                    .evaluate(&body)
                    .as_ref()
                    .as_ref()
                    .map_err(Clone::clone)?;
                doc.combine(target, tool, body).map_err(str::to_owned)
            });
            match result {
                Ok(()) => {
                    self.cancel();
                    self.committed = Some(target);
                    self.status = Some(match op {
                        BooleanOp::Union => format!("Joined {} into {}", names.1, names.0),
                        BooleanOp::Subtract => format!("Cut {} out of {}", names.1, names.0),
                        BooleanOp::Intersect => {
                            format!("Kept where {} and {} overlap", names.0, names.1)
                        }
                    });
                }
                Err(error) => self.error = Some(error),
            }
            return;
        }
        if let Some(candidate) = self.new_body(doc) {
            let result = candidate.and_then(|body| {
                kernel
                    .evaluate(&body)
                    .as_ref()
                    .as_ref()
                    .map_err(Clone::clone)?;
                let id = doc.next_body_id();
                doc.add(body);
                Ok(id)
            });
            match result {
                Ok(id) => {
                    self.committed = Some(id);
                    self.cancel();
                    self.status = Some("Extruded a new body".into());
                }
                Err(error) => self.error = Some(error),
            }
            return;
        }
        if let Some((id, candidate)) = self.candidate(doc) {
            let result = candidate.and_then(|body| {
                kernel
                    .evaluate(&body)
                    .as_ref()
                    .as_ref()
                    .map_err(Clone::clone)?;
                doc.modify(id, body).map_err(str::to_owned)
            });
            match result {
                Ok(()) => {
                    self.committed = Some(id);
                    self.cancel();
                }
                Err(error) => {
                    if self.dragging() {
                        self.tool = Tool::PickFace;
                    }
                    self.error = Some(error);
                }
            }
            return;
        }
        let (edit, candidate) = match self.tool {
            Tool::Extrude {
                profile, height, ..
            } => (
                None,
                Body::extrude_rectangle(profile.base, profile.width, profile.depth, height),
            ),
            _ => return,
        };
        let result = candidate.map_err(str::to_owned).and_then(|body| {
            kernel
                .evaluate(&body)
                .as_ref()
                .as_ref()
                .map_err(Clone::clone)?;
            if let Some(id) = edit {
                doc.resize(id, body.size())?;
            } else {
                doc.add(body);
            }
            Ok(())
        });
        match result {
            Ok(()) => {
                self.committed = doc.ids().last();
                self.cancel();
            }
            Err(error) => {
                if edit.is_some() {
                    self.tool = Tool::PickFace;
                }
                self.error = Some(error);
            }
        }
    }

    /// Applies a move or turn as one undo step and stays on the same body, ready
    /// for the next one.
    fn commit_motion(&mut self, doc: &mut Document, kernel: &OcctKernel) {
        let candidate = self.candidate(doc);
        if let Tool::Move { drag, .. } = &mut self.tool {
            *drag = None;
        }
        let Some((id, result)) = candidate else {
            return;
        };
        let result = result.and_then(|body| {
            kernel
                .evaluate(&body)
                .as_ref()
                .as_ref()
                .map_err(Clone::clone)?;
            doc.modify(id, body).map_err(str::to_owned)
        });
        match result {
            Ok(()) => {
                self.committed = Some(id);
                self.error = None;
                match &mut self.tool {
                    Tool::Move { offset, .. } => {
                        self.status = Some(format!("Moved by {} mm", format_point(*offset)));
                        *offset = [0.; 3];
                    }
                    Tool::Rotate { axis, angle, .. } => {
                        self.status =
                            Some(format!("Turned {}° about {}", round(*angle), AXES[*axis]));
                        *angle = 0.;
                    }
                    _ => {}
                }
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// The measured segment with its length, dashed X, Y and Z legs, and the point
    /// under the cursor.
    fn measure_overlay(&self, painter: &egui::Painter, screen: &dyn Fn(Point) -> Pos2) {
        let Tool::Measure { first, second } = self.tool else {
            return;
        };
        let accent = Color32::from_rgb(255, 214, 92);
        let diamond = |at: Pos2, fill: Color32| {
            let d = 5.;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    at + egui::vec2(0., -d),
                    at + egui::vec2(d, 0.),
                    at + egui::vec2(0., d),
                    at + egui::vec2(-d, 0.),
                ],
                fill,
                Stroke::new(1.5, accent),
            ));
        };
        let end = second.or(first.and(self.measure_hover.map(|(p, _)| p)));
        if let (Some(a), Some(b)) = (first, end) {
            let mut at = a;
            for (axis, colour) in AXIS_COLOURS.iter().enumerate() {
                let mut next = at;
                next[axis] = b[axis];
                if (next[axis] - at[axis]).abs() > 1e-9 {
                    painter.extend(egui::Shape::dashed_line(
                        &[screen(at), screen(next)],
                        Stroke::new(1.3, *colour),
                        5.,
                        4.,
                    ));
                }
                at = next;
            }
            let (pa, pb) = (screen(a), screen(b));
            painter.line_segment([pa, pb], Stroke::new(2.5, accent));
            diamond(pa, accent);
            diamond(pb, accent);
            let galley = painter.layout_no_wrap(
                format!("{} mm", millimetres(distance(a, b))),
                egui::FontId::proportional(13.),
                Color32::from_rgb(20, 22, 26),
            );
            let mid = pa + (pb - pa) * 0.5 + egui::vec2(10., -10.);
            let rect = egui::Rect::from_min_size(mid, galley.size()).expand(4.);
            painter.rect_filled(rect, 4., accent);
            painter.galley(mid, galley, Color32::from_rgb(20, 22, 26));
        } else if let Some(a) = first {
            diamond(screen(a), accent);
        }
        if let Some((p, kind)) = self.measure_hover {
            let at = screen(p);
            diamond(at, Color32::TRANSPARENT);
            if let Some(kind) = kind {
                painter.text(
                    at + egui::vec2(9., -9.),
                    egui::Align2::LEFT_BOTTOM,
                    kind.label(),
                    egui::FontId::proportional(11.),
                    accent,
                );
            }
        }
    }

    /// Move arrows on the body being moved, or the ring of the turn axis.
    fn transform_overlay(
        &self,
        painter: &egui::Painter,
        screen: &dyn Fn(Point) -> Pos2,
        doc: &Document,
    ) {
        let Some((centre, length)) = self.arrows(doc) else {
            return;
        };
        let at = screen(centre);
        match self.tool {
            Tool::Move { drag, .. } => {
                let active = drag.map(|d| d.axis).or(self.axis_hover);
                for axis in 0..3 {
                    let mut tip = centre;
                    tip[axis] += length;
                    let end = screen(tip);
                    if (end - at).length() < 4. {
                        continue;
                    }
                    let lit = active == Some(axis);
                    let colour = if lit {
                        Color32::from_rgb(255, 214, 92)
                    } else {
                        AXIS_COLOURS[axis]
                    };
                    let width = if lit { 4. } else { 2.5 };
                    let dir = (end - at).normalized();
                    let side = egui::vec2(-dir.y, dir.x) * 6.;
                    painter.line_segment([at, end - dir * 10.], Stroke::new(width, colour));
                    painter.add(egui::Shape::convex_polygon(
                        vec![end, end - dir * 14. + side, end - dir * 14. - side],
                        colour,
                        Stroke::NONE,
                    ));
                    painter.text(
                        end + dir * 10.,
                        egui::Align2::CENTER_CENTER,
                        AXES[axis],
                        egui::FontId::proportional(12.),
                        colour,
                    );
                }
                painter.circle_filled(at, 4., Color32::from_gray(230));
            }
            Tool::Rotate { axis, .. } => {
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let points: Vec<Pos2> = (0..=64)
                    .map(|k| {
                        let t = k as f64 / 64. * std::f64::consts::TAU;
                        let mut p = centre;
                        p[u] += length * t.cos();
                        p[v] += length * t.sin();
                        screen(p)
                    })
                    .collect();
                let colour = AXIS_COLOURS[axis];
                painter.add(egui::Shape::line(points.clone(), Stroke::new(2.5, colour)));
                // Arrowhead at a quarter turn, pointing the positive (counter-clockwise) way.
                let (a, b) = (points[14], points[16]);
                if (b - a).length() > 1. {
                    let dir = (b - a).normalized();
                    let side = egui::vec2(-dir.y, dir.x) * 6.;
                    painter.add(egui::Shape::convex_polygon(
                        vec![b + dir * 6., b - dir * 8. + side, b - dir * 8. - side],
                        colour,
                        Stroke::NONE,
                    ));
                }
                let mut tip = centre;
                tip[axis] += length;
                painter.line_segment([at, screen(tip)], Stroke::new(1.5, colour));
                painter.text(
                    screen(tip),
                    egui::Align2::LEFT_BOTTOM,
                    format!("  {}", AXES[axis]),
                    egui::FontId::proportional(12.),
                    colour,
                );
            }
            _ => {}
        }
    }

    pub fn overlay(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        bounds: egui::Rect,
        view: View,
        timeline_visible: bool,
    ) {
        let screen = |p| {
            let [x, y, _] = view.project(p);
            Pos2::new(
                bounds.center().x + x * bounds.width() * 0.5,
                bounds.center().y - y * bounds.height() * 0.5,
            )
        };
        let painter = ctx
            .layer_painter(egui::LayerId::background())
            .with_clip_rect(bounds);
        // The ground grid is drawn in 3D by the renderer, behind the solids.
        let mut gizmo_bounds = bounds;
        if timeline_visible {
            gizmo_bounds.max.y -= 49.;
        }
        self.gizmo(&painter, gizmo_bounds, view);
        if let Some(tool) = &self.shape_tool {
            tool.overlay(doc, &painter, &screen);
        }
        let placing = matches!(
            self.tool,
            Tool::Rectangle | Tool::Corner { .. } | Tool::HolePick | Tool::Hole(_)
        ) || self.sketching();
        self.sketch_preview(&painter, &screen);
        if let Some(curve) = self.selected_curve.and_then(|i| doc.curves().get(i)) {
            let points: Vec<Pos2> = curve.samples().into_iter().map(&screen).collect();
            painter.add(egui::Shape::line(
                points,
                Stroke::new(4., Color32::from_rgb(255, 196, 84)),
            ));
        }
        if let (Tool::Pattern { id }, PatternKind::Mirror) = (self.tool, self.pattern.kind) {
            if let Some(index) = doc.index_of(id) {
                let (mut low, mut high) = doc.bodies()[index].bounds();
                let axis = self.pattern.axis;
                for i in 0..3 {
                    low[i] -= 5.;
                    high[i] += 5.;
                }
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let corner = |a: bool, b: bool| {
                    let mut p = [0.; 3];
                    p[axis] = self.pattern.at;
                    p[u] = if a { high[u] } else { low[u] };
                    p[v] = if b { high[v] } else { low[v] };
                    screen(p)
                };
                let ring = [
                    corner(false, false),
                    corner(true, false),
                    corner(true, true),
                    corner(false, true),
                    corner(false, false),
                ];
                painter.add(egui::Shape::convex_polygon(
                    ring[..4].to_vec(),
                    Color32::from_rgba_unmultiplied(255, 196, 84, 30),
                    Stroke::NONE,
                ));
                painter.extend(egui::Shape::dashed_line(
                    &ring,
                    Stroke::new(1.5, Color32::from_rgb(255, 196, 84)),
                    6.,
                    4.,
                ));
            }
        }
        self.extrude_overlay(&painter, &screen);
        self.transform_overlay(&painter, &screen, doc);
        self.measure_overlay(&painter, &screen);
        if placing {
            self.draw_markers(&painter, &screen);
        }
        if let Tool::Hole(place) = &self.tool {
            if let Some(area) = place.area {
                draw_edge_distances(&painter, &screen, area, place.uv);
            }
        }
        if let (true, Some((_, snapped))) = (placing, &self.snapped) {
            let guide = Stroke::new(1.2, Color32::from_rgb(130, 210, 255));
            for &(from, to) in &snapped.guides {
                painter.extend(egui::Shape::dashed_line(
                    &[screen(from), screen(to)],
                    guide,
                    5.,
                    4.,
                ));
                painter.circle_stroke(screen(from), 3., guide);
            }
            if let Some(kind) = snapped.kind {
                let at = screen(snapped.point);
                let marker = Color32::from_rgb(255, 214, 92);
                let d = 6.;
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        at + egui::vec2(0., -d),
                        at + egui::vec2(d, 0.),
                        at + egui::vec2(0., d),
                        at + egui::vec2(-d, 0.),
                    ],
                    Color32::TRANSPARENT,
                    Stroke::new(2., marker),
                ));
                painter.text(
                    at + egui::vec2(9., -9.),
                    egui::Align2::LEFT_BOTTOM,
                    kind.label(),
                    egui::FontId::proportional(11.),
                    marker,
                );
            }
        }
        if let (true, Some((_, snapped))) = (self.placing_body(), &self.snapped) {
            let at = screen(snapped.point);
            let gold = Color32::from_rgb(255, 214, 92);
            painter.circle_filled(at, 2.5, gold);
            painter.circle_stroke(at, 6., Stroke::new(1.5, gold));
        }
        let preview = match self.tool {
            Tool::Corner { start, end } => Some((Rectangle::between(start, end), 0.)),
            Tool::Extrude {
                profile, height, ..
            } => Some((profile, height)),
            _ => None,
        };
        if let Some((rect, height)) = preview {
            let [x, y, z] = rect.base;
            let corners = [
                [x, y],
                [x + rect.width, y],
                [x + rect.width, y + rect.depth],
                [x, y + rect.depth],
            ];
            let bottom = corners.map(|[x, y]| screen([x, y, z]));
            let top = corners.map(|[x, y]| screen([x, y, z + height]));
            let stroke = Stroke::new(2., Color32::from_rgb(114, 223, 202));
            painter.add(egui::Shape::convex_polygon(
                top.to_vec(),
                Color32::from_rgba_unmultiplied(82, 204, 180, 48),
                stroke,
            ));
            for i in 0..4 {
                painter.line_segment([bottom[i], bottom[(i + 1) % 4]], stroke);
                painter.line_segment([bottom[i], top[i]], stroke);
            }
        }
        if let (Tool::DragFace { .. }, Some((_, Ok(body)))) = (&self.tool, self.candidate(doc)) {
            let ([x, y, z], [w, d, h]) = (body.origin(), body.size());
            let corner = |i: usize| {
                screen([
                    x + w * (i & 1) as f64,
                    y + d * ((i >> 1) & 1) as f64,
                    z + h * ((i >> 2) & 1) as f64,
                ])
            };
            let stroke = Stroke::new(2., Color32::from_rgb(114, 223, 202));
            for i in 0..8usize {
                for bit in [1, 2, 4] {
                    if i & bit == 0 {
                        painter.line_segment([corner(i), corner(i | bit)], stroke);
                    }
                }
            }
        }
        let hole_ring = |place: &HolePlacement, diameter: f64| -> Vec<Pos2> {
            let [a, b] = place.axes;
            let centre = place.centre();
            (0..=48)
                .map(|k| {
                    let t = std::f64::consts::TAU * f64::from(k) / 48.;
                    let mut p = centre;
                    p[a] += 0.5 * diameter * t.cos();
                    p[b] += 0.5 * diameter * t.sin();
                    // Stay on the face plane when it is not axis-aligned.
                    let c = 3 - a - b;
                    let (o, n) = (place.plane.origin, place.plane.normal);
                    p[c] = o[c] - (n[a] * (p[a] - o[a]) + n[b] * (p[b] - o[b])) / n[c];
                    screen(p)
                })
                .collect()
        };
        let accent = Stroke::new(2.5, Color32::from_rgb(255, 176, 64));
        match &self.tool {
            Tool::Hole(place) => {
                painter.add(egui::Shape::line(hole_ring(place, self.diameter), accent));
                let c = screen(place.centre());
                painter.line_segment([c - egui::vec2(6., 0.), c + egui::vec2(6., 0.)], accent);
                painter.line_segment([c - egui::vec2(0., 6.), c + egui::vec2(0., 6.)], accent);
            }
            Tool::FilletPick { hover } | Tool::Fillet { hover, .. } => {
                if let Tool::Fillet { edge, .. } = &self.tool {
                    for e in std::iter::once(edge).chain(&self.more_edges) {
                        painter.line_segment(
                            [screen(e.start), screen(e.end)],
                            Stroke::new(5., Color32::from_rgb(255, 120, 40)),
                        );
                    }
                }
                if let Some(edge) = hover {
                    painter.line_segment([screen(edge.start), screen(edge.end)], accent);
                }
            }
            _ => {}
        }
        if let (Some(text), Some(cursor)) = (
            self.readout(doc),
            ctx.pointer_hover_pos().filter(|p| bounds.contains(*p)),
        ) {
            let galley = painter.layout_no_wrap(text, egui::FontId::monospace(13.), Color32::WHITE);
            let size = galley.size() + egui::vec2(16., 10.);
            let x = if cursor.x + 16. + size.x <= bounds.right() {
                cursor.x + 16.
            } else {
                cursor.x - 16. - size.x
            };
            let y = if cursor.y + 16. + size.y <= bounds.bottom() {
                cursor.y + 16.
            } else {
                cursor.y - 16. - size.y
            };
            let pos = egui::pos2(x.max(bounds.left()), y.max(bounds.top()));
            let rect = egui::Rect::from_min_size(pos, size);
            painter.rect(
                rect,
                4.,
                Color32::from_rgb(25, 34, 43),
                Stroke::new(1., Color32::from_rgb(106, 175, 169)),
            );
            painter.galley(pos + egui::vec2(8., 5.), galley, Color32::WHITE);
        }
    }

    fn readout(&self, doc: &Document) -> Option<String> {
        let text = self.measure(doc)?;
        let snapped = matches!(
            self.tool,
            Tool::Corner { .. }
                | Tool::Extrude { .. }
                | Tool::DragFace { .. }
                | Tool::Move { .. }
                | Tool::Hole(_)
                | Tool::HolePick
        ) || self.sketching();
        let kind = self.snapped.as_ref().and_then(|(_, s)| s.kind).filter(|_| {
            matches!(
                self.tool,
                Tool::Corner { .. } | Tool::HolePick | Tool::Hole(_)
            ) || self.sketching()
        });
        Some(match kind {
            Some(kind) => format!("{text} · {}", kind.label()),
            None if snapped && !self.snap.active() => format!("{text} · free"),
            None => text,
        })
    }

    fn measure(&self, doc: &Document) -> Option<String> {
        let cursor = self.snapped.as_ref().map(|(_, s)| s.point);
        match self.tool {
            Tool::SketchExtrude { distance: 0.0, .. } => return Some("0 mm".into()),
            Tool::SketchExtrude { distance, .. } => {
                let mode = match (&self.extrude, distance > 0.) {
                    (Some((_, None)), _) => "new body",
                    (_, true) => "join",
                    (_, false) => "cut",
                };
                return Some(format!("{} mm · {mode}", round(distance)));
            }
            Tool::SketchLine { plane } => {
                let (Some(&last), Some(p)) = (self.sketch_points.last(), cursor) else {
                    return cursor.map(|p| format!("{} mm", format_point(p)));
                };
                let normal = plane.map_or([0., 0., 1.], |pl| pl.normal);
                let [a, b] = snapping::plane_axes(normal);
                let angle = (p[b] - last[b]).atan2(p[a] - last[a]).to_degrees();
                return Some(format!(
                    "L {} mm · {}°",
                    round(distance(last, p)),
                    round((angle * 10.).round() / 10.)
                ));
            }
            Tool::SketchCircle {
                centre: Some(c), ..
            } => {
                return cursor.map(|p| format!("R {} mm", round(distance(c, p))));
            }
            Tool::SketchArc {
                centre: Some(c),
                start: Some(st),
                plane,
            } => {
                let p = cursor?;
                let normal = plane.map_or([0., 0., 1.], |pl| pl.normal);
                let r = distance(c, st);
                let d = distance(c, p).max(1e-12);
                let end = [0, 1, 2].map(|i| c[i] + (p[i] - c[i]) * r / d);
                let sweep = Curve::Arc {
                    centre: c,
                    normal,
                    start: st,
                    end,
                }
                .sweep()
                .unwrap_or(0.);
                // With the cursor still on the start there is no arc yet: 0°, not 360°.
                let sweep = if distance(end, st) < 1e-9 { 0. } else { sweep };
                return Some(format!(
                    "R {} mm · {}°",
                    round(r),
                    round((sweep.to_degrees() * 10.).round() / 10.)
                ));
            }
            Tool::SketchArc {
                centre: Some(c), ..
            } => {
                return cursor.map(|p| format!("R {} mm", round(distance(c, p))));
            }
            Tool::SketchCircle { .. } | Tool::SketchArc { .. } => {
                return cursor.map(|p| format!("{} mm", format_point(p)));
            }
            _ => {}
        }
        let hole = |p: HolePlacement| {
            format!(
                "{} {}, {} {} mm · Ø{} mm",
                AXES[p.axes[0]],
                round(p.uv[0]),
                AXES[p.axes[1]],
                round(p.uv[1]),
                round(self.diameter)
            )
        };
        match self.tool {
            Tool::Corner { start, end } => {
                let r = Rectangle::between(start, end);
                Some(format!("{} × {} mm", round(r.width), round(r.depth)))
            }
            Tool::Extrude { height, .. } => Some(format!("Height {} mm", round(height))),
            Tool::DragFace {
                id,
                axis,
                positive,
                offset,
                ..
            } => Some(format!(
                "{}{} {} mm → {} {} mm",
                if positive { "+" } else { "−" },
                AXES[axis],
                round(offset),
                ["Width", "Depth", "Height"][axis],
                round(doc.bodies()[doc.index_of(id)?].size()[axis] + offset)
            )),
            Tool::PlaceOnFace { .. } => {
                cursor.map(|point| format!("Place at {} mm", format_point(point)))
            }
            Tool::Move {
                offset,
                drag: Some(_),
                ..
            } => Some(format!("Move {} mm", format_point(offset))),
            Tool::Rotate { axis, angle, .. } if angle != 0. => {
                Some(format!("{}° about {}", round(angle), AXES[axis]))
            }
            Tool::Measure {
                first: Some(a),
                second: None,
            } => self
                .measure_hover
                .map(|(b, _)| format!("{} mm", millimetres(distance(a, b)))),
            Tool::HolePick => self.hover_hole.map(hole),
            Tool::Hole(place) => Some(hole(place)),
            Tool::Fillet { .. } if !self.more_edges.is_empty() => Some(format!(
                "{} {} mm × {} edges",
                if self.chamfer { "C" } else { "R" },
                round(if self.chamfer {
                    self.chamfer_distance
                } else {
                    self.radius
                }),
                self.more_edges.len() + 1
            )),
            Tool::FilletPick { hover: Some(_) } | Tool::Fillet { .. } if self.chamfer => {
                Some(format!("C {} mm", round(self.chamfer_distance)))
            }
            Tool::FilletPick { hover: Some(_) } | Tool::Fillet { .. } => {
                Some(format!("R {} mm", round(self.radius)))
            }
            Tool::Shell { .. } => Some(format!("Wall {} mm", round(self.thickness))),
            Tool::PushFace { offset, .. } => Some(format!(
                "{} {} mm",
                if offset >= 0. { "Out" } else { "In" },
                round(offset.abs())
            )),
            _ => None,
        }
    }

    fn hint_text(&self) -> &'static str {
        match self.tool {
            Tool::ProfileSolid => self.shape_tool.as_ref().unwrap().hint(),
            Tool::Select => "Click to select  ·  Drag to orbit  ·  Scroll to zoom  ·  G grid  ·  Hold Shift to place freely",
            Tool::Rectangle => "Click the first corner on XY  ·  Hold Shift to place freely",
            Tool::Corner { .. } => "Click the opposite corner  ·  Esc to cancel",
            Tool::Extrude { .. } => "Move vertically and click to extrude, or enter dimensions",
            Tool::PickFace => "Drag any flat face to push or pull it",
            Tool::DragFace { .. } => "Release to apply  ·  Esc to cancel",
            Tool::HolePick => "Click a planar face to place a through-hole",
            Tool::Hole(_) => "Click to reposition, or enter the centre  ·  Enter to drill",
            Tool::FilletPick { .. } if self.chamfer => "Click a highlighted straight edge to bevel",
            Tool::FilletPick { .. } => "Click a highlighted straight edge",
            Tool::Fillet { .. } if self.chamfer => "Adjust the distance  ·  Shift-click more edges  ·  Enter to apply",
            Tool::Fillet { .. } => "Adjust the radius  ·  Shift-click more edges  ·  Enter to apply",
            Tool::PushFace { .. } => "Release to apply  ·  Hold Shift to move freely",
            Tool::SketchRect { start: None, .. } => "Click a corner, on a flat face or the ground",
            Tool::SketchRect { .. } => "Click the opposite corner",
            Tool::SketchPolygon { centre: None, .. } => "Click the centre, on a flat face or the ground",
            Tool::SketchPolygon { .. } => "Click a corner (set the number of sides in the panel)",
            Tool::PatternPick => "Click the body to mirror or repeat",
            Tool::Pattern { .. } => "Choose Mirror, Row or Circle and its settings  ·  Enter to apply",
            Tool::ShellPick => "Click the flat face to leave open",
            Tool::Shell { .. } => "Set the wall thickness  ·  Enter to apply  ·  Click another face to change",
            Tool::ExtrudePick => "Click inside a closed sketch shape to extrude it",
            Tool::SketchExtrude { .. } => "Move along the arrow or type a distance  ·  Click or Enter to extrude",
            Tool::SketchLine { plane: None } => "Click the first point, on a flat face or the ground",
            Tool::SketchLine { .. } => "Click the next point  ·  First point closes  ·  Enter to finish",
            Tool::SketchCircle { centre: None, .. } => "Click the centre, on a flat face or the ground",
            Tool::SketchCircle { .. } => "Click a point on the circle, or type the radius",
            Tool::SketchArc { centre: None, .. } => "Click the arc's centre",
            Tool::SketchArc { start: None, .. } => "Click where the arc starts",
            Tool::SketchArc { .. } => "Click where the arc ends (counter-clockwise)",
            Tool::TransformPick { rotate: false } => "Click the body to move",
            Tool::TransformPick { rotate: true } => "Click the body to turn",
            Tool::PlaceOnFace { .. } => "Point at a flat face on another body  ·  Click to place  ·  Shift toggles snap",
            Tool::Move { drag: None, .. } => "Drag an arrow, or type offsets and press Enter  ·  Click another body to switch",
            Tool::Move { .. } => "Release to apply  ·  Hold Shift to move freely",
            Tool::Rotate { .. } => "Pick an axis, then ±90° or type an angle and press Enter",
            Tool::Measure { first: None, .. } => "Click a point: corners, edge middles, centres and faces snap",
            Tool::Measure { second: None, .. } => "Click the second point",
            Tool::Measure { .. } => "Click to start a new measurement  ·  Esc to finish",
            Tool::CombinePick { first: None } => "Click the body to keep",
            Tool::CombinePick { .. } => "Click the body to combine with it",
            Tool::Combine { .. } => "Choose Union, Subtract or Intersect  ·  Enter to apply",
        }
    }

    pub fn toolbar(
        &mut self,
        ctx: &egui::Context,
        simulation: bool,
        sidebars: [bool; 2],
        history: [bool; 2],
    ) -> ToolbarControls {
        use crate::theme::Icon;
        let [layers, inspector] = sidebars;
        let [can_undo, can_redo] = history;
        let mut controls = ToolbarControls::default();
        egui::TopBottomPanel::top("tools")
            .show_separator_line(false)
            .frame(crate::theme::toolbar_frame(ctx))
            .show(ctx, |ui| {
                let (bar, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 34.),
                    egui::Sense::hover(),
                );
                let layout = |direction| {
                    egui::Layout::from_main_dir_and_cross_align(direction, egui::Align::Center)
                };
                ui.allocate_ui_at_rect(bar, |ui| {
                    ui.with_layout(layout(egui::Direction::LeftToRight), |ui| {
                        controls.layers = Icon::Sidebar
                            .button(ui, "Layers", layers, false)
                            .on_hover_text(if layers { "Hide layers" } else { "Show layers" })
                            .clicked();
                        ui.add_space(8.);
                        for (icon, title, key, enabled, action) in [
                            (Icon::Undo, "Undo", "⌘Z", can_undo, Request::Undo),
                            (Icon::Redo, "Redo", "⇧⌘Z", can_redo, Request::Redo),
                        ] {
                            let clicked = ui
                                .add_enabled_ui(enabled, |ui| {
                                    icon.button(ui, title, false, false)
                                        .on_hover_text(format!("{title} · {key}"))
                                        .clicked()
                                })
                                .inner;
                            if clicked {
                                self.ask(action);
                            }
                        }
                        #[cfg(not(target_os = "macos"))]
                        ui.menu_button("File", |ui| {
                            for (label, action) in [
                                ("Open…", Request::Open),
                                ("Save", Request::Save),
                                ("Save As…", Request::SaveAs),
                                ("Import STEP…", Request::ImportStep),
                                ("Export STL…", Request::ExportStl),
                                ("Export STEP…", Request::ExportStep),
                            ] {
                                if ui.button(label).clicked() {
                                    self.ask(action);
                                    ui.close_menu();
                                }
                            }
                        });
                    });
                });
                let center = egui::Rect::from_center_size(bar.center(), egui::vec2(176., 34.));
                ui.allocate_ui_at_rect(center, |ui| {
                    ui.with_layout(layout(egui::Direction::LeftToRight), |ui| {
                        egui::Frame::none()
                            .fill(ui.visuals().faint_bg_color)
                            .rounding(9.)
                            .inner_margin(3.)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 2.;
                                for (label, active) in
                                    [("Model", !simulation), ("Simulate", simulation)]
                                {
                                    let text = egui::RichText::new(label).color(if active {
                                        Color32::WHITE
                                    } else {
                                        ui.visuals().weak_text_color()
                                    });
                                    let fill = if active {
                                        Color32::from_rgb(83, 85, 93)
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    let button = egui::Button::new(text)
                                        .fill(fill)
                                        .min_size(egui::vec2(82., 24.));
                                    if ui.add(button).clicked() && !active {
                                        self.ask(Request::Simulation);
                                    }
                                }
                            });
                    });
                });
                ui.allocate_ui_at_rect(bar, |ui| {
                    ui.with_layout(layout(egui::Direction::RightToLeft), |ui| {
                        controls.inspector = ui
                            .add_enabled_ui(!simulation && !self.active(), |ui| {
                                Icon::Inspector
                                    .button(ui, "Inspector", inspector, false)
                                    .on_hover_text(if inspector {
                                        "Hide inspector"
                                    } else {
                                        "Show inspector"
                                    })
                                    .clicked()
                            })
                            .inner;
                        if Icon::Search
                            .button(ui, "Commands", false, false)
                            .on_hover_text("Search commands · ⌘K")
                            .clicked()
                        {
                            self.ask(Request::CommandPalette);
                        }
                        ui.add_space(8.);
                        ui.menu_button("Canvas", |ui| {
                            ui.set_min_width(170.);
                            ui.toggle_value(&mut self.grid, "Show grid");
                            ui.toggle_value(&mut self.snap.on, "Snap to grid");
                            ui.separator();
                            egui::ComboBox::from_id_source("snap step")
                                .selected_text(format!("{} mm", self.snap.step))
                                .show_ui(ui, |ui| {
                                    for step in SNAP_STEPS {
                                        ui.selectable_value(
                                            &mut self.snap.step,
                                            step,
                                            format!("{step} mm"),
                                        );
                                    }
                                })
                                .response
                                .on_hover_text("Snap step");
                            ui.separator();
                            if ui
                                .selectable_label(
                                    crate::theme::opaque_controls(ctx),
                                    "Reduce transparency",
                                )
                                .clicked()
                            {
                                crate::theme::toggle_transparency(ctx);
                                ui.close_menu();
                            }
                        });
                    });
                });
            });
        controls
    }

    pub fn tool_shelf(
        &mut self,
        ctx: &egui::Context,
        viewport: egui::Rect,
        selected: Option<BodyId>,
    ) {
        use crate::theme::{glass, Icon};
        let width = (viewport.width() - 28.).clamp(140., 489.);
        glass(
            ctx,
            "model-shelf",
            egui::Align2::CENTER_TOP,
            egui::pos2(viewport.center().x, viewport.top() + 12.),
            width,
            |ui| {
                let active = match self.tool {
                    Tool::Select => 0,
                    Tool::SketchLine { .. } => 1,
                    Tool::SketchCircle { .. } => 2,
                    Tool::SketchArc { .. } => 3,
                    Tool::ExtrudePick | Tool::SketchExtrude { .. } => 4,
                    Tool::Rectangle | Tool::Corner { .. } | Tool::Extrude { .. } => 5,
                    Tool::PickFace | Tool::DragFace { .. } | Tool::PushFace { .. } => 6,
                    Tool::HolePick | Tool::Hole(_) => 7,
                    Tool::FilletPick { .. } | Tool::Fillet { .. } if self.chamfer => 15,
                    Tool::FilletPick { .. } | Tool::Fillet { .. } => 8,
                    Tool::ShellPick | Tool::Shell { .. } => 16,
                    Tool::SketchRect { .. } => 17,
                    Tool::SketchPolygon { .. } => 18,
                    Tool::PatternPick | Tool::Pattern { .. } => 19,
                    Tool::TransformPick { rotate: false }
                    | Tool::Move { .. }
                    | Tool::PlaceOnFace { .. } => 9,
                    Tool::TransformPick { rotate: true } | Tool::Rotate { .. } => 10,
                    Tool::CombinePick { .. } | Tool::Combine { .. } => 11,
                    Tool::Measure { .. } => 12,
                    Tool::ProfileSolid => match self.shape_tool.as_ref().unwrap().kind() {
                        ShapeKind::Revolve => 13,
                        ShapeKind::Loft => 14,
                        ShapeKind::Sweep => 20,
                        ShapeKind::Pipe => 21,
                    },
                };
                let tools = [
                    (
                        "Select",
                        "Esc",
                        "Click to select, drag to orbit, scroll to zoom",
                    ),
                    (
                        "Line",
                        "I",
                        "Draw lines on a flat face or the ground; click the first point to close",
                    ),
                    ("Circle", "C", "Click a centre, then a point on the circle"),
                    (
                        "Arc",
                        "A",
                        "Click a centre, a start and an end (counter-clockwise)",
                    ),
                    (
                        "Extrude",
                        "X",
                        "Turn a closed sketch shape into a solid: new body, boss or pocket",
                    ),
                    (
                        "Rectangle",
                        "R",
                        "Draw a rectangle on the ground grid, then extrude it",
                    ),
                    (
                        "Pull",
                        "P",
                        "Drag any flat face to push it out or pull it in",
                    ),
                    ("Hole", "H", "Drill a through-all hole into a flat face"),
                    ("Fillet", "L", "Round a straight edge"),
                    (
                        "Move",
                        "M",
                        "Slide a body along X, Y or Z: drag an arrow or type offsets",
                    ),
                    (
                        "Rotate",
                        "T",
                        "Turn a body about X, Y or Z through its centre",
                    ),
                    ("Combine", "U", "Union, subtract or intersect two bodies"),
                    (
                        "Measure",
                        "D",
                        "Distance between two points, with X, Y and Z parts",
                    ),
                    ("Revolve", "V", "Spin a closed profile around an axis"),
                    ("Loft", "J", "Join two or more closed profiles into a solid"),
                    ("Chamfer", "K", "Bevel a straight edge with a flat cut"),
                    (
                        "Shell",
                        "W",
                        "Hollow a body with even walls, leaving one face open",
                    ),
                    ("Rect", "⇧R", "Sketch a rectangle on a face or the ground"),
                    (
                        "Polygon",
                        "⇧P",
                        "Sketch a regular polygon from its centre and a corner",
                    ),
                    (
                        "Pattern",
                        "N",
                        "Mirror a body, or repeat it in a row or a circle",
                    ),
                    (
                        "Sweep",
                        "",
                        "Carry a closed section along a tangent sketch path",
                    ),
                    ("Pipe", "", "Sweep a circular section with an optional wall"),
                ];
                let mut chosen = None;
                let core = [
                    (0, Icon::Select),
                    (4, Icon::Extrude),
                    (6, Icon::Pull),
                    (8, Icon::Fillet),
                    (15, Icon::Chamfer),
                    (7, Icon::Hole),
                    (12, Icon::Measure),
                ];
                let count = if width < 280. { 5 } else { core.len() };
                ui.spacing_mut().item_spacing.x = 4.;
                ui.horizontal_wrapped(|ui| {
                    let labels = width >= 470.;
                    for &(index, icon) in core.iter().take(1) {
                        let (name, key, tip) = tools[index];
                        if icon
                            .button(ui, name, active == index, labels)
                            .on_hover_text(format!("{name} · {key}\n{tip}"))
                            .clicked()
                        {
                            chosen = Some(index);
                        }
                    }
                    let sketch =
                        ui.menu_button(if labels { "     Sketch" } else { "      " }, |ui| {
                            for index in [1, 17, 18, 2, 3] {
                                let (name, key, tip) = tools[index];
                                if ui
                                    .add(
                                        egui::Button::new(name)
                                            .selected(active == index)
                                            .shortcut_text(crate::commands::shortcut_label(key)),
                                    )
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    chosen = Some(index);
                                    ui.close_menu();
                                }
                            }
                        });
                    crate::theme::sketch_icon(ui, sketch.response.rect);
                    sketch
                        .response
                        .on_hover_text("Sketch · Line, rectangle, polygon, circle and arc");
                    for &(index, icon) in core.iter().take(count).skip(1) {
                        let (name, key, tip) = tools[index];
                        if icon
                            .button(ui, name, active == index, labels)
                            .on_hover_text(format!("{name} · {key}\n{tip}"))
                            .clicked()
                        {
                            chosen = Some(index);
                        }
                    }
                    ui.menu_button("More", |ui| {
                        ui.set_min_width(177.);
                        for (label, indices) in [
                            ("Create", &[5, 13, 14, 20, 21][..]),
                            ("Modify", &[16, 11][..]),
                            ("Transform", &[9, 10, 19][..]),
                            ("Tools", &[7, 12][..]),
                        ] {
                            let mut indices = indices
                                .iter()
                                .copied()
                                .filter(|index| {
                                    !core.iter().take(count).any(|&(shown, _)| shown == *index)
                                })
                                .peekable();
                            if indices.peek().is_none() {
                                continue;
                            }
                            ui.label(egui::RichText::new(label).small().weak());
                            for index in indices {
                                let (name, key, tip) = tools[index];
                                if ui
                                    .add(
                                        egui::Button::new(name)
                                            .selected(active == index)
                                            .shortcut_text(crate::commands::shortcut_label(key)),
                                    )
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    chosen = Some(index);
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                        }
                        if ui
                            .add_enabled(
                                selected.is_some(),
                                egui::Button::new("Center on XY origin").shortcut_text("Shift+C"),
                            )
                            .clicked()
                        {
                            self.ask(Request::Center);
                            ui.close_menu();
                        }
                    });
                });

                match chosen {
                    Some(0) => self.cancel(),
                    Some(1) => self.line(),
                    Some(2) => self.circle(),
                    Some(3) => self.arc(),
                    Some(4) => self.extrude_sketch(),
                    Some(5) => self.rectangle(),
                    Some(6) => self.pull(),
                    Some(7) => self.hole(),
                    Some(8) => self.ask(Request::Fillet),
                    Some(9) => self.move_body(selected),
                    Some(10) => self.rotate_body(selected),
                    Some(11) => self.combine(selected),
                    Some(12) => self.measure_tool(),
                    Some(13) => self.profile_solid(ShapeKind::Revolve),
                    Some(14) => self.profile_solid(ShapeKind::Loft),
                    Some(15) => self.ask(Request::Chamfer),
                    Some(16) => self.shell(),
                    Some(17) => self.rect_sketch(),
                    Some(18) => self.polygon(),
                    Some(19) => self.ask(Request::Pattern(selected)),
                    Some(20) => self.profile_solid(ShapeKind::Sweep),
                    Some(21) => self.profile_solid(ShapeKind::Pipe),
                    _ => {}
                }
            },
        );
    }

    /// The profile under the cursor, or the chosen one with an arrow showing the
    /// extrusion distance.
    fn extrude_overlay(&self, painter: &egui::Painter, screen: &dyn Fn(Point) -> Pos2) {
        let accent = Color32::from_rgb(255, 176, 64);
        let ring = |profile: &Profile, width: f32| {
            let mut points: Vec<Pos2> = profile.outline().into_iter().map(screen).collect();
            if let Some(first) = points.first().copied() {
                points.push(first);
            }
            painter.add(egui::Shape::line(points, Stroke::new(width, accent)));
        };
        if let Some(profile) = &self.extrude_hover {
            ring(profile, 3.);
        }
        if let (Tool::SketchExtrude { distance, .. }, Some((profile, _))) =
            (self.tool, &self.extrude)
        {
            ring(profile, 2.);
            let at = centroid(profile);
            let tip = [0, 1, 2].map(|i| at[i] + profile.normal[i] * distance);
            let (a, b) = (screen(at), screen(tip));
            painter.line_segment([a, b], Stroke::new(2., accent));
            if (b - a).length() > 1. {
                let dir = (b - a).normalized();
                let side = egui::vec2(-dir.y, dir.x) * 5.;
                painter.add(egui::Shape::convex_polygon(
                    vec![b, b - dir * 10. + side, b - dir * 10. - side],
                    accent,
                    Stroke::NONE,
                ));
            }
        }
    }

    /// Every snap point on the current plane, as small hollow shapes: squares for
    /// ends, triangles for midpoints, circles for centres, a crossed circle for the
    /// middle of a face.
    fn draw_markers(&self, painter: &egui::Painter, screen: &dyn Fn(Point) -> Pos2) {
        let stroke = Stroke::new(1.3, Color32::from_rgb(222, 230, 240));
        let current = self
            .snapped
            .as_ref()
            .filter(|(_, s)| s.kind.is_some())
            .map(|(_, s)| s.point);
        for marker in &self.markers {
            if current == Some(marker.point) {
                continue;
            }
            let at = screen(marker.point);
            let r = 3.5;
            match marker.kind {
                SnapKind::Endpoint => {
                    painter.rect_stroke(
                        egui::Rect::from_center_size(at, egui::vec2(2. * r, 2. * r)),
                        0.,
                        stroke,
                    );
                }
                SnapKind::Midpoint => {
                    let points = vec![
                        at + egui::vec2(0., -r - 0.5),
                        at + egui::vec2(r, r),
                        at + egui::vec2(-r, r),
                    ];
                    painter.add(egui::Shape::convex_polygon(
                        points,
                        Color32::TRANSPARENT,
                        stroke,
                    ));
                }
                SnapKind::Centre => {
                    painter.circle_stroke(at, r, stroke);
                }
                SnapKind::FaceCentre => {
                    painter.circle_stroke(at, r + 1., stroke);
                    painter.line_segment([at - egui::vec2(r, 0.), at + egui::vec2(r, 0.)], stroke);
                    painter.line_segment([at - egui::vec2(0., r), at + egui::vec2(0., r)], stroke);
                }
            }
        }
    }

    /// The sketch in progress: placed points, the rubber band to the cursor and the
    /// circle or arc that the next click would add.
    fn sketch_preview(&self, painter: &egui::Painter, screen: &dyn Fn(Point) -> Pos2) {
        if !self.sketching() {
            return;
        }
        let ink = Stroke::new(2., Color32::from_rgb(120, 220, 245));
        let faint = Stroke::new(1., Color32::from_rgb(90, 150, 170));
        let cursor = self.snapped.as_ref().map(|(_, s)| s.point);
        let polyline = |points: &[Point]| points.iter().map(|&p| screen(p)).collect::<Vec<_>>();
        match self.tool {
            Tool::SketchLine { .. } => {
                let mut points = self.sketch_points.clone();
                if let (false, Some(c)) = (points.is_empty(), cursor) {
                    points.push(c);
                }
                if points.len() >= 2 {
                    painter.add(egui::Shape::line(polyline(&points), ink));
                }
                for p in &self.sketch_points {
                    painter.circle_filled(screen(*p), 3.5, ink.color);
                }
            }
            Tool::SketchCircle {
                plane: Some(plane),
                centre: Some(c),
            } => {
                painter.circle_filled(screen(c), 3.5, ink.color);
                if let Some(p) = cursor {
                    let radius = distance(c, p);
                    if radius > 1e-9 {
                        let circle = Curve::Circle {
                            centre: c,
                            normal: plane.normal,
                            radius,
                        };
                        painter.add(egui::Shape::line(polyline(&circle.samples()), ink));
                    }
                }
            }
            Tool::SketchArc {
                plane: Some(plane),
                centre: Some(c),
                start,
            } => {
                painter.circle_filled(screen(c), 3.5, ink.color);
                match (start, cursor) {
                    (None, Some(p)) => {
                        painter.extend(egui::Shape::dashed_line(
                            &[screen(c), screen(p)],
                            faint,
                            4.,
                            3.,
                        ));
                    }
                    (Some(st), Some(p)) => {
                        let (r, d) = (distance(c, st), distance(c, p));
                        if d > 1e-9 {
                            let end = [0, 1, 2].map(|i| c[i] + (p[i] - c[i]) * r / d);
                            let arc = Curve::Arc {
                                centre: c,
                                normal: plane.normal,
                                start: st,
                                end,
                            };
                            if arc.validate().is_ok() {
                                painter.add(egui::Shape::line(polyline(&arc.samples()), ink));
                            }
                        }
                        painter.line_segment([screen(c), screen(st)], faint);
                    }
                    _ => {}
                }
            }
            Tool::SketchRect {
                plane: Some(plane),
                start: Some(a),
            } => {
                painter.circle_filled(screen(a), 3.5, ink.color);
                if let Some(corners) = cursor.and_then(|b| rect_corners(a, b, plane.normal)) {
                    let mut ring = corners.to_vec();
                    ring.push(corners[0]);
                    painter.add(egui::Shape::line(polyline(&ring), ink));
                }
            }
            Tool::SketchPolygon {
                plane: Some(plane),
                centre: Some(c),
            } => {
                painter.circle_filled(screen(c), 3.5, ink.color);
                if let Some(mut ring) =
                    cursor.and_then(|p| polygon_corners(c, p, plane.normal, self.polygon_sides))
                {
                    ring.push(ring[0]);
                    painter.add(egui::Shape::line(polyline(&ring), ink));
                }
            }
            _ => {}
        }
    }

    /// X/Y/Z indicator in the bottom-left corner of the viewport.
    fn gizmo(&self, painter: &egui::Painter, bounds: egui::Rect, view: View) {
        let centre = bounds.left_bottom() + egui::vec2(46., -46.);
        painter.circle_filled(centre, 34., Color32::from_rgba_unmultiplied(0, 0, 0, 70));
        let colours = AXIS_COLOURS;
        let mut axes: Vec<_> = (0..3).map(|i| (i, view.axis(i))).collect();
        // Draw the axis pointing away first so nearer ones overlap it.
        axes.sort_by(|a, b| a.1[2].total_cmp(&b.1[2]));
        for (i, [x, y, _]) in axes {
            let tip = centre + egui::vec2(x, -y) * 26.;
            painter.line_segment([centre, tip], Stroke::new(2.5, colours[i]));
            painter.circle_filled(tip, 7.5, colours[i]);
            painter.text(
                tip,
                egui::Align2::CENTER_CENTER,
                AXES[i],
                egui::FontId::proportional(10.),
                Color32::from_rgb(16, 18, 22),
            );
        }
    }

    pub fn status_bar(&self, ctx: &egui::Context, preview_error: Option<&str>) {
        egui::TopBottomPanel::bottom("status")
            .show_separator_line(false)
            .frame(crate::theme::status_frame(ctx))
            .show(ctx, |ui| {
                let error = self.error.as_deref().or(preview_error);
                let message = error.or(self.status.as_deref()).unwrap_or(self.hint_text());
                let colour = if error.is_some() {
                    Color32::LIGHT_RED
                } else {
                    ui.visuals().text_color()
                };
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(message.lines().next().unwrap_or("")).color(colour),
                    )
                    .truncate(true),
                )
                .on_hover_text(message);
            });
    }

    pub fn controls(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &OcctKernel,
    ) -> Option<String> {
        if let Some(tool) = &mut self.shape_tool {
            let (body, error) = tool.controls(ui, doc, kernel);
            let name = tool.kind().label();
            if let Some(body) = body {
                let id = doc.next_body_id();
                doc.add(body);
                self.cancel();
                self.committed = Some(id);
                self.status = Some(format!("{name} created a solid"));
            } else if ui.button("Cancel   Esc").clicked() {
                self.cancel();
            }
            return error;
        }
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        fn numeric(ui: &mut egui::Ui, name: &str, value: &mut f64, positive: bool) {
            ui.horizontal(|ui| {
                ui.label(name);
                let mut field = egui::DragValue::new(value).speed(0.1).suffix(" mm");
                if positive {
                    field = field.clamp_range(0.001..=f64::MAX);
                }
                ui.add(field);
            });
        }
        let mut quick_turn = None;
        let mut placement = None;
        match &mut self.tool {
            Tool::Extrude {
                profile, height, ..
            } => {
                numeric(ui, "Width", &mut profile.width, true);
                numeric(ui, "Depth", &mut profile.depth, true);
                numeric(ui, "Height", height, false);
                if ui.button("Extrude").clicked() || enter {
                    self.commit(doc, kernel);
                }
            }
            Tool::Hole(p) => {
                for k in 0..2 {
                    numeric(ui, AXES[p.axes[k]], &mut p.uv[k], false);
                }
                // Distances from the centre to the face's edges, also editable.
                if let Some(area) = p.area {
                    for k in 0..2 {
                        let name = AXES[p.axes[k]];
                        let from_low = p.uv[k] - area.low[k];
                        let mut edit = round(from_low);
                        numeric(ui, &format!("{name}− edge"), &mut edit, false);
                        if edit != round(from_low) {
                            p.uv[k] = area.low[k] + edit;
                        }
                        let from_high = area.high[k] - p.uv[k];
                        let mut edit = round(from_high);
                        numeric(ui, &format!("{name}+ edge"), &mut edit, false);
                        if edit != round(from_high) {
                            p.uv[k] = area.high[k] - edit;
                        }
                    }
                }
                numeric(ui, "Diameter", &mut self.diameter, true);
            }
            Tool::Fillet { edge, .. } if self.chamfer => {
                numeric(ui, "Distance", &mut self.chamfer_distance, true);
                ui.label(format!("Edge length {} mm", round(edge.length())));
            }
            Tool::Fillet { .. } if !self.more_edges.is_empty() => {
                if self.chamfer {
                    numeric(ui, "Distance", &mut self.chamfer_distance, true);
                } else {
                    numeric(ui, "Radius", &mut self.radius, true);
                }
                ui.label(format!("{} edges in one step", self.more_edges.len() + 1));
                if ui.button("Clear extra edges").clicked() {
                    self.more_edges.clear();
                }
            }
            Tool::SketchRect { plane, .. } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
            }
            Tool::SketchPolygon { plane, .. } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
                ui.horizontal(|ui| {
                    ui.label("Sides");
                    ui.add(egui::DragValue::new(&mut self.polygon_sides).clamp_range(3..=64));
                });
            }
            Tool::PatternPick => {
                ui.label("Click the body to mirror or repeat");
            }
            Tool::Pattern { id } => {
                let id = *id;
                ui.label(egui::RichText::new(doc.body_info(id).name).strong());
                let p = &mut self.pattern;
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut p.kind, PatternKind::Mirror, "Mirror");
                    ui.selectable_value(&mut p.kind, PatternKind::Row, "Row");
                    ui.selectable_value(&mut p.kind, PatternKind::Circle, "Circle");
                });
                let before = p.axis;
                ui.horizontal(|ui| {
                    ui.label(if p.kind == PatternKind::Mirror {
                        "Across"
                    } else {
                        "Along"
                    });
                    for (k, name) in AXES.iter().enumerate() {
                        ui.selectable_value(&mut p.axis, k, *name);
                    }
                });
                let bounds = doc.index_of(id).map(|i| doc.bodies()[i].bounds());
                if p.axis != before {
                    if let Some((low, high)) = bounds {
                        p.at = high[p.axis];
                        p.spacing = round(high[p.axis] - low[p.axis] + 5.);
                    }
                }
                match p.kind {
                    PatternKind::Mirror => {
                        numeric(ui, &format!("Plane {} =", AXES[p.axis]), &mut p.at, false);
                        if let Some((low, high)) = bounds {
                            ui.horizontal(|ui| {
                                if ui.small_button("Low side").clicked() {
                                    p.at = low[p.axis];
                                }
                                if ui.small_button("Middle").clicked() {
                                    p.at = 0.5 * (low[p.axis] + high[p.axis]);
                                }
                                if ui.small_button("High side").clicked() {
                                    p.at = high[p.axis];
                                }
                            });
                        }
                    }
                    PatternKind::Row => {
                        ui.horizontal(|ui| {
                            ui.label("Count");
                            ui.add(egui::DragValue::new(&mut p.count).clamp_range(2..=100));
                        });
                        numeric(ui, "Spacing", &mut p.spacing, false);
                    }
                    PatternKind::Circle => {
                        ui.horizontal(|ui| {
                            ui.label("Count");
                            ui.add(egui::DragValue::new(&mut p.count).clamp_range(2..=100));
                        });
                        ui.label("Centre of the circle");
                        for (k, name) in AXES.iter().enumerate() {
                            numeric(ui, name, &mut p.centre[k], false);
                        }
                    }
                }
                ui.checkbox(&mut p.join, "Join into one body")
                    .on_hover_text("Union the copies with the original (they must touch)");
                if !self.pattern.join {
                    match self.pattern_copies(doc) {
                        Some(Ok(copies)) => {
                            let errors: Vec<String> = copies
                                .iter()
                                .filter_map(|c| kernel.evaluate(c).as_ref().as_ref().err().cloned())
                                .collect();
                            if let Some(e) = errors.first() {
                                ui.colored_label(Color32::LIGHT_RED, e);
                            } else if ui
                                .button(format!(
                                    "Make {} cop{}",
                                    copies.len(),
                                    if copies.len() == 1 { "y" } else { "ies" }
                                ))
                                .clicked()
                                || enter
                            {
                                self.commit(doc, kernel);
                            }
                        }
                        Some(Err(e)) => {
                            ui.colored_label(Color32::LIGHT_RED, e);
                        }
                        None => {}
                    }
                }
            }
            Tool::ShellPick => {
                ui.label("Click the face to leave open, like the top of a cup");
                numeric(ui, "Wall", &mut self.thickness, true);
            }
            Tool::Shell { normal, .. } => {
                ui.label(format!("Open face   {}", facing(*normal)));
                numeric(ui, "Wall", &mut self.thickness, true);
            }
            Tool::Fillet { edge, .. } => {
                numeric(ui, "Radius", &mut self.radius, true);
                ui.label(format!("Edge length {} mm", round(edge.length())));
            }
            Tool::ExtrudePick => {
                ui.label(format!(
                    "Closed shapes   {}",
                    closed_loops(&doc.visible_curves()).len()
                ));
            }
            Tool::SketchExtrude { distance, .. } => {
                let hosted = matches!(self.extrude, Some((_, Some(_))));
                ui.label(if hosted {
                    "+ adds material, − cuts"
                } else {
                    "Makes a new body"
                });
                numeric(ui, "Distance", distance, false);
                if !hosted {
                    match self.new_body(doc) {
                        Some(Ok(body)) => match kernel.evaluate(&body).as_ref() {
                            Ok(e) => {
                                ui.label(format!("Preview {:.3} mm³", e.facts.volume));
                                if ui.button("Extrude").clicked() || enter {
                                    self.commit(doc, kernel);
                                }
                            }
                            Err(e) => {
                                ui.colored_label(Color32::LIGHT_RED, e);
                            }
                        },
                        Some(Err(e)) => {
                            ui.colored_label(Color32::LIGHT_RED, e);
                        }
                        None => {}
                    }
                }
            }
            Tool::SketchLine { plane } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
                ui.label(format!("Points   {}", self.sketch_points.len()));
                if self.sketch_points.len() >= 2 && (ui.button("Finish line").clicked() || enter) {
                    self.finish_line(doc);
                }
            }
            Tool::SketchCircle { plane, centre } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
                if let (Some(c), Some(pl)) = (*centre, *plane) {
                    ui.horizontal(|ui| {
                        ui.label("Radius");
                        ui.add(
                            egui::DragValue::new(&mut self.sketch_radius)
                                .speed(0.1)
                                .clamp_range(0.001..=f64::MAX)
                                .suffix(" mm"),
                        );
                    });
                    if ui.button("Add circle").clicked() || enter {
                        let curve = Curve::Circle {
                            centre: c,
                            normal: pl.normal,
                            radius: self.sketch_radius,
                        };
                        self.add_curve(doc, curve, "a circle");
                    }
                }
            }
            Tool::SketchArc { plane, .. } => {
                ui.label(format!("Plane   {}", plane_label(*plane)));
            }
            Tool::Measure { first, second } => {
                let end = second.or(first.and(self.measure_hover.map(|(p, _)| p)));
                match (*first, end) {
                    (Some(a), Some(b)) => {
                        ui.label(
                            egui::RichText::new(format!("{} mm", millimetres(distance(a, b))))
                                .size(20.)
                                .strong(),
                        );
                        for (k, name) in AXES.iter().enumerate() {
                            ui.label(format!("Δ{name}   {} mm", millimetres((b[k] - a[k]).abs())));
                        }
                        ui.label(egui::RichText::new(format!("From {}", format_point(a))).weak());
                        ui.label(egui::RichText::new(format!("To {}", format_point(b))).weak());
                    }
                    (Some(a), None) => {
                        ui.label(format!("From {}", format_point(a)));
                    }
                    _ => {
                        ui.label("Click the first point");
                    }
                }
                if first.is_some() && ui.button("Clear").clicked() {
                    *first = None;
                    *second = None;
                }
            }
            Tool::CombinePick { first } => {
                ui.label(match first {
                    None => "Click the body to keep".to_string(),
                    Some(id) => format!("Keep {}; click the other body", doc.body_info(*id).name),
                });
            }
            Tool::Combine { target, tool, op } => {
                ui.label(format!("Keep   {}", doc.body_info(*target).name));
                ui.label(format!("With   {}", doc.body_info(*tool).name));
                for choice in BooleanOp::ALL {
                    ui.selectable_value(op, choice, choice.label());
                }
                ui.label(
                    egui::RichText::new(match op {
                        BooleanOp::Union => "Join both into one body",
                        BooleanOp::Subtract => "Cut the second body out of the first",
                        BooleanOp::Intersect => "Keep only where they overlap",
                    })
                    .weak(),
                );
                if ui
                    .button("Swap")
                    .on_hover_text("Keep the other body instead")
                    .clicked()
                {
                    std::mem::swap(target, tool);
                }
            }
            Tool::TransformPick { rotate } => {
                ui.label(if *rotate {
                    "Click the body to turn"
                } else {
                    "Click the body to move"
                });
            }
            Tool::Move { id, offset, .. } => {
                ui.label(egui::RichText::new(doc.body_info(*id).name).strong());
                ui.label("Move by");
                for (k, value) in offset.iter_mut().enumerate() {
                    numeric(ui, AXES[k], value, false);
                }
                if ui.button("Place on Face").clicked() {
                    placement = Some(*id);
                }
            }
            Tool::PlaceOnFace { .. } => {
                ui.label("Click a flat face on another body");
                ui.label(egui::RichText::new("Shift toggles snapping").weak());
            }
            Tool::Rotate { id, axis, angle } => {
                ui.label(egui::RichText::new(doc.body_info(*id).name).strong());
                ui.horizontal(|ui| {
                    ui.label("Axis");
                    for (k, name) in AXES.iter().enumerate() {
                        ui.selectable_value(axis, k, *name);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Angle");
                    ui.add(egui::DragValue::new(angle).speed(1.).suffix("°"));
                });
                ui.horizontal(|ui| {
                    for step in [-90., 90.] {
                        if ui.button(format!("{step:+}°")).clicked() {
                            quick_turn = Some(step);
                        }
                    }
                });
                ui.label(egui::RichText::new("Turns about the body's centre").weak());
            }
            Tool::Corner { .. } | Tool::Rectangle => {
                ui.label("Sketch plane   XY");
                ui.label(if self.snap.active() {
                    format!("Grid snap   {} mm", self.snap.step)
                } else {
                    "Grid snap   off".to_string()
                });
            }
            _ => {}
        }
        if let Some(id) = placement {
            self.place_on_face(id);
        }
        if let Some(step) = quick_turn {
            if let Tool::Rotate { angle, .. } = &mut self.tool {
                *angle = step;
            }
            self.commit(doc, kernel);
        }
        let mut error = None;
        if let Some((id, candidate)) = self.candidate(doc) {
            match candidate.and_then(|body| {
                kernel
                    .evaluate(&body)
                    .as_ref()
                    .as_ref()
                    .map(|e| e.facts.volume)
                    .map_err(Clone::clone)
            }) {
                Ok(volume) => {
                    ui.label(format!("Preview {volume:.3} mm³"));
                    if !self.dragging() && (ui.button("Apply").clicked() || enter) {
                        self.commit(doc, kernel);
                    }
                }
                Err(e) => {
                    error = Some(e);
                    if let (Tool::Fillet { edge, .. }, false) = (self.tool, self.chamfer) {
                        let key = self.radius.to_bits();
                        if self.hint.is_none_or(|(k, _)| k != key) {
                            self.hint = Some((
                                key,
                                kernel.largest_fillet(
                                    &doc.bodies()[doc.index_of(id).unwrap()],
                                    edge.start,
                                    edge.end,
                                    self.radius,
                                ),
                            ));
                        }
                        match self.hint {
                            Some((_, Some(r))) => ui.add(
                                egui::Label::new(format!(
                                    "Largest that works: {} mm",
                                    (r * 100.).floor() / 100.
                                ))
                                .wrap(true),
                            ),
                            _ => {
                                ui.add(egui::Label::new("No radius works on this edge").wrap(true))
                            }
                        };
                    }
                }
            }
        }
        if self.active() && ui.button("Cancel   Esc").clicked() {
            self.cancel();
        }
        error
    }
}

/// A measured length to the micrometre, without trailing zeros.
fn millimetres(v: f64) -> String {
    let text = format!("{:.3}", v);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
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
    if r < 1e-9 || sides < 3 {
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
    kernel: &OcctKernel,
    viewport: [f32; 2],
    threshold_px: f32,
) -> Option<(Point, Option<SnapKind>)> {
    let px = |c: [f32; 2]| [c[0] * viewport[0] * 0.5, c[1] * viewport[1] * 0.5];
    let cursor = px(pos);
    let mut best: Option<(f32, Target)> = None;
    for target in snapping::targets(doc, kernel) {
        let [x, y, z] = view.project(target.point);
        let p = px([x, y]);
        let d = (p[0] - cursor[0]).hypot(p[1] - cursor[1]);
        if d > threshold_px.max(8.) || best.is_some_and(|(b, _)| b <= d) {
            continue;
        }
        // Points hidden behind a face don't count.
        if camera::pick_with_depth(display, [x, y]).is_some_and(|(_, depth)| z > depth + 1e-3) {
            continue;
        }
        best = Some((d, target));
    }
    if let Some((_, target)) = best {
        return Some((target.point, Some(target.kind)));
    }
    if let Some((id, face)) = camera::pick(display, pos) {
        let body = &doc.bodies()[doc.index_of(id)?];
        let evaluated = kernel.evaluate(body);
        let plane = evaluated
            .as_ref()
            .as_ref()
            .ok()?
            .mesh
            .planes
            .get(face.0)
            .copied()
            .flatten()?;
        return view
            .on_plane(pos, plane.origin, plane.normal)
            .map(|p| (p, None));
    }
    view.on_xy(pos).map(|[x, y]| ([x, y, 0.], None))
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
    kernel: &OcctKernel,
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
        let evaluated = kernel.evaluate(body);
        let Ok(solid) = evaluated.as_ref() else {
            continue;
        };
        for edge in &solid.edges {
            if edge.kind != EdgeKind::Line {
                continue;
            }
            let (start, end) = (edge.points[0], edge.points[edge.points.len() - 1]);
            let (a, b) = (view.project(start), view.project(end));
            let (pa, pb) = (px(a), px(b));
            let d = [pb[0] - pa[0], pb[1] - pa[1]];
            let length2 = d[0] * d[0] + d[1] * d[1];
            let t = if length2 > 0. {
                (((cursor[0] - pa[0]) * d[0] + (cursor[1] - pa[1]) * d[1]) / length2).clamp(0., 1.)
            } else {
                0.
            };
            let near = [pa[0] + d[0] * t - cursor[0], pa[1] + d[1] * t - cursor[1]];
            let distance = near[0].hypot(near[1]);
            let depth = a[2] + (b[2] - a[2]) * t;
            // An edge deeper than the face under the cursor is hidden behind it.
            if distance > threshold_px || surface.is_some_and(|front| depth > front + 0.01) {
                continue;
            }
            let better = best.is_none_or(|(bd, bz, _)| {
                distance < bd - 0.5 || (distance <= bd + 0.5 && depth < bz)
            });
            if better {
                best = Some((distance, depth, EdgePick { id, start, end }));
            }
        }
    }
    best.map(|(_, _, edge)| edge)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{project_bodies, Camera};

    fn cursor(view: View, p: [f64; 3]) -> [f32; 2] {
        let [x, y, _] = view.project(p);
        [x, y]
    }

    #[test]
    fn draw_pull_drag_and_reopen() {
        let mut doc = Document::default();
        let kernel = OcctKernel::default();
        let mut model = Modeling::default();
        let camera = Camera::default();
        let view = View::new(doc.bodies(), &camera, 1.5);
        let blank = Projection::default();
        model.rectangle();
        for p in [[0., 0., 0.], [20., 10., 0.]] {
            let hit = cursor(view, p);
            model.motion(hit, view);
            model.press(hit, view, &blank, &mut doc, &kernel);
        }
        assert!(doc.bodies().is_empty());
        let end = cursor(view, [20., 10., 8.]);
        model.motion(end, view);
        assert_eq!(model.readout(&doc).as_deref(), Some("Height 8 mm"));
        assert!(doc.bodies().is_empty());
        model.press(end, view, &blank, &mut doc, &kernel);
        let id = doc.id_at(0).unwrap();
        let check = |doc: &Document, h: f64| {
            let body = &doc.bodies()[doc.index_of(id).unwrap()];
            assert_eq!(body.extrusion(), Some(([0.; 3], h)));
            let exact = kernel.evaluate(body);
            let solid = exact.as_ref().as_ref().unwrap();
            assert!(solid.mesh.manifold && solid.facts.valid);
            assert_eq!((solid.facts.solids, solid.facts.planar_faces), (1, 6));
            assert!((solid.facts.volume - h * 200.).abs() < 1e-6);
            println!("height {h} mm, OCCT volume {:.12} mm³", solid.facts.volume);
        };
        check(&doc, 8.);
        let view = View::new(doc.bodies(), &camera, 1.5);
        let displayed = project_bodies(doc.ids().zip(doc.bodies()), &kernel, view, None);
        model.pull();
        model.press(
            cursor(view, [10., 5., 8.]),
            view,
            &displayed,
            &mut doc,
            &kernel,
        );
        assert!(model.dragging());
        model.motion(cursor(view, [10., 5., 12.]), view);
        assert_eq!(
            model.readout(&doc).as_deref(),
            Some("+Z 4 mm → Height 12 mm")
        );
        check(&doc, 8.);
        model.commit(&mut doc, &kernel);
        check(&doc, 12.);
        assert!(doc.undo());
        check(&doc, 8.);
        assert!(doc.undo());
        assert!(doc.bodies().is_empty());
        assert!(doc.redo() && doc.redo());
        check(&doc, 12.);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let decoded = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(decoded.bodies(), doc.bodies());
        assert_eq!(kernel.booleans(), 0);
    }

    #[test]
    fn cancel_incomplete_profile_and_extrude_downwards() {
        let mut doc = Document::default();
        let view = View::new(&[], &Camera::default(), 1.);
        let kernel = OcctKernel::default();
        let blank = Projection::default();
        let mut model = Modeling::default();
        model.rectangle();
        model.press(cursor(view, [3., 2., 0.]), view, &blank, &mut doc, &kernel);
        model.commit(&mut doc, &kernel);
        model.press(cursor(view, [3., 9., 0.]), view, &blank, &mut doc, &kernel);
        assert!(model.error.is_some());
        model.cancel();
        assert!(!doc.undo());
        for cancel in [true, false] {
            model.rectangle();
            for p in [[23., 12., 0.], [3., 2., 0.]] {
                model.press(cursor(view, p), view, &blank, &mut doc, &kernel);
            }
            model.commit(&mut doc, &kernel);
            assert!(model.error.is_some());
            assert!(doc.bodies().is_empty());
            model.motion(cursor(view, [3., 2., -8.]), view);
            if cancel {
                model.cancel();
                assert!(!doc.undo());
            } else {
                model.commit(&mut doc, &kernel);
            }
        }
        let body = &doc.bodies()[0];
        assert_eq!(body.origin(), [3., 2., -8.]);
        assert_eq!(body.extrusion(), Some(([3., 2., 0.], -8.)));
        let exact = kernel.evaluate(body);
        assert!((exact.as_ref().as_ref().unwrap().facts.volume - 1600.).abs() < 1e-6);
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        assert_eq!(
            cad_io::decode(std::str::from_utf8(&bytes).unwrap())
                .unwrap()
                .bodies(),
            doc.bodies()
        );
    }

    const PI: f64 = std::f64::consts::PI;

    fn volume(doc: &Document, kernel: &OcctKernel) -> f64 {
        let evaluated = kernel.evaluate(&doc.bodies()[0]);
        let solid = evaluated.as_ref().as_ref().unwrap();
        assert!(solid.facts.valid && solid.facts.solids == 1 && solid.mesh.manifold);
        solid.facts.volume
    }

    fn display(doc: &Document, kernel: &OcctKernel, view: View) -> Projection {
        project_bodies(doc.ids().zip(doc.bodies()), kernel, view, None)
    }

    /// Draw 20 x 10 mm on XY and extrude 8 mm through the normal tool path.
    fn extruded_block(kernel: &OcctKernel) -> Document {
        let mut doc = Document::default();
        let mut model = Modeling::default();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let blank = Projection::default();
        model.rectangle();
        for p in [[0., 0., 0.], [20., 10., 0.], [20., 10., 8.]] {
            let at = cursor(view, p);
            model.motion(at, view);
            model.press(at, view, &blank, &mut doc, kernel);
        }
        doc
    }

    const VIEWPORT: [f32; 2] = [1500., 1000.];

    /// The acceptance part: block, top hole, rounded vertical edge, history, reopen, STL.
    #[test]
    fn mounting_block_hole_fillet_history_and_stl() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let block = 1600.;
        let drilled = 1600. - 32. * PI;
        let rounded = drilled - 8. * (1. - PI / 4.);
        let measure = |doc: &Document, want: f64, label: &str| {
            let got = volume(doc, &kernel);
            println!(
                "{label}: kernel volume {got:.12} mm³, error {:+e}",
                got - want
            );
            assert!((got - want).abs() <= 1e-6, "{label}: {got} vs {want}");
        };
        measure(&doc, block, "extruded");

        // Hole: click the top face near its middle; the centre snaps to X 10, Y 5.
        let camera = Camera::default();
        let view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        model.press(
            cursor(view, [10.2, 4.9, 8.]),
            view,
            &shown,
            &mut doc,
            &kernel,
        );
        let Tool::Hole(place) = model.tool else {
            panic!("no hole placement: {:?}", model.error)
        };
        assert_eq!((place.axes, place.uv), ([0, 1], [10., 5.]));
        assert_eq!(place.plane.normal, [0., 0., 1.]);
        assert_eq!(place.centre(), [10., 5., 8.]);
        assert_eq!(model.readout(&doc).as_deref(), Some("X 10, Y 5 mm · Ø4 mm"));
        assert_eq!(model.diameter, 4.);
        // The preview evaluates the cut without adding history.
        let preview = model.preview(&doc, &kernel);
        let shown_volume = kernel
            .evaluate(&preview[0].1)
            .as_ref()
            .as_ref()
            .unwrap()
            .facts
            .volume;
        assert!((shown_volume - drilled).abs() <= 1e-6);
        assert_eq!(doc.history_depth(), 1);
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert_eq!(doc.history_depth(), 2);
        measure(&doc, drilled, "drilled");

        // Fillet: hover the vertical corner edge nearest the viewer and click it.
        let view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(&doc, &kernel, view);
        let corner = [[0., 0.], [20., 0.], [20., 10.], [0., 10.]]
            .into_iter()
            .min_by(|a, b| {
                let depth = |c: &[f64; 2]| view.project([c[0], c[1], 4.])[2];
                depth(a).total_cmp(&depth(b))
            })
            .unwrap();
        let mid = cursor(view, [corner[0], corner[1], 4.]);
        model.fillet();
        model.hover(mid, view, &shown, &doc, &kernel, VIEWPORT, 10.);
        let Tool::FilletPick { hover: Some(edge) } = model.tool else {
            panic!("no edge under the cursor")
        };
        let mut ends = [edge.start, edge.end];
        ends.sort_by(|a, b| a[2].total_cmp(&b[2]));
        assert_eq!(
            ends,
            [[corner[0], corner[1], 0.], [corner[0], corner[1], 8.]]
        );
        model.press(mid, view, &shown, &mut doc, &kernel);
        assert!(matches!(model.tool, Tool::Fillet { .. }));
        assert_eq!(model.radius, 1.);
        assert_eq!(model.readout(&doc).as_deref(), Some("R 1 mm"));
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
        measure(&doc, rounded, "drilled and filleted");

        // Undo the fillet, undo the hole, then redo both.
        assert!(doc.undo());
        measure(&doc, drilled, "undo fillet");
        assert!(doc.undo());
        measure(&doc, block, "undo hole");
        assert!(doc.redo());
        measure(&doc, drilled, "redo hole");
        assert!(doc.redo());
        measure(&doc, rounded, "redo fillet");

        // Save and reopen.
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        println!("{text}");
        assert!(text.starts_with("cadscene 5 mm\n"));
        let reopened = cad_io::decode(&text).unwrap();
        assert_eq!(reopened.bodies(), doc.bodies());
        measure(&reopened, rounded, "reopened");

        // Export STL, then re-read the file bytes and measure them.
        let mut stl = Vec::new();
        let count = cad_io::write_stl(&reopened, &kernel, &mut stl).unwrap();
        let check = cad_io::check_stl(&cad_io::read_stl(&stl).unwrap());
        println!(
            "STL {count} triangles: {check:?}, mesh error {:+.6} mm³",
            check.volume - rounded
        );
        assert_eq!(check.triangles as u32, count);
        assert!(check.closed && check.oriented);
        let bounds = [check.low, check.high].concat();
        for (got, want) in bounds.iter().zip([0., 0., 0., 20., 10., 8.]) {
            assert!(
                (f64::from(*got) - want).abs() <= 1e-6,
                "STL bounds {bounds:?}"
            );
        }
        // Chords sit inside the bore and fillet arcs, so the mesh volume is close but not exact.
        assert!((check.volume - rounded).abs() < 0.05);
        // Repeated redraws and picks reused the cached solids.
        assert_eq!((kernel.booleans(), kernel.fillets()), (1, 1));
    }

    #[test]
    fn side_face_hole_uses_the_face_normal() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        // Look at the +X face.
        let camera = Camera {
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: 0.2,
            zoom: 1.,
        };
        let view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        model.press(
            cursor(view, [20., 5.2, 3.9]),
            view,
            &shown,
            &mut doc,
            &kernel,
        );
        let Tool::Hole(place) = model.tool else {
            panic!("no placement: {:?}", model.error)
        };
        assert_eq!(place.plane.normal, [1., 0., 0.]);
        assert_eq!((place.axes, place.uv), ([1, 2], [5., 4.]));
        model.commit(&mut doc, &kernel);
        let got = volume(&doc, &kernel);
        println!("side hole volume {got:.12}");
        assert!((got - (1600. - 80. * PI)).abs() <= 1e-6);
        assert_eq!(
            doc.bodies()[0].features(),
            &[Feature::Hole {
                centre: [20., 5., 4.],
                direction: [-1., 0., 0.],
                diameter: 4.
            }]
        );
    }

    #[test]
    fn escape_cancels_previews_and_diagonals_are_never_edges() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        // Top-face points on both diagonals, away from every real edge.
        model.fillet();
        for p in [[5., 2.5, 8.], [15., 7.5, 8.], [5., 7.5, 8.], [10., 5., 8.]] {
            model.hover(cursor(view, p), view, &shown, &doc, &kernel, VIEWPORT, 10.);
            assert!(
                matches!(model.tool, Tool::FilletPick { hover: None }),
                "{p:?}"
            );
        }
        // The real top front edge is selectable along its length.
        model.hover(
            cursor(view, [10., 0., 8.]),
            view,
            &shown,
            &doc,
            &kernel,
            VIEWPORT,
            10.,
        );
        assert!(matches!(model.tool, Tool::FilletPick { hover: Some(_) }));
        // An impossible radius previews an error and the committed body stays usable.
        model.press(cursor(view, [10., 0., 8.]), view, &shown, &mut doc, &kernel);
        model.radius = 9.;
        let (_, candidate) = model.candidate(&doc).unwrap();
        let error = kernel
            .evaluate(&candidate.unwrap())
            .as_ref()
            .as_ref()
            .err()
            .cloned();
        println!("{error:?}");
        assert!(error.unwrap().contains("Fillet 9 mm"));
        model.commit(&mut doc, &kernel);
        assert!(model.error.as_deref().unwrap().contains("Fillet 9 mm"));
        let previewed: Vec<Body> = model
            .preview(&doc, &kernel)
            .into_iter()
            .map(|(_, b)| b)
            .collect();
        assert_eq!(previewed, doc.bodies());
        assert_eq!(doc.history_depth(), 1);
        assert!((volume(&doc, &kernel) - 1600.).abs() <= 1e-6);
        // Escape on a hole preview leaves no history either.
        model.cancel();
        model.hole();
        model.press(cursor(view, [10., 5., 8.]), view, &shown, &mut doc, &kernel);
        assert!(matches!(model.tool, Tool::Hole(_)));
        model.cancel();
        assert!(!model.active());
        assert_eq!(doc.history_depth(), 1);
        assert!(doc.bodies()[0].features().is_empty());
    }

    /// Press on a face point and drag the cursor to where that point should go.
    fn pull_face(
        doc: &mut Document,
        kernel: &OcctKernel,
        camera: &Camera,
        from: Point,
        to: Point,
    ) -> Modeling {
        let view = View::new(doc.bodies(), camera, 1.5);
        let shown = display(doc, kernel, view);
        let mut model = Modeling::default();
        model.pull();
        model.press(cursor(view, from), view, &shown, doc, kernel);
        assert!(model.dragging(), "{:?}", model.error);
        model.motion(cursor(view, to), view);
        model.commit(doc, kernel);
        model
    }

    #[test]
    fn pull_side_and_bottom_faces_keep_features() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let id = doc.id_at(0).unwrap();
        let camera = Camera::default();
        // +X face out by 2 mm: width 22, origin unchanged.
        pull_face(&mut doc, &kernel, &camera, [20., 5., 4.], [22., 5., 4.]);
        assert_eq!(
            (doc.bodies()[0].origin(), doc.bodies()[0].size()),
            ([0.; 3], [22., 10., 8.])
        );
        assert!((volume(&doc, &kernel) - 1760.).abs() <= 1e-6);
        // -Y face (front) out by 3 mm: the block grows towards -Y.
        pull_face(&mut doc, &kernel, &camera, [10., 0., 4.], [10., -3., 4.]);
        assert_eq!(
            (doc.bodies()[0].origin(), doc.bodies()[0].size()),
            ([0., -3., 0.], [22., 13., 8.])
        );
        // Drill the top, then pull the bottom face down 2 mm: still a through-hole.
        let model_view = View::new(doc.bodies(), &camera, 1.5);
        let shown = display(&doc, &kernel, model_view);
        let mut model = Modeling::default();
        model.hole();
        model.press(
            cursor(model_view, [10., 4., 8.]),
            model_view,
            &shown,
            &mut doc,
            &kernel,
        );
        model.commit(&mut doc, &kernel);
        let below = Camera {
            yaw: -0.65,
            pitch: -0.52,
            zoom: 1.,
        };
        pull_face(&mut doc, &kernel, &below, [15., 2., 0.], [15., 2., -2.]);
        let body = &doc.bodies()[doc.index_of(id).unwrap()];
        assert_eq!(
            (body.origin(), body.size()),
            ([0., -3., -2.], [22., 13., 10.])
        );
        assert_eq!(body.features().len(), 1);
        let want = 22. * 13. * 10. - std::f64::consts::PI * 4. * 10.;
        assert!(
            (volume(&doc, &kernel) - want).abs() <= 1e-6,
            "{}",
            volume(&doc, &kernel)
        );
        // Each pull is one undo step.
        assert_eq!(doc.history_depth(), 5);
        assert!(doc.undo());
        assert_eq!(doc.bodies()[0].size(), [22., 13., 8.]);
    }

    #[test]
    fn hole_faces_cannot_be_pulled() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        model.press(cursor(view, [10., 5., 8.]), view, &shown, &mut doc, &kernel);
        model.commit(&mut doc, &kernel);
        // Look straight down the bore and press on its wall.
        let top = Camera {
            yaw: 0.,
            pitch: 1.2,
            zoom: 1.,
        };
        let view = View::new(doc.bodies(), &top, 1.5);
        let shown = display(&doc, &kernel, view);
        model.pull();
        model.press(
            cursor(view, [10., 6.9, 6.]),
            view,
            &shown,
            &mut doc,
            &kernel,
        );
        assert!(!model.dragging());
        assert!(
            model
                .error
                .as_deref()
                .unwrap_or("")
                .contains("Curved faces"),
            "{:?}",
            model.error
        );
        model.cancel();
        assert_eq!(doc.history_depth(), 2);
    }

    #[test]
    fn pulled_faces_carry_the_fillet_and_hole_with_them() {
        let kernel = OcctKernel::default();
        let text = "cadscene 5 mm\nextrude-rect 0 0 0 20 10 8\nhole 10 5 8 0 0 -1 4\nfillet 20 0 0 20 0 8 1\n";
        let mut doc = cad_io::decode(text).unwrap();
        let camera = Camera::default();
        // +X face out 4 mm: the filleted corner edge moves to X 24.
        let model = pull_face(&mut doc, &kernel, &camera, [20., 6., 3.], [24., 6., 3.]);
        assert!(model.error.is_none(), "{:?}", model.error);
        let pi = std::f64::consts::PI;
        let want = 24. * 10. * 8. - 32. * pi - 8. * (1. - pi / 4.);
        assert!((volume(&doc, &kernel) - want).abs() <= 1e-6);
        // Top face up 2 mm: the vertical fillet edge grows, the hole stays through.
        let model = pull_face(&mut doc, &kernel, &camera, [4., 5., 8.], [4., 5., 10.]);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert_eq!(
            doc.bodies()[0].features(),
            &[
                Feature::Hole {
                    centre: [10., 5., 10.],
                    direction: [0., 0., -1.],
                    diameter: 4.
                },
                Feature::Fillet {
                    start: [24., 0., 0.],
                    end: [24., 0., 10.],
                    radius: 1.
                },
            ]
        );
        let want = 24. * 10. * 10. - 40. * pi - 10. * (1. - pi / 4.);
        assert!((volume(&doc, &kernel) - want).abs() <= 1e-6);
        assert!(doc.undo() && doc.undo());
        assert_eq!(
            doc.bodies()[0].features()[1],
            Feature::Fillet {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                radius: 1.
            }
        );
    }

    #[test]
    fn snap_steps_shift_and_free_readout() {
        let snap = Snap {
            on: true,
            step: 0.1,
            shift: false,
        };
        assert_eq!(snap.apply(2.34567), 2.3);
        assert_eq!(Snap { step: 5., ..snap }.apply(12.6), 15.);
        let free = Snap {
            shift: true,
            ..snap
        };
        assert!(!free.active());
        assert_eq!(free.apply(2.34567), 2.34567);
        assert!(Snap {
            on: false,
            shift: true,
            ..snap
        }
        .active());

        // With snap off, a rectangle corner keeps the exact cursor position.
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let blank = Projection::default();
        let mut model = Modeling::default();
        model.snap.on = false;
        model.rectangle();
        model.press(cursor(view, [0., 0., 0.]), view, &blank, &mut doc, &kernel);
        model.motion(cursor(view, [7.25, 3.5, 0.]), view);
        let Tool::Corner { end, .. } = model.tool else {
            panic!()
        };
        assert!(
            (end[0] - 7.25).abs() < 1e-3 && (end[1] - 3.5).abs() < 1e-3,
            "{end:?}"
        );
        assert!(model.readout(&doc).unwrap().ends_with("· free"));
        // Snap back on at 0.5 mm.
        model.snap = Snap {
            on: true,
            step: 0.5,
            shift: false,
        };
        model.motion(cursor(view, [7.3, 3.6, 0.]), view);
        let Tool::Corner { end, .. } = model.tool else {
            panic!()
        };
        assert_eq!(end, [7.5, 3.5]);
        assert_eq!(model.readout(&doc).unwrap(), "7.5 × 3.5 mm");
    }

    #[test]
    fn hover_snaps_a_corner_and_a_hole_centre_to_geometry() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        // A rectangle started near the block's far corner starts exactly on it.
        model.rectangle();
        let near = cursor(view, [20.3, 10.2, 0.]);
        model.hover(near, view, &shown, &doc, &kernel, VIEWPORT, 12.);
        model.press(near, view, &shown, &mut doc, &kernel);
        let Tool::Corner { start, .. } = model.tool else {
            panic!("{:?}", model.error)
        };
        assert_eq!(start, [20., 10.]);
        // A hole lined up with the top edges' midpoints lands in the exact middle,
        // even with a 0.5 mm grid that would round 9.7 to 9.5.
        model.cancel();
        model.snap.step = 0.5;
        model.hole();
        let p = cursor(view, [9.7, 5.2, 8.]);
        model.hover(p, view, &shown, &doc, &kernel, VIEWPORT, 12.);
        model.press(p, view, &shown, &mut doc, &kernel);
        let Tool::Hole(place) = model.tool else {
            panic!("{:?}", model.error)
        };
        assert_eq!(place.centre(), [10., 5., 8.]);
    }

    /// Click world points with the current tool, hovering first like a real pointer.
    fn click(model: &mut Modeling, doc: &mut Document, kernel: &OcctKernel, view: View, p: Point) {
        let shown = display(doc, kernel, view);
        let at = cursor(view, p);
        model.hover(at, view, &shown, doc, kernel, VIEWPORT, 12.);
        model.press(at, view, &shown, doc, kernel);
    }

    #[test]
    fn offset_workplanes_make_loft_sections_without_construction_bodies() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        let camera = Camera::default();
        let mut model = Modeling::default();
        for (name, offset, radius) in [("Base", 0., 10.), ("Cap", 12., 4.)] {
            let index = doc.add_workplane(
                cad_model::Workplane::new(name, cad_model::PlaneAxis::XY, offset).unwrap(),
            );
            doc.activate_workplane(Some(index)).unwrap();
            model.workplane_changed();
            let view =
                View::new(doc.bodies(), &camera, 1.5).including_workplane(doc.active_workplane());
            model.circle();
            click(&mut model, &mut doc, &kernel, view, [0., 0., offset]);
            click(&mut model, &mut doc, &kernel, view, [radius, 0., offset]);
            assert_eq!(
                doc.curves().last(),
                Some(&Curve::Circle {
                    centre: [0., 0., offset],
                    normal: [0., 0., 1.],
                    radius
                })
            );
        }
        assert!(doc.bodies().is_empty());
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(reopened.active_workplane().unwrap().offset(), 12.);
        let body = Body::from_profile_solid(cad_model::ProfileSolid::Loft {
            sections: closed_loops(reopened.curves()),
        })
        .unwrap();
        let evaluated = kernel.evaluate(&body);
        let solid = evaluated.as_ref().as_ref().unwrap();
        assert!((solid.facts.volume - 624. * std::f64::consts::PI).abs() < 1e-6);
        assert!(solid.mesh.manifold);
    }

    #[test]
    fn explicit_vertical_plane_overrides_the_visible_face() {
        let kernel = OcctKernel::default();
        let mut doc = Document::from_bodies(vec![Body::new([0.; 3], [20., 10., 8.]).unwrap()]);
        let index = doc.add_workplane(
            cad_model::Workplane::new("Front datum", cad_model::PlaneAxis::XZ, 3.).unwrap(),
        );
        doc.activate_workplane(Some(index)).unwrap();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5)
            .including_workplane(doc.active_workplane());
        let mut model = Modeling::default();
        model.line();
        click(&mut model, &mut doc, &kernel, view, [8., 3., 4.]);
        click(&mut model, &mut doc, &kernel, view, [12., 3., 4.]);
        model.finish_line(&mut doc);
        assert_eq!(
            doc.curves(),
            &[Curve::Line {
                a: [8., 3., 4.],
                b: [12., 3., 4.]
            }]
        );
    }

    #[test]
    fn closed_and_open_polylines_on_the_ground() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let mut model = Modeling::default();
        model.line();
        for p in [
            [0., 0., 0.],
            [10., 0., 0.],
            [10., 0., 0.],
            [10., 10., 0.],
            [0., 10., 0.],
        ] {
            click(&mut model, &mut doc, &kernel, view, p);
        }
        // The repeated click added nothing.
        assert_eq!(model.sketch_points.len(), 4);
        assert!(doc.curves().is_empty());
        // Near the first point the cursor snaps onto it and closes the square.
        click(&mut model, &mut doc, &kernel, view, [0.2, 0.3, 0.]);
        assert_eq!(doc.curves().len(), 4, "{:?}", model.error);
        assert_eq!(
            doc.curves()[3],
            Curve::Line {
                a: [0., 10., 0.],
                b: [0., 0., 0.]
            }
        );
        assert_eq!(doc.history_depth(), 1);
        assert!(model.sketch_points.is_empty());
        // An open polyline finishes with Enter (finish_line).
        click(&mut model, &mut doc, &kernel, view, [20., 0., 0.]);
        click(&mut model, &mut doc, &kernel, view, [25., 3., 0.]);
        model.finish_line(&mut doc);
        assert_eq!(doc.curves().len(), 5);
        assert!(doc.undo());
        assert_eq!(doc.curves().len(), 4);
        assert!(doc.undo());
        assert!(doc.curves().is_empty());
        assert!(doc.redo() && doc.redo());
        assert_eq!(doc.curves().len(), 5);
        // Escape part-way adds nothing.
        click(&mut model, &mut doc, &kernel, view, [-5., -5., 0.]);
        click(&mut model, &mut doc, &kernel, view, [-8., -5., 0.]);
        model.cancel();
        assert_eq!((doc.curves().len(), doc.history_depth()), (5, 2));
    }

    #[test]
    fn circle_on_a_face_and_arc_on_the_ground() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let mut model = Modeling::default();
        model.circle();
        click(&mut model, &mut doc, &kernel, view, [6., 5., 8.]);
        assert_eq!(model.sketch_plane().map(|p| p.normal), Some([0., 0., 1.]));
        assert_eq!(model.readout(&doc).as_deref(), Some("R 0 mm"));
        click(&mut model, &mut doc, &kernel, view, [6., 2., 8.]);
        assert_eq!(
            doc.curves(),
            &[Curve::Circle {
                centre: [6., 5., 8.],
                normal: [0., 0., 1.],
                radius: 3.
            }]
        );
        assert_eq!(model.status.as_deref(), Some("Added a circle"));
        // Arc on the ground, away from the block: centre, start, then an end click
        // off the circle that lands on it.
        model.arc();
        for p in [[30., 0., 0.], [35., 0., 0.], [30., 7., 0.]] {
            click(&mut model, &mut doc, &kernel, view, p);
        }
        let Curve::Arc {
            centre,
            start,
            end,
            normal,
        } = doc.curves()[1]
        else {
            panic!("{:?}", doc.curves())
        };
        assert_eq!(
            (centre, start, normal),
            ([30., 0., 0.], [35., 0., 0.], [0., 0., 1.])
        );
        assert!((end[0] - 30.).abs() < 1e-9 && (end[1] - 5.).abs() < 1e-9);
        let sweep = doc.curves()[1].sweep().unwrap();
        assert!((sweep - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        // Saved and reopened, the sketch stays the same.
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(reopened.curves(), doc.curves());
        assert_eq!(reopened.bodies(), doc.bodies());
    }

    #[test]
    fn face_grid_stops_at_voids_and_joins_at_triangle_seams() {
        let triangles = [
            [[0., 0.], [2., 0.], [2., 2.]],
            [[0., 0.], [2., 2.], [0., 2.]],
            [[0., 6.], [2., 6.], [2., 9.]],
            [[0., 6.], [2., 9.], [0., 9.]],
        ];
        assert_eq!(face_grid_intervals(&triangles, 0, 1.), [(0., 2.), (6., 9.)]);
    }

    #[test]
    fn place_body_uses_destination_grid_and_undoes_as_one_move() {
        let kernel = OcctKernel::default();
        let mut doc = Document::from_bodies(vec![
            Body::new([0., 0., 0.], [20., 14., 8.]).unwrap(),
            Body::new([24., 0., 0.], [4., 6., 3.]).unwrap(),
        ]);
        let ids: Vec<_> = doc.ids().collect();
        let [host, moving] = [ids[0], ids[1]];
        let mut model = Modeling::default();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let at = cursor(view, [9.35, 6.65, 8.]);
        model.place_on_face(moving);
        model.hover(at, view, &shown, &doc, &kernel, VIEWPORT, 12.);
        assert_eq!(model.face.unwrap().owner.0, host);
        assert_eq!(model.snapped.as_ref().unwrap().1.point, [9., 7., 8.]);
        assert!(!model.face_lines(&doc, &kernel, None, view).is_empty());
        assert_eq!(doc.bodies()[1].bounds().0, [24., 0., 0.]);
        let preview = model.placement_view(moving, view);
        assert_eq!(cursor(preview, [26., 3., 0.]), cursor(view, [9., 7., 8.]));
        model.snap.shift = true;
        model.hover(at, view, &shown, &doc, &kernel, VIEWPORT, 12.);
        let free = model.snapped.as_ref().unwrap().1.point;
        assert!(distance(free, [9.35, 6.65, 8.]) < 1e-5);
        model.snap.shift = false;
        model.press(at, view, &shown, &mut doc, &kernel);
        assert!(!model.active());
        assert_eq!(doc.bodies()[1].bounds(), ([7., 4., 8.], [11., 10., 11.]));
        assert_eq!(doc.bodies()[0].bounds().1, [20., 14., 8.]);
        doc.undo();
        assert_eq!(doc.bodies()[1].bounds().0, [24., 0., 0.]);
        doc.redo();
        assert_eq!(doc.bodies()[1].bounds().0, [7., 4., 8.]);
    }

    #[test]
    fn hovered_face_shows_its_grid_markers_and_edge_extent() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.hole();
        let over_top = cursor(view, [6.3, 3.4, 8.]);
        model.hover(over_top, view, &shown, &doc, &kernel, VIEWPORT, 12.);
        let area = model.face.expect("top face under the cursor");
        assert_eq!(
            (area.axes, area.low, area.high),
            ([0, 1], [0., 0.], [20., 10.])
        );
        // 1 mm grid inside a 20 x 10 face: 19 + 9 lines, plus the two centre lines.
        assert_eq!(
            model.face_lines(&doc, &kernel, None, view).len(),
            19 + 9 + 2
        );
        // Markers: only points on the top face (z = 8): 4 corners, 4 midpoints,
        // the face centre.
        assert!(model.markers.iter().all(|m| m.point[2] == 8.));
        let count = |k: SnapKind| model.markers.iter().filter(|m| m.kind == k).count();
        assert_eq!(
            (
                count(SnapKind::Endpoint),
                count(SnapKind::Midpoint),
                count(SnapKind::FaceCentre)
            ),
            (4, 4, 1)
        );
        // The placed hole keeps the face extent for its edge distances.
        model.press(over_top, view, &shown, &mut doc, &kernel);
        let Tool::Hole(place) = model.tool else {
            panic!("{:?}", model.error)
        };
        assert_eq!(place.area, Some(area));
        assert_eq!(place.uv, [6., 3.]);
        // Snap and grid visibility are independent.
        model.snap.on = false;
        assert_eq!(model.face_lines(&doc, &kernel, None, view).len(), 30);
        assert_eq!(
            Modeling::default()
                .face_lines(&doc, &kernel, Some(area.owner), view)
                .len(),
            30
        );
        model.grid = false;
        assert!(model.face_lines(&doc, &kernel, None, view).is_empty());
        model.cancel();
        assert!(model.face.is_none() && model.markers.is_empty());
    }

    #[test]
    fn extrude_a_drawn_square_into_a_new_body() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        let corners = [[0., 0., 0.], [20., 0., 0.], [20., 10., 0.], [0., 10., 0.]];
        doc.sketch(
            (0..4)
                .map(|i| Curve::Line {
                    a: corners[i],
                    b: corners[(i + 1) % 4],
                })
                .collect(),
        )
        .unwrap();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut model = Modeling::default();
        model.extrude_sketch();
        let inside = cursor(view, [10., 5., 0.]);
        model.hover(inside, view, &shown, &doc, &kernel, VIEWPORT, 12.);
        assert!(model.extrude_hover.is_some());
        model.press(inside, view, &shown, &mut doc, &kernel);
        assert!(
            matches!(model.tool, Tool::SketchExtrude { .. }),
            "{:?}",
            model.error
        );
        model.motion(cursor(view, [10., 5., 8.]), view);
        assert_eq!(model.readout(&doc).as_deref(), Some("8 mm · new body"));
        // The preview shows the new body before it exists.
        assert_eq!(model.preview(&doc, &kernel).len(), 1);
        assert!(doc.bodies().is_empty());
        model.commit(&mut doc, &kernel);
        assert_eq!(doc.bodies().len(), 1, "{:?}", model.error);
        assert!((volume(&doc, &kernel) - 1600.).abs() <= 1e-6);
        assert!(doc.undo());
        assert!(doc.bodies().is_empty());
    }

    #[test]
    fn a_circle_on_the_top_face_cuts_a_pocket_or_adds_a_boss() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        doc.sketch(vec![Curve::Circle {
            centre: [10., 5., 8.],
            normal: [0., 0., 1.],
            radius: 2.,
        }])
        .unwrap();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        for (depth, want, mode) in [
            (-3., 1600. - 12. * std::f64::consts::PI, "cut"),
            (5., 1600. + 20. * std::f64::consts::PI, "join"),
        ] {
            let shown = display(&doc, &kernel, view);
            let mut model = Modeling::default();
            model.extrude_sketch();
            let inside = cursor(view, [10.5, 5., 8.]);
            model.hover(inside, view, &shown, &doc, &kernel, VIEWPORT, 12.);
            model.press(inside, view, &shown, &mut doc, &kernel);
            let Some((profile, host)) = model.extrude.clone() else {
                panic!("{:?}", model.error)
            };
            assert_eq!((profile.normal, host), ([0., 0., 1.], doc.id_at(0)));
            model.motion(cursor(view, [10., 5., 8. + depth]), view);
            assert_eq!(model.readout(&doc), Some(format!("{depth} mm · {mode}")));
            model.commit(&mut doc, &kernel);
            let got = volume(&doc, &kernel);
            println!("{mode} {depth} mm: {got:.9}");
            assert!((got - want).abs() <= 1e-6, "{got} vs {want}");
            assert!(doc.undo());
        }
    }

    #[test]
    fn hidden_and_locked_items_drop_out_of_picking_snapping_and_extrude() {
        let kernel = OcctKernel::default();
        let mut doc = extruded_block(&kernel);
        doc.sketch(vec![Curve::Circle {
            centre: [10., 5., 8.],
            normal: [0., 0., 1.],
            radius: 2.,
        }])
        .unwrap();
        let id = doc.id_at(0).unwrap();
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let top = cursor(view, [6., 3., 8.]);
        // Locked: drawn and still hiding what is behind it, but a pick returns nothing.
        let mut shown = display(&doc, &kernel, view);
        assert!(camera::pick(&shown, top).is_some());
        let parts = cad_model::PARTS_LAYER;
        doc.layer_mut(parts).unwrap().locked = true;
        shown.locked = doc.ids().filter(|&id| doc.is_body_locked(id)).collect();
        assert!(camera::pick(&shown, top).is_none());
        // Locked bodies still offer snap points; hidden ones don't.
        assert!(!snapping::targets(&doc, &kernel).is_empty());
        doc.layer_mut(parts).unwrap().locked = false;
        let mut info = doc.body_info(id);
        info.visible = false;
        doc.set_body_info(id, info);
        let targets = snapping::targets(&doc, &kernel);
        // Only the sketch circle's centre is left.
        assert_eq!(targets.len(), 1, "{targets:?}");
        // A hidden sketch can't be picked for Extrude.
        let inside = cursor(view, [10.5, 5., 8.]);
        assert!(profile_under(inside, view, &doc).is_some());
        doc.layer_mut(cad_model::SKETCH_LAYER).unwrap().visible = false;
        assert!(profile_under(inside, view, &doc).is_none());
        assert!(snapping::targets(&doc, &kernel).is_empty());
    }

    #[test]
    fn sketch_rectangles_polygons_washers_and_patterns() {
        let up = [0., 0., 1.];
        let rect = rect_corners([0., 0., 0.], [20., 10., 0.], up).unwrap();
        assert_eq!(rect[2], [20., 10., 0.]);
        assert!(rect_corners([0.; 3], [5., 0., 0.], up).is_none());
        let hex = polygon_corners([0.; 3], [10., 0., 0.], up, 6).unwrap();
        assert_eq!(hex.len(), 6);
        assert!((hex[1][0] - 5.).abs() < 1e-9 && (hex[1][1] - 75f64.sqrt()).abs() < 1e-9);

        // A square with a circle inside extrudes as a washer-like plate.
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        let square: Vec<Curve> = (0..4)
            .map(|i| Curve::Line {
                a: rect[i],
                b: rect[(i + 1) % 4],
            })
            .collect();
        doc.sketch(square).unwrap();
        doc.sketch(vec![Curve::Circle {
            centre: [10., 5., 0.],
            normal: up,
            radius: 3.,
        }])
        .unwrap();
        let loops = closed_loops(&doc.visible_curves());
        let outer = loops
            .iter()
            .max_by(|a, b| a.area().total_cmp(&b.area()))
            .unwrap();
        let mut model = Modeling {
            extrude: Some((outer.clone(), None)),
            extrude_holes: loops
                .iter()
                .filter(|l| l.area() < outer.area())
                .cloned()
                .collect(),
            tool: Tool::SketchExtrude {
                anchor: [0., 0.],
                per_mm: [0., 0.01],
                distance: 4.,
            },
            ..Modeling::default()
        };
        let plate = model.new_body(&doc).unwrap().unwrap();
        let volume = kernel
            .evaluate(&plate)
            .as_ref()
            .as_ref()
            .unwrap()
            .facts
            .volume;
        assert!(
            (volume - (800. - std::f64::consts::PI * 36.)).abs() < 1e-6,
            "{volume}"
        );

        // A row of 3 makes 2 copies 25 mm apart, as one undo step.
        doc.add(plate);
        let id = doc.ids().next().unwrap();
        model.cancel();
        model.pattern(&doc, Some(id));
        model.pattern.kind = PatternKind::Row;
        model.pattern.count = 3;
        model.pattern.spacing = 25.;
        model.commit(&mut doc, &kernel);
        assert_eq!(doc.bodies().len(), 3);
        assert_eq!(doc.bodies()[2].origin()[0], 50.);
        doc.undo();
        assert_eq!(doc.bodies().len(), 1);
        // Mirrored and joined across its own high X side: one body twice as long.
        model.pattern(&doc, Some(id));
        model.pattern.kind = PatternKind::Mirror;
        model.pattern.join = true;
        model.commit(&mut doc, &kernel);
        assert_eq!(doc.bodies().len(), 1);
        let joined = kernel.evaluate(&doc.bodies()[0]);
        let v = joined.as_ref().as_ref().unwrap().facts.volume;
        assert!(
            (v - 2. * (800. - std::f64::consts::PI * 36.)).abs() < 1e-6,
            "{v}"
        );
    }

    #[test]
    fn shift_click_adds_edges_to_one_fillet() {
        let kernel = OcctKernel::default();
        let mut doc = Document::default();
        doc.add(Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap());
        let view = View::new(doc.bodies(), &Camera::default(), 1.5);
        let shown = display(&doc, &kernel, view);
        let mut corners = [[0., 0.], [20., 0.], [20., 10.], [0., 10.]];
        corners.sort_by(|a, b| {
            let depth = |c: &[f64; 2]| view.project([c[0], c[1], 4.])[2];
            depth(a).total_cmp(&depth(b))
        });
        let mut model = Modeling::default();
        model.fillet();
        for (k, corner) in corners[..2].iter().enumerate() {
            let at = cursor(view, [corner[0], corner[1], 4.]);
            model.snap.shift = k > 0;
            model.hover(at, view, &shown, &doc, &kernel, VIEWPORT, 10.);
            model.press(at, view, &shown, &mut doc, &kernel);
        }
        assert_eq!(model.more_edges.len(), 1);
        assert_eq!(model.readout(&doc).as_deref(), Some("R 1 mm × 2 edges"));
        model.commit(&mut doc, &kernel);
        assert!(model.error.is_none(), "{:?}", model.error);
        assert_eq!(doc.history_depth(), 2);
        let v = kernel
            .evaluate(&doc.bodies()[0])
            .as_ref()
            .as_ref()
            .unwrap()
            .facts
            .volume;
        assert!(
            (v - (1600. - 2. * (1. - std::f64::consts::FRAC_PI_4) * 8.)).abs() < 1e-6,
            "{v}"
        );
    }
}
