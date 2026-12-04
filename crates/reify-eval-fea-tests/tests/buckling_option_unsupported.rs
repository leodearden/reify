//! W_BucklingOptionUnsupported diagnostics from `solve_buckling_trampoline`
//! (task 4149), and the `BucklingOptions` decode they sit behind (S15 β #8679).
//!
//! The trampoline emits a `W_BucklingOptionUnsupported` Warning for each
//! declared-but-not-yet-honored BucklingOptions param whose value differs from
//! its declared default:
//!   - `mode`       default: `"shift_invert"` — `"dense"` and `"lanczos_no_shift"` warn
//!   - `sigma`      default: `0.0`             — any non-zero value warns
//!   - `auto_dense` default: `true`            — `false` warns
//!
//! A `mode` outside the declared set, or an absent declared param, is not a
//! warning but a refused solve (`ComputeInputMalformed`).
//!
//! # Design
//!
//! Reuses the tiny-geometry harness from `buckling_element_order_dispatch.rs`
//! (lz=1mm, lx=ly=10mm, n_modes=1, a 1 N load, no supports) which runs in debug CI
//! without a release gate (~486 DOFs P1). Options are `BucklingOptions()`
//! evaluated from the `.ri`, so no declared default is restated here.

use reify_core::{DiagnosticCode, DimensionVector, Severity};
use reify_eval::{CancellationHandle, ComputeOutcome, RealizationReadHandle};
use reify_ir::{OpaqueState, PersistentMap, StructureInstanceData, StructureTypeId, Value};
use reify_test_support::stdlib_defaults::{stdlib_default_instance, with_fields, without_field};

// ── helpers ───────────────────────────────────────────────────────────────────

fn make_steel_material() -> Value {
    let fields: PersistentMap<String, Value> = [
        (
            "youngs_modulus".to_string(),
            Value::Scalar {
                si_value: 205.0e9,
                dimension: DimensionVector::PRESSURE,
            },
        ),
        ("poisson_ratio".to_string(), Value::Real(0.3)),
    ]
    .into_iter()
    .collect();
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "ElasticMaterial".to_string(),
        version: 1,
        fields,
    }))
}

fn make_scalar_length(si_value: f64) -> Value {
    Value::Scalar {
        si_value,
        dimension: DimensionVector::LENGTH,
    }
}

/// One `PointLoad` of 1 N along −Z: the reference load λ scales, so λ reads
/// as the critical load in newtons.
fn unit_point_load_list() -> Value {
    let fields: reify_ir::PersistentMap<String, Value> = [
        (
            "force".to_string(),
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::FORCE,
            },
        ),
        (
            "direction".to_string(),
            reify_test_support::values::direction_val(0.0, 0.0, -1.0),
        ),
    ]
    .into_iter()
    .collect();
    Value::List(vec![Value::StructureInstance(Box::new(
        reify_ir::StructureInstanceData {
            type_id: reify_ir::StructureTypeId(u32::MAX),
            type_name: "PointLoad".to_string(),
            version: 1,
            fields,
        },
    ))])
}

/// Run the trampoline on the tiny geometry (lz=1mm, lx=ly=10mm) with the given
/// BucklingOptions value, under a 1 N reference load.
fn run_trampoline_with_opts(opts: Value) -> ComputeOutcome {
    let no_realization: &[RealizationReadHandle] = &[];
    let no_warm_state: Option<&OpaqueState> = None;

    let value_inputs = vec![
        make_steel_material(),
        make_scalar_length(0.001), // length (lz) = 1 mm
        make_scalar_length(0.01),  // width  (lx) = 10 mm
        make_scalar_length(0.01),  // height (ly) = 10 mm
        unit_point_load_list(),    // loads  — one 1 N PointLoad
        Value::List(vec![]),       // supports — pin-pin (empty → trampoline default)
        opts,
    ];

    reify_eval::compute_targets::buckling::solve_buckling_trampoline(
        &value_inputs,
        no_realization,
        &Value::Undef,
        no_warm_state,
        &CancellationHandle::new(),
    )
}

