//! Tests for `crates/reify-compiler/stdlib/solver_elastic.ri` —
//! the `fn solve_elastic_static` declaration in `std.solver.elastic`.
//!
//! Observable signal for PRD §8 task η (docs/prds/v0_3/compute-node-contract.md):
//! the stdlib function must carry `@optimized("solver::elastic_static")` so the
//! @optimized → ComputeNode lowering fires at eval time.
//!
//! These are RED tests for step-1. They fail until step-2 adds the declaration.

use reify_compiler::*;
use reify_core::{DiagnosticCode, DimensionVector, Severity, Type};

// ─── helpers ─────────────────────────────────────────────────────────────────

/// Return the `std/solver/elastic` CompiledModule from the production stdlib
/// loader. Exercises the exact same code path as production: embedded source,
/// each stdlib module compiled against its declared imports (strict build),
/// OnceLock caching.
///
/// Panics with a helpful message (listing available paths) if the module is not
/// found — the expected failure mode before step-2 lands the declaration.
fn load_stdlib_module() -> &'static CompiledModule {
    stdlib_loader::load_stdlib()
        .iter()
        .find(|m| m.path.to_string() == "std/solver/elastic")
        .unwrap_or_else(|| {
            panic!(
                "stdlib should contain std/solver/elastic module; available paths: {:?}",
                stdlib_loader::load_stdlib()
                    .iter()
                    .map(|m| m.path.to_string())
                    .collect::<Vec<_>>()
            )
        })
}

/// Look up `solve_elastic_static` in the stdlib module's `functions` vec.
///
/// Panics if not found — the expected failure mode for step-1 (RED).
fn find_fn() -> &'static CompiledFunction {
    let module = load_stdlib_module();
    module
        .functions
        .iter()
        .find(|f| f.name == "solve_elastic_static")
        .unwrap_or_else(|| {
            panic!(
                "fn solve_elastic_static not found in std/solver/elastic; \
                 available functions: {:?}",
                module
                    .functions
                    .iter()
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>()
            )
        })
}

// ─── tests ───────────────────────────────────────────────────────────────────

/// Pin: `fn solve_elastic_static` must carry `@optimized("solver::elastic_static")`.
///
/// The @optimized → ComputeNode lowering in `engine_eval.rs:2793-2944` inspects
/// `CompiledFunction.optimized_target`; if it is `None` the function body is
/// inlined instead of dispatched. This test ensures the lowering fires correctly.
#[test]
fn solve_elastic_static_has_optimized_target() {
    let f = find_fn();
    assert_eq!(
        f.optimized_target,
        Some("solver::elastic_static".to_string()),
        "fn solve_elastic_static must be annotated @optimized(\"solver::elastic_static\")"
    );
}

/// Pin: `fn solve_elastic_static` must have exactly 7 parameters.
///
/// Expected signature:
///   (material: ElasticMaterial, length: Length, width: Length, height: Length,
///    loads: List<Load>, supports: List<Support>, options: ElasticOptions)
///
/// A param-count change here means the trampoline's `value_inputs` indexing
/// (step-8) needs to be updated in lock-step with this test.
#[test]
fn solve_elastic_static_has_seven_params() {
    let f = find_fn();
    assert_eq!(
        f.params.len(),
        7,
        "expected 7 params (material, length, width, height, loads, supports, options), \
         got {:?}",
        f.params
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
    );
}

/// Pin: `fn solve_elastic_static`'s first parameter (`material`) must have
/// type `Type::TraitObject("ConstitutiveLaw")` (task δ/3780).
///
/// Before step-2 the type is `TraitObject("ElasticMaterial")` → RED.
/// After step-2 changes the param annotation to `: ConstitutiveLaw` → GREEN.
#[test]
fn solve_elastic_static_material_param_is_constitutive_law() {
    let f = find_fn();
    let (name, ty) = &f.params[0];
    assert_eq!(
        name.as_str(),
        "material",
        "expected params[0] to be 'material', got {:?}",
        name
    );
    assert_eq!(
        *ty,
        Type::TraitObject("ConstitutiveLaw".to_string()),
        "expected material param type to be TraitObject(\"ConstitutiveLaw\"), got {:?}",
        ty
    );
}

