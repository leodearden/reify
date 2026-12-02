//! Integration tests for task 4323 (PRD undef-self-describing γ):
//! op/builtin contract-failure reason sink — `record_eval_time_undef_causes`.
//!
//! Signal assertions (real Engine::eval path, not synthetic snapshot construction):
//! - BT5: `x = a + sqrt(neg)` with `a` unbound ⇒ tracer returns BOTH
//!   `a:Unbound` AND a sqrt-domain `OpContractFailed` via the side-map.
//! - BT6: `y = sqrt(a)` with `a` unbound ⇒ tracer returns ONLY `a:Unbound`;
//!   NO false `OpContractFailed` (undef-arg short-circuit fires before builtin).
//! - Determined control: `ok = sqrt(neg + 5.0)` ⇒ `undef_causes().get(ok)` is None.
//! - G3/transparency: capture OFF ⇒ byte-identical (Value, DeterminacyState) per cell
//!   AND empty undef_causes().
//!
//! RED until step-6 adds `record_eval_time_undef_causes` to engine_eval.rs.

use reify_core::{DiagnosticCode, ValueCellId};
use reify_eval::Engine;
use reify_ir::UndefCause;
use reify_ir::arg_acceptance::{
    Acceptance, ArgSpec, accept_arg, length_spec, mass_spec, pressure_spec,
};
use reify_test_support::{MockConstraintChecker, collect_errors, compile_source_with_stdlib};

// ── Helper: load and compile the γ fixture ────────────────────────────────────

fn op_contract_module() -> reify_compiler::CompiledModule {
    let src = include_str!("../fixtures/undef_cause_op_contract.ri");
    let m = compile_source_with_stdlib(src);
    let errors = collect_errors(&m.diagnostics);
    assert!(
        errors.is_empty(),
        "undef_cause_op_contract.ri should compile without errors: {errors:#?}"
    );
    m
}

// ── BT5: x records OpContractFailed AND tracer collects both causes ────────────

/// Cell `x = a + sqrt(neg)` with `a` unbound and `neg` determined negative:
///
/// 1. The side-map records `OpContractFailed { code: OpContractViolation }` for `x`
///    (γ's `record_eval_time_undef_causes` re-evals `x`'s expr with a sink; the
///    determined-input sqrt domain failure is the genuine cause).
/// 2. `trace_undef_causes(x)` returns BOTH a `UndefCause::Unbound { param: a }` (via
///    the dep-walk from `a`'s side-map entry) AND the `OpContractFailed` from `x`'s
///    own entry — the tracer walks cell `x` itself first, then its dep edges.
///
/// RED: step-6 (`record_eval_time_undef_causes`) is not yet wired — `x` lacks an
/// `OpContractFailed` entry in the side-map.
#[test]
fn bt5_x_has_op_contract_failed_in_side_map_and_both_causes_in_tracer() {
    let module = op_contract_module();

    let mut engine = Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
    engine.set_capture_undef_causes(true);
    engine.eval(&module);

    let causes = engine.undef_causes();

    let a_id = ValueCellId::new("OpContractDemo", "a");
    let x_id = ValueCellId::new("OpContractDemo", "x");

    // Side-map: `a` must be recorded as Unbound (α).
    assert!(
        matches!(causes.get(&a_id), Some(UndefCause::Unbound { .. })),
        "expected Unbound for 'a', got {:?}",
        causes.get(&a_id)
    );

    // Side-map: `x` must be recorded as OpContractFailed (γ) with the
    // OpContractViolation diagnostic code.
    assert!(
        matches!(
            causes.get(&x_id),
            Some(UndefCause::OpContractFailed {
                code: DiagnosticCode::OpContractViolation,
                ..
            })
        ),
        "expected OpContractFailed {{ OpContractViolation }} for 'x', got {:?}",
        causes.get(&x_id)
    );

    // Tracer: walking from `x` must return BOTH a:Unbound AND an OpContractFailed.
    let traced = engine.trace_undef_causes(&x_id);

    let has_unbound_a = traced
        .iter()
        .any(|c| matches!(c, UndefCause::Unbound { param, .. } if param == &a_id));
    let has_op_contract = traced.iter().any(|c| {
        matches!(
            c,
            UndefCause::OpContractFailed {
                code: DiagnosticCode::OpContractViolation,
                ..
            }
        )
    });

    assert!(
        has_unbound_a,
        "trace_undef_causes(x) must contain Unbound {{ param: a }}, got {traced:?}"
    );
    assert!(
        has_op_contract,
        "trace_undef_causes(x) must contain OpContractFailed {{ OpContractViolation }}, got {traced:?}"
    );
}

