//! SIR-β-load (task 3544) — `PressureLoad` structure-def boundary tests.
//!
//! Mirrors the wave-1 pattern in `structure_instance_e2e.rs` for the
//! wave-2 `PressureLoad` migration from the name-dispatched `pressure_load`
//! builtin to a stdlib `structure def PressureLoad : Load { ... }`.
//!
//! PRD reference: `docs/prds/v0_3/structure-instance-runtime.md` §8 Phase 2.
//!
//! Tests are ordered RED (step-1, all failing before the structure def
//! is declared in step-2) → GREEN (after step-2 lands the def in
//! `crates/reify-compiler/stdlib/fea_multi_case.ri`).

#![allow(clippy::mutable_key_type)]

use reify_core::{DiagnosticCode, DimensionVector, Severity, ValueCellId};
use reify_ir::{PersistentMap, UnitVec3, Value};
use reify_test_support::{
    collect_errors, compile_source_with_stdlib, make_simple_engine, parse_and_compile_with_stdlib,
};

/// `PersistentMap<String, Value>::get` is keyed by `&String`; this lets the
/// scenarios index `StructureInstance.fields` with a string literal.
fn field<'a>(m: &'a PersistentMap<String, Value>, k: &str) -> Option<&'a Value> {
    m.get(&k.to_string())
}

// ── SIR-β-load step-1 (RED) → step-2 (GREEN) tests ──────────────────────────

/// task 3544 step-1: bare `PressureLoad()` constructor lowers to a
/// `Value::StructureInstance` whose `type_name` is `"PressureLoad"` and whose
/// fields carry the three declared defaults: `direction =
/// PressureDirection.Normal` (κ #9649),
/// `face = none` (Option<FaceSelector> = none — task 4370), `magnitude = 0Pa`.
///
/// RED before step-2 declares `structure def PressureLoad : Load { ... }` in
/// `crates/reify-compiler/stdlib/fea_multi_case.ri`; source-level `PressureLoad(...)`
/// currently falls through to `Value::Undef` (unknown-name path).
#[test]
fn pressure_load_in_source_lowers_to_structure_instance() {
    const SOURCE: &str = r#"
structure def PressureLoadFixture {
    let pressure = PressureLoad()
}
"#;

    let compiled = parse_and_compile_with_stdlib(SOURCE);
    let mut engine = make_simple_engine();
    let result = engine.eval(&compiled);

    let id = ValueCellId::new("PressureLoadFixture", "pressure");
    let pressure = result
        .values
        .get(&id)
        .unwrap_or_else(|| panic!("PressureLoadFixture.pressure cell missing from eval result"));

    match pressure {
        Value::StructureInstance(data) => {
            assert_eq!(
                data.type_name, "PressureLoad",
                "expected type_name=\"PressureLoad\" (the wave-2 SIR-β-load stdlib \
                 structure_def), got {:?}",
                data.type_name
            );
            // direction default = PressureDirection.Normal
            assert_eq!(
                field(&data.fields, "direction"),
                Some(&Value::enum_unit("PressureDirection", "Normal")),
                "PressureLoad.direction default must be PressureDirection.Normal; fields: {:?}",
                data.fields
            );
            // face default = none (Option<FaceSelector> = none — task 4370
            // migrates PressureLoad.face from String to Option<FaceSelector>)
            assert_eq!(
                field(&data.fields, "face"),
                Some(&Value::Option(None)),
                "PressureLoad.face default must be none (Value::Option(None)); fields: {:?}",
                data.fields
            );
            // magnitude default = 0Pa
            assert_eq!(
                field(&data.fields, "magnitude"),
                Some(&Value::Scalar {
                    si_value: 0.0,
                    dimension: DimensionVector::PRESSURE,
                }),
                "PressureLoad.magnitude default must be 0Pa; fields: {:?}",
                data.fields
            );
        }
        other => panic!(
            "expected Value::StructureInstance for PressureLoadFixture.pressure — \
             got {other:?}"
        ),
    }
}

/// task 3544 step-1: member-access chain `self.pressure.direction` reads
/// through the `PressureLoad` structure instance and resolves to
/// `PressureDirection.Normal` (the default declared in the structure def).
#[test]
fn pressure_load_member_access_direction() {
    const SOURCE: &str = r#"
structure def PressureLoadAccess {
    let pressure  = PressureLoad()
    let direction = self.pressure.direction
}
"#;

    let compiled = parse_and_compile_with_stdlib(SOURCE);
    let mut engine = make_simple_engine();
    let result = engine.eval(&compiled);

    let id = ValueCellId::new("PressureLoadAccess", "direction");
    let dir = result
        .values
        .get(&id)
        .unwrap_or_else(|| panic!("PressureLoadAccess.direction cell missing from eval result"));

    assert_eq!(
        dir,
        &Value::enum_unit("PressureDirection", "Normal"),
        "self.pressure.direction must resolve to PressureDirection.Normal; got {dir:?}"
    );
}

/// B21 (κ #9649): a `Fixed` pressure direction carries a runtime `Direction`
/// payload, here a frame's z axis.
#[test]
fn a_fixed_pressure_direction_carries_a_runtime_direction_payload() {
    const SOURCE: &str = r#"
structure def FixedPressure {
    let frame = frame_at(point3(0mm, 0mm, 0mm), dir(1, 0, 0), dir(0, 0, 1))
    let pressure = PressureLoad(direction: Fixed { dir: frame.z })
}
"#;

    let compiled = parse_and_compile_with_stdlib(SOURCE);
    let mut engine = make_simple_engine();
    let result = engine.eval(&compiled);

    let id = ValueCellId::new("FixedPressure", "pressure");
    let Some(Value::StructureInstance(data)) = result.values.get(&id) else {
        panic!(
            "FixedPressure.pressure must be a StructureInstance, got {:?}",
            result.values.get(&id)
        );
    };
    let up = UnitVec3::from_vector([0.0, 0.0, 1.0]).expect("a unit axis");
    assert_eq!(
        field(&data.fields, "direction"),
        Some(&Value::Enum {
            type_name: "PressureDirection".to_string(),
            variant: "Fixed".to_string(),
            payload: vec![("dir".to_string(), Value::Direction(up))],
        }),
        "fields: {:?}",
        data.fields
    );
}