/// Pin: `fn solve_elastic_static`'s fifth parameter (`loads`) must have
/// type `Type::List(Box::new(Type::TraitObject("Load")))`.
///
/// RED before step-2 (param is still `List<Real>`);
/// GREEN after step-2 changes the param annotation to `: List<Load>`.
#[test]
fn solve_elastic_static_loads_param_is_list_load() {
    let f = find_fn();
    let (name, ty) = &f.params[4];
    assert_eq!(
        name.as_str(),
        "loads",
        "expected params[4] to be 'loads', got {:?}",
        name
    );
    assert_eq!(
        *ty,
        Type::List(Box::new(Type::TraitObject("Load".to_string()))),
        "expected loads param type to be List<TraitObject(\"Load\")>, got {:?}",
        ty
    );
}

/// Pin: `fn solve_elastic_static`'s sixth parameter (`supports`) must have
/// type `Type::List(Box::new(Type::TraitObject("Support")))`.
///
/// RED before step-2 (param is still `List<Real>`);
/// GREEN after step-2 changes the param annotation to `: List<Support>`.
#[test]
fn solve_elastic_static_supports_param_is_list_support() {
    let f = find_fn();
    let (name, ty) = &f.params[5];
    assert_eq!(
        name.as_str(),
        "supports",
        "expected params[5] to be 'supports', got {:?}",
        name
    );
    assert_eq!(
        *ty,
        Type::List(Box::new(Type::TraitObject("Support".to_string()))),
        "expected supports param type to be List<TraitObject(\"Support\")>, got {:?}",
        ty
    );
}

/// Caller-compile positive (PointLoad + FixedSupport):
/// `solve_elastic_static(Steel_AISI_1045(), ..., [PointLoad(...)], [FixedSupport(...)], ElasticOptions())`
/// must compile with ZERO Error diagnostics (direct-pass via task γ/4441 supertrait,
/// ConstitutiveLawInput shim retired in task δ/4442).
#[test]
fn solve_elastic_static_direct_point_load_compiles_clean() {
    let src = r#"
structure FEACantileverTest {
    let result = solve_elastic_static(
        Steel_AISI_1045(), 1000mm, 100mm, 100mm,
        [PointLoad(point: vertex(body, "tip"), force: 1000.0N)],
        [FixedSupport(target: face(body, "root"))],
        ElasticOptions()
    )
    let body = box(1000mm, 100mm, 100mm)
}
"#;
    let module = reify_test_support::compile_source_with_stdlib(src);
    let errors: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "expected zero Error diagnostics for direct [PointLoad(...)]/[FixedSupport(...)] call, \
         got {:?}",
        errors
    );
}

/// Caller-compile positive (PressureLoad + FixedSupport):
/// `solve_elastic_static(Steel_AISI_1045(), ..., [PressureLoad(...)], [FixedSupport(...)], ElasticOptions())`
/// must compile with ZERO Error diagnostics (direct-pass via task γ/4441 supertrait,
/// ConstitutiveLawInput shim retired in task δ/4442).
#[test]
fn solve_elastic_static_direct_pressure_load_compiles_clean() {
    let src = r#"
structure FEAPressureTest {
    let body = box(1000mm, 100mm, 100mm)
    let result = solve_elastic_static(
        Steel_AISI_1045(), 1000mm, 100mm, 100mm,
        [PressureLoad(
            magnitude: 1000000.0Pa, face: face(body, "x_max"), direction: PressureDirection.Normal
        )],
        [FixedSupport(target: face(body, "root"))],
        ElasticOptions()
    )
}
"#;
    let module = reify_test_support::compile_source_with_stdlib(src);
    let errors: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "expected zero Error diagnostics for direct [PressureLoad(...)]/[FixedSupport(...)] call, \
         got {:?}",
        errors
    );
}

