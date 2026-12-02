#[cfg(test)]
mod tests {
    use reify_ir::{ResolutionProblem, TAG_CONDITIONAL, ValueMap};

    use crate::test_support::{
        CountingDispatch, as_constraints, cmp_ref_lit, fea_binding_problem, real_auto_param,
        real_lit, real_ref, trial_model,
    };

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
    // therefore build `DerivedInterval` values directly rather than routing
    // through `derive_param_intervals`.

    /// A strict (`free: false`) auto param named `Part::<name>` with the
    /// PRODUCTION `bounds: None` shape (solver.rs records that no `.ri` surface
    /// ever sets `AutoParam.bounds`).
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

        use super::{DerivedInterval, default_bounded_strict_autos};

        let params = vec![bracketed_test_param("t", false)];
        // `1mm < t < 4mm` — both sides supplied by the user's constraints.
        let mut iv = DerivedInterval::default();
        iv.push_lo(0.001, true);
        iv.push_hi(0.004, true);

        assert!(
            default_bounded_strict_autos(&params, &[iv], &HashSet::new()).is_empty(),
            "a strict auto bracketed on BOTH sides is constraint-determined, so there \
             is no default-bounds evidence to report"
        );
    }

    #[test]
    fn default_bounded_strict_autos_missing_hi_reports_the_upper_default() {
        use std::collections::HashSet;

        use super::{DerivedInterval, default_bounded_strict_autos};

        let params = vec![bracketed_test_param("t", false)];
        // The one-sided `t > 1mm` shape (tests/prd-gate/fixtures/
        // cost_robustness_tradeoff_form.ri): the upper side would come from
        // `default_bounds_for(Length)`, not from the model.
        let mut iv = DerivedInterval::default();
        iv.push_lo(0.001, true);

        let evidence = default_bounded_strict_autos(&params, &[iv], &HashSet::new());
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

        use super::{DerivedInterval, default_bounded_strict_autos};

        let params = vec![bracketed_test_param("t", false)];
        let mut iv = DerivedInterval::default();
        iv.push_hi(0.004, true);

        let evidence = default_bounded_strict_autos(&params, &[iv], &HashSet::new());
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

        use super::{DerivedInterval, default_bounded_strict_autos};

        let params = vec![bracketed_test_param("t", false)];

        let evidence = default_bounded_strict_autos(
            &params,
            &[DerivedInterval::default()],
            &HashSet::new(),
        );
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

        use super::{DerivedInterval, default_bounded_strict_autos};

        let params = vec![bracketed_test_param("t", false)];
        let evidence =
            default_bounded_strict_autos(&params, &[DerivedInterval::default()], &HashSet::new());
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

        use super::{DerivedInterval, default_bounded_strict_autos};

        // A bracketed STRICT param alongside an entirely unbracketed FREE one.
        let params = vec![
            bracketed_test_param("t", false),
            bracketed_test_param("u", true),
        ];
        let mut bracketed = DerivedInterval::default();
        bracketed.push_lo(0.001, true);
        bracketed.push_hi(0.004, true);

        assert!(
            default_bounded_strict_autos(
                &params,
                &[bracketed, DerivedInterval::default()],
                &HashSet::new()
            )
            .is_empty(),
            "free params carry no §11.6 obligation (finalise_uniqueness only calls \
             verify_uniqueness when at least one param is strict), so an unbracketed free \
             param must not appear in the evidence"
        );
    }

    #[test]
    fn default_bounded_strict_autos_no_strict_params_is_vacuously_empty() {
        use std::collections::HashSet;

        use super::{DerivedInterval, default_bounded_strict_autos};

        let params = vec![
            bracketed_test_param("t", true),
            bracketed_test_param("u", true),
        ];

        assert!(
            default_bounded_strict_autos(
                &params,
                &[DerivedInterval::default(), DerivedInterval::default()],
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

        use super::{DerivedInterval, default_bounded_strict_autos};

        // Two params, ONE interval — a length mismatch is a bug in the caller.
        let params = vec![
            bracketed_test_param("t", false),
            bracketed_test_param("u", false),
        ];
        let mut iv = DerivedInterval::default();
        iv.push_lo(0.001, true);
        iv.push_hi(0.004, true);

        let evidence = default_bounded_strict_autos(&params, &[iv], &HashSet::new());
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

        use super::{DerivedInterval, default_bounded_strict_autos};

        // Two params, ONE interval: index 1 has no entry at all.
        let params = vec![
            bracketed_test_param("t", false),
            bracketed_test_param("u", false),
        ];
        let mut iv = DerivedInterval::default();
        iv.push_lo(0.001, true);
        iv.push_hi(0.004, true);

        assert!(
            default_bounded_strict_autos(&params, &[iv], &HashSet::from([1])).is_empty(),
            "abstention must outrank a missing `intervals` entry — the `underivable` \
             filter runs before the `intervals.get(i)` lookup"
        );
        assert_eq!(
            default_bounded_strict_autos(&params, &[iv], &HashSet::new()).len(),
            1,
            "without that abstention the SAME missing entry must be REPORTED \
             (the loud-not-silent half)"
        );
    }

    #[test]
    fn default_bounded_strict_autos_strict_bounds_still_count() {
        use std::collections::HashSet;

        use super::{DerivedInterval, default_bounded_strict_autos};

        let params = vec![bracketed_test_param("t", false)];
        // BOTH sides strict (`>` / `<`) — mirroring `derived_seed_box`'s
        // `StrictBound::Kept`. The question this function answers is "did
        // the USER's constraints supply this side", NOT "is it a legal clamp
        // target", so bound strictness is irrelevant.
        let strict_both = DerivedInterval {
            lo: Some((0.001, true)),
            hi: Some((0.004, true)),
        };
        // …and the non-strict (`>=` / `<=`) pair must agree.
        let non_strict_both = DerivedInterval {
            lo: Some((0.001, false)),
            hi: Some((0.004, false)),
        };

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

        use super::{DerivedInterval, default_bounded_strict_autos};

        let params = vec![bracketed_test_param("t", false)];
        // Lower side readable (`t > 1mm`); upper side opaque.
        let mut iv = DerivedInterval::default();
        iv.push_lo(0.001, true);

        assert!(
            default_bounded_strict_autos(&params, &[iv], &HashSet::from([0])).is_empty(),
            "a missing side traceable to a constraint the derivation could not READ must \
             abstain, not report non-determinedness"
        );
        assert_eq!(
            default_bounded_strict_autos(&params, &[iv], &HashSet::new()).len(),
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

        use super::{DerivedInterval, default_bounded_strict_autos};

        let params = vec![
            bracketed_test_param("t", false),
            bracketed_test_param("u", false),
        ];
        let mut one_sided = DerivedInterval::default();
        one_sided.push_lo(0.001, true);

        let evidence =
            default_bounded_strict_autos(&params, &[one_sided, one_sided], &HashSet::from([0]));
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
    /// than hand-built `DerivedInterval`s: what changed is which intervals and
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
    /// BEFORE, the bogus bound populated `lo`, so `collect_underivable_in_leaf`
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
    /// same `intervals` through `seed_box_from_intervals` to build its
    /// PERTURBATION ANCHORS, and a widened box there re-anchors the confirming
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
            (intervals[0].lo, intervals[0].hi),
            (None, None),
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
    fn derive_one(
        id: &reify_core::ValueCellId,
        exprs: Vec<reify_ir::CompiledExpr>,
    ) -> super::DerivedInterval {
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
    ) -> Vec<super::DerivedInterval> {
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
            ivs[0].lo, None,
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
            ivs[0].lo, None,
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
            ivs[0].lo,
            Some((310.0, false)),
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
            ivs[0].lo,
            Some((3.0, false)),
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
            ivs[0].lo, None,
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
            iv.lo,
            Some((1.0, false)),
            "`q >= 1.0` must derive a non-strict lower bound of 1.0"
        );
        assert_eq!(
            iv.hi,
            Some((100.0, false)),
            "`q <= 100.0` must derive a non-strict upper bound of 100.0"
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
            iv.lo,
            Some((1.0, false)),
            "`1.0 <= q` must derive a non-strict lower bound of 1.0"
        );
        assert_eq!(
            iv.hi,
            Some((100.0, false)),
            "`100.0 >= q` must derive a non-strict upper bound of 100.0"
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
            .lo
            .expect("`q - 1.0 >= 0.02` must derive a lower bound");
        assert!(
            (lo.0 - 1.02).abs() < 1e-12,
            "`q - 1.0 >= 0.02` must derive lo = 1.02, got {}",
            lo.0
        );
        assert!(!lo.1, "a `Ge`-sourced bound must be non-strict");
        assert_eq!(lower.hi, None, "no upper bound in this constraint set");

        let upper = derive_one(
            &q,
            vec![cmp_sub_lit(BinOp::Ge, real_lit(100.0), real_ref(&q), 2.0)],
        );
        let hi = upper
            .hi
            .expect("`100.0 - q >= 2.0` must derive an upper bound");
        assert!(
            (hi.0 - 98.0).abs() < 1e-12,
            "`100.0 - q >= 2.0` must derive hi = 98.0, got {}",
            hi.0
        );
        assert!(!hi.1, "a `Ge`-sourced bound must be non-strict");
        assert_eq!(upper.lo, None, "no lower bound in this constraint set");
    }

    /// (c) A strict `q > 1.0` derives lo = 1.0 flagged strict, and each
    /// [`crate::domain::StrictBound`] consumer composes it differently: the general clamp
    /// DROPS it (a clamp target must never be a value at which the strict
    /// comparison is violated), a seed KEEPS it (a seed has no such obligation),
    /// and the γ clamp steps one representable value INSIDE it (the closest value
    /// the exact comparison accepts). The mirrored `q < 5.0` pins the high side.
    #[test]
    fn resolve_bounds_strict_side_policy_per_consumer() {
        use crate::domain::StrictBound;
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");
        let params = vec![real_auto_param(q.clone())];
        let values = ValueMap::new();
        let (default_lo, default_hi) = crate::domain::effective_bounds(&params[0]);

        let lower = as_constraints(vec![cmp_ref_lit(BinOp::Gt, &q, 1.0)]);
        let intervals = super::derive_param_intervals(&params, &lower, &[], &values, &[], None);
        assert_eq!(
            intervals[0].lo,
            Some((1.0, true)),
            "`q > 1.0` must derive lo = 1.0 flagged STRICT"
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
                super::resolve_bounds(&params, &intervals, policy)[0],
                expected,
                "{policy:?} {why}"
            );
        }

        let upper = as_constraints(vec![cmp_ref_lit(BinOp::Lt, &q, 5.0)]);
        let intervals = super::derive_param_intervals(&params, &upper, &[], &values, &[], None);
        assert_eq!(
            intervals[0].hi,
            Some((5.0, true)),
            "`q < 5.0` must derive hi = 5.0 flagged STRICT"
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
                super::resolve_bounds(&params, &intervals, policy)[0],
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
            iv.lo,
            Some((7.5, false)),
            "the tightest (largest) lower bound must win"
        );
        assert_eq!(
            iv.hi,
            Some((42.0, false)),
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
            for (order, exprs) in [
                ("strict first", vec![strict(), non_strict()]),
                ("non-strict first", vec![non_strict(), strict()]),
            ] {
                let iv = derive_one(&q, exprs);
                let side = if strict_op == BinOp::Gt { iv.lo } else { iv.hi };
                assert_eq!(
                    side,
                    Some((1.0, true)),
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
            super::DerivedInterval::default(),
            "none of the skipped shapes may contribute a bound for q"
        );
        assert_eq!(
            intervals[1],
            super::DerivedInterval::default(),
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
        assert_eq!(scaled.lo, Some((1.5, true)), "`2*q > 3` ⇒ q > 1.5");
        assert_eq!(scaled.hi, None);

        let squared = derive_one(
            &q,
            vec![cmp(
                BinOp::Le,
                arith(BinOp::Mul, real_ref(&q), real_ref(&q)),
                4.0,
            )],
        );
        assert_eq!(
            (squared.lo, squared.hi),
            (Some((-2.0, false)), Some((2.0, false))),
            "`q*q <= 4` ⇒ -2 <= q <= 2"
        );

        let root = reify_test_support::std_call("sqrt", vec![real_ref(&q)], real());
        let rooted = derive_one(&q, vec![cmp(BinOp::Le, root, 3.0)]);
        assert_eq!(
            (rooted.lo, rooted.hi),
            (Some((0.0, false)), Some((9.0, false))),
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
        assert_eq!(halved.lo, Some((2.0, false)), "`q / 2 >= 1` ⇒ q >= 2");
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
            (below.lo, below.hi),
            (Some((0.0, false)), Some((9.0, true))),
            "`sqrt(q) < 3` ⇒ 0 <= q < 9: sqrt(0) < 3 holds, sqrt(9) < 3 does not"
        );

        let above = derive_one(&q, vec![cmp(BinOp::Gt, root(), 0.0)]);
        assert_eq!(
            above.lo,
            Some((0.0, true)),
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
            ivs[0].lo,
            Some((0.0, true)),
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
            iv.lo,
            Some((1.0, false)),
            "And recursion must collect the lower bound from the left branch"
        );
        assert_eq!(
            iv.hi,
            Some((100.0, false)),
            "And recursion must collect the upper bound from the right branch"
        );
    }

    /// (g) `resolve_bounds` composition: a derived side replaces the default
    /// side, an absent side keeps the default.
    #[test]
    fn resolve_bounds_composes_per_side_with_defaults() {
        use reify_ir::BinOp;
        let q = reify_core::ValueCellId::new("Derive", "q");
        let params = vec![real_auto_param(q.clone())];
        let (default_lo, default_hi) = crate::domain::effective_bounds(&params[0]);
        let values = ValueMap::new();

        // Lower only.
        let lower_only = as_constraints(vec![cmp_ref_lit(BinOp::Ge, &q, 1.0)]);
        let iv = super::derive_param_intervals(&params, &lower_only, &[], &values, &[], None);
        assert_eq!(
            super::resolve_bounds(&params, &iv, crate::domain::StrictBound::Dropped)[0],
            (1.0, default_hi),
            "a derived low side replaces the default low; the absent high side keeps the default"
        );

        // Upper only.
        let upper_only = as_constraints(vec![cmp_ref_lit(BinOp::Le, &q, 100.0)]);
        let iv = super::derive_param_intervals(&params, &upper_only, &[], &values, &[], None);
        assert_eq!(
            super::resolve_bounds(&params, &iv, crate::domain::StrictBound::Dropped)[0],
            (default_lo, 100.0),
            "a derived high side replaces the default high; the absent low side keeps the default"
        );

        // Neither.
        let iv = super::derive_param_intervals(&params, &[], &[], &values, &[], None);
        assert_eq!(
            super::resolve_bounds(&params, &iv, crate::domain::StrictBound::Dropped)[0],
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
    fn resolve_bounds_empty_box_falls_back_wholesale() {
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
            super::resolve_bounds(&params, &iv, crate::domain::StrictBound::Dropped)[0],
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
            super::resolve_bounds(&params, &iv, crate::domain::StrictBound::Dropped)[0],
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
            super::resolve_bounds(&params, &iv, crate::domain::StrictBound::Kept)[0],
            (1.0, 1.0_f64.next_up()),
            "the raw one-ULP-wide box is non-empty, so Kept must use it as-is"
        );
        assert_eq!(
            super::resolve_bounds(&params, &iv, crate::domain::StrictBound::SteppedInside)[0],
            (default_lo, default_hi),
            "a box that inverts only after SteppedInside must fall back to the default bounds WHOLESALE"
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
            super::extract_initial_point(&problem, None)[0],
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
        let seed = super::extract_initial_point(&problem, None);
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
        let seed = super::extract_initial_point(&problem, None);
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
        let seed = super::extract_initial_point(&problem, None);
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
        let seed = super::extract_initial_point(&problem, None);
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
            super::extract_initial_point(&empty, None)[0],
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
            super::extract_initial_point(&eq_only, None)[0],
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
        let seed = super::extract_initial_point(&multi, None);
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
            let seed = super::extract_initial_point(&problem, None)[0];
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
        let seed = super::extract_initial_point(&problem, None)[0];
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
        let seed = super::extract_initial_point(&high, None)[0];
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
        let seed = super::extract_initial_point(&low, None)[0];
        assert!(
            (-1e6..=-950_000.0).contains(&seed),
            "the nudged seed must be clamped inside [-1e6, -950000], got {seed}"
        );
    }
}