// ── BT6: y has NO false OpContractFailed ─────────────────────────────────────

/// Cell `y = sqrt(a)` with `a` unbound:
///
/// The strict undef-arg short-circuit (lib.rs:242) fires BEFORE `eval_builtin` is
/// called, so no `OpContractFailed` is ever pushed — the no-false-attribution
/// guarantee falls out of the existing short-circuit structure.
///
/// 1. `undef_causes().get(y)` must be `None` (γ's re-eval short-circuits too).
/// 2. `trace_undef_causes(y)` must contain ONLY `a:Unbound` and NO `OpContractFailed`.
#[test]
fn bt6_y_has_no_false_op_contract_failed() {
    let module = op_contract_module();

    let mut engine = Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
    engine.set_capture_undef_causes(true);
    engine.eval(&module);

    let causes = engine.undef_causes();

    let a_id = ValueCellId::new("OpContractDemo", "a");
    let y_id = ValueCellId::new("OpContractDemo", "y");

    // Side-map: `y` must have NO entry (purely propagated — re-eval hits the
    // undef-arg short-circuit before any OpContractFailed can be pushed).
    assert!(
        causes.get(&y_id).is_none(),
        "y must have no side-map entry (purely propagated via undef-arg short-circuit), got {:?}",
        causes.get(&y_id)
    );

    // Tracer: must contain only a's Unbound, no OpContractFailed.
    let traced = engine.trace_undef_causes(&y_id);

    let has_unbound_a = traced
        .iter()
        .any(|c| matches!(c, UndefCause::Unbound { param, .. } if param == &a_id));
    let has_op_contract = traced
        .iter()
        .any(|c| matches!(c, UndefCause::OpContractFailed { .. }));

    assert!(
        has_unbound_a,
        "trace_undef_causes(y) must contain Unbound {{ param: a }}, got {traced:?}"
    );
    assert!(
        !has_op_contract,
        "trace_undef_causes(y) must NOT contain any OpContractFailed (BT6), got {traced:?}"
    );
}

// ── Determined control: ok has no cause ───────────────────────────────────────

/// Cell `ok = sqrt(neg + 5.0)` evaluates to `Real(2.0)` (determined).
/// The side-map must not record any cause for it.
#[test]
fn determined_control_ok_has_no_cause() {
    let module = op_contract_module();

    let mut engine = Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
    engine.set_capture_undef_causes(true);
    engine.eval(&module);

    let causes = engine.undef_causes();
    let ok_id = ValueCellId::new("OpContractDemo", "ok");

    assert!(
        causes.get(&ok_id).is_none(),
        "determined cell 'ok' must have no cause, got {:?}",
        causes.get(&ok_id)
    );
}

// ── G3/Transparency: capture OFF ⇒ byte-identical per cell ───────────────────

