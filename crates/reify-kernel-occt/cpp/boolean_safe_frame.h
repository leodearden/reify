#pragma once

// The cube rotation under which every semi-infinite straight edge of a boolean's
// operands points along non-negative axes, so OCCT bounds it correctly: OCCT 7.8.1's
// BndLib::Add(gp_Lin) bounds a semi-infinite line as if its curve direction had no
// negative component, so for a direction that has one the boolean prunes real
// interferences (#9654; tests/harness_occt_measurement/boolean_safe_frame_integration.rs).

#include <variant>

#include <TopLoc_Location.hxx>
#include <TopTools_ListOfShape.hxx>
#include <TopoDS_Shape.hxx>
#include <gp_Dir.hxx>

namespace occt {

// Two semi-infinite straight-edge directions with opposite signs on one axis, which
// no cube rotation makes both non-negative.
struct OpposedSemiInfiniteEdges {
    gp_Dir positive;
    gp_Dir negative;
};

class BooleanSafeFrame {
public:
    static std::variant<BooleanSafeFrame, OpposedSemiInfiniteEdges> for_operands(
        const TopTools_ListOfShape& operands);

    bool is_identity() const;
    TopoDS_Shape enter(const TopoDS_Shape& world_shape) const;
    TopoDS_Shape leave(const TopoDS_Shape& frame_shape) const;

private:
    explicit BooleanSafeFrame(const TopLoc_Location& world_to_frame);

    TopLoc_Location world_to_frame_;
};

} // namespace occt
