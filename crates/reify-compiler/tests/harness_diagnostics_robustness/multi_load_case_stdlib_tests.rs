//! Tests for `crates/reify-compiler/stdlib/fea_multi_case.ri` — `std.fea.multi_case` module:
//! `LoadCase` and `MultiCaseResult` structure definitions for the v0.3.x
//! multi-load-case FEA workflow.
//!
//! Tests validate that the .ri file is loaded by the production stdlib path,
//! that `LoadCase` and `MultiCaseResult` are correctly represented in the
//! compiled module, and that parameter shapes and defaults match the spec.
//!
//! All tests use the production-path `load_stdlib_module()` helper that
//! exercises the same embedded + strict (declared-imports) compilation path as
//! production. This mirrors the helper trio in `solver_elastic_tests.rs`.
//!
//! Accessor argument contract (pinned in `multi_load_case_stdlib_smoke_e2e`):
//!   `result_for(mcr, key)` — `mcr` is `args[0]`, `key` is `args[1]`.

use reify_compiler::*;
use reify_core::*;
use reify_ir::*;

// ─── helpers ──────────────────────────────────────────────────────────────────

/// Return the `std/fea/multi_case` CompiledModule from the production stdlib
/// loader. Exercises the exact same code path as production: embedded source,
/// each stdlib module compiled against its declared imports (strict build),
/// OnceLock caching.
///
/// Panics if the module is not found — which is the expected failure mode
/// until step-2 lands the .ri file and loader registration.
fn load_stdlib_module() -> &'static CompiledModule {
    stdlib_loader::load_stdlib()
        .iter()
        .find(|m| m.path.to_string() == "std/fea/multi_case")
        .unwrap_or_else(|| {
            panic!(
                "stdlib should contain std/fea/multi_case module; available paths: {:?}",
                stdlib_loader::load_stdlib()
                    .iter()
                    .map(|m| m.path.to_string())
                    .collect::<Vec<_>>()
            )
        })
}

/// Look up a structure template by name within the `std/fea/multi_case` module.
fn find_structure(name: &str) -> &'static TopologyTemplate {
    let module = load_stdlib_module();
    module
        .templates
        .iter()
        .find(|t| t.name == name && t.entity_kind == EntityKind::Structure)
        .unwrap_or_else(|| {
            panic!(
                "expected `structure def {}` template in std/fea/multi_case, got templates: {:?}",
                name,
                module
                    .templates
                    .iter()
                    .map(|t| (&t.name, &t.entity_kind))
                    .collect::<Vec<_>>()
            )
        })
}

/// Collect the param-kind value cells (ignoring `let` and auto cells) from a
/// template, returning them in the file order they were declared.
fn param_cells(template: &TopologyTemplate) -> Vec<&ValueCellDecl> {
    template
        .value_cells
        .iter()
        .filter(|vc| matches!(vc.kind, ValueCellKind::Param))
        .collect()
}

/// Look up the named param cell on `template` and return its `default_expr`.
/// Panics with a clear message if the cell or its default is missing.
fn require_default<'a>(template: &'a TopologyTemplate, member: &str) -> &'a CompiledExpr {
    let cell = template
        .value_cells
        .iter()
        .find(|vc| vc.id.member == member)
        .unwrap_or_else(|| panic!("{}.{} missing", template.name, member));
    cell.default_expr
        .as_ref()
        .unwrap_or_else(|| panic!("{}.{} missing default_expr", template.name, member))
}

// ─── module-level invariant ───────────────────────────────────────────────────

/// The std/fea/multi_case module must load through the production stdlib path
/// with zero error-severity diagnostics. The loader-level `assert!` already
/// fails fast on Error diagnostics during init, but this test independently
/// asserts the post-init invariant so a regression is caught at the test
/// boundary rather than at first stdlib touch.
#[test]
fn std_fea_multi_case_module_loads_with_no_errors() {
    let module = load_stdlib_module();

    let errors: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "unexpected error diagnostics in fea_multi_case.ri (std/fea/multi_case): {:?}",
        errors
    );
}

// ─── LoadCase param shape ─────────────────────────────────────────────────────

