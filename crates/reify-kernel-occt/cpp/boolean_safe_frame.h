#pragma once

// The cube rotation under which every semi-infinite straight edge of a boolean's
// operands points along non-negative axes, so OCCT bounds it correctly: OCCT 7.8.1's
// BndLib::Add(gp_Lin) opens a semi-infinite line's box toward +axis whatever the
// direction's sign, and the boolean then prunes real interferences (#9654;
// tests/harness_occt_measurement/boolean_safe_frame_integration.rs).

#include <TopLoc_Location.hxx>
#include <TopTools_ListOfShape.hxx>
#include <TopoDS_Shape.hxx>

namespace occt {

class BooleanSafeFrame {
public:
    static BooleanSafeFrame for_operands(const TopTools_ListOfShape& operands);

    bool is_identity() const;
    TopoDS_Shape enter(const TopoDS_Shape& world_shape) const;
    TopoDS_Shape leave(const TopoDS_Shape& frame_shape) const;

private:
    explicit BooleanSafeFrame(const TopLoc_Location& world_to_frame);

    TopLoc_Location world_to_frame_;
};

} // namespace occt
