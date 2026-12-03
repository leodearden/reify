//! Constraint-derived parameter bounds (task #5618)
//!
//! `AutoParam.bounds` is **always `None`** in production — all three construction
//! sites hardcode it (`build_auto_param_list` in `reify-eval/src/engine_eval.rs`,
//! and the inline `AutoParam` literals in `Engine::edit_param` and
//! `Engine::edit_source` in `engine_edit.rs`) and no `.ri` surface sets it.  So
//! `effective_bounds` always degrades to `default_bounds_for`, which for a
//! dimensionless Real is `(-1e6, 1e6)`: useless as
//! a seed source, as a Nelder-Mead step scale, and as a clamp target.  A Money
//! objective over an auto bracketed away from 0 (`q >= 1 ∧ q <= 100`) therefore
//! seeded at the fixed `0.01`, outside the synthesised robustness floor's window,
//! and reported a false `RobustnessFloorInfeasible`.
//!
//! These helpers recover a usable box from the order constraints themselves, each
//! leaf read by HC4-revise (`crate::hc4`) on its own.
//! Three consumers, with different obligations — one [`StrictBound`] variant each:
//!
//!   - the SEED box, derived from `problem.constraints` under [`StrictBound::Kept`]
//!     (a start point may sit anywhere, so every inequality contributes);
//!   - the CLAMP box, derived from `effective_constraints` — i.e. INCLUDING the
//!     synthesised floor — under [`StrictBound::Dropped`].  A clamp target is a value
//!     the solver will actually return, so a `Gt`-sourced bound must never become
//!     one: clamping `x > 5mm` to exactly 5mm violates the strict comparison and
//!     would trade a false Infeasible for a different false Infeasible.  This costs
//!     nothing in the case above: `synthesise_floor_constraints` emits its slack
//!     constraints as `Ge`, and the floored bound is strictly interior to the
//!     original `>`/`>=` bound by construction, so the clamp still gets it.
//!   - the γ CLAMP box (tasks #6465, #7883), under `SolveRegime::TradeoffBlend`
//!     only, with [`StrictBound::SteppedInside`].  γ is floor-free by PRD
//!     §2.4/§8.1, so there is no strictly-interior floored bound for the rule above
//!     to fall back on — and γ does not want one: PRD §8.1's λ=1 answer IS the
//!     boundary.  For a strict bound that infimum is not attained, so the box stops
//!     one representable value inside it, and the λ=1 answer SATISFIES the model's
//!     own strict comparison (`reify check` compares exactly).  This is a THIRD
//!     named case, not a widening of the second; see `SolveRegime::TradeoffBlend`'s
//!     variant doc and the `bounds` match arm in `solve_core_with_sd_tolerance`.
//!
//! The clamp is load-bearing, not just the seed.  Minimising `q + PENALTY_WEIGHT ·
//! (1.02 − q)²` places the penalty method's unconstrained minimiser ~5e-7 BELOW the
//! floor: a penalty method converges to a boundary it is pulled onto from the
//! outside and can never satisfy it to `FEASIBILITY_THRESHOLD = 1e-12`.  Only the
//! clamp snaps that undershoot onto the feasible optimum.

use std::collections::{HashMap, HashSet};

use reify_core::diagnostics::{BoundSide, UnboundedSide, unbounded_auto_clause};
use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
use reify_ir::{
    AutoParam, BinOp, CompiledExpr, CompiledExprKind, CompiledFunction, ResolutionProblem, Value,
    ValueMap, dimension_of,
};

use super::residual::{FEASIBILITY_THRESHOLD, order_holds};
use crate::dependent_reads::{CellReads, DependentCellReads};
use crate::domain::{
    BoundSource, DomainTable, Endpoint, Refuted, Sides, StrictBound, effective_bounds,
};
use crate::hc4;
use crate::inequality::for_each_leaf_conjunct;
use crate::interval::Interval;
use crate::trial::ctx_with;

/// Relative inward nudge applied to a ONE-SIDED constraint-derived seed bound.
///
/// A one-sided derivation has no opposing bound to take a midpoint against (the
/// other side is still the useless `default_bounds_for` end), so the seed is placed
/// just inside the derived bound instead: `bound ± max(SEED_NUDGE_REL × |bound|,
/// SEED_NUDGE_ABS)`.
///
/// `0.1` is 5× `REL_MARGIN`, so a one-sided seed clears the synthesised
/// robustness floor (`slack ≥ max(REL_MARGIN × |bound|, ABS_FLOOR_SI)`) with
/// headroom rather than landing marginally outside it.
const SEED_NUDGE_REL: f64 = 0.1;

/// Absolute floor for the one-sided seed nudge, so the nudge stays strictly
/// positive when the derived bound is ~0 (mirrors `ABS_FLOOR_SI`'s role for the
/// robustness margin).
const SEED_NUDGE_ABS: f64 = 1e-6;

/// Extract initial parameter values from the problem.
///
/// Per auto param, the first applicable of:
///
/// 1. the current value, when present and numeric;
/// 2. the midpoint of an explicit [`AutoParam::bounds`];
/// 3. the auto's SEED box from `table` (task #5618) — midpoint when both sides
///    were derived, otherwise nudged inward from the single derived bound by
///    `max(SEED_NUDGE_REL × |bound|, SEED_NUDGE_ABS)`, clamped into the box;
/// 4. the fixed `0.01` fallback.
///
/// Arm 3 exists because `AutoParam.bounds` is always `None` in production, so arm 2
/// never fires there and an auto bracketed away from 0 (`q >= 1 ∧ q <= 100`) used to
/// seed at `0.01` — outside the synthesised robustness floor's window, which made
/// Nelder-Mead approach the feasible region from the wrong side and report a false
/// `RobustnessFloorInfeasible`. Strict comparisons DO contribute here
/// ([`StrictBound::Kept`]): a start point may sit anywhere, unlike a clamp target.
///
/// `table` is derived from the ORIGINAL constraints: the synthesised robustness
/// floor does not exist yet at seed time.
pub(super) fn extract_initial_point(problem: &ResolutionProblem, table: &DomainTable) -> Vec<f64> {
    problem
        .auto_params
        .iter()
        .zip(table.domains())
        .map(|(param, domain)| {
            if let Some(val) = problem.current_values.get(&param.id)
                && let Some(f) = val.as_f64()
            {
                return f;
            }
            if let Some((lo, hi)) = param.bounds {
                return (lo + hi) / 2.0;
            }
            if let Some((box_lo, box_hi)) = domain.seed_box() {
                let nudge = |v: f64| (SEED_NUDGE_REL * v.abs()).max(SEED_NUDGE_ABS);
                match (domain.lo(), domain.hi()) {
                    (Some(_), Some(_)) => return (box_lo + box_hi) / 2.0,
                    (Some(lo), None) => {
                        return (box_lo + nudge(lo.value())).clamp(box_lo, box_hi);
                    }
                    (None, Some(hi)) => {
                        return (box_hi - nudge(hi.value())).clamp(box_lo, box_hi);
                    }
                    (None, None) => {}
                }
            }
            0.01
        })
        .collect()
}

/// Everything the bound-derivation family reads and nothing it mutates:
/// [`derive_domains`], [`derive_param_intervals`] and the per-leaf worker they
/// share ([`derive_from_leaf`]), to which it is also the
/// [`hc4::OperandClassifier`]. A lookup the whole family needs is a new MEMBER
/// here rather than a parameter on every signature.
///
/// Built once per walk by the derivation's entry points; every inner member
/// takes `&DerivationCtx`.
///
/// COST: `auto_reads` is a pure function of `(dependent_cells, auto_params)`,
/// neither of which changes across a resolution — yet it is rebuilt at every
/// entry-point call, which over one resolution is one [`derive_domains`] per
/// solve entry + one per `solve_core_with_sd_tolerance` across the multistart
/// points + the walks `verify_uniqueness` still makes. A model with NO dependent
/// cells pays nothing (`dependent_cell_auto_reads` early-returns an empty
/// map), and otherwise the reachability DFS is dwarfed by the Nelder-Mead fold
/// it precedes — so this is priced, not overlooked. Hoisting it to once per
/// resolution means threading a prebuilt context through all four consumers,
/// which is task #7728 rather than part of the fix this context exists to
/// carry.
struct DerivationCtx<'a> {
    /// The auto params, in the order every [`Sides`] buffer is addressed by.
    autos: &'a [AutoParam],
    /// Position of each auto param within `autos` — the family's test for "is
    /// this ref an auto?".
    auto_index: HashMap<ValueCellId, usize>,
    /// Per dependent cell, the autos it reads TRANSITIVELY and whether a fold
    /// derives it — [`crate::dependent_reads::dependent_cell_auto_reads`]
    /// verbatim, reused rather than reimplemented.
    /// [`DerivationCtx::varies_with_solve`] is the only reader and owns what
    /// each [`CellReads`] answer means here.
    auto_reads: DependentCellReads,
    values: &'a ValueMap,
    functions: &'a [CompiledFunction],
    dispatch: Option<&'a dyn reify_ir::ComputeDispatch>,
}

impl<'a> DerivationCtx<'a> {
    fn new(
        auto_params: &'a [AutoParam],
        dependent_cells: &[(ValueCellId, CompiledExpr)],
        values: &'a ValueMap,
        functions: &'a [CompiledFunction],
        dispatch: Option<&'a dyn reify_ir::ComputeDispatch>,
    ) -> Self {
        Self {
            autos: auto_params,
            auto_index: auto_params
                .iter()
                .enumerate()
                .map(|(i, p)| (p.id.clone(), i))
                .collect(),
            auto_reads: crate::dependent_reads::dependent_cell_auto_reads(
                dependent_cells,
                auto_params,
            ),
            values,
            functions,
            dispatch,
        }
    }

    /// Does a ref to `id` MOVE when the solver moves?
    ///
    /// True for an auto param itself, and for a dependent cell that either
    /// transitively reads one or is UNFOLDABLE (on or downstream of a cycle).
    /// All of them are finite numbers in the map the family evaluates against —
    /// `build_trial_values` binds the autos and folds every cell — so
    /// evaluating is no evidence of constancy, and this is the only question
    /// that separates a bound from a snapshot.
    ///
    /// An unfoldable cell varies whatever it reads: its folded value is an
    /// artefact of fold order, not a function of its reads. Resolving it to
    /// "varies" is the safe direction because the caller is a GUARD, where the
    /// cost of the two errors is not symmetric: treating a constant as varying
    /// only widens a box, while treating a varying cell as constant returns a
    /// wrong answer silently.
    fn varies_with_solve(&self, id: &ValueCellId) -> bool {
        if self.auto_index.contains_key(id) {
            return true;
        }
        match self.auto_reads.lookup(id) {
            CellReads::Foldable(reads) => !reads.is_empty(),
            CellReads::Unfoldable(_) => true,
            CellReads::NotACell => false,
        }
    }

    /// The expression-evaluation context for a far operand. Assembled per
    /// operand, exactly as the family did before these three borrows moved into
    /// the context — [`ctx_with`] is the single place that knows how a
    /// `dispatch` is attached.
    fn eval_ctx(&self) -> reify_expr::EvalContext<'a> {
        ctx_with(self.values, self.functions, self.dispatch)
    }
}

/// Evaluate a constraint operand that must be CONSTANT with respect to the auto
/// params, returning its finite SI value.
///
/// Returns `None` when the operand references any auto param (its value would then
/// vary with the solve, so it is not a bound at all) or when it does not evaluate
/// to a finite `f64`.
///
/// **Reuse note**: this is `robustness_margin_for`'s far-operand evaluation idiom,
/// but with the opposite failure policy — that function falls back to
/// `ABS_FLOOR_SI` when the bound is `Undef`, because a margin that cannot be
/// scaled can still take its absolute floor.  A bound that cannot be evaluated
/// must never become a clamp, so here the whole constraint is skipped.
///
/// The operand's refs come from `CompiledExpr::collect_value_refs()`
/// (`reify-ir/src/expr.rs`), and each is put to [`DerivationCtx::varies_with_solve`].
/// This test is load-bearing for the CLAMP box: that box is derived against
/// `trial_values`, in which the auto params ARE bound and every dependent cell
/// has been FOLDED to a number, so evaluating successfully proves nothing about
/// constancy — an operand that moves with the solve evaluates to a perfectly
/// finite value that is nonetheless not a bound.
///
/// `collect_value_refs` alone was not that test (task #6146). It is a purely
/// SYNTACTIC walk: it recurses into sub-expressions, so an inline
/// `if up then 3.0 else 5.0` is caught, but it never expands
/// `dependent_cells`. A derived cell that reads an auto names no auto itself,
/// so `a >= side` with `side = 3*c` mined this trial's `side` as a HARD lower
/// bound on `a` — then held `a` to it while `c`, and with it the real value of
/// `side`, moved away. `varies_with_solve` closes that by following the cell's
/// transitive auto reads. A cell that reads NO auto (a named alias for a
/// constant, `let yield_limit = 310MPa`) stays minable: nothing about it moves.
///
/// An UNFOLDABLE cell (on or downstream of a cycle) is treated as varying too.
/// The reads map classifies such a cell rather than omitting it, and each
/// consumer names its own safe direction: the registry's fold filter drops it,
/// decomposition couples through it, and this guard refuses to mine it.
///
/// The `floor_applied` gate that decides whether a CLAMP box is built at all is
/// a separate question, settled by task #5711 — not re-litigated here.
///
/// # One policy for all four consumers, and what that costs
///
/// This rejection is applied UNIFORMLY, though the four consumers do not all
/// need it. Only the CLAMP box and `verify_uniqueness`' bracketing predicate
/// require a genuine INVARIANT bound; `extract_initial_point`, the seed boxes
/// of `multistart_points` and the perturbation anchors need
/// only a plausible SEED, for which a trial snapshot of a derived cell would be
/// harmless — and better than the fallback.
///
/// The cost is therefore real and priced, not overlooked: for an auto floored
/// ONLY by a derived cell, `extract_initial_point` falls through to the fixed
/// `0.01` and the seed boxes fall back to `default_bounds_for`, giving up
/// exactly the #5618 improvement those paths exist for. Pinned by
/// `extract_initial_point_derived_cell_floor_falls_through_to_fixed_default`.
///
/// One rule is still preferred over a per-consumer split, on three grounds:
/// the corpus survey (`docs/notes/derived-cell-bound-derivation-survey.md`)
/// found ZERO models of that shape, so the loss is latent; the fallback is the
/// documented pre-#5618 behaviour rather than a new defect; and a second
/// seed/clamp axis here would cross the one [`resolve_bounds`] already carries
/// ([`StrictBound`]), leaving two independent switches for a future reader to
/// keep aligned. If a real model ever pays this cost, the split is a
/// `snapshot_operands_ok` flag on [`DerivationCtx`] and the test above is the
/// assertion that should flip.
fn constant_operand_value(expr: &CompiledExpr, ctx: &DerivationCtx<'_>) -> Option<f64> {
    if expr
        .collect_value_refs()
        .iter()
        .any(|id| ctx.varies_with_solve(id))
    {
        return None;
    }
    reify_expr::eval_expr(expr, &ctx.eval_ctx())
        .as_f64()
        .filter(|v| v.is_finite())
}

