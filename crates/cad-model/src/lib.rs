//! Geometry is stored in millimetres, with a right-handed, Z-up coordinate system.
mod animation;
mod bore;
mod motion;
mod offset;
mod mesh_body;
pub mod mesh_shell;
pub use mesh_body::{longest_axis, measured_scale_factor, mesh_size, triangle_area, Facets, StlTriangle, MAX_MEASURED_MM, MAX_MESH_TRIANGLES, MAX_SCENE_MESH_TRIANGLES};
mod profile_solid;
mod sketch;
mod sketch_area;
mod thread;
mod workplane;
pub use animation::{Animation, AnimationKey, AnimationPose, MAX_TIME_MS};
pub use bore::{Cylinder, ThroughHole};
pub use motion::Motion;
pub use profile_solid::{sweep_start, ProfileSolid};
pub use sketch_area::{curve_length, measure_sketch, profile_area, profile_perimeter, readout as sketch_readout, SketchMeasure};
pub use sketch::{closed_loop_perimeter, closed_loops, curves_normal, perpendicular, spline_through, Curve, Profile};
pub use thread::Thread;
pub mod texture;
pub use texture::Texture;
pub use workplane::{PlaneAxis, Workplane};

pub type Point = [f64; 3];

/// A rigid placement as a 3x3 matrix (rows) and a shift: p' = R p + t.
pub type Placement = [f64; 12];
pub const IDENTITY_PLACEMENT: Placement = [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.];

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Box(Block),
    /// An extruded rectangle plus the features applied to it, in order.
    RectPrism {
        block: Block,
        reversed: bool,
        features: Vec<Feature>,
    },
    DrilledBox {
        block: Block,
        hole: ThroughHole,
    },
    /// A closed sketch profile swept `distance` along its normal (negative: the other
    /// way), plus features. `block` is its bounding box.
    Extruded {
        block: Block,
        profile: Profile,
        distance: f64,
        features: Vec<Feature>,
    },
    ProfileSolid {
        block: Block,
        recipe: ProfileSolid,
        features: Vec<Feature>,
    },
    /// A solid read from a STEP file, kept as STEP text so the scene file holds it,
    /// placed by `placement`, plus features. `block` is its bounding box.
    Imported {
        block: Block,
        step: std::sync::Arc<String>,
        placement: Placement,
        features: Vec<Feature>,
    },
    ImportedMesh {
        block: Block,
        facets: std::sync::Arc<Facets>,
        placement: Placement,
    },
}

/// A modelling step applied to an extruded body. Positions are absolute, in mm.
#[derive(Clone, Debug, PartialEq)]
pub enum Feature {
    Thread(Thread),
    /// Through-all cylindrical cut. `centre` lies on the picked face and `direction`
    /// is a unit vector into the material (the picked face's inward normal).
    Hole {
        centre: Point,
        direction: Point,
        diameter: f64,
    },
    /// Constant-radius round of the straight edge running from `start` to `end`.
    Fillet {
        start: Point,
        end: Point,
        radius: f64,
    },
    /// A closed profile drawn on one of the body's faces, swept `distance` along the
    /// face's outward normal (`profile.normal`): positive adds material (a boss),
    /// negative cuts into the body (a pocket).
    Extrude { profile: Profile, distance: f64 },
    /// Flat bevel of the straight edge from `start` to `end`, cutting `distance` back
    /// along both faces.
    Chamfer {
        start: Point,
        end: Point,
        distance: f64,
    },
    /// Hollow the body inward, leaving walls `thickness` thick and the flat face
    /// through `point` facing along `normal` open.
    Shell {
        point: Point,
        normal: Point,
        thickness: f64,
    },
    /// Push (positive) or pull (negative) the flat face through `point` facing
    /// along `normal` by `distance`, sweeping it straight out or in.
    Push {
        point: Point,
        normal: Point,
        distance: f64,
    },
    /// Remove the face through `point` and heal the solid around it.
    RemoveFace { point: Point },
    /// Move the face through `point` `distance` along its outward normal, its
    /// neighbouring faces stretching to follow.
    OffsetFace { point: Point, distance: f64 },
    /// Fillet (or, with `bevel`, chamfer) edges together: each edge by its two ends
    /// and its middle point, so curved edges (circles, arcs) are found too.
    Round {
        edges: Vec<[Point; 3]>,
        size: f64,
        bevel: bool,
    },
    /// Tilt the flat face through `point` (outward `normal`) by `angle` degrees,
    /// pivoting on the plane through `neutral` across the pull `direction`.
    Draft {
        point: Point,
        normal: Point,
        direction: Point,
        neutral: Point,
        angle: f64,
    },
    /// Combine with another whole body, kept here as its own recipe so the result
    /// rebuilds exactly and later steps (holes, fillets) can follow.
    Boolean { op: BooleanOp, body: Box<Body> },
}

/// How two bodies combine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BooleanOp {
    /// Keep everything in either body.
    Union,
    /// Cut the second body away from the first.
    Subtract,
    /// Keep only what lies in both.
    Intersect,
}

impl BooleanOp {
    pub const ALL: [Self; 3] = [Self::Union, Self::Subtract, Self::Intersect];

    /// The word used in scene files.
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Union => "union",
            Self::Subtract => "subtract",
            Self::Intersect => "intersect",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.keyword() == word)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Union => "Union",
            Self::Subtract => "Subtract",
            Self::Intersect => "Intersect",
        }
    }
}

impl Feature {
    /// Follow a block resize: a coordinate lying on a face of the old block moves with
    /// that face. A fillet on a corner edge stays on the corner; a hole started on the
    /// top face stays on the top face.
    pub fn remapped(&self, old: (Point, Point), new: (Point, Point)) -> Self {
        let follow = |p: Point| {
            let mut q = p;
            for axis in 0..3 {
                let (lo, hi) = (old.0[axis], old.0[axis] + old.1[axis]);
                if p[axis] == lo {
                    q[axis] = new.0[axis];
                } else if p[axis] == hi {
                    q[axis] = new.0[axis] + new.1[axis];
                }
            }
            q
        };
        match self {
            Self::Thread(t) => Self::Thread(Thread {
                start: follow(t.start),
                ..*t
            }),
            Self::Hole {
                centre,
                direction,
                diameter,
            } => Self::Hole {
                centre: follow(*centre),
                direction: *direction,
                diameter: *diameter,
            },
            Self::Fillet { start, end, radius } => Self::Fillet {
                start: follow(*start),
                end: follow(*end),
                radius: *radius,
            },
            Self::Extrude { profile, distance } => Self::Extrude {
                profile: profile.map_points(follow),
                distance: *distance,
            },
            Self::Chamfer {
                start,
                end,
                distance,
            } => Self::Chamfer {
                start: follow(*start),
                end: follow(*end),
                distance: *distance,
            },
            Self::Shell {
                point,
                normal,
                thickness,
            } => Self::Shell {
                point: follow(*point),
                normal: *normal,
                thickness: *thickness,
            },
            Self::Push {
                point,
                normal,
                distance,
            } => Self::Push {
                point: follow(*point),
                normal: *normal,
                distance: *distance,
            },
            Self::RemoveFace { point } => Self::RemoveFace {
                point: follow(*point),
            },
            Self::OffsetFace { point, distance } => Self::OffsetFace {
                point: follow(*point),
                distance: *distance,
            },
            Self::Round { edges, size, bevel } => Self::Round {
                edges: edges.iter().map(|e| e.map(follow)).collect(),
                size: *size,
                bevel: *bevel,
            },
            Self::Draft {
                point,
                normal,
                direction,
                neutral,
                angle,
            } => Self::Draft {
                point: follow(*point),
                normal: *normal,
                direction: *direction,
                neutral: follow(*neutral),
                angle: *angle,
            },
            // The other body keeps its place when this one is resized.
            Self::Boolean { .. } => self.clone(),
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        let finite = |p: &Point| p.iter().all(|v| v.is_finite());
        match self {
            Self::Thread(thread) => thread.validate()?,
            Self::Hole {
                centre,
                direction,
                diameter,
            } => {
                let length = direction.iter().map(|v| v * v).sum::<f64>().sqrt();
                if !finite(centre) || !finite(direction) || (length - 1.).abs() > 1e-9 {
                    return Err("Hole needs a finite centre and a unit drilling direction");
                }
                if !diameter.is_finite() || *diameter <= 0. {
                    return Err("Hole diameter must be a positive number of millimetres");
                }
            }
            Self::Fillet { start, end, radius } => {
                if !finite(start) || !finite(end) || start == end {
                    return Err("Fillet needs a straight edge with two distinct end points");
                }
                if !radius.is_finite() || *radius <= 0. {
                    return Err("Fillet radius must be a positive number of millimetres");
                }
            }
            Self::Extrude { profile, distance } => {
                profile.validate()?;
                if !distance.is_finite() || *distance == 0. {
                    return Err("Extrude needs a finite, nonzero distance");
                }
            }
            Self::Chamfer {
                start,
                end,
                distance,
            } => {
                if !finite(start) || !finite(end) || start == end {
                    return Err("Chamfer needs a straight edge with two distinct end points");
                }
                if !distance.is_finite() || *distance <= 0. {
                    return Err("Chamfer distance must be a positive number of millimetres");
                }
            }
            Self::Shell {
                point,
                normal,
                thickness,
            } => {
                let length = normal.iter().map(|v| v * v).sum::<f64>().sqrt();
                if !finite(point) || !finite(normal) || (length - 1.).abs() > 1e-9 {
                    return Err("Shell needs a point on a face and its unit normal");
                }
                if !thickness.is_finite() || *thickness <= 0. {
                    return Err("Wall thickness must be a positive number of millimetres");
                }
            }
            Self::Push {
                point,
                normal,
                distance,
            } => {
                let length = normal.iter().map(|v| v * v).sum::<f64>().sqrt();
                if !finite(point) || !finite(normal) || (length - 1.).abs() > 1e-9 {
                    return Err("Push needs a point on a face and its unit normal");
                }
                if !distance.is_finite() || *distance == 0. {
                    return Err("Push needs a finite, nonzero distance");
                }
            }
            Self::RemoveFace { point } => {
                if !finite(point) {
                    return Err("Pick a face of the body");
                }
            }
            Self::OffsetFace { point, distance } => {
                if !finite(point) || !distance.is_finite() || *distance == 0. {
                    return Err("Offset needs a face and a finite, nonzero distance");
                }
            }
            Self::Round { edges, size, .. } => {
                if edges.is_empty() || edges.iter().any(|e| !e.iter().all(finite)) {
                    return Err("Pick edges of the body");
                }
                if !size.is_finite() || *size <= 0. {
                    return Err("The size must be a positive number of millimetres");
                }
            }
            Self::Draft {
                point,
                normal,
                direction,
                neutral,
                angle,
            } => {
                if ![point, normal, direction, neutral]
                    .iter()
                    .all(|p| finite(p))
                {
                    return Err("Draft needs a face, a pull direction and a pivot plane");
                }
                if !angle.is_finite() || angle.abs() < 1e-6 || angle.abs() >= 45. {
                    return Err("Draft angle must be between 0 and 45 degrees");
                }
            }
            Self::Boolean { .. } => {}
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    origin: Point,
    size: Point,
}

impl Body {
    pub fn new(origin: Point, size: Point) -> Result<Self, &'static str> {
        for (&start, &length) in origin.iter().zip(&size) {
            let end = start + length;
            if !start.is_finite()
                || !length.is_finite()
                || length <= 0.0
                || !end.is_finite()
                || end <= start
            {
                return Err(
                    "box requires finite coordinates and representable positive dimensions",
                );
            }
        }
        Ok(Self::Box(Block { origin, size }))
    }
    /// Extrude a closed axis-aligned rectangle from its sketch plane.
    pub fn extrude_rectangle(
        base: Point,
        width: f64,
        depth: f64,
        pull: f64,
    ) -> Result<Self, &'static str> {
        let [x, y, z] = base;
        if !pull.is_finite() || z + pull == z {
            return Err("Extrusion needs a finite, nonzero height");
        }
        let Self::Box(block) = Self::new([x, y, z.min(z + pull)], [width, depth, pull.abs()])?
        else {
            unreachable!()
        };
        Ok(Self::RectPrism {
            block,
            reversed: pull < 0.,
            features: Vec::new(),
        })
    }

    /// Sweep a closed profile `distance` along its normal into a new body.
    pub fn extrude_profile(profile: Profile, distance: f64) -> Result<Self, &'static str> {
        profile.validate()?;
        if !distance.is_finite() || distance == 0. {
            return Err("Extrusion needs a finite, nonzero distance");
        }
        let outline = profile.outline();
        let shift = profile.normal.map(|v| v * distance);
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in outline
            .iter()
            .flat_map(|p| [*p, [0, 1, 2].map(|i| p[i] + shift[i])])
        {
            for i in 0..3 {
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
            }
        }
        Ok(Self::Extruded {
            block: Block {
                origin: low,
                size: [0, 1, 2].map(|i| high[i] - low[i]),
            },
            profile,
            distance,
            features: Vec::new(),
        })
    }

