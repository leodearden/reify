// E2e tests verifying that PressureLoad flows through the elastic_static
// trampoline → solve_cantilever_fea → ElasticResult pipeline (task 4264).
//
// `extract_loads` reads both PointLoad and PressureLoad items from
// value_inputs[4] in a single pass; `assemble_box_face_pressures` assembles
// each PressureSpec's traction via apply_traction_load into the same force
// vector as PointLoad tip loads.  Both the single-case (fea_pressure_smoke.ri)
// and multi-case delegation (solve_load_cases → solve_elastic_static_trampoline)
// paths are exercised here.

use reify_core::{Diagnostic, DiagnosticCode, DimensionVector, Severity, ValueCellId};
use reify_ir::{FieldSourceKind, Value};
use reify_test_support::{make_simple_engine, parse_and_compile_with_stdlib};

// ── Fixture sources ───────────────────────────────────────────────────────────

/// Single-case pressure smoke fixture (user-facing file; include_str! pins it).
fn pressure_smoke_source() -> &'static str {
    include_str!("../../../examples/fea_pressure_smoke.ri")
}

/// Multi-case fixture: one LoadCase with a PressureLoad (mirrors the
/// TWO_CASE_SOURCE pattern from multi_case_compute_node.rs but uses
/// PressureLoad instead of PointLoad so the multi_case delegation path
/// is also exercised).
const PRESSURE_MULTI_CASE_SOURCE: &str = r#"
structure def PressureMultiCaseFixture {
    let b = box(1000mm, 100mm, 100mm)
    let lc1 = LoadCase(
        name:     "pressure_case",
        loads:    [PressureLoad(
            magnitude: 1.0e6Pa, face: face(b, "x_max"), direction: PressureDirection.Normal
        )],
        supports: [FixedSupport(target: face(b, "root"))],
    )
    let result = solve_load_cases(Steel_AISI_1045(), 1000mm, 100mm, 100mm, [lc1], ElasticOptions())
}
"#;

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Extract a named field from a `Value::StructureInstance` or `Value::Map`.
fn extract_field(val: &Value, field: &str) -> Option<Value> {
    match val {
        Value::StructureInstance(data) => data.fields.get(&field.to_string()).cloned(),
        Value::Map(m) => m.get(&Value::String(field.to_string())).cloned(),
        _ => None,
    }
}

/// Extract the `SampledField.data` vec from a named `Value::Field{Sampled}` in
/// a result. Returns the raw data vector for non-triviality assertions.
fn extract_sampled_field_data(result: &Value, field: &str) -> Vec<f64> {
    let field_val = extract_field(result, field)
        .unwrap_or_else(|| panic!("field '{}' not found in result", field));
    match &field_val {
        Value::Field { source, lambda, .. } => {
            assert!(
                matches!(source, FieldSourceKind::Sampled),
                "field '{}' source must be Sampled, got: {:?}",
                field,
                source
            );
            match lambda.as_ref() {
                Value::SampledField(sf) => sf.data.clone(),
                other => panic!(
                    "field '{}' lambda must be Value::SampledField, got: {:?}",
                    field, other
                ),
            }
        }
        other => panic!("field '{}' must be Value::Field, got: {:?}", field, other),
    }
}

// ── step-7(a): Single-case e2e ────────────────────────────────────────────────
//
// Compile `examples/fea_pressure_smoke.ri` (include_str!), eval, assert:
//   - No Error-severity diagnostics.
//   - result.converged == Bool(true).
//   - result.max_von_mises is Value::Scalar{dimension=PRESSURE, si_value finite>0}.
//   - result.displacement Sampled field has ≥1 finite non-zero sample.