/// B21 (κ #9649): the retired String spelling is a check-time type error
/// naming the enum, not an eval-time decode failure.
#[test]
fn a_string_pressure_direction_is_a_check_error() {
    const SOURCE: &str = r#"
structure def StringPressure {
    let pressure = PressureLoad(direction: "normal")
}
"#;

    let compiled = compile_source_with_stdlib(SOURCE);
    let errors = collect_errors(&compiled.diagnostics);
    let [error] = errors.as_slice() else {
        panic!("expected exactly one Error, got {errors:?}");
    };
    assert_eq!(
        error.code,
        Some(DiagnosticCode::ArgTypeMismatch),
        "{error:?}"
    );
    assert!(
        error.message.contains("PressureDirection"),
        "the Error must name PressureDirection: {:?}",
        error.message
    );
}

/// The dotted `PressureDirection.Normal` spelling checks clean.
#[test]
fn a_dotted_normal_pressure_direction_checks_clean() {
    const SOURCE: &str = r#"
structure def DottedPressure {
    let pressure = PressureLoad(direction: PressureDirection.Normal)
}
"#;

    let compiled = compile_source_with_stdlib(SOURCE);
    let errors = collect_errors(&compiled.diagnostics);
    assert!(errors.is_empty(), "got errors: {errors:?}");
}

/// task 3544 step-1: member-access chain `self.pressure.magnitude` reads
/// through the `PressureLoad` structure instance and resolves to
/// `0Pa` (the default declared in the structure def).
#[test]
fn pressure_load_member_access_magnitude() {
    const SOURCE: &str = r#"
structure def PressureLoadMag {
    let pressure  = PressureLoad()
    let magnitude = self.pressure.magnitude
}
"#;

    let compiled = parse_and_compile_with_stdlib(SOURCE);
    let mut engine = make_simple_engine();
    let result = engine.eval(&compiled);

    let id = ValueCellId::new("PressureLoadMag", "magnitude");
    let mag = result
        .values
        .get(&id)
        .unwrap_or_else(|| panic!("PressureLoadMag.magnitude cell missing from eval result"));

    assert_eq!(
        mag,
        &Value::Scalar {
            si_value: 0.0,
            dimension: DimensionVector::PRESSURE,
        },
        "self.pressure.magnitude must resolve to 0Pa; got {mag:?}"
    );
}

/// task 3544 step-1: trait-typed param admission — `param load : Load = PressureLoad()`
/// compiles without any Error-severity diagnostics, confirming that `PressureLoad`
/// nominally conforms to `trait Load` after the Load trait body is relaxed to an
/// empty marker in step-2.
///
/// This is the regression guard for the Load trait relaxation (design-decision-1
/// in `.task/plan.json`): PointLoad must still conform (it declares `force` +
/// `point` explicitly), and PressureLoad must now also conform.
#[test]
fn trait_typed_param_admits_pressure_load() {
    const SOURCE: &str = r#"
structure def LoadHolder {
    param load : Load = PressureLoad()
}
"#;

    let compiled = compile_source_with_stdlib(SOURCE);
    let errors = collect_errors(&compiled.diagnostics);
    assert!(
        errors.is_empty(),
        "PressureLoad must be admitted for a Load-typed param without Error \
         diagnostics (nominal conformance after empty-marker Load trait relaxation); \
         got errors: {errors:?}"
    );
}

/// task 3544 amendment — non-conforming structure rejected for a Load-typed param.
///
/// Negative companion to `trait_typed_param_admits_pressure_load`: confirms that
/// the empty-marker `trait Load { }` relaxation does NOT disable trait identity
/// enforcement.  Only structures that declare `: Load` (e.g. PressureLoad,
/// PointLoad) can fill a `: Load`-typed slot; a plain structure that omits the
/// conformance declaration must produce a "does not conform to trait" diagnostic.
///
/// Without this guard the positive test above cannot distinguish "nominal
/// conformance works" from "the trait constraint is silently ignored entirely".
#[test]
fn trait_typed_param_rejects_non_load_structure() {
    const SOURCE: &str = r#"
structure def NotALoad {
    param value : Real = 0.0
}
structure def LoadConsumer {
    param load : Load
}
structure def BadUsage {
    sub consumer = LoadConsumer(load: NotALoad())
}
"#;

    let compiled = compile_source_with_stdlib(SOURCE);
    // Ctor-site trait conformance (the `sub =` path) emits at the
    // CTOR_FIELD_CONFORMANCE_SEVERITY knob. Task 5302 α downgraded that knob to
    // Warning and this filter moved off `collect_errors` to match; task 5306 δ
    // flipped it back to Error, so this reverts to the pre-5302 form. The
    // diagnostic's code and message were unchanged by both moves.
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors
            .iter()
            .any(|d| d.message.contains("does not conform to trait") && d.message.contains("Load")),
        "NotALoad must be rejected for a Load-typed param with a 'does not conform \
         to trait Load' error (empty-marker trait still enforces nominal identity); \
         got errors: {errors:?}"
    );
}