/// `LoadCase` is the multi-load-case FEA solver-input bundle. It must declare
/// exactly four params with the canonical names and types:
///
///   - `name     : String`
///   - `loads    : List<Load>`    (conformance enforced — elements must satisfy `trait Load`)
///   - `supports : List<Support>` (conformance enforced — elements must satisfy `trait Support`)
///   - `options  : Option<ElasticOptions>`  (none = use solver defaults)
///
/// `loads` and `supports` are typed `List<Load>` / `List<Support>` respectively;
/// conformance is enforced at compile time via `TypeNotConformingToTrait` (task ζ/4444
/// tightened from the `List<Real>` placeholder). Precedent: `ModalResult.boundary_conditions
/// : List<Support>` in `modal_analysis.ri`.
///
/// Only `options` carries a default (`none`); the other three must be caller-supplied.
#[test]
fn loadcase_struct_has_correct_param_shape() {
    let template = find_structure("LoadCase");
    let params = param_cells(template);
    let names: Vec<&str> = params.iter().map(|vc| vc.id.member.as_str()).collect();

    assert_eq!(
        params.len(),
        4,
        "LoadCase should have exactly 4 param cells, got: {:?}",
        names
    );

    let expected: &[(&str, Type)] = &[
        ("name", Type::String),
        // After task ζ/4444: loads is List<Load> (List<TraitObject("Load")>), not List<Real>.
        (
            "loads",
            Type::List(Box::new(Type::TraitObject("Load".to_string()))),
        ),
        // After task ζ/4444: supports is List<Support> (List<TraitObject("Support")>), not List<Real>.
        (
            "supports",
            Type::List(Box::new(Type::TraitObject("Support".to_string()))),
        ),
        (
            "options",
            Type::Option(Box::new(Type::StructureRef("ElasticOptions".to_string()))),
        ),
    ];

    for (member, expected_ty) in expected {
        let cell = params
            .iter()
            .find(|vc| vc.id.member == *member)
            .unwrap_or_else(|| {
                panic!(
                    "LoadCase missing required param '{}'; got: {:?}",
                    member, names
                )
            });
        assert_eq!(
            cell.cell_type, *expected_ty,
            "LoadCase.{} should be {:?}, got {:?}",
            member, expected_ty, cell.cell_type
        );
    }

    // Pin the canonical declaration order: name, loads, supports, options.
    // LoadCase follows the positional-argument convention used elsewhere in
    // the stdlib (e.g. ElasticResult). A silent re-ordering would change
    // positional-construction semantics without test coverage.
    assert_eq!(
        names,
        vec!["name", "loads", "supports", "options"],
        "LoadCase params must be declared in canonical order [name, loads, supports, options]"
    );
}

// ─── LoadCase param defaults ──────────────────────────────────────────────────

/// Each `LoadCase` param must carry the correct default (or absence thereof):
///
///   `name`     — no default (caller must name every load case explicitly)
///   `loads`    — no default (must be caller-supplied)
///   `supports` — no default (must be caller-supplied)
///   `options`  — `none` (bare `ElasticOptions()` defaults apply when unspecified)
///
/// The `options = none` default uses `CompiledExprKind::OptionNone` with
/// `result_type == Option<ElasticOptions>`.  The other three params (`name`,
/// `loads`, `supports`) have no defaults.
#[test]
fn loadcase_param_defaults_match_spec() {
    let template = find_structure("LoadCase");

    // name, loads, supports — must have NO default
    for no_default in &["name", "loads", "supports"] {
        let cell = template
            .value_cells
            .iter()
            .find(|vc| vc.id.member == *no_default)
            .unwrap_or_else(|| panic!("LoadCase.{} param cell missing", no_default));
        assert!(
            cell.default_expr.is_none(),
            "LoadCase.{} should have no default_expr (caller must supply it), \
             but got: {:?}",
            no_default,
            cell.default_expr
        );
    }

    // options = none
    let options_default = require_default(template, "options");
    assert!(
        matches!(&options_default.kind, CompiledExprKind::OptionNone),
        "options default should be OptionNone, got: {:?}",
        options_default.kind
    );
    assert_eq!(
        options_default.result_type,
        Type::Option(Box::new(Type::StructureRef("ElasticOptions".to_string()))),
        "options default's result_type should be Option<ElasticOptions>, got: {:?}",
        options_default.result_type
    );
}

// ─── MultiCaseResult param shape ─────────────────────────────────────────────

