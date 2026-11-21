//! Open CASCADE adapter. OCCT handles never leave this crate: callers get
//! [`Solid`] values that own their shape, [`ShapeFacts`] read from the B-rep, and
//! plain [`cad_model::Mesh`] triangles.
//!
//! [`OcctKernel`] evaluates document bodies. A drilled box becomes an OCCT box minus
//! an OCCT cylinder. The result is cached by the body's exact parameters, so redraws,
//! picking, OBJ export and undo back to an earlier shape do not rerun the Boolean.
//! Boxes also retain an exact shape and expose the six faces of their compact mesh.
mod ffi;

use cad_model::{
    Body, BooleanOp, BoxKernel, Curve, FaceId, Feature, Mesh, Point, Profile, ProfileSolid,
    Surface, Tessellator,
};
use cxx::UniquePtr;
use ffi::bridge;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

pub use bridge::{CylinderFace, ShapeFacts};

/// An exact Open CASCADE shape. Dropping it releases the C++ handle.
pub struct Solid(UniquePtr<bridge::TopoDS_Shape>);

impl Solid {
    pub fn cuboid(origin: Point, size: Point) -> Result<Self, String> {
        check("box", &origin, &size)?;
        let ([x, y, z], [w, d, h]) = (origin, size);
        Self::wrap(bridge::make_box(x, y, z, w, d, h))
    }

    /// A cylinder along +Z whose base circle is centred at `base`.
    pub fn z_cylinder(base: Point, radius: f64, length: f64) -> Result<Self, String> {
        check("cylinder", &base, &[radius, length])?;
        let [x, y, z] = base;
        Self::wrap(bridge::make_cylinder(x, y, z, radius, length))
    }

    /// A cylinder whose base circle is centred at `base`, along unit `axis`.
    pub fn axis_cylinder(
        base: Point,
        axis: Point,
        radius: f64,
        length: f64,
    ) -> Result<Self, String> {
        check("cylinder", &[base, axis].concat(), &[radius, length])?;
        let ([x, y, z], [dx, dy, dz]) = (base, axis);
        Self::wrap(bridge::make_axis_cylinder(
            x, y, z, dx, dy, dz, radius, length,
        ))
    }

    /// Round the straight edge running between `start` and `end`. The input is unchanged.
    pub fn fillet(&self, start: Point, end: Point, radius: f64) -> Result<Self, String> {
        check("fillet", &[start, end].concat(), &[radius])?;
        let ([x1, y1, z1], [x2, y2, z2]) = (start, end);
        Self::wrap(bridge::fillet_edge(&self.0, x1, y1, z1, x2, y2, z2, radius))
    }

    /// Bevel the straight edge between two points by `distance` on both faces.
    pub fn chamfer(&self, start: Point, end: Point, distance: f64) -> Result<Self, String> {
        check("chamfer", &[start, end].concat(), &[distance])?;
        let ([x1, y1, z1], [x2, y2, z2]) = (start, end);
        Self::wrap(bridge::chamfer_edge(
            &self.0, x1, y1, z1, x2, y2, z2, distance,
        ))
    }

    /// Hollow inward to `thickness`, opening the flat face through `point` that
    /// faces along `normal`.
    pub fn shell(&self, point: Point, normal: Point, thickness: f64) -> Result<Self, String> {
        check("shell", &[point, normal].concat(), &[thickness])?;
        let ([px, py, pz], [nx, ny, nz]) = (point, normal);
        Self::wrap(bridge::shell_solid(
            &self.0, px, py, pz, nx, ny, nz, thickness,
        ))
    }

    /// Sweep the flat face through `point` facing `normal` out (or in) by `distance`.
    pub fn push(&self, point: Point, normal: Point, distance: f64) -> Result<Self, String> {
        check("push", &[point, normal].concat(), &[distance.abs()])?;
        let ([px, py, pz], [nx, ny, nz]) = (point, normal);
        Self::wrap(bridge::push_face(&self.0, px, py, pz, nx, ny, nz, distance))
    }

    /// Fillet (or chamfer) several straight edges together.
    pub fn round(&self, edges: &[[Point; 2]], size: f64, bevel: bool) -> Result<Self, String> {
        let ends: Vec<f64> = edges.iter().flat_map(|[a, b]| [*a, *b].concat()).collect();
        check("edges", &ends, &[size])?;
        Self::wrap(bridge::round_edges(&self.0, &ends, size, bevel))
    }

    /// A copy placed by a matrix and shift.
    pub fn placed(&self, placement: &cad_model::Placement) -> Result<Self, String> {
        Self::wrap(bridge::transform(&self.0, placement))
    }

    /// The solid stored as STEP text in an imported body.
    pub fn from_step_text(text: &str) -> Result<Self, String> {
        Self::wrap(bridge::step_text_shape(text))
    }

    /// Every solid in a STEP file, as one shape, in millimetres.
    pub fn read_step(path: &std::path::Path) -> Result<Self, String> {
        Self::wrap(bridge::read_step(&path.to_string_lossy()))
    }

    /// Physical edges from the B-rep topology (cylinder seams excluded).
    pub fn edges(&self) -> Result<Vec<Edge>, String> {
        let edges = bridge::list_edges(&self.0).map_err(|e| e.to_string())?;
        Ok(edges
            .iter()
            .map(|edge| Edge {
                kind: match edge.kind {
                    bridge::EdgeType::Line => EdgeKind::Line,
                    bridge::EdgeType::Circle => EdgeKind::Circle,
                    _ => EdgeKind::Other,
                },
                points: edge
                    .points
                    .chunks_exact(3)
                    .map(|p| [p[0], p[1], p[2]])
                    .collect(),
            })
            .collect())
    }

    /// A closed sketch profile swept by `vector` (mm).
    pub fn profile_prism(profile: &Profile, vector: Point) -> Result<Self, String> {
        profile.validate().map_err(str::to_owned)?;
        let [dx, dy, dz] = vector;
        Self::wrap(bridge::make_profile_prism(
            &segments(&profile.curves),
            dx,
            dy,
            dz,
        ))
    }

    fn profile_solid(recipe: &ProfileSolid) -> Result<Self, String> {
        match recipe {
            ProfileSolid::Revolve {
                profile,
                axis_start,
                axis_end,
                degrees,
            } => Self::wrap(bridge::make_profile_revolve(
                &segments(&profile.curves),
                &[*axis_start, *axis_end].concat(),
                *degrees,
            )),
            ProfileSolid::Sweep { profile, path } => Self::wrap(bridge::make_profile_sweep(
                &segments(&profile.curves),
                &segments(path),
            )),
            ProfileSolid::Loft { sections } => {
                let outlines: Vec<_> = sections.iter().map(|p| segments(&p.curves)).collect();
                let lengths: Vec<_> = outlines.iter().map(Vec::len).collect();
                Self::wrap(bridge::make_profile_loft(&outlines.concat(), &lengths))
            }
        }
    }

    /// Boolean union. The inputs are left unchanged.
    pub fn fuse(&self, other: &Solid) -> Result<Self, String> {
        Self::wrap(bridge::fuse(&self.0, &other.0))
    }

    /// Boolean intersection. The inputs are left unchanged.
    pub fn common(&self, other: &Solid) -> Result<Self, String> {
        Self::wrap(bridge::common(&self.0, &other.0))
    }

