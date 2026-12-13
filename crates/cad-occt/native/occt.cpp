#include <BRepBndLib.hxx>
#include <Bnd_Box.hxx>
// C++ side of the Open CASCADE adapter. Every entry point converts OCCT exceptions to
// std::runtime_error so cxx can return them to Rust as Err values.
#include "cad-occt/src/ffi.rs.h"

#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepAlgoAPI_Fuse.hxx>
#include <BRepAlgoAPI_Common.hxx>
#include <ShapeUpgrade_UnifySameDomain.hxx>
#include <BRepFilletAPI_MakeChamfer.hxx>
#include <BRepOffsetAPI_MakeThickSolid.hxx>
#include <BRepClass_FaceClassifier.hxx>
#include <BRep_Builder.hxx>
#include <TopoDS_Compound.hxx>
#include <TopTools_ListOfShape.hxx>
#include <STEPControl_Writer.hxx>
#include <STEPControl_Reader.hxx>
#include <STEPControl_Controller.hxx>
#include <Interface_Static.hxx>
#include <IFSelect_ReturnStatus.hxx>
#include <TopExp_Explorer.hxx>
#include <BRepAlgoAPI_Defeaturing.hxx>
#include <BRepOffsetAPI_MakeOffset.hxx>
#include <BRepOffset_MakeOffset.hxx>
#include <BRepExtrema_DistShapeShape.hxx>
#include <BRepBuilderAPI_MakeVertex.hxx>
#include <BRepTools.hxx>
#include <BRepTools_WireExplorer.hxx>
#include <gp_Circ.hxx>
#include <Geom_BezierCurve.hxx>
#include <TColgp_Array1OfPnt.hxx>
#include <BRepOffsetAPI_DraftAngle.hxx>
#include <BRepBuilderAPI_Transform.hxx>
#include <gp_Trsf.hxx>
#include <sstream>
#include <BRepBuilderAPI_MakeEdge.hxx>
#include <BRepBuilderAPI_MakeWire.hxx>
#include <GC_MakeArcOfCircle.hxx>
#include <Geom_TrimmedCurve.hxx>
#include <gp_Circ.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepFilletAPI_MakeFillet.hxx>
#include <TopoDS_Vertex.hxx>
#include <gp_Pln.hxx>
#include <BRepGProp.hxx>
#include <BRepBuilderAPI_MakePolygon.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepPrimAPI_MakePrism.hxx>
#include <BRepPrimAPI_MakeRevol.hxx>
#include <BRepOffsetAPI_ThruSections.hxx>
#include <BRepOffsetAPI_MakePipe.hxx>
#include <TopoDS_Wire.hxx>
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
        Bnd_Box bounds;
        // Measure the B-rep directly, with neither tessellation nor tolerance padding.
        BRepBndLib::AddOptimal(shape, bounds, Standard_False, Standard_False);
        if (!bounds.IsVoid() && !bounds.IsOpen()) {
            bounds.Get(out.lower[0], out.lower[1], out.lower[2],
                       out.upper[0], out.upper[1], out.upper[2]);
        }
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
        if (out.solids == 1 && out.volume > 0.) {
            const gp_Pnt centre = properties.CentreOfMass();
            out.volume_centroid = {centre.X(), centre.Y(), centre.Z()};
        }
        return out;
    });
}

MeshData tessellate(const TopoDS_Shape& shape, double linear, double angular) {
    return guarded("tessellate", [&] {
        BRepMesh_IncrementalMesh mesher(shape, linear, Standard_False, angular, Standard_False);
        if (!mesher.IsDone()) throw std::runtime_error("tessellate: mesher did not finish");

        // Corners go out unshared, three per triangle; the chosen engine welds them.
        MeshData out{};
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
                for (int k = 0; k < 3; ++k) {
                    const gp_Pnt p = poly->Node(nodes[k]).Transformed(transform);
                    out.corners.push_back(p.X());
                    out.corners.push_back(p.Y());
                    out.corners.push_back(p.Z());
                }
            }
        }
        return out;
    });
}