/// `MultiCaseResult` is the multi-load-case FEA solver-output container.
/// It must declare exactly one param with the canonical name and type:
///
///   - `cases : Map<String, ElasticResult>`  (keyed by `LoadCase.name`)
///
/// No defaults: every instance must be fully populated by `solve_load_cases`
/// (task #2) — a bare `MultiCaseResult()` with an empty Map is meaningless
/// without a solve. Map key-uniqueness is structurally guaranteed by `BTreeMap`;
/// the only producer-side invariant (non-empty Map) is enforced by
/// `solve_load_cases`.
#[test]
fn multi_case_result_struct_has_correct_param_shape() {
    let template = find_structure("MultiCaseResult");
    let params = param_cells(template);
    let names: Vec<&str> = params.iter().map(|vc| vc.id.member.as_str()).collect();

    assert_eq!(
        params.len(),
        1,
        "MultiCaseResult should have exactly 1 param cell, got: {:?}",
        names
    );

    let cell = params
        .iter()
        .find(|vc| vc.id.member == "cases")
        .unwrap_or_else(|| {
            panic!(
                "MultiCaseResult missing required param 'cases'; got: {:?}",
                names
            )
        });

    assert_eq!(
        cell.cell_type,
        Type::Map(
            Box::new(Type::String),
            Box::new(Type::StructureRef("ElasticResult".to_string())),
        ),
        "MultiCaseResult.cases should be Map<String, ElasticResult>, got {:?}",
        cell.cell_type
    );

    // No default — every instance must be produced by solve_load_cases
    assert!(
        cell.default_expr.is_none(),
        "MultiCaseResult.cases should have no default_expr (solver-only-produced), \
         but got: {:?}",
        cell.default_expr
    );
}

// ─── LoadCase conformance enforcement (task-ζ tighten) ───────────────────────
//
// These tests pin the compile-time conformance enforcement activated by
// task-ζ: tightening `LoadCase.loads : List<Real>` → `List<Load>` and
// `LoadCase.supports : List<Real>` → `List<Support>`.
//
// RED state (current stdlib, still `List<Real>`): the three NEGATIVE
// assertions below FAIL because the conformance walker silently skips
// `List<Real>` slots (Real is not a trait).  After the impl step tightens
// the field types, the walker recurses into the list literals and all three
// NEGATIVE tests turn GREEN.  The POSITIVE guard passes on both old and new
// stdlib.

/// NEGATIVE-loads: bare numeric literals in `loads` must emit
/// `TypeNotConformingToTrait` once `loads : List<Load>` is enforced.
///
/// RED on current `List<Real>` stdlib: the conformance walker skips scalar
/// slots whose param type is not a trait, emitting 0 conformance diagnostics.
/// After ζ: walker recurses into the `List<Load>` literal, the bare-int
/// arm (conformance/mod.rs:931, no call-name) fires for each element.
#[test]
fn loadcase_bare_numeric_in_loads_emits_type_not_conforming() {
    let source = r#"
structure def NegativeLoadsFixture {
    let c = LoadCase(name: "x", loads: [1, 2, 3], supports: [FixedSupport(target: face(body, "r"))])
    let body = box(1000mm, 100mm, 100mm)
}
"#;
    let parsed = parse_with_stdlib(
        source,
        ModulePath::from_dotted("test.loadcase_neg_loads").expect("valid dotted path"),
    );
    assert!(
        parsed.errors.is_empty(),
        "NegativeLoadsFixture should parse without errors: {:?}",
        parsed.errors
    );
    let compiled = compile_with_stdlib(&parsed);
    let conformance_errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::TypeNotConformingToTrait))
        .collect();
    assert!(
        !conformance_errors.is_empty(),
        "expected ≥1 TypeNotConformingToTrait for bare numeric literals in \
         LoadCase.loads (after ζ: List<Load> enforces conformance); got 0. \
         diagnostics: {:?}",
        compiled.diagnostics
    );
}