/// Single-case pressure smoke: `fea_pressure_smoke.ri` produces non-trivial fields.
#[test]
fn e2e_pressure_box_produces_nontrivial_fields() {
    let source = pressure_smoke_source();
    let compiled = parse_and_compile_with_stdlib(source);

    let mut engine = make_simple_engine();
    reify_eval::compute_targets::register_compute_fns(&mut engine);

    let eval_result = engine.eval(&compiled);

    // ── (1) No Error diagnostics ─────────────────────────────────────────────
    let errors: Vec<_> = eval_result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "expected no Error diagnostics, got: {:?}",
        errors
    );

    // ── (2) Extract result cell ───────────────────────────────────────────────
    let result_cell = ValueCellId::new("FeaPressureSmoke", "result");
    let result_val = eval_result
        .values
        .get(&result_cell)
        .unwrap_or_else(|| panic!("cell FeaPressureSmoke.result not found in eval result"));

    // ── (3) converged == Bool(true) ───────────────────────────────────────────
    let converged = extract_field(result_val, "converged")
        .unwrap_or_else(|| panic!("could not extract 'converged' from result: {result_val:?}"));
    assert_eq!(
        converged,
        Value::Bool(true),
        "expected converged == Bool(true), got: {converged:?}"
    );

    // ── (4) max_von_mises is Scalar(PRESSURE), finite > 0 ────────────────────
    let mvm = extract_field(result_val, "max_von_mises")
        .unwrap_or_else(|| panic!("max_von_mises field missing from result: {result_val:?}"));
    let si_value = match &mvm {
        Value::Scalar {
            si_value,
            dimension,
        } => {
            assert_eq!(
                *dimension,
                DimensionVector::PRESSURE,
                "max_von_mises dimension must be PRESSURE, got: {dimension:?}"
            );
            *si_value
        }
        other => panic!("expected max_von_mises to be Value::Scalar, got: {other:?}"),
    };
    assert!(
        si_value.is_finite() && si_value > 0.0,
        "max_von_mises must be finite > 0 (non-trivial solve), got: {si_value}"
    );

    // ── (5) displacement Sampled field has ≥1 finite non-zero sample ──────────
    //
    // At least some nodes must carry non-zero axial displacement; all-zero
    // samples would indicate that no traction force was assembled into f.
    let disp_data = extract_sampled_field_data(result_val, "displacement");
    assert!(
        !disp_data.is_empty(),
        "displacement Sampled field data must not be empty"
    );
    let has_nonzero = disp_data.iter().any(|v| v.is_finite() && v.abs() > 1e-30);
    assert!(
        has_nonzero,
        "displacement field must have at least one finite non-zero sample \
         (all-zero indicates no load was applied); max abs = {}",
        disp_data.iter().fold(0.0_f64, |acc, &v| acc.max(v.abs()))
    );
}

// ── step-7(b): Multi-case e2e ─────────────────────────────────────────────────
//
// Inline `solve_load_cases` source with one LoadCase carrying a PressureLoad.
// Assert that the per-case ElasticResult in the `cases` Map has max_von_mises
// finite > 0 — verifying PressureLoad is picked up through the multi_case
// delegation path (multi_case.rs → solve_elastic_static_trampoline).

/// Multi-case via delegation: PressureLoad in a LoadCase produces non-trivial stress.
#[allow(clippy::mutable_key_type)] // Value contains AtomicBool; map is read-only after construction
#[test]
fn e2e_pressure_flows_through_multi_case() {
    let compiled = parse_and_compile_with_stdlib(PRESSURE_MULTI_CASE_SOURCE);

    let mut engine = make_simple_engine();
    reify_eval::compute_targets::register_compute_fns(&mut engine);

    let eval_result = engine.eval(&compiled);

    // ── (1) No Error diagnostics ─────────────────────────────────────────────
    let errors: Vec<_> = eval_result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "expected no Error diagnostics, got: {errors:?}"
    );

    // ── (2) Extract cases map ─────────────────────────────────────────────────
    let result_cell = ValueCellId::new("PressureMultiCaseFixture", "result");
    let result_val = eval_result
        .values
        .get(&result_cell)
        .unwrap_or_else(|| panic!("cell PressureMultiCaseFixture.result not found"));

    let cases_map = match result_val {
        Value::Map(outer) => match outer.get(&Value::String("cases".to_string())) {
            Some(Value::Map(inner)) => inner.clone(),
            other => panic!("result[\"cases\"] must be Value::Map, got: {other:?}"),
        },
        other => panic!(
            "solve_load_cases result must be Value::Map, got: {:?}",
            std::mem::discriminant(other)
        ),
    };
    assert_eq!(
        cases_map.len(),
        1,
        "cases map must have exactly 1 entry; got {} entries: {:?}",
        cases_map.len(),
        cases_map.keys().collect::<Vec<_>>()
    );

    // ── (3) Per-case: max_von_mises finite > 0 ───────────────────────────────
    let case_val = cases_map
        .get(&Value::String("pressure_case".to_string()))
        .unwrap_or_else(|| {
            panic!(
                "cases map must contain \"pressure_case\"; got: {:?}",
                cases_map.keys().collect::<Vec<_>>()
            )
        });

    let mvm = extract_field(case_val, "max_von_mises")
        .unwrap_or_else(|| panic!("max_von_mises missing from pressure_case: {case_val:?}"));
    let si_value = match &mvm {
        Value::Scalar { si_value, .. } => *si_value,
        other => panic!("pressure_case max_von_mises must be Value::Scalar, got: {other:?}"),
    };
    assert!(
        si_value.is_finite() && si_value > 0.0,
        "pressure_case max_von_mises must be finite > 0 (PressureLoad must flow \
         through multi_case delegation), got: {si_value}"
    );
}

