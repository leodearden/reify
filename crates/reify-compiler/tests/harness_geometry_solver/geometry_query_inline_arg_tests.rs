//! Compile-structural + oracle-parity pins for the inline geometry-query-argument
//! hoist (task 5345). A whole-handle geometry query (`volume`/`area`/`centroid`/
//! `bounding_box`) whose arg[0] is an INLINE geometry call — e.g.
//! `let v = volume(torus(20mm,5mm))` with no intermediate geometry `let` — must be
//! desugared at compile time into a synthetic geometry `let __geoq_<N>` so the
//! query routes through the identical realized-handle dispatch path as the
//! hand-written let-bound form. This mirrors task 5009's
//! `compile_linear_pattern_2d_nested_target_hoists_into_preceding_op` structural
//! pin (in `compile_api_tests.rs`), applied to a whole-handle query value cell.
//!
//! LAYOUT (C1, PRD `docs/prds/merge-gate-compile-cost.md` §5): this file is a
//! `#[path]`-declared module of the `harness_geometry_solver` compile unit, not
//! a standalone `tests/*.rs` binary — the sanctioned remedy for a NEW test in
//! one of the 5 consolidatable crates. Growing
//! `tests/infra/harness-layout-baseline.manifest` is superseded (esc-5056-11).
//!
//! The e2e numeric acceptance (real-OCCT Volume/Area/Centroid dispatch) lives in
//! `crates/reify-eval/tests/harness_geometry/geometry_query_kernel_dispatch.rs`;
//! this file pins the compile-time IR shape (hoisted `Primitive` op + rewritten
//! value-cell arg) and the oracle name-set, neither of which needs a kernel.

use reify_compiler::{
    CompiledGeometryOp, GEOMETRY_QUERY_NAMES, PrimitiveKind, WHOLE_HANDLE_GEOMETRY_QUERY_NAMES,
    compile,
};
use reify_core::{ConstraintNodeId, Diagnostic, DiagnosticCode, Severity, ValueCellId};
use reify_ir::CompiledExprKind;

/// `let v = volume(torus(20mm,5mm))` — the inline whole-handle-query form. The
/// hoist must (1) lift the inline `torus(...)` into its own synthetic geometry
/// realization whose op is a `Primitive(Torus)`, and (2) rewrite the `v` value
/// cell's `default_expr` to `volume(<ValueRef to the synthetic cell>)` — NOT a
/// nested `torus(...)` `FunctionCall`, which is exactly what left the inline cell
/// as `Value::Undef` on base (eval's `resolve_geometry_handle_arg` cannot map an
/// inline `FunctionCall` arg to a `named_steps` handle).
#[test]
fn compile_inline_volume_torus_hoists_into_realization() {
    let source = r#"structure def S {
    let v = volume(torus(20mm, 5mm))
}"#;
    let parsed = reify_syntax::parse(source, reify_core::ModulePath::single("test_geoq_inline"));
    assert!(
        parsed.errors.is_empty(),
        "parse errors: {:?}",
        parsed.errors
    );
    let compiled = compile(&parsed);

    // The fixture must compile with no error-severity diagnostics.
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "expected no error-severity diagnostics, got: {:?}",
        errors
    );

    let template = &compiled.templates[0];

    // (1) The inline `torus(...)` hoisted into its own geometry realization. A
    // bare inline query arg yields exactly ONE realization (the synthetic
    // `__geoq_0` torus); `v` is a value cell, not a realization. Asserting
    // exactly 1 also catches a double-realization regression.
    assert_eq!(
        template.realizations.len(),
        1,
        "expected exactly 1 hoisted realization for the inline torus, got {}: {:?}",
        template.realizations.len(),
        template.realizations
    );
    let ops = &template.realizations[0].operations;
    assert!(
        ops.iter().any(|op| matches!(
            op,
            CompiledGeometryOp::Primitive {
                kind: PrimitiveKind::Torus,
                ..
            }
        )),
        "expected a Primitive(Torus) op in the hoisted realization, got {:?}",
        ops
    );

    // (2) The `v` value cell's default_expr is `volume(ValueRef(..))`, NOT
    // `volume(torus(..))`. Locate the cell by id (the synthetic `__geoq_` cell is
    // a realization, never a value cell, so it does not appear here).
    let v_cell = template
        .value_cells
        .iter()
        .find(|c| c.id == ValueCellId::new("S", "v"))
        .expect("value cell S.v should exist");
    let default = v_cell
        .default_expr
        .as_ref()
        .expect("S.v should have a default_expr");
    let CompiledExprKind::FunctionCall { function, args } = &default.kind else {
        panic!(
            "S.v default_expr should be a volume() FunctionCall, got {:?}",
            default.kind
        );
    };
    assert_eq!(
        function.name, "volume",
        "S.v should call volume(), got {}",
        function.name
    );
    assert_eq!(
        args.len(),
        1,
        "volume() should have exactly 1 arg, got {}",
        args.len()
    );
    // The crux of the fix: arg[0] is a `ValueRef` to the hoisted synthetic
    // geometry let, NOT the original inline `torus(...)` `FunctionCall`.
    assert!(
        matches!(args[0].kind, CompiledExprKind::ValueRef(_)),
        "volume() arg[0] must be a ValueRef to the hoisted geometry let, not an \
         inline geometry call; got {:?}",
        args[0].kind
    );
}

