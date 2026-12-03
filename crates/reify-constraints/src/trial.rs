//! The value map a solver evaluates at a trial vector, and the post-solve
//! scoring map, built over one dependent-cell fold.

use std::collections::HashMap;

use reify_core::ValueCellId;
use reify_ir::{
    AutoParam, CompiledExpr, CompiledFunction, ResolutionProblem, Value, ValueMap, dimension_of,
};

/// Build the expression-eval context every solver layer evaluates through.
///
/// Task #4880: the single place a [`reify_expr::EvalContext`] is constructed for the
/// solver layers and the [`JacobianModel`](crate::JacobianModel) seam. With
/// `dispatch: None` this is exactly `EvalContext::new(values, functions)`
/// — the pre-#4880 code path, byte for byte — so every existing caller and every
/// existing solver test is unaffected (invariant I1). With `Some(d)`, `@optimized`
/// function calls appearing inside constraint / objective expressions (e.g.
/// `solve_elastic_static(..)`) are resolved by `d` instead of body-evaluating to
/// `Value::Undef`, which is what makes FEA-in-the-loop optimisation possible: the
/// hook fires on EVERY Nelder-Mead trial point, so the cost surface actually varies
/// with the auto params the FEA call depends on.
pub(crate) fn ctx_with<'a>(
    values: &'a ValueMap,
    functions: &'a [CompiledFunction],
    dispatch: Option<&'a dyn reify_ir::ComputeDispatch>,
) -> reify_expr::EvalContext<'a> {
    let ctx = reify_expr::EvalContext::new(values, functions);
    match dispatch {
        Some(d) => ctx.with_compute_dispatch(d),
        None => ctx,
    }
}

/// The solve-invariant inputs that turn a trial vector `x` into the
/// [`ValueMap`] the solver evaluates at.  The solver's own trial-point builder
/// and [`JacobianModel`](crate::JacobianModel) both read it, so a Jacobian is
/// taken at the point the solver stands on.
#[derive(Clone, Copy)]
pub struct TrialModel<'a> {
    /// The autos `x` binds, positionally: `x[i]` is `auto_params[i]`.
    pub auto_params: &'a [AutoParam],
    /// Every non-auto cell's value, carried through unchanged unless it is a
    /// dependent cell.
    pub base_values: &'a ValueMap,
    /// Cluster cells that must be recomputed at every trial point (task #5189
    /// β). Empty for every non-clustered solve, which is what keeps the legacy
    /// cost surface bit-identical.
    pub dependent_cells: &'a [(ValueCellId, CompiledExpr)],
    /// User-defined functions available to every expression evaluated at the
    /// trial point.
    pub functions: &'a [CompiledFunction],
    /// `@optimized` compute-dispatch hook (task #4880). `None` on every legacy
    /// path, which evaluates in a plain `EvalContext::new`. `Some(d)`
    /// lets an `@optimized` call (e.g. `solve_elastic_static(..)`) resolve to a
    /// REAL value at every trial point instead of body-evaluating to
    /// `Value::Undef`.
    ///
    /// `reify_ir::ComputeDispatch: Send + Sync`, so a `TrialModel` is
    /// `Send + Sync`, as argmin's `Executor` requires of the cost function
    /// holding one.
    pub dispatch: Option<&'a dyn reify_ir::ComputeDispatch>,
}

impl<'a> TrialModel<'a> {
    /// The trial model of `problem`: its autos, current values, dependent cells
    /// and functions, evaluated through `dispatch`.
    pub fn from_problem(
        problem: &'a ResolutionProblem,
        dispatch: Option<&'a dyn reify_ir::ComputeDispatch>,
    ) -> Self {
        Self {
            auto_params: &problem.auto_params,
            base_values: &problem.current_values,
            dependent_cells: &problem.dependent_cells,
            functions: &problem.functions,
            dispatch,
        }
    }
}

/// Build a ValueMap from the model's base map with the trial point `x`
/// inserted for its autos, then recompute the model's dependent cells AT that
/// trial point.
///
/// Clones the base map (O(1) via PersistentMap structural sharing) and
/// inserts each auto param as a Value::Scalar with the correct dimension.
/// Maps the autos directly to avoid the intermediate HashMap allocation that
/// `build_solved_values` would create — this is the hot path called on
/// every Nelder-Mead iteration.
///
/// # Why the fold exists (task #5189 β, PRD §6.2)
///
/// In a whole-model joint drive the objective typically does not read the auto
/// directly — it reads a DERIVED cell that is a function of the auto (the
/// stdlib `Costed` trait's `line_cost = unit_cost * quantity_produced` is the
/// canonical case). Those derived cells are non-auto values living in
/// `base_values`, so without this fold every trial point re-reads their STALE
/// base value: the objective is constant in the auto and Nelder-Mead has no
/// gradient to follow.
///
/// `dependent_cells` is consumed IN STORED ORDER, and the `EvalContext` is
/// rebuilt against the RUNNING map each iteration so an earlier dependent cell
/// is visible to a later one. That order is a topologically-sorted guarantee
/// produced once by `build_dependent_cells` (reify-eval) and CONSUMED here —
/// never re-derived, so the two can never disagree.
///
/// # INVARIANTS
///
/// - An empty `dependent_cells` skips the fold entirely, leaving the returned
///   map byte-identical to the pre-β behaviour (PRD §6.2). Every non-clustered
///   solve therefore takes exactly the path it took before.
/// - The fold must NEVER overwrite an auto param's trial scalar. Membership
///   (reify-eval's `build_dependent_cells`) already excludes autos by
///   construction — stage (a) keeps only non-auto cells — so this is a
///   backstop against upstream DRIFT, not the primary mechanism. It is
///   enforced rather than assumed because a clobbered auto is silent: the
///   solver would go on to report a solved value for a point it never actually
///   evaluated. A collision is a membership BUG, so debug builds trip a
///   `debug_assert!` naming the offending cell; release builds skip the entry
///   and keep the trial point intact.
///
/// # Panics
///
/// If `x.len() != model.auto_params.len()`. The mapping is positional, so an
/// `x` of any other length names no point at all; silently truncating it would
/// stand the solve at a point it never named.
pub(crate) fn build_trial_values(model: &TrialModel<'_>, x: &[f64]) -> ValueMap {
    assert_eq!(
        model.auto_params.len(),
        x.len(),
        "auto_params and x must have the same length — the mapping is positional"
    );
    let mut values = model.base_values.clone();
    for (param, &val) in model.auto_params.iter().zip(x.iter()) {
        values.insert(
            param.id.clone(),
            Value::Scalar {
                si_value: val,
                dimension: dimension_of(&param.param_type),
            },
        );
    }

    // Auto-collision guard: a linear scan over `params` beats a HashSet at the
    // expected 1–3 autos, and this is the per-Nelder-Mead-iteration hot path.
    fold_dependent_cells(
        &mut values,
        model.dependent_cells,
        model.functions,
        |id| model.auto_params.iter().any(|p| &p.id == id),
        model.dispatch,
    );
    values
}