    /// The same solid with faces on one surface merged, so no seams are left.
    pub fn unified(&self) -> Result<Self, String> {
        Self::wrap(bridge::unify(&self.0))
    }

    /// Boolean subtraction. The inputs are left unchanged.
    pub fn cut(&self, tool: &Solid) -> Result<Self, String> {
        Self::wrap(bridge::cut(&self.0, &tool.0))
    }

    pub fn facts(&self) -> Result<ShapeFacts, String> {
        bridge::inspect(&self.0).map_err(|e| e.to_string())
    }

    pub fn tessellate(&self, tolerance: Tolerance) -> Result<TriMesh, String> {
        let data = bridge::tessellate(&self.0, tolerance.linear, tolerance.angular)
            .map_err(|e| e.to_string())?;
        let vertices = data
            .positions
            .chunks_exact(3)
            .map(|p| [p[0], p[1], p[2]])
            .collect();
        let triangles = data
            .triangles
            .chunks_exact(3)
            .map(|t| [t[0] as usize, t[1] as usize, t[2] as usize])
            .collect();
        let planes = data
            .faces
            .iter()
            .map(|face| {
                (face.kind == bridge::SurfaceType::Plane).then_some(Plane {
                    origin: [face.px, face.py, face.pz],
                    normal: [face.nx, face.ny, face.nz],
                })
            })
            .collect();
        Ok(TriMesh {
            planes,
            mesh: Mesh {
                faces: data
                    .faces
                    .iter()
                    .map(|face| match face.kind {
                        bridge::SurfaceType::Plane => Surface::Plane,
                        bridge::SurfaceType::Cylinder => Surface::Cylinder {
                            radius: face.radius,
                        },
                        _ => Surface::Other,
                    })
                    .collect(),
                triangle_faces: data
                    .triangle_faces
                    .iter()
                    .map(|&id| FaceId(id as usize))
                    .collect(),
                vertices,
                triangles,
            },
            manifold: data.manifold,
            unmatched_edges: data.unmatched_edges as usize,
            overused_edges: data.overused_edges as usize,
            collapsed_edges: data.collapsed_edges as usize,
        })
    }

    fn wrap(
        result: Result<UniquePtr<bridge::TopoDS_Shape>, cxx::Exception>,
    ) -> Result<Self, String> {
        match result {
            Ok(shape) if !shape.is_null() => Ok(Self(shape)),
            Ok(_) => Err("Open CASCADE returned no shape".into()),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// A profile as the bridge's segment list: 10 numbers per curve.
fn segments(curves: &[Curve]) -> Vec<f64> {
    let mut out = Vec::new();
    for curve in curves {
        let (kind, values): (f64, [Point; 3]) = match *curve {
            Curve::Line { a, b } => (0., [a, b, [0.; 3]]),
            Curve::Arc { start, end, .. } => {
                // Any point strictly inside the arc fixes it; use the middle sample.
                let samples = curve.samples();
                (1., [start, samples[samples.len() / 2], end])
            }
            Curve::Circle {
                centre,
                normal,
                radius,
            } => (2., [centre, normal, [radius, 0., 0.]]),
        };
        out.push(kind);
        out.extend(values.iter().flatten());
    }
    out
}

/// Exact numbers of a profile and distance, for the evaluation cache key.
fn profile_numbers(profile: &Profile, distance: f64) -> Vec<f64> {
    let mut out = vec![
        profile.normal[0],
        profile.normal[1],
        profile.normal[2],
        distance,
    ];
    for curve in &profile.curves {
        match *curve {
            Curve::Line { a, b } => out.extend([[0.; 3], a, b].concat()),
            Curve::Arc {
                centre,
                normal,
                start,
                end,
            } => out.extend([[1., 0., 0.], centre, normal, start, end].concat()),
            Curve::Circle {
                centre,
                normal,
                radius,
            } => out.extend([[2., 0., 0.], centre, normal, [radius, 0., 0.]].concat()),
        }
    }
    out
}

/// OCCT accepts a zero or NaN radius and returns an invalid shape without an
/// exception, so reject such input before it reaches the kernel.
fn check(what: &str, position: &[f64], lengths: &[f64]) -> Result<(), String> {
    if position.iter().all(|v| v.is_finite()) && lengths.iter().all(|v| v.is_finite() && *v > 0.0) {
        Ok(())
    } else {
        Err(format!(
            "{what} needs finite coordinates and positive dimensions"
        ))
    }
}

/// Mesh chord tolerances: maximum distance from the surface in millimetres and
/// maximum angle between neighbouring facets in radians.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tolerance {
    pub linear: f64,
    pub angular: f64,
}

impl Default for Tolerance {
    fn default() -> Self {
        Self {
            linear: 0.005,
            angular: 0.1,
        }
    }
}

/// Triangles welded at 1e-8 mm, plus the mesh's own edge check. A valid solid can
/// still give a non-manifold mesh, e.g. where a bore touches a wall along a line.
#[derive(Clone, Debug)]
pub struct TriMesh {
    pub mesh: Mesh,
    /// For each face of `mesh.faces`: its plane if the face is planar.
    pub planes: Vec<Option<Plane>>,
    pub manifold: bool,
    pub unmatched_edges: usize,
    pub overused_edges: usize,
    pub collapsed_edges: usize,
}

/// A planar face: a point on it and its outward unit normal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub origin: Point,
    pub normal: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    Line,
    Circle,
    Other,
}

/// A topological edge. Lines carry their two end points; curves are sampled.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub kind: EdgeKind,
    pub points: Vec<Point>,
}

/// A body evaluated by Open CASCADE: the retained solid, its facts, mesh and edges.
pub struct Evaluated {
    pub solid: Solid,
    pub facts: ShapeFacts,
    pub mesh: TriMesh,
    pub edges: Vec<Edge>,
}

#[derive(PartialEq, Eq, Hash)]
struct RecipeKey {
    origin: [u64; 3],
    size: [u64; 3],
    through: Option<[u64; 3]>,
    extrusion: Option<u64>,
    profile: Vec<u64>,
    features: Vec<u64>,
    /// For imported bodies: a hash of the STEP text and the placement.
    import: Vec<u64>,
}

/// Every number of a recipe, nested bodies included, as one flat list.
fn recipe_bits(body: &Body) -> Vec<u64> {
    let key = recipe(body);
    let mut out = Vec::new();
    for part in [
        key.origin.to_vec(),
        key.size.to_vec(),
        key.through.map(|t| t.to_vec()).unwrap_or_default(),
        key.extrusion.into_iter().collect(),
        key.profile,
        key.features,
        key.import,
    ] {
        out.push(part.len() as u64);
        out.extend(part);
    }
    out
}