/// MIXED fixture (task 5345 review round 3): a structure carrying BOTH real
/// product geometry and an inline geometry query. This is the only shape in
/// which the hoist can change pre-existing behaviour, and the shape in which it
/// regressed: minting `__geoq_0` as an ordinary product realization made it the
/// highest-indexed realization with a terminal handle, so eval's
/// `non_final_realization_indices` put the user's real `body` in the skip set
/// and exported the measurement torus instead — silent geometry loss.
///
/// The compile-side contract that prevents that: BOTH realizations exist, and
/// exactly the synthetic one is flagged `is_query_only`. Asserted in BOTH
/// declaration orders, because the eval-side failure was order-dependent (it
/// only bit when the synthetic realization sorted last).
#[test]
fn mixed_product_geometry_and_inline_query_flags_only_the_synthetic_realization() {
    for (label, source) in [
        (
            "body first",
            r#"structure def Part {
    let body = box(50mm, 50mm, 50mm)
    let v = volume(torus(20mm, 5mm))
}"#,
        ),
        (
            "query first",
            r#"structure def Part {
    let v = volume(torus(20mm, 5mm))
    let body = box(50mm, 50mm, 50mm)
}"#,
        ),
    ] {
        let parsed = reify_syntax::parse(source, reify_core::ModulePath::single("test_geoq_mixed"));
        assert!(parsed.errors.is_empty(), "{label}: parse errors");
        let compiled = compile(&parsed);
        let errors: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(errors.is_empty(), "{label}: unexpected errors: {errors:?}");

        let template = &compiled.templates[0];
        let named: Vec<(&str, bool)> = template
            .realizations
            .iter()
            .map(|r| {
                (
                    r.name.as_deref().expect("compiler always emits a name"),
                    r.is_query_only,
                )
            })
            .collect();

        // The user's real product body survives the hoist...
        assert!(
            named.contains(&("body", false)),
            "{label}: expected a non-query-only `body` realization, got {named:?}"
        );
        // ...alongside exactly one synthetic realization, flagged query-only.
        let synthetic: Vec<_> = named
            .iter()
            .filter(|(n, _)| n.starts_with("__geoq_"))
            .collect();
        assert_eq!(
            synthetic.len(),
            1,
            "{label}: expected exactly 1 synthetic realization, got {named:?}"
        );
        assert!(
            synthetic[0].1,
            "{label}: the synthetic `{}` realization MUST be is_query_only — otherwise it \
             displaces `body` as eval's final realization and the real box vanishes from \
             STEP/STL/3MF; got {named:?}",
            synthetic[0].0
        );
        assert_eq!(
            template.realizations.len(),
            2,
            "{label}: expected exactly 2 realizations, got {named:?}"
        );
    }
}

/// A user-authored member whose name collides with the synthetic `__geoq_`
/// prefix is ordinary product geometry: `is_query_only` is keyed off the
/// desugarer's exact minted-name set, never off a prefix test.
#[test]
fn user_authored_geoq_prefixed_let_is_not_query_only() {
    let source = r#"structure def Part {
    let __geoq_0 = box(50mm, 50mm, 50mm)
}"#;
    let parsed = reify_syntax::parse(source, reify_core::ModulePath::single("test_geoq_collide"));
    assert!(parsed.errors.is_empty(), "parse errors: {:?}", parsed.errors);
    let compiled = compile(&parsed);
    let template = &compiled.templates[0];
    assert_eq!(template.realizations.len(), 1);
    assert!(
        !template.realizations[0].is_query_only,
        "a user-authored `__geoq_`-prefixed let must stay product geometry"
    );
}

/// Oracle parity (task 5345): the compiler's whole-handle-query name-set is
/// EXACTLY {volume, area, centroid, bounding_box}, and every name is a member of
/// the broader `GEOMETRY_QUERY_NAMES`. This ties the compile-time hoist scope to
/// the eval `is_geometry_query_call` handle-dispatch family (which the eval-side
/// `registry_drift_tests` independently pins as a subset of `GEOMETRY_QUERY_NAMES`).
/// A drift in either direction — a query eval can resolve on a handle but the
/// compiler will not hoist, or vice versa — fails here.
#[test]
fn whole_handle_geometry_query_oracle_parity() {
    let mut got: Vec<&str> = WHOLE_HANDLE_GEOMETRY_QUERY_NAMES.to_vec();
    got.sort_unstable();
    let want = ["area", "bounding_box", "centroid", "volume"];
    assert_eq!(
        got.as_slice(),
        want.as_slice(),
        "WHOLE_HANDLE_GEOMETRY_QUERY_NAMES must be exactly the 4 whole-handle queries"
    );
    for name in WHOLE_HANDLE_GEOMETRY_QUERY_NAMES {
        assert!(
            GEOMETRY_QUERY_NAMES.contains(name),
            "whole-handle query {name:?} must also be in GEOMETRY_QUERY_NAMES"
        );
    }
}