// ── #7875: an inline PressureLoad reaches the solve ───────────────────────────
//
// The same beam and load as `examples/fea_pressure_smoke.ri`, once with the
// PressureLoad (and its nested `face(..)` selector) inline in the
// `solve_elastic_static` call and once let-bound. Both must hand the solver the
// identical load, so the results must be bit-identical.

const INLINE_PRESSURE_SOURCE: &str = r#"
structure def InlinePressureBeam {
    param length : Length = 1000mm
    param width  : Length = 100mm
    param height : Length = 100mm
    let material = Steel_AISI_1045()
    let mount = FixedSupport(target: face(body, "root"))
    let body = box(length, width, height)
    let result = solve_elastic_static(
        material, length, width, height,
        [PressureLoad(
            magnitude: 1.0e6Pa, face: face(body, "x_max"), direction: PressureDirection.Normal
        )],
        [mount], ElasticOptions()
    )
}
"#;

const LET_BOUND_PRESSURE_SOURCE: &str = r#"
structure def LetBoundPressureBeam {
    param length : Length = 1000mm
    param width  : Length = 100mm
    param height : Length = 100mm
    let material = Steel_AISI_1045()
    let mount = FixedSupport(target: face(body, "root"))
    let body = box(length, width, height)
    let pressure = PressureLoad(
        magnitude: 1.0e6Pa, face: face(body, "x_max"), direction: PressureDirection.Normal
    )
    let result = solve_elastic_static(
        material, length, width, height, [pressure], [mount], ElasticOptions()
    )
}
"#;

/// Eval `source`; return every eval diagnostic and `<entity>.result`.
fn eval_solve_result(source: &str, entity: &str) -> (Vec<Diagnostic>, Value) {
    let compiled = parse_and_compile_with_stdlib(source);
    let mut engine = make_simple_engine();
    reify_eval::compute_targets::register_compute_fns(&mut engine);
    let mut eval_result = engine.eval(&compiled);
    let result = eval_result
        .values
        .get(&ValueCellId::new(entity, "result"))
        .cloned()
        .unwrap_or_else(|| panic!("cell {entity}.result not found in eval result"));
    (std::mem::take(&mut eval_result.diagnostics), result)
}

#[test]
fn e2e_inline_pressure_load_in_solve_call_is_applied() {
    let (inline_diagnostics, inline) =
        eval_solve_result(INLINE_PRESSURE_SOURCE, "InlinePressureBeam");
    let (_, let_bound) = eval_solve_result(LET_BOUND_PRESSURE_SOURCE, "LetBoundPressureBeam");

    assert!(
        !inline_diagnostics
            .iter()
            .any(|d| d.code == Some(DiagnosticCode::FeaNoLoads)),
        "the inline PressureLoad must reach the solver; diagnostics: {inline_diagnostics:?}"
    );
    assert_eq!(extract_field(&inline, "converged"), Some(Value::Bool(true)));

    let inline_mvm = extract_field(&inline, "max_von_mises");
    assert!(
        matches!(inline_mvm, Some(Value::Scalar { .. })),
        "inline max_von_mises must be a Scalar, got: {inline_mvm:?}"
    );
    assert_eq!(
        inline_mvm,
        extract_field(&let_bound, "max_von_mises"),
        "identical load and inputs into the deterministic solver must give bit-identical stress"
    );

    let disp_data = extract_sampled_field_data(&inline, "displacement");
    assert!(
        disp_data.iter().any(|v| v.is_finite() && v.abs() > 1e-30),
        "inline displacement must have a finite non-zero sample (all-zero means no load)"
    );
}

// ── S15 γ #8683: the pressure-load decode's coded signal (T7) ─────────────────
//
// T6, a String direction outside the supported set, is a check-time
// ArgTypeMismatch since κ #9649: `cli_eval_pressure_load_decode.rs` and
// reify-eval's `pressure_load.rs` pin it.

/// T7: a `PressureLoad` on a face the synthetic box does not have.
fn pressure_face_unresolved_source() -> &'static str {
    include_str!("../../../tests/prd-gate/fixtures/s15_pressure_face_unresolved.ri")
}

/// Eval `source`; return every eval diagnostic and `<entity>.result`, if any.
fn eval_diagnostics_and_result(source: &str, entity: &str) -> (Vec<Diagnostic>, Option<Value>) {
    let compiled = parse_and_compile_with_stdlib(source);
    let mut engine = make_simple_engine();
    reify_eval::compute_targets::register_compute_fns(&mut engine);
    let mut eval_result = engine.eval(&compiled);
    let result = eval_result
        .values
        .get(&ValueCellId::new(entity, "result"))
        .cloned();
    (std::mem::take(&mut eval_result.diagnostics), result)
}