/// Caller-compile negative: passing a non-conforming list `[Steel_AISI_1045()]`
/// as the `loads` argument must yield at least one Error diagnostic with code
/// `DiagnosticCode::TypeNotConformingToTrait`.
///
/// The material arg is passed directly (ConstitutiveLawInput shim retired δ/4442);
/// only the loads arg is intentionally wrong so the conformance-error assertion fires.
#[test]
fn solve_elastic_static_non_conforming_loads_yields_type_not_conforming_to_trait() {
    let src = r#"
structure FEABadLoads {
    let result = solve_elastic_static(
        Steel_AISI_1045(), 1000mm, 100mm, 100mm,
        [Steel_AISI_1045()],
        [FixedSupport(target: face(body, "root"))],
        ElasticOptions()
    )
    let body = box(1000mm, 100mm, 100mm)
}
"#;
    let module = reify_test_support::compile_source_with_stdlib(src);
    let conformance_errors: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Error
                && d.code == Some(DiagnosticCode::TypeNotConformingToTrait)
        })
        .collect();
    assert!(
        !conformance_errors.is_empty(),
        "expected at least one TypeNotConformingToTrait Error diagnostic for \
         [Steel_AISI_1045()] as loads arg, got all diagnostics: {:?}",
        module.diagnostics
    );
}

/// Regression guard: `solve_load_cases` with a `LoadCase` bundle must still
/// compile with ZERO Error diagnostics (direct-pass — ConstitutiveLawInput shim
/// retired in task δ/4442; the multi-case path is intentionally untouched).
#[test]
fn solve_load_cases_still_compiles_clean_after_tightening() {
    let src = r#"
structure FEAMultiCaseTest {
    let result = solve_load_cases(
        Steel_AISI_1045(), 1000mm, 100mm, 100mm,
        [LoadCase(
            name: "c",
            loads: [PointLoad(point: vertex(body, "tip"), force: 1000.0N)],
            supports: [FixedSupport(target: face(body, "root"))]
        )],
        ElasticOptions()
    )
    let body = box(1000mm, 100mm, 100mm)
}
"#;
    let module = reify_test_support::compile_source_with_stdlib(src);
    let errors: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "expected zero Error diagnostics for solve_load_cases regression guard, got {:?}",
        errors
    );
}

// ─── Task δ/4442 struct-retirement tests ─────────────────────────────────────

/// GREEN test (after step-2): `ConstitutiveLawInput` is no longer declared in
/// the `std/solver/elastic` stdlib module.
///
/// The Reify compiler silently accepts calls to unknown constructor names
/// (emitting zero diagnostics), so the retirement cannot be verified via
/// diagnostic-counting.  Instead we inspect the compiled module's `templates`
/// vec directly — the authoritative record of every `structure def` compiled
/// from `solver_elastic.ri`.  If `ConstitutiveLawInput` is absent there, the
/// struct is gone.
///
/// This was RED while the struct still existed (pre step-2).  It is GREEN
/// after step-2 removes the `pub structure def ConstitutiveLawInput` block from
/// `solver_elastic.ri`.
///
/// Paired with a regression guard that the direct-pass form still compiles
/// clean (already GREEN post-γ/4441) so the test jointly captures
/// "wrapper gone AND direct-pass works".
#[test]
fn constitutive_law_input_struct_is_retired() {
    // ── negative probe: ConstitutiveLawInput must NOT be in the compiled module ──
    let module = load_stdlib_module();
    let found = module
        .templates
        .iter()
        .find(|t| t.name == "ConstitutiveLawInput");
    assert!(
        found.is_none(),
        "ConstitutiveLawInput structure should not exist in std/solver/elastic \
         after task δ/4442 retires the shim, but found: {:?}",
        found
    );

    // ── positive control: a known-retained struct IS in `templates` ───────────
    // This guards the absence assertion above — if `structure def` blocks were
    // ever routed to a different field, `found.is_none()` would trivially pass
    // even with the struct still present.  Asserting FEAMaterialInput (kept per
    // PRD §5) proves that structs DO land in `module.templates`, so the negative
    // probe is meaningful rather than vacuous.
    assert!(
        module
            .templates
            .iter()
            .any(|t| t.name == "FEAMaterialInput"),
        "FEAMaterialInput should be present in std/solver/elastic templates \
         (retained per PRD §5); absence would make the ConstitutiveLawInput \
         negative probe above untrustworthy"
    );

    // ── positive regression: direct-pass still compiles clean ─────────────────
    let good_src = r#"
structure DirectPassRegression {
    let result = solve_elastic_static(
        Steel_AISI_1045(), 1000mm, 100mm, 100mm,
        [PointLoad(point: vertex(body, "tip"), force: 1000.0N)],
        [FixedSupport(target: face(body, "root"))],
        ElasticOptions()
    )
    let body = box(1000mm, 100mm, 100mm)
}
"#;
    let module2 = reify_test_support::compile_source_with_stdlib(good_src);
    let errors2: Vec<_> = module2
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors2.is_empty(),
        "regression: expected zero Error diagnostics for direct-pass \
         solve_elastic_static(Steel_AISI_1045(), ...) after struct retirement, \
         got {:?}",
        errors2
    );
}