// ---------------------------------------------------------------------------
// Binder-scope pins (task 5345 review round 2)
//
// The hoist lifts a matched query's arg[0] VERBATIM out to the STRUCTURE member
// list, so any identifier bound by an enclosing lambda param / quantifier
// variable / match `VariantBind` binder would become UNBOUND at member scope.
// `ExprKind` has exactly three binder-introducing variants (`Lambda`,
// `Quantifier`, `Match` arms), so there are exactly three negative pins below,
// plus one positive over-scoping guard proving the fix suppresses only the
// binder-scoped hoist and never the legitimate member-level one.
//
// HARNESS NOTE — the assertions are deliberately scoped to the two
// HOIST-SPECIFIC invariants ((a) zero `__geoq_` realizations, (b) zero Error
// diagnostics whose message contains "unresolved name") rather than "zero
// Error-severity diagnostics" outright. These tests compile via the bare
// `reify_syntax::parse` + `compile(&parsed)` path with NO prelude / unit
// registry, under which ANY exponent-or-compound unit literal (`1mm^3`, `1m^3`,
// `1mm^2`, even `7850kg/m^3` — a form used throughout `examples/`) emits a
// spurious `unknown unit: <u>` plus a declared-vs-initializer dimension
// mismatch, while the plain `1mm` control is clean. That is a harness artifact
// of the minimal compile entry point (`compile_with_prelude` is the
// registry-carrying entry point — see `user_defined_unit_tests.rs`), NOT a
// product defect and NOT quantifier-specific, so it must not be "fixed" here
// and must not be allowed to make these assertions flaky. The fixtures
// otherwise avoid exponent/compound unit literals where practical.
// ---------------------------------------------------------------------------

/// The Error diagnostics carrying `InlineGeometryQueryNotHoisted`: an inline
/// geometry query in a position the hoist cannot reach (task 10037).
fn not_hoisted_errors(diagnostics: &[Diagnostic]) -> Vec<&Diagnostic> {
    diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Error
                && d.code == Some(DiagnosticCode::InlineGeometryQueryNotHoisted)
        })
        .collect()
}

/// What compiling one hoist-scope fixture produced.
struct HoistProbe {
    /// Every Error-severity diagnostic message.
    errors: Vec<String>,
    /// How many Errors carry `InlineGeometryQueryNotHoisted`.
    not_hoisted: usize,
    /// The names of all `__geoq_`-prefixed realizations across all templates.
    hoisted: Vec<String>,
    /// How many Warnings contain [`UNGUARDED_REF_WARNING`]. That lint (the
    /// reference-safety block of `compile_entity`) carries no `DiagnosticCode`,
    /// so this message fragment is its only handle.
    unguarded_refs: usize,
}

/// The message fragment of the warning for an unconditional read of a cell a
/// guarded group declares.
const UNGUARDED_REF_WARNING: &str = "unguarded reference to guarded cell";

/// How many Warnings in `diagnostics` contain [`UNGUARDED_REF_WARNING`].
fn unguarded_ref_warnings(diagnostics: &[Diagnostic]) -> usize {
    diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning && d.message.contains(UNGUARDED_REF_WARNING))
        .count()
}

/// Parse + compile `source` into a [`HoistProbe`].
fn compile_probe(source: &str) -> HoistProbe {
    let parsed = reify_syntax::parse(source, reify_core::ModulePath::single("test_geoq_binder"));
    assert!(
        parsed.errors.is_empty(),
        "parse errors: {:?}",
        parsed.errors
    );
    let compiled = compile(&parsed);
    let errors: Vec<String> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.message.clone())
        .collect();
    let hoisted: Vec<String> = compiled
        .templates
        .iter()
        .flat_map(|t| t.realizations.iter())
        .filter_map(|r| r.name.clone())
        .filter(|n| n.starts_with("__geoq_"))
        .collect();
    HoistProbe {
        errors,
        not_hoisted: not_hoisted_errors(&compiled.diagnostics).len(),
        hoisted,
        unguarded_refs: unguarded_ref_warnings(&compiled.diagnostics),
    }
}

/// Assert the hoist-specific invariants: exactly `expected_hoists` `__geoq_`
/// realizations, zero `unresolved name` Error diagnostics, and exactly
/// `expected_not_hoisted` `InlineGeometryQueryNotHoisted` Errors — one per
/// inline query left in a position the hoist cannot reach. Returns the probe
/// for any further assertion.
fn assert_hoist_scope(
    what: &str,
    source: &str,
    expected_hoists: usize,
    expected_not_hoisted: usize,
) -> HoistProbe {
    let probe = compile_probe(source);
    let HoistProbe {
        errors,
        not_hoisted,
        hoisted,
        ..
    } = &probe;
    let unresolved: Vec<&String> = errors
        .iter()
        .filter(|m| m.contains("unresolved name"))
        .collect();
    assert!(
        unresolved.is_empty(),
        "{what}: hoisting out of a binder scope leaked unbound identifiers; \
         expected no \"unresolved name\" diagnostics, got {unresolved:?} \
         (all errors: {errors:?})"
    );
    assert_eq!(
        hoisted.len(),
        expected_hoists,
        "{what}: expected exactly {expected_hoists} `__geoq_` realization(s), \
         got {}: {hoisted:?}",
        hoisted.len()
    );
    assert_eq!(
        *not_hoisted, expected_not_hoisted,
        "{what}: expected exactly {expected_not_hoisted} InlineGeometryQueryNotHoisted \
         Error(s) (all errors: {errors:?})"
    );
    probe
}

/// `ExprKind::Quantifier` binder: `forall s in sizes: volume(box(s, s, s))`. The
/// quantifier variable `s` is bound only inside the predicate, so hoisting
/// `box(s, s, s)` to the member list makes `s` unbound there. The query under the
/// binder is the coded compile Error instead (task 10037).
#[test]
fn quantifier_bound_var_is_not_hoisted() {
    let source = r#"structure def G {
    param sizes: List<Length> = [1mm, 2mm]
    let gref = box(2mm, 2mm, 2mm)
    let vmax = volume(gref)
    let ok = forall s in sizes: volume(box(s, s, s)) < vmax
}"#;
    assert_hoist_scope("quantifier-bound `s`", source, 0, 1);
}

