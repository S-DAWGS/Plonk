// Helical thread groove in a local cylindrical frame.
#pragma once
#include <BRepAlgoAPI_Common.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepBuilderAPI_MakeEdge.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_MakePolygon.hxx>
#include <BRepBuilderAPI_MakeSolid.hxx>
#include <BRepBuilderAPI_Sewing.hxx>
#include <BRepBuilderAPI_Transform.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepFill.hxx>
#include <BRepGProp.hxx>
#include <GProp_GProps.hxx>
#include <BRepLib.hxx>
#include <BRepPrimAPI_MakeCone.hxx>
#include <BRepPrimAPI_MakeCylinder.hxx>
#include <Geom2d_Line.hxx>
#include <Geom_CylindricalSurface.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <gp_Trsf.hxx>
#include <array>
#include <cmath>
#include <stdexcept>
#include <string>

namespace cad_thread {

inline constexpr double pi = 3.14159265358979323846;

struct Corner { double r; double z; };

inline TopoDS_Shape screw_band(const std::array<Corner, 4>& profile,
                              double pitch, double length, double phase, bool left) {
    const double sign = left ? -1. : 1.;
    const double rise = pitch / (2. * pi);
    const double span = length / rise + 4. * pi;
    const double slope = std::hypot(1., rise);
    const double z0 = phase - pitch;
    BRepBuilderAPI_Sewing sew(1e-6);
    // Short spans keep intersections and B-rep quadrature well-conditioned
    // when the same ruled surface would otherwise wrap many times.
    const int chunks = static_cast<int>(std::ceil(span / pi));
    for (int chunk = 0; chunk < chunks; ++chunk) {
        const double low = span * chunk / chunks;
        const double high = span * (chunk + 1) / chunks;
        std::array<TopoDS_Edge, 4> edges;
        for (std::size_t i = 0; i < profile.size(); ++i) {
            const auto [r, z] = profile[i];
            Handle(Geom_CylindricalSurface) cylinder = new Geom_CylindricalSurface(gp_Ax3(), r);
            Handle(Geom2d_Line) line = new Geom2d_Line(gp_Pnt2d(0., z + z0), gp_Dir2d(sign, rise));
            BRepBuilderAPI_MakeEdge builder(line, cylinder, low * slope, high * slope);
            if (!builder.IsDone()) throw std::runtime_error("Could not make the thread helix");
            edges[i] = builder.Edge();
            if (!BRepLib::BuildCurve3d(edges[i], 1e-7))
                throw std::runtime_error("Could not approximate the helix in 3D");
        }
        for (std::size_t i = 0; i < edges.size(); ++i)
            sew.Add(BRepFill::Face(edges[i], edges[(i + 1) % edges.size()]));
    }
    for (double t : {0., span}) {
        BRepBuilderAPI_MakePolygon wire;
        for (auto [r, z] : profile)
            wire.Add(gp_Pnt(r * std::cos(sign * t), r * std::sin(sign * t), z + z0 + t * rise));
        wire.Close();
        sew.Add(BRepBuilderAPI_MakeFace(wire.Wire(), true).Face());
    }
    sew.Perform();
    const auto shell = sew.SewedShape();
    if (shell.ShapeType() != TopAbs_SHELL || sew.NbFreeEdges())
        throw std::runtime_error("The helical tool did not sew closed");
    auto solid = BRepBuilderAPI_MakeSolid(TopoDS::Shell(shell)).Solid();
    if (!BRepLib::OrientClosedSolid(solid) || !BRepCheck_Analyzer(solid).IsValid())
        throw std::runtime_error("The helical tool is not a valid solid");
    return solid;
}

inline TopoDS_Shape subtract(const TopoDS_Shape& stock, const TopoDS_Shape& tool) {
    BRepAlgoAPI_Cut operation(stock, tool);
    if (!operation.IsDone() || operation.HasErrors() || operation.Shape().IsNull())
        throw std::runtime_error("The thread cut failed");
    return operation.Shape();
}

inline TopoDS_Shape apply(const TopoDS_Shape& stock, const gp_Ax3& frame,
                         double diameter, double pitch, double length,
                         double diametral_clearance, bool internal, bool left) {
    const double slope = std::sqrt(3.);
    const double major = diameter / 2.;
    const double depth = slope * pitch * 5. / 16.;
    const double minor = major - depth;
    const double over = pitch / 32.;
    const double clearance = diametral_clearance / 2.;
    const double outer = internal ? major + clearance : major + over;
    const double inner = internal ? minor + clearance - over : minor;
    const double outer_width = internal ? pitch / 16. : 7. * pitch / 16. + over / slope;
    const double inner_width = internal ? 3. * pitch / 8. + over / slope : pitch / 8.;
    const auto band = screw_band({{{inner, -inner_width}, {outer, -outer_width},
                                   {outer, outer_width}, {inner, inner_width}}},
                                 pitch, length, internal ? 0. : pitch / 2., left);
    const auto boundary = BRepPrimAPI_MakeCylinder(outer + pitch, length).Shape();
    BRepAlgoAPI_Common trim(band, boundary);
    if (!trim.IsDone() || trim.HasErrors() || trim.Shape().IsNull())
        throw std::runtime_error("Could not trim the groove to the thread length");

    gp_Trsf pose;
    pose.SetDisplacement(gp_Ax3(), frame);
    auto placed = [&](const TopoDS_Shape& shape) {
        return BRepBuilderAPI_Transform(shape, pose, false).Shape();
    };
    TopoDS_Shape result;
    if (internal) {
        // Enlarge an undersized pilot to the printable minor diameter.
        const auto bore = BRepPrimAPI_MakeCylinder(minor + clearance, length).Shape();
        result = subtract(stock, placed(bore));
    } else {
        result = stock;
    }
    if (internal) {
        const auto cone = BRepPrimAPI_MakeCone(major + clearance + over, minor + clearance, depth + over).Shape();
        result = subtract(result, placed(cone));
    } else {
        // Cut the region outside a 45-degree cone, leaving the tapered shaft.
        const auto cone = BRepPrimAPI_MakeCone(minor - over, major + over, depth + 2. * over).Shape();
        const auto sleeve = BRepPrimAPI_MakeCylinder(major + pitch, depth + 2. * over).Shape();
        result = subtract(result, placed(subtract(sleeve, cone)));
    }
    result = subtract(result, placed(trim.Shape()));
    TopExp_Explorer solids(result, TopAbs_SOLID);
    if (!solids.More()) throw std::runtime_error("The thread removed the entire solid");
    const TopoDS_Shape single = solids.Current();
    solids.Next();
    if (solids.More()) {
        GProp_GProps first, next;
        BRepGProp::VolumeProperties(single, first);
        BRepGProp::VolumeProperties(solids.Current(), next);
        throw std::runtime_error("The thread split the stock into solids of " + std::to_string(first.Mass()) + " and " + std::to_string(next.Mass()) + " mm3");
    }
    if (!BRepCheck_Analyzer(single).IsValid()) throw std::runtime_error("The thread produced invalid topology");
    return single;
}

} // namespace cad_thread