/// NEGATIVE-supports: bare numeric literals in `supports` must emit
/// `TypeNotConformingToTrait` once `supports : List<Support>` is enforced.
///
/// RED on current `List<Real>` stdlib (same reasoning as NEGATIVE-loads).
#[test]
fn loadcase_bare_numeric_in_supports_emits_type_not_conforming() {
    let source = r#"
structure def NegativeSupportsFixture {
    let body = box(1m, 0.1m, 0.1m)
    let c = LoadCase(name: "x", loads: [PointLoad(point: vertex(body, "a"), force: 1.0N)], supports: [4, 5, 6])
}
"#;
    let parsed = parse_with_stdlib(
        source,
        ModulePath::from_dotted("test.loadcase_neg_supports").expect("valid dotted path"),
    );
    assert!(
        parsed.errors.is_empty(),
        "NegativeSupportsFixture should parse without errors: {:?}",
        parsed.errors
    );
    let compiled = compile_with_stdlib(&parsed);
    let conformance_errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::TypeNotConformingToTrait))
        .collect();
    assert!(
        !conformance_errors.is_empty(),
        "expected ≥1 TypeNotConformingToTrait for bare numeric literals in \
         LoadCase.supports (after ζ: List<Support> enforces conformance); got 0. \
         diagnostics: {:?}",
        compiled.diagnostics
    );
}

/// NEGATIVE-cross-trait: a `FixedSupport` (which conforms to `Support`, not
/// `Load`) in the `loads` list must emit `TypeNotConformingToTrait`.
///
/// Exercises the `StructureRef → satisfies_trait_bound(["Support"], "Load") = false`
/// emit arm (conformance/mod.rs:539).  RED on current `List<Real>` stdlib.
#[test]
fn loadcase_cross_trait_in_loads_emits_type_not_conforming() {
    let source = r#"
structure def CrossTraitFixture {
    let c = LoadCase(name: "x", loads: [FixedSupport(target: face(body, "r"))], supports: [FixedSupport(target: face(body, "r"))])
    let body = box(1000mm, 100mm, 100mm)
}
"#;
    let parsed = parse_with_stdlib(
        source,
        ModulePath::from_dotted("test.loadcase_cross_trait").expect("valid dotted path"),
    );
    assert!(
        parsed.errors.is_empty(),
        "CrossTraitFixture should parse without errors: {:?}",
        parsed.errors
    );
    let compiled = compile_with_stdlib(&parsed);
    let conformance_errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::TypeNotConformingToTrait))
        .collect();
    assert!(
        !conformance_errors.is_empty(),
        "expected ≥1 TypeNotConformingToTrait for FixedSupport (Support, not Load) \
         in LoadCase.loads (after ζ: List<Load> rejects cross-trait conformers); \
         got 0. diagnostics: {:?}",
        compiled.diagnostics
    );
}

/// POSITIVE guard: typed conformers (`PointLoad`, `Gravity` in `loads`;
/// `FixedSupport` in `supports`) must emit ZERO `TypeNotConformingToTrait`
/// diagnostics on both old (`List<Real>`) and new (`List<Load>`/`List<Support>`)
/// stdlib.  Passes on both sides of the ζ-tighten.
#[test]
fn loadcase_typed_conformers_emit_no_type_not_conforming() {
    let source = r#"
structure def PositiveConformanceFixture {
    let c = LoadCase(
        name: "x",
        loads: [PointLoad(point: vertex(body, "a"), force: 1.0N), Gravity(magnitude: STANDARD_GRAVITY())],
        supports: [FixedSupport(target: face(body, "r"))]
    )
    let body = box(1000mm, 100mm, 100mm)
}
"#;
    let parsed = parse_with_stdlib(
        source,
        ModulePath::from_dotted("test.loadcase_positive_conformance").expect("valid dotted path"),
    );
    assert!(
        parsed.errors.is_empty(),
        "PositiveConformanceFixture should parse without errors: {:?}",
        parsed.errors
    );
    let compiled = compile_with_stdlib(&parsed);
    let conformance_errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::TypeNotConformingToTrait))
        .collect();
    assert!(
        conformance_errors.is_empty(),
        "typed Load/Support conformers in LoadCase.loads/supports must NOT emit \
         TypeNotConformingToTrait; got: {:?}",
        conformance_errors
    );
}