/// `ExprKind::Lambda` binder: `flat_map(sizes, |s| [volume(box(s, s, s))])`. The
/// lambda param `s` is bound only inside the lambda body. (The free-function
/// `flat_map(list, |x| [f(x)])` form is used because `map(list, |x| f(x))` does
/// not parse.)
#[test]
fn lambda_param_is_not_hoisted() {
    let source = r#"structure def L {
    param sizes: List<Length> = [1mm, 2mm]
    let vs = flat_map(sizes, |s| [volume(box(s, s, s))])
}"#;
    assert_hoist_scope("lambda-param `s`", source, 0, 1);
}

/// `MatchPattern::VariantBind` binder: a match arm's destructured field binding
/// `Circle { radius: r }` is bound only inside that arm's body.
#[test]
fn match_pattern_binder_is_not_hoisted() {
    let source = r#"enum Sh { Circle { radius: Length }, Flat }

structure def M {
    let shape = Sh.Flat
    let v = match shape {
        Circle { radius: r } => volume(cylinder(r, 1mm)),
        Flat => 0mm^3
    }
}"#;
    assert_hoist_scope("match-pattern binder `r`", source, 0, 1);
}

/// Over-scoping guard: binder opacity must suppress ONLY the binder-scoped
/// hoist. A member-level inline query in the SAME structure as a binder-scoped
/// one still hoists, so exactly one `__geoq_` realization survives here, and
/// only the binder-scoped query is the coded Error.
#[test]
fn binder_opacity_does_not_suppress_top_level_hoist() {
    let source = r#"structure def J {
    param sizes: List<Length> = [1mm, 2mm]
    let outer = volume(box(1mm, 1mm, 1mm))
    let vs = flat_map(sizes, |s| [volume(box(s, s, s))])
}"#;
    assert_hoist_scope("mixed member-level + lambda-scoped", source, 1, 1);
}

// ---------------------------------------------------------------------------
// Constraint predicates (task 10033)
//
// A whole-handle query over an inline geometry ctor inside a top-level
// `constraint` hoists exactly like one inside a `let`, so the constraint takes
// the let-bound realized-handle path. Without the hoist the query arg stays a
// `FunctionCall` eval cannot map to a handle, and the constraint is
// permanently Indeterminate. The RHS avoids `mm^3` per the HARNESS NOTE above.
// ---------------------------------------------------------------------------

/// Compile `source`, asserting it parses and compiles with no error-severity
/// diagnostic.
fn compile_clean(source: &str) -> reify_compiler::CompiledModule {
    let parsed = reify_syntax::parse(
        source,
        reify_core::ModulePath::single("test_geoq_constraint"),
    );
    assert!(
        parsed.errors.is_empty(),
        "parse errors: {:?}",
        parsed.errors
    );
    let compiled = compile(&parsed);
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    compiled
}

/// `(name, is_query_only)` of every top-level realization of `template`.
fn realization_names(template: &reify_compiler::TopologyTemplate) -> Vec<(Option<&str>, bool)> {
    template
        .realizations
        .iter()
        .map(|r| (r.name.as_deref(), r.is_query_only))
        .collect()
}

/// Whether `expr` is `<query>(<ValueRef>) <op> ..` — a whole-handle query that
/// reads a hoisted let rather than an inline geometry call.
fn is_query_of_value_ref(expr: &reify_ir::CompiledExpr, query: &str) -> bool {
    let CompiledExprKind::BinOp { left, .. } = &expr.kind else {
        return false;
    };
    let CompiledExprKind::FunctionCall { function, args } = &left.kind else {
        return false;
    };
    function.name == query
        && matches!(args.as_slice(), [arg] if matches!(arg.kind, CompiledExprKind::ValueRef(_)))
}

/// [`is_query_of_value_ref`] for `volume`.
fn is_volume_of_value_ref(expr: &reify_ir::CompiledExpr) -> bool {
    is_query_of_value_ref(expr, "volume")
}

/// The inline `box(..)` in a constraint hoists into one query-only realization,
/// the constraint's query reads it by `ValueRef`, and the synthetic let does
/// not shift source-order constraint numbering: the hoisted constraint keeps
/// index 1 between its plain neighbours 0 and 2.
#[test]
fn constraint_inline_query_arg_hoists_into_query_only_realization() {
    let compiled = compile_clean(
        r#"structure def Part2 {
    param w : Length = 10mm
    constraint w > 1mm
    constraint volume(box(w, w, w)) > w * w * w * 0.5
    constraint w < 100mm
}"#,
    );
    let template = &compiled.templates[0];
    assert_eq!(
        realization_names(template),
        [(Some("__geoq_0"), true)],
        "expected exactly the query-only synthetic realization"
    );
    assert!(
        template.realizations[0]
            .operations
            .iter()
            .any(|op| matches!(
                op,
                CompiledGeometryOp::Primitive {
                    kind: PrimitiveKind::Box,
                    ..
                }
            )),
        "expected a Primitive(Box) op, got {:?}",
        template.realizations[0].operations
    );

    let numbered: Vec<(ConstraintNodeId, bool)> = template
        .constraints
        .iter()
        .map(|c| (c.id.clone(), is_volume_of_value_ref(&c.expr)))
        .collect();
    assert_eq!(
        numbered,
        [
            (ConstraintNodeId::new("Part2", 0), false),
            (ConstraintNodeId::new("Part2", 1), true),
            (ConstraintNodeId::new("Part2", 2), false),
        ],
        "only the hoisted constraint reads `volume(<ValueRef>)`, at its source index"
    );
}

