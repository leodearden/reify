//! What reify-constraints' unit tests share across modules: value/expression
//! builders, a TrialModel builder, and the FEA-binding dispatch fixture.
//!
//! Each item carries its own `#[cfg(test)]` instead of the `mod` declaration:
//! the adoption-ratchet matcher (`reify_test_support::adoption_ratchet`) cannot
//! follow a test-gated out-of-line module.

#[cfg(test)]
use reify_ir::{ResolutionProblem, ValueMap};

/// A [`crate::TrialModel`] with no user functions and no compute dispatch —
/// the shape the `build_trial_values` and cost-function tests need.
#[cfg(test)]
pub(crate) fn trial_model<'a>(
    base: &'a ValueMap,
    params: &'a [reify_ir::AutoParam],
    cells: &'a [(reify_core::ValueCellId, reify_ir::CompiledExpr)],
) -> crate::TrialModel<'a> {
    crate::TrialModel {
        auto_params: params,
        base_values: base,
        dependent_cells: cells,
        functions: &[],
        dispatch: None,
    }
}

/// Returns a `Value::Scalar` with the given `si_value` and `DimensionVector::LENGTH`.
/// `solutions_agree_*` and `build_perturbation_anchors_*` tests use `Type::length()`, so a
/// fixed-dimension helper avoids repeating the dimension on every call site.
#[cfg(test)]
pub(crate) fn scalar(v: f64) -> reify_ir::Value {
    use reify_core::DimensionVector;
    use reify_ir::Value;
    Value::Scalar {
        si_value: v,
        dimension: DimensionVector::LENGTH,
    }
}

/// Dimensionless (`Real`) auto param with `bounds: None` — the production
/// shape, where `effective_bounds` degrades to `(-1e6, 1e6)`.
#[cfg(test)]
pub(crate) fn real_auto_param(id: reify_core::ValueCellId) -> reify_ir::AutoParam {
    use reify_core::Type;
    reify_ir::AutoParam {
        id,
        param_type: Type::dimensionless_scalar(),
        bounds: None,
        free: true,
    }
}

/// Dimensionless literal expression.
#[cfg(test)]
pub(crate) fn real_lit(v: f64) -> reify_ir::CompiledExpr {
    use reify_core::{DimensionVector, Type};
    reify_ir::CompiledExpr::literal(
        reify_ir::Value::Scalar {
            si_value: v,
            dimension: DimensionVector::DIMENSIONLESS,
        },
        Type::dimensionless_scalar(),
    )
}

/// Dimensionless `ValueRef` expression.
#[cfg(test)]
pub(crate) fn real_ref(id: &reify_core::ValueCellId) -> reify_ir::CompiledExpr {
    use reify_core::Type;
    reify_ir::CompiledExpr::value_ref(id.clone(), Type::dimensionless_scalar())
}

/// `<id> OP <v>` as a dimensionless comparison.
#[cfg(test)]
pub(crate) fn cmp_ref_lit(
    op: reify_ir::BinOp,
    id: &reify_core::ValueCellId,
    v: f64,
) -> reify_ir::CompiledExpr {
    use reify_core::Type;
    reify_ir::CompiledExpr::binop(op, real_ref(id), real_lit(v), Type::Bool)
}

/// Wraps expressions into the `(ConstraintNodeId, CompiledExpr)` shape.
#[cfg(test)]
pub(crate) fn as_constraints(
    exprs: Vec<reify_ir::CompiledExpr>,
) -> Vec<(reify_core::ConstraintNodeId, reify_ir::CompiledExpr)> {
    exprs
        .into_iter()
        .enumerate()
        .map(|(i, e)| (reify_core::ConstraintNodeId::new("Derive", i as u32), e))
        .collect()
}

