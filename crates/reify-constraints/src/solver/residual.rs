//! Constraint residuals and violations at a value map: the acceptance verdict
//! and the penalty cost's violation sum.

use reify_core::ConstraintNodeId;
use reify_ir::{BinOp, CompiledExpr, CompiledExprKind, CompiledFunction, Value, ValueMap};

use crate::inequality::for_each_inequality_leaf;
use crate::trial::ctx_with;

/// Absolute acceptance slack for INEQUALITY rows, and the bound under which
/// the early exit treats a seed as already converged. EQUALITY rows are
/// accepted by the `==` verdict itself (`reify_expr::eval_eq`, i.e.
/// `reify_core::scalar_tolerance`; task #6653), see [`RowResidual`].
pub(super) const FEASIBILITY_THRESHOLD: f64 = 1e-12;

// `NM_SD_TOLERANCE` guarantees only that a converged residual reaches
// `FEASIBILITY_THRESHOLD`, so an equality floor below it could reject an
// equality the solver has converged on.
const _: () = assert!(
    FEASIBILITY_THRESHOLD <= reify_core::scalar_tolerance::DEFAULT_ABSOLUTE_FLOOR,
    "every dimension's equality floor must admit the solver's reachable residual"
);

/// The residual of a constraint row at a candidate point, and of the part of
/// it the solver REJECTS there. Rejection is never inferred from `magnitude`:
/// equality rows are judged by the `==` verdict (`reify_expr::eval_eq`),
/// inequality rows against [`FEASIBILITY_THRESHOLD`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RowResidual {
    /// Over every row, accepted ones included: what convergence is judged on.
    magnitude: f64,
    /// The worst residual among the rejected rows, `None` when every row is
    /// accepted: what an Infeasible report quotes. A NaN here is kept, never
    /// folded away, so a rejected row cannot report as a zero residual.
    pub(super) rejected: Option<f64>,
}

impl RowResidual {
    fn accepted(magnitude: f64) -> Self {
        Self {
            magnitude,
            rejected: None,
        }
    }

    fn rejected(magnitude: f64) -> Self {
        Self {
            magnitude,
            rejected: Some(magnitude),
        }
    }

    fn judged(magnitude: f64, accepted: bool) -> Self {
        if accepted {
            Self::accepted(magnitude)
        } else {
            Self::rejected(magnitude)
        }
    }

    /// A NaN magnitude (from a NaN operand) is not a violation, exactly as the
    /// pre-#6653 `f64::max` fold treated it: inequality acceptance is unchanged.
    fn inequality(magnitude: f64) -> Self {
        Self::judged(
            magnitude,
            magnitude.is_nan() || magnitude <= FEASIBILITY_THRESHOLD,
        )
    }

    pub(super) fn is_accepted(&self) -> bool {
        self.rejected.is_none()
    }

    /// Accepted, with every row as tight as the inequality slack.
    pub(super) fn is_converged(&self) -> bool {
        self.is_accepted() && self.magnitude <= FEASIBILITY_THRESHOLD
    }

    /// Both rows must hold (`And`, and every constraint of a set).
    fn all(self, other: Self) -> Self {
        let rejected = match (self.rejected, other.rejected) {
            (Some(a), Some(b)) if a.is_nan() || b.is_nan() => Some(f64::NAN),
            (Some(a), Some(b)) => Some(a.max(b)),
            (one, other) => one.or(other),
        };
        Self {
            magnitude: self.magnitude.max(other.magnitude),
            rejected,
        }
    }

    /// Either row suffices (`Or`).
    fn any(self, other: Self) -> Self {
        let rejected = match (self.rejected, other.rejected) {
            (Some(a), Some(b)) => Some(a.min(b)),
            _ => None,
        };
        Self {
            magnitude: self.magnitude.min(other.magnitude),
            rejected,
        }
    }
}

