// C++ side of the Open CASCADE adapter. Every entry point converts OCCT exceptions to
// std::runtime_error so cxx can return them to Rust as Err values.
#include "cad-occt/src/ffi.rs.h"

#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepFilletAPI_MakeFillet.hxx>
#include <TopoDS_Vertex.hxx>
#include <gp_Pln.hxx>
#include <BRepGProp.hxx>
#include <BRepBuilderAPI_MakePolygon.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepPrimAPI_MakePrism.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepPrimAPI_MakeBox.hxx>
#include <BRepPrimAPI_MakeCylinder.hxx>
#include <BRep_Tool.hxx>
#include <GProp_GProps.hxx>
#include <Poly_Triangulation.hxx>
#include <Standard_Failure.hxx>
#include <Standard_Version.hxx>
#include <TopExp.hxx>
#include <TopoDS.hxx>
#include <TopTools_IndexedDataMapOfShapeListOfShape.hxx>
#include <TopTools_IndexedMapOfShape.hxx>
#include <gp_Ax2.hxx>
#include <gp_Cylinder.hxx>
#include <gp_Pnt.hxx>

#include <array>
#include <cmath>
#include <map>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace {

template <typename F>
auto guarded(const char* what, F&& body) -> decltype(body()) {
    try {
        return body();
    } catch (const Standard_Failure& failure) {
        const char* message = failure.GetMessageString();
        throw std::runtime_error(std::string(what) + ": " + failure.DynamicType()->Name() +
                                 (message && *message ? std::string(": ") + message : ""));
    }
}

}  // namespace

std::unique_ptr<TopoDS_Shape> extrude_rectangle(double x, double y, double z, double w, double d, double height) {
    return guarded("extrude rectangle", [&] {
        BRepBuilderAPI_MakePolygon profile;
        for (auto p : {gp_Pnt(x,y,z), gp_Pnt(x+w,y,z), gp_Pnt(x+w,y+d,z), gp_Pnt(x,y+d,z)})
            profile.Add(p);
        profile.Close();
        if (!profile.IsDone() || !profile.Wire().Closed())
            throw std::runtime_error("Rectangle did not form a closed wire");
        BRepBuilderAPI_MakeFace face(profile.Wire(), true);
        if (!face.IsDone()) throw std::runtime_error("Cannot make planar sketch face");
        BRepPrimAPI_MakePrism prism(face.Face(), gp_Vec(0,0,height));
        if (!prism.IsDone()) throw std::runtime_error("Extrusion failed");
        return std::make_unique<TopoDS_Shape>(prism.Shape());
    });
}

std::unique_ptr<TopoDS_Shape> make_box(double x, double y, double z, double w, double d, double h) {
    return guarded("make_box", [&] {
        BRepPrimAPI_MakeBox maker(gp_Pnt(x, y, z), w, d, h);
        return std::make_unique<TopoDS_Shape>(maker.Shape());
    });
}

std::unique_ptr<TopoDS_Shape> make_cylinder(double x, double y, double z, double radius, double length) {
    return guarded("make_cylinder", [&] {
        BRepPrimAPI_MakeCylinder maker(gp_Ax2(gp_Pnt(x, y, z), gp::DZ()), radius, length);
        return std::make_unique<TopoDS_Shape>(maker.Shape());
    });
}

std::unique_ptr<TopoDS_Shape> cut(const TopoDS_Shape& stock, const TopoDS_Shape& tool) {
    return guarded("cut", [&] {
        BRepAlgoAPI_Cut operation(stock, tool);
        if (!operation.IsDone() || operation.HasErrors())
            throw std::runtime_error("cut: Boolean operation reported an error");
        return std::make_unique<TopoDS_Shape>(operation.Shape());
    });
}

