//! Shared test helpers.
//!
//! Helpers that need an evaluation engine are gated behind the
//! `eval-helpers` feature. The rest are un-gated: compiling source, filtering
//! and asserting on diagnostics, and inspecting compiled output.

#[cfg(feature = "eval-helpers")]
use reify_core::{Diagnostic, Severity};

#[cfg(feature = "eval-helpers")]
use crate::compile::{parse_and_compile, parse_and_compile_with_stdlib};
#[cfg(feature = "eval-helpers")]
use crate::diagnostics::{assert_no_error_diagnostics, collect_errors};
#[cfg(feature = "eval-helpers")]
use crate::mocks::{MockConstraintChecker, MockGeometryKernel};

/// Create a new `Engine` backed by a fresh `MockConstraintChecker` and no
/// geometry kernel. Suitable for tests that only need to evaluate logic
/// expressions and constraints without real geometry. Solver-free by contract.
#[cfg(feature = "eval-helpers")]
pub fn make_engine() -> reify_eval::Engine {
    let checker = MockConstraintChecker::new();
    reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(checker), None)
}

/// Create a new `Engine` backed by the real `SimpleConstraintChecker` and no
/// geometry kernel. Suitable for integration tests that need the real
/// constraint semantics (Satisfied/Violated/Indeterminate) rather than the
/// mock's tracking-only stub. Solver-free by contract.
#[cfg(feature = "eval-helpers")]
pub fn make_simple_engine() -> reify_eval::Engine {
    reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(reify_constraints::SimpleConstraintChecker), None)
}

/// Create a new `Engine` backed by a fresh `MockConstraintChecker` and a fresh
/// `MockGeometryKernel` — [`make_engine`] plus a mock kernel. Suitable for
/// structural surfacing tests; the mock's `tessellate` returns a canned mesh,
/// so it pins surface shape but cannot validate placement. Construct the
/// engine inline instead when a test needs the kernel's `operations_ref()`,
/// since this factory moves the kernel into the engine. Solver-free by contract.
#[cfg(feature = "eval-helpers")]
pub fn make_engine_with_mock_kernel() -> reify_eval::Engine {
    reify_eval::Engine::new(
        reify_eval::SolverPosture::SolverFree,
        Box::new(MockConstraintChecker::new()),
        Some(Box::new(MockGeometryKernel::new())),
    )
}

/// Parse, compile (asserting no errors), and evaluate `source` using a
/// `MockConstraintChecker` engine. Returns the `EvalResult`.
///
/// Convenience pipeline for eval tests that need value evaluation without
/// real constraint semantics.
///
/// # Panics
/// Panics on parse errors, compile errors, or eval-phase diagnostics.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn eval_source(source: &str) -> reify_eval::EvalResult {
    let compiled = parse_and_compile(source);
    let mut engine = make_engine();
    let result = engine.eval(&compiled);
    let eval_errors = collect_errors(&result.diagnostics);
    assert!(
        eval_errors.is_empty(),
        "eval-phase errors: {:?}",
        eval_errors
    );
    result
}

/// Parse, compile (asserting no errors), and check `source` using a
/// `SimpleConstraintChecker` engine. Returns the `CheckResult`.
///
/// Convenience pipeline for tests that need real constraint satisfaction
/// semantics (Satisfied/Violated/Indeterminate).
///
/// # Panics
/// Panics on parse errors or compile errors.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn check_source(source: &str) -> reify_eval::CheckResult {
    let compiled = parse_and_compile(source);
    let mut engine = make_simple_engine();
    engine.check(&compiled)
}

/// Parse, compile with stdlib (asserting no errors), and check `source`
/// using a `SimpleConstraintChecker` engine. Returns the `CheckResult`.
///
/// Like [`check_source`] but uses `parse_and_compile_with_stdlib` so that
/// stdlib types and traits are available during compilation.
///
/// # Panics
/// Panics on parse errors or compile errors.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn check_source_with_stdlib(source: &str) -> reify_eval::CheckResult {
    let compiled = parse_and_compile_with_stdlib(source);
    let mut engine = make_simple_engine();
    engine.check(&compiled)
}

/// Assert that an [`reify_eval::EvalResult`] contains no Error-severity
/// diagnostics. Panics with diagnostic details if any errors are found.
///
/// # Panics
/// Panics if `result.diagnostics` contains any [`reify_types::Severity::Error`]
/// entry. The panic message lists all error diagnostics for easy debugging.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn assert_no_eval_errors(result: &reify_eval::EvalResult) {
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "eval errors: {:?}", errors);
}