    /// The number of facets this body contributes to a saved scene.
    pub fn mesh_triangle_count(&self) -> usize {
        match self {
            Self::ImportedMesh { facets, .. } => facets.triangles().len(),
            _ => 0,
        }
    }

    /// Move every face of a box or cylinder by the same signed distance.
    /// Whole sides moved by Pull or Offset Face are folded in first.
    /// The centre is fixed, and the box's corners stay sharp.
    pub fn offset_solid(&self, distance: f64) -> Result<Self, &'static str> {
        offset::offset(self, distance)
    }

    /// A solid from STEP text, with its bounding box (measured by the kernel).
    pub fn imported(step: String, origin: Point, size: Point) -> Self {
        Self::Imported {
            block: Block { origin, size },
            step: std::sync::Arc::new(step),
            placement: IDENTITY_PLACEMENT,
            features: Vec::new(),
        }
    }

    /// Features applied after the base shape (only extruded bodies carry them).
    pub fn features(&self) -> &[Feature] {
        match self {
            Self::RectPrism { features, .. }
            | Self::Extruded { features, .. }
            | Self::ProfileSolid { features, .. }
            | Self::Imported { features, .. } => features,
            _ => &[],
        }
    }

    /// The same body built with a different list of steps (for editing history).
    pub fn with_steps(&self, features: Vec<Feature>) -> Result<Self, &'static str> {
        for feature in &features {
            feature.validate()?;
        }
        self.drawn()
            .with_features(features)
            .ok_or("This body has no editable steps")
    }

    /// The same body with its feature list replaced.
    fn with_features(&self, features: Vec<Feature>) -> Option<Self> {
        match self {
            Self::RectPrism {
                block, reversed, ..
            } => Some(Self::RectPrism {
                block: block.clone(),
                reversed: *reversed,
                features,
            }),
            Self::Extruded {
                block,
                profile,
                distance,
                ..
            } => Some(Self::Extruded {
                block: block.clone(),
                profile: profile.clone(),
                distance: *distance,
                features,
            }),
            Self::ProfileSolid { block, recipe, .. } => Some(Self::ProfileSolid {
                block: block.clone(),
                recipe: recipe.clone(),
                features,
            }),
            Self::Imported {
                block,
                step,
                placement,
                ..
            } => Some(Self::Imported {
                block: block.clone(),
                step: step.clone(),
                placement: *placement,
                features,
            }),
            _ => None,
        }
    }

    /// This body without its last feature, or `None` if it has none.
    pub fn without_last_feature(&self) -> Option<Self> {
        let (_, rest) = self.features().split_last()?;
        self.with_features(rest.to_vec())
    }

    /// This body with one more feature appended. The input is unchanged.
    pub fn with_feature(&self, feature: Feature) -> Result<Self, &'static str> {
        if self.is_mesh() || matches!(&feature, Feature::Boolean { body, .. } if body.is_mesh()) {
            return Err("Solid editing tools don’t work on STL meshes. Import a STEP solid to edit its faces.");
        }
        feature.validate()?;
        let mut features = self.features().to_vec();
        features.push(feature);
        self.with_features(features).ok_or(
            "Holes, fillets and extrusions apply to drawn bodies; draw one with Rectangle or a sketch",
        )
    }

    /// The sketch profile and signed distance of a body extruded from a sketch.
    pub fn profile(&self) -> Option<(&Profile, f64)> {
        match self {
            Self::Extruded {
                profile, distance, ..
            } => Some((profile, *distance)),
            _ => None,
        }
    }

    /// Sketch plane origin and signed extrusion distance.
    pub fn extrusion(&self) -> Option<(Point, f64)> {
        let Self::RectPrism {
            block, reversed, ..
        } = self
        else {
            return None;
        };
        let mut base = block.origin;
        let h = block.size[2];
        if *reversed {
            base[2] += h;
        }
        Some((base, if *reversed { -h } else { h }))
    }

    /// The same shape as a drawn body, which can carry features: a box becomes an
    /// extruded rectangle and a drilled box gains its hole as a feature.
    pub fn drawn(&self) -> Self {
        match self {
            Self::Box(Block { origin, size }) => {
                Self::extrude_rectangle(*origin, size[0], size[1], size[2])
                    .expect("a valid box is a valid rectangle")
            }
            Self::DrilledBox { block, .. } => {
                let (base, radius, _) = self.cutter().expect("drilled box").parameters();
                let top = block.origin[2] + block.size[2];
                Self::extrude_rectangle(block.origin, block.size[0], block.size[1], block.size[2])
                    .and_then(|b| {
                        b.with_feature(Feature::Hole {
                            centre: [base[0], base[1], top],
                            direction: [0., 0., -1.],
                            diameter: 2. * radius,
                        })
                    })
                    .expect("a valid drilled box is a valid drawn body")
            }
            _ => self.clone(),
        }
    }

    /// Lowest and highest corners of a box holding the body and every body combined
    /// into it (generous for cuts).
    pub fn bounds(&self) -> (Point, Point) {
        let (o, s) = (self.origin(), self.size());
        let mut low = o;
        let mut high = [0, 1, 2].map(|i| o[i] + s[i]);
        for feature in self.features() {
            if let Feature::Boolean { body, .. } = feature {
                let (l, h) = body.bounds();
                for i in 0..3 {
                    low[i] = low[i].min(l[i]);
                    high[i] = high[i].max(h[i]);
                }
            }
        }
        (low, high)
    }

    fn block(&self) -> &Block {
        match self {
            Self::Box(block)
            | Self::RectPrism { block, .. }
            | Self::DrilledBox { block, .. }
            | Self::Extruded { block, .. }
            | Self::ProfileSolid { block, .. }
            | Self::Imported { block, .. }
            | Self::ImportedMesh { block, .. } => block,
        }
    }
    pub fn origin(&self) -> Point {
        self.block().origin
    }
    pub fn size(&self) -> Point {
        self.block().size
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BodyId(usize);

impl BodyId {
    /// The id as a number. It never changes while a scene is open (undo brings a
    /// deleted body back under the same number), so text can refer to bodies by it.
    pub fn number(self) -> usize {
        self.0
    }
}

#[derive(Debug)]
enum Edit {
    Add(BodyId, Body),
    Resize(BodyId, Body, Body),
    Delete {
        id: BodyId,
        body: Body,
        next: Option<BodyId>,
    },
    Texture {
        id: BodyId,
        before: Option<Texture>,
        after: Option<Texture>,
    },
    /// Sketch curves appended together, e.g. one polyline, forming one sketch.
    Sketch(SketchId, Vec<Curve>),
    /// Several edits undone and redone as one step.
    Group(Vec<Edit>),
    /// Sketch curves deleted: index (ascending), curve and its sketch.
    RemoveCurves(Vec<(usize, Curve, SketchId)>),
    /// One curve swapped for zero or more curves in the same sketch.
    ReplaceCurve {
        index: usize,
        before: Curve,
        after: Vec<Curve>,
        sketch: SketchId,
    },
    /// Motion and fit setup changed (see `Document::change_study`).
    Study {
        before: Vec<String>,
        after: Vec<String>,
    },
    /// Parameters, their links or sketch constraints changed (see
    /// `Document::change_params`).
    Params {
        before: Vec<String>,
        after: Vec<String>,
    },
    Animation { before: Animation, after: Animation },
    /// The circuit board's file changed (see `Document::replace_board`).
    Pcb {
        before: Vec<String>,
        after: Vec<String>,
    },
    /// Bodies and sketches moved between layers: (item, from, to).
    Layer {
        bodies: Vec<(BodyId, usize, usize)>,
        sketches: Vec<(SketchId, usize, usize)>,
    },
}

/// A named group of bodies and sketches that can be hidden or locked together.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub locked: bool,
}