/// Fold `dependent_cells` into `values` IN STORED ORDER — the single fold
/// authority shared by the per-trial cost surface ([`build_trial_values`]) and
/// the post-solve objective scoring ([`build_scoring_values`]).
///
/// Having one implementation rather than two copies is the drift guard: it
/// extends the PRD §6.3 "single authority" principle from the ORDER itself to
/// its consumers, so the cost surface Nelder-Mead minimises, the score the
/// ranker reports, and reify-eval's post-solve write-back cannot disagree about
/// what a dependent cell is worth at a given point.
///
/// The `EvalContext` is rebuilt against the RUNNING map on each iteration, so
/// an earlier dependent cell is visible to a later one — which is exactly what
/// makes the stored topological order load-bearing rather than incidental.
///
/// `is_solver_owned` identifies ids the SOLVER owns at this point (trial autos
/// for the cost path, solved autos for the scoring path). Such an id must never
/// be overwritten by the fold: reify-eval's `build_dependent_cells` excludes
/// autos by construction, so a collision means upstream membership drifted.
/// Debug builds trip a `debug_assert!` naming the cell; release builds skip the
/// entry and keep the solver's own value.
///
/// An empty `dependent_cells` runs the loop zero times, so it touches neither
/// `values` nor any of the guard work — which keeps every non-clustered solve
/// byte-identical to its pre-joint-drive BEHAVIOUR (PRD §6.2).  What the
/// #5721 split's returned vector costs there is accounted for on
/// [`fold_dependent_cells_skipping_collisions`].
///
/// `dependent_cells` is any stored-order view of the list — a SUBSEQUENCE of
/// the stored order, never a reordering — so a caller that must fold only some
/// cells can filter without cloning them.
///
/// # Hot-path cost model (task #5720)
///
/// This runs on every Nelder-Mead iteration of every multistart, so the cost
/// model is worth stating precisely — a plausible misreading of it leads
/// straight into a borrow-checker dead end.
///
/// - The list arriving here is PRE-FILTERED per component by
///   `SolverRegistry::solve_inner`: a component is handed only the cells whose
///   every transitively-read auto it OWNS. The per-iteration cost is therefore
///   bounded by that component's own cells, not by the whole model's
///   `dependent_cells`. Shrinking the list is the only real lever available,
///   and that filter is it.
/// - The per-cell `reify_expr::EvalContext::new(values, functions)` is NOT the
///   cost. It is a struct of two borrowed references, a zeroed recursion
///   counter and five `None` fields — no allocation, no hashing. The actual
///   per-iteration costs are the expression evaluation and one
///   persistent-`ValueMap` insert per cell, both linear in the (now filtered)
///   list length.
/// - The context CANNOT be hoisted out of the loop. It borrows `values`
///   IMMUTABLY for its whole lifetime, while the loop body needs
///   `values.insert(...)` — a mutable borrow of the same map. A hoist is a
///   borrow-checker impossibility, not a missed optimisation. It is also
///   semantically wrong: rebuilding against the RUNNING map each iteration is
///   exactly what makes an earlier dependent cell visible to a later one, which
///   is what makes the stored topological order load-bearing.
///
/// # Consumers (task #5467)
///
/// PRD2 §3 decision 9 mandates ONE fold body, not per-solver twins. There are
/// now THREE consumer classes, which is why this is `pub(crate)` rather than
/// private (`mod trial` is crate-private, so this is a no-op on the crate's
/// public API):
///
/// 1. `build_trial_values` — the DimensionalSolver residual/cost hot path.
/// 2. `build_scoring_values` — post-solve objective scoring.
/// 3. `cpsat::backtrack_all` — the CP-SAT forward-check, which must
///    materialise dependent cells per trial assignment or a constraint reading
///    only a dependent cell evaluates to a non-`Bool` and is never able to
///    prune. It passes only the cells not yet exact at its depth.
///
/// A fourth (ζ's mixed outer loop) is expected. Do NOT copy this body into a
/// caller: the two invariants a copy silently loses are consumption in STORED
/// topological order with the `EvalContext` rebuilt against the RUNNING map
/// each iteration (PRD §6.3 single-authority-on-order), and the
/// `is_solver_owned` guard that stops a fold from clobbering a trial auto.
///
/// # Split into a reporting sibling (task #5721)
///
/// The body proper lives in
/// [`fold_dependent_cells_skipping_collisions`], which RETURNS the ids it
/// skipped; this function is a thin wrapper that defers the alarm to that
/// list.  The split exists because the collision contract has two halves —
/// the ALARM below, and the SKIP that keeps the solver's value — and before
/// the split only the alarm was reachable under `cargo test`: the per-cell
/// `debug_assert!(false, ..)` panicked at the FIRST collision, so every
/// assertion about what the fold does AFTER skipping was dead code in the
/// debug profile.  Hoisting the decision out makes the skip semantics
/// assertable unconditionally, in both profiles.
///
/// Two consequences of deferring the assert, both deliberate:
///
/// * the alarm now reports EVERY colliding cell rather than only the first,
///   which is strictly more diagnostic for a membership drift that hits
///   several cells at once;
/// * in a debug build the panic therefore fires after the whole list has been
///   folded rather than at the first collision.  That is unobservable: a
///   `debug_assert!` unwinds, and `values` is a `&mut` borrow the caller drops
///   on unwind, so no partially-folded map can escape.
#[inline]
pub(crate) fn fold_dependent_cells<'c>(
    values: &mut ValueMap,
    dependent_cells: impl IntoIterator<Item = &'c (ValueCellId, CompiledExpr)>,
    functions: &[CompiledFunction],
    is_solver_owned: impl Fn(&ValueCellId) -> bool,
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) {
    let collisions = fold_dependent_cells_skipping_collisions(
        values,
        dependent_cells,
        functions,
        is_solver_owned,
        dispatch,
    );
    debug_assert!(
        collisions.is_empty(),
        "fold_dependent_cells: dependent cell(s) {collisions:?} — each \
         collides with an auto param — reify-eval's `build_dependent_cells` \
         excludes autos by construction, so this means upstream membership \
         drifted. Skipping the entries to keep the solver's value."
    );
}