/// KNOWN-GAP characterization pin, not a design contract. A `where`-guarded
/// constraint lands in a guarded group, while the `__geoq_0` its query hoists
/// is an unguarded top-level realization, as for a guarded geometry `let`.
///
/// Known gap until #8450 lands guard-gated realization and carries the
/// constraint's guard onto `__geoq_0`, inverting this pin.
#[test]
fn known_gap_constraint_where_guard_does_not_gate_its_hoisted_realization() {
    let compiled = compile_clean(
        r#"structure def Guarded {
    param w : Length = 10mm
    param h : Length = 0mm
    constraint volume(box(w, w, h)) > w * w * h * 0.5 where h > 0mm
}"#,
    );
    let template = &compiled.templates[0];
    assert_eq!(
        realization_names(template),
        [(Some("__geoq_0"), true)],
        "known gap: the hoisted realization is currently top-level, unguarded"
    );
    assert!(
        template.constraints.is_empty(),
        "the guarded constraint must not be unconditional: {:?}",
        template.constraints
    );
    let guarded: Vec<bool> = template
        .guarded_groups
        .iter()
        .flat_map(|g| &g.constraints)
        .map(|c| is_volume_of_value_ref(&c.expr))
        .collect();
    assert_eq!(
        guarded,
        [true],
        "the guarded group holds the constraint, reading the hoisted let"
    );
}

/// Binder opacity holds inside a constraint: the quantifier-scoped `box(s, s, s)`
/// stays put (hoisting it would leak an unbound `s`), while the binder-free
/// conjunct beside it hoists. Only the binder-scoped query is the coded Error.
#[test]
fn constraint_binder_scoped_query_is_not_hoisted_but_its_sibling_is() {
    let source = r#"structure def CQ {
    param w : Length = 10mm
    param sizes: List<Length> = [1mm, 2mm]
    constraint volume(box(w, w, w)) > w * w * w * 0.5 and (forall s in sizes: volume(box(s, s, s)) > s * s * s * 0.5)
}"#;
    assert_hoist_scope("constraint with a quantifier-scoped conjunct", source, 1, 1);
}

// ---------------------------------------------------------------------------
// Guarded groups (task 10037)
//
// A constraint inside a `where <guard> { … } else { … }` block hoists like a
// top-level one. The synthetic `__geoq_<N>` lets are minted at the TOP LEVEL,
// immediately before the outermost group, because a geometry let inside a
// guarded arm emits no realization. A top-level let is unconditional, so only
// an arm query over unconditionally declared names is lifted; a query over a
// conditionally declared name is refused (section "Conditionally declared
// names are never lifted" below).
// ---------------------------------------------------------------------------

/// Constraints in a where arm, a nested where arm and an else arm, each
/// querying the unconditional `w`, all hoist, numbered in source+post order
/// from one counter, into top-level query-only realizations. No lifted let
/// reads a guarded cell, and the unguarded constraint keeps its source index.
#[test]
fn guarded_group_inline_query_args_hoist_into_top_level_query_only_realizations() {
    let compiled = compile_clean(
        r#"structure def GG {
    param w : Length = 10mm
    param on : Bool = true
    constraint w > 1mm
    where on {
        constraint volume(box(w, w, w)) > w * w * w * 0.5
        where on {
            constraint volume(box(w, w, w)) > w * w * w * 0.5
        }
    } else {
        constraint area(box(w, w, w)) > w * w
    }
}"#,
    );
    let template = &compiled.templates[0];
    assert_eq!(
        realization_names(template),
        [
            (Some("__geoq_0"), true),
            (Some("__geoq_1"), true),
            (Some("__geoq_2"), true),
        ],
        "expected three top-level query-only realizations in source+post order"
    );

    let where_arms: Vec<bool> = template
        .guarded_groups
        .iter()
        .flat_map(|g| &g.constraints)
        .map(|c| is_query_of_value_ref(&c.expr, "volume"))
        .collect();
    assert_eq!(
        where_arms,
        [true, true],
        "both where-arm constraints (outer and nested) read `volume(<ValueRef>)`"
    );
    let else_arms: Vec<bool> = template
        .guarded_groups
        .iter()
        .flat_map(|g| &g.else_constraints)
        .map(|c| is_query_of_value_ref(&c.expr, "area"))
        .collect();
    assert_eq!(
        else_arms,
        [true],
        "the else-arm constraint reads `area(<ValueRef>)`"
    );

    let unguarded: Vec<&ConstraintNodeId> = template.constraints.iter().map(|c| &c.id).collect();
    assert_eq!(
        unguarded,
        [&ConstraintNodeId::new("GG", 0)],
        "only the unguarded `w > 1mm` is unconditional, at its source index"
    );
    assert_eq!(
        unguarded_ref_warnings(&compiled.diagnostics),
        0,
        "no lifted let reads a guarded cell: {:?}",
        compiled.diagnostics
    );
}

/// KNOWN-GAP characterization pin, not a design contract, sibling to
/// `known_gap_constraint_where_guard_does_not_gate_its_hoisted_realization`.
/// A constraint inside a guarded group stays in that group, while the
/// `__geoq_0` its query hoists is a TOP-LEVEL, unguarded realization.
///
/// Known gap until #8450 lands guard-gated realization and carries the
/// group's guard onto `__geoq_0`, inverting this pin.
#[test]
fn known_gap_guarded_group_does_not_gate_its_hoisted_realization() {
    let compiled = compile_clean(
        r#"structure def GuardedBlock {
    param w : Length = 10mm
    param h : Length = 0mm
    where h > 0mm {
        constraint volume(box(w, w, h)) > w * w * h * 0.5
    }
}"#,
    );
    let template = &compiled.templates[0];
    assert_eq!(
        realization_names(template),
        [(Some("__geoq_0"), true)],
        "known gap: the hoisted realization is currently top-level, unguarded"
    );
    assert!(
        template.constraints.is_empty(),
        "the guarded constraint must not be unconditional: {:?}",
        template.constraints
    );
    let guarded: Vec<bool> = template
        .guarded_groups
        .iter()
        .flat_map(|g| &g.constraints)
        .map(|c| is_volume_of_value_ref(&c.expr))
        .collect();
    assert_eq!(
        guarded,
        [true],
        "the guarded group holds the constraint, reading the hoisted let"
    );
}