// ─── Task 4870: `body : Solid` overload of solve_load_cases ───────────────────
//
// A NEW arity-4 overload
//   solve_load_cases(material : ConstitutiveLaw, body : Solid,
//                    cases : List<LoadCase>, options : ElasticOptions = ElasticOptions())
// replaces the three scalar dims (length/width/height) of the pre-existing
// arity-6 dims overload with a single `body : Solid` geometry input that becomes
// the shared mesh-realization identity — all cases sharing `body` share ONE
// realized tet VolumeMesh. `Solid` lowers to `reify_core::Type::Geometry`
// (type_resolution.rs), so the body param flows to the shared
// `solver::multi_case` trampoline via `realization_inputs` (a geometry
// realization ValueRef) rather than the cache-key `value_inputs` list —
// `compute_value_input_for_ref` excludes `Type::Geometry` refs from the cache
// key. The compiler-observable evidence of "lowers to a solver::multi_case
// ComputeNode whose body arg is a geometry realization ValueRef" is (a)
// `optimized_target == Some("solver::multi_case")` and (b) the body param being
// `Type::Geometry`; the eval-time shared-realization behavior is pinned by the
// kernel-enabled e2e in reify-eval (step-11).

/// Locate the `body : Solid` overload: the arity-4 `solve_load_cases` whose
/// second parameter lowers to `Type::Geometry`. The pre-existing dims overload
/// is arity 6 (`[material, length, width, height, cases, options]`), so "arity 4
/// with `Type::Geometry` at param[1]" uniquely identifies the new body overload
/// without depending on declaration order.
///
/// Panics if not found — the expected RED failure mode for step-7 (no body
/// overload exists yet); step-8 adds the declaration.
fn find_body_overload() -> &'static CompiledFunction {
    let module = load_stdlib_module();
    module
        .functions
        .iter()
        .find(|f| {
            f.name == "solve_load_cases"
                && f.params.len() == 4
                && matches!(f.params.get(1), Some((_, Type::Geometry)))
        })
        .unwrap_or_else(|| {
            panic!(
                "body-arg overload solve_load_cases(material, body: Solid, cases, options) \
                 not found in std/fea/multi_case; available solve_load_cases param arities: {:?}",
                module
                    .functions
                    .iter()
                    .filter(|f| f.name == "solve_load_cases")
                    .map(|f| f.params.len())
                    .collect::<Vec<_>>()
            )
        })
}

/// Pin: the body overload's signature and `@optimized` target.
///
/// Asserts the exact param names/order [material, body, cases, options] and the
/// three type-carrying params — `material : ConstitutiveLaw` (TraitObject),
/// `body : Solid` (Type::Geometry), `cases : List<LoadCase>` (List of
/// StructureRef) — plus `optimized_target == Some("solver::multi_case")` (the
/// shared trampoline branches on `value_inputs[1] == GeometryHandle`).
///
/// RED before step-8 (`find_body_overload` panics: no arity-4 overload exists).
#[test]
fn solve_load_cases_body_overload_signature_and_optimized_target() {
    let f = find_body_overload();

    assert_eq!(
        f.optimized_target,
        Some("solver::multi_case".to_string()),
        "body overload must be annotated @optimized(\"solver::multi_case\") so the body \
         arg lowers to a solver::multi_case ComputeNode (shared trampoline)"
    );

    let names: Vec<&str> = f.params.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        vec!["material", "body", "cases", "options"],
        "body overload param names/order must be [material, body, cases, options]"
    );

    assert_eq!(
        f.params[0].1,
        Type::TraitObject("ConstitutiveLaw".to_string()),
        "material param must be TraitObject(\"ConstitutiveLaw\"), got {:?}",
        f.params[0].1
    );
    // The body param is `Type::Geometry` — the discriminator that (a) excludes it
    // from the cache-key value_inputs list and (b) makes it a realization ValueRef
    // the trampoline reads from realization_inputs and forwards to every case.
    assert_eq!(
        f.params[1].1,
        Type::Geometry,
        "body param must lower to Type::Geometry (the `Solid` surface alias), got {:?}",
        f.params[1].1
    );
    // cases : List<LoadCase> — LoadCase is a structure, so the element lowers to
    // StructureRef (mirrors MultiCaseResult.cases' StructureRef(\"ElasticResult\")).
    assert_eq!(
        f.params[2].1,
        Type::List(Box::new(Type::StructureRef("LoadCase".to_string()))),
        "cases param must be List<StructureRef(\"LoadCase\")>, got {:?}",
        f.params[2].1
    );
}