/// The single producer of the per-auto domain table: every consumer of an
/// auto's feasible domain reads the table this returns rather than re-mining
/// the constraints.
///
/// Two phases over ONE [`DerivationCtx`] and the ORIGINAL constraints (the
/// robustness floor does not exist yet, so a floor-infeasible but feasible
/// model keeps its `RobustnessFloorInfeasible` diagnosis):
///
/// 1. the pre-solve interval refutation (task #6655): contract EVERY leaf
///    conjunct, auto-free ones included, from the whole real line, relaxed by
///    the solver's own acceptance (`FEASIBILITY_THRESHOLD` for order rows, the
///    #6653 policy for `==`). An empty box is a PROOF that no point is
///    accepted, reported as [`Refuted`] naming the constraint whose narrowing
///    emptied it — before any solver evaluation;
/// 2. one per-leaf walk recording each auto's sides, sourced by constraint,
///    and its blind spots ([`derive_sides`]).
///
/// Phase 1 is the ONLY refutation. Per-leaf sides that still cross after it
/// cross inside the solver's acceptance — a crossing beyond it empties the
/// contraction — so they make a degenerate domain, not a proof
/// (`x >= 1mm ∧ x <= 1mm − 1e-13` is solved, and must not be refuted).
///
/// Explicit `AutoParam.bounds` and `default_bounds_for` are not part of either
/// proof: a box they empty has no constraint to name.
pub(crate) fn derive_domains(
    problem: &ResolutionProblem,
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> Result<DomainTable, Refuted> {
    let ctx = DerivationCtx::new(
        &problem.auto_params,
        &problem.dependent_cells,
        &problem.current_values,
        &problem.functions,
        dispatch,
    );
    refute_by_contraction(&problem.constraints, &ctx)?;
    let Derivation { sides, blind_spots } = derive_sides(&problem.constraints, &ctx);
    Ok(DomainTable::new(&problem.auto_params, sides, blind_spots))
}

/// Phase 1 of [`derive_domains`]: the #6655 HC4 contraction over every leaf.
fn refute_by_contraction(
    constraints: &[(ConstraintNodeId, CompiledExpr)],
    ctx: &DerivationCtx<'_>,
) -> Result<(), Refuted> {
    let mut sources = Vec::new();
    let mut relations = Vec::new();
    for (id, expr) in constraints {
        for_each_leaf_conjunct(expr, &mut |leaf| {
            if let Some(relation) = hc4::Relation::compile(leaf, ctx) {
                relations.push(relation);
                sources.push(id);
            }
        });
    }
    let mut bx = vec![Interval::ENTIRE; ctx.autos.len()];
    let slack = hc4::Slack::Acceptance {
        inequality: FEASIBILITY_THRESHOLD,
    };
    match hc4::contract(&relations, &mut bx, slack) {
        hc4::Contraction::Empty { relation } => Err(Refuted::new(sources[relation].clone())),
        _ => Ok(()),
    }
}

/// What one per-leaf walk over a constraint set yields: each auto's merged
/// [`Sides`], in auto order, and its blind spots.
struct Derivation {
    sides: Vec<Sides>,
    /// Autos some leaf MENTIONS (via `CompiledExpr::collect_value_refs`) while
    /// bounding them on neither side (task #5711, esc-5711-3).
    blind_spots: HashSet<usize>,
}

/// The per-leaf walk: every leaf conjunct, split on `And` by
/// [`for_each_leaf_conjunct`], is read on its own by [`derive_from_leaf`],
/// which tightens the sides of each auto it bounds; an auto the leaf mentions
/// but bounds on neither side is a blind spot.
///
/// **The blind-spot rule is GENERAL, and its reach is wide.** It is
/// deliberately not a list of enumerated shapes: [`derive_from_leaf`] reads
/// any ORDER relation HC4 can compile, one leaf at a time from the whole real
/// line, so what it cannot read derives nothing and abstains. Examples, NOT an
/// exhaustive taxonomy:
///
/// - `Eq` is not a derivation input, yet `constraint x == 10mm` is the
///   canonical DSL way to determine a strict auto
///   (`examples/auto_binding_sites.ri`);
/// - a COUPLED or SUM bound (`y < 5mm - x`, `x + y > 1mm`) bounds neither param
///   on its own, since every other auto starts unbounded;
/// - `Or`, `Ne` and `Implies` compile to no relation (`Or` is not split like
///   `And`), so such a conjunct abstains for every param it mentions;
/// - an OPAQUE call — an unrecognised builtin, or a DISPATCH-BACKED predicate
///   (`stress(t) < LIMIT`, the FEA shape this crate's own `fea_binding_problem`
///   fixture uses) — encloses to the whole real line with nothing to invert;
/// - a ref that moves with the solve without being an auto
///   ([`DerivationCtx::varies_with_solve`]) bounds nothing.
///
/// Those missing sides are derivation BLIND SPOTS, not evidence that the user
/// left a side unbounded — the distinction the determinedness evidence
/// ([`default_bounded_strict_autos`]) needs in order to reserve an ENTRY for
/// params positively confirmed unbounded.
///
/// ACCEPTED CONSEQUENCE (review, robustness): because the rule is general, a γ
/// model carrying ONE unreadable constraint abstains for every strict auto that
/// constraint mentions — including one whose sides really are
/// `default_bounds_for`'s. That over-abstention is the deliberate direction of
/// error: it can only turn a `ConstraintNonUnique` error into a `Solved`
/// verdict, never the reverse, and the alternative (reading a blind spot as
/// evidence) was MEASURED to reject valid, bounded models. Narrowing it means
/// teaching the derivation the missing shapes, not tightening the test here.
/// PINNED in `tests/cost_robustness_tradeoff_blend.rs`:
/// `gamma_one_sided_plus_unreadable_conjunct_abstains_to_solved` builds the
/// losing shape, `gamma_one_sided_plus_coefficient_conjunct_stays_non_unique`
/// is its control. Re-deciding the rule means re-deciding those tests.
///
/// Per-conjunct granularity is what the `And` split buys: in
/// `x > 1mm AND y < 5mm - x` the first conjunct is readable and the second is
/// not, and scoring each conjunct alone is what keeps `x` from being called
/// readable on the strength of a DIFFERENT conjunct while the one that
/// actually mentions it is opaque.
///
/// # The MENTIONS test stays syntactic, by design and not by oversight
///
/// It uses the raw `leaf.collect_value_refs()`, so an auto a constraint
/// reaches only THROUGH a derived cell is invisible to it, while the
/// far-operand test ([`DerivationCtx::varies_with_solve`]) IS transitive
/// (task #6146). The asymmetry has a cost: `constraint side >= 5` with
/// `side = 3*c` bounds nothing for strict auto `c` AND never marks `c` a blind
/// spot, so `c` is neither bracketed nor abstaining and the γ path reports
/// `ConstraintNonUnique`. Widening it is NOT a doc-sized change:
/// `dependent_reads::reach_of` would supply the reach, but it needs the
/// cycle-tainted treatment `varies_with_solve` encodes, and growing the set
/// moves models from erroring to `Solved` — a §11.6 verdict change that wants
/// its own regression sweep. Tracked as task #7727.
///
/// Pure function of its inputs — no RNG, clock, solve or mutation.
fn derive_sides(
    constraints: &[(ConstraintNodeId, CompiledExpr)],
    ctx: &DerivationCtx<'_>,
) -> Derivation {
    let mut derivation = Derivation {
        sides: vec![Sides::default(); ctx.autos.len()],
        blind_spots: HashSet::new(),
    };
    if ctx.autos.is_empty() {
        return derivation;
    }
    for (id, expr) in constraints {
        for_each_leaf_conjunct(expr, &mut |leaf| {
            let bounded = derive_from_leaf(leaf, id, ctx, &mut derivation.sides);
            for mentioned in leaf.collect_value_refs() {
                if let Some(&i) = ctx.auto_index.get(&mentioned)
                    && !bounded.contains(&i)
                {
                    derivation.blind_spots.insert(i);
                }
            }
        });
    }
    derivation
}

/// The per-leaf walk over `constraints` alone, without the refutation phase:
/// one [`Sides`] per auto param, in `auto_params` order. Shared by
/// [`derive_domains`]' callers that need sides over a constraint set other
/// than the problem's own (the clamp box over the floor-augmented set).
///
/// Pure function of its inputs — no RNG, clock or mutation of `problem`.
pub(super) fn derive_param_intervals(
    auto_params: &[AutoParam],
    constraints: &[(ConstraintNodeId, CompiledExpr)],
    dependent_cells: &[(ValueCellId, CompiledExpr)],
    values: &ValueMap,
    functions: &[CompiledFunction],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> Vec<Sides> {
    let ctx = DerivationCtx::new(auto_params, dependent_cells, values, functions, dispatch);
    derive_sides(constraints, &ctx).sides
}

/// Per-leaf worker for [`derive_sides`]: HC4-revise ONE leaf conjunct alone,
/// every auto starting at the whole real line, tighten each finite side it
/// narrows into `out` as an [`Endpoint`] sourced by `source`, and return the
/// autos it bounded on at least one side.
///
/// Reads ORDER relations only (`Ge`/`Gt`/`Le`/`Lt`). An `Eq` pin contracts to
/// a point, and a point box makes a composed seed or clamp box discard the
/// sibling inequality sides wholesale, so `==` is read by the refutation phase
/// alone. A leaf that is empty on its own records nothing; the refutation
/// reports it.
///
/// Per leaf, not to a cross-constraint fixpoint, so each side has ONE source
/// leaf and is open only if that leaf is strict. A side the leaf's operator
/// DOMAIN sets rather than its comparison (`sqrt(q) < 3` ⇒ `q >= 0`) is no
/// strict bound, so where a [`LeafProbe`] can check the leaf, a side is open
/// only if the model's evaluator rejects the strict leaf there. Any other leaf
/// keeps its strictness on every side: at worst one ulp lost, the safe
/// direction for every [`StrictBound`] policy.
///
/// HC4 compiles order leaves through the same
/// [`InequalityLeaf::of`](crate::inequality::InequalityLeaf::of) the slack and
/// floor collectors use, so every `l − r >= m` floor slack
/// `synthesise_floor_constraints` emits is a compilable order relation by
/// construction, for any compilable `l` and `r`.
///
/// Takes ONE leaf and does not recurse: an `A AND B` node is not a relation
/// and derives NOTHING; go through [`for_each_leaf_conjunct`].
fn derive_from_leaf(
    leaf: &CompiledExpr,
    source: &ConstraintNodeId,
    ctx: &DerivationCtx<'_>,
    out: &mut [Sides],
) -> Vec<usize> {
    let Some(relation) = hc4::Relation::compile(leaf, ctx).filter(hc4::Relation::is_order) else {
        return Vec::new();
    };
    let mut bx = vec![Interval::ENTIRE; out.len()];
    if relation.revise(&mut bx, hc4::Slack::Exact) == hc4::Revision::Empty {
        return Vec::new();
    }
    let mut probe = LeafProbe::of(leaf, &relation, ctx);
    let mut bounded = Vec::new();
    for (auto, (side, sides)) in bx.iter().zip(out.iter_mut()).enumerate() {
        let mut edge = |value: f64, inward: fn(f64) -> f64| {
            let (value, open) = match probe.as_mut() {
                Some(probe) if probe.auto == auto => probe.settled_edge(value, inward),
                _ => (value, relation.is_strict()),
            };
            let source = BoundSource::Constraint(source.clone());
            if open {
                Endpoint::Open { value, source }
            } else {
                Endpoint::Closed { value, source }
            }
        };
        if side.lo().is_finite() {
            sides.tighten_lo(edge(side.lo(), f64::next_up));
        }
        if side.hi().is_finite() {
            sides.tighten_hi(edge(side.hi(), f64::next_down));
        }
        if side.lo().is_finite() || side.hi().is_finite() {
            bounded.push(auto);
        }
    }
    bounded
}

/// How many ulps [`LeafProbe::settled_edge`] may move a derived side.
const SETTLE_MAX_STEPS: usize = 4;

/// A fully compiled order leaf over ONE Scalar auto and no other moving
/// quantity, evaluated by the model's own evaluator with that auto set to a
/// trial value: what a derived side of the auto is settled onto and judged
/// strict against. Owns one copy of the value map, in which each probe
/// overwrites only the auto's slot.
struct LeafProbe<'p> {
    ctx: &'p DerivationCtx<'p>,
    op: BinOp,
    left: &'p CompiledExpr,
    right: &'p CompiledExpr,
    auto: usize,
    dimension: DimensionVector,
    values: ValueMap,
}

impl<'p> LeafProbe<'p> {
    /// The probe for `leaf`, when the leaf has the shape a probe needs.
    fn of(
        leaf: &'p CompiledExpr,
        relation: &hc4::Relation,
        ctx: &'p DerivationCtx<'p>,
    ) -> Option<Self> {
        let CompiledExprKind::BinOp { op, left, right } = &leaf.kind else {
            return None;
        };
        if !relation.is_fully_representable() {
            return None;
        }
        let auto = Self::single_auto(leaf, ctx)?;
        let Type::Scalar { dimension } = &ctx.autos[auto].param_type else {
            return None;
        };
        Some(Self {
            ctx,
            op: *op,
            left,
            right,
            auto,
            dimension: *dimension,
            values: ctx.values.clone(),
        })
    }

    /// The one auto `leaf` mentions, when it mentions exactly one and no other
    /// moving quantity.
    fn single_auto(leaf: &CompiledExpr, ctx: &DerivationCtx<'_>) -> Option<usize> {
        let mut only = None;
        for id in leaf.collect_value_refs() {
            match hc4::OperandClassifier::classify(ctx, &id) {
                hc4::RefClass::Fixed => {}
                hc4::RefClass::Varying => return None,
                hc4::RefClass::Variable(i) if only.is_none_or(|o| o == i) => only = Some(i),
                hc4::RefClass::Variable(_) => return None,
            }
        }
        only
    }

    /// An HC4-derived side of the auto, as `(value, strict)`.
    ///
    /// HC4 rounds outward, so an inexact rearrangement (`p − k >= m` ⇒
    /// `p >= m + k`) can sit one ulp outside the bound the model's evaluator
    /// accepts — a real-number bound, but a clamp target the floor's own
    /// comparison rejects. The side steps `inward` one ulp at a time, at most
    /// [`SETTLE_MAX_STEPS`], until the leaf's NON-STRICT closure holds there;
    /// one that never settles is kept as derived. It is strict when the leaf is
    /// and the strict leaf does not hold at the settled value.
    fn settled_edge(&mut self, derived: f64, inward: fn(f64) -> f64) -> (f64, bool) {
        let closure = match self.op {
            BinOp::Gt => BinOp::Ge,
            BinOp::Lt => BinOp::Le,
            op => op,
        };
        let mut settled = derived;
        for _ in 0..=SETTLE_MAX_STEPS {
            if self.holds_at(closure, settled) {
                let strict = closure != self.op && !self.holds_at(self.op, settled);
                return (settled, strict);
            }
            settled = inward(settled);
        }
        (derived, closure != self.op)
    }

    /// Whether `left OP right` holds, by [`order_holds`], in the model's
    /// evaluator with the auto at `value`; `false` for anything that does not
    /// evaluate to two numbers.
    fn holds_at(&mut self, op: BinOp, value: f64) -> bool {
        self.values.insert(
            self.ctx.autos[self.auto].id.clone(),
            Value::Scalar {
                si_value: value,
                dimension: self.dimension,
            },
        );
        let eval = ctx_with(&self.values, self.ctx.functions, self.ctx.dispatch);
        let side = |expr: &CompiledExpr| reify_expr::eval_expr(expr, &eval).as_f64();
        match (side(self.left), side(self.right)) {
            (Some(l), Some(r)) => order_holds(op, l, r) == Some(true),
            _ => false,
        }
    }
}

/// The derivation family's operand knowledge, as HC4 consumes it: an auto is a
/// box variable, a ref that [`DerivationCtx::varies_with_solve`] is a moving
/// quantity that bounds nothing, and anything else is evaluated through
/// [`constant_operand_value`], the family's single evaluation path.
impl hc4::OperandClassifier for DerivationCtx<'_> {
    fn classify(&self, id: &ValueCellId) -> hc4::RefClass {
        if let Some(&i) = self.auto_index.get(id) {
            hc4::RefClass::Variable(i)
        } else if self.varies_with_solve(id) {
            hc4::RefClass::Varying
        } else {
            hc4::RefClass::Fixed
        }
    }

    fn evaluate(&self, expr: &CompiledExpr) -> Option<f64> {
        constant_operand_value(expr, self)
    }
}

/// Intersect one derived interval with the param's pre-existing effective bounds.
///
/// Returns `None` when the composed box is empty (`!(lo < hi)`) or non-finite; the
/// caller then falls back to the pre-existing box WHOLESALE.  That guard is what
/// keeps a genuinely floor-empty problem reporting `Infeasible` exactly as it does
/// today: for `x > 10mm ∧ x < 10.3mm` the floored pair inverts (lo ≈ 0.0102 >
/// hi ≈ 0.0101), so no derived box is used at all.
///
/// The base is [`effective_bounds`], not `default_bounds_for`, so an EXPLICIT
/// `AutoParam.bounds` is intersected rather than widened.  The two coincide on
/// every production path (`bounds` is always `None` there), so this only ever
/// tightens behaviour relative to the plain default box.
///
/// Each strict side is mapped through `policy` BEFORE the intersection, so a box
/// that inverts after [`StrictBound::SteppedInside`] (`p > c ∧ p < next_up(c)`,
/// empty in representable floats) takes the same wholesale fallback.
fn compose_interval(
    param: &AutoParam,
    interval: &Sides,
    policy: StrictBound,
) -> Option<(f64, f64)> {
    let (base_lo, base_hi) = effective_bounds(param);
    let lo = policy
        .side_value(interval.lo(), f64::next_up)
        .map_or(base_lo, |v| v.max(base_lo));
    let hi = policy
        .side_value(interval.hi(), f64::next_down)
        .map_or(base_hi, |v| v.min(base_hi));
    (lo.is_finite() && hi.is_finite() && lo < hi).then_some((lo, hi))
}

/// Resolve a usable optimiser box per auto param, composing each derived interval
/// with the param's [`effective_bounds`] and falling back to those bounds
/// wholesale when the composition is degenerate.
///
/// `policy` is [`StrictBound::Dropped`] for the general CLAMP box,
/// [`StrictBound::Kept`] for SEED boxes and [`StrictBound::SteppedInside`] for the
/// γ `SolveRegime::TradeoffBlend` clamp box — see the module doc for
/// all three consumers and why the distinction is load-bearing.
pub(super) fn resolve_bounds(
    auto_params: &[AutoParam],
    intervals: &[Sides],
    policy: StrictBound,
) -> Vec<(f64, f64)> {
    auto_params
        .iter()
        .enumerate()
        .map(|(i, param)| {
            intervals
                .get(i)
                .and_then(|iv| compose_interval(param, iv, policy))
                .unwrap_or_else(|| effective_bounds(param))
        })
        .collect()
}