fn recipe(body: &Body) -> RecipeKey {
    let through = match body {
        Body::DrilledBox { hole, .. } => {
            let [u, v] = hole.centre();
            Some([u, v, hole.radius()].map(f64::to_bits))
        }
        _ => None,
    };
    let import = match body {
        Body::Imported {
            step, placement, ..
        } => {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            step.hash(&mut hasher);
            std::iter::once(hasher.finish())
                .chain(placement.iter().map(|v| v.to_bits()))
                .collect()
        }
        _ => Vec::new(),
    };
    RecipeKey {
        import,
        origin: body.origin().map(f64::to_bits),
        size: body.size().map(f64::to_bits),
        through,
        extrusion: body.extrusion().map(|(_, h)| h.to_bits()),
        profile: match body.profile_solid() {
            Some(ProfileSolid::Revolve {
                profile,
                axis_start,
                axis_end,
                degrees,
            }) => [
                vec![-1.],
                axis_start.to_vec(),
                axis_end.to_vec(),
                profile_numbers(profile, *degrees),
            ]
            .concat(),
            Some(ProfileSolid::Sweep { profile, path }) => {
                let section = profile_numbers(profile, 0.);
                // Curve geometry is stored losslessly. The normal slot is unused for an open path.
                let spine = Profile {
                    curves: path.clone(),
                    normal: [0.; 3],
                };
                [
                    vec![-3., section.len() as f64],
                    section,
                    profile_numbers(&spine, 0.),
                ]
                .concat()
            }
            Some(ProfileSolid::Loft { sections }) => {
                let mut out = vec![-2.];
                for profile in sections {
                    let values = profile_numbers(profile, 0.);
                    out.push(values.len() as f64);
                    out.extend(values);
                }
                out
            }
            None => body
                .profile()
                .map(|(p, d)| profile_numbers(p, d))
                .unwrap_or_default(),
        }
        .into_iter()
        .map(f64::to_bits)
        .collect(),
        features: body
            .features()
            .iter()
            .flat_map(|feature| match feature {
                Feature::Hole {
                    centre,
                    direction,
                    diameter,
                } => [[0., 0., 0.], *centre, *direction, [*diameter, 0., 0.]].concat(),
                Feature::Fillet { start, end, radius } => {
                    [[1., 0., 0.], *start, *end, [*radius, 0., 0.]].concat()
                }
                Feature::Extrude { profile, distance } => {
                    [vec![2., 0., 0.], profile_numbers(profile, *distance)].concat()
                }
                Feature::Chamfer {
                    start,
                    end,
                    distance,
                } => [[4., 0., 0.], *start, *end, [*distance, 0., 0.]].concat(),
                Feature::Shell {
                    point,
                    normal,
                    thickness,
                } => [[5., 0., 0.], *point, *normal, [*thickness, 0., 0.]].concat(),
                Feature::Push {
                    point,
                    normal,
                    distance,
                } => [[6., 0., 0.], *point, *normal, [*distance, 0., 0.]].concat(),
                Feature::Round { edges, size, bevel } => {
                    let mut v = vec![7., f64::from(u8::from(*bevel)), *size];
                    v.extend(edges.iter().flat_map(|[a, b]| [*a, *b].concat()));
                    v
                }
                Feature::Boolean { op, body } => {
                    let bits = recipe_bits(body);
                    [
                        vec![3., *op as u8 as f64, bits.len() as f64],
                        bits.into_iter().map(f64::from_bits).collect(),
                    ]
                    .concat()
                }
            })
            .map(f64::to_bits)
            .collect(),
    }
}

/// Evaluates body recipes with Open CASCADE and caches each distinct recipe.
#[derive(Default)]
pub struct OcctKernel {
    tolerance: Tolerance,
    cache: RefCell<HashMap<RecipeKey, Rc<Result<Evaluated, String>>>>,
    booleans: Cell<usize>,
    fillets: Cell<usize>,
}

impl OcctKernel {
    pub fn with_tolerance(tolerance: Tolerance) -> Self {
        Self {
            tolerance,
            ..Self::default()
        }
    }

    pub fn evaluate(&self, body: &Body) -> Rc<Result<Evaluated, String>> {
        let key = recipe(body);
        if let Some(hit) = self.cache.borrow().get(&key) {
            return hit.clone();
        }
        let result = Rc::new(self.build(body));
        self.cache.borrow_mut().insert(key, result.clone());
        result
    }

    /// Read a STEP file as one imported body per solid, each with its bounding box.
    pub fn import_step(&self, path: &std::path::Path) -> Result<Vec<Body>, String> {
        let texts = bridge::step_solids(&path.to_string_lossy()).map_err(|e| e.to_string())?;
        let mut bodies = Vec::new();
        for text in texts {
            let text = text.to_string();
            let mesh = Solid::from_step_text(&text)?.tessellate(self.tolerance)?;
            let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for p in &mesh.mesh.vertices {
                for i in 0..3 {
                    low[i] = low[i].min(p[i]);
                    high[i] = high[i].max(p[i]);
                }
            }
            if !low[0].is_finite() {
                return Err("an imported solid has no surface".into());
            }
            let size = [0, 1, 2].map(|i| high[i] - low[i]);
            bodies.push(Body::imported(text, low, size));
        }
        Ok(bodies)
    }

    /// Write every given body to one STEP file in millimetres, for other CAD apps.
    pub fn write_step<'a>(
        &self,
        bodies: impl IntoIterator<Item = &'a Body>,
        path: &std::path::Path,
    ) -> Result<usize, String> {
        let mut compound = bridge::new_compound();
        let mut count = 0;
        for body in bodies {
            let evaluated = self.evaluate(body);
            let evaluated = evaluated.as_ref().as_ref().map_err(Clone::clone)?;
            bridge::compound_add(compound.pin_mut(), &evaluated.solid.0)
                .map_err(|e| e.to_string())?;
            count += 1;
        }
        if count == 0 {
            return Err("Nothing to export: no visible bodies".into());
        }
        bridge::write_step(&compound, &path.to_string_lossy()).map_err(|e| e.to_string())?;
        Ok(count)
    }

    /// Number of Boolean operations run so far. Cache hits do not count.
    pub fn booleans(&self) -> usize {
        self.booleans.get()
    }

    /// Number of fillet operations run so far, including radius searches.
    pub fn fillets(&self) -> usize {
        self.fillets.get()
    }

    /// Mesh chord tolerances used for display, OBJ and STL.
    pub fn tolerance(&self) -> Tolerance {
        self.tolerance
    }

    /// After a fillet fails, find roughly the largest radius below `failed` that
    /// works on the same edge of `base`, to within 1%. `None` if none was found.
    pub fn largest_fillet(
        &self,
        base: &Body,
        start: Point,
        end: Point,
        failed: f64,
    ) -> Option<f64> {
        let evaluated = self.evaluate(base);
        let solid = &evaluated.as_ref().as_ref().ok()?.solid;
        let works = |radius: f64| {
            self.fillets.set(self.fillets.get() + 1);
            solid
                .fillet(start, end, radius)
                .and_then(|s| s.facts())
                .is_ok_and(|f| f.valid && f.solids == 1)
        };
        let (mut low, mut high) = (0., failed);
        for _ in 0..16 {
            let mid = 0.5 * (low + high);
            if works(mid) {
                low = mid;
            } else {
                high = mid;
            }
            if high - low <= 0.01 * high {
                break;
            }
        }
        (low > 0.).then_some(low)
    }

    fn build(&self, body: &Body) -> Result<Evaluated, String> {
        // Reuse the cached solid of everything before the last feature, so each
        // committed or previewed step runs exactly one new OCCT operation.
        let solid = if let (Some(feature), Some(prefix)) =
            (body.features().last(), body.without_last_feature())
        {
            let earlier = self.evaluate(&prefix);
            let earlier = earlier.as_ref().as_ref().map_err(Clone::clone)?;
            self.apply(&earlier.solid, earlier.facts.volume, body, feature)?
        } else {
            let stock = if let Body::Imported {
                step, placement, ..
            } = body
            {
                let solid = Solid::from_step_text(step)?;
                if *placement == cad_model::IDENTITY_PLACEMENT {
                    solid
                } else {
                    solid.placed(placement)?
                }
            } else if let Some(recipe) = body.profile_solid() {
                Solid::profile_solid(recipe)?
            } else if let Some((profile, distance)) = body.profile() {
                Solid::profile_prism(profile, profile.normal.map(|v| v * distance))?
            } else if let Some(([x, y, z], height)) = body.extrusion() {
                let [width, depth, _] = body.size();
                Solid::wrap(bridge::extrude_rectangle(x, y, z, width, depth, height))?
            } else {
                Solid::cuboid(body.origin(), body.size())?
            };
            if let Some(cutter) = body.cutter() {
                let (base, radius, length) = cutter.parameters();
                let tool = Solid::z_cylinder(base, radius, length)?;
                self.booleans.set(self.booleans.get() + 1);
                stock.cut(&tool)?
            } else {
                stock
            }
        };
        let facts = solid.facts()?;
        if !facts.valid || facts.solids != 1 {
            return Err(format!(
                "evaluation gave {} solid(s), valid={}; expected one valid solid",
                facts.solids, facts.valid
            ));
        }
        let mesh = solid.tessellate(self.tolerance)?;
        let edges = solid.edges()?;
        Ok(Evaluated {
            solid,
            facts,
            mesh,
            edges,
        })
    }
}

