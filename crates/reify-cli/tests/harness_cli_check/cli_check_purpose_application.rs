//! `reify check` refuses a file that applies a purpose
//! (instances-on-the-core γ₁, task #10637; PRD
//! `docs/prds/instances-on-the-core.md`, decision D5): the existing compile
//! does not check the purpose, so the file must not pass with it unchecked.

use crate::common;

/// The line `finish_check` prints when no constraint failed.
const CLEAN_SUMMARY: &str = "All constraints satisfied.";

#[test]
fn check_exits_nonzero_on_a_purpose_application() {
    let (status, stdout, stderr) = common::run_subcommand(
        "check",
        &common::fixture_path("purpose_application_needs_new_engine.ri"),
    );

    assert_eq!(
        status.code(),
        Some(1),
        "applying a purpose must make `reify check` exit exactly 1.\n\
         stdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stderr.contains("applying purpose `robust` needs the new evaluation engine"),
        "the refusal must be reported, or this test could pass for an unrelated \
         reason.\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        !stdout.contains(CLEAN_SUMMARY),
        "the file must be rejected before evaluation prints a constraint summary.\n\
         stdout: {stdout}\nstderr: {stderr}"
    );
}