/// Caller-compile positive: a design binding `let body = box(...)` and calling
/// `solve_load_cases(material, body, [lc1, lc2], ElasticOptions())` must compile
/// with ZERO Error diagnostics — the 4-arg call resolves unambiguously to the
/// new arity-4 body overload (the arity-6 dims overload needs ≥5 positional
/// args), and the geometry `body` let type-checks against `body : Solid`.
///
/// RED before step-8: no arity-4 overload exists, so overload resolution fails
/// (arity mismatch / `body` geometry ≠ `length : Length`) and emits an Error.
#[test]
fn solve_load_cases_body_arg_resolves_and_compiles_clean() {
    let source = r#"
structure def FEABodyMultiCase {
    let body = box(1000mm, 100mm, 100mm)
    let result = solve_load_cases(
        Steel_AISI_1045(),
        body,
        [
            LoadCase(name: "operating", loads: [PointLoad(point: vertex(body, "tip"), force: 1000.0N)], supports: [FixedSupport(target: face(body, "root"))]),
            LoadCase(name: "overload", loads: [PointLoad(point: vertex(body, "tip"), force: 2000.0N)], supports: [FixedSupport(target: face(body, "root"))])
        ],
        ElasticOptions()
    )
}
"#;
    let parsed = parse_with_stdlib(
        source,
        ModulePath::from_dotted("test.solve_load_cases_body").expect("valid dotted path"),
    );
    assert!(
        parsed.errors.is_empty(),
        "FEABodyMultiCase should parse without errors: {:?}",
        parsed.errors
    );
    let compiled = compile_with_stdlib(&parsed);
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "expected zero Error diagnostics for the body-arg solve_load_cases call \
         (must resolve to the arity-4 `body : Solid` overload); got {:?}",
        errors
    );
}

// ─── load direction fields are Direction (direction-typing ζ-b, #9641) ───────

/// Unwrap a numeric literal expression to its `f64` magnitude.
///
/// Mirrors the identically-named helper in `fdm_stdlib_compile.rs:502` — a
/// datum ctor default's components lower to `Literal(Int | Real | Scalar)`
/// depending on how the source spelled them — and additionally unwraps a
/// leading unary negation. There is no negative-literal token: `-1.0` lowers to
/// `UnOp { op: Neg, operand: Literal(Real(1.0)) }`. The fdm.ri precedent never
/// needed this because its default (`vec3(0, 0, 1)`) has no negative component;
/// the −Z load defaults here do.
fn extract_numeric_literal(expr: &CompiledExpr) -> f64 {
    match &expr.kind {
        CompiledExprKind::Literal(Value::Int(n)) => *n as f64,
        CompiledExprKind::Literal(Value::Real(r)) => *r,
        CompiledExprKind::Literal(Value::Scalar { si_value, .. }) => *si_value,
        CompiledExprKind::UnOp {
            op: UnOp::Neg,
            operand,
        } => -extract_numeric_literal(operand),
        other => panic!(
            "extract_numeric_literal: expected Literal(Int|Real|Scalar) or a \
             negated one, got: {:?}",
            other
        ),
    }
}

/// Assert that `<structure>.direction` is a `Direction` declared LAST,
/// defaulting to `dir(0, 0, -1)`, the unit −Z direction.
fn assert_direction_is_a_neg_z_direction(structure: &str) {
    let template = find_structure(structure);

    // (1) Declared type: the RESOLVED type is `Direction` (PRD
    //     docs/prds/v0_6/direction-typing.md C3), never a vector.
    let cell = template
        .value_cells
        .iter()
        .find(|vc| vc.id.member == "direction")
        .unwrap_or_else(|| panic!("{} missing 'direction' param cell", structure));
    assert_eq!(
        cell.cell_type,
        Type::Direction,
        "{}.direction denotes a DIRECTION; got: {:?}",
        structure,
        cell.cell_type
    );

    // (2) Positional-binding guard: structure-def ctors bind arguments by
    //     DECLARATION ORDER, so `direction` must stay the LAST declared param.
    //     Promoting it would silently mis-bind every existing caller that
    //     passes the preceding params positionally.
    let params = param_cells(template);
    let names: Vec<&str> = params.iter().map(|vc| vc.id.member.as_str()).collect();
    assert_eq!(
        names.last().copied(),
        Some("direction"),
        "{}.direction must stay the LAST declared param (positional ctor \
         binding); declared order is {:?}",
        structure,
        names
    );

    // (3) Default: `dir(0.0, 0.0, -1.0)`, the datum ctor call.
    let expr = require_default(template, "direction");
    match &expr.kind {
        CompiledExprKind::FunctionCall { function, args } => {
            assert_eq!(
                function.name, "dir",
                "{}.direction default should call 'dir', got function.name: {}",
                structure, function.name
            );
            let components: Vec<f64> = args.iter().map(extract_numeric_literal).collect();
            assert_eq!(
                components,
                vec![0.0, 0.0, -1.0],
                "{}.direction default should be dir(0, 0, -1), the canonical \
                 downward/bending direction",
                structure
            );
        }
        other => panic!(
            "{}.direction default should be FunctionCall {{ name: \"dir\", .. }}, \
             got: {:?}",
            structure, other
        ),
    }
}