/// A second engine with capture OFF produces byte-identical (Value, DeterminacyState)
/// for every cell, and `undef_causes()` is empty.
///
/// This asserts A1/G3 structurally: the re-eval pass is read-only on snapshot.values
/// and the push-sites are no-ops when no sink is attached.
#[test]
fn g3_transparency_capture_off_is_byte_identical() {
    let module = op_contract_module();

    // Engine with capture ON.
    let mut engine_on = Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
    engine_on.set_capture_undef_causes(true);
    engine_on.eval(&module);
    let snap_on = engine_on.snapshot().expect("snapshot present after eval");

    // Engine with capture OFF.
    let mut engine_off = Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
    engine_off.eval(&module);
    let snap_off = engine_off.snapshot().expect("snapshot present after eval");

    // Same set of cell ids.
    let ids_on: std::collections::BTreeSet<_> = snap_on.values.keys().cloned().collect();
    let ids_off: std::collections::BTreeSet<_> = snap_off.values.keys().cloned().collect();
    assert_eq!(
        ids_on, ids_off,
        "cell id sets must match across capture on/off"
    );

    // Per-cell (Value, DeterminacyState) must be byte-identical.
    for id in &ids_on {
        let (val_on, det_on) = snap_on.values.get(id).unwrap();
        let (val_off, det_off) = snap_off.values.get(id).unwrap();
        assert_eq!(
            (val_on, det_on),
            (val_off, det_off),
            "cell {id}: (Value,DeterminacyState) must be identical across capture on/off"
        );
    }

    // Capture OFF must have empty undef_causes.
    assert!(
        engine_off.undef_causes().is_empty(),
        "capture OFF engine must return empty undef_causes"
    );

    // Capture ON must have non-empty undef_causes (not a silent no-op).
    assert!(
        !engine_on.undef_causes().is_empty(),
        "capture ON engine must have non-empty undef_causes after eval"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// A6 ORDERING FLOOR (task 5791, PRD docs/prds/v0_6/dimension-checked-readers.md)
// ─────────────────────────────────────────────────────────────────────────────
//
// BINDING ruling A6 (Leo, 2026-08-30, esc-5791-3): leaf α owns PROVING the
// "a classified cause is never relabelled `OpContractFailed`" ordering with a
// value floor; the exercised specific-cause push (`push_op_contract_failure`
// carrying a code other than `OpContractViolation`) and the `reify-expr` edit
// that produces it belong to leaf β.
//
// These two tests are therefore CHARACTERIZATION tests and are GREEN THE MOMENT
// THEY ARE WRITTEN — deliberately, not accidentally. The ordering they pin is
// already real today; nothing here manufactures a fake RED. Their job is to fail
// LATER, when β changes the push site, if that change collaterally relabels a
// cell α had already classified.
//
// MEASUREMENT behind the design — why this is a characterization floor and not a
// reachability test of the never-overwrite gate itself:
//
//   `record_eval_time_undef_causes` (crates/reify-eval/src/engine_eval.rs) has
//   the INV-SF-1 never-overwrite half as its second gate,
//   `if causes.contains_key(id) { continue; }`. That gate is NOT
//   reachable from `.ri` source:
//
//     - `AwaitingSolve` / `SolveFailed` both require `det ∈ {Auto, Provisional}`,
//       which implies `kind.is_auto()`, which implies `default_expr: None` —
//       `build_param_value_cell_decl` hard-sets it on the auto branch
//       (in crates/reify-compiler/src/member_cell_decls.rs, pinned by the
//       `build_param_value_cell_decl_auto_branch_skips_compile_default` test in
//       the same file). A `None` default_expr is skipped by
//       `record_eval_time_undef_causes`'s THIRD gate anyway,
//       `let Some(default_expr) = &decl.default_expr else { continue; }`, so
//       those two causes can never reach the `contains_key` check.
//     - `Unbound` is likewise a required param with no default → same third gate.
//     - The one α cause that CAN co-occur with `Some(default_expr)` is
//       `UserUndef` (`param u: Real = undef`), and its re-eval is a
//       `Literal(Value::Undef)` — which never pushes an `OpContractFailed` into
//       the sink, so the loop falls through without inserting.
//
//   Hitting the `contains_key` gate itself would require a synthetic
//   `ValueCellDecl` injection (precedent:
//   `evaluate_let_bindings_skips_let_cell_without_default_expr` in
//   crates/reify-eval/tests/boundary5_engine.rs pushes directly onto
//   `template.value_cells`) and is deliberately out of α's remit.
//
// Both fixtures reused here are already registered in
// `DELIBERATELY_UNDEF_FIXTURES`
// (crates/reify-eval/tests/no_stale_undef_invariant_gate.rs), which is
// why they were chosen over authoring a new `.ri`: no new fixture, no new
// registry row, no run-all-classification.manifest row, no nextest partition
// entry is due.

/// Helper: load and compile the Layer-1 α-origins fixture.
///
/// Same shape as `layer1_module()` in `undef_cause_capture.rs` — duplicated
/// rather than shared because each `harness_tolerance/*.rs` file is an
/// independent `#[path]` module with no common helper module.
fn layer1_module() -> reify_compiler::CompiledModule {
    let src = include_str!("../fixtures/undef_causes_layer1.ri");
    let m = compile_source_with_stdlib(src);
    let errors = collect_errors(&m.diagnostics);
    assert!(
        errors.is_empty(),
        "undef_causes_layer1.ri should compile without errors: {errors:#?}"
    );
    m
}

/// A6 floor, positive+negative contrast in ONE eval: a cell α classified stays
/// classified, while a genuinely contract-failing sibling in the same module IS
/// `OpContractFailed`.
///
/// `OpContractDemo` gives both halves at once:
///   - `a` (`param a: Real`, no default) is `Unbound` — an α classification, and
///     it must NOT be relabelled `OpContractFailed`. This NEGATIVE half is the
///     assertion BT5 above does not make: BT5 asserts `a` IS `Unbound`, but says
///     nothing about what `a` must never become.
///   - `x` (`let x = a + sqrt(neg)`) IS `OpContractFailed` with
///     `DiagnosticCode::OpContractViolation` — the generic code that leaf β will
///     replace with a specific one.
///
/// When β changes `push_op_contract_failure` (crates/reify-expr/src/lib.rs, and
/// its `OpContractViolation` callers there) to carry a classified code, `x`'s
/// code changes and this test's `x` half is expected to be retargeted by β —
/// but the `a` half must keep holding untouched. Any collateral relabelling of
/// an α-classified cell turns this red.
#[test]
fn classified_cause_is_never_relabelled_op_contract_failed() {
    let module = op_contract_module();

    let mut engine = Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
    engine.set_capture_undef_causes(true);
    engine.eval(&module);

    let causes = engine.undef_causes();

    let a_id = ValueCellId::new("OpContractDemo", "a");
    let x_id = ValueCellId::new("OpContractDemo", "x");

    // POSITIVE: `a` is α-classified Unbound.
    assert!(
        matches!(causes.get(&a_id), Some(UndefCause::Unbound { .. })),
        "expected Unbound for 'a', got {:?}",
        causes.get(&a_id)
    );

    // NEGATIVE (the floor BT5 does not assert): `a` must NEVER be
    // OpContractFailed. INV-SF-1's never-overwrite half, observable.
    assert!(
        !matches!(causes.get(&a_id), Some(UndefCause::OpContractFailed { .. })),
        "an α-classified cause must never be relabelled OpContractFailed; \
         'a' got {:?}",
        causes.get(&a_id)
    );

    // CONTRAST, same eval: `x` IS OpContractFailed with the generic code.
    // The two together are the floor — an ordering, not two independent facts.
    assert!(
        matches!(
            causes.get(&x_id),
            Some(UndefCause::OpContractFailed {
                code: DiagnosticCode::OpContractViolation,
                ..
            })
        ),
        "expected OpContractFailed {{ OpContractViolation }} for 'x' in the same \
         eval that leaves 'a' Unbound, got {:?}",
        causes.get(&x_id)
    );
}

/// A6 floor, second α cause family: `UserUndef` and `AwaitingSolve` survive the
/// `record_eval_time_undef_causes` pass unrelabelled.
///
/// `UndefDemo` (`../fixtures/undef_causes_layer1.ri`) carries
/// `param u: Real = undef` (UserUndef — the ONE α cause that co-occurs with
/// `Some(default_expr)`, so it is the only one that even reaches the re-eval
/// loop's body) and `param k: Length = auto` with no solver attached
/// (AwaitingSolve — `default_expr: None`, skipped at the third gate).
///
/// Neither may become `OpContractFailed`. This is the half of the ordering the
/// `OpContractDemo` fixture cannot express: it has no auto param and no
/// undef-literal default.
#[test]
fn user_undef_and_awaiting_solve_survive_the_op_contract_pass() {
    let module = layer1_module();

    let mut engine = Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
    engine.set_capture_undef_causes(true);
    engine.eval(&module);

    let causes = engine.undef_causes();

    let u_id = ValueCellId::new("UndefDemo", "u");
    let k_id = ValueCellId::new("UndefDemo", "k");

    // `u` = `param u: Real = undef` → UserUndef, and stays UserUndef.
    assert!(
        matches!(causes.get(&u_id), Some(UndefCause::UserUndef { .. })),
        "expected UserUndef for 'u', got {:?}",
        causes.get(&u_id)
    );
    assert!(
        !matches!(causes.get(&u_id), Some(UndefCause::OpContractFailed { .. })),
        "UserUndef 'u' must never be relabelled OpContractFailed by the \
         record_eval_time_undef_causes pass; got {:?}",
        causes.get(&u_id)
    );

    // `k` = `param k: Length = auto`, no solver → AwaitingSolve, and stays so.
    assert!(
        matches!(causes.get(&k_id), Some(UndefCause::AwaitingSolve { .. })),
        "expected AwaitingSolve for 'k', got {:?}",
        causes.get(&k_id)
    );
    assert!(
        !matches!(causes.get(&k_id), Some(UndefCause::OpContractFailed { .. })),
        "AwaitingSolve 'k' must never be relabelled OpContractFailed by the \
         record_eval_time_undef_causes pass; got {:?}",
        causes.get(&k_id)
    );
}

// ── task 6922 ε / PRD-5 I5: a dimension rejection is loud and records its code ──

/// Inline, not a `tests/fixtures/` file: the eval-invariant corpus sweep would
/// flag the deliberate undefs.
const MASS_DIMENSION_SOURCE: &str = "structure def MpDim {
  let inertia = [[1kg*m^2,0kg*m^2,0kg*m^2],[0kg*m^2,1kg*m^2,0kg*m^2],[0kg*m^2,0kg*m^2,1kg*m^2]]
  let wrong = mass_properties(2m, point3(0mm,0mm,0mm), inertia)
  let right = mass_properties(2kg, point3(0mm,0mm,0mm), inertia)
  let pm_wrong = point_mass(2m)
}";

/// `mass_properties(2m, …)` and `point_mass(2m)` are Undef with a
/// `DimensionedArgRejected` Error in the eval diagnostics, and the recorded
/// cause is that SPECIFIC code, not the generic `OpContractViolation` (PRD-5
/// I5); the 2 kg twin is a clean `MassProperties`.
#[test]
fn a_length_mass_is_diagnosed_and_records_the_dimensioned_arg_cause() {
    use reify_core::{DimensionVector, Severity};
    use reify_ir::Value;

    let module = compile_source_with_stdlib(MASS_DIMENSION_SOURCE);
    let errors = collect_errors(&module.diagnostics);
    assert!(
        errors.is_empty(),
        "MpDim must compile without errors: {errors:#?}"
    );

    let mut engine = Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
    engine.set_capture_undef_causes(true);
    let result = engine.eval(&module);

    let rejections: Vec<&str> = result
        .diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Error && d.code == Some(DiagnosticCode::DimensionedArgRejected)
        })
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        rejections.len(),
        2,
        "one rejection per wrong cell, got {rejections:#?}"
    );
    for builtin in ["mass_properties", "point_mass"] {
        let expected = canonical_rejection(Value::length(2.0), &mass_spec(), builtin, "mass");
        assert!(
            rejections.contains(&expected.as_str()),
            "{builtin}: expected {expected:?}, got {rejections:#?}"
        );
    }

    let causes = engine.undef_causes();
    for cell in ["wrong", "pm_wrong"] {
        let id = ValueCellId::new("MpDim", cell);
        assert!(
            matches!(
                causes.get(&id),
                Some(UndefCause::OpContractFailed {
                    code: DiagnosticCode::DimensionedArgRejected,
                    ..
                })
            ),
            "{cell}: expected OpContractFailed {{ DimensionedArgRejected }}, got {:?}",
            causes.get(&id)
        );
    }

    let right = ValueCellId::new("MpDim", "right");
    assert!(
        causes.get(&right).is_none(),
        "the 2 kg twin records no cause"
    );
    let Some(Value::StructureInstance(mass_properties)) = result.values.get(&right) else {
        panic!(
            "right must be a MassProperties, got {:?}",
            result.values.get(&right)
        );
    };
    assert_eq!(
        mass_properties.fields.get("mass"),
        Some(&Value::Scalar {
            si_value: 2.0,
            dimension: DimensionVector::MASS,
        })
    );
}

