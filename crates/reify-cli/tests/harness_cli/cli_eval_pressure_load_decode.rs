//! CLI signals for S15 γ #8683 (docs/prds/v0_6/trampoline-decode-and-result-build.md):
//! the elastic solve's pressure-load decode, seen through the CLI's exit code.
//!
//! T6: since κ #9649 `PressureLoad.direction` is a `PressureDirection` enum,
//! so `PressureLoad(direction: "tangential")` fails `reify check` and `reify
//! eval` alike with exit 1, naming `PressureDirection`. No cell prints past a
//! compile error, so that type name is the discriminator. T7: a `PressureLoad`
//! on `face(body, "nonexistent")` exits 0 and warns, naming
//! `PressureLoad.face`; that test also requires the fixture's `material` cell
//! on stdout, so its exit code cannot come from a compile that never
//! evaluated. Both fixtures carry the strict std-import header.

use crate::common;

const DIRECTION_UNKNOWN: &str = "tests/prd-gate/fixtures/s15_pressure_direction_unknown.ri";
const FACE_UNRESOLVED: &str = "tests/prd-gate/fixtures/s15_pressure_face_unresolved.ri";

fn run(verb: &str, fixture: &str) -> (std::process::ExitStatus, String, String) {
    let path = common::workspace_root().join(fixture);
    common::run_subcommand(verb, &path.to_string_lossy())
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
fn a_string_pressure_direction_fails_check_and_eval() {
    for verb in ["check", "eval"] {
        let (status, stdout, stderr) = run(verb, DIRECTION_UNKNOWN);
        assert_eq!(
            status.code(),
            Some(1),
            "reify {verb} should exit 1 for {DIRECTION_UNKNOWN}\nstdout: {stdout}\nstderr: {stderr}"
        );
        for named in ["PressureDirection", "direction"] {
            assert!(
                stderr.contains(named),
                "reify {verb}: stderr should name {named}\nstderr: {stderr}"
            );
        }
    }
}

#[test]
fn eval_warns_for_a_pressure_face_the_box_lacks_and_exits_0() {
    let (status, stdout, stderr) = run("eval", FACE_UNRESOLVED);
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