/// The minimal whole-model joint-drive shape, hand-built.
///
/// Mirrors `examples/whole_model_joint_drive.ri`: a `Costed` child whose
/// derived cell `line_cost = unit_cost * quantity_produced` is a DEPENDENT
/// cell — a non-auto value that is a function of the cluster's auto — and a
/// parent objective that reads `line_cost`, NEVER the auto directly.
///
/// That indirection is the whole point of the seam: a solver that does not
/// recompute dependent cells per trial evaluates the objective against
/// `line_cost`'s STALE base value, so the objective is CONSTANT in the auto
/// and Nelder-Mead has no gradient to follow.
///
/// Returns `(auto_params, constraints, base_values, dependent_cells, objective)`.
/// `base_values` deliberately seeds `line_cost` with a stale number that
/// matches NO trial point, so any test reading the stale value gets an
/// unmistakable wrong answer rather than a coincidentally-right one.
#[cfg(test)]
#[allow(clippy::type_complexity)]
pub(crate) fn joint_drive_dependent_cell_fixture() -> (
    Vec<reify_ir::AutoParam>,
    Vec<(reify_core::ConstraintNodeId, reify_ir::CompiledExpr)>,
    ValueMap,
    Vec<(reify_core::ValueCellId, reify_ir::CompiledExpr)>,
    reify_ir::ObjectiveSet,
) {
    use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
    use reify_ir::{AutoParam, BinOp, CompiledExpr, ObjectiveSense, ObjectiveSet, Value};

    let money = Type::Scalar {
        dimension: DimensionVector::MONEY,
    };
    let q_id = ValueCellId::new("Rivet", "quantity_produced");
    let unit_cost_id = ValueCellId::new("Rivet", "unit_cost");
    let line_cost_id = ValueCellId::new("Rivet", "line_cost");

    let mut base = ValueMap::new();
    base.insert(
        unit_cost_id.clone(),
        Value::Scalar {
            si_value: 0.5,
            dimension: DimensionVector::MONEY,
        },
    );
    // STALE: matches no trial point used by any test below.
    base.insert(
        line_cost_id.clone(),
        Value::Scalar {
            si_value: 999.0,
            dimension: DimensionVector::MONEY,
        },
    );

    let auto_params = vec![AutoParam {
        id: q_id.clone(),
        param_type: Type::dimensionless_scalar(),
        bounds: Some((1.0, 100.0)),
        free: true,
    }];

    // Trivially satisfied at every trial point used below (q >= 1.0), so
    // the cost function's violation term stays 0 and the objective term is
    // the only thing that can vary.
    let one = CompiledExpr::literal(
        Value::Scalar {
            si_value: 1.0,
            dimension: DimensionVector::DIMENSIONLESS,
        },
        Type::dimensionless_scalar(),
    );
    let constraints = vec![(
        ConstraintNodeId::new("Rivet", 0),
        CompiledExpr::binop(
            BinOp::Ge,
            CompiledExpr::value_ref(q_id.clone(), Type::dimensionless_scalar()),
            one,
            Type::Bool,
        ),
    )];

    // line_cost = unit_cost * quantity_produced — the stdlib `Costed` Let.
    let dependent_cells = vec![(
        line_cost_id.clone(),
        CompiledExpr::binop(
            BinOp::Mul,
            CompiledExpr::value_ref(unit_cost_id, money.clone()),
            CompiledExpr::value_ref(q_id, Type::dimensionless_scalar()),
            money.clone(),
        ),
    )];

    let objective = ObjectiveSet::single(
        ObjectiveSense::Minimize,
        CompiledExpr::value_ref(line_cost_id, money),
    );

    (auto_params, constraints, base, dependent_cells, objective)
}

// ---- ComputeDispatch hook tests (step-5 RED / step-6 GREEN, task #4880) ----
//
// Hand-builds a single-param FEA-shaped problem: `stress(t) < LIMIT` where `stress`
// is an `@optimized("test::stress")` stub whose body reduces to `Undef` (mirroring
// what `solve_elastic_static` does with no dispatcher attached), plus `minimize t`.
// A `CountingDispatch` mock resolves `"test::stress"` to `K / t`
// (monotone-decreasing in t), so the constraint binds at a unique interior
// t* = K / LIMIT when — and only when — the hook is actually threaded into the
// cost loop.