// ─── Task 4870: `body : Solid` overload (FEA body-arg substrate) ──────────────
//
// A NEW arity-5 overload
//   solve_elastic_static(material : ConstitutiveLaw, body : Solid,
//                        loads : List<Load>, supports : List<Support>,
//                        options : ElasticOptions = ElasticOptions())
// replaces the three scalar dims (length/width/height) with a `body : Solid`
// geometry input that becomes the mesh-realization identity. `Solid` lowers to
// `reify_core::Type::Geometry` (type_resolution.rs:549), so the body param flows
// to the shared `solver::elastic_static` trampoline via `realization_inputs`
// (a geometry realization ValueRef) rather than the cache-key `value_inputs`
// list — `compute_value_input_for_ref` (engine_eval.rs:257) excludes
// `Type::Geometry` refs from the cache key. The compiler-observable evidence of
// "lowers to a ComputeNode whose body arg is a geometry realization ValueRef"
// is (a) `optimized_target == Some("solver::elastic_static")` and (b) the body
// param being `Type::Geometry`; the eval-time ComputeNode/ValueRef itself is
// pinned by the kernel-enabled e2e in reify-eval (step-9).

/// Locate the `body : Solid` overload: the arity-5 `solve_elastic_static` whose
/// second parameter lowers to `Type::Geometry`. The two pre-existing dims
/// overloads are arity 7 (ConstitutiveLaw dims) and arity 6 (Field dims), so
/// "arity 5 with `Type::Geometry` at param[1]" uniquely identifies the new
/// body overload without depending on declaration order.
///
/// Panics if not found — the expected RED failure mode for step-3 (no body
/// overload exists yet); step-4 adds the declaration.
fn find_body_overload() -> &'static CompiledFunction {
    let module = load_stdlib_module();
    module
        .functions
        .iter()
        .find(|f| {
            f.name == "solve_elastic_static"
                && f.params.len() == 5
                && matches!(f.params.get(1), Some((_, Type::Geometry)))
        })
        .unwrap_or_else(|| {
            panic!(
                "body-arg overload solve_elastic_static(material, body: Solid, loads, \
                 supports, options) not found in std/solver/elastic; available \
                 solve_elastic_static param arities: {:?}",
                module
                    .functions
                    .iter()
                    .filter(|f| f.name == "solve_elastic_static")
                    .map(|f| f.params.len())
                    .collect::<Vec<_>>()
            )
        })
}