/// Auto-param indices that appear in at least one constraint conjunct the bound
/// derivation could NOT read as a bound on them (task #5711, esc-5711-3): the
/// blind spots of [`derive_sides`], whose doc states the rule and its reach.
fn params_in_underivable_constraints(
    auto_params: &[AutoParam],
    constraints: &[(ConstraintNodeId, CompiledExpr)],
    dependent_cells: &[(ValueCellId, CompiledExpr)],
    values: &ValueMap,
    functions: &[CompiledFunction],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
) -> HashSet<usize> {
    let ctx = DerivationCtx::new(auto_params, dependent_cells, values, functions, dispatch);
    derive_sides(constraints, &ctx).blind_spots
}

/// One strict auto param whose resolved value was fixed on at least one side by
/// a bound the MODEL never authored — [`effective_bounds`]' fallback to
/// `default_bounds_for`.
///
/// INVARIANT: at least one of `default_lo` / `default_hi` is `Some`. Enforced at
/// construction — [`DefaultBoundedParam::new`] returns `None` for a param the
/// user's constraints bounded on both sides, so a value of this type is always
/// evidence of something. There is deliberately NO separate `side`
/// discriminant: the side IS which options are `Some`, so there is nothing that
/// can disagree with itself (heuristic 11, SPOT).
///
/// The values are the bounds the SOLVE ACTUALLY USED, read from
/// [`effective_bounds`] rather than from `default_bounds_for` directly, so a
/// rendered message can never claim a number the solve did not work with. They
/// are SI magnitudes of the param's own `dimension`, which travels with them so
/// the rendered bound carries its unit (`10 m`, not a bare `10`).
#[derive(Debug)]
pub(super) struct DefaultBoundedParam {
    id: ValueCellId,
    dimension: DimensionVector,
    default_lo: Option<f64>,
    default_hi: Option<f64>,
}

impl DefaultBoundedParam {
    /// `Some` when `interval` leaves at least one side of `param` unbounded;
    /// `None` when the user's constraints supplied both sides.
    fn new(param: &AutoParam, interval: &Sides) -> Option<Self> {
        let (lo, hi) = effective_bounds(param);
        let default_lo = interval.lo().is_none().then_some(lo);
        let default_hi = interval.hi().is_none().then_some(hi);
        (default_lo.is_some() || default_hi.is_some()).then(|| Self {
            id: param.id.clone(),
            dimension: dimension_of(&param.param_type),
            default_lo,
            default_hi,
        })
    }

    /// The model bounds this param on exactly one side; the other fell back to
    /// the solver default.
    pub(super) fn is_one_sided(&self) -> bool {
        self.default_lo.is_some() != self.default_hi.is_some()
    }

    /// The solve put this param ON a default bound it fell back to, as `agree`
    /// judges two values equal. `false` for a missing or non-numeric solved value.
    pub(super) fn solved_on_default_edge(
        &self,
        solved: &HashMap<ValueCellId, Value>,
        agree: fn(f64, f64) -> bool,
    ) -> bool {
        let Some(value) = solved.get(&self.id).and_then(Value::as_f64) else {
            return false;
        };
        [self.default_lo, self.default_hi]
            .into_iter()
            .flatten()
            .any(|edge| agree(value, edge))
    }

    /// The user-facing clause naming this param, each side no constraint
    /// bounded, and the solver-internal bound used there, in the wording the
    /// compile-time arm shares ([`unbounded_auto_clause`]).
    ///
    /// The invariant above makes the side list non-empty. Each bound renders
    /// through `Value`'s `Display`, the same `Value::Scalar` shape
    /// `build_solved_values` reports a resolved value in, so the unit label is
    /// the one the user sees on every other value.
    pub(super) fn clause(&self) -> String {
        let quantity = |si_value: f64| {
            Value::Scalar {
                si_value,
                dimension: self.dimension,
            }
            .to_string()
        };
        let unbounded: Vec<UnboundedSide> = [
            (BoundSide::Below, self.default_lo),
            (BoundSide::Above, self.default_hi),
        ]
        .into_iter()
        .filter_map(|(side, default)| {
            default.map(|bound| UnboundedSide {
                side,
                solver_default: Some(quantity(bound)),
            })
        })
        .collect();
        unbounded_auto_clause(&self.id, &unbounded)
    }
}

/// `verify_uniqueness`' verdict, carrying the EVIDENCE it was reached on.
///
/// The verdict and its grounds are one value, so they cannot disagree
/// (heuristic 10), and `finalise_uniqueness` can report the measured cause
/// wherever one exists instead of one generic sentence for every cause.
#[derive(Debug)]
pub(super) enum Determinedness {
    /// §11.6 is satisfied, or cannot be shown to be violated.
    Determined,
    /// Every listed param is bounded on a side only by a solver-internal
    /// default — genuine non-determinedness, with the measurement to prove it.
    ///
    /// Two producers, both of which compute per-param evidence: the γ
    /// `cost_robustness_tradeoff` bracketing branch, and the synthetic-centrality
    /// corner-pick screen (`centrality_corner_picks`, #6692). The perturbation
    /// path cannot produce it: it answers §11.6 by re-solving, and a re-solve
    /// disagreeing says nothing about WHICH bound was responsible.
    DefaultBoundsDetermined(Vec<DefaultBoundedParam>),
    /// Non-determinedness with no per-param evidence: the perturbation re-solve
    /// disagreed, or the missing/non-numeric solved-value guard fired.
    NotDetermined,
}

/// WHICH strict (`!p.free`) auto params have a side that NO user constraint
/// bounded — i.e. a side supplied by `default_bounds_for` instead?
///
/// EMPTY ⇒ every strict auto is bracketed on both sides by the user's own
/// model. Pure function — no solve, no I/O, no mutation. Answers PRD
/// `docs/reify-implementation-architecture.md` §11.6 test (2) ("uniquely
/// optimal under the applicable objective") for the γ `cost_robustness_tradeoff`
/// path, where the perturbation machinery `verify_uniqueness` normally uses is
/// structurally inapplicable (see that function's doc for the measured ruling).
/// Its second consumer, `centrality_corner_picks` (#6692), projects it onto
/// the one-sided entries the solve landed on the default edge of.
///
/// - Both sides constraint-derived ⇒ NO entry. The objective's argmin is taken
///   over an interval the USER authored, so the resolved value is fixed by the
///   user's model: well-determined.
/// - A side missing AND the param mentioned in no constraint the derivation
///   failed to read ⇒ an ENTRY carrying that side's bound. The side is supplied
///   by `default_bounds_for`, a solver-internal default the user never wrote,
///   so the resolved value is DEFAULT-BOUNDS-determined rather than
///   model-determined: exactly the non-determinedness §11.6 exists to catch.
///   Returning the bound is what lets `finalise_uniqueness` name the
///   measured cause.
/// - A side missing but the param present in `underivable` ⇒ ABSTAIN, omitting
///   the param (esc-5711-3). The `None` there is a derivation BLIND SPOT, not
///   evidence about the user's model. Whatever a leaf's per-leaf HC4 revise
///   cannot read is invisible to [`derive_param_intervals`] — `Eq`, coupled,
///   sum, `Or` and dispatch-backed predicates among them, as EXAMPLES rather
///   than a taxonomy (see [`derive_sides`] for the general
///   rule). Letting one
///   masquerade as "the user did not bound this side" converts a valid, bounded
///   γ model into a user-facing `error: strict auto parameter resolution is not
///   uniquely determined`. MEASURED before the fix, on this branch: γ +
///   `1mm<x<4mm ∧ y>1mm ∧ y < 5mm - x` reported `ConstraintNonUnique` even
///   though the region is bounded (x>1mm ⇒ y<4mm) and the plain-`Minimize` path
///   accepted the IDENTICAL constraints. An ENTRY is thereby reserved for params
///   the derivation POSITIVELY confirms are constraint-unbounded on a side.
///
/// Abstention is checked per-param against a MISSING SIDE, not against "no
/// interval data at all": in the coupled example above `x` has a readable
/// lower bound and only its upper side is opaque, so an all-or-nothing
/// abstention test would still have errored on it.
///
/// MONOTONE in `underivable`: growing that set can only move a param from
/// "reported" to "abstained", never the reverse, so the returned list can only
/// SHRINK. [`default_bounded_after_abstention`] RELIES on this — it evaluates
/// against an empty set first and only builds the (per-conjunct, eval-heavy)
/// evidence set if that first answer is NON-EMPTY. Keep the `underivable`
/// filter AHEAD of the per-param evidence step; a rule that let the evidence
/// set ADD an entry would silently break that short-circuit.
/// `default_bounded_strict_autos_abstains_for_underivable_param` pins both
/// directions on one fixture.
///
/// # Known, ACCEPTED gap: a blend that is FLAT over the bracket
///
/// This function answers §11.6 test (2) from the CONSTRAINTS alone; it never
/// evaluates the objective. That is exact only when the blend actually has a
/// unique argmin over the derived interval. When the γ cost expression does not
/// reference a bracketed strict auto (or ties across its interval) the argmin is
/// a SET, not a point, and this reports NO entry — where the non-γ path's
/// `classify_uniqueness` tie arm deliberately reports `NonUnique` for the
/// analogous flat objective (`flat_objective_over_inequality_bracket_reports_non_unique`).
/// The two paths therefore give opposite verdicts on the same §11.6 question,
/// and that divergence is ACCEPTED here rather than fixed:
///
/// - the widening is MONOTONE. Before #5711 amendment 2 the γ path was 100%
///   `ConstraintNonUnique` for every strict auto (see the A/B table on
///   `verify_uniqueness`), so a flat-blend model reported an error then and
///   reports `Solved` now — no previously-`Solved` γ model changes verdict, and
///   no non-γ verdict is touched at all;
/// - closing it means evaluating the blend, and the blend is exactly the
///   seed-dependent dispatch this branch exists to route AROUND. Sampling it at
///   the interval endpoints would re-introduce a weaker version of the
///   measurement error the branch removes (an endpoint tie is not a flat
///   region, and a non-tie is not uniqueness).
///
/// `gamma_flat_blend_over_bracket_is_accepted_as_unique`
/// (`tests/cost_robustness_tradeoff_blend.rs`) PINS this gap as measured
/// behaviour rather than leaving it inferred. Deciding it the other way is a
/// §11.6 policy change for γ, and belongs in a task that can re-measure the
/// whole γ fixture set — not in a local tightening here.
///
/// With a LINEAR cost the two normalised blend terms COINCIDE over part of the
/// bracket — measured, both equal `(t − 1mm)/1.5mm` on the lower half of
/// `1mm < t < 4mm`, so the λ=0.5 blend is identically zero on [1mm, 2.5mm] —
/// and an argmin that is a SET admits no seed-invariant answer at all without a
/// TIE-BREAK POLICY. Choosing one is a §11.6 policy decision, not a local fix.
///
/// Free params are exempt: they carry no §11.6 obligation at all, and
/// `finalise_uniqueness` only reaches `verify_uniqueness` when at least one
/// param is strict.
///
/// PRECEDENCE for a strict param whose index has no corresponding `intervals`
/// entry (a length mismatch — always a caller bug): ABSTENTION WINS. The
/// `underivable` filter runs BEFORE the `intervals.get(i)` lookup, so such a
/// param is OMITTED when it is in the abstention set, and REPORTED (both sides
/// default-bounded — `solutions_agree`'s loud-not-silent contract, rather than
/// silently reading as bracketed) only when it is not. That is deliberate and
/// not merely incidental to the filter order: an index the caller never derived
/// an interval for is evidence about the CALLER, never evidence that the user
/// left a side unbounded, so it must not override an explicit abstention. In
/// `verify_uniqueness`'s two-phase evaluation the loud reading is the one that
/// governs the first (empty-`underivable`) call, which is what keeps the bug
/// reachable at all rather than masked by an abstention that has not been
/// computed yet. Because that user-facing reading would ask for constraints the
/// model may already carry, the mismatch is ALSO reported to developers, as a
/// `warn!` naming both lengths.
/// `default_bounded_strict_autos_index_beyond_intervals_is_reported` pins the
/// loud half and
/// `default_bounded_strict_autos_abstention_outranks_missing_interval`
/// the abstaining half.
///
/// Bound STRICTNESS is deliberately irrelevant — a `>`/`<` bound supplies its
/// side just as a `>=`/`<=` one does, mirroring the SEED box's
/// [`StrictBound::Kept`]. The question here is "did the user's constraints
/// supply this side", not "is it a legal clamp target".
///
/// Takes `intervals` rather than deriving them, so the caller can pass
/// [`derive_param_intervals`]' RAW output: composing through [`resolve_bounds`]
/// (as a seed box does) substitutes [`effective_bounds`] for a missing side and
/// would erase exactly the `None`s this function keys on.
fn default_bounded_strict_autos(
    auto_params: &[AutoParam],
    intervals: &[Sides],
    underivable: &HashSet<usize>,
) -> Vec<DefaultBoundedParam> {
    if intervals.len() != auto_params.len() {
        tracing::warn!(
            "default_bounded_strict_autos: caller bug — {} auto params but {} derived \
             intervals; a param with no interval is reported as default-bounded on \
             both sides",
            auto_params.len(),
            intervals.len()
        );
    }
    let underived = Sides::default();
    auto_params
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.free)
        .filter(|(i, _)| !underivable.contains(i))
        .filter_map(|(i, p)| {
            // A missing `intervals` entry is read as "no side derived", which is
            // the loud half of the PRECEDENCE rule above.
            DefaultBoundedParam::new(p, intervals.get(i).unwrap_or(&underived))
        })
        .collect()
}

/// [`default_bounded_strict_autos`] restricted to the entries `keep` accepts,
/// with the esc-5711-3 abstention ([`params_in_underivable_constraints`])
/// applied LAZILY.
///
/// The abstention set re-runs `derive_from_leaf`, and through it `eval_expr`,
/// once per leaf conjunct, so it is built only when the raw derivation already
/// reports something. That skip is sound because the detector is MONOTONE in
/// the abstention set and `keep` judges each entry alone: the second answer can
/// only shrink the first, so an empty first answer is final.
pub(super) fn default_bounded_after_abstention(
    problem: &ResolutionProblem,
    intervals: &[Sides],
    dispatch: Option<&dyn reify_ir::ComputeDispatch>,
    keep: impl Fn(&DefaultBoundedParam) -> bool,
) -> Vec<DefaultBoundedParam> {
    let kept = |underivable: &HashSet<usize>| -> Vec<DefaultBoundedParam> {
        default_bounded_strict_autos(&problem.auto_params, intervals, underivable)
            .into_iter()
            .filter(|param| keep(param))
            .collect()
    };
    let raw = kept(&HashSet::new());
    if raw.is_empty() {
        return raw;
    }
    kept(&params_in_underivable_constraints(
        &problem.auto_params,
        &problem.constraints,
        &problem.dependent_cells,
        &problem.current_values,
        &problem.functions,
        dispatch,
    ))
}

#[cfg(test)]
mod tests {
    use reify_ir::{ResolutionProblem, TAG_CONDITIONAL, ValueMap};

    use crate::domain::{BoundSource, Endpoint, Sides};
    use crate::test_support::{
        CountingDispatch, as_constraints, cmp_ref_lit, fea_binding_problem, real_auto_param,
        real_lit, real_ref, trial_model,
    };

    /// The constraint `as_constraints` labels the `index`-th expression with.
    fn derive_source(index: u32) -> BoundSource {
        BoundSource::Constraint(reify_core::ConstraintNodeId::new("Derive", index))
    }

    /// A closed (`>=`/`<=`) side set by the `index`-th `as_constraints` row.
    fn closed(value: f64, index: u32) -> Endpoint {
        Endpoint::Closed {
            value,
            source: derive_source(index),
        }
    }

    /// An open (`>`/`<`) side set by the `index`-th `as_constraints` row.
    fn open(value: f64, index: u32) -> Endpoint {
        Endpoint::Open {
            value,
            source: derive_source(index),
        }
    }

    /// Hand-built evidence for the determinedness tests: `lo` / `hi` as
    /// `(value, open)`, each sourced from constraint 0.
    fn sides_of(lo: Option<(f64, bool)>, hi: Option<(f64, bool)>) -> Sides {
        let endpoint = |(value, is_open): (f64, bool)| {
            if is_open {
                open(value, 0)
            } else {
                closed(value, 0)
            }
        };
        let mut sides = Sides::default();
        if let Some(lo) = lo {
            sides.tighten_lo(endpoint(lo));
        }
        if let Some(hi) = hi {
            sides.tighten_hi(endpoint(hi));
        }
        sides
    }

