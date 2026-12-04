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

    mod verdicts {
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value, ValueMap};

        use super::super::{LeafVerdict, leaf_verdicts, max_constraint_residual};
        use crate::trial::ctx_with;

        const ONE_MM: f64 = 1e-3;

        fn length(si_value: f64) -> Value {
            Value::Scalar {
                si_value,
                dimension: DimensionVector::LENGTH,
            }
        }

        fn real(si_value: f64) -> Value {
            Value::Scalar {
                si_value,
                dimension: DimensionVector::DIMENSIONLESS,
            }
        }

        fn lit(value: Value) -> CompiledExpr {
            let ty = value.infer_type();
            CompiledExpr::literal(value, ty)
        }

        fn len_lit(si_value: f64) -> CompiledExpr {
            lit(length(si_value))
        }

        fn cell(member: &str) -> CompiledExpr {
            CompiledExpr::value_ref(ValueCellId::new("P", member), Type::length())
        }

        fn x() -> CompiledExpr {
            cell("x")
        }

        fn cmp(op: BinOp, left: CompiledExpr, right: CompiledExpr) -> CompiledExpr {
            CompiledExpr::binop(op, left, right, Type::Bool)
        }

        fn or(left: CompiledExpr, right: CompiledExpr) -> CompiledExpr {
            cmp(BinOp::Or, left, right)
        }

        fn and(left: CompiledExpr, right: CompiledExpr) -> CompiledExpr {
            cmp(BinOp::And, left, right)
        }

        fn rows(exprs: Vec<CompiledExpr>) -> Vec<(ConstraintNodeId, CompiledExpr)> {
            exprs
                .into_iter()
                .zip(0..)
                .map(|(expr, index)| (ConstraintNodeId::new("P", index), expr))
                .collect()
        }

        fn cells(entries: &[(&str, Value)]) -> ValueMap {
            let mut values = ValueMap::new();
            for (member, value) in entries {
                values.insert(ValueCellId::new("P", *member), value.clone());
            }
            values
        }

        fn at_x(si_value: f64) -> ValueMap {
            cells(&[("x", length(si_value))])
        }

        fn verdicts_of(exprs: Vec<CompiledExpr>, values: &ValueMap) -> Vec<LeafVerdict> {
            leaf_verdicts(&rows(exprs), values, &[], None)
        }

        fn verdict_of(expr: CompiledExpr, values: &ValueMap) -> LeafVerdict {
            let verdicts = verdicts_of(vec![expr], values);
            assert_eq!(verdicts.len(), 1, "one leaf, one verdict: {verdicts:?}");
            verdicts[0]
        }

        fn is_accepted(expr: CompiledExpr, values: &ValueMap) -> bool {
            max_constraint_residual(&rows(vec![expr]), values, &[], None).is_accepted()
        }

        fn violated_by(verdict: LeafVerdict) -> f64 {
            match verdict {
                LeafVerdict::Violated { magnitude } => magnitude,
                other => panic!("expected Violated; got {other:?}"),
            }
        }

        /// Every comparison leaf the verdict tests below judge, with the
        /// values it is judged at.
        fn comparison_cases() -> Vec<(&'static str, CompiledExpr, ValueMap)> {
            let p_q = cells(&[("p", length(0.01)), ("q", length(0.0100005))]);
            vec![
                (
                    "x > 1mm at 1mm",
                    cmp(BinOp::Gt, x(), len_lit(ONE_MM)),
                    at_x(ONE_MM),
                ),
                (
                    "x >= 1mm at 1mm - 1e-15 m",
                    cmp(BinOp::Ge, x(), len_lit(ONE_MM)),
                    at_x(ONE_MM - 1e-15),
                ),
                (
                    "x >= 1mm at 1mm",
                    cmp(BinOp::Ge, x(), len_lit(ONE_MM)),
                    at_x(ONE_MM),
                ),
                (
                    "x > 1mm one ulp above 1mm",
                    cmp(BinOp::Gt, x(), len_lit(ONE_MM)),
                    at_x(ONE_MM.next_up()),
                ),
                (
                    "x > 1mm at NaN",
                    cmp(BinOp::Gt, x(), len_lit(ONE_MM)),
                    at_x(f64::NAN),
                ),
                (
                    "NaN m == 10mm",
                    cmp(BinOp::Eq, len_lit(f64::NAN), len_lit(0.01)),
                    ValueMap::new(),
                ),
                (
                    "undef > undef",
                    cmp(BinOp::Gt, lit(Value::Undef), lit(Value::Undef)),
                    ValueMap::new(),
                ),
                (
                    "x == 1mm with x undef",
                    cmp(BinOp::Eq, x(), len_lit(ONE_MM)),
                    cells(&[("x", Value::Undef)]),
                ),
                (
                    "1.9999999 m > 2 m",
                    cmp(BinOp::Gt, len_lit(1.9999999), len_lit(2.0)),
                    ValueMap::new(),
                ),
                (
                    "2 m >= 2 m",
                    cmp(BinOp::Ge, len_lit(2.0), len_lit(2.0)),
                    ValueMap::new(),
                ),
                (
                    "10mm < 5mm",
                    cmp(BinOp::Lt, len_lit(0.010), len_lit(0.005)),
                    ValueMap::new(),
                ),
                (
                    "3mm <= 5mm",
                    cmp(BinOp::Le, len_lit(0.003), len_lit(0.005)),
                    ValueMap::new(),
                ),
                (
                    "1 == 1.000001",
                    cmp(BinOp::Eq, lit(real(1.0)), lit(real(1.000001))),
                    ValueMap::new(),
                ),
                (
                    "p == q 5e-7 m apart",
                    cmp(BinOp::Eq, cell("p"), cell("q")),
                    p_q,
                ),
                (
                    "x != 1mm at 1mm",
                    cmp(BinOp::Ne, x(), len_lit(ONE_MM)),
                    at_x(ONE_MM),
                ),
                (
                    "x != 1mm at 2mm",
                    cmp(BinOp::Ne, x(), len_lit(ONE_MM)),
                    at_x(2.0 * ONE_MM),
                ),
                (
                    "\"a\" == \"b\"",
                    cmp(
                        BinOp::Eq,
                        lit(Value::String("a".into())),
                        lit(Value::String("b".into())),
                    ),
                    ValueMap::new(),
                ),
            ]
        }

        #[test]
        fn a_strict_leaf_at_its_bound_is_violated_by_zero_and_rejected() {
            let at_bound = || cmp(BinOp::Gt, x(), len_lit(ONE_MM));
            assert_eq!(
                verdict_of(at_bound(), &at_x(ONE_MM)),
                LeafVerdict::Violated { magnitude: 0.0 }
            );
            assert!(!is_accepted(at_bound(), &at_x(ONE_MM)));
        }

        #[test]
        fn an_order_leaf_has_no_acceptance_slack() {
            let ge = || cmp(BinOp::Ge, x(), len_lit(ONE_MM));
            let just_below = at_x(ONE_MM - 1e-15);
            assert!(matches!(
                verdict_of(ge(), &just_below),
                LeafVerdict::Violated { .. }
            ));
            assert!(!is_accepted(ge(), &just_below));
        }

        #[test]
        fn an_order_leaf_that_holds_exactly_is_satisfied() {
            for (label, expr, values) in [
                (
                    "x >= 1mm at 1mm",
                    cmp(BinOp::Ge, x(), len_lit(ONE_MM)),
                    at_x(ONE_MM),
                ),
                (
                    "x > 1mm one ulp above",
                    cmp(BinOp::Gt, x(), len_lit(ONE_MM)),
                    at_x(ONE_MM.next_up()),
                ),
                (
                    "2 m >= 2 m",
                    cmp(BinOp::Ge, len_lit(2.0), len_lit(2.0)),
                    ValueMap::new(),
                ),
                (
                    "3mm <= 5mm",
                    cmp(BinOp::Le, len_lit(0.003), len_lit(0.005)),
                    ValueMap::new(),
                ),
            ] {
                assert_eq!(
                    verdict_of(expr.clone(), &values),
                    LeafVerdict::Satisfied { residual: 0.0 },
                    "{label}"
                );
                let residual = max_constraint_residual(&rows(vec![expr]), &values, &[], None);
                assert!(residual.is_converged(), "{label}: {residual:?}");
            }
        }

        /// Gt violated 1e-7, read from literals and from a cell, and Lt 5e-3:
        /// a violated order leaf misses by `|l − r|`.
        #[test]
        fn a_violated_order_leaf_misses_by_its_distance() {
            let gt_literals = cmp(BinOp::Gt, len_lit(1.9999999), len_lit(2.0));
            let gt_cell = cmp(BinOp::Gt, cell("t"), len_lit(2.0));
            let t = cells(&[("t", length(1.9999999))]);
            let lt = cmp(BinOp::Lt, len_lit(0.010), len_lit(0.005));
            for (label, expr, values, expected, tol) in [
                (
                    "1.9999999 m > 2 m",
                    gt_literals,
                    ValueMap::new(),
                    1e-7,
                    1e-12,
                ),
                ("t > 2 m at 1.9999999 m", gt_cell, t, 1e-7, 1e-12),
                ("10mm < 5mm", lt, ValueMap::new(), 0.005, 1e-15),
            ] {
                let magnitude = violated_by(verdict_of(expr, &values));
                assert!(
                    (magnitude - expected).abs() < tol,
                    "{label}: violated by {magnitude:e}, expected {expected:e}"
                );
            }
        }

        /// An equality leaf follows the toleranced `==` verdict (#6653) and
        /// carries `|l − r|` either way: a satisfied near miss is accepted but
        /// not converged, so the early exit stays tight.
        #[test]
        fn an_equality_leaf_carries_its_distance_whether_satisfied_or_violated() {
            let miss = verdict_of(
                cmp(BinOp::Eq, lit(real(1.0)), lit(real(1.000001))),
                &ValueMap::new(),
            );
            assert!(
                (violated_by(miss) - 1e-6).abs() < 1e-12,
                "1 == 1.000001 misses by 1e-6; got {miss:?}"
            );

            let near = || cmp(BinOp::Eq, cell("p"), cell("q"));
            let p_q = cells(&[("p", length(0.01)), ("q", length(0.0100005))]);
            let LeafVerdict::Satisfied { residual } = verdict_of(near(), &p_q) else {
                panic!("p == q 5e-7 m apart is within the Length floor");
            };
            assert!((residual - 5e-7).abs() < 1e-12, "residual {residual:e}");
            let row = max_constraint_residual(&rows(vec![near()]), &p_q, &[], None);
            assert!(row.is_accepted() && !row.is_converged(), "{row:?}");
        }

        /// `!=` and comparisons of non-numeric operands have no distance: a
        /// false verdict is violated by a fixed 1.0.
        #[test]
        fn a_violated_leaf_without_a_distance_misses_by_one() {
            let strings = cmp(
                BinOp::Eq,
                lit(Value::String("a".into())),
                lit(Value::String("b".into())),
            );
            for (label, expr, values) in [
                (
                    "x != 1mm at 1mm",
                    cmp(BinOp::Ne, x(), len_lit(ONE_MM)),
                    at_x(ONE_MM),
                ),
                ("\"a\" == \"b\"", strings, ValueMap::new()),
            ] {
                assert_eq!(
                    verdict_of(expr, &values),
                    LeafVerdict::Violated { magnitude: 1.0 },
                    "{label}"
                );
            }
            assert_eq!(
                verdict_of(cmp(BinOp::Ne, x(), len_lit(ONE_MM)), &at_x(2.0 * ONE_MM)),
                LeafVerdict::Satisfied { residual: 0.0 }
            );
        }

        /// A NaN operand has no verdict: Undecidable, and rejected with a NaN
        /// residual that is kept, never folded away.
        #[test]
        fn a_nan_operand_is_undecidable_and_rejected() {
            let gt = || cmp(BinOp::Gt, x(), len_lit(ONE_MM));
            assert_eq!(verdict_of(gt(), &at_x(f64::NAN)), LeafVerdict::Undecidable);
            let residual = max_constraint_residual(&rows(vec![gt()]), &at_x(f64::NAN), &[], None);
            assert!(
                !residual.is_accepted() && residual.rejected.is_some_and(f64::is_nan),
                "{residual:?}"
            );
        }

        #[test]
        fn max_constraint_residual_keeps_a_nan_rejected_residual() {
            let nan_equality = cmp(BinOp::Eq, len_lit(f64::NAN), len_lit(0.01));
            let false_row = lit(Value::Bool(false));
            let values = ValueMap::new();
            assert_eq!(
                verdict_of(nan_equality.clone(), &values),
                LeafVerdict::Undecidable
            );
            for (label, constraints) in [
                ("NaN equality alone", vec![nan_equality.clone()]),
                (
                    "NaN equality beside a rejected row",
                    vec![nan_equality, false_row],
                ),
            ] {
                let res = max_constraint_residual(&rows(constraints), &values, &[], None);
                assert!(
                    res.rejected.is_some_and(f64::is_nan),
                    "{label}: the rejected residual must stay NaN, got {res:?}"
                );
            }
        }

        /// Deliberate change: an Undef row was rejected at 10.0 and a
        /// non-numeric comparison at 1.0; both are now Undecidable.
        #[test]
        fn undef_operands_and_an_undef_row_are_undecidable() {
            for (label, expr, values) in [
                (
                    "undef > undef",
                    cmp(BinOp::Gt, lit(Value::Undef), lit(Value::Undef)),
                    ValueMap::new(),
                ),
                (
                    "x == 1mm with x undef",
                    cmp(BinOp::Eq, x(), len_lit(ONE_MM)),
                    cells(&[("x", Value::Undef)]),
                ),
                ("an undef literal row", lit(Value::Undef), ValueMap::new()),
            ] {
                assert_eq!(
                    verdict_of(expr.clone(), &values),
                    LeafVerdict::Undecidable,
                    "{label}"
                );
                assert!(!is_accepted(expr, &values), "{label}");
            }
        }

        #[test]
        fn bool_literal_rows_are_judged_by_their_value() {
            let values = ValueMap::new();
            assert_eq!(
                verdict_of(lit(Value::Bool(true)), &values),
                LeafVerdict::Satisfied { residual: 0.0 }
            );
            assert_eq!(
                verdict_of(lit(Value::Bool(false)), &values),
                LeafVerdict::Violated { magnitude: 1.0 }
            );
            assert_eq!(
                verdict_of(lit(Value::Undef), &values),
                LeafVerdict::Undecidable
            );
        }

        /// Inside one leaf, `Or` and `And` fold with Kleene semantics: a
        /// Satisfied side decides an `Or`, a Violated side decides an `And`,
        /// and an Undecidable side otherwise leaves the leaf Undecidable.
        #[test]
        fn or_and_and_inside_a_leaf_fold_with_kleene_semantics() {
            let at = at_x(1.5 * ONE_MM);
            let above = |mm: f64| cmp(BinOp::Gt, x(), len_lit(mm * ONE_MM));
            let above_nan = || cmp(BinOp::Gt, x(), len_lit(f64::NAN));

            assert_eq!(
                verdict_of(or(above(2.0), above(1.0)), &at),
                LeafVerdict::Satisfied { residual: 0.0 },
                "Or(Violated, Satisfied)"
            );
            assert_eq!(
                verdict_of(or(above(2.0), above_nan()), &at),
                LeafVerdict::Undecidable,
                "Or(Violated, Undecidable)"
            );
            let magnitude = violated_by(verdict_of(
                or(and(above(2.0), above_nan()), above(3.0)),
                &at,
            ));
            assert!(
                (magnitude - 0.5 * ONE_MM).abs() < 1e-15,
                "Or(And(Violated 0.5mm, Undecidable), Violated 1.5mm) is Violated by the \
                 smaller miss; got {magnitude:e}"
            );
        }

        /// An `Or`'s miss is its closer side's: `r <= 10mm or r <= 9mm` at
        /// 10.000001 mm misses by 1e-9, the figure
        /// `infeasible_report_names_the_worst_rejected_row_not_an_accepted_near_miss`
        /// quotes.
        #[test]
        fn an_or_is_violated_by_its_smallest_miss() {
            let below = |mm: f64| cmp(BinOp::Le, cell("r"), len_lit(mm * ONE_MM));
            let r = cells(&[("r", length(0.010000001))]);
            let magnitude = violated_by(verdict_of(or(below(10.0), below(9.0)), &r));
            assert!((magnitude - 1e-9).abs() < 1e-15, "got {magnitude:e}");

            let x_y = cells(&[("x", length(1.999)), ("y", length(2.0))]);
            let either = or(
                cmp(BinOp::Gt, x(), len_lit(2.0)),
                cmp(BinOp::Gt, cell("y"), len_lit(1.0)),
            );
            assert_eq!(
                verdict_of(either, &x_y),
                LeafVerdict::Satisfied { residual: 0.0 },
                "an Or with one satisfied side"
            );
        }

        #[test]
        fn one_verdict_per_top_level_leaf_conjunct_in_order() {
            let a = cmp(BinOp::Ge, x(), len_lit(ONE_MM));
            let b = cmp(BinOp::Gt, x(), len_lit(2.0 * ONE_MM));
            let c = cmp(BinOp::Gt, x(), len_lit(f64::NAN));
            let verdicts = verdicts_of(vec![and(a, b), c], &at_x(1.5 * ONE_MM));
            assert_eq!(
                verdicts.len(),
                3,
                "`a ∧ b` then `c` is three leaves: {verdicts:?}"
            );
            assert_eq!(verdicts[0], LeafVerdict::Satisfied { residual: 0.0 });
            assert!(matches!(verdicts[1], LeafVerdict::Violated { .. }));
            assert_eq!(verdicts[2], LeafVerdict::Undecidable);
        }

        /// Ports the And-split worst (1e-5) and the per-row worst (1e-5).
        #[test]
        fn the_rejected_residual_is_the_worst_violated_leaf() {
            let x_y = cells(&[("x", length(1.9999999)), ("y", length(0.99999))]);
            let and_row = and(
                cmp(BinOp::Gt, x(), len_lit(2.0)),
                cmp(BinOp::Gt, cell("y"), len_lit(1.0)),
            );
            let three_rows = vec![
                cmp(BinOp::Gt, x(), len_lit(1.0)),
                cmp(BinOp::Gt, x(), len_lit(2.0000001)),
                cmp(BinOp::Gt, x(), len_lit(2.00001)),
            ];
            for (label, constraints, values) in [
                ("x > 2 ∧ y > 1", vec![and_row], x_y),
                ("three rows at x = 2", three_rows, at_x(2.0)),
            ] {
                let res = max_constraint_residual(&rows(constraints), &values, &[], None);
                let rejected = res.rejected.expect("a violated leaf is rejected");
                assert!(
                    (rejected - 1e-5).abs() < 1e-10,
                    "{label}: worst {rejected:e}"
                );
            }
        }

        #[test]
        fn a_satisfied_or_empty_set_is_accepted_and_converged() {
            for (label, constraints, values) in [
                (
                    "x > 1 m at 5 m",
                    vec![cmp(BinOp::Gt, x(), len_lit(1.0))],
                    at_x(5.0),
                ),
                ("no constraints", vec![], ValueMap::new()),
            ] {
                let res = max_constraint_residual(&rows(constraints), &values, &[], None);
                assert!(
                    res.is_accepted() && res.is_converged() && res.rejected.is_none(),
                    "{label}: {res:?}"
                );
            }
        }

        /// The acceptance verdict IS the checker's: a comparison leaf is
        /// Satisfied exactly when `reify_expr::eval_expr` evaluates it true.
        #[test]
        fn every_comparison_verdict_agrees_with_the_evaluator() {
            for (label, expr, values) in comparison_cases() {
                let satisfied = matches!(
                    verdict_of(expr.clone(), &values),
                    LeafVerdict::Satisfied { .. }
                );
                let checker = reify_expr::eval_expr(&expr, &ctx_with(&values, &[], None));
                assert_eq!(
                    satisfied,
                    checker == Value::Bool(true),
                    "{label}: the checker evaluates {checker:?}"
                );
            }
        }
    }
}