impl Layer {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            visible: true,
            locked: false,
        }
    }
}

/// Outliner details of one body or sketch: its name, whether it is shown, and the
/// index of its layer.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemInfo {
    pub name: String,
    pub visible: bool,
    pub layer: usize,
}

/// One sketch: the curves added in one step (a polyline, a circle or an arc).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SketchId(usize);

/// Layer every new body goes on.
pub const PARTS_LAYER: usize = 0;
/// Layer every new sketch goes on.
pub const SKETCH_LAYER: usize = 1;

/// Hands out a number nobody has had before, so a document's `bodies_revision`
/// never repeats, even across documents or after undo.
fn fresh_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The revision number, kept out of `Debug` so a scene's Debug text depends on
/// its contents only.
#[derive(Clone, Copy)]
struct Revision(u64);

impl std::fmt::Debug for Revision {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}

#[derive(Debug)]
pub struct Document {
    /// Changes whenever `bodies` does (see `bodies_revision`). Debug output skips it.
    revision: Revision,
    workplanes: Vec<Workplane>,
    active_workplane: Option<usize>,
    bodies: Vec<Body>,
    // Kept in ID order: additions use the next ID and undo restores the original slot.
    ids: Vec<BodyId>,
    next_id: usize,
    /// Sketch curves, in drawing order, and the sketch each belongs to.
    curves: Vec<Curve>,
    curve_sketch: Vec<SketchId>,
    next_sketch: usize,
    /// Layers and per-item outliner details. These are view state: changing them
    /// is not an undo step, but they are saved with the scene.
    layers: Vec<Layer>,
    body_info: std::collections::HashMap<BodyId, ItemInfo>,
    sketch_info: std::collections::HashMap<SketchId, ItemInfo>,
    /// Motion Studio joints and Fit Check entries, as the app writes them (see
    /// `cad_fit::Study`). Carried through save and load; not part of undo.
    study: Vec<String>,
    /// The circuit board, as the lines of a KiCad `.kicad_pcb` file (see
    /// `cad_pcb::kicad`). Saved with the scene; empty without a board.
    pcb: Vec<String>,
    /// The schematic, as the lines of a `.cassch` file (see `cad_sch`). Saved
    /// with the scene; empty without one. The schematic keeps its own undo.
    schematic: Vec<String>,
    /// Named sizes, what they drive, and sketch constraints, as the app writes
    /// them (bodies as `#n`). Saved with the scene; part of undo.
    params: Vec<String>,
    animation: Animation,
    /// Print textures by body. Part of undo, saved with the scene.
    textures: std::collections::BTreeMap<BodyId, Texture>,
    /// In a set made for printing: how its bodies were turned from the model,
    /// so textures are laid out as they were on screen. Not saved.
    print_frame: Option<Motion>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// What each undo and redo step was, for the History panel (same order
    /// as `undo` and `redo`).
    undo_names: Vec<String>,
    redo_names: Vec<String>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            revision: Revision(fresh_revision()),
            workplanes: Vec::new(),
            active_workplane: None,
            bodies: Vec::new(),
            ids: Vec::new(),
            next_id: 0,
            curves: Vec::new(),
            curve_sketch: Vec::new(),
            next_sketch: 0,
            layers: vec![Layer::new("Parts"), Layer::new("Sketches")],
            body_info: Default::default(),
            sketch_info: Default::default(),
            study: Vec::new(),
            pcb: Vec::new(),
            schematic: Vec::new(),
            params: Vec::new(),
            animation: Animation::default(),
            textures: Default::default(),
            print_frame: None,
            undo: Vec::new(),
            redo: Vec::new(),
            undo_names: Vec::new(),
            redo_names: Vec::new(),
        }
    }
}

impl Document {
    /// Motion and fit setup lines, saved with the scene. Bodies are written as
    /// `#n`, with `n` a [`BodyId::number`].
    pub fn study(&self) -> &[String] {
        &self.study
    }

    /// Parameter, link and constraint lines, saved with the scene. Bodies are
    /// written as `#n`, with `n` a [`BodyId::number`].
    pub fn params(&self) -> &[String] {
        &self.params
    }

    /// Replace them without an undo step (loading a scene).
    pub fn set_params(&mut self, lines: Vec<String>) {
        self.params = lines;
    }

