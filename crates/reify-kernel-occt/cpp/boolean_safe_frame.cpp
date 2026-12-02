#include "boolean_safe_frame.h"

#include <array>
#include <optional>

#include <BRepAdaptor_Curve.hxx>
#include <BRep_Tool.hxx>
#include <GeomAbs_CurveType.hxx>
#include <Precision.hxx>
#include <TopAbs_ShapeEnum.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Edge.hxx>
#include <gp_Dir.hxx>
#include <gp_Trsf.hxx>

namespace occt {

namespace {

using AxisFlags = std::array<bool, 3>;

// The world-frame direction of a straight edge with exactly one infinite end.
std::optional<gp_Dir> semi_infinite_line_direction(const TopoDS_Edge& edge) {
    if (BRep_Tool::Degenerated(edge)) {
        return std::nullopt;
    }
    double first = 0.0;
    double last = 0.0;
    BRep_Tool::Range(edge, first, last);
    if (Precision::IsInfinite(first) == Precision::IsInfinite(last)) {
        return std::nullopt;
    }
    const BRepAdaptor_Curve curve(edge);
    if (curve.GetType() != GeomAbs_Line) {
        return std::nullopt;
    }
    return curve.Line().Direction();
}

AxisFlags axes_a_semi_infinite_line_runs_negative_along(const TopTools_ListOfShape& operands) {
    AxisFlags runs_negative{false, false, false};
    for (TopTools_ListIteratorOfListOfShape it(operands); it.More(); it.Next()) {
        for (TopExp_Explorer ex(it.Value(), TopAbs_EDGE); ex.More(); ex.Next()) {
            const std::optional<gp_Dir> direction =
                semi_infinite_line_direction(TopoDS::Edge(ex.Current()));
            if (!direction) {
                continue;
            }
            for (int axis = 0; axis < 3; ++axis) {
                if (direction->Coord(axis + 1) < -Precision::Angular()) {
                    runs_negative[axis] = true;
                }
            }
        }
    }
    return runs_negative;
}

// Negates every flipped axis; an odd number of negations also swaps x and y, which
// restores det = +1 and keeps every non-negative component non-negative. Built from
// 0 / +-1 entries, so it maps coordinates exactly.
gp_Trsf cube_rotation_flipping(const AxisFlags& flipped) {
    const double fx = flipped[0] ? -1.0 : 1.0;
    const double fy = flipped[1] ? -1.0 : 1.0;
    const double fz = flipped[2] ? -1.0 : 1.0;
    const bool odd_flip_count = (fx * fy * fz) < 0.0;
    gp_Trsf rotation;
    if (odd_flip_count) {
        rotation.SetValues(0.0, fy, 0.0, 0.0,
                           fx, 0.0, 0.0, 0.0,
                           0.0, 0.0, fz, 0.0);
    } else {
        rotation.SetValues(fx, 0.0, 0.0, 0.0,
                           0.0, fy, 0.0, 0.0,
                           0.0, 0.0, fz, 0.0);
    }
    return rotation;
}

} // anonymous namespace

BooleanSafeFrame::BooleanSafeFrame(const TopLoc_Location& world_to_frame)
    : world_to_frame_(world_to_frame) {}

BooleanSafeFrame BooleanSafeFrame::for_operands(const TopTools_ListOfShape& operands) {
    const AxisFlags flipped = axes_a_semi_infinite_line_runs_negative_along(operands);
    if (!flipped[0] && !flipped[1] && !flipped[2]) {
        return BooleanSafeFrame(TopLoc_Location());
    }
    return BooleanSafeFrame(TopLoc_Location(cube_rotation_flipping(flipped)));
}

bool BooleanSafeFrame::is_identity() const {
    return world_to_frame_.IsIdentity();
}

TopoDS_Shape BooleanSafeFrame::enter(const TopoDS_Shape& world_shape) const {
    return world_shape.Moved(world_to_frame_);
}

TopoDS_Shape BooleanSafeFrame::leave(const TopoDS_Shape& frame_shape) const {
    return frame_shape.Moved(world_to_frame_.Inverted());
}

} // namespace occt