/// `BucklingOptions()` evaluated from the `.ri`, with the tiny harness's
/// solve knobs (`n_modes: 1`, `tol: 1e-4`, `max_iters: 500`), then `overrides`.
fn declared_buckling_options(overrides: &[(&str, Value)]) -> Value {
    let harness = with_fields(
        stdlib_default_instance("BucklingOptions"),
        &[
            ("n_modes", Value::Int(1)),
            ("tol", Value::Real(1e-4)),
            ("max_iters", Value::Int(500)),
        ],
    );
    with_fields(harness, overrides)
}

/// Assert `outcome` failed with exactly one `ComputeInputMalformed` Error
/// whose message contains `needle`.
fn assert_malformed(outcome: ComputeOutcome, needle: &str) {
    let ComputeOutcome::Failed { diagnostics, .. } = outcome else {
        panic!("expected ComputeOutcome::Failed naming {needle}, got: {outcome:?}");
    };
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected exactly one diagnostic naming {needle}, got: {diagnostics:?}");
    };
    assert_eq!(diagnostic.severity, Severity::Error, "{diagnostic:?}");
    assert_eq!(
        diagnostic.code,
        Some(DiagnosticCode::ComputeInputMalformed),
        "{diagnostic:?}"
    );
    assert!(
        diagnostic.message.contains(needle),
        "the message must contain {needle:?}: {:?}",
        diagnostic.message
    );
}

/// Extract the `W_BucklingOptionUnsupported` diagnostics from a completed outcome.
fn extract_unsupported_diags(outcome: ComputeOutcome) -> Vec<reify_core::Diagnostic> {
    let diagnostics = match outcome {
        ComputeOutcome::Completed { diagnostics, .. } => diagnostics,
        other => panic!("expected ComputeOutcome::Completed, got: {:?}", other),
    };
    diagnostics
        .into_iter()
        .filter(|d| d.code == Some(DiagnosticCode::BucklingOptionUnsupported))
        .collect()
}

// ── tests ─────────────────────────────────────────────────────────────────────

/// (a) The declared defaults → zero W_BucklingOptionUnsupported diagnostics: the
/// happy-path baseline.
#[test]
fn buckling_option_unsupported_defaults_no_diagnostic() {
    let opts = declared_buckling_options(&[]);
    let diags = extract_unsupported_diags(run_trampoline_with_opts(opts));
    assert!(
        diags.is_empty(),
        "expected zero W_BucklingOptionUnsupported for default options, got: {:?}",
        diags
    );
}

/// (b) `mode: "bogus"` is not a mode the `.ri` declares, so the solve is
/// refused naming the field and the three it does declare. An unknown variant
/// is never a fallthrough (PRD C1 inv 4): before S15 β it solved as
/// `"shift_invert"` under a W_BucklingOptionUnsupported warning.
#[test]
fn buckling_option_mode_bogus_fails_as_an_unknown_variant() {
    let opts = declared_buckling_options(&[("mode", Value::String("bogus".to_string()))]);
    assert_malformed(
        run_trampoline_with_opts(opts),
        "solve_buckling_trampoline: BucklingOptions.mode: unknown variant \"bogus\", \
         expected one of shift_invert, dense, lanczos_no_shift",
    );
}

/// A hand-built `BucklingOptions` without `element_order` is refused naming
/// it, never solved as P1.
#[test]
fn buckling_options_without_element_order_fails_naming_it() {
    let opts = without_field(declared_buckling_options(&[]), "element_order");
    assert_malformed(
        run_trampoline_with_opts(opts),
        "solve_buckling_trampoline: BucklingOptions.element_order: missing",
    );
}

/// (b2) `mode: "dense"` (non-default, IN allowlist but still silently dropped) →
/// exactly one Warning whose message contains "mode".
///
/// This is the honest case: even a valid-sounding mode string has no effect today,
/// so the user deserves to know.
#[test]
fn buckling_option_unsupported_mode_dense_emits_one_warning() {
    let opts = declared_buckling_options(&[("mode", Value::String("dense".to_string()))]);
    let diags = extract_unsupported_diags(run_trampoline_with_opts(opts));
    assert_eq!(
        diags.len(),
        1,
        "expected exactly 1 W_BucklingOptionUnsupported for mode:dense, got: {:?}",
        diags
    );
    assert!(
        diags[0].message.contains("mode"),
        "expected message to contain 'mode', got: {:?}",
        diags[0].message
    );
}