// ---------------------------------------------------------------------------
// Constraint-def instantiations (task 10037)
//
// The inline ctor lives in the def body, so it hoists per instantiation: each
// `constraint MinVol(w: <arg>)` mints its own `__geoq_<N>` from the predicate
// instantiated with its own arguments.
// ---------------------------------------------------------------------------

/// The `ValueCellId` a `<query>(<ValueRef>) <op> ..` predicate reads, if any.
fn query_value_ref(expr: &reify_ir::CompiledExpr) -> Option<&ValueCellId> {
    let CompiledExprKind::BinOp { left, .. } = &expr.kind else {
        return None;
    };
    let CompiledExprKind::FunctionCall { args, .. } = &left.kind else {
        return None;
    };
    match args.as_slice() {
        [arg] => match &arg.kind {
            CompiledExprKind::ValueRef(id) => Some(id),
            _ => None,
        },
        _ => None,
    }
}

/// The `ValueCellId`s the args of `realization`'s `Primitive(Box)` op read,
/// in arg order.
fn primitive_box_reads(realization: &reify_compiler::RealizationDecl) -> Vec<&ValueCellId> {
    realization
        .operations
        .iter()
        .filter_map(|op| match op {
            CompiledGeometryOp::Primitive {
                kind: PrimitiveKind::Box,
                args,
            } => Some(args),
            _ => None,
        })
        .flatten()
        .filter_map(|(_, arg)| match &arg.kind {
            CompiledExprKind::ValueRef(id) => Some(id),
            _ => None,
        })
        .collect()
}

/// Two instantiations of one def each hoist their own box into their own
/// query-only realization, built from their own argument and read by their
/// own predicate; labels and `arg_bindings` are unchanged.
#[test]
fn constraint_def_instantiation_inline_query_arg_hoists_per_instantiation() {
    let compiled = compile_clean(
        r#"constraint def MinVol {
    param w : Length
    volume(box(w, w, w)) > w * w * w * 0.5
}

structure def Two {
    param a : Length = 10mm
    param b : Length = 20mm
    constraint MinVol(w: a)
    constraint MinVol(w: b)
}"#,
    );
    let template = compiled
        .templates
        .iter()
        .find(|t| t.name == "Two")
        .expect("template Two");
    assert_eq!(
        realization_names(template),
        [(Some("__geoq_0"), true), (Some("__geoq_1"), true)],
        "expected one query-only realization per instantiation"
    );
    for realization in &template.realizations {
        assert!(
            realization.operations.iter().any(|op| matches!(
                op,
                CompiledGeometryOp::Primitive {
                    kind: PrimitiveKind::Box,
                    ..
                }
            )),
            "expected a Primitive(Box) op, got {:?}",
            realization.operations
        );
    }

    let labels: Vec<Option<&str>> = template
        .constraints
        .iter()
        .map(|c| c.label.as_deref())
        .collect();
    assert_eq!(labels, [Some("MinVol#0[0]"), Some("MinVol#1[0]")]);
    let reads: Vec<Option<&ValueCellId>> = template
        .constraints
        .iter()
        .map(|c| query_value_ref(&c.expr).filter(|_| is_volume_of_value_ref(&c.expr)))
        .collect();
    assert!(
        reads.iter().all(Option::is_some),
        "each instantiated predicate reads `volume(<ValueRef>)`: {:?}",
        template.constraints
    );
    assert_eq!(
        reads,
        [
            Some(&ValueCellId::new("Two", "__geoq_0")),
            Some(&ValueCellId::new("Two", "__geoq_1")),
        ],
        "each instantiation reads the synthetic cell minted for it, in order"
    );
    let box_reads: Vec<Vec<&ValueCellId>> = template
        .realizations
        .iter()
        .map(primitive_box_reads)
        .collect();
    assert_eq!(
        box_reads,
        [
            vec![&ValueCellId::new("Two", "a"); 3],
            vec![&ValueCellId::new("Two", "b"); 3],
        ],
        "`__geoq_0` is built from MinVol#0's `a` and `__geoq_1` from MinVol#1's `b`"
    );
    for constraint in &template.constraints {
        let bound: Vec<&str> = constraint
            .arg_bindings
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(bound, ["w"], "arg_bindings still record `w`");
    }
}