/// [`fold_dependent_cells`]' body, reporting rather than asserting: folds the
/// list exactly as the wrapper's contract describes and RETURNS, in stored
/// order, the ids it skipped because `is_solver_owned` claimed them.
///
/// Do NOT call this from production code — every production caller goes
/// through [`fold_dependent_cells`] and keeps the debug alarm.  That rule is
/// enforced by the VISIBILITY, not by this paragraph (task #5721 review): the
/// function is private rather than `pub(crate)`, so a future sibling module —
/// cpsat already calls the wrapper — cannot pick the alarm-free variant and
/// quietly drop the drift alarm this split exists to strengthen.  The only
/// non-production caller is this file's `mod tests`, which reaches it through
/// `super::`, so private is sufficient.
///
/// It exists so the SKIP half of the collision contract — "pass the entry over
/// and keep the solver's own value" — is assertable in every profile, which it
/// is not through the wrapper: in debug the wrapper's `debug_assert!` unwinds
/// before a caller can inspect the map.
///
/// An empty returned vector is the ONLY correct steady state; a non-empty one
/// means reify-eval's `build_dependent_cells` membership drifted.
///
/// # What the returned vector costs on the hot path
///
/// An empty `dependent_cells` still touches neither `values` nor any of the
/// guard work, which is what keeps every non-clustered solve behaviourally
/// unchanged (PRD §6.2).  It does construct and drop an empty `Vec`, which does
/// not allocate, so a clean fold — the overwhelmingly common case — allocates
/// nothing; in release the `debug_assert!` that consumes the vector is compiled
/// out entirely.  Both this function and its wrapper carry `#[inline]`, so the
/// empty round trip reliably vanishes instead of depending on LLVM to inline an
/// unannotated call on the Nelder-Mead path.
///
/// On a genuinely DRIFTED list a release build now does one `id.clone()` plus
/// a heap allocation per trial where it previously did nothing at all.  That is
/// the degraded mode, not the steady state, and it is what buys the release
/// profile the observable seam its half of the contract is asserted through.
#[inline]
fn fold_dependent_cells_skipping_collisions<'c>(
    values: &mut ValueMap,
    dependent_cells: impl IntoIterator<Item = &'c (ValueCellId, CompiledExpr)>,
    functions: &[CompiledFunction],
    is_solver_owned: impl Fn(&ValueCellId) -> bool,
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> Vec<ValueCellId> {
    let mut collisions = Vec::new();
    for (id, expr) in dependent_cells {
        if is_solver_owned(id) {
            collisions.push(id.clone());
            continue;
        }
        let v = reify_expr::eval_expr(expr, &ctx_with(values, functions, dispatch));
        values.insert(id.clone(), v);
    }
    collisions
}

