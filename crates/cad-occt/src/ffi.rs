//! The only place that names C++ types. Everything here stays private to cad-occt.

#[cxx::bridge]
pub(crate) mod bridge {
    /// One cylindrical face: a point on its axis, the axis direction and the radius.
    #[derive(Clone, Copy, Debug)]
    struct CylinderFace {
        x: f64,
        y: f64,
        z: f64,
        dx: f64,
        dy: f64,
        dz: f64,
        radius: f64,
    }

    /// Topology and measurements read from a B-rep shape.
    #[derive(Clone, Debug)]
    struct ShapeFacts {
        version: String,
        valid: bool,
        solids: u32,
        shells: u32,
        closed_shells: u32,
        faces: u32,
        planar_faces: u32,
        cylindrical_faces: u32,
        other_faces: u32,
        /// Edges counted once each, excluding cylinder seams.
        line_edges: u32,
        circle_edges: u32,
        other_edges: u32,
        seam_edges: u32,
        volume: f64,
        /// Volume centroid in world millimetres for a single solid with positive volume.
        volume_centroid: [f64; 3],
        lower: [f64; 3],
        upper: [f64; 3],
        cylinders: Vec<CylinderFace>,
    }

    enum SurfaceType {
        Plane,
        Cylinder,
        Other,
    }
    struct FaceData {
        kind: SurfaceType,
        radius: f64,
        /// For planes: a point on the plane and the outward unit normal.
        px: f64,
        py: f64,
        pz: f64,
        nx: f64,
        ny: f64,
        nz: f64,
    }
    enum EdgeType {
        Line,
        Circle,
        Other,
    }
    /// One physical edge (seams excluded): x, y, z triples along the curve.
    /// A line has its two end points; curves are sampled.
    struct EdgeData {
        kind: EdgeType,
        points: Vec<f64>,
    }
    /// One imported STEP solid and its geometry bounds in millimetres.
    struct StepSolid {
        text: String,
        lower: [f64; 3],
        upper: [f64; 3],
    }

    /// Loose triangles, face by face. Plop welds them into a shared mesh.
    struct MeshData {
        faces: Vec<FaceData>,
        triangle_faces: Vec<u32>,
        /// Nine numbers per triangle: three x, y, z corners, outward
        /// counter-clockwise. Corners are not shared between triangles.
        corners: Vec<f64>,
    }

    /// The C++ weld's result: corners within 1e-8 mm share one vertex.
    struct WeldData {
        positions: Vec<f64>,
        triangles: Vec<u32>,
        /// Every edge has exactly two triangles, one in each direction.
        manifold: bool,
        unmatched_edges: u32,
        overused_edges: u32,
        collapsed_edges: u32,
    }