/// Assert that a [`reify_eval::CheckResult`] contains no Error-severity diagnostics.
///
/// Use this immediately after `engine.check(&compiled)` — before inspecting
/// `constraint_results` or `values` — so that eval-phase errors produce a precise
/// failure message rather than an opaque `unwrap()`/index-out-of-bounds panic.
///
/// # Panics
/// Panics if `result.diagnostics` contains any [`reify_types::Severity::Error`]
/// entry. The panic message lists all error diagnostics for easy debugging.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn assert_no_check_errors(result: &reify_eval::CheckResult) {
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "check errors: {:?}", errors);
}

/// Assert that an [`reify_eval::EvalResult`] contains no diagnostics of any severity.
///
/// This is stricter than [`assert_no_eval_errors`]: it also fails on Warning, Info,
/// and any other severity. Use this when the expected outcome is completely clean — no
/// errors, no warnings, no informational messages. This is appropriate for tests
/// verifying simple, well-formed inputs where any diagnostic indicates a regression.
///
/// # Panics
/// Panics if `result.diagnostics` is non-empty. The panic message lists all diagnostics.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn assert_eval_clean(result: &reify_eval::EvalResult) {
    assert!(
        result.diagnostics.is_empty(),
        "expected no diagnostics, got: {:?}",
        result.diagnostics
    );
}

/// Run a full geometry pipeline for a given [`reify_compiler::ModifyKind`].
///
/// Creates a module with 2 compiled ops:
///
/// - Op 0: `Box` primitive at 20 mm × 20 mm × 20 mm
/// - Op 1: `Modify` with `kind`, `target: GeomRef::Step(0)`, and `modify_args`
///
/// Runs the `Engine` with a fresh `MockConstraintChecker` and `MockGeometryKernel`,
/// then asserts:
///
/// - No error diagnostics were produced
/// - `result.geometry_output` is `Some` (geometry was emitted)
///
/// Returns the [`reify_eval::BuildResult`] and the recorded
/// [`crate::mocks::GeometryOpRecord`]s as owned values.
///
/// # Example
///
/// ```ignore
/// let (result, ops) = run_modify_pipeline(
///     ModifyKind::Chamfer,
///     vec![("distance".into(), CompiledExpr::literal(mm(3.0), Type::length()))],
/// );
/// assert_eq!(ops.len(), 2);
/// assert!(matches!(ops[1].op, GeometryOp::Chamfer { .. }));
/// ```
///
/// # Panics
///
/// Panics if the build produces error diagnostics or no geometry output.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn run_modify_pipeline(
    kind: reify_compiler::ModifyKind,
    modify_args: Vec<(String, reify_ir::CompiledExpr)>,
) -> (reify_eval::BuildResult, Vec<crate::mocks::GeometryOpRecord>) {
    use reify_compiler::{CompiledGeometryOp, GeomRef, PrimitiveKind};
    use reify_core::Type;
    use reify_ir::ExportFormat;

    let mm_literal =
        |v: f64| reify_ir::CompiledExpr::literal(crate::values::mm(v), Type::length());

    let entity_name = format!("Test{kind:?}");

    let box_op = CompiledGeometryOp::Primitive {
        kind: PrimitiveKind::Box,
        args: vec![
            ("size_x".into(), mm_literal(20.0)),
            ("size_y".into(), mm_literal(20.0)),
            ("size_z".into(), mm_literal(20.0)),
        ],
    };

    let modify_op = CompiledGeometryOp::Modify {
        kind,
        target: GeomRef::Step(0),
        args: modify_args,
    };

    let template = crate::builders::TopologyTemplateBuilder::new(&entity_name)
        .realization(&entity_name, 0, vec![box_op, modify_op])
        .build();

    let module = crate::builders::CompiledModuleBuilder::new(reify_core::ModulePath::single(
        format!("test_{}", entity_name.to_lowercase()),
    ))
    .template(template)
    .build();

    let checker = MockConstraintChecker::new();
    let kernel = MockGeometryKernel::new();
    let ops_ref = kernel.operations_ref();

    let mut engine = reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(checker), Some(Box::new(kernel)));
    let result = engine.build(&module, ExportFormat::Step);

    assert_no_error_diagnostics(&result.diagnostics, "run_modify_pipeline");
    assert!(
        result.geometry_output.is_some(),
        "engine should produce geometry output"
    );

    let ops = ops_ref.lock().unwrap().clone();
    (result, ops)
}

