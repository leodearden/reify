//! CLI signal for realized-world α #10154 (PRD
//! `docs/prds/v0_6/realized-world-evaluation.md` §6): a feature datum written
//! inline in a geometry op's argument resolves at the op's Realize slot.
//!
//! Each test runs `reify eval` over one of the PRD's committed baselines under
//! `tests/prd-gate/fixtures/`. The engine-level halves (the diagnostic code a
//! world-less override path carries, the cause a kernel-less evaluation
//! records) are pinned by reify-eval's `harness_engine/realized_world_slots.rs`,
//! because the CLI prints neither.

use crate::common;
use std::process::ExitStatus;

/// `reify eval` over the PRD baseline `name`, which must exist so that an
/// absence assertion over its output cannot pass vacuously.
fn eval_baseline(name: &str) -> (ExitStatus, String, String) {
    let path = common::workspace_root()
        .join("tests/prd-gate/fixtures")
        .join(name);
    assert!(
        path.exists(),
        "{} is missing; if it was renamed or relocated, update this call site",
        path.display()
    );
    common::run_subcommand("eval", &path.to_string_lossy())
}

fn error_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|line| line.starts_with("error:"))
        .collect()
}

/// The op-compile failures `reify eval` reported for `op`.
fn op_compile_errors<'s>(stderr: &'s str, op: &str) -> Vec<&'s str> {
    error_lines(stderr)
        .into_iter()
        .filter(|line| {
            line.starts_with("error: failed to compile geometry operation:") && line.contains(op)
        })
        .collect()
}

/// B1: `circular_pattern(g, cyl.axis, ..)` builds.
#[test]
fn eval_of_an_inline_axis_datum_builds_the_pattern() {
    let (status, stdout, stderr) = eval_baseline("realized_world_datum_axis_inline.ri");

    assert!(
        status.success() && error_lines(&stderr).is_empty(),
        "an inline `cyl.axis` must reach circular_pattern as an Axis\n\
         stdout: {stdout}\nstderr: {stderr}"
    );
}

/// B1 and B5: `mirror(b, top.plane)` over a let-bound face selector, and
/// `mirror(b, single(faces_by_normal(..)).plane)` whose receiver is itself a
/// member, both build.
#[test]
fn eval_of_inline_plane_datums_builds_both_mirrors() {
    let (status, stdout, stderr) = eval_baseline("realized_world_datum_plane_inline.ri");

    assert!(
        op_compile_errors(&stderr, "mirror").is_empty(),
        "both inline `.plane` datums must reach mirror as a Plane\nstderr: {stderr}"
    );
    assert!(
        status.success() && error_lines(&stderr).is_empty(),
        "the file must build cleanly\nstdout: {stdout}\nstderr: {stderr}"
    );
}

/// B4, argument form: `circular_pattern(g, ax_of(cyl), ..)`, whose datum is
/// projected inside a user fn's body, builds.
#[test]
fn eval_of_a_datum_projected_in_a_user_fn_argument_builds_the_pattern() {
    let (_, _, stderr) = eval_baseline("realized_world_datum_user_fn.ri");

    assert!(
        op_compile_errors(&stderr, "circular_pattern").is_empty(),
        "`ax_of(cyl)` must reach circular_pattern as an Axis\nstderr: {stderr}"
    );
}

/// B6, the floor: the unselected `cyl.axis` branch of
/// `if false then cyl.axis else axis_z(..)` is never evaluated, so it raises
/// no diagnostic.
#[test]
fn eval_of_an_unselected_datum_branch_raises_no_diagnostic() {
    let (status, stdout, stderr) = eval_baseline("realized_world_guarded_branch.ri");

    let raised: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("error:") || line.starts_with("warning:"))
        .collect();
    assert!(
        status.success() && raised.is_empty(),
        "the guarded branch must build with no error or warning\n\
         stdout: {stdout}\nstderr: {stderr}"
    );
}

/// B17: the default `Inner` instance's inline `ref_cyl.axis` builds, while the
/// param-overridden `Outer.a`, whose re-realization has no realized world,
/// stays a loud per-instance error.
#[test]
fn eval_of_an_overridden_instance_datum_builds_the_default_and_fails_the_override() {
    let (status, _, stderr) = eval_baseline("realized_world_override_instance_datum.ri");

    assert!(
        op_compile_errors(&stderr, "circular_pattern").is_empty(),
        "the default Inner instance's pattern must build\nstderr: {stderr}"
    );
    assert!(
        error_lines(&stderr).iter().any(|line| line
            .starts_with("error: per-instance re-realization compile error for Outer.a.body")),
        "the overridden instance must still fail, naming the instance\nstderr: {stderr}"
    );
    assert!(
        !status.success(),
        "the overridden instance's error must fail the evaluation\nstderr: {stderr}"
    );
}
