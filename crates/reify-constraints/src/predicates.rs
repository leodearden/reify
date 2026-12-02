//! The solver's predicate home (solver-crates-layering D15): the questions the
//! solver, the registry and reify-eval ask about a constraint set or an
//! objective, answered once here rather than re-derived at each caller.

use reify_core::{DimensionVector, Type};
use reify_ir::{ObjectiveSense, ObjectiveSet, ObjectiveTerm};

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