    unsafe extern "C++" {
        include!("occt.hpp");

        type TopoDS_Shape;

        fn extrude_rectangle(
            x: f64,
            y: f64,
            z: f64,
            w: f64,
            d: f64,
            height: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        fn make_box(
            x: f64,
            y: f64,
            z: f64,
            w: f64,
            d: f64,
            h: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        /// Z-aligned cylinder whose base centre is (x, y, z).
        fn make_cylinder(
            x: f64,
            y: f64,
            z: f64,
            radius: f64,
            length: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        fn cut(stock: &TopoDS_Shape, tool: &TopoDS_Shape) -> Result<UniquePtr<TopoDS_Shape>>;
        fn fuse(a: &TopoDS_Shape, b: &TopoDS_Shape) -> Result<UniquePtr<TopoDS_Shape>>;
        /// Boolean intersection: what lies in both shapes.
        fn common(a: &TopoDS_Shape, b: &TopoDS_Shape) -> Result<UniquePtr<TopoDS_Shape>>;
        /// Merges faces on the same surface and edges on the same curve.
        fn unify(shape: &TopoDS_Shape) -> Result<UniquePtr<TopoDS_Shape>>;
        /// Bevel the straight edge running between the two points.
        #[allow(clippy::too_many_arguments)]
        fn chamfer_edge(
            shape: &TopoDS_Shape,
            x1: f64,
            y1: f64,
            z1: f64,
            x2: f64,
            y2: f64,
            z2: f64,
            distance: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        /// Hollow inward to `thickness`, opening the flat face through p facing n.
        #[allow(clippy::too_many_arguments)]
        fn shell_solid(
            shape: &TopoDS_Shape,
            px: f64,
            py: f64,
            pz: f64,
            nx: f64,
            ny: f64,
            nz: f64,
            thickness: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        fn new_compound() -> UniquePtr<TopoDS_Shape>;
        fn compound_add(compound: Pin<&mut TopoDS_Shape>, shape: &TopoDS_Shape) -> Result<()>;
        fn write_step(shape: &TopoDS_Shape, path: &str) -> Result<()>;
        fn read_step(path: &str) -> Result<UniquePtr<TopoDS_Shape>>;
        /// A closed outline offset by `distance` (out if positive), as edge records.
        fn offset_outline(segments: &[f64], distance: f64) -> Result<Vec<f64>>;
        /// The boundary of a face, 19 numbers per edge (see occt.cpp).
        fn face_loops(shape: &TopoDS_Shape, index: u32) -> Result<Vec<f64>>;
        /// Remove the face nearest (x, y, z) and heal the solid.
        fn remove_face(
            shape: &TopoDS_Shape,
            x: f64,
            y: f64,
            z: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        /// Move the face nearest (x, y, z) along its normal; neighbours follow.
        fn offset_face(
            shape: &TopoDS_Shape,
            x: f64,
            y: f64,
            z: f64,
            distance: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        /// Sweep the flat face through p facing n by `distance` (out if positive).
        #[allow(clippy::too_many_arguments)]
        fn push_face(
            shape: &TopoDS_Shape,
            px: f64,
            py: f64,
            pz: f64,
            nx: f64,
            ny: f64,
            nz: f64,
            distance: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        /// Fillet (or chamfer, with `bevel`) edges given as ends and middle, 9 numbers each.
        fn round_edges(
            shape: &TopoDS_Shape,
            ends: &[f64],
            size: f64,
            bevel: bool,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        /// Tilt a flat face: face point, normal, pull direction, neutral point (12 numbers).
        fn draft_face(
            shape: &TopoDS_Shape,
            v: &[f64],
            degrees: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        /// A copy placed by a 3x3 matrix (rows) and a shift.
        fn transform(shape: &TopoDS_Shape, m: &[f64]) -> Result<UniquePtr<TopoDS_Shape>>;
        /// Each solid as STEP text with bounds measured before serialization.
        fn step_solids(path: &str) -> Result<Vec<StepSolid>>;
        fn step_text_shape(text: &str) -> Result<UniquePtr<TopoDS_Shape>>;
        /// A closed outline (13 numbers per segment, see occt.cpp) swept by (dx, dy, dz).
        fn make_profile_prism(
            segments: &[f64],
            dx: f64,
            dy: f64,
            dz: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        fn make_profile_revolve(
            segments: &[f64],
            axis: &[f64],
            degrees: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        fn make_profile_sweep(profile: &[f64], path: &[f64]) -> Result<UniquePtr<TopoDS_Shape>>;
        fn make_profile_loft(
            segments: &[f64],
            lengths: &[usize],
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        fn thread_site(shape: &TopoDS_Shape, face: usize) -> Result<Vec<f64>>;
        fn thread_solid(
            stock: &TopoDS_Shape,
            recipe: &[f64],
            internal: bool,
            left: bool,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        fn inspect(shape: &TopoDS_Shape) -> Result<ShapeFacts>;
        /// Cylinder whose base centre is (x, y, z) and axis is (dx, dy, dz).
        #[allow(clippy::too_many_arguments)]
        fn make_axis_cylinder(
            x: f64,
            y: f64,
            z: f64,
            dx: f64,
            dy: f64,
            dz: f64,
            radius: f64,
            length: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        fn list_edges(shape: &TopoDS_Shape) -> Result<Vec<EdgeData>>;
        /// Round the straight edge running between the two points.
        #[allow(clippy::too_many_arguments)]
        fn fillet_edge(
            shape: &TopoDS_Shape,
            x1: f64,
            y1: f64,
            z1: f64,
            x2: f64,
            y2: f64,
            z2: f64,
            radius: f64,
        ) -> Result<UniquePtr<TopoDS_Shape>>;
        fn tessellate(shape: &TopoDS_Shape, linear: f64, angular: f64) -> Result<MeshData>;
        /// Welds loose corners, nine numbers per triangle: the Open CASCADE engine's weld.
        fn weld_corners(corners: &[f64]) -> Result<WeldData>;
    }
}