    /// Change them, and any bodies they drive, as one undo step.
    pub fn change_params(&mut self, lines: Vec<String>, bodies: Vec<(BodyId, Body)>) -> Result<(), &'static str> {
        let mut edits = Vec::new();
        if lines != self.params {
            edits.push(Edit::Params { before: self.params.clone(), after: lines });
        }
        for (id, after) in bodies {
            let index = self.index_of(id).ok_or("body no longer exists")?;
            if self.bodies[index] != after {
                edits.push(Edit::Resize(id, self.bodies[index].clone(), after));
            }
        }
        match edits.len() {
            0 => {}
            1 => self.commit(edits.pop().unwrap()),
            _ => self.commit(Edit::Group(edits)),
        }
        Ok(())
    }

    /// Replace a template's bodies and animation tracks together as one undo step.
    /// Existing IDs are retained where possible. Other bodies are left alone.
    pub fn change_template_assembly(
        &mut self,
        lines: Vec<String>,
        existing: &[BodyId],
        parts: Vec<(String, Body, Vec<AnimationKey>)>,
    ) -> Result<(), &'static str> {
        let mut unique = std::collections::HashSet::new();
        for &id in existing {
            if self.index_of(id).is_none() || !unique.insert(id) {
                return Err("A template body is missing or duplicated");
            }
        }
        let mut edits = Vec::new();
        if lines != self.params {
            edits.push(Edit::Params { before: self.params.clone(), after: lines });
        }
        let mut animation = self.animation.clone();
        for &id in existing {
            for key in self.animation.keys(id) {
                animation.remove(id, key.time_ms);
            }
        }
        let mut names = Vec::new();
        for (i, (name, body, keys)) in parts.into_iter().enumerate() {
            let id = if let Some(&id) = existing.get(i) {
                let index = self.index_of(id).unwrap();
                if self.bodies[index] != body {
                    edits.push(Edit::Resize(id, self.bodies[index].clone(), body));
                }
                id
            } else {
                let id = BodyId(self.next_id);
                self.next_id += 1;
                edits.push(Edit::Add(id, body));
                id
            };
            for key in keys {
                animation.set(id, key)?;
            }
            names.push((id, name));
        }
        // Replacements follow canonical template slots, but removals must be
        // committed in document order. Undo restores the reverse order, so
        // each saved successor is already live even when slots were reordered.
        let mut removals: Vec<_> = existing.iter().skip(names.len()).map(|&id| {
            (self.index_of(id).expect("validated template ID"), id)
        }).collect();
        removals.sort_by_key(|&(index, _)| index);
        for (index, id) in removals {
            edits.push(Edit::Delete {
                id,
                body: self.bodies[index].clone(),
                next: self.id_at(index + 1),
            });
        }
        if animation != self.animation {
            edits.push(Edit::Animation { before: self.animation.clone(), after: animation });
        }
        if !edits.is_empty() {
            self.commit(Edit::Group(edits));
            for (id, name) in names {
                let mut info = self.body_info(id);
                info.name = name;
                self.set_body_info(id, info);
            }
        }
        Ok(())
    }

    /// Change the parameter lines and swap sketch curves one for one, as one
    /// undo step (adding a sketch constraint and solving it).
    pub fn change_params_and_curves(&mut self, lines: Vec<String>, curves: Vec<(usize, Curve)>) -> Result<(), &'static str> {
        let mut edits = Vec::new();
        if lines != self.params {
            edits.push(Edit::Params { before: self.params.clone(), after: lines });
        }
        let mut curves = curves;
        // From the back, so earlier indices stay valid while undoing.
        curves.sort_by(|a, b| b.0.cmp(&a.0));
        for (index, after) in curves {
            if index >= self.curves.len() {
                return Err("No such sketch curve");
            }
            after.validate()?;
            edits.push(Edit::ReplaceCurve {
                index,
                before: self.curves[index],
                after: vec![after],
                sketch: self.curve_sketch[index],
            });
        }
        match edits.len() {
            0 => {}
            1 => self.commit(edits.pop().unwrap()),
            _ => self.commit(Edit::Group(edits)),
        }
        Ok(())
    }

    /// Replace the study without an undo step (loading a scene).
    pub fn set_study(&mut self, lines: Vec<String>) {
        self.study = lines;
    }

    /// Change the study as one undo step. Nothing happens if it's the same.
    pub fn change_study(&mut self, lines: Vec<String>) {
        if lines != self.study {
            let before = self.study.clone();
            self.commit(Edit::Study {
                before,
                after: lines,
            });
        }
    }

    /// The print texture of a body, if it has one.
    pub fn texture(&self, id: BodyId) -> Option<&Texture> {
        self.textures.get(&id)
    }

    /// Give a newly added copy the texture of its source. Not a step of its
    /// own: undoing the copy takes the body away, texture and all.
    pub fn copy_texture(&mut self, from: BodyId, to: BodyId) {
        if let Some(texture) = self.textures.get(&from).cloned() {
            self.set_texture(to, Some(texture));
        }
    }

    /// Whether any body has a print texture.
    pub fn has_textures(&self) -> bool {
        self.ids.iter().any(|id| self.textures.contains_key(id))
    }

    /// Set it without an undo step (loading a scene, building an export set).
    pub fn set_texture(&mut self, id: BodyId, texture: Option<Texture>) {
        match texture {
            Some(texture) => self.textures.insert(id, texture),
            None => self.textures.remove(&id),
        };
        self.revision = Revision(fresh_revision());
    }

    /// Change it as one undo step. Nothing happens if it's the same.
    pub fn change_texture(&mut self, id: BodyId, texture: Option<Texture>) {
        if self.index_of(id).is_some() && self.textures.get(&id) != texture.as_ref() {
            let before = self.textures.get(&id).cloned();
            self.commit(Edit::Texture {
                id,
                before,
                after: texture,
            });
        }
    }

    /// Say that the bodies of this set were turned from where they were textured.
    pub fn set_print_frame(&mut self, turned: Option<Motion>) {
        self.print_frame = turned;
    }

    /// A body on its own, keeping its name, texture and print frame.
    pub fn single(&self, id: BodyId) -> Option<Self> {
        let mut set = Self::from_bodies(vec![self.bodies[self.index_of(id)?].clone()]);
        let only = BodyId(0);
        set.body_info.insert(only, self.body_info(id));
        set.set_texture(only, self.textures.get(&id).cloned());
        set.print_frame = self.print_frame;
        Some(set)
    }

    /// A body's mesh as it is shown and printed: `mesh` with the body's texture.
    pub fn print_mesh(&self, id: BodyId, mesh: Mesh) -> Result<Mesh, String> {
        match self.textures.get(&id) {
            Some(texture) => {
                let mut mesh = mesh;
                if let Some(turned) = &self.print_frame {
                    mesh.vertices.iter_mut().for_each(|p| *p = turned.unmoved(*p));
                }
                let up = self.print_frame.as_ref().map_or([0., 0., 1.], |turned| {
                    let (tip, foot) = (turned.unmoved([0., 0., 1.]), turned.unmoved([0.; 3]));
                    std::array::from_fn(|i| tip[i] - foot[i])
                });
                let mut out = texture::apply_up(&mesh, texture, up)
                    .map_err(|e| format!("{}: {e}", self.body_info(id).name))?
                    .mesh;
                if let Some(turned) = &self.print_frame {
                    out.vertices.iter_mut().for_each(|p| *p = turned.point(*p));
                }
                Ok(out)
            }
            None => Ok(mesh),
        }
    }

    /// The circuit board's KiCad file, line by line (empty without a board).
    pub fn pcb(&self) -> &[String] {
        &self.pcb
    }

    /// Attach a circuit board's KiCad file, or remove it with an empty list.
    pub fn set_pcb(&mut self, lines: Vec<String>) {
        self.pcb = lines;
    }

    /// The schematic's `.cassch` file, line by line (empty without one).
    pub fn schematic(&self) -> &[String] {
        &self.schematic
    }

    /// Attach a schematic's `.cassch` file, or remove it with an empty list.
    pub fn set_schematic(&mut self, lines: Vec<String>) {
        self.schematic = lines;
    }

    /// The live body with this [`BodyId::number`].
    pub fn body_numbered(&self, number: usize) -> Option<BodyId> {
        let id = BodyId(number);
        self.index_of(id).map(|_| id)
    }

    pub fn animation(&self) -> &Animation {
        &self.animation
    }

    pub fn animation_mut(&mut self) -> &mut Animation {
        &mut self.animation
    }

    pub fn from_bodies(bodies: Vec<Body>) -> Self {
        Self {
            ids: (0..bodies.len()).map(BodyId).collect(),
            next_id: bodies.len(),
            bodies,
            ..Self::default()
        }
    }

    /// A document with bodies and sketch curves and an empty history. All the curves
    /// form one sketch.
    pub fn from_parts(bodies: Vec<Body>, curves: Vec<Curve>) -> Self {
        let mut doc = Self::from_bodies(bodies);
        if !curves.is_empty() {
            doc.load_sketch(curves, None);
        }
        doc
    }

    /// Add a sketch without an undo step (for loading a scene).
    pub fn load_sketch(&mut self, curves: Vec<Curve>, info: Option<ItemInfo>) -> SketchId {
        let id = SketchId(self.next_sketch);
        self.next_sketch += 1;
        self.curve_sketch.extend(curves.iter().map(|_| id));
        self.curves.extend(curves);
        if let Some(info) = info {
            self.sketch_info.insert(id, info);
        }
        id
    }

    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }
    /// Replace the layer list (for loading). At least one layer remains.
    pub fn set_layers(&mut self, layers: Vec<Layer>) {
        if !layers.is_empty() {
            self.layers = layers;
        }
    }
    pub fn add_layer(&mut self, name: &str) -> usize {
        self.layers.push(Layer::new(name));
        self.layers.len() - 1
    }
    pub fn layer_mut(&mut self, index: usize) -> Option<&mut Layer> {
        self.layers.get_mut(index)
    }

    fn layer_of(&self, layer: usize) -> &Layer {
        // Items pointing past the list fall back to the first layer.
        self.layers.get(layer).unwrap_or(&self.layers[0])
    }

    pub fn body_info(&self, id: BodyId) -> ItemInfo {
        self.body_info
            .get(&id)
            .cloned()
            .unwrap_or_else(|| ItemInfo {
                name: format!("Body {}", id.0 + 1),
                visible: true,
                layer: PARTS_LAYER,
            })
    }
    pub fn set_body_info(&mut self, id: BodyId, info: ItemInfo) {
        self.body_info.insert(id, info);
    }

    pub fn sketch_info(&self, id: SketchId) -> ItemInfo {
        self.sketch_info
            .get(&id)
            .cloned()
            .unwrap_or_else(|| ItemInfo {
                name: format!("Sketch {}", id.0 + 1),
                visible: true,
                layer: SKETCH_LAYER.min(self.layers.len() - 1),
            })
    }
    pub fn set_sketch_info(&mut self, id: SketchId, info: ItemInfo) {
        self.sketch_info.insert(id, info);
    }

    /// Sketches in drawing order, each with the indices of its curves.
    pub fn sketches(&self) -> Vec<(SketchId, Vec<usize>)> {
        let mut out: Vec<(SketchId, Vec<usize>)> = Vec::new();
        for (index, &id) in self.curve_sketch.iter().enumerate() {
            match out.last_mut() {
                Some((last, members)) if *last == id => members.push(index),
                _ => out.push((id, vec![index])),
            }
        }
        out
    }

    /// Drawn: the body itself and its layer are both visible.
    pub fn is_body_shown(&self, id: BodyId) -> bool {
        let info = self.body_info.get(&id);
        info.is_none_or(|item| item.visible)
            && self.layer_of(info.map_or(PARTS_LAYER, |item| item.layer)).visible
    }
    /// On a locked layer: drawn, but not selectable or editable.
    pub fn is_body_locked(&self, id: BodyId) -> bool {
        let layer = self.body_info.get(&id).map_or(PARTS_LAYER, |item| item.layer);
        self.layer_of(layer).locked
    }
    pub fn is_sketch_shown(&self, id: SketchId) -> bool {
        let info = self.sketch_info.get(&id);
        let layer = info.map_or(SKETCH_LAYER.min(self.layers.len() - 1), |item| item.layer);
        info.is_none_or(|item| item.visible) && self.layer_of(layer).visible
    }

    /// True when layers, names and visibility are all as a new document has them.
    pub fn outline_is_default(&self) -> bool {
        self.layers == Document::default().layers
            && self.ids.iter().all(|&id| {
                let info = self.body_info(id);
                info.visible
                    && info.layer == PARTS_LAYER
                    && info.name == format!("Body {}", id.0 + 1)
            })
            && self.sketches().iter().all(|(id, _)| {
                let info = self.sketch_info(*id);
                info.visible
                    && info.layer == SKETCH_LAYER
                    && info.name == format!("Sketch {}", id.0 + 1)
            })
    }

    /// Curves of the sketches that are shown.
    pub fn visible_curves(&self) -> Vec<Curve> {
        self.curves
            .iter()
            .zip(&self.curve_sketch)
            .filter(|(_, &id)| self.is_sketch_shown(id))
            .map(|(c, _)| *c)
            .collect()
    }

    pub fn curves(&self) -> &[Curve] {
        &self.curves
    }

    /// Append sketch curves as one undoable step.
    pub fn sketch(&mut self, curves: Vec<Curve>) -> Result<(), &'static str> {
        if curves.is_empty() {
            return Err("Nothing to add");
        }
        for curve in &curves {
            curve.validate()?;
        }
        let id = SketchId(self.next_sketch);
        self.next_sketch += 1;
        self.commit(Edit::Sketch(id, curves));
        Ok(())
    }

    pub fn bodies(&self) -> &[Body] {
        &self.bodies
    }

    /// A number that is new every time the bodies change (added, removed, edited,
    /// undone or redone). Equal numbers mean the bodies are untouched, so
    /// anything worked out from them can be reused. Not saved; not comparable
    /// between runs.
    pub fn bodies_revision(&self) -> u64 {
        self.revision.0
    }

    /// Check the saved-scene limit, counting all meshes including hidden bodies
    /// and each placed copy even when they share the same source facets.
    pub fn check_mesh_budget(&self, extra_triangles: usize) -> Result<(), &'static str> {
        let budget = MAX_SCENE_MESH_TRIANGLES.checked_sub(extra_triangles).and_then(|remaining| {
            self.bodies.iter().try_fold(remaining, |left, body| {
                left.checked_sub(body.mesh_triangle_count())
            })
        });
        budget.map(|_| ()).ok_or(
            "A scene can hold up to 500,000 STL triangles. Remove or simplify some meshes first.",
        )
    }
    pub fn id_at(&self, index: usize) -> Option<BodyId> {
        self.ids.get(index).copied()
    }
    pub fn index_of(&self, id: BodyId) -> Option<usize> {
        self.ids
            .binary_search_by_key(&id.0, |item| item.0)
            .ok()
    }

    /// The id the next added body will get, for previews of new bodies.
    pub fn next_body_id(&self) -> BodyId {
        BodyId(self.next_id)
    }

    /// The id `k` places after the next one, for previews of several new bodies.
    pub fn later_body_id(&self, k: usize) -> BodyId {
        BodyId(self.next_id + k)
    }

    /// Sketches on a locked layer can't be selected or edited.
    pub fn is_sketch_locked(&self, id: SketchId) -> bool {
        let layer = self.sketch_info.get(&id).map_or(
            SKETCH_LAYER.min(self.layers.len() - 1),
            |item| item.layer,
        );
        self.layer_of(layer).locked
    }

    pub fn add(&mut self, body: Body) {
        let id = BodyId(self.next_id);
        self.next_id += 1;
        self.commit(Edit::Add(id, body));
    }

    pub fn resize(&mut self, id: BodyId, size: Point) -> Result<(), &'static str> {
        let index = self.index_of(id).ok_or("body no longer exists")?;
        let before = &self.bodies[index];
        let after = before.resized(size)?;
        if *before != after {
            self.commit(Edit::Resize(id, before.clone(), after));
        }
        Ok(())
    }

    /// Scale an STL mesh uniformly so `axis` (0 X, 1 Y, 2 Z) measures `target_mm`.
    /// One undo step. A rejected value leaves the body untouched.
    pub fn scale_to_measured(&mut self, id: BodyId, axis: usize, target_mm: f64) -> Result<(), &'static str> {
        let index = self.index_of(id).ok_or("body no longer exists")?;
        let after = self.bodies[index].scaled_to_measured(axis, target_mm)?;
        if self.bodies[index] != after {
            let before = self.bodies[index].clone();
            self.commit(Edit::Resize(id, before, after));
            self.name_last_step("Scale to measured size");
        }
        Ok(())
    }

    /// Replace a body with an edited version as one undoable step.
    /// Change several bodies as one undo step (e.g. aligning them).
    pub fn modify_all(&mut self, changes: Vec<(BodyId, Body)>) -> Result<(), &'static str> {
        let mut edits = Vec::new();
        for (id, after) in changes {
            let index = self.index_of(id).ok_or("body no longer exists")?;
            if self.bodies[index] != after {
                edits.push(Edit::Resize(id, self.bodies[index].clone(), after));
            }
        }
        match edits.len() {
            0 => {}
            1 => self.commit(edits.pop().unwrap()),
            _ => self.commit(Edit::Group(edits)),
        }
        Ok(())
    }

    pub fn modify(&mut self, id: BodyId, after: Body) -> Result<(), &'static str> {
        let index = self.index_of(id).ok_or("body no longer exists")?;
        let before = &self.bodies[index];
        if *before != after {
            self.commit(Edit::Resize(id, before.clone(), after));
        }
        Ok(())
    }

    /// Number of edits that `undo` can revert.
    /// Replace `target` with `after` and remove `tool`, as one undoable step: the
    /// result of combining two bodies.
    pub fn combine(
        &mut self,
        target: BodyId,
        tool: BodyId,
        after: Body,
    ) -> Result<(), &'static str> {
        if target == tool {
            return Err("Pick two different bodies");
        }
        let index = self.index_of(target).ok_or("body no longer exists")?;
        let tool_index = self.index_of(tool).ok_or("body no longer exists")?;
        let edits = vec![
            Edit::Resize(target, self.bodies[index].clone(), after),
            Edit::Delete {
                id: tool,
                body: self.bodies[tool_index].clone(),
                next: self.id_at(tool_index + 1),
            },
        ];
        self.commit(Edit::Group(edits));
        Ok(())
    }

    /// Add several bodies as one undoable step (copies from a pattern).
    pub fn add_all(&mut self, bodies: Vec<Body>) -> Vec<BodyId> {
        let mut ids = Vec::new();
        let edits = bodies
            .into_iter()
            .map(|body| {
                let id = BodyId(self.next_id);
                self.next_id += 1;
                ids.push(id);
                Edit::Add(id, body)
            })
            .collect();
        self.commit(Edit::Group(edits));
        ids
    }

    /// Replace curves as one undoable step: each `(index, new curves)` swaps the curve
    /// at `index` (before any of these swaps) for zero or more curves in its sketch.
    pub fn replace_curves(&mut self, swaps: Vec<(usize, Vec<Curve>)>) -> Result<(), &'static str> {
        let mut swaps = swaps;
        // From the back, so earlier indices stay valid.
        swaps.sort_by(|a, b| b.0.cmp(&a.0));
        // Two swaps of one curve would each remember the same original and
        // leave the sketch out of step after undo.
        if swaps.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err("A sketch curve can only be replaced once per step");
        }
        let mut edits = Vec::new();
        for (index, after) in swaps {
            if index >= self.curves.len() {
                return Err("No such sketch curve");
            }
            for curve in &after {
                curve.validate()?;
            }
            edits.push(Edit::ReplaceCurve {
                index,
                before: self.curves[index],
                after,
                sketch: self.curve_sketch[index],
            });
        }
        self.commit(Edit::Group(edits));
        Ok(())
    }

    /// Replace `id` by two pieces, `first` in its place and `second` as a new body,
    /// as one undoable step.
    pub fn split(&mut self, id: BodyId, first: Body, second: Body) -> Result<BodyId, &'static str> {
        let index = self.index_of(id).ok_or("body no longer exists")?;
        let new = BodyId(self.next_id);
        self.next_id += 1;
        let edits = vec![
            Edit::Resize(id, self.bodies[index].clone(), first),
            Edit::Add(new, second),
        ];
        self.commit(Edit::Group(edits));
        self.copy_texture(id, new);
        Ok(new)
    }

    /// Replace a CAD solid with two halves and a separate pin as one edit.
    /// The original ID stays with the first half; the other two receive new IDs.
    pub fn split_with_pin(&mut self, id: BodyId, first: Body, second: Body, pin: Body) -> Result<(BodyId, BodyId), &'static str> {
        let index = self.index_of(id).ok_or("body no longer exists")?;
        if self.bodies[index].is_mesh() || [&first, &second, &pin].into_iter().any(Body::is_mesh) {
            return Err("Split with a separate pin needs CAD solids.");
        }
        let other = BodyId(self.next_id);
        let pin_id = BodyId(self.next_id + 1);
        self.next_id += 2;
        self.commit(Edit::Group(vec![
            Edit::Resize(id, self.bodies[index].clone(), first),
            Edit::Add(other, second),
            Edit::Add(pin_id, pin),
        ]));
        Ok((other, pin_id))
    }

    /// Delete sketch curves by index as one undoable step.
    pub fn remove_curves(&mut self, indices: &[usize]) -> Result<(), &'static str> {
        let mut indices = indices.to_vec();
        indices.sort_unstable();
        indices.dedup();
        if indices.is_empty() || indices.iter().any(|&i| i >= self.curves.len()) {
            return Err("No such sketch curve");
        }
        let removed = indices
            .into_iter()
            .map(|i| (i, self.curves[i], self.curve_sketch[i]))
            .collect();
        self.commit(Edit::RemoveCurves(removed));
        Ok(())
    }

    /// The sketch a curve belongs to.
    pub fn curve_sketch(&self, index: usize) -> Option<SketchId> {
        self.curve_sketch.get(index).copied()
    }

    pub fn history_depth(&self) -> usize {
        self.undo.len()
    }

    /// Move bodies and sketches to `layer` as one undoable step. Returns false
    /// when there's no such layer or nothing changes.
    pub fn move_to_layer(&mut self, bodies: &[BodyId], sketches: &[SketchId], layer: usize) -> bool {
        if layer >= self.layers.len() {
            return false;
        }
        let bodies: Vec<_> = bodies
            .iter()
            .map(|&id| (id, self.body_info(id).layer, layer))
            .filter(|&(_, from, to)| from != to)
            .collect();
        let sketches: Vec<_> = sketches
            .iter()
            .map(|&id| (id, self.sketch_info(id).layer, layer))
            .filter(|&(_, from, to)| from != to)
            .collect();
        if bodies.is_empty() && sketches.is_empty() {
            return false;
        }
        self.commit(Edit::Layer { bodies, sketches });
        true
    }

    fn put_on_layers(
        &mut self,
        bodies: &[(BodyId, usize, usize)],
        sketches: &[(SketchId, usize, usize)],
        pick: fn((usize, usize)) -> usize,
    ) {
        for &(id, from, to) in bodies {
            let mut info = self.body_info(id);
            info.layer = pick((from, to));
            self.body_info.insert(id, info);
        }
        for &(id, from, to) in sketches {
            let mut info = self.sketch_info(id);
            info.layer = pick((from, to));
            self.sketch_info.insert(id, info);
        }
    }

    /// Rebuild the circuit board as one undoable step: remove its old bodies,
    /// add the new ones, and swap its file. Returns the new bodies' ids.
    pub fn replace_board(
        &mut self,
        remove: &[BodyId],
        add: Vec<Body>,
        pcb: Vec<String>,
    ) -> Vec<BodyId> {
        let file = Edit::Pcb {
            before: self.pcb.clone(),
            after: pcb,
        };
        self.apply(&file);
        let mut edits = vec![file];
        // Applied one at a time, so each removal remembers its neighbour as it
        // is then, and undo puts them back in order.
        for &id in remove {
            let Some(index) = self.index_of(id) else {
                continue;
            };
            let edit = Edit::Delete {
                id,
                body: self.bodies[index].clone(),
                next: self.id_at(index + 1),
            };
            self.apply(&edit);
            edits.push(edit);
        }
        let mut ids = Vec::new();
        for body in add {
            let id = BodyId(self.next_id);
            self.next_id += 1;
            ids.push(id);
            let edit = Edit::Add(id, body);
            self.apply(&edit);
            edits.push(edit);
        }
        self.undo.push(Edit::Group(edits));
        self.undo_names.push("Circuit board".into());
        self.redo.clear();
        self.redo_names.clear();
        ids
    }

    pub fn delete(&mut self, id: BodyId) -> bool {
        let Some(index) = self.index_of(id) else {
            return false;
        };
        self.commit(Edit::Delete {
            id,
            body: self.bodies[index].clone(),
            next: self.id_at(index + 1),
        });
        true
    }

    fn remove(&mut self, id: BodyId) {
        let index = self.index_of(id).expect("history refers to a live body");
        self.ids.remove(index);
        self.bodies.remove(index);
        self.revision = Revision(fresh_revision());
    }

    fn replace(&mut self, id: BodyId, body: &Body) {
        let index = self.index_of(id).expect("history refers to a live body");
        self.bodies[index] = body.clone();
        self.revision = Revision(fresh_revision());
    }

    pub fn ids(&self) -> impl Iterator<Item = BodyId> + '_ {
        self.ids.iter().copied()
    }

    fn commit(&mut self, edit: Edit) {
        let name = self.describe(&edit);
        self.apply(&edit);
        self.undo.push(edit);
        self.undo_names.push(name);
        self.redo.clear();
        self.redo_names.clear();
    }

    /// A plain name for a step, from what it changed.
    fn describe(&self, edit: &Edit) -> String {
        let name = |id: BodyId| self.body_info(id).name;
        match edit {
            Edit::Add(id, _) => format!("Add {}", name(*id)),
            Edit::Resize(id, ..) => format!("Change {}", name(*id)),
            Edit::Delete { id, .. } => format!("Delete {}", name(*id)),
            Edit::Sketch(_, curves) if curves.len() == 1 => "Sketch curve".into(),
            Edit::Sketch(_, curves) => format!("Sketch, {} curves", curves.len()),
            Edit::Group(edits) => {
                let added = edits.iter().filter(|e| matches!(e, Edit::Add(..))).count();
                if added == edits.len() {
                    format!("Add {added} bodies")
                } else {
                    format!("{} changes", edits.len())
                }
            }
            Edit::RemoveCurves(removed) if removed.len() == 1 => "Delete sketch curve".into(),
            Edit::RemoveCurves(removed) => format!("Delete {} sketch curves", removed.len()),
            Edit::ReplaceCurve { .. } => "Edit sketch".into(),
            Edit::Animation { .. } => "Animation".into(),
            Edit::Study { .. } => "Motion and fit setup".into(),
            Edit::Texture { id, after, .. } => match after {
                Some(_) => format!("Texture {}", name(*id)),
                None => format!("Remove texture from {}", name(*id)),
            },
            Edit::Params { .. } => "Parameters".into(),
            Edit::Pcb { .. } => "Circuit board".into(),
            Edit::Layer { bodies, sketches } => {
                let to = bodies
                    .first()
                    .map(|b| b.2)
                    .or_else(|| sketches.first().map(|s| s.2))
                    .and_then(|layer| self.layers.get(layer))
                    .map_or("layer".into(), |l| l.name.clone());
                format!("Move to {to}")
            }
        }
    }

    /// The step names: done steps oldest first, then undone steps in the order
    /// Redo would bring them back.
    pub fn steps(&self) -> (Vec<&str>, Vec<&str>) {
        (
            self.undo_names.iter().map(String::as_str).collect(),
            self.redo_names.iter().rev().map(String::as_str).collect(),
        )
    }

    /// Give the newest step a clearer name, e.g. the tool's own message.
    pub fn name_last_step(&mut self, name: impl Into<String>) {
        let name = name.into();
        if let (Some(last), false) = (self.undo_names.last_mut(), name.trim().is_empty()) {
            *last = name.trim().to_string();
        }
    }

    /// Undo or redo until `depth` steps are done (0 is the start). Returns
    /// whether anything changed.
    pub fn jump_to(&mut self, depth: usize) -> bool {
        let mut moved = false;
        while self.undo.len() > depth && self.undo() {
            moved = true;
        }
        while self.undo.len() < depth && self.redo() {
            moved = true;
        }
        moved
    }

    fn apply(&mut self, edit: &Edit) {
        match edit {
            Edit::Add(id, body) => {
                self.ids.push(*id);
                self.bodies.push(body.clone());
                self.revision = Revision(fresh_revision());
            }
            Edit::Resize(id, _, after) => self.replace(*id, after),
            Edit::Delete { id, .. } => self.remove(*id),
            Edit::Sketch(id, curves) => {
                self.curve_sketch.extend(curves.iter().map(|_| *id));
                self.curves.extend_from_slice(curves);
            }
            Edit::Group(edits) => {
                for edit in edits {
                    self.apply(edit);
                }
            }
            Edit::RemoveCurves(removed) => {
                for &(index, ..) in removed.iter().rev() {
                    self.curves.remove(index);
                    self.curve_sketch.remove(index);
                }
            }
            Edit::Animation { after, .. } => self.animation = after.clone(),
            Edit::Study { after, .. } => self.study = after.clone(),
            Edit::Texture { id, after, .. } => self.set_texture(*id, after.clone()),
            Edit::Params { after, .. } => self.params = after.clone(),
            Edit::Pcb { after, .. } => self.pcb = after.clone(),
            Edit::Layer { bodies, sketches } => self.put_on_layers(bodies, sketches, |(_, to)| to),
            Edit::ReplaceCurve {
                index,
                after,
                sketch,
                ..
            } => {
                self.curves.remove(*index);
                self.curve_sketch.remove(*index);
                for (k, curve) in after.iter().enumerate() {
                    self.curves.insert(index + k, *curve);
                    self.curve_sketch.insert(index + k, *sketch);
                }
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(edit) = self.undo.pop() else {
            return false;
        };
        self.revert(&edit);
        self.redo.push(edit);
        let name = self.undo_names.pop().unwrap_or_default();
        self.redo_names.push(name);
        true
    }

    fn revert(&mut self, edit: &Edit) {
        match edit {
            Edit::Add(id, _) => self.remove(*id),
            Edit::Delete { id, body, next } => {
                let index = next.map_or(self.ids.len(), |next| {
                    self.index_of(next).expect("live successor")
                });
                self.ids.insert(index, *id);
                self.bodies.insert(index, body.clone());
                self.revision = Revision(fresh_revision());
            }
            Edit::Resize(id, before, _) => self.replace(*id, before),
            Edit::Animation { before, .. } => self.animation = before.clone(),
            Edit::Study { before, .. } => self.study = before.clone(),
            Edit::Texture { id, before, .. } => self.set_texture(*id, before.clone()),
            Edit::Params { before, .. } => self.params = before.clone(),
            Edit::Pcb { before, .. } => self.pcb = before.clone(),
            Edit::Layer { bodies, sketches } => self.put_on_layers(bodies, sketches, |(from, _)| from),
            // Curves are only ever appended, so the last ones are this edit's.
            Edit::Sketch(_, curves) => {
                let keep = self.curves.len() - curves.len();
                self.curves.truncate(keep);
                self.curve_sketch.truncate(keep);
            }
            Edit::Group(edits) => {
                for edit in edits.iter().rev() {
                    self.revert(edit);
                }
            }
            Edit::RemoveCurves(removed) => {
                for &(index, curve, sketch) in removed {
                    self.curves.insert(index, curve);
                    self.curve_sketch.insert(index, sketch);
                }
            }
            Edit::ReplaceCurve {
                index,
                before,
                after,
                sketch,
            } => {
                for _ in 0..after.len() {
                    self.curves.remove(*index);
                    self.curve_sketch.remove(*index);
                }
                self.curves.insert(*index, *before);
                self.curve_sketch.insert(*index, *sketch);
            }
        }
    }

    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.redo.pop() else {
            return false;
        };
        self.apply(&edit);
        self.undo.push(edit);
        let name = self.redo_names.pop().unwrap_or_default();
        self.undo_names.push(name);
        true
    }
}