/// Pin: the body overload's signature and `@optimized` target.
///
/// Asserts the exact param names/order [material, body, loads, supports,
/// options] and the three type-carrying params — `material : ConstitutiveLaw`
/// (TraitObject), `body : Solid` (Type::Geometry), `loads : List<Load>`,
/// `supports : List<Support>` — plus `optimized_target ==
/// Some("solver::elastic_static")` (shared with the dims overloads; the shared
/// trampoline branches on `value_inputs[1] == GeometryHandle`).
///
/// RED before step-4 (`find_body_overload` panics: no arity-5 overload exists).
#[test]
fn solve_elastic_static_body_overload_signature_and_optimized_target() {
    let f = find_body_overload();

    assert_eq!(
        f.optimized_target,
        Some("solver::elastic_static".to_string()),
        "body overload must be annotated @optimized(\"solver::elastic_static\") so the \
         body arg lowers to a solver::elastic_static ComputeNode (shared trampoline)"
    );

    let names: Vec<&str> = f.params.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        vec!["material", "body", "loads", "supports", "options"],
        "body overload param names/order must be [material, body, loads, supports, options]"
    );

    assert_eq!(
        f.params[0].1,
        Type::TraitObject("ConstitutiveLaw".to_string()),
        "material param must be TraitObject(\"ConstitutiveLaw\"), got {:?}",
        f.params[0].1
    );
    // The body param is `Type::Geometry` — the discriminator that (a) excludes it
    // from the cache-key value_inputs list and (b) makes it a realization ValueRef
    // the trampoline reads from realization_inputs.
    assert_eq!(
        f.params[1].1,
        Type::Geometry,
        "body param must lower to Type::Geometry (the `Solid` surface alias), got {:?}",
        f.params[1].1
    );
    assert_eq!(
        f.params[2].1,
        Type::List(Box::new(Type::TraitObject("Load".to_string()))),
        "loads param must be List<TraitObject(\"Load\")>, got {:?}",
        f.params[2].1
    );
    assert_eq!(
        f.params[3].1,
        Type::List(Box::new(Type::TraitObject("Support".to_string()))),
        "supports param must be List<TraitObject(\"Support\")>, got {:?}",
        f.params[3].1
    );
}

/// Caller-compile positive: a design binding `let body = box(...)` and calling
/// `solve_elastic_static(material, body, [PointLoad(...)], [FixedSupport(...)],
/// ElasticOptions())` must compile with ZERO Error diagnostics — the 5-arg call
/// resolves unambiguously to the new arity-5 body overload (the arity-7 dims
/// overload needs ≥6 positional args; the arity-6 Field overload needs exactly
/// 6), and the geometry `body` let type-checks against `body : Solid`.
///
/// RED before step-4: no arity-5 overload exists, so overload resolution fails
/// (arity mismatch) and emits an Error diagnostic.
#[test]
fn solve_elastic_static_body_arg_resolves_and_compiles_clean() {
    let src = r#"
structure FEABodyCantilever {
    let body = box(1000mm, 100mm, 100mm)
    let result = solve_elastic_static(
        Steel_AISI_1045(),
        body,
        [PointLoad(point: vertex(body, "tip"), force: 1000.0N)],
        [FixedSupport(target: face(body, "root"))],
        ElasticOptions()
    )
}
"#;
    let module = reify_test_support::compile_source_with_stdlib(src);
    let errors: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "expected zero Error diagnostics for the body-arg solve_elastic_static call \
         (must resolve to the arity-5 `body : Solid` overload); got {:?}",
        errors
    );
}

