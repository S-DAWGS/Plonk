#include "kernel-probe/src/bin/occt.rs.h"
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRep_Tool.hxx>
#include <BRepTools.hxx>
#include <Standard_Version.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <TopTools_IndexedMapOfShape.hxx>
#include <TopTools_IndexedDataMapOfShapeListOfShape.hxx>
#include <array>
#include <map>
#include <iostream>
#include <cmath>
#include <stdexcept>

std::unique_ptr<TopoDS_Shape> probe_cut(const TopoDS_Shape& stock,const TopoDS_Shape& tool) {
    BRepAlgoAPI_Cut cut(stock,tool);
    if (!cut.IsDone() || cut.HasErrors()) return {};
    return std::make_unique<TopoDS_Shape>(cut.Shape());
}

Facts probe_inspect(const TopoDS_Shape& s,double x,double y) {
    Facts out{};
    out.version=OCC_VERSION_HEX;
    TopTools_IndexedMapOfShape solids,faces,edges,shells;
    TopExp::MapShapes(s,TopAbs_SOLID,solids);
    TopExp::MapShapes(s,TopAbs_SHELL,shells);
    TopExp::MapShapes(s,TopAbs_FACE,faces);
    TopExp::MapShapes(s,TopAbs_EDGE,edges);
    out.valid=solids.Extent()==1 && shells.Extent()==1 &&
        BRep_Tool::IsClosed(shells(1)) && BRepCheck_Analyzer(s).IsValid();
    out.faces=faces.Extent();
    out.raw_edges=edges.Extent();
    TopTools_IndexedDataMapOfShapeListOfShape ancestors;
    TopExp::MapShapesAndAncestors(s,TopAbs_EDGE,TopAbs_FACE,ancestors);
    for(int i=1;i<=edges.Extent();++i) {
        const auto& edge=TopoDS::Edge(edges(i));
        bool seam=false;
        for (TopTools_ListIteratorOfListOfShape it(ancestors.FindFromKey(edge)); it.More(); it.Next())
            seam |= BRep_Tool::IsClosed(edge,TopoDS::Face(it.Value()));
        if(seam) continue;
        auto type=BRepAdaptor_Curve(edge).GetType();
        if(type==GeomAbs_Line) ++out.lines;
        else if(type==GeomAbs_Circle) ++out.circles;
        else ++out.other;
    }
    BRepMesh_IncrementalMesh mesher(s,0.001,false,0.05,false);
    using Key=std::array<long long,3>;
    std::map<std::pair<Key,Key>,int> directed;
    for(int i=1;i<=faces.Extent();++i) {
        const auto& face=TopoDS::Face(faces(i));
        BRepAdaptor_Surface surface(face);
        if(surface.GetType()==GeomAbs_Plane) ++out.planes;
        if(surface.GetType()==GeomAbs_Cylinder) {
            ++out.cylinders;
            double u0,u1,v0,v1;
            BRepTools::UVBounds(face,u0,u1,v0,v1);
            for(int a=0;a<9;++a) for(int b=0;b<9;++b) {
                auto p=surface.Value(u0+(u1-u0)*a/8.,v0+(v1-v0)*b/8.);
                double err=std::abs(std::hypot(p.X()-x,p.Y()-y)-2.);
                if(!std::isfinite(err)) throw std::runtime_error("nonfinite surface sample");
                out.error=std::max(out.error,err);
                ++out.samples;
            }
        }
        TopLoc_Location loc;
        auto poly=BRep_Tool::Triangulation(face,loc);
        if(poly.IsNull()) throw std::runtime_error("unmeshed face");
        for(int j=1;j<=poly->NbTriangles();++j) {
            int nodes[3];poly->Triangle(j).Get(nodes[0],nodes[1],nodes[2]);
            if(face.Orientation()==TopAbs_REVERSED) std::swap(nodes[1],nodes[2]);
            Key keys[3];
            for(int k=0;k<3;++k) {
                auto p=poly->Node(nodes[k]).Transformed(loc.Transformation());
                keys[k]={std::llround(p.X()*1e8),std::llround(p.Y()*1e8),std::llround(p.Z()*1e8)};
            }
            for(int k=0;k<3;++k) ++directed[{keys[k],keys[(k+1)%3]}];
        }
    }
    out.mesh_closed=!directed.empty();
    int unmatched = 0, overused = 0, collapsed = 0;
    for (const auto& [edge, forward] : directed) {
        const auto opposite = directed.find({edge.second, edge.first});
        const int reverse = opposite == directed.end() ? 0 : opposite->second;
        // When both directions exist, visit this geometric edge once.
        if (reverse && edge.second < edge.first) continue;
        if (edge.first != edge.second && forward == 1 && reverse == 1) continue;
        if (out.mesh_closed) {
            const auto print_point = [](const Key& k) {
                std::cerr << '(' << k[0] / 1e8 << ',' << k[1] / 1e8 << ',' << k[2] / 1e8 << ')';
            };
            std::cerr << "mesh edge ";
            print_point(edge.first);
            std::cerr << " to ";
            print_point(edge.second);
            std::cerr << " forward=" << forward << " reverse=" << reverse << '\n';
        }
        out.mesh_closed = false;
        if (edge.first == edge.second) ++collapsed;
        else if (forward + reverse > 2) ++overused;
        else ++unmatched;
    }
    if (!out.mesh_closed)
        std::cerr << "mesh defects: unmatched_or_misoriented=" << unmatched
                  << " overused=" << overused << " collapsed=" << collapsed << '\n';
    return out;
}