/// Build `compiled` against a fresh [`MockGeometryKernel`] as
/// `ExportFormat::Step`, returning the EVAL-layer `BuildResult.diagnostics`
/// — never the incoming compile-layer ones — and every
/// [`reify_ir::GeometryOp`] that reached the kernel.
///
/// Those two slots are deliberately NARROWER than [`run_modify_pipeline`]'s
/// `(BuildResult, Vec<GeometryOpRecord>)`: neither `geometry_output` nor a
/// record's result handle answers a question a units-gate e2e asks.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn build_against_mock_kernel(
    compiled: reify_compiler::CompiledModule,
) -> (Vec<Diagnostic>, Vec<reify_ir::GeometryOp>) {
    let kernel = MockGeometryKernel::new();
    let ops_ref = kernel.operations_ref();
    let mut engine = reify_eval::Engine::new(
        reify_eval::SolverPosture::SolverFree,
        Box::new(MockConstraintChecker::new()),
        Some(Box::new(kernel)),
    );
    let result: reify_eval::BuildResult = engine.build(&compiled, reify_ir::ExportFormat::Step);
    let ops = ops_ref
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.op.clone())
        .collect();
    (result.diagnostics, ops)
}

/// Compute the axis-aligned bounding box of a tessellated [`reify_ir::Mesh`]
/// by scanning its flat `[x0,y0,z0,x1,y1,z1,...]` vertex buffer.
///
/// Shared replacement for the private `mesh_aabb` copies duplicated across
/// `reify-eval`'s e2e tests (task 4959; surfaced by task 3963 code review).
///
/// Uses `chunks_exact(3)` to walk the buffer, so if `mesh.vertices.len()` is
/// not a multiple of 3 the trailing partial vertex is silently ignored (see
/// `test_mesh_aabb_ignores_trailing_partial_vertex`).
///
/// # Panics
/// Panics if `mesh.vertices` is empty.
pub fn mesh_aabb(mesh: &reify_ir::Mesh) -> ([f32; 3], [f32; 3]) {
    assert!(!mesh.vertices.is_empty(), "mesh_aabb: vertex buffer is empty");
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in mesh.vertices.chunks_exact(3) {
        for axis in 0..3 {
            min[axis] = min[axis].min(v[axis]);
            max[axis] = max[axis].max(v[axis]);
        }
    }
    (min, max)
}

/// Look up the `Value` of a value cell by `(structure, member)` from an
/// [`reify_eval::EvalResult`]. Canonical replacement for the verbatim-duplicated
/// `cell_value` helper in `result_recovery_e2e.rs`, `result_fallback_e2e.rs`, and
/// `fallback_recovery_e2e.rs`, and the generalization of `parse_length_e2e.rs`'s
/// 1-arg variant (task 5182 / esc-4039-1).
/// # Panics
/// Panics if no cell named `{structure}.{member}` exists; the message lists
/// available cell names.
#[cfg(feature = "eval-helpers")]
#[track_caller]
pub fn cell_value(result: &reify_eval::EvalResult, structure: &str, member: &str) -> reify_ir::Value {
    let id = reify_core::ValueCellId::new(structure, member);
    let Some(value) = result.values.get(&id) else {
        panic!(
            "{structure}.{member} not found in eval result; available: {:?}",
            result.values.iter().map(|(k, _)| k.to_string()).collect::<Vec<_>>()
        )
    };
    value.clone()
}

/// Sorted `member` list of every cell `result` produced for `entity` — used to
/// make a missing-cell panic read as "mirror reintroduced" rather than
/// "cell renamed".
///
/// Canonical replacement for the verbatim-duplicated `members_of` helper in
/// `m8_3_stdlib_integration.rs` and `m8_4_stdlib_integration.rs` (task #5653;
/// surfaced by task #5582 code review).
#[cfg(feature = "eval-helpers")]
pub fn members_of(result: &reify_eval::EvalResult, entity: &str) -> Vec<String> {
    let mut members: Vec<String> = result
        .values
        .iter()
        .filter(|(id, _)| id.entity == entity)
        .map(|(id, _)| id.member.clone())
        .collect();
    members.sort();
    members
}

