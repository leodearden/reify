//! An auto param's domain policy below the solver: how a composed box treats a
//! strict derived side, and the dimension-default box.

use reify_core::{DimensionVector, Type};
use reify_ir::{AutoParam, dimension_of};

/// What a composed box does with a derived side whose tightest bound is STRICT
/// (`>`/`<`). One variant per consumer named in solver/derive's module doc; a
/// non-strict side is used at its own value under every variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StrictBound {
    /// SEED boxes: the bound's own value — a start point may sit on it.
    Kept,
    /// The general CLAMP box: the side is dropped — a clamp target must never be a
    /// value the strict comparison rejects.
    Dropped,
    /// The γ CLAMP box: one representable value inside (`f64::next_up` on a low
    /// side, `f64::next_down` on a high side) — the closest value at which a
    /// direct `p OP c` / `c OP p` comparison holds, since the checker compares
    /// exactly.
    ///
    /// That guarantee is exact for the DIRECT shape only. A rearranged shape
    /// (`p − k OP c`, `2·p OP c`, …) is directed-rounded by HC4, so an exact
    /// rearrangement stays exact; an inexact one is settled onto the leaf's own
    /// non-strict verdict (`LeafProbe::settled_edge`), but one step inside it
    /// is not guaranteed to satisfy the STRICT leaf (task #7959).
    SteppedInside,
}

impl StrictBound {
    /// The value one derived side contributes to a composed box, or `None` when
    /// the side is dropped. `inward` moves a value one representable step into
    /// the interval from this side.
    pub(crate) fn side_value(
        self,
        side: Option<(f64, bool)>,
        inward: fn(f64) -> f64,
    ) -> Option<f64> {
        let (value, strict) = side?;
        match (strict, self) {
            (false, _) | (true, StrictBound::Kept) => Some(value),
            (true, StrictBound::Dropped) => None,
            (true, StrictBound::SteppedInside) => Some(inward(value)),
        }
    }
}

/// Get default bounds based on dimension type when AutoParam.bounds is None.
fn default_bounds_for(ty: &Type) -> (f64, f64) {
    let dim = dimension_of(ty);
    if dim == DimensionVector::LENGTH {
        (1e-6, 10.0) // 1 micron to 10 meters
    } else if dim == DimensionVector::ANGLE {
        (-std::f64::consts::TAU, std::f64::consts::TAU) // -2π to 2π
    } else {
        (-1e6, 1e6) // dimensionless or other
    }
}

/// Get effective bounds for an AutoParam, falling back to dimension-based defaults.
pub(crate) fn effective_bounds(param: &AutoParam) -> (f64, f64) {
    param
        .bounds
        .unwrap_or_else(|| default_bounds_for(&param.param_type))
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use reify_core::{DimensionVector, Type, ValueCellId};
    use reify_ir::AutoParam;

    use super::{StrictBound, effective_bounds};

    const EVERY_POLICY: [StrictBound; 3] = [
        StrictBound::Kept,
        StrictBound::Dropped,
        StrictBound::SteppedInside,
    ];

    fn auto(param_type: Type, bounds: Option<(f64, f64)>) -> AutoParam {
        AutoParam {
            id: ValueCellId::new("Part", "p"),
            param_type,
            bounds,
            free: false,
        }
    }

    #[test]
    fn an_absent_side_contributes_nothing_under_every_policy() {
        for policy in EVERY_POLICY {
            assert_eq!(policy.side_value(None, f64::next_up), None, "{policy:?}");
        }
    }

    #[test]
    fn a_non_strict_side_contributes_its_own_value_under_every_policy() {
        for policy in EVERY_POLICY {
            assert_eq!(
                policy.side_value(Some((2.5, false)), f64::next_up),
                Some(2.5),
                "{policy:?}"
            );
        }
    }

    #[test]
    fn a_strict_side_is_kept_dropped_or_stepped_inside_by_policy() {
        let strict = Some((2.5, true));
        assert_eq!(
            StrictBound::Kept.side_value(strict, f64::next_up),
            Some(2.5)
        );
        assert_eq!(StrictBound::Dropped.side_value(strict, f64::next_up), None);
        assert_eq!(
            StrictBound::SteppedInside.side_value(strict, f64::next_up),
            Some(2.5_f64.next_up())
        );
        assert_eq!(
            StrictBound::SteppedInside.side_value(strict, f64::next_down),
            Some(2.5_f64.next_down())
        );
    }

    #[test]
    fn an_unbounded_param_takes_its_dimension_default_box() {
        assert_eq!(effective_bounds(&auto(Type::length(), None)), (1e-6, 10.0));
        assert_eq!(effective_bounds(&auto(Type::angle(), None)), (-TAU, TAU));
        assert_eq!(
            effective_bounds(&auto(Type::dimensionless_scalar(), None)),
            (-1e6, 1e6)
        );
        let mass = Type::Scalar {
            dimension: DimensionVector::MASS,
        };
        assert_eq!(effective_bounds(&auto(mass, None)), (-1e6, 1e6));
    }

    #[test]
    fn an_explicit_box_wins_over_the_dimension_default() {
        assert_eq!(
            effective_bounds(&auto(Type::length(), Some((0.25, 0.5)))),
            (0.25, 0.5)
        );
    }
}
