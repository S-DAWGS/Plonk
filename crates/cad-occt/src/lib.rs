//! Open CASCADE adapter. OCCT handles never leave this crate: callers get
//! [`Solid`] values that own their shape, [`ShapeFacts`] read from the B-rep, and
//! plain [`cad_model::Mesh`] triangles.
//!
//! [`OcctKernel`] evaluates document bodies. A drilled box becomes an OCCT box minus
//! an OCCT cylinder. The result is cached by the body's exact parameters, so redraws,
//! picking, OBJ export and undo back to an earlier shape do not rerun the Boolean.
//! Boxes also retain an exact shape and expose the six faces of their compact mesh.
mod ffi;

use cad_model::{Body, BoxKernel, FaceId, Feature, Mesh, Point, Surface, Tessellator};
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
    features: Vec<u64>,
}

fn recipe(body: &Body) -> RecipeKey {
    let through = match body {
        Body::Box(_) | Body::RectPrism { .. } => None,
        Body::DrilledBox { hole, .. } => {
            let [u, v] = hole.centre();
            Some([u, v, hole.radius()].map(f64::to_bits))
        }
    };
    RecipeKey {
        origin: body.origin().map(f64::to_bits),
        size: body.size().map(f64::to_bits),
        through,
        extrusion: body.extrusion().map(|(_, h)| h.to_bits()),
        features: body
            .features()
            .iter()
            .flat_map(|feature| match *feature {
                Feature::Hole {
                    centre,
                    direction,
                    diameter,
                } => [[0., 0., 0.], centre, direction, [diameter, 0., 0.]].concat(),
                Feature::Fillet { start, end, radius } => {
                    [[1., 0., 0.], start, end, [radius, 0., 0.]].concat()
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
            let stock = if let Some(([x, y, z], height)) = body.extrusion() {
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
        match *feature {
            Feature::Hole {
                centre,
                direction,
                diameter,
            } => {
                let [w, d, h] = body.size();
                // Longer than any line through the base block, so every hole is through-all.
                let reach = (w * w + d * d + h * h).sqrt() + 1.;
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
}