/// Inline for the same reason as [`MASS_DIMENSION_SOURCE`]. A user struct is
/// the `.ri`-reachable route to a wrong-dimension material field: the `prb_*`
/// arguments are not type-checked, so `FakeMaterial`'s LENGTH `youngs_modulus`
/// reaches the flexure reader, as does a bare geometry length.
const FLEXURE_DIMENSION_SOURCE: &str = "structure def FakeMaterial {
  param youngs_modulus : Length = 200mm
}

structure def FlexDim {
  let wrong_e = prb_cantilever_beam(20mm, 5mm, 0.5mm, FakeMaterial(), point3(0mm,0mm,0mm), dir(0,1,0))
  let bare_len = prb_cantilever_beam(0.02, 5mm, 0.5mm, Steel_AISI_1045(), point3(0mm,0mm,0mm), dir(0,1,0))
  let right = prb_cantilever_beam(20mm, 5mm, 0.5mm, Steel_AISI_1045(), point3(0mm,0mm,0mm), dir(0,1,0))
}";

/// A flexure ctor refusing a wrong-dimension material field or a bare geometry
/// length is diagnosed, and the recorded cause is the SPECIFIC
/// `DimensionedArgRejected`, not the generic `OpContractViolation` (PRD-5 I5);
/// the correctly-spelled twin is a joint with no cause.
#[test]
fn a_flexure_dimension_rejection_records_the_dimensioned_arg_cause() {
    use reify_core::Severity;
    use reify_ir::Value;

    let module = compile_source_with_stdlib(FLEXURE_DIMENSION_SOURCE);
    let errors = collect_errors(&module.diagnostics);
    assert!(
        errors.is_empty(),
        "FlexDim must compile without errors: {errors:#?}"
    );

    let mut engine = Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
    engine.set_capture_undef_causes(true);
    let result = engine.eval(&module);

    let rejections: Vec<&str> = result
        .diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Error && d.code == Some(DiagnosticCode::DimensionedArgRejected)
        })
        .map(|d| d.message.as_str())
        .collect();
    let expected = [
        canonical_rejection(
            Value::length(0.2),
            &pressure_spec(),
            "prb_cantilever_beam",
            "material.youngs_modulus",
        ),
        canonical_rejection(Value::Real(0.02), &length_spec(), "prb_cantilever_beam", "length"),
    ];
    assert_eq!(
        rejections.len(),
        expected.len(),
        "one rejection per wrong cell, got {rejections:#?}"
    );
    for message in &expected {
        assert!(
            rejections.contains(&message.as_str()),
            "expected {message:?}, got {rejections:#?}"
        );
    }

    let causes = engine.undef_causes();
    for cell in ["wrong_e", "bare_len"] {
        let id = ValueCellId::new("FlexDim", cell);
        assert!(
            matches!(
                causes.get(&id),
                Some(UndefCause::OpContractFailed {
                    code: DiagnosticCode::DimensionedArgRejected,
                    ..
                })
            ),
            "{cell}: expected OpContractFailed {{ DimensionedArgRejected }}, got {:?}",
            causes.get(&id)
        );
    }

    let right = ValueCellId::new("FlexDim", "right");
    assert!(
        causes.get(&right).is_none(),
        "the correctly-spelled twin records no cause"
    );
    assert!(
        matches!(result.values.get(&right), Some(Value::Map(_))),
        "right must be a joint Map, got {:?}",
        result.values.get(&right)
    );
}