/// End-to-end acceptance for task #6577: `von_mises(result.stress)` — the
/// explicit spelling of the FEA peak-stress predicate — must type as a
/// `Field<Point3<Length>, Scalar<Pressure>>`, so `max(...)` reduces it to
/// `Scalar<Pressure>` and comparing it against a `Pressure` param no longer
/// emits `DiagnosticCode::DimensionMismatch`.
///
/// RED before the `Type::Field` arm in `analysis_signatures::analysis_fn_result_type`:
/// `tensor_quantity` matches only `Type::Tensor`/`Type::Matrix`, so a `Type::Field`
/// arg falls to its `_` arm → `DIMENSIONLESS`, `von_mises(r.stress)` types as
/// `Real`, and the constraint reports
/// `dimension mismatch in comparison: Real vs Scalar[kg·m^-1·s^-2]`.
///
/// The `vm` / `peak` type assertions are what make this test resistant to being
/// "fixed" by the WRONG implementation: recursing `tensor_quantity` into the
/// Field codomain would also silence the DimensionMismatch, but would type
/// `vm` as a bare `Scalar<Pressure>` while eval hands back a `Value::Field`
/// (`compute_von_mises` → `wrap_tensor_field`,
/// `crates/reify-expr/src/analysis.rs`) — a kind lie that
/// `value_type_kind_matches` (`crates/reify-eval/src/lib.rs:330`) rejects.
#[test]
fn von_mises_over_solver_stress_field_types_as_pressure_field() {
    let src = r#"
structure StressPredicateProbe {
    param yield_limit : Pressure = 250MPa
    let r = solve_elastic_static(
        Steel_AISI_1045(), 1000mm, 100mm, 100mm,
        [PointLoad(point: vertex(body, "tip"), force: 1000.0N)],
        [FixedSupport(target: face(body, "root"))],
        ElasticOptions()
    )
    let vm = von_mises(r.stress)
    let peak = max(von_mises(r.stress))
    constraint max(von_mises(r.stress)) < yield_limit
    let body = box(1000mm, 100mm, 100mm)
}
"#;
    let module = reify_test_support::compile_source_with_stdlib(src);

    // (a) No DimensionMismatch Error — the ticket's reported symptom.
    let dim_mismatches: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Error && d.code == Some(DiagnosticCode::DimensionMismatch)
        })
        .collect();
    assert!(
        dim_mismatches.is_empty(),
        "von_mises(result.stress) compared against a Pressure param must not emit \
         DimensionMismatch; got {:?}",
        dim_mismatches
    );

    // (b) Zero Error diagnostics overall.
    let errors: Vec<_> = module
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "expected zero Error diagnostics for the explicit von_mises(.stress) predicate, \
         got {:?}",
        errors
    );

    // (c) The producer half: `von_mises` over the solver's stress field keeps the
    // Field kind (mirroring eval's `Value::Field`) with a Pressure codomain.
    let vm = reify_test_support::get_let_expr(&module, "vm");
    assert_eq!(
        vm.result_type,
        Type::Field {
            domain: Box::new(Type::point3(Type::Scalar {
                dimension: DimensionVector::LENGTH,
            })),
            codomain: Box::new(Type::Scalar {
                dimension: DimensionVector::PRESSURE,
            }),
        },
        "von_mises(r.stress) must type as Field<Point3<Length>, Scalar<Pressure>> \
         (NOT a bare Scalar — eval returns a lazy Value::Field), got {:?}",
        vm.result_type
    );

    // (d) The consumer half (pre-existing W1 `max` Field-reduce arm, unchanged):
    // `max` over that field collapses to a Pressure scalar.
    let peak = reify_test_support::get_let_expr(&module, "peak");
    assert_eq!(
        peak.result_type,
        Type::Scalar {
            dimension: DimensionVector::PRESSURE,
        },
        "max(von_mises(r.stress)) must reduce the field codomain to Scalar<Pressure>, got {:?}",
        peak.result_type
    );
}

// ─── Bmig2 (#5312): FEA selector field typing ────────────────────────────────
//
// The FEA load/support target fields are typed selectors (PRD
// docs/prds/v0_6/fea-load-support-selector-migration.md D8/D10). The
// struct-ctor conformance chokepoint supplies every reject signal: a bare
// String is an ArgTypeMismatch, a wrong-kind selector a SelectorKindMismatch.

/// Wrap one `let x = <ctor>` in a structure owning a `body` geometry cell, so a
/// named-leaf selector ctor such as `face(body, "top")` has a target.
fn in_body_structure(ctor: &str) -> String {
    format!("structure S {{\n    let body = box(1m, 0.1m, 0.1m)\n    let x = {ctor}\n}}\n")
}