impl OcctKernel {
    fn apply(
        &self,
        solid: &Solid,
        volume: f64,
        body: &Body,
        feature: &Feature,
    ) -> Result<Solid, String> {
        let step = body.features().len();
        match feature.clone() {
            Feature::Extrude { profile, distance } => {
                let tool = Solid::profile_prism(&profile, profile.normal.map(|v| v * distance))
                    .map_err(|e| format!("Extrude (step {step}) failed: {e}"))?;
                self.booleans.set(self.booleans.get() + 1);
                let (result, grows) = if distance > 0. {
                    (solid.fuse(&tool), true)
                } else {
                    (solid.cut(&tool), false)
                };
                let result = result.map_err(|e| format!("Extrude (step {step}) failed: {e}"))?;
                let after = result.facts()?;
                // A boss away from the body fuses into a second, separate solid.
                if after.solids != 1
                    || (grows && after.volume <= volume + 1e-9)
                    || (!grows && after.volume >= volume - 1e-9)
                {
                    return Err(format!(
                        "Extrude (step {step}) does not touch the body. Sketch on one of its faces."
                    ));
                }
                Ok(result)
            }
            Feature::Hole {
                centre,
                direction,
                diameter,
            } => {
                let (low, high) = body.bounds();
                // Longer than any line through the body, so every hole is through-all.
                let reach = (0..3)
                    .map(|i| (high[i] - low[i]).powi(2))
                    .sum::<f64>()
                    .sqrt()
                    + 1.;
                let base = [0, 1, 2].map(|i| centre[i] - direction[i] * reach);
                let tool = Solid::axis_cylinder(base, direction, diameter / 2., 2. * reach)?;
                self.booleans.set(self.booleans.get() + 1);
                let cut = solid
                    .cut(&tool)
                    .map_err(|e| format!("Hole (step {step}) failed: {e}"))?;
                if cut.facts()?.volume >= volume - 1e-9 {
                    return Err(format!(
                        "Hole (step {step}) misses the body. Place its centre on a face of the part."
                    ));
                }
                Ok(cut)
            }
            Feature::Chamfer {
                start,
                end,
                distance,
            } => {
                self.fillets.set(self.fillets.get() + 1);
                let bevelled = solid
                    .chamfer(start, end, distance)
                    .map_err(|e| format!("Chamfer {distance} mm (step {step}) failed: {e}"))?;
                let facts = bevelled.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "Chamfer {distance} mm (step {step}) gave an invalid solid. Try a smaller distance."
                    ));
                }
                Ok(bevelled)
            }
            Feature::Shell {
                point,
                normal,
                thickness,
            } => {
                let hollow = solid
                    .shell(point, normal, thickness)
                    .map_err(|e| format!("Shell {thickness} mm (step {step}) failed: {e}"))?;
                let facts = hollow.facts()?;
                if !facts.valid || facts.solids != 1 || facts.volume >= volume - 1e-9 {
                    return Err(format!(
                        "Shell {thickness} mm (step {step}) didn't work. Walls may be too thick for this body."
                    ));
                }
                Ok(hollow)
            }
            Feature::Push {
                point,
                normal,
                distance,
            } => {
                self.booleans.set(self.booleans.get() + 1);
                let pushed = solid
                    .push(point, normal, distance)
                    .map_err(|e| format!("Push {distance} mm (step {step}) failed: {e}"))?;
                let facts = pushed.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "Pushing {distance} mm (step {step}) would split or empty the body. Try a smaller distance."
                    ));
                }
                Ok(pushed)
            }
            Feature::Round { edges, size, bevel } => {
                self.fillets.set(self.fillets.get() + 1);
                let what = if bevel { "Chamfer" } else { "Fillet" };
                let rounded = solid.round(&edges, size, bevel).map_err(|e| {
                    format!(
                        "{what} {size} mm on {} edges (step {step}) failed: {e}",
                        edges.len()
                    )
                })?;
                let facts = rounded.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "{what} {size} mm (step {step}) gave an invalid solid. Try a smaller size."
                    ));
                }
                Ok(rounded)
            }
            Feature::Boolean { op, body: other } => {
                let built = self.evaluate(&other);
                let built = built
                    .as_ref()
                    .as_ref()
                    .map_err(|e| format!("The other body can't be built: {e}"))?;
                self.booleans.set(self.booleans.get() + 1);
                let result = match op {
                    BooleanOp::Union => solid.fuse(&built.solid),
                    BooleanOp::Subtract => solid.cut(&built.solid),
                    BooleanOp::Intersect => solid.common(&built.solid),
                }
                .and_then(|s| s.unified())
                .map_err(|e| format!("{} (step {step}) failed: {e}", op.label()))?;
                let after = result.facts()?;
                let problem = match op {
                    BooleanOp::Union if after.solids != 1 => {
                        Some("The bodies don't touch, so they can't be joined. Move one into the other first.")
                    }
                    BooleanOp::Subtract if after.solids == 0 || after.volume <= 1e-9 => {
                        Some("Nothing would be left: the second body covers the first.")
                    }
                    BooleanOp::Subtract if after.volume >= volume - 1e-9 => {
                        Some("The bodies don't overlap, so nothing is cut away.")
                    }
                    BooleanOp::Intersect if after.solids == 0 || after.volume <= 1e-9 => {
                        Some("The bodies don't overlap, so nothing would be left.")
                    }
                    _ if after.solids != 1 => {
                        Some("The result splits into separate pieces, which one body can't hold.")
                    }
                    _ => None,
                };
                if let Some(problem) = problem {
                    return Err(problem.to_string());
                }
                Ok(result)
            }
            Feature::Fillet { start, end, radius } => {
                self.fillets.set(self.fillets.get() + 1);
                let rounded = solid
                    .fillet(start, end, radius)
                    .map_err(|e| format!("Fillet {radius} mm (step {step}) failed: {e}"))?;
                let facts = rounded.facts()?;
                if !facts.valid || facts.solids != 1 {
                    return Err(format!(
                        "Fillet {radius} mm (step {step}) gave an invalid solid. Try a smaller radius."
                    ));
                }
                Ok(rounded)
            }
        }
    }
}