    // ---- default_bounded_strict_autos tests (task #5711, amendment 2) ----
    //
    // `default_bounded_strict_autos` is the pure evidence function behind the γ
    // (`cost_robustness_tradeoff`) branch of `verify_uniqueness`. The
    // perturbation machinery is STRUCTURALLY INAPPLICABLE on that path —
    // `solve_cost_robustness_tradeoff` is not seed-invariant where its blend is
    // FLAT over a sub-interval, so a perturbation check compares f(seed_A)
    // against f(seed_B) for an f that is not a function of the model there — but
    // PRD
    // docs/reify-implementation-architecture.md §11.6 still needs an
    // answer. Test (2) ("uniquely optimal under the applicable objective") is
    // answered WITHOUT any solve: if every strict auto's interval is bounded on
    // BOTH sides by the user's own constraints, the blend's argmin is fixed by
    // the user's model and the value is well-determined; if a side is missing,
    // that side comes from `default_bounds_for` — a solver-internal default the
    // user never authored — so the resolved value is default-bounds-determined,
    // which is genuine non-determinedness. Each negative fixture below asserts
    // WHICH side was found missing and WHICH bound the solve would fall back
    // to, not just that something was wrong.
    //
    // `default_bounds_for(Length)` is `(1e-6, 10.0)` and every fixture here uses
    // the production `bounds: None` shape, so those are the two numbers the
    // assertions quote.
    //
    // The function is PURE: no solve, no I/O, no mutation. These fixtures
    // therefore build `Sides` values directly rather than routing
    // through `derive_param_intervals`.

    /// A strict (`free: false`) auto param named `Part::<name>` with the
    /// PRODUCTION `bounds: None` shape (the module doc records that no `.ri`
    /// surface ever sets `AutoParam.bounds`).
    fn bracketed_test_param(name: &str, free: bool) -> reify_ir::AutoParam {
        use reify_core::{Type, ValueCellId};
        use reify_ir::AutoParam;
        AutoParam {
            id: ValueCellId::new("Part", name),
            param_type: Type::length(),
            bounds: None,
            free,
        }
    }

    #[test]
    fn default_bounded_strict_autos_two_sided_is_empty() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        let params = vec![bracketed_test_param("t", false)];
        // `1mm < t < 4mm` — both sides supplied by the user's constraints.
        let iv = sides_of(Some((0.001, true)), Some((0.004, true)));

