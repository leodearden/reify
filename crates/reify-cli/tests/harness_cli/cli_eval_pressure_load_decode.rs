//! CLI signals for S15 γ #8683 (docs/prds/v0_6/trampoline-decode-and-result-build.md):
//! the elastic solve's pressure-load decode, seen through `reify eval`'s exit code.
//!
//! T6: a `PressureLoad(direction: "tangential")` exits 1, naming
//! `PressureLoad.direction`. T7: a `PressureLoad` on `face(body, "nonexistent")`
//! exits 0 and warns, naming `PressureLoad.face`. Both fixtures carry the strict
//! std-import header; each test also requires the fixture's `material` cell on
//! stdout, so neither exit code can come from a compile that never evaluated.

use crate::common;

const DIRECTION_UNKNOWN: &str = "tests/prd-gate/fixtures/s15_pressure_direction_unknown.ri";
const FACE_UNRESOLVED: &str = "tests/prd-gate/fixtures/s15_pressure_face_unresolved.ri";

fn eval(fixture: &str) -> (std::process::ExitStatus, String, String) {
    let path = common::workspace_root().join(fixture);
    common::run_subcommand("eval", &path.to_string_lossy())
}

/// The fixture compiled and evaluated: its `entity.material` cell printed.
fn assert_evaluated(fixture: &str, entity: &str, stdout: &str, stderr: &str) {
    let cell = format!("{entity}.material = ");
    assert!(
        stdout.lines().any(|line| line.starts_with(&cell)),
        "{fixture} must compile and evaluate (std imports included)\nstdout: {stdout}\nstderr: {stderr}"
    );
}

#[test]
fn eval_fails_an_unknown_pressure_direction() {
    let (status, stdout, stderr) = eval(DIRECTION_UNKNOWN);
    assert_evaluated(DIRECTION_UNKNOWN, "S15PressureDirectionUnknown", &stdout, &stderr);
    assert_eq!(
        status.code(),
        Some(1),
        "reify eval should exit 1 for {DIRECTION_UNKNOWN}\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stderr.contains("PressureLoad.direction"),
        "stderr should name PressureLoad.direction\nstderr: {stderr}"
    );
}

#[test]
fn eval_warns_for_a_pressure_face_the_box_lacks_and_exits_0() {
    let (status, stdout, stderr) = eval(FACE_UNRESOLVED);
    assert_evaluated(FACE_UNRESOLVED, "S15PressureFaceUnresolved", &stdout, &stderr);
    assert!(
        status.success(),
        "reify eval should exit 0 for {FACE_UNRESOLVED}\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stderr.contains("PressureLoad.face"),
        "stderr should carry the warning naming PressureLoad.face\nstderr: {stderr}"
    );
}
