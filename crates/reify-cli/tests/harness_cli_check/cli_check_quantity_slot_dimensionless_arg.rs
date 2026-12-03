//! `reify check` on a dimensionless vector at a dimensioned quantity slot (task 9568,
//! V2): rejected at every site. The rule lives in crates/reify-core/src/ty.rs,
//! "Point / Vector quantity-slot convention".

use crate::common;

fn check_fixture(name: &str) -> (std::process::ExitStatus, String) {
    let (status, _stdout, stderr) = common::run_subcommand("check", &common::fixture_path(name));
    (status, stderr)
}

#[test]
fn ctor_arg_and_param_default_are_rejected() {
    let (status, stderr) = check_fixture("quantity_slot_dimensionless_ctor_and_default.ri");
    assert!(!status.success(), "check must fail; stderr: {stderr}");
    for slot in ["ctor_axis", "default_axis"] {
        let expected = format!(
            "argument '{slot}' has quantity 'Int' but param '{slot}' requires quantity 'Scalar[m]'"
        );
        assert!(
            stderr.contains(&expected),
            "stderr must contain {expected:?}; stderr: {stderr}"
        );
    }
}

#[test]
fn fn_arg_is_rejected_by_overload_resolution() {
    let (status, stderr) = check_fixture("quantity_slot_dimensionless_fn_arg.ri");
    assert!(!status.success(), "check must fail; stderr: {stderr}");
    assert!(
        stderr.contains("no matching overload for f(Vector3<Int>)"),
        "stderr must name the unmatched overload; stderr: {stderr}"
    );
}