        assert!(
            default_bounded_strict_autos(&params, std::slice::from_ref(&iv), &HashSet::new())
                .is_empty(),
            "a strict auto bracketed on BOTH sides is constraint-determined, so there \
             is no default-bounds evidence to report"
        );
    }

    #[test]
    fn default_bounded_strict_autos_missing_hi_reports_the_upper_default() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        let params = vec![bracketed_test_param("t", false)];
        // The one-sided `t > 1mm` shape (tests/prd-gate/fixtures/
        // cost_robustness_tradeoff_form.ri): the upper side would come from
        // `default_bounds_for(Length)`, not from the model.
        let iv = sides_of(Some((0.001, true)), None);

        let evidence =
            default_bounded_strict_autos(&params, std::slice::from_ref(&iv), &HashSet::new());
        assert_eq!(evidence.len(), 1, "expected one reported param, got {evidence:?}");
        assert_eq!(evidence[0].id.to_string(), "Part.t");
        assert_eq!(
            (evidence[0].default_lo, evidence[0].default_hi),
            (None, Some(10.0)),
            "the model supplied the LOWER side, so only the upper is default-bounded — \
             and the reported bound is the 10 m ceiling the solve actually used"
        );
    }

    #[test]
    fn default_bounded_strict_autos_missing_lo_reports_the_lower_default() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        let params = vec![bracketed_test_param("t", false)];
        let iv = sides_of(None, Some((0.004, true)));

        let evidence =
            default_bounded_strict_autos(&params, std::slice::from_ref(&iv), &HashSet::new());
        assert_eq!(evidence.len(), 1, "expected one reported param, got {evidence:?}");
        assert_eq!(
            (evidence[0].default_lo, evidence[0].default_hi),
            (Some(1e-6), None),
            "a missing lower side is symmetric with a missing upper side, and the SIDE \
             reported must be the one the model left open"
        );
    }

    #[test]
    fn default_bounded_strict_autos_unbounded_reports_both_defaults() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        let params = vec![bracketed_test_param("t", false)];

        let evidence = default_bounded_strict_autos(&params, &[Sides::default()], &HashSet::new());
        assert_eq!(evidence.len(), 1, "expected one reported param, got {evidence:?}");
        assert_eq!(
            (evidence[0].default_lo, evidence[0].default_hi),
            (Some(1e-6), Some(10.0)),
            "a strict auto with NEITHER side constrained is entirely \
             default-bounds-determined, so BOTH sides are reported"
        );
    }

    /// The two-sided rendering path, pinned as the WHOLE clause: the lower side
    /// first, the two joined by `or`, and each bound in the param's own unit —
    /// a bare `10` would not tell a mm-scale user that the ceiling is 10 m.
    #[test]
    fn default_bounded_param_clause_renders_both_sides_with_units() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        let params = vec![bracketed_test_param("t", false)];
        let evidence = default_bounded_strict_autos(&params, &[Sides::default()], &HashSet::new());
        assert_eq!(
            evidence.len(),
            1,
            "expected one reported param, got {evidence:?}"
        );
        assert_eq!(
            evidence[0].clause(),
            "no constraint bounds `Part.t` below (solver default 0.000001 m) \
             or above (solver default 10 m)"
        );
    }

    #[test]
    fn default_bounded_strict_autos_free_params_are_exempt() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        // A bracketed STRICT param alongside an entirely unbracketed FREE one.
        let params = vec![
            bracketed_test_param("t", false),
            bracketed_test_param("u", true),
        ];
        let bracketed = sides_of(Some((0.001, true)), Some((0.004, true)));

        assert!(
            default_bounded_strict_autos(&params, &[bracketed, Sides::default()], &HashSet::new())
                .is_empty(),
            "free params carry no §11.6 obligation (finalise_uniqueness only calls \
             verify_uniqueness when at least one param is strict), so an unbracketed free \
             param must not appear in the evidence"
        );
    }

    #[test]
    fn default_bounded_strict_autos_no_strict_params_is_vacuously_empty() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        let params = vec![
            bracketed_test_param("t", true),
            bracketed_test_param("u", true),
        ];

        assert!(
            default_bounded_strict_autos(
                &params,
                &[Sides::default(), Sides::default()],
                &HashSet::new()
            )
            .is_empty(),
            "with no strict params the §11.6 obligation is vacuous and there is nothing \
             to report"
        );
    }

    #[test]
    fn default_bounded_strict_autos_index_beyond_intervals_is_reported() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        // Two params, ONE interval — a length mismatch is a bug in the caller.
        let params = vec![
            bracketed_test_param("t", false),
            bracketed_test_param("u", false),
        ];
        let iv = sides_of(Some((0.001, true)), Some((0.004, true)));

        let evidence =
            default_bounded_strict_autos(&params, std::slice::from_ref(&iv), &HashSet::new());
        assert_eq!(
            evidence.len(),
            1,
            "only the interval-less param is reported; `t` is bracketed. got {evidence:?}"
        );
        assert_eq!(
            (
                evidence[0].id.to_string(),
                evidence[0].default_lo,
                evidence[0].default_hi,
            ),
            ("Part.u".to_string(), Some(1e-6), Some(10.0)),
            "a strict param with no corresponding interval must be REPORTED on both \
             sides — preserving solutions_agree's loud-not-silent contract rather than \
             silently reading as bracketed"
        );
    }

    /// The PRECEDENCE between the two "no positive bracketing evidence" inputs:
    /// a param that is BOTH beyond the `intervals` slice AND in the abstention
    /// set is OMITTED, because the `underivable` filter runs before the
    /// `intervals.get(i)` lookup. Pins the half of
    /// `default_bounded_strict_autos`' doc that the missing-entry test
    /// above does not reach — the two together are the whole contract.
    #[test]
    fn default_bounded_strict_autos_abstention_outranks_missing_interval() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        // Two params, ONE interval: index 1 has no entry at all.
        let params = vec![
            bracketed_test_param("t", false),
            bracketed_test_param("u", false),
        ];
        let iv = sides_of(Some((0.001, true)), Some((0.004, true)));

        assert!(
            default_bounded_strict_autos(&params, std::slice::from_ref(&iv), &HashSet::from([1]))
                .is_empty(),
            "abstention must outrank a missing `intervals` entry — the `underivable` \
             filter runs before the `intervals.get(i)` lookup"
        );
        assert_eq!(
            default_bounded_strict_autos(&params, std::slice::from_ref(&iv), &HashSet::new()).len(),
            1,
            "without that abstention the SAME missing entry must be REPORTED \
             (the loud-not-silent half)"
        );
    }

    #[test]
    fn default_bounded_strict_autos_strict_bounds_still_count() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        let params = vec![bracketed_test_param("t", false)];
        // BOTH sides strict (`>` / `<`) — mirroring the seed box's
        // `StrictBound::Kept`. The question this function answers is "did
        // the USER's constraints supply this side", NOT "is it a legal clamp
        // target", so bound strictness is irrelevant.
        let strict_both = sides_of(Some((0.001, true)), Some((0.004, true)));
        // …and the non-strict (`>=` / `<=`) pair must agree.
        let non_strict_both = sides_of(Some((0.001, false)), Some((0.004, false)));

        assert!(
            default_bounded_strict_autos(&params, &[strict_both], &HashSet::new()).is_empty(),
            "a strict (`>`/`<`) bound still SUPPLIES that side"
        );
        assert!(
            default_bounded_strict_autos(&params, &[non_strict_both], &HashSet::new())
                .is_empty(),
            "a non-strict (`>=`/`<=`) bound must give the same verdict as a strict one"
        );
    }

    // ---- abstention on an UNREADABLE constraint (esc-5711-3) ----
    //
    // `derive_param_intervals` reads order relations one leaf at a time, so
    // `Eq`, coupled and opaque bounds all derive to `None`. Those `None`s are
    // derivation BLIND SPOTS, and
    // reading one as "the user did not bound this side" turns a valid, bounded
    // γ model into `error: strict auto parameter resolution is not uniquely
    // determined`. `params_in_underivable_constraints` is the evidence source
    // that keeps the predicate's `false` reserved for params POSITIVELY
    // confirmed unbounded; the integration-level counterparts live in
    // `tests/cost_robustness_tradeoff_blend.rs`.

    /// A readable one-sided bound flags NOTHING: `q >= 1.0` is the direct
    /// shape the derivation reads, so the missing upper side really is
    /// `default_bounds_for`'s and must keep reporting non-determinedness.
    #[test]
    fn params_in_underivable_constraints_readable_bound_flags_nothing() {
        use reify_ir::BinOp;

        let q = reify_core::ValueCellId::new("Derive", "q");
        let params = vec![real_auto_param(q.clone())];
        let constraints = as_constraints(vec![cmp_ref_lit(BinOp::Ge, &q, 1.0)]);

        assert!(
            super::params_in_underivable_constraints(
                &params,
                &constraints,
                &[],
                &ValueMap::new(),
                &[],
                None,
            )
            .is_empty(),
            "a bound the derivation CAN read is positive evidence, not a blind spot"
        );
    }

    /// `constraint q == 5.0` — not a derivation input (order relations only),
    /// yet the canonical DSL way to determine a strict auto
    /// (`examples/auto_binding_sites.ri`). Must be flagged.
    #[test]
    fn params_in_underivable_constraints_flags_eq() {
        use reify_ir::BinOp;

        let q = reify_core::ValueCellId::new("Derive", "q");
        let params = vec![real_auto_param(q.clone())];
        let constraints = as_constraints(vec![cmp_ref_lit(BinOp::Eq, &q, 5.0)]);

        assert_eq!(
            super::params_in_underivable_constraints(
                &params,
                &constraints,
                &[],
                &ValueMap::new(),
                &[],
                None,
            ),
            std::collections::HashSet::from([0]),
            "`Eq` determines the param but derives no interval — a blind spot, not an \
             unbounded side"
        );
    }

    /// A COUPLED bound (`y < 5 - x`) has a far operand naming another auto, so
    /// `constant_operand_value` rejects it and NEITHER param gets a bound —
    /// both must be flagged.
    #[test]
    fn params_in_underivable_constraints_flags_coupled_pair() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};

        let x = reify_core::ValueCellId::new("Derive", "x");
        let y = reify_core::ValueCellId::new("Derive", "y");
        let params = vec![real_auto_param(x.clone()), real_auto_param(y.clone())];
        // `y < 5 - x`
        let rhs = CompiledExpr::binop(
            BinOp::Sub,
            real_lit(5.0),
            real_ref(&x),
            Type::dimensionless_scalar(),
        );
        let coupled = CompiledExpr::binop(BinOp::Lt, real_ref(&y), rhs, Type::Bool);
        let constraints = as_constraints(vec![coupled]);

        assert_eq!(
            super::params_in_underivable_constraints(
                &params,
                &constraints,
                &[],
                &ValueMap::new(),
                &[],
                None,
            ),
            std::collections::HashSet::from([0, 1]),
            "a coupled bound is unreadable for BOTH the near and the far param"
        );
    }

    /// A COEFFICIENT bound (`2*q > 3`) is read by HC4 (task #6655) as
    /// `q > 1.5`, so it is evidence, not a blind spot.
    #[test]
    fn params_in_underivable_constraints_reads_coefficient_form() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};

        let q = reify_core::ValueCellId::new("Derive", "q");
        let params = vec![real_auto_param(q.clone())];
        let scaled = CompiledExpr::binop(
            BinOp::Mul,
            real_lit(2.0),
            real_ref(&q),
            Type::dimensionless_scalar(),
        );
        let constraints = as_constraints(vec![CompiledExpr::binop(
            BinOp::Gt,
            scaled,
            real_lit(3.0),
            Type::Bool,
        )]);

        assert_eq!(
            super::params_in_underivable_constraints(
                &params,
                &constraints,
                &[],
                &ValueMap::new(),
                &[],
                None,
            ),
            std::collections::HashSet::new(),
            "`2*q > 3` bounds q below at 1.5, which HC4 reads"
        );
    }

    /// Conjuncts are scored SEPARATELY: an `And` of two readable bounds flags
    /// nothing, and mixing in an unreadable conjunct flags only what that
    /// conjunct mentions opaquely.
    #[test]
    fn params_in_underivable_constraints_splits_conjunctions() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};

        let q = reify_core::ValueCellId::new("Derive", "q");
        let params = vec![real_auto_param(q.clone())];
        let both_readable = CompiledExpr::binop(
            BinOp::And,
            cmp_ref_lit(BinOp::Ge, &q, 1.0),
            cmp_ref_lit(BinOp::Le, &q, 4.0),
            Type::Bool,
        );

        assert!(
            super::params_in_underivable_constraints(
                &params,
                &as_constraints(vec![both_readable]),
                &[],
                &ValueMap::new(),
                &[],
                None,
            )
            .is_empty(),
            "`And` must be split by `for_each_leaf_conjunct` — the same walk \
             `derive_param_intervals` drives — not treated as one opaque leaf"
        );

        let mixed = CompiledExpr::binop(
            BinOp::And,
            cmp_ref_lit(BinOp::Ge, &q, 1.0),
            cmp_ref_lit(BinOp::Eq, &q, 5.0),
            Type::Bool,
        );

        assert_eq!(
            super::params_in_underivable_constraints(
                &params,
                &as_constraints(vec![mixed]),
                &[],
                &ValueMap::new(),
                &[],
                None,
            ),
            std::collections::HashSet::from([0]),
            "a readable conjunct must not launder an unreadable sibling that mentions the \
             same param"
        );
    }

    /// A NON-ENUMERATED shape: `Or`. The doc's named shapes are EXAMPLES, not a
    /// taxonomy — the rule is "any conjunct that mentions the param and yields
    /// no bound". `Or` compiles to no relation and is NOT split like `And`, so
    /// `q >= 1 OR q <= 4` bounds nothing while mentioning
    /// `q`. Pins the true reach of the abstention rather than leaving it
    /// inferred from the enumeration (review, robustness).
    #[test]
    fn params_in_underivable_constraints_flags_or_disjunction() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};

        let q = reify_core::ValueCellId::new("Derive", "q");
        let params = vec![real_auto_param(q.clone())];
        let disjunction = CompiledExpr::binop(
            BinOp::Or,
            cmp_ref_lit(BinOp::Ge, &q, 1.0),
            cmp_ref_lit(BinOp::Le, &q, 4.0),
            Type::Bool,
        );

        assert_eq!(
            super::params_in_underivable_constraints(
                &params,
                &as_constraints(vec![disjunction]),
                &[],
                &ValueMap::new(),
                &[],
                None,
            ),
            std::collections::HashSet::from([0]),
            "`Or` is skipped by the same op rule as `Eq` and must NOT be split like `And`: \
             the disjunction bounds nothing, so it is a blind spot for `q`"
        );
    }

    /// A NON-ENUMERATED shape that is also the realistic one: a DISPATCH-BACKED
    /// predicate, `stress(t) < LIMIT` (this file's own `fea_binding_problem`,
    /// the FEA fixture from #4880). The user-function call is OPAQUE to HC4 —
    /// it encloses to the whole real line with nothing to invert — so `t` is
    /// flagged even though the constraint
    /// is the model's whole point. Asserted WITH a live dispatch attached, since
    /// the derivation threads one through and a reader could otherwise assume the
    /// hook rescues the shape.
    #[test]
    fn params_in_underivable_constraints_flags_dispatch_backed_predicate() {
        use std::sync::atomic::AtomicUsize;

        let (_t_id, problem) = fea_binding_problem();
        let mock = CountingDispatch {
            calls: AtomicUsize::new(0),
            k: 1.0,
        };

        assert_eq!(
            super::params_in_underivable_constraints(
                &problem.auto_params,
                &problem.constraints,
                &problem.dependent_cells,
                &problem.current_values,
                &problem.functions,
                Some(&mock),
            ),
            std::collections::HashSet::from([0]),
            "`stress(t) < LIMIT` mentions `t` and bounds neither side, so it abstains — \
             a dispatch hook does not make the Call-shaped near side readable"
        );
    }

    /// The function ABSTAINS (omits the param) for a strict param whose missing
    /// side is attributable to an unreadable constraint — and only then. Same
    /// fixture, empty abstention set ⇒ still REPORTED, which is what keeps
    /// `gamma_strict_auto_one_sided_stays_non_unique` green.
    #[test]
    fn default_bounded_strict_autos_abstains_for_underivable_param() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        let params = vec![bracketed_test_param("t", false)];
        // Lower side readable (`t > 1mm`); upper side opaque.
        let iv = sides_of(Some((0.001, true)), None);

        assert!(
            default_bounded_strict_autos(&params, std::slice::from_ref(&iv), &HashSet::from([0]))
                .is_empty(),
            "a missing side traceable to a constraint the derivation could not READ must \
             abstain, not report non-determinedness"
        );
        assert_eq!(
            default_bounded_strict_autos(&params, std::slice::from_ref(&iv), &HashSet::new()).len(),
            1,
            "with no unreadable-constraint evidence the SAME interval must still report \
             default-bounds-determined"
        );
    }

    /// Abstention is per-param and keyed on a MISSING SIDE, not on "no interval
    /// data at all": one abstaining param must not excuse a sibling the
    /// derivation positively confirms is one-sided.
    #[test]
    fn default_bounded_strict_autos_abstention_does_not_leak_across_params() {
        use std::collections::HashSet;

        use super::default_bounded_strict_autos;

        let params = vec![
            bracketed_test_param("t", false),
            bracketed_test_param("u", false),
        ];
        let one_sided = sides_of(Some((0.001, true)), None);

        let evidence = default_bounded_strict_autos(
            &params,
            &[one_sided.clone(), one_sided],
            &HashSet::from([0]),
        );
        assert_eq!(
            evidence.iter().map(|e| e.id.to_string()).collect::<Vec<_>>(),
            vec!["Part.u".to_string()],
            "param 1 has no unreadable-constraint evidence, so it must still be \
             reported — and param 0's abstention must not put IT in the list"
        );
    }

    /// CHARACTERISATION (task #6146): the one user-visible verdict this task
    /// moves, pinned so the next "optimisation" of the derivation guard cannot
    /// revert it silently.
    ///
    /// A STRICT auto whose only constraint is `a >= side`, with `side = 3*c` a
    /// derived cell varying with auto `c` — the shape #6146's corpus survey
    /// found ZERO instances of in 715 tracked `.ri` files, which is why this is
    /// characterisation rather than a regression fixture.
    ///
    /// Unlike its neighbours above this routes through the REAL
    /// `derive_param_intervals` / `params_in_underivable_constraints` rather
    /// than hand-built `Sides`: what changed is which sides and
    /// which abstention set those two produce for this model, and a hand-built
    /// pair would pin the prediction instead of the behaviour.
    ///
    /// MEASURED on this branch, same fixture, by flipping only
    /// `DerivationCtx::varies_with_solve` back to its pre-#6146 body
    /// (`auto_index.contains_key(id)`) and re-running:
    ///
    /// | | `a`'s interval | abstention set | γ verdict |
    /// |---|---|---|---|
    /// | BEFORE | `lo = Some((0.0075, false))`, `hi = None` | `{}` | `ConstraintNonUnique` |
    /// | AFTER  | `lo = None`, `hi = None` | `{0}` | `Solved` |
    ///
    /// BEFORE, the bogus bound populated `lo`, so the blind-spot walk
    /// saw a readable side and withheld the abstention — and the model errored
    /// on the strength of a bound the user never wrote. AFTER, `a` derives
    /// neither side, lands in the abstention set, and the esc-5711-3 abstention
    /// counts it as bracketed.
    ///
    /// The direction is MONOTONE, which is the test's actual point: the fix can
    /// only GROW the abstention set, and `default_bounded_strict_autos` is
    /// documented monotone in it ("growing that set can only move a param from
    /// 'reported' to 'abstained', never the reverse"). So no previously-
    /// `Solved` γ model can newly fail — the evidence list can only SHRINK.
    ///
    /// SCOPE: that argument covers the γ branch ONLY. The non-γ path reuses the
    /// derivation's seed boxes to build its PERTURBATION ANCHORS, and a widened box there re-anchors the confirming
    /// re-solve, which can land on a different local optimum and so move a
    /// verdict in EITHER direction. Nothing here pins that; it is latent for
    /// the same reason the rest of this task is (the corpus survey found no
    /// model of this shape), and it is a property of the anchor box, not of the
    /// abstention monotonicity this test asserts.
    #[test]
    fn gamma_strict_auto_floored_only_by_a_derived_cell_abstains_not_errors() {
        use std::collections::HashSet;

        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{AutoParam, BinOp, CompiledExpr, Value};

        let a = ValueCellId::new("Part", "a");
        let c = ValueCellId::new("Part", "c");
        let side = ValueCellId::new("Part", "side");
        let length_ref = |id: &ValueCellId| CompiledExpr::value_ref(id.clone(), Type::length());

        // `a` is the strict auto under test; `c` is free, so it carries no
        // §11.6 obligation and the verdict turns on `a` alone.
        let params = vec![
            AutoParam {
                id: a.clone(),
                param_type: Type::length(),
                bounds: None,
                free: false,
            },
            AutoParam {
                id: c.clone(),
                param_type: Type::length(),
                bounds: None,
                free: true,
            },
        ];
        // `side = 3 * c`.
        let cells = vec![(
            side.clone(),
            CompiledExpr::binop(
                BinOp::Mul,
                CompiledExpr::literal(
                    Value::Scalar {
                        si_value: 3.0,
                        dimension: DimensionVector::DIMENSIONLESS,
                    },
                    Type::dimensionless_scalar(),
                ),
                length_ref(&c),
                Type::length(),
            ),
        )];
        // The model's ONLY constraint on `a`.
        let constraints = vec![(
            ConstraintNodeId::new("Part", 0),
            CompiledExpr::binop(BinOp::Ge, length_ref(&a), length_ref(&side), Type::Bool),
        )];
        let values = crate::trial::build_trial_values(
            &trial_model(&ValueMap::new(), &params, &cells),
            &[0.0, 0.0025],
        );

        let intervals =
            super::derive_param_intervals(&params, &constraints, &cells, &values, &[], None);
        let underivable = super::params_in_underivable_constraints(
            &params,
            &constraints,
            &cells,
            &values,
            &[],
            None,
        );

        assert_eq!(
            intervals[0],
            Sides::default(),
            "`a >= side` with `side = 3*c` must leave BOTH sides of `a` underived; \
             before #6146 the lower side held this trial's 0.0075"
        );
        assert!(
            underivable.contains(&0),
            "a constraint that now derives nothing for `a` is exactly the \
             unreadable-constraint evidence the abstention keys on, so `a` must \
             enter the abstention set — before #6146 the bogus `lo` looked like \
             a readable side and withheld it"
        );
        assert!(
            super::default_bounded_strict_autos(&params, &intervals, &underivable).is_empty(),
            "`a` abstains, so the γ path reports the model determined rather than \
             erroring on the strength of a bound the user never wrote"
        );
        assert_eq!(
            super::default_bounded_strict_autos(&params, &intervals, &HashSet::new()).len(),
            1,
            "MONOTONICITY, the point of this fixture: the empty-abstention call \
             `verify_uniqueness` makes FIRST still REPORTS `a`, so the new verdict \
             comes only from GROWING the abstention set. A larger set can move a \
             param `reported` → `abstained` and never the reverse, so no \
             previously-`Solved` γ model can newly fail"
        );
    }

    // ---- end default_bounded_strict_autos tests ----

    // ─────────────────────────────────────────────────────────────────────────
    // Constraint-derived bounds (task #5618) — `derive_param_intervals` /
    // `resolve_bounds` unit tests.
    //
    // `AutoParam.bounds` is always `None` in production (all three construction
    // sites in reify-eval hardcode it), so `effective_bounds` always degrades to
    // `default_bounds_for` — `(-1e6, 1e6)` for a dimensionless Real. These two
    // helpers recover a usable box from the inequality constraints instead.
    // ─────────────────────────────────────────────────────────────────────────

    /// `<a> - <b> OP <v>` — the slack shape emitted by `synthesise_floor_constraints`.
    fn cmp_sub_lit(
        op: reify_ir::BinOp,
        a: reify_ir::CompiledExpr,
        b: reify_ir::CompiledExpr,
        v: f64,
    ) -> reify_ir::CompiledExpr {
        use reify_core::Type;
        let slack =
            reify_ir::CompiledExpr::binop(reify_ir::BinOp::Sub, a, b, Type::dimensionless_scalar());
        reify_ir::CompiledExpr::binop(op, slack, real_lit(v), Type::Bool)
    }

    /// Convenience: derive intervals for a single dimensionless auto param with
    /// an empty `current_values` map and no user functions.
    fn derive_one(id: &reify_core::ValueCellId, exprs: Vec<reify_ir::CompiledExpr>) -> Sides {
        let params = vec![real_auto_param(id.clone())];
        let constraints = as_constraints(exprs);
        let values = ValueMap::new();
        super::derive_param_intervals(&params, &constraints, &[], &values, &[], None)
            .into_iter()
            .next()
            .expect("one interval per auto param")
    }

    /// Derive intervals for a problem with SEVERAL autos and DEPENDENT CELLS,
    /// against the ValueMap the CLAMP box is really derived against.
    ///
    /// [`derive_one`] cannot express these cases: it is single-param and
    /// derives against an EMPTY map, in which no dependent cell resolves at
    /// all. Here the map comes from `build_trial_values` itself — the
    /// production fold — so every cell id holds the NUMBER this trial's auto
    /// assignment materialises it to, which is the precondition that makes a
    /// varying cell look like a constant to the derivation guard.
    ///
    /// `base` is what the model's map already holds before this trial
    /// (`problem.current_values`' role); `autos` pairs each auto id with its
    /// value in this trial; `cells` are folded in order over both, so a later
    /// cell may read an earlier one.
    fn derive_with_dependent_cells(
        base: &[(&reify_core::ValueCellId, f64)],
        autos: &[(&reify_core::ValueCellId, f64)],
        cells: &[(reify_core::ValueCellId, reify_ir::CompiledExpr)],
        exprs: Vec<reify_ir::CompiledExpr>,
    ) -> Vec<Sides> {
        use reify_core::DimensionVector;
        let params: Vec<reify_ir::AutoParam> = autos
            .iter()
            .map(|(id, _)| real_auto_param((*id).clone()))
            .collect();
        let trial: Vec<f64> = autos.iter().map(|&(_, v)| v).collect();
        let mut prior = ValueMap::new();
        for &(id, v) in base {
            prior.insert(
                id.clone(),
                reify_ir::Value::Scalar {
                    si_value: v,
                    dimension: DimensionVector::DIMENSIONLESS,
                },
            );
        }
        let values = crate::trial::build_trial_values(&trial_model(&prior, &params, cells), &trial);
        super::derive_param_intervals(&params, &as_constraints(exprs), cells, &values, &[], None)
    }

    /// `<a> OP <b>` between two cell refs — the derived-cell far-operand shape
    /// `cmp_ref_lit` cannot build.
    fn cmp_ref_ref(
        op: reify_ir::BinOp,
        a: &reify_core::ValueCellId,
        b: &reify_core::ValueCellId,
    ) -> reify_ir::CompiledExpr {
        use reify_core::Type;
        reify_ir::CompiledExpr::binop(op, real_ref(a), real_ref(b), Type::Bool)
    }

    /// `<k> * <id>` — a dependent cell body that VARIES with `id`.
    fn scaled_ref(k: f64, id: &reify_core::ValueCellId) -> reify_ir::CompiledExpr {
        use reify_core::Type;
        reify_ir::CompiledExpr::binop(
            reify_ir::BinOp::Mul,
            real_lit(k),
            real_ref(id),
            Type::dimensionless_scalar(),
        )
    }

    // ── The dependent-cell indirection hole (task #6146) ────────────────────
    //
    // `constant_operand_value` rejects a far operand that SYNTACTICALLY names
    // an auto, via `collect_value_refs`. That walk is purely syntactic: it
    // never expands `dependent_cells`. A derived cell that transitively reads
    // an auto is therefore invisible to it, while `build_trial_values` has
    // already folded that cell into the map as a finite number — so a
    // quantity that MOVES with the solve is mined as a fixed bound.

    /// ONE HOP: `a >= side` where `side = 3*c` and `c` is an auto.
    #[test]
    fn derive_intervals_rejects_far_operand_that_is_an_auto_reading_dependent_cell() {
        use reify_core::ValueCellId;
        use reify_ir::BinOp;
        let a = ValueCellId::new("Derive", "a");
        let c = ValueCellId::new("Derive", "c");
        let side = ValueCellId::new("Derive", "side");
        let cells = vec![(side.clone(), scaled_ref(3.0, &c))];
        let ivs = derive_with_dependent_cells(
            &[],
            &[(&a, 0.0), (&c, 2.5)],
            &cells,
            vec![cmp_ref_ref(BinOp::Ge, &a, &side)],
        );
        assert_eq!(
            ivs[0].lo(),
            None,
            "`a >= side` with `side = 3*c` must derive NO lower bound for `a`: \
             `side` is a VARYING quantity (it moves with auto `c`), and this \
             trial's materialised 7.5 is a snapshot of it, not a constant. \
             Deriving from it turns a moving quantity into a fixed clamp on \
             `a`, held while `c` walks away from the value that produced it"
        );
    }

    /// TWO HOPS: `side = 3*mid`, `mid = 2*c`. Pins that the rejection follows
    /// the chain TRANSITIVELY rather than stopping at the cell's own refs —
    /// `side`'s body never names an auto at all.
    #[test]
    fn derive_intervals_rejects_far_operand_reading_an_auto_two_cells_away() {
        use reify_core::ValueCellId;
        use reify_ir::BinOp;
        let a = ValueCellId::new("Derive", "a");
        let c = ValueCellId::new("Derive", "c");
        let mid = ValueCellId::new("Derive", "mid");
        let side = ValueCellId::new("Derive", "side");
        let cells = vec![
            (mid.clone(), scaled_ref(2.0, &c)),
            (side.clone(), scaled_ref(3.0, &mid)),
        ];
        let ivs = derive_with_dependent_cells(
            &[],
            &[(&a, 0.0), (&c, 1.25)],
            &cells,
            vec![cmp_ref_ref(BinOp::Ge, &a, &side)],
        );
        assert_eq!(
            ivs[0].lo(),
            None,
            "`a >= side` with `side = 3*mid` and `mid = 2*c` must derive NO \
             lower bound: `side` names no auto DIRECTLY, so a one-hop check \
             would pass it and still clamp `a` against a quantity varying with \
             auto `c`. Auto dependence has to be followed transitively"
        );
    }

    /// ANTI-VACUITY CONTROL — green today and must STAY green. A derived cell
    /// reading NO auto is a named alias for a constant
    /// (`examples/fea_bracket_minimize_mass.ri`'s `let yield_limit = 310MPa`),
    /// and mining a bound from it is CORRECT. Without this case the fix above
    /// could pass by rejecting every dependent cell outright.
    #[test]
    fn derive_intervals_still_mines_a_dependent_cell_that_reads_no_auto() {
        use reify_core::ValueCellId;
        use reify_ir::BinOp;
        let a = ValueCellId::new("Derive", "a");
        let c = ValueCellId::new("Derive", "c");
        let yield_limit = ValueCellId::new("Derive", "yield_limit");
        let cells = vec![(yield_limit.clone(), real_lit(310.0))];
        let ivs = derive_with_dependent_cells(
            &[],
            &[(&a, 0.0), (&c, 2.5)],
            &cells,
            vec![cmp_ref_ref(BinOp::Ge, &a, &yield_limit)],
        );
        assert_eq!(
            ivs[0].lo(),
            Some(&closed(310.0, 0)),
            "`a >= yield_limit` with `yield_limit` a constant-only derived cell \
             must STILL derive 310.0: nothing about it varies with the solve, \
             so it is a genuine bound. Rejecting every dependent cell would \
             silently widen the box of every model that names its limits"
        );
    }

    /// An INLINE far operand naming an auto
    /// (`docs/prds/v0_6/fixtures/discrete_mixed.ri`'s
    /// `constraint t >= (if up then 3.0 else 5.0)`) is read by HC4 as the HULL
    /// of its branches: the sound low end, whichever branch this trial takes.
    /// #6146's concern was mining the TRIAL SNAPSHOT of a moving quantity, so
    /// the branch order here discriminates: the taken branch (`up = 1.0`, the
    /// `then` branch) is 5.0 and the hull's low end 3.0. The dependent-cell
    /// indirection tests above still derive nothing.
    #[test]
    fn derive_intervals_reads_an_inline_conditional_far_operand_as_its_branch_hull() {
        use reify_core::{Type, ValueCellId, hash::ContentHash};
        use reify_ir::{BinOp, CompiledExpr, CompiledExprKind};
        let a = ValueCellId::new("Derive", "a");
        let up = ValueCellId::new("Derive", "up");
        let condition = real_ref(&up);
        let then_branch = real_lit(5.0);
        let else_branch = real_lit(3.0);
        let content_hash = ContentHash::of(&[TAG_CONDITIONAL])
            .combine(condition.content_hash)
            .combine(then_branch.content_hash)
            .combine(else_branch.content_hash);
        let far = CompiledExpr {
            kind: CompiledExprKind::Conditional {
                condition: Box::new(condition),
                then_branch: Box::new(then_branch),
                else_branch: Box::new(else_branch),
            },
            result_type: Type::dimensionless_scalar(),
            content_hash,
        };
        let ivs = derive_with_dependent_cells(
            &[],
            &[(&a, 0.0), (&up, 1.0)],
            &[],
            vec![CompiledExpr::binop(BinOp::Ge, real_ref(&a), far, Type::Bool)],
        );
        assert_eq!(
            ivs[0].lo(),
            Some(&closed(3.0, 0)),
            "`a >= (if up then 5.0 else 3.0)` must derive the branch hull's low end \
             3.0, never this trial's taken-branch snapshot 5.0: the branch taken \
             varies with auto `up`"
        );
    }

    /// A CYCLE-TAINTED cell is never mined as a bound. `dependent_cell_auto_reads`
    /// reports it `Unfoldable`, which the guard reads as "varies"; were it read
    /// as "not a cell" (an absent entry), the bogus bound would be mined.
    ///
    /// `p = q + c` and `q = p` are both cycle-tainted AND transitively read auto
    /// `c`. Reaching `derive_param_intervals` directly is what makes this
    /// testable: reify-eval's `build_dependent_cells` pre-drops cycles, which is
    /// the only reason the shape is unreachable in production. That is a
    /// property of the CALLER, not of anything enforced here, so a producer
    /// that stops pre-dropping cycles would get no compile error; this test is
    /// the failure it gets instead.
    #[test]
    fn derive_intervals_rejects_a_cycle_tainted_dependent_cell_far_operand() {
        use reify_core::{Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr};
        let a = ValueCellId::new("Derive", "a");
        let c = ValueCellId::new("Derive", "c");
        let p = ValueCellId::new("Derive", "p");
        let q = ValueCellId::new("Derive", "q");
        let cells = vec![
            (
                p.clone(),
                CompiledExpr::binop(
                    BinOp::Add,
                    real_ref(&q),
                    real_ref(&c),
                    Type::dimensionless_scalar(),
                ),
            ),
            (q.clone(), real_ref(&p)),
        ];
        // `q` carries a value from the model's last evaluation, so the fold
        // still resolves the cycle to finite numbers (p = q + c = 3.5) — the
        // guard cannot lean on an `Undef` to save it.
        let ivs = derive_with_dependent_cells(
            &[(&q, 1.0)],
            &[(&a, 0.0), (&c, 2.5)],
            &cells,
            vec![cmp_ref_ref(BinOp::Ge, &a, &p)],
        );
        assert_eq!(
            ivs[0].lo(),
            None,
            "`a >= p` with `p = q + c` and `q = p` must derive NO lower bound: \
             `p` is cycle-tainted, so `dependent_cell_auto_reads` reports it \
             Unfoldable, and this guard must read that as varying. Reading it \
             as not-a-cell mines a bound that moves with `c`"
        );
    }

    /// (a) A plain `q >= 1.0` / `q <= 100.0` pair derives the raw constraint box,
    /// both sides non-strict.
    #[test]
    fn derive_intervals_two_sided_non_strict() {
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");
        let iv = derive_one(
            &q,
            vec![
                cmp_ref_lit(BinOp::Ge, &q, 1.0),
                cmp_ref_lit(BinOp::Le, &q, 100.0),
            ],
        );
        assert_eq!(
            iv.lo(),
            Some(&closed(1.0, 0)),
            "`q >= 1.0` must derive a closed lower side of 1.0"
        );
        assert_eq!(
            iv.hi(),
            Some(&closed(100.0, 1)),
            "`q <= 100.0` must derive a closed upper side of 100.0"
        );
    }

    /// (a′) The reversed operand order (`1.0 <= q`, `100.0 >= q`) must derive the
    /// same box — the near operand can be on either side.
    #[test]
    fn derive_intervals_reversed_operand_order() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};
        let q = reify_core::ValueCellId::new("Derive", "q");
        let le = CompiledExpr::binop(BinOp::Le, real_lit(1.0), real_ref(&q), Type::Bool);
        let ge = CompiledExpr::binop(BinOp::Ge, real_lit(100.0), real_ref(&q), Type::Bool);
        let iv = derive_one(&q, vec![le, ge]);
        assert_eq!(
            iv.lo(),
            Some(&closed(1.0, 0)),
            "`1.0 <= q` must derive a closed lower side of 1.0"
        );
        assert_eq!(
            iv.hi(),
            Some(&closed(100.0, 1)),
            "`100.0 >= q` must derive a closed upper side of 100.0"
        );
    }

    /// (b) The `Sub` slack shapes emitted by `synthesise_floor_constraints`:
    /// `q - 1.0 >= 0.02` → lo = 1.02;  `100.0 - q >= 2.0` → hi = 98.0.
    /// Deriving these is what recovers the FLOORED box (the clamp target).
    #[test]
    fn derive_intervals_floor_slack_shapes() {
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");

        let lower = derive_one(
            &q,
            vec![cmp_sub_lit(BinOp::Ge, real_ref(&q), real_lit(1.0), 0.02)],
        );
        let lo = lower
            .lo()
            .expect("`q - 1.0 >= 0.02` must derive a lower bound");
        assert!(
            (lo.value() - 1.02).abs() < 1e-12,
            "`q - 1.0 >= 0.02` must derive lo = 1.02, got {}",
            lo.value()
        );
        assert!(!lo.is_open(), "a `Ge`-sourced side must be closed");
        assert_eq!(lower.hi(), None, "no upper bound in this constraint set");

        let upper = derive_one(
            &q,
            vec![cmp_sub_lit(BinOp::Ge, real_lit(100.0), real_ref(&q), 2.0)],
        );
        let hi = upper
            .hi()
            .expect("`100.0 - q >= 2.0` must derive an upper bound");
        assert!(
            (hi.value() - 98.0).abs() < 1e-12,
            "`100.0 - q >= 2.0` must derive hi = 98.0, got {}",
            hi.value()
        );
        assert!(!hi.is_open(), "a `Ge`-sourced side must be closed");
        assert_eq!(upper.lo(), None, "no lower bound in this constraint set");
    }

    /// (c) A strict `q > 1.0` derives lo = 1.0 flagged strict, and each
    /// [`crate::domain::StrictBound`] consumer composes it differently: the general clamp
    /// DROPS it (a clamp target must never be a value at which the strict
    /// comparison is violated), a seed KEEPS it (a seed has no such obligation),
    /// and the γ clamp steps one representable value INSIDE it (the closest value
    /// the exact comparison accepts). The mirrored `q < 5.0` pins the high side.
    #[test]
    fn clamp_boxes_strict_side_policy_per_consumer() {
        use crate::domain::StrictBound;
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");
        let params = vec![real_auto_param(q.clone())];
        let values = ValueMap::new();
        let (default_lo, default_hi) = crate::domain::effective_bounds(&params[0]);

        let lower = as_constraints(vec![cmp_ref_lit(BinOp::Gt, &q, 1.0)]);
        let intervals = super::derive_param_intervals(&params, &lower, &[], &values, &[], None);
        assert_eq!(
            intervals[0].lo(),
            Some(&open(1.0, 0)),
            "`q > 1.0` must derive an OPEN lo = 1.0"
        );
        for (policy, expected, why) in [
            (
                StrictBound::Dropped,
                (default_lo, default_hi),
                "must DROP the Gt-sourced bound",
            ),
            (
                StrictBound::Kept,
                (1.0, default_hi),
                "must KEEP the Gt-sourced bound as-is",
            ),
            (
                StrictBound::SteppedInside,
                (1.0_f64.next_up(), default_hi),
                "must step the Gt-sourced bound one representable value UP",
            ),
        ] {
            assert_eq!(
                table_from(&params, &intervals).clamp_boxes(policy)[0],
                expected,
                "{policy:?} {why}"
            );
        }

        let upper = as_constraints(vec![cmp_ref_lit(BinOp::Lt, &q, 5.0)]);
        let intervals = super::derive_param_intervals(&params, &upper, &[], &values, &[], None);
        assert_eq!(
            intervals[0].hi(),
            Some(&open(5.0, 0)),
            "`q < 5.0` must derive an OPEN hi = 5.0"
        );
        for (policy, expected, why) in [
            (
                StrictBound::Dropped,
                (default_lo, default_hi),
                "must DROP the Lt-sourced bound",
            ),
            (
                StrictBound::Kept,
                (default_lo, 5.0),
                "must KEEP the Lt-sourced bound as-is",
            ),
            (
                StrictBound::SteppedInside,
                (default_lo, 5.0_f64.next_down()),
                "must step the Lt-sourced bound one representable value DOWN",
            ),
        ] {
            assert_eq!(
                table_from(&params, &intervals).clamp_boxes(policy)[0],
                expected,
                "{policy:?} {why}"
            );
        }
    }

    /// (d) Tightest wins when two constraints bound the same side.
    #[test]
    fn derive_intervals_tightest_bound_wins() {
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");
        let iv = derive_one(
            &q,
            vec![
                cmp_ref_lit(BinOp::Ge, &q, 1.0),
                cmp_ref_lit(BinOp::Ge, &q, 7.5), // tighter low
                cmp_ref_lit(BinOp::Le, &q, 100.0),
                cmp_ref_lit(BinOp::Le, &q, 42.0), // tighter high
            ],
        );
        assert_eq!(
            iv.lo(),
            Some(&closed(7.5, 1)),
            "the tightest (largest) lower bound must win"
        );
        assert_eq!(
            iv.hi(),
            Some(&closed(42.0, 3)),
            "the tightest (smallest) upper bound must win"
        );
    }

    /// (d′) On an exact tie the STRICT bound wins, in either insertion order:
    /// `{q > c}` is a proper subset of `{q ≥ c}`, so it is the tighter bound. A
    /// non-strict twin must never hide a strict bound from a clamp box.
    #[test]
    fn derive_intervals_strict_bound_wins_an_exact_tie() {
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");
        for (strict_op, non_strict_op) in [(BinOp::Gt, BinOp::Ge), (BinOp::Lt, BinOp::Le)] {
            let strict = || cmp_ref_lit(strict_op, &q, 1.0);
            let non_strict = || cmp_ref_lit(non_strict_op, &q, 1.0);
            for (order, exprs, strict_index) in [
                ("strict first", vec![strict(), non_strict()], 0),
                ("non-strict first", vec![non_strict(), strict()], 1),
            ] {
                let iv = derive_one(&q, exprs);
                let side = if strict_op == BinOp::Gt {
                    iv.lo()
                } else {
                    iv.hi()
                };
                assert_eq!(
                    side,
                    Some(&open(1.0, strict_index)),
                    "`q {strict_op:?} 1.0` ∧ `q {non_strict_op:?} 1.0` ({order}): the strict \
                     bound must win the tie"
                );
            }
        }
    }

    /// (e) SKIP rules — a far operand that references another auto param, a
    /// multi-auto shape, an `Eq`/`Ne` op, and a non-finite/Undef far operand all
    /// yield no bound. A bound that cannot be evaluated must never become a clamp.
    #[test]
    fn derive_intervals_skips_unusable_shapes() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr, Value};

        let q = reify_core::ValueCellId::new("Derive", "q");
        let p = reify_core::ValueCellId::new("Derive", "p");
        let params = vec![real_auto_param(q.clone()), real_auto_param(p.clone())];
        let values = ValueMap::new();

        // `q >= p` — far operand names another auto param.
        let q_ge_p = CompiledExpr::binop(BinOp::Ge, real_ref(&q), real_ref(&p), Type::Bool);
        // `q + p >= 10.0` — multi-auto near operand, not a recognised shape.
        let sum = CompiledExpr::binop(
            BinOp::Add,
            real_ref(&q),
            real_ref(&p),
            Type::dimensionless_scalar(),
        );
        let sum_ge = CompiledExpr::binop(BinOp::Ge, sum, real_lit(10.0), Type::Bool);
        // `q == 3.0` — Eq is not an inequality.
        let q_eq = cmp_ref_lit(BinOp::Eq, &q, 3.0);
        // `q != 4.0` — Ne is not an inequality.
        let q_ne = cmp_ref_lit(BinOp::Ne, &q, 4.0);
        // `q >= undef` — far operand does not evaluate to a finite f64.
        let undef = CompiledExpr::literal(Value::Undef, Type::dimensionless_scalar());
        let q_ge_undef = CompiledExpr::binop(BinOp::Ge, real_ref(&q), undef, Type::Bool);
        // `q <= inf` — far operand is non-finite.
        let q_le_inf = cmp_ref_lit(BinOp::Le, &q, f64::INFINITY);

        let constraints = as_constraints(vec![q_ge_p, sum_ge, q_eq, q_ne, q_ge_undef, q_le_inf]);
        let intervals = super::derive_param_intervals(&params, &constraints, &[], &values, &[], None);

        assert_eq!(
            intervals[0],
            Sides::default(),
            "none of the skipped shapes may contribute a bound for q"
        );
        assert_eq!(
            intervals[1],
            Sides::default(),
            "none of the skipped shapes may contribute a bound for p"
        );
    }

    /// (e′) Coefficient and nonlinear ORDER shapes, read by HC4 (task #6655):
    /// each derives the bound its rearrangement implies, with the leaf's own
    /// strictness.
    #[test]
    fn derive_intervals_reads_nonlinear_order_shapes() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};
        let q = reify_core::ValueCellId::new("Derive", "q");
        let real = Type::dimensionless_scalar;
        let cmp =
            |op, near: CompiledExpr, v| CompiledExpr::binop(op, near, real_lit(v), Type::Bool);
        let arith = |op, l, r| CompiledExpr::binop(op, l, r, real());

        let scaled = derive_one(
            &q,
            vec![cmp(
                BinOp::Gt,
                arith(BinOp::Mul, real_lit(2.0), real_ref(&q)),
                3.0,
            )],
        );
        assert_eq!(scaled.lo(), Some(&open(1.5, 0)), "`2*q > 3` ⇒ q > 1.5");
        assert_eq!(scaled.hi(), None);

        let squared = derive_one(
            &q,
            vec![cmp(
                BinOp::Le,
                arith(BinOp::Mul, real_ref(&q), real_ref(&q)),
                4.0,
            )],
        );
        assert_eq!(
            (squared.lo(), squared.hi()),
            (Some(&closed(-2.0, 0)), Some(&closed(2.0, 0))),
            "`q*q <= 4` ⇒ -2 <= q <= 2"
        );

        let root = reify_test_support::std_call("sqrt", vec![real_ref(&q)], real());
        let rooted = derive_one(&q, vec![cmp(BinOp::Le, root, 3.0)]);
        assert_eq!(
            (rooted.lo(), rooted.hi()),
            (Some(&closed(0.0, 0)), Some(&closed(9.0, 0))),
            "`sqrt(q) <= 3` ⇒ 0 <= q <= 9 (the low side is sqrt's domain)"
        );

        let halved = derive_one(
            &q,
            vec![cmp(
                BinOp::Ge,
                arith(BinOp::Div, real_ref(&q), real_lit(2.0)),
                1.0,
            )],
        );
        assert_eq!(halved.lo(), Some(&closed(2.0, 0)), "`q / 2 >= 1` ⇒ q >= 2");
    }

    /// A side an operator's DOMAIN sets, not the comparison, is strict only
    /// where the strict leaf really fails. `sqrt(q) < 3` holds at q = 0, so a
    /// strict low side would make `StrictBound::SteppedInside` drop that valid
    /// point; `sqrt(q) > 0` fails there, so its low side stays strict. A leaf
    /// over two autos cannot be evaluated at one auto's endpoint, so its sides
    /// keep the leaf's strictness: the safe direction for every
    /// `StrictBound` consumer.
    #[test]
    fn derive_intervals_marks_a_side_strict_only_where_the_strict_leaf_fails() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};
        let q = reify_core::ValueCellId::new("Derive", "q");
        let p = reify_core::ValueCellId::new("Derive", "p");
        let real = Type::dimensionless_scalar;
        let root = || reify_test_support::std_call("sqrt", vec![real_ref(&q)], real());
        let cmp =
            |op, near: CompiledExpr, v| CompiledExpr::binop(op, near, real_lit(v), Type::Bool);

        let below = derive_one(&q, vec![cmp(BinOp::Lt, root(), 3.0)]);
        assert_eq!(
            (below.lo(), below.hi()),
            (Some(&closed(0.0, 0)), Some(&open(9.0, 0))),
            "`sqrt(q) < 3` ⇒ 0 <= q < 9: sqrt(0) < 3 holds, sqrt(9) < 3 does not"
        );

        let above = derive_one(&q, vec![cmp(BinOp::Gt, root(), 0.0)]);
        assert_eq!(
            above.lo(),
            Some(&open(0.0, 0)),
            "`sqrt(q) > 0` ⇒ q > 0: sqrt(0) > 0 fails, so the domain edge stays strict"
        );

        let coupled = cmp(
            BinOp::Lt,
            CompiledExpr::binop(
                BinOp::Add,
                root(),
                CompiledExpr::binop(BinOp::Mul, real_ref(&p), real_ref(&p), real()),
                real(),
            ),
            3.0,
        );
        let ivs = derive_with_dependent_cells(&[], &[(&q, 1.0), (&p, 1.0)], &[], vec![coupled]);
        assert_eq!(
            ivs[0].lo(),
            Some(&open(0.0, 0)),
            "`sqrt(q) + p*p < 3` over two autos keeps the leaf's strictness"
        );
    }

    /// (f) `And` recursion collects from both branches, exactly like
    /// `collect_slack_terms` / `collect_floor_terms`.
    #[test]
    fn derive_intervals_recurses_into_and() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};
        let q = reify_core::ValueCellId::new("Derive", "q");
        let conj = CompiledExpr::binop(
            BinOp::And,
            cmp_ref_lit(BinOp::Ge, &q, 1.0),
            cmp_ref_lit(BinOp::Le, &q, 100.0),
            Type::Bool,
        );
        let iv = derive_one(&q, vec![conj]);
        assert_eq!(
            iv.lo(),
            Some(&closed(1.0, 0)),
            "And recursion must collect the lower bound from the left branch"
        );
        assert_eq!(
            iv.hi(),
            Some(&closed(100.0, 0)),
            "And recursion must collect the upper bound from the right branch"
        );
    }

    /// (g) Clamp-box composition: a derived side replaces the default side, an
    /// absent side keeps the default.
    #[test]
    fn clamp_boxes_compose_per_side_with_defaults() {
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");
        let params = vec![real_auto_param(q.clone())];
        let (default_lo, default_hi) = crate::domain::effective_bounds(&params[0]);
        let values = ValueMap::new();

        // Lower only.
        let lower_only = as_constraints(vec![cmp_ref_lit(BinOp::Ge, &q, 1.0)]);
        let iv = super::derive_param_intervals(&params, &lower_only, &[], &values, &[], None);
        assert_eq!(
            table_from(&params, &iv).clamp_boxes(crate::domain::StrictBound::Dropped)[0],
            (1.0, default_hi),
            "a derived low side replaces the default low; the absent high side keeps the default"
        );

        // Upper only.
        let upper_only = as_constraints(vec![cmp_ref_lit(BinOp::Le, &q, 100.0)]);
        let iv = super::derive_param_intervals(&params, &upper_only, &[], &values, &[], None);
        assert_eq!(
            table_from(&params, &iv).clamp_boxes(crate::domain::StrictBound::Dropped)[0],
            (default_lo, 100.0),
            "a derived high side replaces the default high; the absent low side keeps the default"
        );

        // Neither.
        let iv = super::derive_param_intervals(&params, &[], &[], &values, &[], None);
        assert_eq!(
            table_from(&params, &iv).clamp_boxes(crate::domain::StrictBound::Dropped)[0],
            (default_lo, default_hi),
            "no derived side → the default box verbatim"
        );
    }

    /// (g′) An empty / inverted composed box falls back to the default bounds
    /// WHOLESALE. This is the guard that keeps a genuinely floor-empty problem
    /// (e.g. `x > 10mm ∧ x < 10.3mm`, whose floored pair inverts to
    /// lo 0.0102 > hi 0.0101) reporting `Infeasible` exactly as it does today,
    /// rather than clamping into a degenerate box.
    #[test]
    fn clamp_boxes_empty_box_falls_back_wholesale() {
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");
        let params = vec![real_auto_param(q.clone())];
        let (default_lo, default_hi) = crate::domain::effective_bounds(&params[0]);
        let values = ValueMap::new();

        // Inverted: q >= 50.0 AND q <= 10.0.
        let inverted = as_constraints(vec![
            cmp_ref_lit(BinOp::Ge, &q, 50.0),
            cmp_ref_lit(BinOp::Le, &q, 10.0),
        ]);
        let iv = super::derive_param_intervals(&params, &inverted, &[], &values, &[], None);
        assert_eq!(
            table_from(&params, &iv).clamp_boxes(crate::domain::StrictBound::Dropped)[0],
            (default_lo, default_hi),
            "an inverted composed box must fall back to the default bounds WHOLESALE"
        );

        // Degenerate (lo == hi): q >= 5.0 AND q <= 5.0.
        let degenerate = as_constraints(vec![
            cmp_ref_lit(BinOp::Ge, &q, 5.0),
            cmp_ref_lit(BinOp::Le, &q, 5.0),
        ]);
        let iv = super::derive_param_intervals(&params, &degenerate, &[], &values, &[], None);
        assert_eq!(
            table_from(&params, &iv).clamp_boxes(crate::domain::StrictBound::Dropped)[0],
            (default_lo, default_hi),
            "a zero-width composed box (!(lo < hi)) must fall back to the default bounds"
        );

        // Inverted only AFTER stepping: q > 1.0 AND q < next_up(1.0) is a valid
        // raw box, but no representable value lies strictly inside it.
        let one_ulp_wide = as_constraints(vec![
            cmp_ref_lit(BinOp::Gt, &q, 1.0),
            cmp_ref_lit(BinOp::Lt, &q, 1.0_f64.next_up()),
        ]);
        let iv = super::derive_param_intervals(&params, &one_ulp_wide, &[], &values, &[], None);
        assert_eq!(
            table_from(&params, &iv).clamp_boxes(crate::domain::StrictBound::Kept)[0],
            (1.0, 1.0_f64.next_up()),
            "the raw one-ULP-wide box is non-empty, so Kept must use it as-is"
        );
        assert_eq!(
            table_from(&params, &iv).clamp_boxes(crate::domain::StrictBound::SteppedInside)[0],
            (default_lo, default_hi),
            "a box that inverts only after SteppedInside must fall back to the default bounds WHOLESALE"
        );
    }

    /// The domain table of `params` over sides already derived for them,
    /// refuted or not.
    fn table_from(params: &[reify_ir::AutoParam], sides: &[Sides]) -> crate::domain::DomainTable {
        crate::domain::DomainTable::new(params, sides.to_vec(), std::collections::HashSet::new())
    }

    // ---- floor narrowing of the domain table (#9267) ----

    /// A Length literal, `v` in SI metres.
    fn length_lit(v: f64) -> reify_ir::CompiledExpr {
        reify_ir::CompiledExpr::literal(
            reify_ir::Value::Scalar {
                si_value: v,
                dimension: reify_core::DimensionVector::LENGTH,
            },
            reify_core::Type::length(),
        )
    }

    /// `l − r >= m`, the slack row `synthesise_floor_constraints` emits.
    fn floor_row(
        l: reify_ir::CompiledExpr,
        r: reify_ir::CompiledExpr,
        m: reify_ir::CompiledExpr,
    ) -> reify_ir::CompiledExpr {
        use reify_ir::{BinOp, CompiledExpr};
        let ty = l.result_type.clone();
        let slack = CompiledExpr::binop(BinOp::Sub, l, r, ty);
        CompiledExpr::binop(BinOp::Ge, slack, m, reify_core::Type::Bool)
    }

    /// `problem`'s table narrowed by the per-leaf sides of the `floor` rows
    /// alone.
    fn floored_table(
        problem: &ResolutionProblem,
        floor: Vec<reify_ir::CompiledExpr>,
    ) -> crate::domain::DomainTable {
        let table = super::derive_domains(problem, None)
            .expect("fixture integrity: the original constraints are not refuted");
        let floor = as_constraints(floor);
        let floor_sides = super::floor_sides(&floor, problem, &problem.current_values, None);
        table.narrowed_by(&floor_sides)
    }

    /// (a) `q >= 1 ∧ q <= 100` floored by `q − 1 >= 0.02` and `100 − q >= 2`
    /// clamps to the floored window (1.02, 98.0): the box a derivation over
    /// the originals plus the floor composes.
    #[test]
    fn a_floored_table_clamps_to_the_floored_window() {
        use crate::domain::StrictBound;
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");
        let problem = seed_problem(
            vec![real_auto_param(q.clone())],
            vec![
                cmp_ref_lit(BinOp::Ge, &q, 1.0),
                cmp_ref_lit(BinOp::Le, &q, 100.0),
            ],
            ValueMap::new(),
        );
        let narrowed = floored_table(
            &problem,
            vec![
                floor_row(real_ref(&q), real_lit(1.0), real_lit(0.02)),
                floor_row(real_lit(100.0), real_ref(&q), real_lit(2.0)),
            ],
        );
        let (lo, hi) = narrowed.clamp_boxes(StrictBound::Dropped)[0];
        assert!(
            (lo - 1.02).abs() < 1e-12 && (hi - 98.0).abs() < 1e-12,
            "expected the floored window (1.02, 98.0), got ({lo}, {hi})"
        );
    }

    /// (b) A floor-EMPTY bracket: `x >= 10mm ∧ x <= 10.3mm` floored by margins
    /// 0.2mm and 0.206mm crosses (≈10.2mm above ≈10.094mm). Narrowing is no
    /// refutation — the floor is the solver's own construct, and the model is
    /// feasible — so the auto keeps NO sides: it clamps to the base box and has
    /// no seed box, which keeps the model reporting RobustnessFloorInfeasible.
    #[test]
    fn a_floor_that_crosses_the_sides_drops_them_without_refuting() {
        use crate::domain::StrictBound;
        use reify_ir::BinOp;
        let x = reify_core::ValueCellId::new("Derive", "x");
        let x_ref = || reify_ir::CompiledExpr::value_ref(x.clone(), reify_core::Type::length());
        let problem = seed_problem(
            vec![length_auto(x.clone())],
            vec![
                length_cmp(BinOp::Ge, &x, 0.010),
                length_cmp(BinOp::Le, &x, 0.0103),
            ],
            ValueMap::new(),
        );
        let narrowed = floored_table(
            &problem,
            vec![
                floor_row(x_ref(), length_lit(0.010), length_lit(0.0002)),
                floor_row(length_lit(0.0103), x_ref(), length_lit(0.000206)),
            ],
        );
        assert_eq!(
            narrowed.clamp_boxes(StrictBound::Dropped)[0],
            (1e-6, 10.0),
            "crossed floored sides must fall back to the Length base box wholesale"
        );
        let domain = narrowed.get(0).expect("one entry per auto");
        assert_eq!(
            domain.seed_box(),
            None,
            "an auto with no sides has no seed box"
        );
        assert_eq!((domain.lo(), domain.hi()), (None, None));
    }

    /// (c) The γ clamp box (`SolveRegime::TradeoffBlend`): `t > 1mm ∧ t < 4mm`
    /// steps each strict side one representable value inside.
    #[test]
    fn the_tradeoff_clamp_box_steps_strict_sides_inside() {
        use crate::domain::StrictBound;
        use reify_ir::BinOp;
        let t = reify_core::ValueCellId::new("Derive", "t");
        let problem = seed_problem(
            vec![length_auto(t.clone())],
            vec![
                length_cmp(BinOp::Gt, &t, 0.001),
                length_cmp(BinOp::Lt, &t, 0.004),
            ],
            ValueMap::new(),
        );
        let table = super::derive_domains(&problem, None).expect("1mm < t < 4mm is satisfiable");
        assert_eq!(
            table.clamp_boxes(StrictBound::SteppedInside)[0],
            (0.001_f64.next_up(), 0.004_f64.next_down())
        );
    }

    // ---- extract_initial_point derived seeding (task #5618, step-3/step-4) ----

    /// Length auto param with `bounds: None` — the production shape.
    fn length_auto(id: reify_core::ValueCellId) -> reify_ir::AutoParam {
        use reify_core::Type;
        reify_ir::AutoParam {
            id,
            param_type: Type::length(),
            bounds: None,
            free: true,
        }
    }

    /// `<id> OP <v>` as a Length comparison (`v` in SI metres).
    fn length_cmp(
        op: reify_ir::BinOp,
        id: &reify_core::ValueCellId,
        v: f64,
    ) -> reify_ir::CompiledExpr {
        use reify_core::{DimensionVector, Type};
        reify_ir::CompiledExpr::binop(
            op,
            reify_ir::CompiledExpr::value_ref(id.clone(), Type::length()),
            reify_ir::CompiledExpr::literal(
                reify_ir::Value::Scalar {
                    si_value: v,
                    dimension: DimensionVector::LENGTH,
                },
                Type::length(),
            ),
            Type::Bool,
        )
    }

    /// Objective-free `ResolutionProblem` for `extract_initial_point` seeding tests.
    fn seed_problem(
        auto_params: Vec<reify_ir::AutoParam>,
        exprs: Vec<reify_ir::CompiledExpr>,
        current_values: ValueMap,
    ) -> ResolutionProblem {
        ResolutionProblem {
            dependent_cells: Vec::new(),
            auto_params,
            constraints: as_constraints(exprs),
            current_values,
            objective: None,
            functions: vec![].into(),
        }
    }

    /// `extract_initial_point` over the problem's own domain table.
    fn seed_of(problem: &ResolutionProblem) -> Vec<f64> {
        let table = super::derive_domains(problem, None)
            .expect("fixture integrity: a seed fixture is not refuted");
        super::extract_initial_point(problem, &table)
    }

    /// [`seed_problem`] with dependent cells, for the #6146 seed-path fixtures.
    fn seed_problem_with_cells(
        auto_params: Vec<reify_ir::AutoParam>,
        exprs: Vec<reify_ir::CompiledExpr>,
        current_values: ValueMap,
        dependent_cells: Vec<(reify_core::ValueCellId, reify_ir::CompiledExpr)>,
    ) -> ResolutionProblem {
        ResolutionProblem {
            dependent_cells,
            ..seed_problem(auto_params, exprs, current_values)
        }
    }

    /// (f) SEED-PATH CONSEQUENCE of the #6146 derivation guard — pinned here
    /// rather than left to be inferred from the interval assertions.
    ///
    /// `extract_initial_point` is one of the three SEED consumers of
    /// `derive_param_intervals`, and unlike the CLAMP box it does not need an
    /// invariant bound — any plausible start point will do. The guard is
    /// nevertheless applied UNIFORMLY, so for an auto floored ONLY by a derived
    /// cell the derivation now yields `(None, None)` and the seed falls all the
    /// way through to the fixed `0.01`, rather than starting from this trial's
    /// snapshot of `side`.
    ///
    /// That is a deliberate, priced trade — see `constant_operand_value`'s doc
    /// for why one rule beats a per-consumer split — and this test is what makes
    /// it visible. If a future change gives the seed paths their own policy,
    /// THIS is the assertion that should flip, consciously.
    #[test]
    fn extract_initial_point_derived_cell_floor_falls_through_to_fixed_default() {
        use reify_core::{DimensionVector, ValueCellId};
        use reify_ir::{BinOp, Value};

        let a = ValueCellId::new("Seed", "a");
        let c = ValueCellId::new("Seed", "c");
        let side = ValueCellId::new("Seed", "side");

        // The model's evaluated state: `c` and the derived `side = 3*c` both
        // resolve, `a` does not — so the current-value arm cannot short-circuit
        // and the derived-box arm is the one under test.
        let mut values = ValueMap::new();
        for (id, v) in [(&c, 2.5), (&side, 7.5)] {
            values.insert(
                id.clone(),
                Value::Scalar {
                    si_value: v,
                    dimension: DimensionVector::DIMENSIONLESS,
                },
            );
        }
        let problem = seed_problem_with_cells(
            vec![real_auto_param(a.clone()), real_auto_param(c.clone())],
            vec![cmp_ref_ref(BinOp::Ge, &a, &side)],
            values,
            vec![(side.clone(), scaled_ref(3.0, &c))],
        );

        assert_eq!(
            seed_of(&problem)[0],
            0.01,
            "`a >= side` with `side = 3*c` derives neither side for `a`, so the \
             seed falls through to the fixed default — the guard is applied to \
             the SEED paths too, giving up #5618's derived start point for this \
             shape rather than starting from a snapshot that moves with `c`"
        );
    }

    /// (a) Two derived sides → the seed is the derived box's MIDPOINT, not the
    /// fixed `0.01` fallback. This is the defect's proximate cause: `q >= 1 ∧
    /// q <= 100` seeded at 0.01, outside the synthesised floor's `[1.02, …]`
    /// window, so Nelder-Mead approached the region from the wrong side.
    #[test]
    fn extract_initial_point_seeds_derived_midpoint() {
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Seed", "q");
        let problem = seed_problem(
            vec![real_auto_param(q.clone())],
            vec![
                cmp_ref_lit(BinOp::Ge, &q, 1.0),
                cmp_ref_lit(BinOp::Le, &q, 100.0),
            ],
            ValueMap::new(),
        );
        let seed = seed_of(&problem);
        assert!(
            (seed[0] - 50.5).abs() < 1e-12,
            "expected the midpoint of the derived box [1, 100] = 50.5, got {} \
             (0.01 means the derived box was ignored)",
            seed[0]
        );
    }

    /// (b) Exactly one derived side → nudge INWARD from that bound by
    /// `max(SEED_NUDGE_REL·|v|, SEED_NUDGE_ABS)`, never the midpoint of the
    /// half-open box. For `thickness > 1mm` the derived box is
    /// `[0.001, default_hi = 10.0]`, whose midpoint would be an absurd 5 m.
    #[test]
    fn extract_initial_point_one_sided_seed_nudges_inward() {
        use reify_ir::BinOp;
        let t = reify_core::ValueCellId::new("Seed", "thickness");
        let problem = seed_problem(
            vec![length_auto(t.clone())],
            vec![length_cmp(BinOp::Gt, &t, 0.001)],
            ValueMap::new(),
        );
        let seed = seed_of(&problem);
        let expected = 0.001 + (super::SEED_NUDGE_REL * 0.001).max(super::SEED_NUDGE_ABS);
        assert!(
            (seed[0] - expected).abs() < 1e-15,
            "expected a one-sided seed nudged just inside the 1mm bound ({expected} m), got {} m",
            seed[0]
        );
        assert!(
            seed[0] < 0.002,
            "the one-sided seed must NOT be the midpoint of [0.001, 10.0] (= 5 m); got {} m",
            seed[0]
        );
    }

    /// (c) An existing `current_values` entry still wins over any derived box —
    /// the precedence head of the chain is unchanged.
    #[test]
    fn extract_initial_point_current_value_still_wins() {
        use reify_core::DimensionVector;
        use reify_ir::{BinOp, Value};
        let q = reify_core::ValueCellId::new("Seed", "q");
        let mut current = ValueMap::new();
        current.insert(
            q.clone(),
            Value::Scalar {
                si_value: 7.25,
                dimension: DimensionVector::DIMENSIONLESS,
            },
        );
        let problem = seed_problem(
            vec![real_auto_param(q.clone())],
            vec![
                cmp_ref_lit(BinOp::Ge, &q, 1.0),
                cmp_ref_lit(BinOp::Le, &q, 100.0),
            ],
            current,
        );
        let seed = seed_of(&problem);
        assert_eq!(
            seed[0], 7.25,
            "an existing current value must still win over the derived box"
        );
    }

    /// (d) An explicit `AutoParam.bounds` midpoint still wins over the derived
    /// box — the derived arm is inserted BELOW it in the fall-through chain.
    #[test]
    fn extract_initial_point_explicit_bounds_still_win() {
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Seed", "q");
        let mut param = real_auto_param(q.clone());
        param.bounds = Some((10.0, 20.0));
        let problem = seed_problem(
            vec![param],
            vec![
                cmp_ref_lit(BinOp::Ge, &q, 1.0),
                cmp_ref_lit(BinOp::Le, &q, 100.0),
            ],
            ValueMap::new(),
        );
        let seed = seed_of(&problem);
        assert_eq!(
            seed[0], 15.0,
            "an explicit bounds midpoint must still win over the derived box"
        );
    }

    /// (e) No usable constraint → the fixed `0.01` fallback, verbatim as today.
    /// Covers an empty constraint list, an `Eq`-only list, and a multi-auto shape
    /// that no rule recognises.
    #[test]
    fn extract_initial_point_no_usable_constraint_keeps_fixed_default() {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};

        let q = reify_core::ValueCellId::new("Seed", "q");
        let p = reify_core::ValueCellId::new("Seed", "p");

        // Empty constraint list.
        let empty = seed_problem(vec![real_auto_param(q.clone())], vec![], ValueMap::new());
        assert_eq!(
            seed_of(&empty)[0],
            0.01,
            "an unconstrained auto must still seed at exactly 0.01"
        );

        // Eq only — not an inequality, contributes no bound.
        let eq_only = seed_problem(
            vec![real_auto_param(q.clone())],
            vec![cmp_ref_lit(BinOp::Eq, &q, 3.0)],
            ValueMap::new(),
        );
        assert_eq!(
            seed_of(&eq_only)[0],
            0.01,
            "an Eq-only constraint set must still seed at exactly 0.01"
        );

        // Multi-auto shape (`q + p >= 10`) — no recognised linear-in-one-auto form.
        let sum = CompiledExpr::binop(
            BinOp::Add,
            real_ref(&q),
            real_ref(&p),
            Type::dimensionless_scalar(),
        );
        let multi = seed_problem(
            vec![real_auto_param(q.clone()), real_auto_param(p.clone())],
            vec![CompiledExpr::binop(
                BinOp::Ge,
                sum,
                real_lit(10.0),
                Type::Bool,
            )],
            ValueMap::new(),
        );
        let seed = seed_of(&multi);
        assert_eq!(
            seed,
            vec![0.01, 0.01],
            "a multi-auto shape must contribute no bound; both autos seed at 0.01"
        );
    }

    /// `t * 2 < 30mm` with `t` a Length auto, the Mul literal on the RIGHT as
    /// the `.ri` compiles it.
    fn length_times_two_lt(t: &reify_core::ValueCellId, si_metres: f64) -> reify_ir::CompiledExpr {
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr};
        let doubled = CompiledExpr::binop(
            BinOp::Mul,
            CompiledExpr::value_ref(t.clone(), Type::length()),
            real_lit(2.0),
            Type::length(),
        );
        let limit = reify_ir::CompiledExpr::literal(
            reify_ir::Value::Scalar {
                si_value: si_metres,
                dimension: reify_core::DimensionVector::LENGTH,
            },
            Type::length(),
        );
        CompiledExpr::binop(BinOp::Lt, doubled, limit, Type::Bool)
    }

    /// The #5715 seed, executable (`examples/cost_robustness_tradeoff.ri`).
    /// HC4 reads `t * 2 < 30mm` as `t < 15mm`, so the derived box is
    /// [1mm, 15mm] and the seed its midpoint, 8mm — with or without the
    /// example's redundant `t < 25mm`, which is therefore no longer
    /// load-bearing for the seed.
    #[test]
    fn extract_initial_point_seeds_scaled_mul_bound_for_5715_shape() {
        use reify_ir::BinOp;
        let t = reify_core::ValueCellId::new("Seed", "thickness");
        let strict_t = reify_ir::AutoParam {
            free: false,
            ..length_auto(t.clone())
        };
        let with_crutch = vec![
            length_cmp(BinOp::Gt, &t, 0.001),
            length_cmp(BinOp::Lt, &t, 0.025),
            length_times_two_lt(&t, 0.030),
        ];
        let without_crutch = vec![
            length_cmp(BinOp::Gt, &t, 0.001),
            length_times_two_lt(&t, 0.030),
        ];
        for (label, exprs) in [
            ("with `t < 25mm`", with_crutch),
            ("without it", without_crutch),
        ] {
            let problem = seed_problem(vec![strict_t.clone()], exprs, ValueMap::new());
            let seed = seed_of(&problem)[0];
            assert!(
                (seed - 0.008).abs() < 1e-15,
                "{label}: expected the midpoint of the derived [1mm, 15mm] box, 0.008 m, \
                 got {seed} m. 0.013 would be the pre-#6655 [1mm, 25mm] midpoint (the \
                 coefficient row unread), 0.01 the fixed fallback, 0.0011 the one-sided \
                 nudge from 1mm"
            );
        }
    }

    /// The derivation reads ORDER relations only. An `==` pin contracts to a
    /// point, and a point box would make `compose_interval` discard the
    /// sibling inequality bound wholesale; so `w >= 8mm ∧ w == 25mm` keeps the
    /// one-sided seed nudged in from 8mm.
    #[test]
    fn extract_initial_point_eq_pin_does_not_discard_the_inequality_box() {
        use reify_ir::BinOp;
        let w = reify_core::ValueCellId::new("Seed", "w");
        let problem = seed_problem(
            vec![length_auto(w.clone())],
            vec![
                length_cmp(BinOp::Ge, &w, 0.008),
                length_cmp(BinOp::Eq, &w, 0.025),
            ],
            ValueMap::new(),
        );
        let seed = seed_of(&problem)[0];
        let expected = 0.008 + (super::SEED_NUDGE_REL * 0.008).max(super::SEED_NUDGE_ABS);
        assert!(
            (seed - expected).abs() < 1e-15,
            "expected the one-sided seed nudged in from 8mm ({expected} m), got {seed} m; \
             0.01 means the Eq pin's point box discarded the inequality bound"
        );
    }

    /// (f) The one-sided nudge is clamped inside the composed box, so it can never
    /// cross the opposing default bound.
    #[test]
    fn extract_initial_point_one_sided_nudge_clamped_into_box() {
        use reify_ir::BinOp;

        // High side: `x >= 9.5 m` with default Length hi = 10.0 m.
        // nudge = 0.1 × 9.5 = 0.95 → 10.45 m, past the box top.
        let x = reify_core::ValueCellId::new("Seed", "x");
        let high = seed_problem(
            vec![length_auto(x.clone())],
            vec![length_cmp(BinOp::Ge, &x, 9.5)],
            ValueMap::new(),
        );
        let (box_lo, box_hi) = (9.5_f64, 10.0_f64);
        let seed = seed_of(&high)[0];
        assert!(
            (box_lo..=box_hi).contains(&seed),
            "the nudged seed must be clamped inside [{box_lo}, {box_hi}], got {seed}"
        );

        // Low side: `q <= -950000` with default dimensionless lo = -1e6.
        // nudge = 0.1 × 950000 = 95000 → -1045000, past the box bottom.
        let q = reify_core::ValueCellId::new("Seed", "q");
        let low = seed_problem(
            vec![real_auto_param(q.clone())],
            vec![cmp_ref_lit(BinOp::Le, &q, -950_000.0)],
            ValueMap::new(),
        );
        let seed = seed_of(&low)[0];
        assert!(
            (-1e6..=-950_000.0).contains(&seed),
            "the nudged seed must be clamped inside [-1e6, -950000], got {seed}"
        );
    }

    // ---- derive_domains: the single producer of the domain table (#9267) ----

    /// An Int auto in the engine-builder shape: no explicit box, strict.
    fn engine_int_auto(id: reify_core::ValueCellId) -> reify_ir::AutoParam {
        reify_ir::AutoParam {
            id,
            param_type: reify_core::Type::Int,
            bounds: None,
            free: false,
        }
    }

    /// `<id> OP <v>` as an Int comparison.
    fn int_cmp(
        op: reify_ir::BinOp,
        id: &reify_core::ValueCellId,
        v: i64,
    ) -> reify_ir::CompiledExpr {
        use reify_core::Type;
        use reify_ir::{CompiledExpr, Value};
        CompiledExpr::binop(
            op,
            CompiledExpr::value_ref(id.clone(), Type::Int),
            CompiledExpr::literal(Value::Int(v), Type::Int),
            Type::Bool,
        )
    }

    #[test]
    fn derive_domains_reads_an_int_auto_bounded_only_by_constraints() {
        use crate::domain::Integrality;
        use reify_ir::BinOp;
        let n = reify_core::ValueCellId::new("Derive", "n");
        let problem = seed_problem(
            vec![engine_int_auto(n.clone())],
            vec![int_cmp(BinOp::Ge, &n, 2), int_cmp(BinOp::Le, &n, 6)],
            ValueMap::new(),
        );
        let table = super::derive_domains(&problem, None).expect("2 <= n <= 6 is satisfiable");
        let domain = table.get(0).expect("one entry per auto");
        assert_eq!(domain.lo(), Some(&closed(2.0, 0)));
        assert_eq!(domain.hi(), Some(&closed(6.0, 1)));
        assert_eq!(domain.integrality(), Integrality::Integer);
        assert_eq!(domain.int_range(), Ok((2, 6)));
    }

    /// The #6655 contraction proof, now the producer's first phase.
    #[test]
    fn derive_domains_refutes_a_contradictory_pair() {
        use reify_core::DiagnosticCode;
        use reify_ir::{BinOp, SolveResult};
        let x = reify_core::ValueCellId::new("Derive", "x");
        let problem = seed_problem(
            vec![length_auto(x.clone())],
            vec![
                length_cmp(BinOp::Ge, &x, 0.005),
                length_cmp(BinOp::Le, &x, 0.003),
            ],
            ValueMap::new(),
        );
        let refuted = super::derive_domains(&problem, None)
            .expect_err("x >= 5mm ∧ x <= 3mm holds at no point");
        let SolveResult::Infeasible { diagnostics } = refuted.into_solve_result() else {
            panic!("a refutation is reported as Infeasible");
        };
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == Some(DiagnosticCode::ConstraintRefuted)),
            "{diagnostics:?}"
        );
    }

    /// The blind spots come out of the same walk as the sides: an auto a leaf
    /// MENTIONS but bounds on neither side. `==` reads as no order relation; a
    /// coupled leaf bounds neither of its autos on its own; `Or` compiles to no
    /// relation; a dispatch-backed call is opaque to HC4.
    #[test]
    fn derive_domains_marks_the_autos_a_leaf_mentions_but_cannot_bound() {
        use std::collections::HashSet;
        use std::sync::atomic::AtomicUsize;

        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let x = reify_core::ValueCellId::new("Derive", "x");
        let y = reify_core::ValueCellId::new("Derive", "y");
        let blind_spots = |problem: &ResolutionProblem| -> HashSet<usize> {
            super::derive_domains(problem, None)
                .expect("not refuted")
                .blind_spots()
                .clone()
        };

        let pinned = seed_problem(
            vec![length_auto(x.clone())],
            vec![length_cmp(BinOp::Eq, &x, 0.010)],
            ValueMap::new(),
        );
        assert_eq!(blind_spots(&pinned), HashSet::from([0]), "x == 10mm");

        let five_mm = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let y_below_five_minus_x = CompiledExpr::binop(
            BinOp::Lt,
            CompiledExpr::value_ref(y.clone(), Type::length()),
            CompiledExpr::binop(
                BinOp::Sub,
                five_mm,
                CompiledExpr::value_ref(x.clone(), Type::length()),
                Type::length(),
            ),
            Type::Bool,
        );
        let coupled = seed_problem(
            vec![length_auto(x.clone()), length_auto(y.clone())],
            vec![CompiledExpr::binop(
                BinOp::And,
                length_cmp(BinOp::Gt, &x, 0.001),
                y_below_five_minus_x,
                Type::Bool,
            )],
            ValueMap::new(),
        );
        assert_eq!(
            blind_spots(&coupled),
            HashSet::from([0, 1]),
            "`y < 5mm - x` mentions both autos and bounds neither on its own, so \
             both abstain — x's readable `x > 1mm` sibling does not launder it"
        );
        let coupled_x = super::derive_domains(&coupled, None).expect("not refuted");
        assert_eq!(
            coupled_x.get(0).and_then(crate::domain::ParamDomain::lo),
            Some(&open(0.001, 0)),
            "the readable conjunct still bounds x"
        );

        let disjunction = seed_problem(
            vec![real_auto_param(x.clone())],
            vec![CompiledExpr::binop(
                BinOp::Or,
                cmp_ref_lit(BinOp::Ge, &x, 1.0),
                cmp_ref_lit(BinOp::Le, &x, 4.0),
                Type::Bool,
            )],
            ValueMap::new(),
        );
        assert_eq!(blind_spots(&disjunction), HashSet::from([0]), "`Or`");

        let (_t, fea) = fea_binding_problem();
        let mock = CountingDispatch {
            calls: AtomicUsize::new(0),
            k: 1.0,
        };
        assert_eq!(
            super::derive_domains(&fea, Some(&mock))
                .expect("not refuted")
                .blind_spots(),
            &HashSet::from([0]),
            "`stress(t) < LIMIT` is opaque even with a dispatch attached"
        );
    }

    /// The endpoint variant records strictness: a strict leaf an `Open` side,
    /// a non-strict one `Closed`, and a side an operator's DOMAIN sets
    /// (`sqrt(q) < 3` ⇒ q >= 0) `Closed`.
    #[test]
    fn derive_domains_records_strictness_in_the_endpoint_variant() {
        use reify_core::Type;
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");
        let problem = seed_problem(
            vec![real_auto_param(q.clone())],
            vec![
                cmp_ref_lit(BinOp::Gt, &q, 1.0),
                cmp_ref_lit(BinOp::Le, &q, 100.0),
            ],
            ValueMap::new(),
        );
        let table = super::derive_domains(&problem, None).expect("not refuted");
        let domain = table.get(0).expect("one entry per auto");
        assert_eq!(domain.lo(), Some(&open(1.0, 0)));
        assert_eq!(domain.hi(), Some(&closed(100.0, 1)));

        let root =
            reify_test_support::std_call("sqrt", vec![real_ref(&q)], Type::dimensionless_scalar());
        let rooted = seed_problem(
            vec![real_auto_param(q.clone())],
            vec![reify_ir::CompiledExpr::binop(
                BinOp::Lt,
                root,
                real_lit(3.0),
                Type::Bool,
            )],
            ValueMap::new(),
        );
        let table = super::derive_domains(&rooted, None).expect("not refuted");
        let domain = table.get(0).expect("one entry per auto");
        assert_eq!(
            (domain.lo(), domain.hi()),
            (Some(&closed(0.0, 0)), Some(&open(9.0, 0))),
            "`sqrt(q) < 3` ⇒ 0 <= q < 9: the domain edge holds, 9 does not"
        );
    }
}