#[test]
fn a_pressure_face_the_box_lacks_warns_once_and_the_solve_completes() {
    let (diagnostics, result) = eval_diagnostics_and_result(
        pressure_face_unresolved_source(),
        "S15PressureFaceUnresolved",
    );
    assert!(
        !diagnostics.iter().any(|d| d.severity == Severity::Error),
        "an unresolved pressure face is a Warning, not an Error: {diagnostics:?}"
    );
    let warnings: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::FeaPressureFaceUnresolved))
        .collect();
    let [warning] = warnings.as_slice() else {
        panic!("expected exactly one FeaPressureFaceUnresolved, got {diagnostics:?}");
    };
    assert_eq!(warning.severity, Severity::Warning, "{warning:?}");
    assert!(
        warning.message.contains("PressureLoad.face"),
        "the Warning must name PressureLoad.face: {:?}",
        warning.message
    );
    let result = result.expect("the solve still produces a result");
    assert_eq!(extract_field(&result, "converged"), Some(Value::Bool(true)));
}

// ── κ #9649: Fixed pressure directions against Normal on the box (D9′) ────────

/// The beam of `INLINE_PRESSURE_SOURCE`, 1 MPa on x_max along `DIRECTION`.
/// `inward_x` makes `dir(inward_x, 0, 0)` a runtime payload that normalises to
/// exactly the inward normal. `deterministic: true` makes the bit-identity
/// comparisons below a property of the solver, not of this mesh staying below
/// the parallel-path size.
const BOX_PRESSURE_SOURCE: &str = r#"
structure def BoxPressure {
    param length : Length = 1000mm
    param width  : Length = 100mm
    param height : Length = 100mm
    param inward_x : Real = -1.0
    let material = Steel_AISI_1045()
    let mount = FixedSupport(target: face(body, "root"))
    let body = box(length, width, height)
    let pressure = PressureLoad(magnitude: 1.0e6Pa, face: face(body, "x_max"), direction: DIRECTION)
    let result = solve_elastic_static(
        material, length, width, height, [pressure], [mount],
        ElasticOptions(deterministic: true)
    )
}
"#;

/// The solve of `BOX_PRESSURE_SOURCE` with `direction`, after checking it
/// raised no Error.
fn solve_box_pressure(direction: &str) -> Value {
    let (diagnostics, result) = eval_solve_result(
        &BOX_PRESSURE_SOURCE.replace("DIRECTION", direction),
        "BoxPressure",
    );
    let errors: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{direction}: {errors:?}");
    result
}

fn bits(data: &[f64]) -> Vec<u64> {
    data.iter().map(|x| x.to_bits()).collect()
}

fn max_von_mises_bits(result: &Value) -> u64 {
    match extract_field(result, "max_von_mises") {
        Some(Value::Scalar { si_value, .. }) => si_value.to_bits(),
        other => panic!("max_von_mises must be a Scalar, got {other:?}"),
    }
}

/// D9′: `Fixed { dir }` is traction `magnitude * dir` in global coordinates.
/// The inward normal is Normal bit for bit; the outward normal pulls
/// (K u = f is linear, so its displacement opposes Normal's); a dir in the
/// face plane shears the free end along `dir`.
#[test]
fn fixed_pressure_directions_against_normal_on_a_box() {
    let normal = solve_box_pressure("PressureDirection.Normal");
    let inward = solve_box_pressure("Fixed { dir: dir(inward_x, 0, 0) }");
    let outward = solve_box_pressure("Fixed { dir: dir(1, 0, 0) }");
    let shear = solve_box_pressure("Fixed { dir: dir(0, 0, -1) }");

    let normal_u = extract_sampled_field_data(&normal, "displacement");
    assert_eq!(
        bits(&extract_sampled_field_data(&inward, "displacement")),
        bits(&normal_u),
        "Fixed along the inward normal must be Normal, bit for bit"
    );
    assert_eq!(max_von_mises_bits(&inward), max_von_mises_bits(&normal));

    let outward_u = extract_sampled_field_data(&outward, "displacement");
    let dot: f64 = outward_u.iter().zip(&normal_u).map(|(a, b)| a * b).sum();
    assert!(
        dot < 0.0,
        "an outward dir must pull against Normal: dot = {dot}"
    );

    let shear_uz: f64 = extract_sampled_field_data(&shear, "displacement")
        .chunks_exact(3)
        .map(|u| u[2])
        .sum();
    assert!(
        shear_uz < 0.0,
        "a -z traction on x_max must deflect the beam along -z, not vanish: Σuz = {shear_uz}"
    );
}