/// The message the shared reader renders for `value` at `spec`, so these tests
/// assert which builtin and argument were named without restating the wording.
fn canonical_rejection(
    value: reify_ir::Value,
    spec: &ArgSpec,
    builtin: &str,
    arg_name: &str,
) -> String {
    let Acceptance::Rejected(rejection) = accept_arg(&value, spec) else {
        unreachable!("{value:?} must be rejected at {}", spec.type_name);
    };
    rejection.message(builtin, arg_name)
}

/// Inline for the same reason as [`MASS_DIMENSION_SOURCE`].
const PLANE_DIMENSION_SOURCE: &str = "structure def PlaneDim {
  let wrong = plane_xy(2kg)
  let right = plane_xy(2mm)
}";

/// The I5 cause is recorded for ANY builtin classifier's
/// `DimensionedArgRejected`, not only the dynamics ones: a geometry builtin's
/// rejected `offset` records that code too.
#[test]
fn a_mass_plane_offset_records_the_dimensioned_arg_cause() {
    use reify_core::Severity;

    let module = compile_source_with_stdlib(PLANE_DIMENSION_SOURCE);
    let errors = collect_errors(&module.diagnostics);
    assert!(
        errors.is_empty(),
        "PlaneDim must compile without errors: {errors:#?}"
    );

    let mut engine = Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
    engine.set_capture_undef_causes(true);
    let result = engine.eval(&module);

    let rejections: Vec<&str> = result
        .diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Error && d.code == Some(DiagnosticCode::DimensionedArgRejected)
        })
        .map(|d| d.message.as_str())
        .collect();
    let mass = reify_ir::Value::Scalar {
        si_value: 2.0,
        dimension: reify_core::DimensionVector::MASS,
    };
    let expected = canonical_rejection(mass, &length_spec(), "plane_xy", "offset");
    assert_eq!(
        rejections,
        [expected.as_str()],
        "one plane_xy offset rejection"
    );

    let causes = engine.undef_causes();
    let wrong = ValueCellId::new("PlaneDim", "wrong");
    assert!(
        matches!(
            causes.get(&wrong),
            Some(UndefCause::OpContractFailed {
                code: DiagnosticCode::DimensionedArgRejected,
                ..
            })
        ),
        "expected OpContractFailed {{ DimensionedArgRejected }}, got {:?}",
        causes.get(&wrong)
    );
    let right = ValueCellId::new("PlaneDim", "right");
    assert!(
        causes.get(&right).is_none(),
        "the 2 mm twin records no cause, got {:?}",
        causes.get(&right)
    );
}