/// (c) `sigma: 1.5` (non-zero `Value::Real`) → exactly one Warning whose message
/// contains "sigma".
#[test]
fn buckling_option_unsupported_sigma_nonzero_emits_one_warning() {
    let opts = declared_buckling_options(&[("sigma", Value::Real(1.5))]);
    let diags = extract_unsupported_diags(run_trampoline_with_opts(opts));
    assert_eq!(
        diags.len(),
        1,
        "expected exactly 1 W_BucklingOptionUnsupported for sigma:1.5, got: {:?}",
        diags
    );
    assert_eq!(diags[0].severity, Severity::Warning);
    assert!(
        diags[0].message.contains("sigma"),
        "expected message to contain 'sigma', got: {:?}",
        diags[0].message
    );
}

/// (c2) `sigma: Value::Int(2)` — integer literal for a `Real` field — → exactly one
/// Warning whose message contains "sigma".
///
/// The DSL declares `sigma` as `Real`, but the eval pipeline may materialise an
/// integer literal like `sigma: 2` as `Value::Int`.  The helper must catch this so
/// a non-default integer sigma cannot silently bypass the warning.
#[test]
fn buckling_option_unsupported_sigma_int_nonzero_emits_one_warning() {
    let opts = declared_buckling_options(&[("sigma", Value::Int(2))]);
    let diags = extract_unsupported_diags(run_trampoline_with_opts(opts));
    assert_eq!(
        diags.len(),
        1,
        "expected exactly 1 W_BucklingOptionUnsupported for sigma:Int(2), got: {:?}",
        diags
    );
    assert_eq!(diags[0].severity, Severity::Warning);
    assert!(
        diags[0].message.contains("sigma"),
        "expected message to contain 'sigma', got: {:?}",
        diags[0].message
    );
}

/// (d) `auto_dense: false` (non-default Bool) → exactly one Warning whose message
/// contains "auto_dense".
#[test]
fn buckling_option_unsupported_auto_dense_false_emits_one_warning() {
    let opts = declared_buckling_options(&[("auto_dense", Value::Bool(false))]);
    let diags = extract_unsupported_diags(run_trampoline_with_opts(opts));
    assert_eq!(
        diags.len(),
        1,
        "expected exactly 1 W_BucklingOptionUnsupported for auto_dense:false, got: {:?}",
        diags
    );
    assert_eq!(diags[0].severity, Severity::Warning);
    assert!(
        diags[0].message.contains("auto_dense"),
        "expected message to contain 'auto_dense', got: {:?}",
        diags[0].message
    );
}

/// (e) All three non-default → exactly three W_BucklingOptionUnsupported Warnings.
///
/// One per unsupported param; no deduplication.
#[test]
fn buckling_option_unsupported_all_three_nondefault_emits_three_warnings() {
    let opts = declared_buckling_options(&[
        ("mode", Value::String("dense".to_string())),
        ("sigma", Value::Real(-1.0)),
        ("auto_dense", Value::Bool(false)),
    ]);
    let diags = extract_unsupported_diags(run_trampoline_with_opts(opts));
    assert_eq!(
        diags.len(),
        3,
        "expected exactly 3 W_BucklingOptionUnsupported (one per non-default param), got: {:?}",
        diags
    );
    for d in &diags {
        assert_eq!(
            d.severity,
            Severity::Warning,
            "all unsupported-option diagnostics must be Warning, got: {:?}",
            d
        );
    }
}

/// (f) Default-valued explicit fields → zero W_BucklingOptionUnsupported diagnostics.
///
/// Supplying the default explicitly must NOT trigger warnings — only non-default
/// values fire the diagnostic.
#[test]
fn buckling_option_unsupported_explicit_defaults_no_diagnostic() {
    let opts = declared_buckling_options(&[
        ("mode", Value::String("shift_invert".to_string())),
        ("sigma", Value::Real(0.0)),
        ("auto_dense", Value::Bool(true)),
    ]);
    let diags = extract_unsupported_diags(run_trampoline_with_opts(opts));
    assert!(
        diags.is_empty(),
        "expected zero W_BucklingOptionUnsupported for explicit default values, got: {:?}",
        diags
    );
}