impl Tessellator for OcctKernel {
    /// Bodies use the cached OCCT mesh. If OCCT fails, the analytic mesh is
    /// shown instead and the error stays available through [`OcctKernel::evaluate`].
    fn tessellate(&self, body: &Body) -> Mesh {
        match self.evaluate(body).as_ref() {
            Ok(evaluated) => evaluated.mesh.mesh.clone(),
            Err(error) => {
                eprintln!("Open CASCADE evaluation failed, showing analytic mesh: {error}");
                BoxKernel.tessellate(body)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_model::Cylinder;
    use std::f64::consts::PI;

    const EXPECTED: f64 = 1600.0 - 32.0 * PI;

    fn drilled(x: f64, y: f64) -> Body {
        Body::new([0.; 3], [20., 10., 8.])
            .unwrap()
            .subtract(Cylinder::new([x, y, -1.], 2., 10.).unwrap())
            .unwrap()
    }

    fn signed_volume(mesh: &Mesh) -> f64 {
        mesh.triangles
            .iter()
            .map(|&[i, j, k]| {
                let [a, b, c] = [i, j, k].map(|n| mesh.vertices[n]);
                (a[0] * (b[1] * c[2] - b[2] * c[1])
                    + a[1] * (b[2] * c[0] - b[0] * c[2])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]))
                    / 6.
            })
            .sum()
    }

    #[test]
    fn push_faces_round_edges_mirror_and_import() {
        use cad_model::{Curve, Motion, Profile};
        let kernel = OcctKernel::default();
        let volume = |body: &Body| {
            kernel
                .evaluate(body)
                .as_ref()
                .as_ref()
                .map(|e| e.facts.volume)
                .map_err(Clone::clone)
        };
        let block = Body::extrude_rectangle([0.; 3], 30., 20., 12.).unwrap();
        let push = |body: &Body, point, normal, distance| {
            body.with_feature(Feature::Push {
                point,
                normal,
                distance,
            })
            .unwrap()
        };
        // Pull the top up 5 mm, then push the front face in 2 mm.
        let taller = push(&block, [15., 10., 12.], [0., 0., 1.], 5.);
        assert!((volume(&taller).unwrap() - 30. * 20. * 17.).abs() < 1e-6);
        let thinner = push(&taller, [15., 0., 6.], [0., -1., 0.], -2.);
        assert!((volume(&thinner).unwrap() - 30. * 18. * 17.).abs() < 1e-6);
        // Works on a hollowed body too: pull the cup's floor down 3 mm.
        let cup = block
            .with_feature(Feature::Shell {
                point: [15., 10., 12.],
                normal: [0., 0., 1.],
                thickness: 2.,
            })
            .unwrap();
        let deeper = push(&cup, [15., 10., 0.], [0., 0., -1.], 3.);
        let v = volume(&deeper).unwrap() - volume(&cup).unwrap();
        assert!((v - 30. * 20. * 3.).abs() < 1e-6, "{v}");
        // All four vertical edges rounded with r = 2 in one step.
        let corners = [[0., 0.], [30., 0.], [30., 20.], [0., 20.]];
        let edges: Vec<[Point; 2]> = corners
            .iter()
            .map(|&[x, y]| [[x, y, 0.], [x, y, 12.]])
            .collect();
        let rounded = block
            .with_feature(Feature::Round {
                edges: edges.clone(),
                size: 2.,
                bevel: false,
            })
            .unwrap();
        let expected = 7200. - 4. * (4. - std::f64::consts::PI) * 12.;
        assert!((volume(&rounded).unwrap() - expected).abs() < 1e-6);
        let bevelled = block
            .with_feature(Feature::Round {
                edges,
                size: 2.,
                bevel: true,
            })
            .unwrap();
        assert!((volume(&bevelled).unwrap() - (7200. - 4. * 2. * 12.)).abs() < 1e-6);
        // A D-shaped profile (line and arc) mirrored across X = 0 keeps its volume
        // and lands on the other side.
        let d = Profile {
            curves: vec![
                Curve::Line {
                    a: [10., -5., 0.],
                    b: [10., 5., 0.],
                },
                Curve::Arc {
                    centre: [10., 0., 0.],
                    normal: [0., 0., 1.],
                    start: [10., 5., 0.],
                    end: [10., -5., 0.],
                },
            ],
            normal: [0., 0., 1.],
        };
        let part = Body::extrude_profile(d, 4.).unwrap();
        let mirrored = part.moved(&Motion::mirror(0, 0.)).unwrap();
        let (v1, v2) = (volume(&part).unwrap(), volume(&mirrored).unwrap());
        assert!((v1 - v2).abs() < 1e-6 && (v1 - 50. * std::f64::consts::PI).abs() < 1e-6);
        let (low, high) = mirrored.bounds();
        assert!(
            (low[0] + 10.).abs() < 1e-9 && (high[0] + 5.).abs() < 1e-9,
            "{low:?} {high:?}"
        );
        // Import: write two parts to STEP and read them back as two bodies.
        let dir = std::env::temp_dir().join(format!("cad-occt-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two.step");
        kernel.write_step([&cup, &part], &path).unwrap();
        let imported = kernel.import_step(&path).unwrap();
        assert_eq!(imported.len(), 2);
        let mut volumes: Vec<f64> = imported.iter().map(|b| volume(b).unwrap()).collect();
        volumes.sort_by(f64::total_cmp);
        let mut wanted = [volume(&part).unwrap(), volume(&cup).unwrap()];
        wanted.sort_by(f64::total_cmp);
        assert!((volumes[0] - wanted[0]).abs() < 1e-3 && (volumes[1] - wanted[1]).abs() < 1e-3);
        // An imported body moves, turns and takes holes like any other.
        let body = &imported[0];
        let moved = body
            .moved(&Motion::translation([100., 0., 0.]))
            .unwrap()
            .moved(&Motion::rotation(2, 90., [100., 0., 0.]))
            .unwrap();
        assert!((volume(&moved).unwrap() - volume(body).unwrap()).abs() < 1e-6);
        assert!(moved.bounds().0[0] > 50.);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn chamfer_shell_and_step_round_trip() {
        let kernel = OcctKernel::default();
        let block = Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap();
        let volume = |body: &Body| {
            kernel
                .evaluate(body)
                .as_ref()
                .as_ref()
                .map(|e| e.facts.volume)
                .map_err(Clone::clone)
        };
        // A 2 mm chamfer on a vertical 8 mm edge removes a 2 x 2 / 2 triangle prism.
        let bevelled = block
            .with_feature(Feature::Chamfer {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                distance: 2.,
            })
            .unwrap();
        let v = volume(&bevelled).unwrap();
        assert!((v - (1600. - 16.)).abs() < 1e-6, "{v}");
        let too_big = block
            .with_feature(Feature::Chamfer {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                distance: 30.,
            })
            .unwrap();
        assert!(volume(&too_big).is_err());
        // Hollow from the top with 1 mm walls: the cavity is 18 x 8 x 7.
        let cup = block
            .with_feature(Feature::Shell {
                point: [10., 5., 8.],
                normal: [0., 0., 1.],
                thickness: 1.,
            })
            .unwrap();
        let v = volume(&cup).unwrap();
        assert!((v - (1600. - 18. * 8. * 7.)).abs() < 1e-6, "{v}");
        let solid_walls = block
            .with_feature(Feature::Shell {
                point: [10., 5., 8.],
                normal: [0., 0., 1.],
                thickness: 6.,
            })
            .unwrap();
        assert!(volume(&solid_walls).is_err());
        // STEP: write two bodies, read them back with the same total volume.
        let dir = std::env::temp_dir().join(format!("cad-occt-step-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("parts.step");
        let count = kernel.write_step([&cup, &bevelled], &path).unwrap();
        assert_eq!(count, 2);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("ISO-10303-21;"), "{}", &text[..40]);
        let back = Solid::read_step(&path).unwrap().facts().unwrap();
        let expected = volume(&cup).unwrap() + volume(&bevelled).unwrap();
        assert_eq!(back.solids, 2);
        assert!((back.volume - expected).abs() < 1e-3, "{back:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bodies_join_cut_and_intersect() {
        let kernel = OcctKernel::default();
        let a = Body::new([0.; 3], [20., 10., 8.]).unwrap().drawn();
        let b = Body::new([15., 2., 0.], [10., 6., 4.]).unwrap();
        let combine = |op, other: &Body| {
            a.with_feature(Feature::Boolean {
                op,
                body: Box::new(other.clone()),
            })
            .unwrap()
        };
        let volume = |body: &Body| {
            kernel
                .evaluate(body)
                .as_ref()
                .as_ref()
                .map(|e| e.facts.volume)
                .map_err(Clone::clone)
        };
        // 1600 + 240 with 120 in common.
        for (op, expected) in [
            (BooleanOp::Union, 1720.),
            (BooleanOp::Subtract, 1480.),
            (BooleanOp::Intersect, 120.),
        ] {
            let v = volume(&combine(op, &b)).unwrap();
            assert!((v - expected).abs() < 1e-6, "{op:?}: {v}");
        }
        let apart = Body::new([30., 0., 0.], [5., 5., 5.]).unwrap();
        for op in BooleanOp::ALL {
            let error = volume(&combine(op, &apart)).unwrap_err();
            assert!(error.contains("don't"), "{op:?}: {error}");
        }
        // A hole drilled after the union reaches through the joined part too.
        let joined = combine(BooleanOp::Union, &b)
            .with_feature(Feature::Hole {
                centre: [22., 5., 4.],
                direction: [0., 0., -1.],
                diameter: 2.,
            })
            .unwrap();
        let v = volume(&joined).unwrap();
        assert!(
            (v - (1720. - std::f64::consts::PI * 4.)).abs() < 1e-6,
            "{v}"
        );
        // Faces that met in one plane are merged: the block keeps its 6 faces, the
        // part sticking out of its side adds 4, and the shared bottom stays one face.
        let union = kernel.evaluate(&combine(BooleanOp::Union, &b));
        let facts = &union.as_ref().as_ref().unwrap().facts;
        assert_eq!(facts.faces, 10, "{facts:?}");
        // Moving the combined body moves both parts.
        let moved = joined
            .moved(&cad_model::Motion::rotation(2, 90., joined.centre()))
            .unwrap();
        assert!((volume(&moved).unwrap() - v).abs() < 1e-6);
    }

    #[test]
    fn moved_and_turned_bodies_keep_their_volume() {
        use cad_model::{Feature, Motion};
        let kernel = OcctKernel::default();
        let volume = |body: &Body| {
            let e = kernel.evaluate(body);
            let f = &e.as_ref().as_ref().unwrap().facts;
            assert!(f.valid && f.solids == 1, "{f:?}");
            f.volume
        };
        let part = Body::extrude_rectangle([0.; 3], 20., 10., 8.)
            .unwrap()
            .with_feature(Feature::Hole {
                centre: [10., 5., 8.],
                direction: [0., 0., -1.],
                diameter: 4.,
            })
            .unwrap()
            .with_feature(Feature::Fillet {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                radius: 1.,
            })
            .unwrap();
        let expected = volume(&part);
        let motions = [
            Motion::translation([30., -5., 2.]),
            Motion::rotation(0, 90., part.centre()),
            Motion::rotation(1, -90., part.centre()),
            Motion::rotation(2, 30., part.centre()),
        ];
        for body in [part.clone(), drilled(6., 4.)] {
            let before = volume(&body);
            for m in &motions {
                let moved = body.moved(m).unwrap();
                let after = volume(&moved);
                assert!((after - before).abs() < 1e-6, "{m:?}: {before} -> {after}");
            }
        }
        // Turned twice by a quarter about Z it lies the same way, half a turn round.
        let half = part
            .moved(&Motion::rotation(2, 90., part.centre()))
            .unwrap();
        let half = half
            .moved(&Motion::rotation(2, 90., half.centre()))
            .unwrap();
        assert!((volume(&half) - expected).abs() < 1e-6);
        assert_eq!((half.origin(), half.size()), (part.origin(), part.size()));
    }

    fn assert_drilled(x: f64, y: f64) {
        let kernel = OcctKernel::default();
        let evaluated = kernel.evaluate(&drilled(x, y));
        let evaluated = evaluated.as_ref().as_ref().unwrap();
        let f = &evaluated.facts;
        println!("({x}, {y}): {f:?}");
        assert!(f.valid);
        assert_eq!((f.solids, f.shells, f.closed_shells), (1, 1, 1));
        assert_eq!(
            (f.faces, f.planar_faces, f.cylindrical_faces, f.other_faces),
            (7, 6, 1, 0)
        );
        assert_eq!(
            (f.line_edges, f.circle_edges, f.other_edges, f.seam_edges),
            (12, 2, 0, 1)
        );
        assert!((f.volume - EXPECTED).abs() <= 1e-6, "volume {}", f.volume);
        let c = f.cylinders[0];
        assert!((c.radius - 2.).abs() <= 1e-12);
        assert!(
            (c.x - x).abs() <= 1e-12 && (c.y - y).abs() <= 1e-12,
            "axis at {c:?}"
        );
        assert!((c.dz.abs() - 1.).abs() <= 1e-12);
        let mesh = &evaluated.mesh;
        assert!(mesh.manifold, "{mesh:?}");
        // Chords cut inside the bore circle, so the mesh holds slightly more material.
        let error = signed_volume(&mesh.mesh) - f.volume;
        assert!((0.0..0.05).contains(&error), "mesh volume error {error}");
    }

    #[test]
    fn centred_through_hole_matches_closed_form() {
        assert_drilled(10., 5.);
    }

    #[test]
    fn offset_through_hole_keeps_its_axis() {
        assert_drilled(6., 4.);
    }

    #[test]
    fn tangent_cut_is_valid_but_its_mesh_is_not_manifold() {
        let stock = Solid::cuboid([0.; 3], [20., 10., 8.]).unwrap();
        for (x, manifold) in [(2.0, false), (2.01, true)] {
            let tool = Solid::z_cylinder([x, 5., -1.], 2., 10.).unwrap();
            let cut = stock.cut(&tool).unwrap();
            let facts = cut.facts().unwrap();
            let mesh = cut.tessellate(Tolerance::default()).unwrap();
            println!(
                "x={x}: valid={} volume={} manifold={} overused={} unmatched={}",
                facts.valid, facts.volume, mesh.manifold, mesh.overused_edges, mesh.unmatched_edges
            );
            assert!(facts.valid && facts.solids == 1, "x={x}");
            assert!((facts.volume - EXPECTED).abs() <= 1e-6, "x={x}");
            assert_eq!(mesh.manifold, manifold, "x={x}");
            if !manifold {
                // The touching line carries four triangles; nothing is open or flipped.
                assert!(mesh.overused_edges > 0);
                assert_eq!((mesh.unmatched_edges, mesh.collapsed_edges), (0, 0));
            }
        }
        assert!((stock.facts().unwrap().volume - 1600.).abs() <= 1e-9);
    }

    #[test]
    fn failed_construction_returns_an_error_and_keeps_the_stock() {
        let stock = Solid::cuboid([0.; 3], [20., 10., 8.]).unwrap();
        // Rejected in Rust: OCCT would return an invalid shape without an exception.
        for radius in [0., f64::NAN] {
            let error = Solid::z_cylinder([10., 5., -1.], radius, 10.)
                .err()
                .unwrap();
            assert!(error.contains("positive"), "{error}");
        }
        // Raised by OCCT itself and returned as an error, not a crash.
        let error = bridge::make_cylinder(10., 5., -1., -1., 10.).err().unwrap();
        assert!(
            error.what().contains("Standard_ConstructionError"),
            "{}",
            error.what()
        );
        let tool = Solid::z_cylinder([10., 5., -1.], 2., 10.).unwrap();
        let facts = stock.cut(&tool).unwrap().facts().unwrap();
        assert!((facts.volume - EXPECTED).abs() <= 1e-6);
    }

    #[test]
    fn cache_runs_one_boolean_per_recipe() {
        let kernel = OcctKernel::default();
        let original = drilled(10., 5.);
        for _ in 0..5 {
            kernel.tessellate(&original);
            kernel.evaluate(&original);
        }
        assert_eq!(kernel.booleans(), 1);
        let taller = original.resized([20., 10., 9.]).unwrap();
        kernel.tessellate(&taller);
        kernel.tessellate(&original);
        assert_eq!(kernel.booleans(), 2);
        let plain = Body::new([0.; 3], [1.; 3]).unwrap();
        assert_eq!(
            kernel
                .evaluate(&plain)
                .as_ref()
                .as_ref()
                .unwrap()
                .facts
                .planar_faces,
            6
        );
        assert_eq!(kernel.tessellate(&plain).vertices.len(), 8);
        assert_eq!(kernel.booleans(), 2);
    }

    fn prism() -> Body {
        Body::extrude_rectangle([0.; 3], 20., 10., 8.).unwrap()
    }

    fn volume(kernel: &OcctKernel, body: &Body) -> f64 {
        let evaluated = kernel.evaluate(body);
        let e = evaluated.as_ref().as_ref().unwrap();
        assert!(e.facts.valid && e.facts.solids == 1);
        e.facts.volume
    }

    const TOP_HOLE: Feature = Feature::Hole {
        centre: [10., 5., 8.],
        direction: [0., 0., -1.],
        diameter: 4.,
    };
    const CORNER_FILLET: Feature = Feature::Fillet {
        start: [20., 0., 0.],
        end: [20., 0., 8.],
        radius: 1.,
    };

    #[test]
    fn hole_then_fillet_on_an_extruded_block() {
        let kernel = OcctKernel::default();
        let block = prism();
        let drilled = block.with_feature(TOP_HOLE).unwrap();
        let rounded = drilled.with_feature(CORNER_FILLET).unwrap();
        let expected = [
            1600.,
            1600. - 32. * PI,
            1600. - 32. * PI - 8. * (1. - PI / 4.),
        ];
        for (body, want) in [&block, &drilled, &rounded].into_iter().zip(expected) {
            let got = volume(&kernel, body);
            println!(
                "features={} volume={got:.12} error={:e}",
                body.features().len(),
                got - want
            );
            assert!((got - want).abs() <= 1e-6, "{got} vs {want}");
        }
        let e = kernel.evaluate(&rounded);
        let e = e.as_ref().as_ref().unwrap();
        // The fillet adds one cylindrical face to the bore; its mesh stays closed.
        assert_eq!(e.facts.cylindrical_faces, 2);
        assert!(e.mesh.manifold);
        // 12 straight edges, minus the rounded one, plus the two fillet tangent lines.
        assert_eq!(
            e.edges
                .iter()
                .filter(|edge| edge.kind == EdgeKind::Line)
                .count(),
            13
        );
        // The prism alone has twelve straight edges and no curves.
        let plain = kernel.evaluate(&block);
        let plain = plain.as_ref().as_ref().unwrap();
        assert_eq!(plain.edges.len(), 12);
        assert!(plain.edges.iter().all(|edge| edge.kind == EdgeKind::Line));
        // Each step reuses the cached solid before it: one cut, one fillet in total.
        assert_eq!((kernel.booleans(), kernel.fillets()), (1, 1));
    }

    #[test]
    fn side_face_hole_drills_along_x() {
        let kernel = OcctKernel::default();
        let side = prism()
            .with_feature(Feature::Hole {
                centre: [20., 5., 4.],
                direction: [-1., 0., 0.],
                diameter: 4.,
            })
            .unwrap();
        let got = volume(&kernel, &side);
        assert!((got - (1600. - 80. * PI)).abs() <= 1e-6, "{got}");
        let e = kernel.evaluate(&side);
        let c = e.as_ref().as_ref().unwrap().facts.cylinders[0];
        assert!(
            (c.dx.abs() - 1.).abs() < 1e-12 && (c.y - 5.).abs() < 1e-12 && (c.z - 4.).abs() < 1e-12
        );
    }

    #[test]
    fn plane_normals_point_outward() {
        let kernel = OcctKernel::default();
        let e = kernel.evaluate(&prism());
        let planes: Vec<_> = e
            .as_ref()
            .as_ref()
            .unwrap()
            .mesh
            .planes
            .iter()
            .flatten()
            .copied()
            .collect();
        assert_eq!(planes.len(), 6);
        for plane in planes {
            // Centre of the block lies behind every face.
            let to_centre = [
                10. - plane.origin[0],
                5. - plane.origin[1],
                4. - plane.origin[2],
            ];
            let dot: f64 = (0..3).map(|i| to_centre[i] * plane.normal[i]).sum();
            assert!(dot < 0., "{plane:?}");
        }
    }

    #[test]
    fn impossible_fillet_reports_a_working_radius_and_keeps_the_body() {
        let kernel = OcctKernel::default();
        let drilled = prism().with_feature(TOP_HOLE).unwrap();
        let too_big = drilled
            .with_feature(Feature::Fillet {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                radius: 11.,
            })
            .unwrap();
        let error = kernel
            .evaluate(&too_big)
            .as_ref()
            .as_ref()
            .err()
            .unwrap()
            .clone();
        println!("{error}");
        assert!(error.contains("Fillet 11 mm"), "{error}");
        let largest = kernel
            .largest_fillet(&drilled, [20., 0., 0.], [20., 0., 8.], 11.)
            .unwrap();
        println!("largest working radius {largest}");
        assert!(largest > 1. && largest < 11.);
        let fits = drilled
            .with_feature(Feature::Fillet {
                start: [20., 0., 0.],
                end: [20., 0., 8.],
                radius: largest,
            })
            .unwrap();
        assert!(kernel.evaluate(&fits).is_ok());
        assert!((volume(&kernel, &drilled) - (1600. - 32. * PI)).abs() <= 1e-6);
    }

    #[test]
    fn misplaced_hole_and_vanished_edge_are_errors() {
        let kernel = OcctKernel::default();
        let miss = prism()
            .with_feature(Feature::Hole {
                centre: [50., 50., 8.],
                direction: [0., 0., -1.],
                diameter: 4.,
            })
            .unwrap();
        let error = kernel
            .evaluate(&miss)
            .as_ref()
            .as_ref()
            .err()
            .unwrap()
            .clone();
        assert!(error.contains("misses"), "{error}");
        let ghost = prism()
            .with_feature(Feature::Fillet {
                start: [0., 0., 0.],
                end: [20., 10., 8.],
                radius: 1.,
            })
            .unwrap();
        let error = kernel
            .evaluate(&ghost)
            .as_ref()
            .as_ref()
            .err()
            .unwrap()
            .clone();
        assert!(error.contains("no longer exists"), "{error}");
    }

    fn square_profile(z: f64) -> Profile {
        let corners = [[0., 0., z], [20., 0., z], [20., 10., z], [0., 10., z]];
        Profile {
            curves: (0..4)
                .map(|i| Curve::Line {
                    a: corners[i],
                    b: corners[(i + 1) % 4],
                })
                .collect(),
            normal: [0., 0., 1.],
        }
    }

    #[test]
    fn sketch_profiles_extrude_join_and_cut() {
        let kernel = OcctKernel::default();
        // A drawn square extruded 8 mm matches the rectangle block.
        let block = Body::extrude_profile(square_profile(0.), 8.).unwrap();
        assert!((volume(&kernel, &block) - 1600.).abs() <= 1e-6);
        // Reversed direction gives the same volume below the ground.
        let down = Body::extrude_profile(square_profile(0.), -8.).unwrap();
        assert!((volume(&kernel, &down) - 1600.).abs() <= 1e-6);
        assert_eq!(down.origin(), [0., 0., -8.]);
        let circle = |r: f64| Profile {
            curves: vec![Curve::Circle {
                centre: [10., 5., 8.],
                normal: [0., 0., 1.],
                radius: r,
            }],
            normal: [0., 0., 1.],
        };
        // Pocket 3 mm deep, through-cut 8 mm, and a 5 mm boss on top.
        for (distance, want) in [
            (-3., 1600. - 12. * PI),
            (-8., 1600. - 32. * PI),
            (5., 1600. + 20. * PI),
        ] {
            let body = block
                .with_feature(Feature::Extrude {
                    profile: circle(2.),
                    distance,
                })
                .unwrap();
            let got = volume(&kernel, &body);
            println!("extrude {distance} mm: {got:.9}");
            assert!((got - want).abs() <= 1e-6, "{distance}: {got} vs {want}");
        }
        // A slot (lines + arcs) extruded into a new body.
        let z = [0., 0., 1.];
        let slot = Profile {
            curves: vec![
                Curve::Line {
                    a: [30., 0., 0.],
                    b: [40., 0., 0.],
                },
                Curve::Arc {
                    centre: [40., 2., 0.],
                    normal: z,
                    start: [40., 0., 0.],
                    end: [40., 4., 0.],
                },
                Curve::Line {
                    a: [40., 4., 0.],
                    b: [30., 4., 0.],
                },
                Curve::Arc {
                    centre: [30., 2., 0.],
                    normal: z,
                    start: [30., 4., 0.],
                    end: [30., 0., 0.],
                },
            ],
            normal: z,
        };
        let body = Body::extrude_profile(slot, 3.).unwrap();
        assert!((volume(&kernel, &body) - 3. * (40. + 4. * PI)).abs() <= 1e-6);
        // A boss sketched away from the body is an error, and the body stays usable.
        let far = Profile {
            curves: vec![Curve::Circle {
                centre: [50., 50., 8.],
                normal: z,
                radius: 2.,
            }],
            normal: z,
        };
        let stray = block
            .with_feature(Feature::Extrude {
                profile: far,
                distance: 5.,
            })
            .unwrap();
        let error = kernel
            .evaluate(&stray)
            .as_ref()
            .as_ref()
            .err()
            .unwrap()
            .clone();
        assert!(error.contains("does not touch"), "{error}");
        assert!((volume(&kernel, &block) - 1600.).abs() <= 1e-6);
    }
}

#[cfg(test)]
mod profile_solid_tests {
    use super::*;
    use cad_model::Motion;
    use std::f64::consts::PI;

    #[test]
    fn sweep_preserves_rectangular_section_and_rejects_a_sharp_path() {
        let corners = [[0., -2., -1.], [0., 2., -1.], [0., 2., 1.], [0., -2., 1.]];
        let profile = Profile {
            curves: (0..4)
                .map(|i| Curve::Line {
                    a: corners[i],
                    b: corners[(i + 1) % 4],
                })
                .collect(),
            normal: [1., 0., 0.],
        };
        let straight = Curve::Line {
            a: [0., 0., 0.],
            b: [10., 0., 0.],
        };
        let body = Body::from_profile_solid(ProfileSolid::Sweep {
            profile: profile.clone(),
            path: vec![straight],
        })
        .unwrap();
        let kernel = OcctKernel::default();
        let evaluated = kernel.evaluate(&body);
        let result = evaluated.as_ref().as_ref().unwrap();
        assert!((result.facts.volume - 80.).abs() < 1e-6);
        assert!(result.mesh.manifold);
        assert!(Body::from_profile_solid(ProfileSolid::Sweep {
            profile,
            path: vec![
                straight,
                Curve::Line {
                    a: [10., 0., 0.],
                    b: [10., 3., 0.]
                }
            ],
        })
        .is_err());
    }

    #[test]
    fn partial_revolve_and_rigid_motion_preserve_volume() {
        let outline = [[2., 0., 0.], [4., 0., 0.], [4., 5., 0.], [2., 5., 0.]];
        let profile = Profile {
            curves: (0..4)
                .map(|i| Curve::Line {
                    a: outline[i],
                    b: outline[(i + 1) % 4],
                })
                .collect(),
            normal: [0., 0., 1.],
        };
        let kernel = OcctKernel::default();
        for degrees in [90., -90., 360.] {
            let body = Body::from_profile_solid(ProfileSolid::Revolve {
                profile: profile.clone(),
                axis_start: [0.; 3],
                axis_end: [0., 5., 0.],
                degrees,
            })
            .unwrap();
            if degrees == 360. {
                let evaluated = kernel.evaluate(&body);
                let facts = &evaluated.as_ref().as_ref().unwrap().facts;
                for (axis, dimension) in [8., 5., 8.].into_iter().enumerate() {
                    assert!((facts.upper[axis] - facts.lower[axis] - dimension).abs() < 1e-7);
                }
            }
            let moved = body
                .moved(&Motion::rotation(2, 33., body.centre()))
                .unwrap();
            for body in [body, moved] {
                let result = kernel.evaluate(&body);
                let solid = result.as_ref().as_ref().unwrap();
                let expected = 60. * PI * degrees.abs() / 360.;
                assert!((solid.facts.volume - expected).abs() < 1e-6);
                assert!(solid.mesh.manifold);
            }
        }
        assert!(Body::from_profile_solid(ProfileSolid::Revolve {
            profile,
            axis_start: [3., 0., 0.],
            axis_end: [3., 5., 0.],
            degrees: 360.,
        })
        .is_err());
    }
}