/// Materialise the ValueMap an objective SCORE is read from: the problem's base
/// values, overlaid with the solver's `solved` autos, then folded through
/// `dependent_cells`.
///
/// Every post-solve scoring site used to build this map inline and WITHOUT the
/// fold, which meant they scored a dependent-cell-driven objective at its stale
/// base value. With the per-trial fold in place that made the optimiser and the
/// scorer measure different objectives. There were FOUR such sites, and each
/// failed differently — which is why they are now routed through ONE function
/// rather than fixed one at a time:
///
/// - the multistart scoring loop and `rank_single`: the reported
///   `objective_score` disagreed with the optimum actually achieved, and a
///   ranking over identical stale scores degenerated to a tie broken by start
///   index (PRD §12 Q2);
/// - `solve_cost_robustness_tradeoff`'s two anchor evaluations: `cost_expr`
///   returned the identical stale number at BOTH anchors, so `cost_max −
///   cost_min` collapsed to 0 and `normalised_blend_term`'s
///   `TRADEOFF_NORMALISATION_RANGE_EPS` guard dropped the cost axis from the
///   blend entirely, for every λ, with no diagnostic;
/// - `solve_lexicographic`'s ε-band anchor in `registry.rs` (esc-5189-7): the
///   band's `obj*` LITERAL was frozen from a stale map while the band's own
///   `cost_expr` is evaluated FOLDED by the next stage, so the two sides of one
///   constraint were measured on different value maps — surfacing as a bogus
///   `ConstraintUnsatisfiable` on a trivially feasible model when the stale
///   value sat on the restrictive side, and as a silently-dropped rank ordering
///   when it sat on the permissive side.
///
/// INVARIANT: no site in this CRATE may materialise a scoring map by hand from
/// `current_values.clone()` overlaid with the solved autos. `SolveResult::Solved`
/// carries only the AUTOS (`build_solved_values`), so a hand-rolled overlay
/// always leaves dependent cells stale — the failure is silent every time, and
/// the fourth occurrence is the argument for enforcing the rule rather than
/// restating it. A `grep` for `current_values.clone()` outside this function and
/// [`build_trial_values`] should return nothing.
///
/// The invariant is deliberately crate-scoped rather than module-scoped: the
/// fourth site lived in `registry.rs`, which a module-scoped rule did not
/// reach. `pub(crate)` exists so that rule is enforceable — a sibling module
/// needing a scoring map calls this rather than rolling its own.
pub(crate) fn build_scoring_values(
    base: &ValueMap,
    solved: &HashMap<ValueCellId, Value>,
    dependent_cells: &[(ValueCellId, CompiledExpr)],
    functions: &[CompiledFunction],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> ValueMap {
    let mut full = base.clone();
    for (id, v) in solved {
        full.insert(id.clone(), v.clone());
    }
    fold_dependent_cells(
        &mut full,
        dependent_cells,
        functions,
        |id| solved.contains_key(id),
        dispatch,
    );
    full
}

#[cfg(test)]
mod tests {
    use reify_ir::{ResolutionProblem, ValueMap};

    use crate::test_support::{
        CountingDispatch, fea_binding_problem, joint_drive_dependent_cell_fixture, trial_model,
    };

    #[test]
    fn build_trial_values_inserts_auto_params() {
        use super::build_trial_values;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, Value};

        let thickness_id = ValueCellId::new("Bracket", "thickness");
        let width_id = ValueCellId::new("Bracket", "width");

        // Base map has width=80mm
        let mut base = ValueMap::new();
        base.insert(
            width_id.clone(),
            Value::Scalar {
                si_value: 0.080,
                dimension: DimensionVector::LENGTH,
            },
        );

        let params = vec![AutoParam {
            id: thickness_id.clone(),
            param_type: Type::length(),
            bounds: Some((0.001, 0.1)),
            free: false,
        }];

        let trial = build_trial_values(&trial_model(&base, &params, &[]), &[0.005]);

        // Auto param should be inserted with correct dimension
        let thickness = trial.get(&thickness_id).expect("thickness should exist");
        match thickness {
            &Value::Scalar {
                si_value,
                dimension,
            } => {
                assert!(
                    (si_value - 0.005).abs() < 1e-15,
                    "si_value should be 0.005, got {}",
                    si_value
                );
                assert_eq!(dimension, DimensionVector::LENGTH);
            }
            other => panic!("expected Scalar, got {:?}", other),
        }

        // Non-auto value should be preserved
        let width = trial.get(&width_id).expect("width should be preserved");
        match width {
            &Value::Scalar { si_value, .. } => {
                assert!((si_value - 0.080).abs() < 1e-15, "width should be 0.080");
            }
            other => panic!("expected Scalar, got {:?}", other),
        }
    }

    #[test]
    fn build_trial_values_multi_param_regression() {
        use super::build_trial_values;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, Value};

        let thickness_id = ValueCellId::new("Bracket", "thickness");
        let angle_id = ValueCellId::new("Bracket", "angle");
        let width_id = ValueCellId::new("Bracket", "width");

        // Base map has a pre-existing non-auto value (width=80mm)
        let mut base = ValueMap::new();
        base.insert(
            width_id.clone(),
            Value::Scalar {
                si_value: 0.080,
                dimension: DimensionVector::LENGTH,
            },
        );

        let params = vec![
            AutoParam {
                id: thickness_id.clone(),
                param_type: Type::length(),
                bounds: Some((0.001, 0.1)),
                free: false,
            },
            AutoParam {
                id: angle_id.clone(),
                param_type: Type::angle(),
                bounds: Some((0.0, std::f64::consts::PI)),
                free: false,
            },
        ];

        let trial = build_trial_values(&trial_model(&base, &params, &[]), &[0.005, 1.2]);

        // First auto param: length with correct dimension
        let thickness = trial.get(&thickness_id).expect("thickness should exist");
        match thickness {
            &Value::Scalar {
                si_value,
                dimension,
            } => {
                assert!(
                    (si_value - 0.005).abs() < 1e-15,
                    "thickness si_value should be 0.005, got {}",
                    si_value
                );
                assert_eq!(dimension, DimensionVector::LENGTH);
            }
            other => panic!("expected Scalar for thickness, got {:?}", other),
        }

        // Second auto param: angle with correct dimension
        let angle = trial.get(&angle_id).expect("angle should exist");
        match angle {
            &Value::Scalar {
                si_value,
                dimension,
            } => {
                assert!(
                    (si_value - 1.2).abs() < 1e-15,
                    "angle si_value should be 1.2, got {}",
                    si_value
                );
                assert_eq!(dimension, DimensionVector::ANGLE);
            }
            other => panic!("expected Scalar for angle, got {:?}", other),
        }

        // Non-auto value should be preserved unchanged
        let width = trial.get(&width_id).expect("width should be preserved");
        match width {
            &Value::Scalar { si_value, .. } => {
                assert!(
                    (si_value - 0.080).abs() < 1e-15,
                    "width should remain 0.080, got {}",
                    si_value
                );
            }
            other => panic!("expected Scalar for width, got {:?}", other),
        }
    }

    #[test]
    fn build_trial_values_empty_params() {
        use super::build_trial_values;
        use reify_core::{DimensionVector, ValueCellId};
        use reify_ir::Value;

        let width_id = ValueCellId::new("Bracket", "width");

        // Base map has one pre-existing value
        let mut base = ValueMap::new();
        base.insert(
            width_id.clone(),
            Value::Scalar {
                si_value: 0.080,
                dimension: DimensionVector::LENGTH,
            },
        );

        // Empty params slice — should return base unchanged
        let trial = build_trial_values(&trial_model(&base, &[], &[]), &[]);

        // Base value preserved
        let width = trial.get(&width_id).expect("width should be preserved");
        match width {
            &Value::Scalar { si_value, .. } => {
                assert!(
                    (si_value - 0.080).abs() < 1e-15,
                    "width should remain 0.080, got {}",
                    si_value
                );
            }
            other => panic!("expected Scalar for width, got {:?}", other),
        }
    }

    /// `TrialModel::from_problem` must wire the problem's autos, current values
    /// and `dependent_cells`: a model that dropped the cells would hand back
    /// `line_cost`'s stale base value (999.0) at every trial point. The other two
    /// inputs, `functions` and `dispatch`, are pinned by the next test.
    #[test]
    fn trial_model_from_problem_folds_the_problems_dependent_cells_at_the_trial_point() {
        use super::{TrialModel, build_trial_values};
        use reify_core::DimensionVector;
        use reify_ir::Value;

        let (auto_params, constraints, base, dependent_cells, objective) =
            joint_drive_dependent_cell_fixture();
        let q_id = auto_params[0].id.clone();
        let line_cost_id = dependent_cells[0].0.clone();
        let problem = ResolutionProblem {
            auto_params,
            constraints,
            current_values: base.clone(),
            objective: Some(objective),
            functions: vec![].into(),
            dependent_cells,
        };
        let model = TrialModel::from_problem(&problem, None);

        let mut line_costs = Vec::new();
        for q in [2.0_f64, 8.0_f64] {
            let values = build_trial_values(&model, &[q]);

            assert_eq!(
                values.get(&q_id),
                Some(&Value::Scalar {
                    si_value: q,
                    dimension: DimensionVector::DIMENSIONLESS,
                }),
                "the auto must hold the trial scalar with its declared dimension"
            );
            for (id, v) in base.iter() {
                if id != &line_cost_id {
                    assert_eq!(
                        values.get(id),
                        Some(v),
                        "base-only cell {id:?} must pass through"
                    );
                }
            }
            assert_eq!(values.len(), base.len() + 1, "only the auto may be added");

            // line_cost = unit_cost * q, with unit_cost = 0.5 USD in the fixture.
            let want = 0.5 * q;
            match values.get(&line_cost_id) {
                Some(&Value::Scalar {
                    si_value,
                    dimension,
                }) => {
                    assert!(
                        (si_value - want).abs() < 1e-12,
                        "line_cost at q={q} must be recomputed as 0.5*q = {want}, got \
                         {si_value} (999.0 means `from_problem` dropped the dependent cells)"
                    );
                    assert_eq!(dimension, DimensionVector::MONEY);
                    line_costs.push(si_value);
                }
                other => panic!("expected a Scalar at line_cost, got {other:?}"),
            }
        }
        assert_ne!(
            line_costs[0], line_costs[1],
            "the dependent cell must differ between the two trial points"
        );
    }

    /// `TrialModel::from_problem` must also wire the problem's `functions` and
    /// the caller's `dispatch`. The dependent cell here is `stress(t)`, an
    /// `@optimized` stub whose body is `Undef`: it folds to `K / t` only when the
    /// call finds `stress` among the functions AND the dispatcher answers its
    /// target. A model that dropped either input folds `Undef` instead.
    #[test]
    fn trial_model_from_problem_evaluates_dependent_cells_with_the_problems_functions_and_dispatch()
    {
        use super::{TrialModel, build_trial_values};
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{CompiledExpr, Value};
        use std::sync::atomic::AtomicUsize;

        let (t_id, mut problem) = fea_binding_problem();
        let stress_id = ValueCellId::new("Bracket", "stress");
        problem.current_values.insert(
            stress_id.clone(),
            Value::Scalar {
                si_value: 999.0,
                dimension: DimensionVector::DIMENSIONLESS,
            },
        );
        problem.dependent_cells = vec![(
            stress_id.clone(),
            CompiledExpr::user_function_call(
                "stress".to_string(),
                vec![CompiledExpr::value_ref(t_id, Type::length())],
                Type::dimensionless_scalar(),
            ),
        )];
        let dispatch = CountingDispatch {
            calls: AtomicUsize::new(0),
            k: 1.0,
        };
        let model = TrialModel::from_problem(&problem, Some(&dispatch));

        for t in [0.25_f64, 0.5_f64] {
            let want = 1.0 / t;
            match build_trial_values(&model, &[t]).get(&stress_id) {
                Some(&Value::Scalar { si_value, .. }) => assert!(
                    (si_value - want).abs() < 1e-12,
                    "stress at t={t} must fold to K/t = {want}, got {si_value} \
                     (999.0 means `from_problem` dropped the dependent cells)"
                ),
                other => panic!(
                    "stress at t={t} must fold to the dispatched Scalar {want}, got \
                     {other:?} (Undef means `from_problem` dropped `functions` or \
                     `dispatch`)"
                ),
            }
        }
    }

    /// The x ↔ auto_params mapping is positional, so an `x` of the wrong
    /// length names no point at all: it must be refused, not truncated to
    /// whichever autos happen to have a coordinate.
    #[test]
    #[should_panic(expected = "the mapping is positional")]
    fn build_trial_values_refuses_an_x_that_does_not_match_auto_params() {
        use super::build_trial_values;
        use reify_core::{Type, ValueCellId};
        use reify_ir::AutoParam;

        let params = vec![
            AutoParam {
                id: ValueCellId::new("Bracket", "thickness"),
                param_type: Type::length(),
                bounds: Some((0.001, 0.1)),
                free: false,
            },
            AutoParam {
                id: ValueCellId::new("Bracket", "angle"),
                param_type: Type::angle(),
                bounds: Some((0.0, std::f64::consts::PI)),
                free: false,
            },
        ];
        let base = ValueMap::new();

        let _ = build_trial_values(&trial_model(&base, &params, &[]), &[0.005]);
    }

    /// Assert two `ValueMap`s hold exactly the same keys bound to exactly the
    /// same values — the teeth behind BT-2's "byte-identical" claim (a
    /// per-key spot check would not catch an EXTRA key the fold inserted).
    #[track_caller]
    fn assert_same_value_map(actual: &ValueMap, expected: &ValueMap, ctx: &str) {
        assert_eq!(
            actual.len(),
            expected.len(),
            "{ctx}: key COUNT differs — actual {:?} vs expected {:?}",
            actual.iter().map(|(k, _)| k).collect::<Vec<_>>(),
            expected.iter().map(|(k, _)| k).collect::<Vec<_>>(),
        );
        for (id, want) in expected.iter() {
            let got = actual
                .get(id)
                .unwrap_or_else(|| panic!("{ctx}: expected key {id:?} is missing"));
            assert_eq!(got, want, "{ctx}: value at {id:?} differs");
        }
    }

    /// BT-2 (PRD §6.2 second INVARIANT) — an empty `dependent_cells` leaves
    /// `build_trial_values` byte-identical to its pre-β 3-arg behaviour.
    ///
    /// This is the regression fence for every non-clustered solve, which is
    /// almost all of them: they must take exactly the path they took before.
    /// The three legacy `build_trial_values_*` tests above already witness the
    /// empty case per-key; this one adds whole-map equality, so an extra key
    /// leaking in from a future fold cannot slip through.
    #[test]
    fn empty_dependent_cells_leaves_build_trial_values_byte_identical() {
        use super::build_trial_values;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, Value};

        let thickness_id = ValueCellId::new("Bracket", "thickness");
        let angle_id = ValueCellId::new("Bracket", "angle");
        let width_id = ValueCellId::new("Bracket", "width");

        let mut base = ValueMap::new();
        base.insert(
            width_id.clone(),
            Value::Scalar {
                si_value: 0.080,
                dimension: DimensionVector::LENGTH,
            },
        );

        let params = vec![
            AutoParam {
                id: thickness_id.clone(),
                param_type: Type::length(),
                bounds: Some((0.001, 0.1)),
                free: false,
            },
            AutoParam {
                id: angle_id.clone(),
                param_type: Type::angle(),
                bounds: Some((0.0, std::f64::consts::PI)),
                free: false,
            },
        ];

        // Hand-built expectation: base ++ the trial autos, nothing else.
        let mut expected = base.clone();
        expected.insert(
            thickness_id,
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
        );
        expected.insert(
            angle_id,
            Value::Scalar {
                si_value: 1.2,
                dimension: DimensionVector::ANGLE,
            },
        );

        assert_same_value_map(
            &build_trial_values(&trial_model(&base, &params, &[]), &[0.005, 1.2]),
            &expected,
            "multi-param, empty dependent_cells",
        );

        // Empty params AND empty dependent_cells: the base map, untouched.
        assert_same_value_map(
            &build_trial_values(&trial_model(&base, &[], &[]), &[]),
            &base,
            "empty params, empty dependent_cells",
        );
    }

    /// The hostile auto-collision fixture shared by the three BT-2 collision
    /// tests below.
    ///
    /// Returns `(auto id, base values, auto params, dependent cells)` for a
    /// malformed `dependent_cells` list whose SOLE entry is keyed on the AUTO's
    /// own id — a list reify-eval's `build_dependent_cells` would never emit,
    /// since stage (a) drops autos by construction.  The entry evaluates to
    /// `unit_cost * unit_cost` = 0.5 * 0.5 = 0.25, which is neither trial point,
    /// so a clobber is unmistakable.
    ///
    /// One fixture, three tests: the unconditional helper-level test, and the
    /// two cfg-gated end-to-end siblings that drive `build_trial_values`. They
    /// must stay on the SAME hostile input or the profile halves stop being
    /// comparable.
    fn hostile_auto_collision_fixture() -> (
        reify_core::ValueCellId,
        ValueMap,
        Vec<reify_ir::AutoParam>,
        Vec<(reify_core::ValueCellId, reify_ir::CompiledExpr)>,
    ) {
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, BinOp, CompiledExpr, Value};

        let q_id = ValueCellId::new("Rivet", "quantity_produced");
        let unit_cost_id = ValueCellId::new("Rivet", "unit_cost");

        let mut base = ValueMap::new();
        base.insert(
            unit_cost_id.clone(),
            Value::Scalar {
                si_value: 0.5,
                dimension: DimensionVector::MONEY,
            },
        );

        let auto_params = vec![AutoParam {
            id: q_id.clone(),
            param_type: Type::dimensionless_scalar(),
            bounds: Some((1.0, 100.0)),
            free: true,
        }];

        let money = Type::Scalar {
            dimension: DimensionVector::MONEY,
        };
        let hostile = vec![(
            q_id.clone(),
            CompiledExpr::binop(
                BinOp::Mul,
                CompiledExpr::value_ref(unit_cost_id.clone(), money.clone()),
                CompiledExpr::value_ref(unit_cost_id, money),
                Type::dimensionless_scalar(),
            ),
        )];

        (q_id, base, auto_params, hostile)
    }

    /// BT-2 never-overwrite-auto INVARIANT — the half that is assertable in
    /// EVERY profile (task #5721 item 3).
    ///
    /// The collision contract has two halves: an ALARM (debug trips a
    /// `debug_assert!` so a reify-eval membership regression cannot reach
    /// production quietly) and a SKIP (the entry is passed over and the
    /// solver's own value survives, so a drifted list degrades rather than
    /// silently corrupting the point Nelder-Mead thinks it is evaluating).
    ///
    /// Before #5721 only the alarm was reachable under `cargo test`: the
    /// per-cell `debug_assert!(false, ...)` panicked at the FIRST collision, so
    /// every assertion about the skip lived downstream of an unconditional
    /// panic and was dead code in the debug profile — which is the profile a
    /// bare `cargo test -p reify-constraints` and every `DF_VERIFY_ROLE=task`
    /// verify run. The skip half was therefore only exercised at merge, where
    /// verify.sh's `--profile both` reaches release.
    ///
    /// [`super::fold_dependent_cells_skipping_collisions`] hoists the collision
    /// DECISION out from behind that assert and returns the skipped ids, so
    /// both halves become assertable here with NO cfg gate and NO
    /// `should_panic`:
    ///
    /// * the returned list is exactly the colliding id — this is where "the
    ///   alarm NAMES the offending cell" is actually pinned, in every profile.
    ///   (The `should_panic` substring never contained the cell name; only the
    ///   formatted message it is a substring of does.)
    /// * the map still holds the trial scalar, not the folded expression's
    ///   value — the release-side skip-and-preserve contract.
    ///
    /// The end-to-end wiring through the real `build_trial_values` call site
    /// stays pinned by the two cfg-gated siblings below; this test deliberately
    /// exercises the extracted helper instead, because that is the only way to
    /// observe the fold BODY running past a collision in a debug build.
    #[test]
    fn fold_skips_a_colliding_cell_and_keeps_the_solver_value_in_either_profile() {
        use reify_core::DimensionVector;
        use reify_ir::Value;

        let (q_id, base, _auto_params, hostile) = hostile_auto_collision_fixture();

        for trial in [2.0_f64, 8.0_f64] {
            // Mirror the state `build_trial_values` hands the fold: the base
            // cells, plus the trial auto already inserted.
            let mut values = base.clone();
            values.insert(
                q_id.clone(),
                Value::Scalar {
                    si_value: trial,
                    dimension: DimensionVector::DIMENSIONLESS,
                },
            );

            let skipped = super::fold_dependent_cells_skipping_collisions(
                &mut values,
                &hostile,
                &[],
                |id| id == &q_id,
                None,
            );

            assert_eq!(
                skipped,
                vec![q_id.clone()],
                "the fold must REPORT the colliding cell by id, so the debug \
                 alarm has something to name and a release build still has a \
                 seam a caller could observe; got {skipped:?}"
            );

            match values.get(&q_id) {
                Some(&Value::Scalar { si_value, .. }) => assert!(
                    (si_value - trial).abs() < 1e-12,
                    "the fold must NEVER overwrite an auto param's trial \
                     scalar: expected {trial}, got {si_value}. A dependent-cell \
                     id colliding with an auto id means upstream membership \
                     drifted; the trial point must still win (0.25 here would \
                     be the folded expression clobbering it)."
                ),
                other => panic!("expected a Scalar at the auto id, got {other:?}"),
            }
        }
    }

    /// BT-2 never-overwrite-auto INVARIANT (PRD §6.2 first INVARIANT) — the
    /// DEBUG half: the alarm must FIRE on the production path.
    ///
    /// Hands the fold a hostile/malformed `dependent_cells` list whose entry id
    /// COLLIDES with an auto param — a list reify-eval's `build_dependent_cells`
    /// would never emit, since stage (a) drops autos by construction. This
    /// guards against upstream membership DRIFT, not against today's contract,
    /// which is exactly why it must be enforced rather than assumed.
    ///
    /// Drives the REAL `build_trial_values` call site rather than the extracted
    /// helper, so what is pinned here is the end-to-end wiring: a membership
    /// regression reaching `build_trial_values` must trip the `debug_assert!`
    /// rather than pass quietly into production.
    ///
    /// What this pins, precisely: that the alarm fires, and that its message
    /// contains "collides with an auto param". It does NOT pin that the alarm
    /// NAMES the offending cell — `should_panic` matches a substring of the
    /// formatted message, and this substring never contained the cell name. The
    /// cell-naming, and the skip-and-preserve behaviour, are pinned in EVERY
    /// profile by
    /// `fold_skips_a_colliding_cell_and_keeps_the_solver_value_in_either_profile`
    /// above.
    ///
    /// One trial point suffices: the panic is unconditional on the collision,
    /// so looping would add nothing, and any assertion placed after the call
    /// would be unreachable. The surviving-trial-scalar half lives in the
    /// `#[cfg(not(debug_assertions))]` sibling below.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "collides with an auto param")]
    fn fold_collision_alarm_fires_on_the_production_path_in_debug() {
        use super::build_trial_values;

        let (_q_id, base, auto_params, hostile) = hostile_auto_collision_fixture();

        let _ = build_trial_values(&trial_model(&base, &auto_params, &hostile), &[2.0_f64]);
    }

    /// BT-2 never-overwrite-auto INVARIANT (PRD §6.2 first INVARIANT) — the
    /// RELEASE half: end-to-end, the trial scalar SURVIVES a collision.
    ///
    /// Same hostile fixture, same `build_trial_values` call site. In release
    /// there is no alarm, so the call runs to completion and the fold must have
    /// skipped the colliding entry rather than clobbering the auto with the
    /// expression's 0.25. Silently clobbering it would corrupt the point
    /// Nelder-Mead thinks it is evaluating, and the corruption would be
    /// invisible — the solver would report a solved auto it never actually
    /// tested.
    ///
    /// This is the profile `DF_VERIFY_ROLE=merge` reaches via verify.sh's
    /// `--profile both`; keeping this sibling is what stops the split from
    /// trading away coverage that exists today. The same skip-and-preserve
    /// contract is pinned at the helper level in EVERY profile by
    /// `fold_skips_a_colliding_cell_and_keeps_the_solver_value_in_either_profile`
    /// above — this sibling adds that the wiring THROUGH `build_trial_values`
    /// still delivers it.
    #[cfg(not(debug_assertions))]
    #[test]
    fn fold_keeps_the_trial_scalar_on_the_production_path_in_release() {
        use super::build_trial_values;
        use reify_ir::Value;

        let (q_id, base, auto_params, hostile) = hostile_auto_collision_fixture();

        for trial in [2.0_f64, 8.0_f64] {
            let values = build_trial_values(&trial_model(&base, &auto_params, &hostile), &[trial]);
            match values.get(&q_id) {
                Some(&Value::Scalar { si_value, .. }) => assert!(
                    (si_value - trial).abs() < 1e-12,
                    "the fold must NEVER overwrite an auto param's trial \
                     scalar: expected {trial}, got {si_value}. A dependent-cell \
                     id colliding with an auto id means upstream membership \
                     drifted; the trial point must still win."
                ),
                other => panic!("expected a Scalar at the auto id, got {other:?}"),
            }
        }
    }

    /// BT-7(b) (PRD §5 decision 5) — the solver-side half of the `@optimized`
    /// exclusion: a cell that reify-eval's membership rule left OUT of
    /// `dependent_cells` must keep its base value across every trial point.
    ///
    /// An `@optimized` cell's value comes from the compute-dispatch registry, and
    /// the contract is a MEMBERSHIP rule: reify-eval decides, once, which cells the
    /// solver may re-fold, and an `@optimized` cell is not one of them — its
    /// dispatched result is authoritative for the whole solve and must survive every
    /// trial point untouched. (Task #4880 note: `build_trial_values` no longer
    /// *inherently* lacks a registry — it now folds through [`ctx_with`], which can
    /// carry a `reify_ir::ComputeDispatch` hook. That does not weaken this test: the
    /// invariant asserted here is exclusion from `dependent_cells`, not the absence
    /// of a dispatcher.) The membership rule
    /// (asserted end-to-end by reify-eval's
    /// `dependent_cells_excludes_optimized_userfunctioncall_cell`) keeps it out
    /// of the list; THIS test pins the consequence at the fold: absent means
    /// frozen, with no bypass path back in.
    #[test]
    fn fold_leaves_cells_absent_from_dependent_cells_untouched() {
        use super::build_trial_values;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, BinOp, CompiledExpr, Value};

        let q_id = ValueCellId::new("Rivet", "quantity_produced");
        let unit_cost_id = ValueCellId::new("Rivet", "unit_cost");
        let line_cost_id = ValueCellId::new("Rivet", "line_cost");
        // Stands in for an @optimized cell: excluded from `dependent_cells`,
        // its value having come from the compute-dispatch registry.
        let dispatched_id = ValueCellId::new("Rivet", "opt_cost");

        let money = Type::Scalar {
            dimension: DimensionVector::MONEY,
        };

        let mut base = ValueMap::new();
        base.insert(
            unit_cost_id.clone(),
            Value::Scalar {
                si_value: 0.5,
                dimension: DimensionVector::MONEY,
            },
        );
        base.insert(
            dispatched_id.clone(),
            Value::Scalar {
                si_value: 42.0,
                dimension: DimensionVector::MONEY,
            },
        );

        let auto_params = vec![AutoParam {
            id: q_id.clone(),
            param_type: Type::dimensionless_scalar(),
            bounds: Some((1.0, 100.0)),
            free: true,
        }];

        // Only the plain coupled cell is present — mirroring what membership
        // emits once the @optimized cell has been dropped.
        let dependent_cells = vec![(
            line_cost_id.clone(),
            CompiledExpr::binop(
                BinOp::Mul,
                CompiledExpr::value_ref(unit_cost_id, money.clone()),
                CompiledExpr::value_ref(q_id, Type::dimensionless_scalar()),
                money,
            ),
        )];

        for trial in [2.0_f64, 8.0_f64] {
            let values = build_trial_values(
                &trial_model(&base, &auto_params, &dependent_cells),
                &[trial],
            );

            match values.get(&dispatched_id) {
                Some(&Value::Scalar { si_value, .. }) => assert!(
                    (si_value - 42.0).abs() < 1e-12,
                    "a cell absent from `dependent_cells` must keep its base \
                     (compute-dispatched) value at trial q={trial}: expected \
                     42.0, got {si_value}"
                ),
                other => panic!("expected the dispatched Scalar, got {other:?}"),
            }

            // Sanity: the cell that IS listed did move, so the test is not
            // passing merely because the fold never ran.
            match values.get(&line_cost_id) {
                Some(&Value::Scalar { si_value, .. }) => assert!(
                    (si_value - 0.5 * trial).abs() < 1e-12,
                    "the LISTED cell must be recomputed at q={trial}: expected \
                     {}, got {si_value}",
                    0.5 * trial
                ),
                other => panic!("expected a Scalar at line_cost, got {other:?}"),
            }
        }
    }
}
