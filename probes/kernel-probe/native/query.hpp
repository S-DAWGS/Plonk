#pragma once
#include <TopoDS_Shape.hxx>
#include <memory>
#include <cstdint>

struct Facts;
std::unique_ptr<TopoDS_Shape> probe_cut(const TopoDS_Shape&,const TopoDS_Shape&);
Facts probe_inspect(const TopoDS_Shape&,double,double);
