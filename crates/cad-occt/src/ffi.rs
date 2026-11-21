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
    /// A welded triangle mesh. Nodes closer than 1e-8 mm share one vertex.
    struct MeshData {
        faces: Vec<FaceData>,
        triangle_faces: Vec<u32>,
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
    }
}
