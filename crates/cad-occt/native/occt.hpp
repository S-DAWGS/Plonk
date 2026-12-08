#pragma once
#include <TopoDS_Shape.hxx>
#include <memory>

struct ShapeFacts;
struct StepSolid;
struct MeshData;
struct WeldData;
struct EdgeData;
#include "rust/cxx.h"

std::unique_ptr<TopoDS_Shape> extrude_rectangle(double x, double y, double z, double w, double d, double height);
std::unique_ptr<TopoDS_Shape> make_box(double x, double y, double z, double w, double d, double h);
std::unique_ptr<TopoDS_Shape> make_cylinder(double x, double y, double z, double radius, double length);
std::unique_ptr<TopoDS_Shape> cut(const TopoDS_Shape& stock, const TopoDS_Shape& tool);
ShapeFacts inspect(const TopoDS_Shape& shape);
MeshData tessellate(const TopoDS_Shape& shape, double linear, double angular);
WeldData weld_corners(rust::Slice<const double> corners);
std::unique_ptr<TopoDS_Shape> make_axis_cylinder(double x, double y, double z, double dx, double dy, double dz, double radius, double length);
rust::Vec<EdgeData> list_edges(const TopoDS_Shape& shape);
std::unique_ptr<TopoDS_Shape> fillet_edge(const TopoDS_Shape& shape, double x1, double y1, double z1, double x2, double y2, double z2, double radius);
std::unique_ptr<TopoDS_Shape> fuse(const TopoDS_Shape& a, const TopoDS_Shape& b);
std::unique_ptr<TopoDS_Shape> common(const TopoDS_Shape& a, const TopoDS_Shape& b);
std::unique_ptr<TopoDS_Shape> unify(const TopoDS_Shape& shape);
std::unique_ptr<TopoDS_Shape> chamfer_edge(const TopoDS_Shape& shape, double x1, double y1, double z1, double x2, double y2, double z2, double distance);
std::unique_ptr<TopoDS_Shape> shell_solid(const TopoDS_Shape& shape, double px, double py, double pz, double nx, double ny, double nz, double thickness);
std::unique_ptr<TopoDS_Shape> new_compound();
void compound_add(TopoDS_Shape& compound, const TopoDS_Shape& shape);
void write_step(const TopoDS_Shape& shape, rust::Str path);
std::unique_ptr<TopoDS_Shape> read_step(rust::Str path);
rust::Vec<double> offset_outline(rust::Slice<const double> segments, double distance);
rust::Vec<double> face_loops(const TopoDS_Shape& shape, uint32_t index);
std::unique_ptr<TopoDS_Shape> remove_face(const TopoDS_Shape& shape, double x, double y, double z);
std::unique_ptr<TopoDS_Shape> offset_face(const TopoDS_Shape& shape, double x, double y, double z, double distance);
std::unique_ptr<TopoDS_Shape> push_face(const TopoDS_Shape& shape, double px, double py, double pz, double nx, double ny, double nz, double distance);
std::unique_ptr<TopoDS_Shape> round_edges(const TopoDS_Shape& shape, rust::Slice<const double> ends, double size, bool bevel);
std::unique_ptr<TopoDS_Shape> draft_face(const TopoDS_Shape& shape, rust::Slice<const double> v, double degrees);
std::unique_ptr<TopoDS_Shape> transform(const TopoDS_Shape& shape, rust::Slice<const double> m);
rust::Vec<StepSolid> step_solids(rust::Str path);
std::unique_ptr<TopoDS_Shape> step_text_shape(rust::Str text);
std::unique_ptr<TopoDS_Shape> make_profile_prism(rust::Slice<const double> segments, double dx, double dy, double dz);

std::unique_ptr<TopoDS_Shape> make_profile_revolve(rust::Slice<const double> segments,
                                                  rust::Slice<const double> axis, double degrees);
std::unique_ptr<TopoDS_Shape> make_profile_loft(rust::Slice<const double> segments,
                                               rust::Slice<const size_t> lengths);

std::unique_ptr<TopoDS_Shape> make_profile_sweep(rust::Slice<const double> profile,
                                                rust::Slice<const double> path);

std::unique_ptr<TopoDS_Shape> thread_solid(const TopoDS_Shape& stock, rust::Slice<const double> recipe, bool internal, bool left);
rust::Vec<double> thread_site(const TopoDS_Shape& shape, size_t face);