/// KNOWN-GAP characterization pin, sibling to the guarded-group pin: a
/// where-guarded instantiation lands in a guarded group, while the
/// `__geoq_0` its instantiated predicate hoists is a top-level, unguarded
/// realization.
///
/// Known gap until #8450 lands guard-gated realization and carries the
/// instantiation's guard onto `__geoq_0`, inverting this pin.
#[test]
fn known_gap_where_guarded_constraint_def_instantiation_does_not_gate_its_hoisted_realization() {
    let compiled = compile_clean(
        r#"constraint def MinVol {
    param w : Length
    volume(box(w, w, w)) > w * w * w * 0.5
}

structure def GuardedInst {
    param a : Length = 10mm
    constraint MinVol(w: a) where a > 0mm
}"#,
    );
    let template = compiled
        .templates
        .iter()
        .find(|t| t.name == "GuardedInst")
        .expect("template GuardedInst");
    assert_eq!(
        realization_names(template),
        [(Some("__geoq_0"), true)],
        "known gap: the hoisted realization is currently top-level, unguarded"
    );
    assert!(
        template.constraints.is_empty(),
        "the guarded instantiation must not be unconditional: {:?}",
        template.constraints
    );
    let guarded: Vec<bool> = template
        .guarded_groups
        .iter()
        .flat_map(|g| &g.constraints)
        .map(|c| is_volume_of_value_ref(&c.expr))
        .collect();
    assert_eq!(
        guarded,
        [true],
        "the guarded group holds the instantiation, reading the hoisted let"
    );
}

/// Binder opacity holds inside a def body: a quantifier-scoped query in the
/// instantiated predicate is not hoisted (its `s` would be unbound at member
/// scope), so it is the coded Error.
#[test]
fn constraint_def_binder_scoped_query_is_not_hoisted() {
    let source = r#"constraint def AllVol {
    param sizes : List<Length>
    forall s in sizes: volume(box(s, s, s)) > s * s * s * 0.5
}

structure def DefQ {
    constraint AllVol(sizes: [1mm, 2mm])
}"#;
    assert_hoist_scope("def-body quantifier-scoped query", source, 0, 1);
}

// ---------------------------------------------------------------------------
// Unreachable positions are compile errors (task 10037)
//
// An inline geometry-CONSTRUCTING whole-handle query the hoist cannot reach is
// never realized, so it could only ever evaluate Indeterminate. It is a coded
// compile Error instead (INV-SF-4). Assertions key on the code, never on the
// message text.
// ---------------------------------------------------------------------------

/// A `forall` body is binder-scoped, so even a binder-FREE inline query there
/// is not hoisted. The sink dedups the per-element diagnostics to one Error.
#[test]
fn forall_body_binder_free_inline_query_is_a_compile_error() {
    let source = r#"structure def FB {
    param w : Length = 10mm
    forall s in [1mm, 2mm]: constraint volume(box(w, w, w)) > s * s * s
}"#;
    assert_hoist_scope("forall body, binder-free arg", source, 0, 1);
}

#[test]
fn forall_body_binder_dependent_inline_query_is_a_compile_error() {
    let source = r#"structure def FD {
    forall s in [1mm, 2mm]: constraint volume(box(s, s, s)) > s * s * s * 0.5
}"#;
    assert_hoist_scope("forall body, binder-dependent arg", source, 0, 1);
}

#[test]
fn forall_constraint_def_instantiation_inline_query_is_a_compile_error() {
    let source = r#"constraint def MinVol {
    param w : Length
    volume(box(w, w, w)) > w * w * w * 0.5
}

structure def FI {
    forall s in [1mm, 2mm]: constraint MinVol(w: s)
}"#;
    assert_hoist_scope("forall constraint-def instantiation", source, 0, 1);
}

/// The structure the purpose fixtures review.
const PURPOSE_SUBJECT: &str = r#"structure def P {
    param w : Length = 10mm
    let b = box(w, w, w)
}"#;

/// A purpose body has no realization surface to hoist into, in a constraint,
/// inside a purpose `where` block, or in a purpose `let`.
#[test]
fn purpose_inline_query_is_a_compile_error() {
    for (what, body) in [
        (
            "purpose constraint",
            "constraint volume(box(subject.w, subject.w, subject.w)) > \
             subject.w * subject.w * subject.w * 0.5",
        ),
        (
            "purpose where block",
            "where subject.w > 0mm {\n        \
             constraint volume(box(subject.w, subject.w, subject.w)) > \
             subject.w * subject.w * subject.w * 0.5\n    }",
        ),
        (
            "purpose let",
            "let v = volume(box(subject.w, subject.w, subject.w))",
        ),
    ] {
        let source = format!("{PURPOSE_SUBJECT}\n\npurpose review(subject : P) {{\n    {body}\n}}");
        assert_hoist_scope(what, &source, 0, 1);
    }
}

/// Negative control (task amendment from #10368): a purpose query over a
/// subject geometry path or over an alias let constructs no geometry, so it
/// is never refused.
#[test]
fn purpose_query_over_subject_geometry_or_alias_let_compiles_clean() {
    compile_clean(&format!(
        "{PURPOSE_SUBJECT}

purpose review(subject : P) {{
    constraint volume(subject.b) > 1mm * 1mm * 1mm * 0.5
    let g = subject.b
    constraint volume(g) > 1mm * 1mm * 1mm * 0.5
}}"
    ));
}

// ---------------------------------------------------------------------------
// Conditionally declared names are never lifted (task 10037 review)
//
// A lifted `__geoq_<N>` let is unconditional. A `param`/`let` declared inside
// a guarded group (either arm, any depth), or carrying its own `where` clause,
// is a guarded cell: when its guard is false it does not exist, and an
// unconditional let reading it fails to realize. So an inline query whose
// argument reads such a name is never lifted; it is the coded compile Error,
// whose remedy is to declare those names unconditionally.
// ---------------------------------------------------------------------------

#[test]
fn where_arm_query_over_an_arm_declared_name_is_not_lifted() {
    let source = r#"structure def C1 {
    param on : Bool = true
    where on {
        param g : Length = 5mm
        constraint volume(box(g, g, g)) > g * g * g * 0.5
    }
}"#;
    assert_hoist_scope("where arm, arm-declared `g`", source, 0, 1);
}

