#pragma once
#include <TopoDS_Shape.hxx>
#include <memory>

struct ShapeFacts;
struct MeshData;
struct EdgeData;
#include "rust/cxx.h"

std::unique_ptr<TopoDS_Shape> extrude_rectangle(double x, double y, double z, double w, double d, double height);
std::unique_ptr<TopoDS_Shape> make_box(double x, double y, double z, double w, double d, double h);
std::unique_ptr<TopoDS_Shape> make_cylinder(double x, double y, double z, double radius, double length);
std::unique_ptr<TopoDS_Shape> cut(const TopoDS_Shape& stock, const TopoDS_Shape& tool);
ShapeFacts inspect(const TopoDS_Shape& shape);
MeshData tessellate(const TopoDS_Shape& shape, double linear, double angular);
std::unique_ptr<TopoDS_Shape> make_axis_cylinder(double x, double y, double z, double dx, double dy, double dz, double radius, double length);
rust::Vec<EdgeData> list_edges(const TopoDS_Shape& shape);
std::unique_ptr<TopoDS_Shape> fillet_edge(const TopoDS_Shape& shape, double x1, double y1, double z1, double x2, double y2, double z2, double radius);