/// Compute the absolute (L1) residual for a single comparison expression.
///
/// The magnitude is the absolute distance by which the comparison misses, or
/// 0.0 for a satisfied inequality. No squaring, no epsilon offset. Used for
/// accurate feasibility checking (not for optimization cost).
fn comparison_residual(
    op: BinOp,
    left: &CompiledExpr,
    right: &CompiledExpr,
    values: &ValueMap,
    functions: &[CompiledFunction],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> RowResidual {
    let ctx = ctx_with(values, functions, dispatch);
    let lv = reify_expr::eval_expr(left, &ctx);
    let rv = reify_expr::eval_expr(right, &ctx);
    let (Some(l), Some(r)) = (lv.as_f64(), rv.as_f64()) else {
        return RowResidual::rejected(1.0);
    };
    if let Some(holds) = order_holds(op, l, r) {
        return RowResidual::inequality(if holds { 0.0 } else { (l - r).abs() });
    }

    match op {
        BinOp::Eq => RowResidual::judged(
            (l - r).abs(),
            reify_expr::eval_eq(&lv, &rv) == Value::Bool(true),
        ),
        BinOp::Ne if reify_expr::eval_eq(&lv, &rv) == Value::Bool(false) => {
            RowResidual::accepted(0.0)
        }
        _ => RowResidual::rejected(1.0),
    }
}

/// `l OP r` as f64 compares it, for an order comparison (`>`, `>=`, `<`,
/// `<=`); `None` for any other op. The one verdict that both a residual row
/// ([`comparison_residual`]) and a derived bound's check (`LeafProbe`)
/// apply, before any acceptance threshold. A NaN operand never holds.
pub(super) fn order_holds(op: BinOp, l: f64, r: f64) -> Option<bool> {
    match op {
        BinOp::Gt => Some(l > r),
        BinOp::Ge => Some(l >= r),
        BinOp::Lt => Some(l < r),
        BinOp::Le => Some(l <= r),
        _ => None,
    }
}

/// Compute the violation magnitude for a single comparison expression.
///
/// For comparison operators (Gt, Ge, Lt, Le), evaluates the left and right
/// sub-expressions to get numeric values and computes a continuous violation.
/// Returns 0.0 if satisfied. For non-decomposable boolean constraints,
/// uses a fixed penalty when violated.
fn comparison_violation(
    op: BinOp,
    left: &CompiledExpr,
    right: &CompiledExpr,
    values: &ValueMap,
    functions: &[CompiledFunction],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> f64 {
    let ctx = ctx_with(values, functions, dispatch);
    let lv = reify_expr::eval_expr(left, &ctx);
    let rv = reify_expr::eval_expr(right, &ctx);

    match (lv.as_f64(), rv.as_f64()) {
        (Some(l), Some(r)) => match op {
            // For l > r: violation when l <= r, magnitude = (r - l)
            BinOp::Gt => {
                if l > r {
                    0.0
                } else {
                    (r - l + 1e-12).powi(2)
                }
            }
            // For l >= r: violation when l < r
            BinOp::Ge => {
                if l >= r {
                    0.0
                } else {
                    (r - l + 1e-12).powi(2)
                }
            }
            // For l < r: violation when l >= r, magnitude = (l - r)
            BinOp::Lt => {
                if l < r {
                    0.0
                } else {
                    (l - r + 1e-12).powi(2)
                }
            }
            // For l <= r: violation when l > r
            BinOp::Le => {
                if l <= r {
                    0.0
                } else {
                    (l - r + 1e-12).powi(2)
                }
            }
            // For equality: distance squared
            BinOp::Eq => {
                let d = l - r;
                if d.abs() < 1e-15 { 0.0 } else { d.powi(2) }
            }
            BinOp::Ne if reify_expr::eval_eq(&lv, &rv) == Value::Bool(false) => 0.0,
            // Not a comparison
            _ => 1.0,
        },
        // Can't decompose numerically; use fixed penalty
        _ => 1.0,
    }
}

/// Compute the absolute (L1) residual for a single constraint expression.
///
/// Same decomposition structure as `constraint_violation` but returns
/// absolute residual values. An And composite needs both sub-rows
/// ([`RowResidual::all`]); an Or composite needs one ([`RowResidual::any`]).
fn constraint_residual(
    expr: &CompiledExpr,
    values: &ValueMap,
    functions: &[CompiledFunction],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> RowResidual {
    match &expr.kind {
        CompiledExprKind::BinOp { op, left, right } => match op {
            BinOp::Gt | BinOp::Ge | BinOp::Lt | BinOp::Le | BinOp::Eq | BinOp::Ne => {
                comparison_residual(*op, left, right, values, functions, dispatch)
            }
            BinOp::And => constraint_residual(left, values, functions, dispatch)
                .all(constraint_residual(right, values, functions, dispatch)),
            BinOp::Or => constraint_residual(left, values, functions, dispatch)
                .any(constraint_residual(right, values, functions, dispatch)),
            _ => boolean_row_residual(expr, values, functions, dispatch),
        },
        _ => boolean_row_residual(expr, values, functions, dispatch),
    }
}

/// Residual of a row the solver cannot decompose into a comparison: its
/// evaluated truth value, with an undefined row weighted heaviest.
fn boolean_row_residual(
    expr: &CompiledExpr,
    values: &ValueMap,
    functions: &[CompiledFunction],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> RowResidual {
    match reify_expr::eval_expr(expr, &ctx_with(values, functions, dispatch)) {
        Value::Bool(true) => RowResidual::accepted(0.0),
        Value::Bool(false) => RowResidual::rejected(1.0),
        Value::Undef => RowResidual::rejected(10.0),
        _ => RowResidual::rejected(1.0),
    }
}

/// Compute the violation for a single constraint expression.
///
/// Tries to decompose comparison expressions for continuous violation.
/// Falls back to binary penalty for non-decomposable expressions.
fn constraint_violation(
    expr: &CompiledExpr,
    values: &ValueMap,
    functions: &[CompiledFunction],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> f64 {
    // First try decomposing into a comparison
    match &expr.kind {
        CompiledExprKind::BinOp { op, left, right } => {
            match op {
                BinOp::Gt | BinOp::Ge | BinOp::Lt | BinOp::Le | BinOp::Eq | BinOp::Ne => {
                    comparison_violation(*op, left, right, values, functions, dispatch)
                }
                BinOp::And => {
                    // AND: sum violations of both sides
                    constraint_violation(left, values, functions, dispatch)
                        + constraint_violation(right, values, functions, dispatch)
                }
                BinOp::Or => {
                    // OR: minimum violation of both sides
                    let lv = constraint_violation(left, values, functions, dispatch);
                    let rv = constraint_violation(right, values, functions, dispatch);
                    lv.min(rv)
                }
                _ => {
                    // Not a logical/comparison op; evaluate as boolean
                    match reify_expr::eval_expr(expr, &ctx_with(values, functions, dispatch)) {
                        Value::Bool(true) => 0.0,
                        Value::Bool(false) => 1.0,
                        Value::Undef => 10.0,
                        _ => 1.0,
                    }
                }
            }
        }
        _ => {
            // Non-binop expression (e.g., literal bool, function call)
            match reify_expr::eval_expr(expr, &ctx_with(values, functions, dispatch)) {
                Value::Bool(true) => 0.0,
                Value::Bool(false) => 1.0,
                Value::Undef => 10.0,
                _ => 1.0,
            }
        }
    }
}

/// Compute the maximum absolute residual across all constraints (L1 feasibility).
///
/// The magnitude is the worst-case per-constraint absolute residual; the set
/// is accepted only when every row is. Used for binary feasibility decisions
/// instead of sum-of-squares (which can mask small violations).
pub(super) fn max_constraint_residual(
    constraints: &[(ConstraintNodeId, CompiledExpr)],
    values: &ValueMap,
    functions: &[CompiledFunction],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> RowResidual {
    constraints
        .iter()
        .map(|(_, expr)| constraint_residual(expr, values, functions, dispatch))
        .fold(RowResidual::accepted(0.0), RowResidual::all)
}

/// Compute the total violation across all constraints.
///
/// Returns the sum of squared violations. Zero means all constraints
/// are satisfied.
pub(super) fn compute_total_violation(
    constraints: &[(ConstraintNodeId, CompiledExpr)],
    values: &ValueMap,
    functions: &[CompiledFunction],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> f64 {
    constraints
        .iter()
        .map(|(_, expr)| constraint_violation(expr, values, functions, dispatch))
        .sum()
}

/// Collect one signed-slack expression per inequality leaf of `expr`'s `And`
/// conjunction: positive when the leaf is interior (satisfied with margin),
/// negative when violated. `Eq`, `Ne`, `Or` and other ops have no well-defined
/// signed interior slack and contribute nothing. The orientation is
/// [`InequalityLeaf::of`](crate::inequality::InequalityLeaf::of)'s.
pub(super) fn collect_slack_terms(expr: &CompiledExpr, slacks: &mut Vec<CompiledExpr>) {
    for_each_inequality_leaf(expr, |leaf| slacks.push(leaf.slack()));
}

#[cfg(test)]
mod tests {
    use reify_ir::ValueMap;

    #[test]
    fn compute_violation_satisfied_constraint() {
        use super::compute_total_violation;
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // thickness > 2mm, thickness = 5mm → satisfied, violation = 0
        let thickness_ref =
            CompiledExpr::value_ref(ValueCellId::new("Bracket", "thickness"), Type::length());
        let two_mm = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.002,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let expr = CompiledExpr::binop(BinOp::Gt, thickness_ref, two_mm, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("Bracket", "thickness"),
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
        );

        let constraints = vec![(ConstraintNodeId::new("Bracket", 0), expr)];
        let violation = compute_total_violation(&constraints, &values, &[], None);
        assert!(
            violation.abs() < 1e-15,
            "satisfied constraint should have zero violation, got {}",
            violation
        );
    }

    #[test]
    fn compute_violation_violated_constraint() {
        use super::compute_total_violation;
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // thickness > 2mm, thickness = 1mm → violated
        let thickness_ref =
            CompiledExpr::value_ref(ValueCellId::new("Bracket", "thickness"), Type::length());
        let two_mm = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.002,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let expr = CompiledExpr::binop(BinOp::Gt, thickness_ref, two_mm, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("Bracket", "thickness"),
            Value::Scalar {
                si_value: 0.001,
                dimension: DimensionVector::LENGTH,
            },
        );

        let constraints = vec![(ConstraintNodeId::new("Bracket", 0), expr)];
        let violation = compute_total_violation(&constraints, &values, &[], None);
        assert!(
            violation > 0.0,
            "violated constraint should have positive violation"
        );
    }

    #[test]
    fn compute_violation_multiple_constraints() {
        use super::compute_total_violation;
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // constraint 1: thickness > 2mm (satisfied, thickness=5mm)
        let thickness_ref =
            CompiledExpr::value_ref(ValueCellId::new("Bracket", "thickness"), Type::length());
        let two_mm = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.002,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let expr1 = CompiledExpr::binop(BinOp::Gt, thickness_ref, two_mm, Type::Bool);

        // constraint 2: width > 100mm (violated, width=80mm)
        let width_ref =
            CompiledExpr::value_ref(ValueCellId::new("Bracket", "width"), Type::length());
        let hundred_mm = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.100,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let expr2 = CompiledExpr::binop(BinOp::Gt, width_ref, hundred_mm, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("Bracket", "thickness"),
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
        );
        values.insert(
            ValueCellId::new("Bracket", "width"),
            Value::Scalar {
                si_value: 0.080,
                dimension: DimensionVector::LENGTH,
            },
        );

        let constraints = vec![
            (ConstraintNodeId::new("Bracket", 0), expr1),
            (ConstraintNodeId::new("Bracket", 1), expr2),
        ];
        let violation = compute_total_violation(&constraints, &values, &[], None);
        // Only the violated constraint contributes
        assert!(
            violation > 0.0,
            "should have positive violation from width constraint"
        );
    }

    #[test]
    fn comparison_residual_gt_violated_small() {
        use super::comparison_residual;
        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // l=1.9999999, r=2.0: violated by 1e-7
        let l_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.9999999,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let r_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Gt, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert!(
            (res - 1e-7).abs() < 1e-12,
            "Gt violated by 1e-7 should have residual ~1e-7, got {:.2e}",
            res
        );
    }

    #[test]
    fn comparison_residual_ge_satisfied() {
        use super::comparison_residual;
        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let l_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let r_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Ge, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert_eq!(res, 0.0, "Ge with l==r should be satisfied (residual=0)");
    }

    #[test]
    fn comparison_residual_lt_violated() {
        use super::comparison_residual;
        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // l=0.010, r=0.005: Lt violated by 0.005
        let l_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.010,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let r_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Lt, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert!(
            (res - 0.005).abs() < 1e-15,
            "Lt violated by 0.005 should have residual 0.005, got {}",
            res
        );
    }

    #[test]
    fn comparison_residual_le_satisfied() {
        use super::comparison_residual;
        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let l_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.003,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let r_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Le, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert_eq!(res, 0.0, "Le with l<r should be satisfied");
    }

    #[test]
    fn comparison_residual_eq_difference() {
        use super::comparison_residual;
        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let l_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let r_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.000001,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Eq, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert!(
            (res - 1e-6).abs() < 1e-12,
            "Eq with difference 1e-6 should have residual 1e-6, got {:.2e}",
            res
        );
    }

    #[test]
    fn constraint_residual_single_gt() {
        use super::constraint_residual;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // thickness > 2mm, thickness=1.9999999m (violated by 1e-7)
        let thickness_ref = CompiledExpr::value_ref(ValueCellId::new("B", "t"), Type::length());
        let two = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let expr = CompiledExpr::binop(BinOp::Gt, thickness_ref, two, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("B", "t"),
            Value::Scalar {
                si_value: 1.9999999,
                dimension: DimensionVector::LENGTH,
            },
        );

        let res = constraint_residual(&expr, &values, &[], None).magnitude;
        assert!(
            (res - 1e-7).abs() < 1e-12,
            "single Gt constraint_residual should delegate correctly, got {:.2e}",
            res
        );
    }

    #[test]
    fn constraint_residual_and_returns_max() {
        use super::constraint_residual;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // And(x > 2.0 [violated by 1e-7], y > 1.0 [violated by 1e-5])
        let x_ref = CompiledExpr::value_ref(ValueCellId::new("P", "x"), Type::length());
        let two = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let gt_x = CompiledExpr::binop(BinOp::Gt, x_ref, two, Type::Bool);

        let y_ref = CompiledExpr::value_ref(ValueCellId::new("P", "y"), Type::length());
        let one = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let gt_y = CompiledExpr::binop(BinOp::Gt, y_ref, one, Type::Bool);

        let and_expr = CompiledExpr::binop(BinOp::And, gt_x, gt_y, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("P", "x"),
            Value::Scalar {
                si_value: 1.9999999,
                dimension: DimensionVector::LENGTH,
            },
        );
        values.insert(
            ValueCellId::new("P", "y"),
            Value::Scalar {
                si_value: 0.99999,
                dimension: DimensionVector::LENGTH,
            },
        );

        let res = constraint_residual(&and_expr, &values, &[], None).magnitude;
        // max(1e-7, 1e-5) = 1e-5
        assert!(
            (res - 1e-5).abs() < 1e-10,
            "And should return max of sub-residuals, got {:.2e}",
            res
        );
    }

    #[test]
    fn constraint_residual_or_returns_min() {
        use super::constraint_residual;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // Or(x > 2.0 [violated by 1e-3], y > 1.0 [satisfied])
        let x_ref = CompiledExpr::value_ref(ValueCellId::new("P", "x"), Type::length());
        let two = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let gt_x = CompiledExpr::binop(BinOp::Gt, x_ref, two, Type::Bool);

        let y_ref = CompiledExpr::value_ref(ValueCellId::new("P", "y"), Type::length());
        let one = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let gt_y = CompiledExpr::binop(BinOp::Gt, y_ref, one, Type::Bool);

        let or_expr = CompiledExpr::binop(BinOp::Or, gt_x, gt_y, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("P", "x"),
            Value::Scalar {
                si_value: 1.999,
                dimension: DimensionVector::LENGTH,
            },
        );
        values.insert(
            ValueCellId::new("P", "y"),
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
        );

        let res = constraint_residual(&or_expr, &values, &[], None).magnitude;
        assert_eq!(res, 0.0, "Or with one satisfied should return 0.0");
    }

    #[test]
    fn max_constraint_residual_picks_worst() {
        use super::max_constraint_residual;
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // Three constraints: satisfied, violated by 1e-7, violated by 1e-5
        let x_ref = CompiledExpr::value_ref(ValueCellId::new("P", "x"), Type::length());
        let one = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        // x > 1.0, x=2.0 → satisfied
        let c1 = CompiledExpr::binop(BinOp::Gt, x_ref.clone(), one, Type::Bool);

        let two = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0000001,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        // x > 2.0000001, x=2.0 → violated by 1e-7
        let c2 = CompiledExpr::binop(BinOp::Gt, x_ref.clone(), two, Type::Bool);

        let three = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.00001,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        // x > 2.00001, x=2.0 → violated by 1e-5
        let c3 = CompiledExpr::binop(BinOp::Gt, x_ref, three, Type::Bool);

        let constraints = vec![
            (ConstraintNodeId::new("P", 0), c1),
            (ConstraintNodeId::new("P", 1), c2),
            (ConstraintNodeId::new("P", 2), c3),
        ];

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("P", "x"),
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
        );

        let res = max_constraint_residual(&constraints, &values, &[], None).magnitude;
        assert!(
            (res - 1e-5).abs() < 1e-10,
            "should return worst violation ~1e-5, got {:.2e}",
            res
        );
    }

    #[test]
    fn max_constraint_residual_all_satisfied() {
        use super::max_constraint_residual;
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let x_ref = CompiledExpr::value_ref(ValueCellId::new("P", "x"), Type::length());
        let one = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let c1 = CompiledExpr::binop(BinOp::Gt, x_ref, one, Type::Bool);

        let constraints = vec![(ConstraintNodeId::new("P", 0), c1)];

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("P", "x"),
            Value::Scalar {
                si_value: 5.0,
                dimension: DimensionVector::LENGTH,
            },
        );

        let res = max_constraint_residual(&constraints, &values, &[], None).magnitude;
        assert_eq!(res, 0.0, "all satisfied should return 0.0");
    }

    #[test]
    fn max_constraint_residual_empty() {
        use super::max_constraint_residual;

        let constraints = vec![];
        let values = ValueMap::new();
        let res = max_constraint_residual(&constraints, &values, &[], None).magnitude;
        assert_eq!(res, 0.0, "empty constraints should return 0.0");
    }

    #[test]
    fn max_constraint_residual_keeps_a_nan_rejected_residual() {
        use super::max_constraint_residual;
        use reify_core::{ConstraintNodeId, DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let length = |si_value| {
            CompiledExpr::literal(
                Value::Scalar {
                    si_value,
                    dimension: DimensionVector::LENGTH,
                },
                Type::length(),
            )
        };
        let nan_equality = (
            ConstraintNodeId::new("Part", 0),
            CompiledExpr::binop(BinOp::Eq, length(f64::NAN), length(0.01), Type::Bool),
        );
        let false_row = (
            ConstraintNodeId::new("Part", 1),
            CompiledExpr::literal(Value::Bool(false), Type::Bool),
        );
        let values = ValueMap::new();
        for (label, constraints) in [
            ("NaN equality alone", vec![nan_equality.clone()]),
            (
                "NaN equality beside a rejected row",
                vec![nan_equality, false_row],
            ),
        ] {
            let res = max_constraint_residual(&constraints, &values, &[], None);
            assert!(
                res.rejected.is_some_and(f64::is_nan),
                "{label}: the rejected residual must stay NaN, got {res:?}"
            );
        }
    }

    #[test]
    fn constraint_residual_bool_literals() {
        use super::constraint_residual;
        use reify_core::Type;
        use reify_ir::{CompiledExpr, Value};

        let values = ValueMap::new();

        let t = CompiledExpr::literal(Value::Bool(true), Type::Bool);
        assert_eq!(constraint_residual(&t, &values, &[], None,).magnitude, 0.0);

        let f = CompiledExpr::literal(Value::Bool(false), Type::Bool);
        assert_eq!(constraint_residual(&f, &values, &[], None,).magnitude, 1.0);

        let u = CompiledExpr::literal(Value::Undef, Type::Bool);
        assert_eq!(constraint_residual(&u, &values, &[], None,).magnitude, 10.0);
    }

    #[test]
    fn comparison_residual_non_numeric_fallback() {
        use super::comparison_residual;
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr, Value};

        // Non-numeric (Undef) inputs should give fixed penalty 1.0
        let l_expr = CompiledExpr::literal(Value::Undef, Type::Bool);
        let r_expr = CompiledExpr::literal(Value::Undef, Type::Bool);
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Gt, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert_eq!(res, 1.0, "Non-numeric inputs should give residual 1.0");
    }
}