ShapeFacts inspect(const TopoDS_Shape& shape) {
    return guarded("inspect", [&] {
        ShapeFacts out{};
        out.version = rust::String(OCC_VERSION_COMPLETE);
        TopTools_IndexedMapOfShape solids, shells, faces, edges;
        TopExp::MapShapes(shape, TopAbs_SOLID, solids);
        TopExp::MapShapes(shape, TopAbs_SHELL, shells);
        TopExp::MapShapes(shape, TopAbs_FACE, faces);
        TopExp::MapShapes(shape, TopAbs_EDGE, edges);
        out.solids = solids.Extent();
        out.shells = shells.Extent();
        for (int i = 1; i <= shells.Extent(); ++i)
            if (BRep_Tool::IsClosed(shells(i))) ++out.closed_shells;
        out.valid = BRepCheck_Analyzer(shape).IsValid();
        out.faces = faces.Extent();

        for (int i = 1; i <= faces.Extent(); ++i) {
            BRepAdaptor_Surface surface(TopoDS::Face(faces(i)));
            switch (surface.GetType()) {
            case GeomAbs_Plane:
                ++out.planar_faces;
                break;
            case GeomAbs_Cylinder: {
                ++out.cylindrical_faces;
                const gp_Cylinder cylinder = surface.Cylinder();
                const gp_Pnt at = cylinder.Location();
                const gp_Dir axis = cylinder.Axis().Direction();
                out.cylinders.push_back(CylinderFace{at.X(), at.Y(), at.Z(), axis.X(), axis.Y(),
                                                     axis.Z(), cylinder.Radius()});
                break;
            }
            default:
                ++out.other_faces;
            }
        }

        // A seam is an edge that closes a periodic face on itself. It is not a physical edge.
        TopTools_IndexedDataMapOfShapeListOfShape ancestors;
        TopExp::MapShapesAndAncestors(shape, TopAbs_EDGE, TopAbs_FACE, ancestors);
        for (int i = 1; i <= edges.Extent(); ++i) {
            const TopoDS_Edge& edge = TopoDS::Edge(edges(i));
            bool seam = false;
            for (TopTools_ListIteratorOfListOfShape it(ancestors.FindFromKey(edge)); it.More(); it.Next())
                seam |= BRep_Tool::IsClosed(edge, TopoDS::Face(it.Value()));
            if (seam) {
                ++out.seam_edges;
                continue;
            }
            switch (BRepAdaptor_Curve(edge).GetType()) {
            case GeomAbs_Line:
                ++out.line_edges;
                break;
            case GeomAbs_Circle:
                ++out.circle_edges;
                break;
            default:
                ++out.other_edges;
            }
        }

        GProp_GProps properties;
        BRepGProp::VolumeProperties(shape, properties, Standard_True, Standard_True, Standard_False);
        out.volume = properties.Mass();
        return out;
    });
}

