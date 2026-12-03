//! The solver's regime predicates and its objective-fold primitive
//! (solver-crates-layering D15): the questions the solver, the registry and
//! reify-eval ask about a constraint set or an objective, and the signed
//! weight × value term every weighted-sum fold adds, each answered once here
//! rather than re-derived at each caller.

use reify_core::{DimensionVector, Type};
use reify_ir::{CompiledExpr, ObjectiveSense, ObjectiveSet, ObjectiveTerm};

use crate::inequality::for_each_inequality_leaf;

/// True iff `expr`'s `And` conjunction has a `>=`, `>`, `<=` or `<` leaf, the
/// shape that yields a signed interior slack. `Or` is not descended.
pub fn has_inequality_slack(expr: &CompiledExpr) -> bool {
    let mut found = false;
    for_each_inequality_leaf(expr, |_| found = true);
    found
}

/// True iff a scope gets the default Chebyshev-centre objective: at least one
/// auto, every auto `Type::Scalar`, and some constraint (whether or not it
/// reads an auto) with an inequality slack.
///
/// `build_centrality_objective` additionally declines an auto with non-finite
/// effective bounds, a solver-only check because bounds are runtime values.
pub fn centrality_gate<'a>(
    auto_types: impl IntoIterator<Item = &'a Type>,
    constraints: impl IntoIterator<Item = &'a CompiledExpr>,
) -> bool {
    let mut auto_types = auto_types.into_iter().peekable();
    auto_types.peek().is_some()
        && auto_types.all(|ty| matches!(ty, Type::Scalar { .. }))
        && constraints.into_iter().any(has_inequality_slack)
}

/// True iff a solve under `objective` gets the robustness floor: a Money
/// objective that is not the `cost_robustness_tradeoff` form (whose blend
/// replaces the floor), over constraints with at least one inequality slack.
pub fn robustness_floor_applies<'a>(
    objective: &ObjectiveSet,
    constraints: impl IntoIterator<Item = &'a CompiledExpr>,
) -> bool {
    objective_is_money(objective)
        && objective.cost_robustness_lambda.is_none()
        && constraints.into_iter().any(has_inequality_slack)
}

/// True iff `objective` has at least one term and every term's expression is
/// `Scalar { dimension: MONEY }`.
pub fn objective_is_money(objective: &ObjectiveSet) -> bool {
    !objective.terms.is_empty()
        && objective.terms.iter().all(|term| {
            matches!(
                &term.expr.result_type,
                Type::Scalar { dimension } if *dimension == DimensionVector::MONEY
            )
        })
}

/// `term`'s contribution to a "lower is better" weighted-sum fold at `value`:
/// `weight · value`, negated for `Maximize`. Callers validate `value` first.
pub fn signed_term_contribution(term: &ObjectiveTerm, value: f64) -> f64 {
    let magnitude = term.weight * value;
    match term.sense {
        ObjectiveSense::Minimize => magnitude,
        ObjectiveSense::Maximize => -magnitude,
    }
}