/// The Error-severity diagnostics of compiling `ctor` inside
/// [`in_body_structure`] with the stdlib.
fn selector_field_errors(ctor: &str) -> Vec<reify_core::Diagnostic> {
    reify_test_support::compile_source_with_stdlib(&in_body_structure(ctor))
        .diagnostics
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

fn assert_no_errors(ctor: &str) {
    let errors = selector_field_errors(ctor);
    assert!(
        errors.is_empty(),
        "`{ctor}` must compile clean, got {errors:?}"
    );
}

/// `ctor` yields exactly one Error, with `code`, whose message names every one
/// of `fragments`.
fn assert_single_error(ctor: &str, code: DiagnosticCode, fragments: &[&str]) {
    let errors = selector_field_errors(ctor);
    assert_eq!(
        errors.len(),
        1,
        "`{ctor}` must yield exactly one Error, got {errors:?}"
    );
    let error = &errors[0];
    assert_eq!(error.code, Some(code), "`{ctor}`: wrong code in {error:?}");
    for fragment in fragments {
        assert!(
            error.message.contains(fragment),
            "`{ctor}`: message must name {fragment:?}, got {:?}",
            error.message
        );
    }
}

#[test]
fn traction_load_face_is_a_face_selector() {
    assert_no_errors(r#"TractionLoad(face: face(body, "top"), traction: 5.0Pa)"#);
    assert_single_error(
        r#"TractionLoad(face: "top", traction: 5.0Pa)"#,
        DiagnosticCode::ArgTypeMismatch,
        &["face", "FaceSelector", "String"],
    );
    assert_single_error(
        r#"TractionLoad(face: edge(body, "e"), traction: 5.0Pa)"#,
        DiagnosticCode::SelectorKindMismatch,
        &["FaceSelector", "EdgeSelector"],
    );
}

#[test]
fn body_force_body_is_a_body_selector() {
    assert_no_errors(r#"BodyForce(body: solid_body(body, "all"), force_density: -77000.0N/m^3)"#);
    assert_single_error(
        r#"BodyForce(body: "all", force_density: -77000.0N/m^3)"#,
        DiagnosticCode::ArgTypeMismatch,
        &["body", "BodySelector", "String"],
    );
    assert_single_error(
        r#"BodyForce(body: face(body, "f"), force_density: -77000.0N/m^3)"#,
        DiagnosticCode::SelectorKindMismatch,
        &["BodySelector", "FaceSelector"],
    );
}

/// FixedSupport/PinnedSupport.target is the kind-agnostic `Selector` (D3/A2,
/// `Type::AnySelector`): every selector kind is accepted, a non-selector is not.
#[test]
fn fixed_and_pinned_support_target_is_kind_agnostic() {
    for support in ["FixedSupport", "PinnedSupport"] {
        for target in [
            r#"face(body, "root")"#,
            r#"edge(body, "e")"#,
            r#"vertex(body, "v")"#,
            r#"solid_body(body, "all")"#,
        ] {
            assert_no_errors(&format!("{support}(target: {target})"));
        }
        assert_single_error(
            &format!(r#"{support}(target: "root")"#),
            DiagnosticCode::ArgTypeMismatch,
            &["target", "Selector", "String"],
        );
        assert_single_error(
            &format!("{support}(target: 1.0)"),
            DiagnosticCode::ArgTypeMismatch,
            &["target", "Real"],
        );
    }
}

#[test]
fn point_load_point_is_a_vertex_selector() {
    assert_no_errors(r#"PointLoad(point: vertex(body, "tip"), force: 1000N)"#);
    assert_single_error(
        r#"PointLoad(point: "tip", force: 1000N)"#,
        DiagnosticCode::ArgTypeMismatch,
        &["point", "VertexSelector", "String"],
    );
    assert_single_error(
        r#"PointLoad(point: faces(body), force: 1000N)"#,
        DiagnosticCode::SelectorKindMismatch,
        &["VertexSelector", "FaceSelector"],
    );
}