/// Index into the face table of one evaluated body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaceId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    Plane,
    Cylinder { radius: f64 },
    Other,
}

#[derive(Clone, Debug)]
pub struct Mesh {
    pub faces: Vec<Surface>,
    pub triangle_faces: Vec<FaceId>,
    pub vertices: Vec<Point>,
    /// Zero-based indices, outward counter-clockwise winding.
    pub triangles: Vec<[usize; 3]>,
}

/// Display and exchange consume this boundary independently of document history.
pub trait Tessellator {
    fn tessellate(&self, body: &Body) -> Mesh;

    /// The mesh behind a shared pointer. Kernels that cache meshes return the same
    /// pointer for the same shape, which lets the viewport reuse its GPU copy.
    fn shared_mesh(&self, body: &Body) -> std::rc::Rc<Mesh> {
        std::rc::Rc::new(self.tessellate(body))
    }
}
pub struct BoxKernel;
impl Tessellator for BoxKernel {
    fn tessellate(&self, body: &Body) -> Mesh {
        if let Some(cutter) = body.cutter() {
            return bore::mesh(body, cutter);
        }
        let [x, y, z] = body.origin();
        let [w, d, h] = body.size();
        let vertices = vec![
            [x, y, z],
            [x + w, y, z],
            [x + w, y + d, z],
            [x, y + d, z],
            [x, y, z + h],
            [x + w, y, z + h],
            [x + w, y + d, z + h],
            [x, y + d, z + h],
        ];
        let triangles = vec![
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ];
        Mesh {
            faces: vec![Surface::Plane; 6],
            triangle_faces: (0..6).flat_map(|i| [FaceId(i); 2]).collect(),
            vertices,
            triangles,
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn combining_two_bodies_is_one_undo_step() {
        let a = Body::new([0.; 3], [10.; 3]).unwrap();
        let b = Body::new([5., 0., 0.], [10.; 3]).unwrap();
        let mut doc = Document::from_bodies(vec![a.clone(), b.clone()]);
        let ids: Vec<BodyId> = doc.ids().collect();
        let joined = a
            .drawn()
            .with_feature(Feature::Boolean {
                op: BooleanOp::Union,
                body: Box::new(b.clone()),
            })
            .unwrap();
        assert!(doc.combine(ids[0], ids[0], joined.clone()).is_err());
        doc.combine(ids[0], ids[1], joined.clone()).unwrap();
        assert_eq!(doc.bodies(), std::slice::from_ref(&joined));
        let (low, high) = joined.bounds();
        assert_eq!((low, high), ([0.; 3], [15., 10., 10.]));
        assert!(doc.undo());
        assert_eq!(doc.bodies(), &[a, b]);
        assert_eq!(doc.ids().collect::<Vec<_>>(), ids);
        assert!(doc.redo());
        assert_eq!(doc.bodies(), &[joined]);
    }

    use super::*;

    #[test]
    fn bodies_revision_changes_with_every_change_to_the_bodies() {
        let body = Body::new([0.; 3], [2.; 3]).unwrap();
        let mut doc = Document::from_bodies(vec![body.clone()]);
        let other = Document::from_bodies(vec![body.clone()]);
        assert_ne!(doc.bodies_revision(), other.bodies_revision());
        let mut seen = vec![doc.bodies_revision()];
        let step = |doc: &Document, seen: &mut Vec<u64>| {
            let now = doc.bodies_revision();
            assert!(!seen.contains(&now), "revision repeated");
            seen.push(now);
        };
        doc.add(body.clone());
        step(&doc, &mut seen);
        let id = doc.ids().next().unwrap();
        assert!(doc.delete(id));
        step(&doc, &mut seen);
        assert!(doc.undo());
        step(&doc, &mut seen);
        assert!(doc.redo());
        step(&doc, &mut seen);
        // Nothing to undo or look at: the number stays put.
        let before = doc.bodies_revision();
        let _ = doc.bodies();
        assert_eq!(doc.bodies_revision(), before);
    }

    #[test]
    fn template_removals_undo_in_document_order_even_when_slots_are_reordered() {
        let bodies: Vec<_> = (0..5).map(|i| Body::new([i as f64 * 10., 0., 0.], [5.; 3]).unwrap()).collect();
        let mut doc = Document::from_bodies(bodies.clone());
        let ids: Vec<_> = doc.ids().collect();
        // Canonical slot order is deliberately different from drawing order.
        let names = ["GRIDHAUS carcass", "GRIDHAUS drawer 1", "GRIDHAUS drawer 3", "GRIDHAUS drawer 2", "Independent part"];
        let layer = doc.add_layer("Protected parts");
        for (i, id) in ids.iter().copied().enumerate() {
            doc.set_body_info(id, ItemInfo { name: names[i].into(), visible: i != 4, layer: if i == 4 { layer } else { PARTS_LAYER } });
            doc.animation_mut().set(id, AnimationKey { time_ms: 1000, pose: AnimationPose { offset: [i as f64, 0., 0.], angles: [0.; 3] } }).unwrap();
        }
        let reference = format!("motion #{} slide 1 0 0 5", ids[4].number());
        let before_params = vec!["value drawers 3".into(), reference.clone()];
        let after_params = vec!["value drawers 1".into(), reference];
        doc.set_params(before_params.clone());
        let original_info: Vec<_> = ids.iter().map(|id| doc.body_info(*id)).collect();
        let original_animation = doc.animation().clone();
        let canonical = [ids[0], ids[1], ids[3], ids[2]];
        let parts = (0..2).map(|i| (names[i].into(), bodies[i].clone(), doc.animation().keys(ids[i]).to_vec())).collect();
        doc.change_template_assembly(after_params.clone(), &canonical, parts).unwrap();
        let after_ids = [ids[0], ids[1], ids[4]];
        let after_bodies = doc.bodies().to_vec();
        let after_animation = doc.animation().clone();
        assert_eq!(doc.ids().collect::<Vec<_>>(), after_ids);
        assert_eq!(doc.body_info(ids[4]), original_info[4]);
        assert_eq!(doc.history_depth(), 1);
        assert!(doc.undo());
        assert_eq!(doc.ids().collect::<Vec<_>>(), ids);
        assert_eq!(doc.bodies(), bodies.as_slice());
        assert_eq!(ids.iter().map(|id| doc.body_info(*id)).collect::<Vec<_>>(), original_info);
        assert_eq!(doc.animation(), &original_animation);
        assert_eq!(doc.params(), before_params.as_slice());
        assert!(doc.redo());
        assert_eq!(doc.ids().collect::<Vec<_>>(), after_ids);
        assert_eq!(doc.bodies(), after_bodies.as_slice());
        assert_eq!(doc.animation(), &after_animation);
        assert_eq!(doc.params(), after_params.as_slice());
    }

    #[test]
    fn body_lookup_keeps_stable_ids_through_delete_undo_redo_and_add() {
        let body = Body::new([0.; 3], [2.; 3]).unwrap();
        let mut doc = Document::from_bodies(vec![body.clone(); 32]);
        let a = doc.id_at(3).unwrap();
        let b = doc.id_at(4).unwrap();
        let check = |doc: &Document| {
            for (index, id) in doc.ids().enumerate() {
                assert_eq!(doc.index_of(id), Some(index));
                assert_eq!(doc.body_numbered(id.number()), Some(id));
            }
        };
        check(&doc);
        assert!(doc.delete(a));
        assert_eq!(doc.index_of(a), None);
        assert_eq!(doc.body_numbered(a.number()), None);
        assert_eq!(doc.index_of(b), Some(3));
        check(&doc);
        assert!(doc.undo());
        assert_eq!(doc.index_of(b), Some(4));
        check(&doc);
        assert!(doc.redo());
        doc.add(body);
        check(&doc);
    }

    #[test]
    fn visibility_and_lock_respect_default_and_explicit_layers() {
        let body = Body::new([0.; 3], [2.; 3]).unwrap();
        let mut doc = Document::from_parts(
            vec![body; 2],
            vec![Curve::Line { a: [0.; 3], b: [1., 0., 0.] }],
        );
        let a = doc.id_at(0).unwrap();
        let b = doc.id_at(1).unwrap();
        let sketch = doc.sketches()[0].0;
        let layer = doc.add_layer("Hardware");
        let info = ItemInfo { name: "Plate".into(), visible: true, layer };
        doc.set_body_info(b, info.clone());
        doc.set_sketch_info(sketch, info);
        doc.layer_mut(PARTS_LAYER).unwrap().visible = false;
        doc.layer_mut(layer).unwrap().locked = true;
        assert!(!doc.is_body_shown(a));
        assert!(doc.is_body_shown(b));
        assert!(!doc.is_body_locked(a));
        assert!(doc.is_body_locked(b));
        assert!(doc.is_sketch_shown(sketch));
        assert!(doc.is_sketch_locked(sketch));
        doc.layer_mut(layer).unwrap().visible = false;
        assert!(!doc.is_body_shown(b));
        assert!(!doc.is_sketch_shown(sketch));
        doc.set_body_info(a, ItemInfo { name: "Hidden plate".into(), visible: false, layer });
        doc.layer_mut(layer).unwrap().visible = true;
        assert!(!doc.is_body_shown(a));
    }

    #[test]
    fn steps_have_names_and_jumping_walks_the_history() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
        let id = doc.id_at(0).unwrap();
        doc.modify(id, Body::new([0.; 3], [2.; 3]).unwrap()).unwrap();
        doc.name_last_step("Extrude 2 mm");
        doc.add(Body::new([5., 0., 0.], [1.; 3]).unwrap());
        assert_eq!(doc.steps().0, ["Add Body 1", "Extrude 2 mm", "Add Body 2"]);
        assert!(doc.jump_to(1));
        assert_eq!(doc.bodies().len(), 1);
        assert_eq!(doc.bodies()[0].size(), [1.; 3]);
        assert_eq!(doc.steps(), (vec!["Add Body 1"], vec!["Extrude 2 mm", "Add Body 2"]));
        assert!(doc.jump_to(3));
        assert_eq!(doc.bodies().len(), 2);
        assert!(!doc.jump_to(3));
        doc.jump_to(0);
        assert!(doc.bodies().is_empty());
        // Something new after jumping back drops the undone steps.
        doc.add(Body::new([0.; 3], [3.; 3]).unwrap());
        assert_eq!(doc.steps(), (vec!["Add Body 3"], vec![]));
    }

    #[test]
    fn moving_to_a_layer_is_one_undo_step() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
        doc.add(Body::new([5., 0., 0.], [1.; 3]).unwrap());
        let ids: Vec<_> = doc.ids().collect();
        let layer = doc.add_layer("Hardware");
        assert!(doc.move_to_layer(&ids, &[], layer));
        assert!(ids.iter().all(|&id| doc.body_info(id).layer == layer));
        assert!(!doc.move_to_layer(&ids, &[], layer), "already there");
        assert!(!doc.move_to_layer(&ids, &[], 99), "no such layer");
        doc.undo();
        assert!(ids.iter().all(|&id| doc.body_info(id).layer == PARTS_LAYER));
        doc.redo();
        assert!(ids.iter().all(|&id| doc.body_info(id).layer == layer));
    }
    #[test]
    fn invalid_extents_are_rejected() {
        for v in [0., -2., f64::NAN, f64::INFINITY] {
            assert!(Body::new([0.; 3], [v; 3]).is_err());
        }
        assert!(Body::new([1e300; 3], [1.; 3]).is_err());
    }

