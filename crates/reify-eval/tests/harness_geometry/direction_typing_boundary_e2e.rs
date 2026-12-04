//! The direction-typing producer→decoder boundary (`docs/prds/v0_6/direction-typing.md`
//! §6 B4, B5; task 9651): committed prd-gate fixtures, evaluated on a
//! kernel-less engine, feed their cells through the public `reify_ir`
//! decoders.

use std::path::Path;

use reify_ir::{Value, decode_direction, frame_basis};
use reify_test_support::{
    assert_no_eval_errors, cell_value, compile_source_named, errors_only, make_engine,
    workspace_root::workspace_root,
};

const B04: &str = "tests/prd-gate/fixtures/direction_b04_stdlib_datum_directions.ri";
const B05: &str = "tests/prd-gate/fixtures/direction_b05_frame_at_basis.ri";

/// α's `frame_basis_rows_are_orthonormal` bound, which `frame_basis` meets over
/// random quaternions.
const ORTHONORMAL_TOL: f64 = 1e-12;

/// The committed fixture at the workspace-relative `fixture`, compiled under
/// its basename (its `module` line) and evaluated with no error.
fn evaluate(fixture: &str) -> reify_eval::EvalResult {
    let path = workspace_root().join(fixture);
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{} must exist: {e}", path.display()));
    let stem = Path::new(fixture)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .expect("fixture paths end in a UTF-8 <name>.ri");
    let compiled = compile_source_named(&source, stem);
    let errors = errors_only(&compiled);
    assert!(errors.is_empty(), "{fixture} must compile: {errors:?}");
    let result = make_engine().eval(&compiled);
    assert_no_eval_errors(&result);
    result
}

#[track_caller]
fn decoded(value: &Value) -> [f64; 3] {
    decode_direction(value)
        .unwrap_or_else(|e| panic!("{value:?} must decode as a Direction: {e}"))
        .components()
}

/// B4 (C9): each stdlib datum carries a `Value::Direction`, and its `.dir` /
/// `.normal` projection decodes to the same unit direction.
#[test]
fn b04_stdlib_datums_carry_decodable_directions() {
    let result = evaluate(B04);
    for (datum, projection, expected) in [
        ("ax", "axd", [0.0, 1.0, 0.0]),
        ("pl", "pln", [0.0, 0.0, 1.0]),
        ("xa", "xad", [1.0, 0.0, 0.0]),
    ] {
        let inner = match cell_value(&result, "B04", datum) {
            Value::Axis { direction, .. } => *direction,
            Value::Plane { normal, .. } => *normal,
            other => panic!("B04.{datum} must be an Axis or Plane, got {other:?}"),
        };
        assert_eq!(decoded(&inner), expected, "B04.{datum}'s inner direction");
        assert_eq!(
            decoded(&cell_value(&result, "B04", projection)),
            expected,
            "B04.{projection}"
        );
    }
}

/// B5 (C8): every `frame_at` basis decodes to orthonormal rows, on the
/// identity frame and on frames built from non-basis Directions.
#[test]
fn b05_frame_at_bases_are_orthonormal() {
    let result = evaluate(B05);
    assert_eq!(decoded(&cell_value(&result, "B05", "y")), [0.0, 1.0, 0.0]);

    for frame in ["ident", "skew_a", "skew_b"] {
        let value = cell_value(&result, "B05", frame);
        let rows = frame_basis(&value)
            .unwrap_or_else(|e| panic!("B05.{frame} must decode as a frame: {e}"));
        for (i, row) in rows.iter().enumerate() {
            let norm = row.iter().map(|c| c * c).sum::<f64>().sqrt();
            assert!(
                (norm - 1.0).abs() <= ORTHONORMAL_TOL,
                "B05.{frame} row {i} has norm {norm}: {rows:?}"
            );
        }
        for (i, j) in [(0, 1), (0, 2), (1, 2)] {
            let dot: f64 = rows[i].iter().zip(&rows[j]).map(|(a, b)| a * b).sum();
            assert!(
                dot.abs() <= ORTHONORMAL_TOL,
                "B05.{frame} rows {i} and {j} have dot {dot}: {rows:?}"
            );
        }
    }
}