MeshData tessellate(const TopoDS_Shape& shape, double linear, double angular) {
    return guarded("tessellate", [&] {
        BRepMesh_IncrementalMesh mesher(shape, linear, Standard_False, angular, Standard_False);
        if (!mesher.IsDone()) throw std::runtime_error("tessellate: mesher did not finish");

        MeshData out{};
        using Key = std::array<long long, 3>;
        std::map<Key, uint32_t> welded;
        std::map<std::pair<uint32_t, uint32_t>, int> directed;
        TopTools_IndexedMapOfShape faces;
        TopExp::MapShapes(shape, TopAbs_FACE, faces);
        for (int i = 1; i <= faces.Extent(); ++i) {
            const TopoDS_Face& face = TopoDS::Face(faces(i));
            BRepAdaptor_Surface surface(face);
            FaceData data{SurfaceType::Other, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
            if (surface.GetType() == GeomAbs_Plane) {
                data.kind = SurfaceType::Plane;
                // A reversed face points against its surface normal; report the outward one.
                const gp_Pln plane = surface.Plane();
                gp_Dir normal = plane.Axis().Direction();
                if (face.Orientation() == TopAbs_REVERSED) normal.Reverse();
                const gp_Pnt at = plane.Location();
                data.px = at.X(); data.py = at.Y(); data.pz = at.Z();
                data.nx = normal.X(); data.ny = normal.Y(); data.nz = normal.Z();
            }
            if (surface.GetType() == GeomAbs_Cylinder) {
                data.kind = SurfaceType::Cylinder;
                data.radius = surface.Cylinder().Radius();
            }
            out.faces.push_back(data);
            TopLoc_Location location;
            const Handle(Poly_Triangulation) poly = BRep_Tool::Triangulation(face, location);
            if (poly.IsNull()) throw std::runtime_error("tessellate: a face has no triangulation");
            const gp_Trsf transform = location.Transformation();
            for (int t = 1; t <= poly->NbTriangles(); ++t) {
                out.triangle_faces.push_back(static_cast<uint32_t>(i - 1));
                int nodes[3];
                poly->Triangle(t).Get(nodes[0], nodes[1], nodes[2]);
                if (face.Orientation() == TopAbs_REVERSED) std::swap(nodes[1], nodes[2]);
                uint32_t index[3];
                for (int k = 0; k < 3; ++k) {
                    const gp_Pnt p = poly->Node(nodes[k]).Transformed(transform);
                    const Key key{std::llround(p.X() * 1e8), std::llround(p.Y() * 1e8),
                                  std::llround(p.Z() * 1e8)};
                    auto [slot, inserted] = welded.try_emplace(key, uint32_t(welded.size()));
                    if (inserted) {
                        out.positions.push_back(p.X());
                        out.positions.push_back(p.Y());
                        out.positions.push_back(p.Z());
                    }
                    index[k] = slot->second;
                }
                for (int k = 0; k < 3; ++k) {
                    out.triangles.push_back(index[k]);
                    ++directed[{index[k], index[(k + 1) % 3]}];
                }
            }
        }

        // Same rule as the kernel probe: each undirected edge has one triangle per direction.
        out.manifold = !directed.empty();
        for (const auto& [edge, forward] : directed) {
            const auto opposite = directed.find({edge.second, edge.first});
            const int reverse = opposite == directed.end() ? 0 : opposite->second;
            if (reverse && edge.second < edge.first) continue;
            if (edge.first != edge.second && forward == 1 && reverse == 1) continue;
            out.manifold = false;
            if (edge.first == edge.second) ++out.collapsed_edges;
            else if (forward + reverse > 2) ++out.overused_edges;
            else ++out.unmatched_edges;
        }
        return out;
    });
}

std::unique_ptr<TopoDS_Shape> make_axis_cylinder(double x, double y, double z, double dx, double dy,
                                                 double dz, double radius, double length) {
    return guarded("make_axis_cylinder", [&] {
        BRepPrimAPI_MakeCylinder maker(gp_Ax2(gp_Pnt(x, y, z), gp_Dir(dx, dy, dz)), radius, length);
        return std::make_unique<TopoDS_Shape>(maker.Shape());
    });
}

namespace {

// Physical edges of a shape: each edge once, cylinder seams excluded.
std::vector<TopoDS_Edge> physical_edges(const TopoDS_Shape& shape) {
    TopTools_IndexedMapOfShape edges;
    TopExp::MapShapes(shape, TopAbs_EDGE, edges);
    TopTools_IndexedDataMapOfShapeListOfShape ancestors;
    TopExp::MapShapesAndAncestors(shape, TopAbs_EDGE, TopAbs_FACE, ancestors);
    std::vector<TopoDS_Edge> out;
    for (int i = 1; i <= edges.Extent(); ++i) {
        const TopoDS_Edge& edge = TopoDS::Edge(edges(i));
        if (BRep_Tool::Degenerated(edge)) continue;
        bool seam = false;
        for (TopTools_ListIteratorOfListOfShape it(ancestors.FindFromKey(edge)); it.More(); it.Next())
            seam |= BRep_Tool::IsClosed(edge, TopoDS::Face(it.Value()));
        if (!seam) out.push_back(edge);
    }
    return out;
}

bool near(const gp_Pnt& a, double x, double y, double z) {
    return a.Distance(gp_Pnt(x, y, z)) <= 1e-6;
}

}  // namespace

rust::Vec<EdgeData> list_edges(const TopoDS_Shape& shape) {
    return guarded("list_edges", [&] {
        rust::Vec<EdgeData> out;
        for (const TopoDS_Edge& edge : physical_edges(shape)) {
            BRepAdaptor_Curve curve(edge);
            EdgeData data{};
            const GeomAbs_CurveType type = curve.GetType();
            data.kind = type == GeomAbs_Line ? EdgeType::Line
                      : type == GeomAbs_Circle ? EdgeType::Circle : EdgeType::Other;
            const int samples = type == GeomAbs_Line ? 1 : 32;
            const double first = curve.FirstParameter(), last = curve.LastParameter();
            for (int k = 0; k <= samples; ++k) {
                const gp_Pnt p = curve.Value(first + (last - first) * k / samples);
                data.points.push_back(p.X());
                data.points.push_back(p.Y());
                data.points.push_back(p.Z());
            }
            out.push_back(std::move(data));
        }
        return out;
    });
}

std::unique_ptr<TopoDS_Shape> fillet_edge(const TopoDS_Shape& shape, double x1, double y1, double z1,
                                          double x2, double y2, double z2, double radius) {
    return guarded("fillet", [&] {
        // Find the straight topological edge with these end points, in either direction.
        TopoDS_Edge found;
        for (const TopoDS_Edge& edge : physical_edges(shape)) {
            if (BRepAdaptor_Curve(edge).GetType() != GeomAbs_Line) continue;
            TopoDS_Vertex v1, v2;
            TopExp::Vertices(edge, v1, v2);
            const gp_Pnt a = BRep_Tool::Pnt(v1), b = BRep_Tool::Pnt(v2);
            if ((near(a, x1, y1, z1) && near(b, x2, y2, z2)) ||
                (near(a, x2, y2, z2) && near(b, x1, y1, z1))) {
                found = edge;
                break;
            }
        }
        if (found.IsNull())
            throw std::runtime_error("the selected edge no longer exists on this body");
        BRepFilletAPI_MakeFillet maker(shape);
        maker.Add(radius, found);
        maker.Build();
        if (!maker.IsDone())
            throw std::runtime_error("Open CASCADE could not build this fillet");
        return std::make_unique<TopoDS_Shape>(maker.Shape());
    });
}