#[test]
fn else_arm_query_over_an_arm_declared_name_is_not_lifted() {
    let source = r#"structure def C2 {
    param on : Bool = true
    where on {
        constraint on
    } else {
        param g : Length = 5mm
        constraint volume(box(g, g, g)) > g * g * g * 0.5
    }
}"#;
    assert_hoist_scope("else arm, arm-declared `g`", source, 0, 1);
}

#[test]
fn nested_arm_query_over_an_outer_arm_declared_name_is_not_lifted() {
    let source = r#"structure def C3 {
    param on : Bool = true
    where on {
        param g : Length = 5mm
        where on {
            constraint volume(box(g, g, g)) > g * g * g * 0.5
        }
    }
}"#;
    assert_hoist_scope("nested arm, outer-arm-declared `g`", source, 0, 1);
}

/// The conditional set is entity-wide: a query in one group over a name
/// another group declares is refused too.
#[test]
fn query_over_a_name_another_group_declares_is_not_lifted() {
    let source = r#"structure def C4 {
    param on : Bool = false
    param w : Length = 10mm
    where on {
        param g : Length = 5mm
    }
    where w > 1mm {
        constraint volume(box(g, g, g)) > g * g * g * 0.5
    }
}"#;
    assert_hoist_scope("cross-group `g`", source, 0, 1);
}

#[test]
fn self_path_query_over_an_arm_declared_name_is_not_lifted() {
    let source = r#"structure def C5 {
    param on : Bool = true
    where on {
        param g : Length = 5mm
        constraint volume(box(self.g, self.g, self.g)) > g * g * g * 0.5
    }
}"#;
    assert_hoist_scope("where arm, `self.g`", source, 0, 1);
}

#[test]
fn query_over_a_member_level_where_declared_name_is_not_lifted() {
    let source = r#"structure def C6 {
    param on : Bool = false
    param g : Length = 5mm where on
    constraint volume(box(g, g, g)) > g * g * g * 0.5 where on
}"#;
    assert_hoist_scope("member-level `where` on `g`", source, 0, 1);
}

/// A `sub` with its own `where` clause is a conditionally declared name too:
/// reading its member through `s.w` is never lifted.
#[test]
fn query_over_a_where_guarded_sub_is_not_lifted() {
    let source = r#"structure def Inner {
    param w : Length = 5mm
}

structure def C9 {
    param on : Bool = false
    sub s = Inner(w: 5mm) where on
    where on {
        constraint volume(box(s.w, s.w, s.w)) > 1mm^3
    }
}"#;
    assert_hoist_scope("where-guarded `sub s`", source, 0, 1);
}

#[test]
fn constraint_def_instantiation_over_a_conditionally_declared_name_is_not_lifted() {
    let source = r#"constraint def MinVol {
    param w : Length
    volume(box(w, w, w)) > w * w * w * 0.5
}

structure def C7 {
    param on : Bool = true
    param g : Length = 5mm where on
    constraint MinVol(w: g)
}"#;
    assert_hoist_scope("instantiation over a `where`-declared `g`", source, 0, 1);
}

/// The refused query sits in the def body every instantiation shares, so the
/// error also points at the instantiation whose argument caused it: here
/// `MinVol(w: g)`, not `MinVol(w: a)`, which lifts.
#[test]
fn refused_instantiation_query_is_labelled_at_its_instantiation() {
    let source = r#"constraint def MinVol {
    param w : Length
    volume(box(w, w, w)) > w * w * w * 0.5
}

structure def C10 {
    param a : Length = 10mm
    param on : Bool = true
    param g : Length = 5mm where on
    constraint MinVol(w: a)
    constraint MinVol(w: g)
}"#;
    assert_hoist_scope("instantiation-site label", source, 1, 1);
    let parsed = reify_syntax::parse(source, reify_core::ModulePath::single("test_geoq_inst"));
    let compiled = compile(&parsed);
    let labelled: Vec<Vec<&str>> = not_hoisted_errors(&compiled.diagnostics)
        .iter()
        .map(|d| {
            d.labels
                .iter()
                .map(|l| &source[l.span.start as usize..l.span.end as usize])
                .collect()
        })
        .collect();
    assert_eq!(labelled.len(), 1, "one refusal: {labelled:?}");
    assert!(
        labelled[0][0].starts_with("box(w, w, w)"),
        "the primary label stays on the def body's geometry: {labelled:?}"
    );
    assert!(
        labelled[0][1..]
            .iter()
            .any(|text| text.contains("MinVol(w: g)")),
        "a label points at the refused instantiation: {labelled:?}"
    );
}

/// In one arm, the query over the unconditional `w` is lifted and the query
/// over the arm-declared `g` is refused, and the compiler never synthesizes an
/// unguarded reference.
#[test]
fn arm_lifts_its_unconditional_query_and_refuses_its_conditional_one() {
    let source = r#"structure def C8 {
    param w : Length = 10mm
    param on : Bool = true
    where on {
        param g : Length = 5mm
        constraint volume(box(w, w, w)) > w * w * w * 0.5
        constraint volume(box(g, g, g)) > g * g * g * 0.5
    }
}"#;
    let probe = assert_hoist_scope("mixed arm", source, 1, 1);
    assert_eq!(
        probe.unguarded_refs, 0,
        "the compiler never synthesizes an unguarded reference (errors: {:?})",
        probe.errors
    );
}