// The weld Plonk used before Plop, kept for the Open CASCADE engine. Corners that
// round to the same 1e-8 mm grid point share one vertex, numbered in first-seen
// order. Behaviour for NaN or infinite corners is not defined (llround).
WeldData weld_corners(rust::Slice<const double> corners) {
    WeldData out{};
    using Key = std::array<long long, 3>;
    std::map<Key, uint32_t> welded;
    std::map<std::pair<uint32_t, uint32_t>, int> directed;
    for (size_t t = 0; t + 9 <= corners.size(); t += 9) {
        uint32_t index[3];
        for (int k = 0; k < 3; ++k) {
            const double x = corners[t + 3 * k], y = corners[t + 3 * k + 1], z = corners[t + 3 * k + 2];
            const Key key{std::llround(x * 1e8), std::llround(y * 1e8), std::llround(z * 1e8)};
            auto [slot, inserted] = welded.try_emplace(key, uint32_t(welded.size()));
            if (inserted) {
                out.positions.push_back(x);
                out.positions.push_back(y);
                out.positions.push_back(z);
            }
            index[k] = slot->second;
        }
        for (int k = 0; k < 3; ++k) {
            out.triangles.push_back(index[k]);
            ++directed[{index[k], index[(k + 1) % 3]}];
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
}

#include "thread.hxx"

std::unique_ptr<TopoDS_Shape> thread_solid(const TopoDS_Shape& stock, rust::Slice<const double> v,
                                           bool internal, bool left) {
    return guarded("thread", [&] {
        if (v.size() != 13) throw std::runtime_error("Invalid thread recipe");
        const gp_Ax3 frame(gp_Pnt(v[0], v[1], v[2]), gp_Dir(v[3], v[4], v[5]),
                           gp_Dir(v[6], v[7], v[8]));
        return std::make_unique<TopoDS_Shape>(
            cad_thread::apply(stock, frame, v[9], v[10], v[11], v[12], internal, left));
    });
}

rust::Vec<double> thread_site(const TopoDS_Shape& shape, size_t index) {
    return guarded("thread site", [&] {
        TopExp_Explorer faces(shape, TopAbs_FACE);
        for (size_t i = 0; i < index && faces.More(); ++i) faces.Next();
        if (!faces.More()) throw std::runtime_error("The selected face no longer exists");
        const auto face = TopoDS::Face(faces.Current());
        BRepAdaptor_Surface surface(face);
        if (surface.GetType() != GeomAbs_Cylinder ||
            surface.LastUParameter() - surface.FirstUParameter() < 2. * cad_thread::pi - 1e-6)
            throw std::runtime_error("Select a full cylindrical face");
        const auto cylinder = surface.Cylinder();
        const auto frame = cylinder.Position();
        const auto axis = frame.Direction();
        const auto radial = frame.XDirection();
        const auto base = frame.Location().Translated(surface.FirstVParameter() * gp_Vec(axis));
        const double length = surface.LastVParameter() - surface.FirstVParameter();
        gp_Pnt point;
        gp_Vec du, dv;
        surface.D1((surface.FirstUParameter() + surface.LastUParameter()) / 2.,
                   surface.FirstVParameter() + length / 2., point, du, dv);
        gp_Vec normal = du.Crossed(dv);
        if (face.Orientation() == TopAbs_REVERSED) normal.Reverse();
        // Extrusions can have an indirect cylinder frame. Use the oriented
        // geometric normal so a reversed face can still be an outside wall.
        const bool internal = normal.Dot(gp_Vec(base, point)) < 0.;
        rust::Vec<double> v;
        for (auto n : {base.X(), base.Y(), base.Z(), axis.X(), axis.Y(), axis.Z(),
                       radial.X(), radial.Y(), radial.Z(), cylinder.Radius(), length,
                       internal ? 1. : 0.})
            v.push_back(n);
        return v;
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

// The straight edge with these end points, in either direction.
TopoDS_Edge line_edge(const TopoDS_Shape& shape, double x1, double y1, double z1, double x2,
                      double y2, double z2) {
    for (const TopoDS_Edge& edge : physical_edges(shape)) {
        if (BRepAdaptor_Curve(edge).GetType() != GeomAbs_Line) continue;
        TopoDS_Vertex v1, v2;
        TopExp::Vertices(edge, v1, v2);
        const gp_Pnt a = BRep_Tool::Pnt(v1), b = BRep_Tool::Pnt(v2);
        if ((near(a, x1, y1, z1) && near(b, x2, y2, z2)) ||
            (near(a, x2, y2, z2) && near(b, x1, y1, z1)))
            return edge;
    }
    throw std::runtime_error("the selected edge no longer exists on this body");
}

// The edge from a to b (a closed edge has a == b) whose middle point is m.
TopoDS_Edge edge_through(const TopoDS_Shape& shape, const double* v) {
    for (const TopoDS_Edge& edge : physical_edges(shape)) {
        TopoDS_Vertex v1, v2;
        TopExp::Vertices(edge, v1, v2);
        const gp_Pnt a = BRep_Tool::Pnt(v1), b = BRep_Tool::Pnt(v2);
        const bool ends = (near(a, v[0], v[1], v[2]) && near(b, v[3], v[4], v[5])) ||
                          (near(a, v[3], v[4], v[5]) && near(b, v[0], v[1], v[2]));
        if (!ends) continue;
        BRepAdaptor_Curve curve(edge);
        const gp_Pnt middle = curve.Value(0.5 * (curve.FirstParameter() + curve.LastParameter()));
        if (middle.Distance(gp_Pnt(v[6], v[7], v[8])) <= 1e-5) return edge;
    }
    throw std::runtime_error("the selected edge no longer exists on this body");
}

// The flat face containing (px, py, pz) whose outward normal is (nx, ny, nz).
TopoDS_Face flat_face(const TopoDS_Shape& shape, double px, double py, double pz, double nx,
                      double ny, double nz) {
    const gp_Pnt point(px, py, pz);
    const gp_Dir wanted(nx, ny, nz);
    for (TopExp_Explorer it(shape, TopAbs_FACE); it.More(); it.Next()) {
        const TopoDS_Face face = TopoDS::Face(it.Current());
        BRepAdaptor_Surface surface(face);
        if (surface.GetType() != GeomAbs_Plane) continue;
        const gp_Pln plane = surface.Plane();
        gp_Dir normal = plane.Axis().Direction();
        if (face.Orientation() == TopAbs_REVERSED) normal.Reverse();
        if (plane.Distance(point) > 1e-6 || normal.Dot(wanted) < 1. - 1e-9) continue;
        BRepClass_FaceClassifier inside(face, point, 1e-6);
        if (inside.State() == TopAbs_IN || inside.State() == TopAbs_ON) return face;
    }
    throw std::runtime_error("the chosen face no longer exists on this body");
}

}  // namespace

namespace {
// Append one record (19 numbers, see face_loops) per edge of `wire`, in order.
void push_wire(rust::Vec<double>& out, double loop, const TopoDS_Wire& wire, const TopoDS_Face* face) {
    auto push = [&](const gp_XYZ& p) {
        out.push_back(p.X());
        out.push_back(p.Y());
        out.push_back(p.Z());
    };
    BRepTools_WireExplorer it;
    if (face) it.Init(wire, *face); else it.Init(wire);
    for (; it.More(); it.Next()) {
        const TopoDS_Edge& edge = it.Current();
        if (BRep_Tool::Degenerated(edge)) continue;
        BRepAdaptor_Curve curve(edge);
        double first = curve.FirstParameter(), last = curve.LastParameter();
        if (edge.Orientation() == TopAbs_REVERSED) std::swap(first, last);
        const GeomAbs_CurveType type = curve.GetType();
        out.push_back(loop);
        out.push_back(type == GeomAbs_Line ? 0. : type == GeomAbs_Circle ? 1. : 2.);
        out.push_back(static_cast<double>(type));
        push(curve.Value(first).XYZ());
        push(curve.Value(0.5 * (first + last)).XYZ());
        push(curve.Value(last).XYZ());
        if (type == GeomAbs_Circle) {
            const gp_Circ circle = curve.Circle();
            push(circle.Location().XYZ());
            push(circle.Axis().Direction().XYZ());
            out.push_back(circle.Radius());
        } else {
            for (int k = 0; k < 7; ++k) out.push_back(0.);
        }
    }
}
}  // namespace

// The boundary of face `index` (0-based, in TopExp map order, as in tessellate):
// 19 numbers per edge, outer wire first, edges in wire order:
// loop, kind (0 line, 1 circle or arc, 2 other), curve type code, start, middle,
// end (in the wire's direction), centre, axis (circles), radius.
rust::Vec<double> face_loops(const TopoDS_Shape& shape, uint32_t index) {
    return guarded("face outline", [&] {
        TopTools_IndexedMapOfShape faces;
        TopExp::MapShapes(shape, TopAbs_FACE, faces);
        if (index >= static_cast<uint32_t>(faces.Extent()))
            throw std::runtime_error("no such face");
        const TopoDS_Face face = TopoDS::Face(faces(static_cast<int>(index) + 1));
        const TopoDS_Wire outer = BRepTools::OuterWire(face);
        std::vector<TopoDS_Wire> wires{outer};
        for (TopExp_Explorer it(face, TopAbs_WIRE); it.More(); it.Next()) {
            const TopoDS_Wire wire = TopoDS::Wire(it.Current());
            if (!wire.IsSame(outer)) wires.push_back(wire);
        }
        rust::Vec<double> out;
        for (size_t loop = 0; loop < wires.size(); ++loop)
            push_wire(out, static_cast<double>(loop), wires[loop], &face);
        return out;
    });
}

namespace {
// The face nearest to (x, y, z), within half a millimetre.
TopoDS_Face face_near(const TopoDS_Shape& shape, double x, double y, double z) {
    const TopoDS_Vertex point = BRepBuilderAPI_MakeVertex(gp_Pnt(x, y, z));
    TopoDS_Face best;
    double nearest = 0.5;
    for (TopExp_Explorer it(shape, TopAbs_FACE); it.More(); it.Next()) {
        BRepExtrema_DistShapeShape distance(point, it.Current());
        if (distance.IsDone() && distance.Value() < nearest) {
            nearest = distance.Value();
            best = TopoDS::Face(it.Current());
        }
    }
    if (best.IsNull()) throw std::runtime_error("the chosen face no longer exists on this body");
    return best;
}
}  // namespace

// Remove the face at (x, y, z) and heal the solid around it (defeaturing).
std::unique_ptr<TopoDS_Shape> remove_face(const TopoDS_Shape& shape, double x, double y, double z) {
    return guarded("delete face", [&] {
        BRepAlgoAPI_Defeaturing defeature;
        defeature.SetShape(shape);
        defeature.AddFaceToRemove(face_near(shape, x, y, z));
        defeature.SetRunParallel(Standard_False);
        defeature.SetToFillHistory(Standard_False);
        defeature.Build();
        if (!defeature.IsDone() || defeature.HasErrors())
            throw std::runtime_error("the faces around it can't be extended to close the gap");
        return std::make_unique<TopoDS_Shape>(defeature.Shape());
    });
}

// Move the face at (x, y, z) `distance` along its outward normal; its neighbours
// stretch to meet it.
std::unique_ptr<TopoDS_Shape> offset_face(const TopoDS_Shape& shape, double x, double y, double z,
                                          double distance) {
    return guarded("offset face", [&] {
        BRepOffset_MakeOffset maker;
        maker.Initialize(shape, 0., 1e-6, BRepOffset_Skin, Standard_False, Standard_False,
                         GeomAbs_Intersection, Standard_False);
        maker.SetOffsetOnFace(face_near(shape, x, y, z), distance);
        maker.MakeOffsetShape();
        if (!maker.IsDone()) throw std::runtime_error("the neighbouring faces can't follow that far");
        return std::make_unique<TopoDS_Shape>(maker.Shape());
    });
}

// Sweep one flat face straight out (distance > 0, adding material) or in (cutting).
std::unique_ptr<TopoDS_Shape> push_face(const TopoDS_Shape& shape, double px, double py, double pz,
                                        double nx, double ny, double nz, double distance) {
    return guarded("push face", [&] {
        const TopoDS_Face face = flat_face(shape, px, py, pz, nx, ny, nz);
        BRepPrimAPI_MakePrism prism(face, gp_Vec(nx, ny, nz) * distance);
        if (!prism.IsDone()) throw std::runtime_error("could not sweep the face");
        TopoDS_Shape result;
        if (distance > 0) {
            BRepAlgoAPI_Fuse operation(shape, prism.Shape());
            if (!operation.IsDone() || operation.HasErrors())
                throw std::runtime_error("could not add the swept face");
            result = operation.Shape();
        } else {
            BRepAlgoAPI_Cut operation(shape, prism.Shape());
            if (!operation.IsDone() || operation.HasErrors())
                throw std::runtime_error("could not cut the swept face");
            result = operation.Shape();
        }
        ShapeUpgrade_UnifySameDomain unifier(result, Standard_True, Standard_True, Standard_True);
        unifier.Build();
        return std::make_unique<TopoDS_Shape>(unifier.Shape());
    });
}

// Fillet or chamfer several straight edges at once (6 numbers per edge).
std::unique_ptr<TopoDS_Shape> round_edges(const TopoDS_Shape& shape, rust::Slice<const double> ends,
                                          double size, bool bevel) {
    return guarded(bevel ? "chamfer" : "fillet", [&] {
        if (ends.size() == 0 || ends.size() % 9 != 0)
            throw std::runtime_error("edges need 9 numbers each");
        // Edges that continue smoothly from a picked edge are rounded with it.
        if (bevel) {
            BRepFilletAPI_MakeChamfer maker(shape);
            for (size_t i = 0; i < ends.size(); i += 9)
                maker.Add(size, edge_through(shape, ends.data() + i));
            maker.Build();
            if (!maker.IsDone()) throw std::runtime_error("Open CASCADE could not build these chamfers");
            return std::make_unique<TopoDS_Shape>(maker.Shape());
        }
        BRepFilletAPI_MakeFillet maker(shape);
        for (size_t i = 0; i < ends.size(); i += 9)
            maker.Add(size, edge_through(shape, ends.data() + i));
        maker.Build();
        if (!maker.IsDone()) throw std::runtime_error("Open CASCADE could not build these fillets");
        return std::make_unique<TopoDS_Shape>(maker.Shape());
    });
}

// Tilt one flat face by `degrees` about where it meets the neutral plane (through
// `neutral`, across the pull direction). v: face point, face normal, direction, neutral.
std::unique_ptr<TopoDS_Shape> draft_face(const TopoDS_Shape& shape, rust::Slice<const double> v,
                                         double degrees) {
    return guarded("draft", [&] {
        if (v.size() != 12) throw std::runtime_error("draft needs 12 numbers");
        const TopoDS_Face face = flat_face(shape, v[0], v[1], v[2], v[3], v[4], v[5]);
        const gp_Dir direction(v[6], v[7], v[8]);
        BRepOffsetAPI_DraftAngle draft(shape);
        draft.Add(face, direction, degrees * M_PI / 180., gp_Pln(gp_Pnt(v[9], v[10], v[11]), direction));
        if (!draft.AddDone()) throw std::runtime_error("this face can't be drafted in that direction");
        draft.Build();
        if (!draft.IsDone()) throw std::runtime_error("Open CASCADE could not draft this face");
        return std::make_unique<TopoDS_Shape>(draft.Shape());
    });
}

// Place a copy of the shape: rows of a 3x3 matrix, then the shift (12 numbers).
std::unique_ptr<TopoDS_Shape> transform(const TopoDS_Shape& shape, rust::Slice<const double> m) {
    return guarded("transform", [&] {
        if (m.size() != 12) throw std::runtime_error("a placement has 12 numbers");
        gp_Trsf trsf;
        trsf.SetValues(m[0], m[1], m[2], m[9], m[3], m[4], m[5], m[10], m[6], m[7], m[8], m[11]);
        BRepBuilderAPI_Transform maker(shape, trsf, Standard_True);
        return std::make_unique<TopoDS_Shape>(maker.Shape());
    });
}

// Each solid in a STEP file, written back out with geometric bounds (millimetres).
rust::Vec<StepSolid> step_solids(rust::Str path) {
    return guarded("import STEP", [&] {
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("xstep.cascade.unit", "MM");
        STEPControl_Reader reader;
        if (reader.ReadFile(std::string(path).c_str()) != IFSelect_RetDone)
            throw std::runtime_error("could not read the STEP file");
        if (reader.TransferRoots() == 0) throw std::runtime_error("the STEP file holds no shapes");
        const TopoDS_Shape all = reader.OneShape();
        rust::Vec<StepSolid> out;
        Interface_Static::SetCVal("write.step.unit", "MM");
        Interface_Static::SetCVal("write.step.schema", "AP214IS");
        for (TopExp_Explorer it(all, TopAbs_SOLID); it.More(); it.Next()) {
            const auto& shape = it.Current();
            Bnd_Box bounds;
            BRepBndLib::AddOptimal(shape, bounds, Standard_False, Standard_False);
            if (bounds.IsVoid() || bounds.IsOpen())
                throw std::runtime_error("an imported solid has no finite bounds");
            StepSolid result{};
            bounds.Get(result.lower[0], result.lower[1], result.lower[2],
                       result.upper[0], result.upper[1], result.upper[2]);
            STEPControl_Writer writer;
            if (writer.Transfer(shape, STEPControl_AsIs) != IFSelect_RetDone)
                throw std::runtime_error("could not convert a solid back to STEP");
            std::ostringstream text;
            if (writer.WriteStream(text) != IFSelect_RetDone)
                throw std::runtime_error("could not write a solid as STEP text");
            result.text = rust::String(text.str());
            out.push_back(std::move(result));
        }
        if (out.empty()) throw std::runtime_error("the STEP file holds no solids");
        return out;
    });
}

// The shape held in STEP text.
std::unique_ptr<TopoDS_Shape> step_text_shape(rust::Str text) {
    return guarded("read STEP text", [&] {
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("xstep.cascade.unit", "MM");
        STEPControl_Reader reader;
        std::istringstream stream{std::string(text)};
        if (reader.ReadStream("imported.step", stream) != IFSelect_RetDone)
            throw std::runtime_error("could not read the stored STEP solid");
        if (reader.TransferRoots() == 0) throw std::runtime_error("the stored STEP holds no shapes");
        return std::make_unique<TopoDS_Shape>(reader.OneShape());
    });
}

std::unique_ptr<TopoDS_Shape> chamfer_edge(const TopoDS_Shape& shape, double x1, double y1,
                                           double z1, double x2, double y2, double z2,
                                           double distance) {
    return guarded("chamfer", [&] {
        const TopoDS_Edge edge = line_edge(shape, x1, y1, z1, x2, y2, z2);
        BRepFilletAPI_MakeChamfer maker(shape);
        maker.Add(distance, edge);
        maker.Build();
        if (!maker.IsDone())
            throw std::runtime_error("Open CASCADE could not build this chamfer");
        return std::make_unique<TopoDS_Shape>(maker.Shape());
    });
}

// Hollow the solid inward to `thickness`, leaving open the flat face that contains
// (px, py, pz) and faces along (nx, ny, nz).
std::unique_ptr<TopoDS_Shape> shell_solid(const TopoDS_Shape& shape, double px, double py,
                                          double pz, double nx, double ny, double nz,
                                          double thickness) {
    return guarded("shell", [&] {
        const TopoDS_Face found = flat_face(shape, px, py, pz, nx, ny, nz);
        TopTools_ListOfShape open;
        open.Append(found);
        BRepOffsetAPI_MakeThickSolid maker;
        maker.MakeThickSolidByJoin(shape, open, -thickness, 1e-3);
        maker.Build();
        if (!maker.IsDone())
            throw std::runtime_error("Open CASCADE could not hollow this body");
        return std::make_unique<TopoDS_Shape>(maker.Shape());
    });
}

std::unique_ptr<TopoDS_Shape> new_compound() {
    auto compound = std::make_unique<TopoDS_Compound>();
    BRep_Builder().MakeCompound(*compound);
    return std::make_unique<TopoDS_Shape>(*compound);
}

void compound_add(TopoDS_Shape& compound, const TopoDS_Shape& shape) {
    guarded("compound", [&] { BRep_Builder().Add(compound, shape); });
}

// Write the shape to a STEP file (AP214) in millimetres.
void write_step(const TopoDS_Shape& shape, rust::Str path) {
    guarded("write STEP", [&] {
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("write.step.unit", "MM");
        Interface_Static::SetCVal("write.step.schema", "AP214IS");
        STEPControl_Writer writer;
        if (writer.Transfer(shape, STEPControl_AsIs) != IFSelect_RetDone)
            throw std::runtime_error("could not convert the bodies to STEP");
        if (writer.Write(std::string(path).c_str()) != IFSelect_RetDone)
            throw std::runtime_error("could not write the STEP file");
    });
}

// Read every shape in a STEP file as one shape, in millimetres.
std::unique_ptr<TopoDS_Shape> read_step(rust::Str path) {
    return guarded("read STEP", [&] {
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("xstep.cascade.unit", "MM");
        STEPControl_Reader reader;
        if (reader.ReadFile(std::string(path).c_str()) != IFSelect_RetDone)
            throw std::runtime_error("could not read the STEP file");
        if (reader.TransferRoots() == 0)
            throw std::runtime_error("the STEP file holds no shapes");
        return std::make_unique<TopoDS_Shape>(reader.OneShape());
    });
}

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

std::unique_ptr<TopoDS_Shape> fuse(const TopoDS_Shape& a, const TopoDS_Shape& b) {
    return guarded("fuse", [&] {
        BRepAlgoAPI_Fuse operation(a, b);
        if (!operation.IsDone() || operation.HasErrors())
            throw std::runtime_error("fuse: Boolean operation reported an error");
        return std::make_unique<TopoDS_Shape>(operation.Shape());
    });
}

std::unique_ptr<TopoDS_Shape> common(const TopoDS_Shape& a, const TopoDS_Shape& b) {
    return guarded("common", [&] {
        BRepAlgoAPI_Common operation(a, b);
        if (!operation.IsDone() || operation.HasErrors())
            throw std::runtime_error("common: Boolean operation reported an error");
        return std::make_unique<TopoDS_Shape>(operation.Shape());
    });
}

// Merge neighbouring faces that lie on the same surface (and edges on the same
// curve), removing the seams a Boolean leaves where two flat faces met.
std::unique_ptr<TopoDS_Shape> unify(const TopoDS_Shape& shape) {
    return guarded("unify", [&] {
        ShapeUpgrade_UnifySameDomain unifier(shape, Standard_True, Standard_True, Standard_True);
        unifier.Build();
        return std::make_unique<TopoDS_Shape>(unifier.Shape());
    });
}

static TopoDS_Face profile_face(rust::Slice<const double> segments);

// A closed planar outline grown (distance > 0) or shrunk by `distance`, corners
// rounded with arcs. Records as in face_loops, one loop per resulting wire.
rust::Vec<double> offset_outline(rust::Slice<const double> segments, double distance) {
    return guarded("offset outline", [&] {
        BRepOffsetAPI_MakeOffset maker(profile_face(segments), GeomAbs_Arc);
        maker.Perform(distance);
        if (!maker.IsDone()) throw std::runtime_error("the outline can't be offset that far");
        rust::Vec<double> out;
        double loop = 0.;
        for (TopExp_Explorer it(maker.Shape(), TopAbs_WIRE); it.More(); it.Next())
            push_wire(out, loop++, TopoDS::Wire(it.Current()), nullptr);
        if (out.empty()) throw std::runtime_error("nothing is left at that offset");
        return out;
    });
}

// Each segment is 13 numbers: a kind (0 line, 1 arc, 2 circle, 3 cubic Bezier) and
// four points. Line: a, b. Arc: start, a point on the arc, end. Circle: centre,
// normal, (radius, 0, 0). Bezier: a, c1, c2, b.
static TopoDS_Wire curve_wire(rust::Slice<const double> segments, bool closed) {
    if (segments.size() == 0 || segments.size() % 13 != 0)
        throw std::runtime_error("malformed segment list");
    BRepBuilderAPI_MakeWire wire;
    for (size_t i = 0; i < segments.size(); i += 13) {
        const double* v = segments.data() + i;
        const gp_Pnt p(v[1], v[2], v[3]), q(v[4], v[5], v[6]), r(v[7], v[8], v[9]);
        TopoDS_Edge edge;
        switch (static_cast<int>(v[0])) {
        case 3: {
            TColgp_Array1OfPnt poles(1, 4);
            poles(1) = p;
            poles(2) = q;
            poles(3) = r;
            poles(4) = gp_Pnt(v[10], v[11], v[12]);
            Handle(Geom_BezierCurve) bezier = new Geom_BezierCurve(poles);
            edge = BRepBuilderAPI_MakeEdge(bezier).Edge();
            break;
        }
        case 0:
            edge = BRepBuilderAPI_MakeEdge(p, q).Edge();
            break;
        case 1: {
            GC_MakeArcOfCircle arc(p, q, r);
            if (!arc.IsDone()) throw std::runtime_error("invalid arc");
            edge = BRepBuilderAPI_MakeEdge(arc.Value()).Edge();
            break;
        }
        default:
            edge = BRepBuilderAPI_MakeEdge(gp_Circ(gp_Ax2(p, gp_Dir(q.X(), q.Y(), q.Z())), v[7])).Edge();
        }
        wire.Add(edge);
        if (!wire.IsDone()) throw std::runtime_error("the curves do not join end to end");
    }
    if (wire.Wire().Closed() != closed)
        throw std::runtime_error(closed ? "the outline is not closed" : "the path is not open");
    return wire.Wire();
}

static TopoDS_Face profile_face(rust::Slice<const double> segments) {
    BRepBuilderAPI_MakeFace face(curve_wire(segments, true), Standard_True);
    if (!face.IsDone()) throw std::runtime_error("the outline is not flat");
    return face.Face();
}

std::unique_ptr<TopoDS_Shape> make_profile_prism(rust::Slice<const double> segments, double dx,
                                                 double dy, double dz) {
    return guarded("extrude profile", [&] {
        BRepPrimAPI_MakePrism prism(profile_face(segments), gp_Vec(dx, dy, dz));
        if (!prism.IsDone()) throw std::runtime_error("extrude profile: extrusion failed");
        return std::make_unique<TopoDS_Shape>(prism.Shape());
    });
}

std::unique_ptr<TopoDS_Shape> make_profile_revolve(rust::Slice<const double> segments,
                                                  rust::Slice<const double> axis, double degrees) {
    return guarded("revolve", [&] {
        if (axis.size() != 6) throw std::runtime_error("missing axis");
        const gp_Pnt start(axis[0], axis[1], axis[2]);
        const gp_Pnt end(axis[3], axis[4], axis[5]);
        const gp_Ax1 around(start, gp_Dir(gp_Vec(start, end)));
        BRepPrimAPI_MakeRevol revol(profile_face(segments), around, degrees * std::acos(-1.) / 180.);
        if (!revol.IsDone()) throw std::runtime_error("rotation did not produce a solid");
        return std::make_unique<TopoDS_Shape>(revol.Shape());
    });
}

std::unique_ptr<TopoDS_Shape> make_profile_loft(rust::Slice<const double> segments,
                                               rust::Slice<const size_t> lengths) {
    return guarded("loft", [&] {
        if (lengths.size() < 2) throw std::runtime_error("need at least two sections");
        // Ruled faces interpolate linearly between consecutive sections.
        BRepOffsetAPI_ThruSections loft(Standard_True, Standard_True);
        size_t offset = 0;
        for (const size_t length : lengths) {
            if (length > segments.size() - offset)
                throw std::runtime_error("malformed section list");
            loft.AddWire(curve_wire({segments.data() + offset, length}, true));
            offset += length;
        }
        loft.Build();
        if (!loft.IsDone()) throw std::runtime_error("the sections do not produce a solid");
        return std::make_unique<TopoDS_Shape>(loft.Shape());
    });
}

std::unique_ptr<TopoDS_Shape> make_profile_sweep(rust::Slice<const double> profile,
                                                rust::Slice<const double> path) {
    return guarded("sweep", [&] {
        BRepOffsetAPI_MakePipe pipe(curve_wire(path, false), profile_face(profile));
        if (!pipe.IsDone()) throw std::runtime_error("the path and profile did not produce a solid");
        return std::make_unique<TopoDS_Shape>(pipe.Shape());
    });
}