    #[test]
    fn layers_hide_and_lock_bodies_and_sketches() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
        doc.add(Body::new([3.; 3], [1.; 3]).unwrap());
        doc.sketch(vec![
            Curve::Line {
                a: [0.; 3],
                b: [1., 0., 0.],
            },
            Curve::Line {
                a: [1., 0., 0.],
                b: [1., 1., 0.],
            },
        ])
        .unwrap();
        doc.sketch(vec![Curve::Circle {
            centre: [5.; 3],
            normal: [0., 0., 1.],
            radius: 1.,
        }])
        .unwrap();
        let (a, b) = (doc.id_at(0).unwrap(), doc.id_at(1).unwrap());
        assert_eq!(doc.layers().len(), 2);
        assert_eq!(doc.body_info(b).name, "Body 2");
        let sketches = doc.sketches();
        assert_eq!(sketches.len(), 2);
        assert_eq!(sketches[0].1, vec![0, 1]);
        assert_eq!(doc.sketch_info(sketches[1].0).layer, SKETCH_LAYER);
        // Hide one body directly, then the whole sketch layer.
        let mut info = doc.body_info(a);
        info.visible = false;
        doc.set_body_info(a, info);
        assert!(!doc.is_body_shown(a) && doc.is_body_shown(b));
        doc.layer_mut(SKETCH_LAYER).unwrap().visible = false;
        assert!(doc.visible_curves().is_empty());
        doc.layer_mut(SKETCH_LAYER).unwrap().visible = true;
        assert_eq!(doc.visible_curves().len(), 3);
        // A new layer, locked, holding body B.
        let brackets = doc.add_layer("Brackets");
        let mut info = doc.body_info(b);
        info.layer = brackets;
        doc.set_body_info(b, info);
        doc.layer_mut(brackets).unwrap().locked = true;
        assert!(doc.is_body_shown(b) && doc.is_body_locked(b) && !doc.is_body_locked(a));
        // Visibility is not history; undoing the circle keeps the polyline's sketch.
        assert!(doc.undo());
        assert_eq!(doc.sketches().len(), 1);
        assert_eq!(doc.curves().len(), 2);
        assert!(doc.redo());
        assert_eq!(doc.sketches().len(), 2);
    }

    #[test]
    fn branching_clears_redo() {
        let mut doc = Document::default();
        let body = Body::new([0.; 3], [1.; 3]).unwrap();
        doc.add(body.clone());
        assert!(doc.undo() && doc.redo() && doc.undo());
        doc.add(body);
        assert!(!doc.redo());
        assert_eq!(doc.bodies().len(), 1);
    }

    #[test]
    fn resize_and_delete_replay_by_body_id() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
        doc.add(Body::new([3.; 3], [2.; 3]).unwrap());
        let a = doc.id_at(0).unwrap();
        let b = doc.id_at(1).unwrap();
        let check = |doc: &Document, a_exists, b_size| {
            assert_eq!(doc.index_of(a).is_some(), a_exists);
            assert_eq!(doc.bodies()[doc.index_of(b).unwrap()].size(), b_size);
        };
        doc.resize(b, [4.; 3]).unwrap();
        check(&doc, true, [4.; 3]);
        assert!(doc.delete(a));
        check(&doc, false, [4.; 3]);
        assert!(doc.undo());
        check(&doc, true, [4.; 3]);
        assert_eq!(doc.id_at(0), Some(a));
        assert!(doc.undo());
        check(&doc, true, [2.; 3]);
        assert!(doc.redo());
        check(&doc, true, [4.; 3]);
        assert!(doc.redo());
        check(&doc, false, [4.; 3]);
    }

    #[test]
    fn replacing_one_curve_twice_is_refused_and_leaves_history_alone() {
        let line = |x: f64| Curve::Line { a: [0.; 3], b: [x, 0., 0.] };
        let mut doc = Document::default();
        doc.sketch(vec![line(1.), line(2.)]).unwrap();
        let depth = doc.history_depth();
        assert!(doc
            .replace_curves(vec![(0, vec![line(3.)]), (0, vec![line(4.), line(5.)])])
            .is_err());
        assert_eq!(doc.history_depth(), depth);
        assert_eq!(doc.curves(), &[line(1.), line(2.)]);
        doc.replace_curves(vec![(0, vec![line(3.)]), (1, vec![])]).unwrap();
        assert!(doc.undo());
        assert_eq!(doc.curves(), &[line(1.), line(2.)]);
    }

    #[test]
    fn oriented_closed_mesh_has_expected_volume() {
        use std::collections::BTreeMap;
        let mesh = BoxKernel.tessellate(&Body::new([1., 2., 3.], [2., 3., 4.]).unwrap());
        let mut edges = BTreeMap::new();
        let mut volume6 = 0.;
        for [i, j, k] in mesh.triangles {
            for (a, b) in [(i, j), (j, k), (k, i)] {
                *edges.entry((a, b)).or_insert(0usize) += 1;
            }
            let [a, b, c] = [i, j, k].map(|n| mesh.vertices[n]);
            volume6 += a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]);
        }
        assert!(edges
            .iter()
            .all(|(&(a, b), &n)| n == 1 && edges.get(&(b, a)) == Some(&1)));
        assert_eq!(volume6 / 6., 24.);
    }
}