/// A [`reify_ir::ComputeDispatch`] that resolves exactly `"test::stress"` to
/// `K / t` (reading trial `t` from `args[0]`), counting how many times it was
/// asked to resolve that target. Every other target is `Unregistered`.
#[cfg(test)]
pub(crate) struct CountingDispatch {
    pub(crate) calls: std::sync::atomic::AtomicUsize,
    pub(crate) k: f64,
}

#[cfg(test)]
impl reify_ir::ComputeDispatch for CountingDispatch {
    fn dispatch(&self, target: &str, args: &[reify_ir::Value]) -> reify_ir::ComputeDispatchOutcome {
        if target != "test::stress" {
            return reify_ir::ComputeDispatchOutcome::Unregistered;
        }
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let Some(t) = args.first().and_then(reify_ir::Value::as_f64) else {
            return reify_ir::ComputeDispatchOutcome::Unregistered;
        };
        reify_ir::ComputeDispatchOutcome::Resolved(reify_ir::Value::Scalar {
            si_value: self.k / t,
            dimension: reify_core::DimensionVector::DIMENSIONLESS,
        })
    }
}

/// Builds the shared `stress(t) < LIMIT`, `minimize t` fixture. `K` / `LIMIT` are
/// chosen so the binding point `t* = K / LIMIT = 0.25` sits strictly inside the
/// declared bounds `(0.001, 1.0)` (and away from their `0.5005` midpoint, so a
/// pass that actually reaches the optimum is distinguishable from one that
/// merely reports the unmoved initial guess).
#[cfg(test)]
pub(crate) fn fea_binding_problem() -> (reify_core::ValueCellId, ResolutionProblem) {
    use reify_core::{ConstraintNodeId, Type, ValueCellId, hash::ContentHash};
    use reify_ir::{
        AutoParam, BinOp, CompiledExpr, CompiledFnBody, CompiledFunction, ObjectiveSense,
        ObjectiveSet, Value,
    };

    let params = vec![("t".to_string(), Type::length())];
    let stress_fn = CompiledFunction {
        name: "stress".to_string(),
        doc: None,
        is_pub: false,
        param_defaults: CompiledFunction::no_defaults_for(&params),
        params,
        return_type: Type::dimensionless_scalar(),
        body: CompiledFnBody {
            let_bindings: vec![],
            result_expr: CompiledExpr::literal(Value::Undef, Type::dimensionless_scalar()),
        },
        content_hash: ContentHash::of(b"step5_fea_binding_stress_stub"),
        annotations: vec![],
        optimized_target: Some("test::stress".to_string()),
        type_params: vec![],
    };

    let t_id = ValueCellId::new("Bracket", "t");
    let t_ref = CompiledExpr::value_ref(t_id.clone(), Type::length());
    let stress_call = CompiledExpr::user_function_call(
        "stress".to_string(),
        vec![t_ref.clone()],
        Type::dimensionless_scalar(),
    );
    let limit_lit = CompiledExpr::literal(
        Value::Scalar {
            si_value: 4.0, // LIMIT; with K = 1.0 below, t* = K / LIMIT = 0.25
            dimension: reify_core::DimensionVector::DIMENSIONLESS,
        },
        Type::dimensionless_scalar(),
    );
    let lt_expr = CompiledExpr::binop(BinOp::Lt, stress_call, limit_lit, Type::Bool);
    let objective = ObjectiveSet::single(ObjectiveSense::Minimize, t_ref);

    let problem = ResolutionProblem {
        auto_params: vec![AutoParam {
            id: t_id.clone(),
            param_type: Type::length(),
            bounds: Some((0.001, 1.0)),
            free: false,
        }],
        constraints: vec![(ConstraintNodeId::new("Bracket", 0), lt_expr)],
        current_values: ValueMap::new(),
        objective: Some(objective),
        functions: vec![stress_fn].into(),
        dependent_cells: Vec::new(),
    };
    (t_id, problem)
}