/// The SI magnitude of a resolved [`reify_ir::Value::Scalar`].
///
/// `what` is a caller-supplied label naming the cell under test; it is the
/// only fixture-specific context the panic carries, so each call site keeps
/// the diagnostic wording its own assertion needs. The `dimension` is
/// deliberately NOT validated — this projects the magnitude and nothing more.
/// A caller that needs a dimension check must assert it separately.
///
/// `#[track_caller]` keeps the panic's reported location at the test line
/// rather than inside this file; without it the promotion would be a
/// diagnostic regression against the inline matches it replaces, which
/// naturally report at the call site (task #6524).
///
/// # Panics
/// Panics if `value` is not a `Value::Scalar`; the message names both `what`
/// and the value actually observed. An unresolved `auto` surfaces here as
/// `Value::Undef`.
#[track_caller]
pub fn scalar_si(value: &reify_ir::Value, what: &str) -> f64 {
    match value {
        reify_ir::Value::Scalar { si_value, .. } => *si_value,
        other => panic!("{what}: expected a resolved Value::Scalar, got {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use crate::panic_capture::panic_message_of;

    /// mesh_aabb: computes the correct (min, max) AABB over a known flat
    /// vertex buffer.
    #[test]
    fn test_mesh_aabb_known_bounds() {
        let mesh = reify_ir::Mesh {
            vertices: vec![0.0, 0.0, 0.0, 1.0, 2.0, 3.0, -1.0, -2.0, -3.0],
            indices: vec![],
            normals: None,
        };
        let (min, max) = super::mesh_aabb(&mesh);
        assert_eq!(min, [-1.0, -2.0, -3.0], "unexpected min; got {min:?}");
        assert_eq!(max, [1.0, 2.0, 3.0], "unexpected max; got {max:?}");
    }

    /// mesh_aabb: panics on a mesh with an empty vertex buffer.
    #[test]
    #[should_panic(expected = "vertex buffer is empty")]
    fn test_mesh_aabb_empty_vertices_panics() {
        let mesh = reify_ir::Mesh {
            vertices: vec![],
            indices: vec![],
            normals: None,
        };
        let _ = super::mesh_aabb(&mesh);
    }

    /// mesh_aabb: a vertex buffer whose length is not a multiple of 3 is
    /// tolerated by silently ignoring the trailing partial vertex, since the
    /// scan uses `chunks_exact(3)`. Pins down this documented tolerance so a
    /// future change to the scan strategy doesn't shift it unnoticed.
    #[test]
    fn test_mesh_aabb_ignores_trailing_partial_vertex() {
        let mesh = reify_ir::Mesh {
            // Trailing lone `99.0` is a malformed partial vertex; it must not
            // affect min/max (e.g. by leaking into axis 0 of a phantom vertex).
            vertices: vec![0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 99.0],
            indices: vec![],
            normals: None,
        };
        let (min, max) = super::mesh_aabb(&mesh);
        assert_eq!(min, [0.0, 0.0, 0.0], "unexpected min; got {min:?}");
        assert_eq!(max, [1.0, 2.0, 3.0], "unexpected max; got {max:?}");
    }

    // ── scalar_si ─────────────────────────────────────────────────────────
    //
    // Task #6524. `scalar_si` projects the SI magnitude out of a
    // `Value::Scalar` and panics on anything else. The cases below pin its
    // three properties: the exact magnitude comes back, the panic is
    // diagnosable, and the dimension is deliberately not inspected.

    /// `scalar_si` returns the `si_value` field verbatim.
    ///
    /// `assert_eq!` on the f64 is deliberate: the helper only projects a
    /// field out and does no arithmetic, so there is no rounding to tolerate
    /// and an approximate comparison would weaken the pin.
    #[test]
    fn scalar_si_returns_si_magnitude_of_scalar() {
        let value = reify_ir::Value::Scalar {
            si_value: 0.007,
            dimension: reify_core::DimensionVector::LENGTH,
        };
        assert_eq!(
            super::scalar_si(&value, "gain"),
            0.007,
            "scalar_si must return si_value unchanged",
        );
    }

    /// A non-`Scalar` value panics with a message naming BOTH the caller's
    /// `what` label and the value that was actually there — the two facts
    /// that make the failure diagnosable without a rerun. Asserting both is
    /// why `panic_message_of` is used here instead of
    /// `#[should_panic(expected = ..)]`.
    #[test]
    fn scalar_si_panics_naming_label_and_observed_value() {
        let message = panic_message_of(|| {
            let _ = super::scalar_si(&reify_ir::Value::Undef, "E.__connector_0.gain");
        });
        assert!(message.contains("E.__connector_0.gain"), "{message}");
        assert!(message.contains("Undef"), "{message}");
    }

    /// The helper projects the magnitude and does NOT validate the dimension:
    /// a non-LENGTH `Scalar` returns its `si_value` just the same. A caller
    /// needing a dimension check must assert it separately.
    #[test]
    fn scalar_si_ignores_dimension() {
        let value = reify_ir::Value::Scalar {
            si_value: 2.5e6,
            dimension: reify_core::DimensionVector::PRESSURE,
        };
        assert_eq!(
            super::scalar_si(&value, "material.e1"),
            2.5e6,
            "dimension must not affect the projected magnitude",
        );
    }
}