/// `PointLoad.direction` and `Gravity.direction` are unit DIRECTIONS by
/// construction (PRD docs/prds/v0_6/direction-typing.md C1-C3).
///
/// Three things are pinned per structure: the resolved `Type::Direction`, the
/// `dir(0, 0, -1)` default, and `direction` remaining the LAST declared param.
///
/// Assertion shape copied from `joint_direction_params_are_direction`
/// (kinematic_stdlib_compile.rs) so the two ruling-conformance pins read alike.
#[test]
fn load_direction_params_are_direction() {
    assert_direction_is_a_neg_z_direction("PointLoad");
    assert_direction_is_a_neg_z_direction("Gravity");
}

/// The user-visible fix hint, hard-coded on purpose: this file is a DRIFT
/// PIN, so reading `DIRECTION_MIGRATION_HINT` here would make it a tautology.
const DIRECTION_HINT: &str = "write dir(x, y, z)";

/// The Error diagnostics of `let`-lines compiled inside one structure that
/// also owns a `body` to load.
fn load_errors(lets: &str, module: &str) -> Vec<Diagnostic> {
    let source = format!(
        "structure def LoadDirectionFixture {{\n    let body = box(1m, 0.1m, 0.1m)\n    {lets}\n}}\n"
    );
    let parsed = parse_with_stdlib(
        &source,
        ModulePath::from_dotted(module).expect("valid dotted path"),
    );
    assert!(
        parsed.errors.is_empty(),
        "{lets}: should parse without errors: {:?}",
        parsed.errors
    );
    compile_with_stdlib(&parsed)
        .diagnostics
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

/// C3 / B6: a vector at a load direction is a static mismatch, whatever its
/// length (a non-unit and a zero vector alike), carrying the `dir(...)` hint.
#[test]
fn a_vector_at_a_load_direction_is_one_mismatch_with_the_dir_hint() {
    for lets in [
        r#"let p = PointLoad(point: vertex(body, "tip"), force: 100N, direction: vec3(0.0, 0.0, -2.0))"#,
        "let g = Gravity(direction: vec3(0, 0, 0))",
    ] {
        let errors = load_errors(lets, "test.load_direction_vector");
        let [diagnostic] = errors.as_slice() else {
            panic!("{lets}: expected exactly one Error, got {errors:?}");
        };
        assert_eq!(
            diagnostic.code,
            Some(DiagnosticCode::ArgTypeMismatch),
            "{lets}: {diagnostic:?}"
        );
        for named in ["'direction'", "Direction"] {
            assert!(
                diagnostic.message.contains(named),
                "{lets}: the mismatch must name {named}: {diagnostic:?}"
            );
        }
        assert!(
            diagnostic.message.ends_with(DIRECTION_HINT),
            "{lets}: a Vector3 direction must carry the dir(...) fix hint: {:?}",
            diagnostic.message
        );
    }
}

#[test]
fn direction_typed_load_directions_check_clean() {
    for lets in [
        r#"let p = PointLoad(point: vertex(body, "tip"), force: 100N, direction: dir(0, 0, -1))"#,
        "let g = Gravity(direction: dir(0, -1, 0))",
        r#"let p = PointLoad(point: vertex(body, "tip"))"#,
        "let g = Gravity()",
    ] {
        let errors = load_errors(lets, "test.load_direction_clean");
        assert!(
            errors.is_empty(),
            "{lets:?} must check clean, got {errors:?}"
        );
    }
}
