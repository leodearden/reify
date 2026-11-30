//! CLI signal for realized-world α #10154 (PRD
//! `docs/prds/v0_6/realized-world-evaluation.md` §6): a feature datum written
//! inline in a geometry op's argument resolves at the op's Realize slot, and a
//! let-bound or derived one at its cell's HydrateCell slot.
//!
//! Each test runs `reify eval` over one of the PRD's committed baselines under
//! `tests/prd-gate/fixtures/`. The engine-level halves (the diagnostic code a
//! world-less override path carries, the cause a kernel-less evaluation
//! records) are pinned by reify-eval's
//! `harness_kernel_realization/realized_world_slots.rs`,
//! because the CLI prints neither.

use crate::common;
use std::process::ExitStatus;

/// `reify eval` over the PRD baseline at the workspace-relative `fixture`,
/// which must exist so that an absence assertion over its output cannot pass
/// vacuously.
fn eval_baseline(fixture: &str) -> (ExitStatus, String, String) {
    let path = common::workspace_root().join(fixture);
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
    let (status, stdout, stderr) =
        eval_baseline("tests/prd-gate/fixtures/realized_world_datum_axis_inline.ri");

    assert!(
        status.success() && error_lines(&stderr).is_empty(),
        "an inline `cyl.axis` must reach circular_pattern as an Axis\n\
         stdout: {stdout}\nstderr: {stderr}"
    );
}

/// B4, argument form: `circular_pattern(g, ax_of(cyl), ..)`, whose datum is
/// projected inside a user fn's body, builds.
#[test]
fn eval_of_a_datum_projected_in_a_user_fn_argument_builds_the_pattern() {
    let (_, _, stderr) = eval_baseline("tests/prd-gate/fixtures/realized_world_datum_user_fn.ri");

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
    let (status, stdout, stderr) =
        eval_baseline("tests/prd-gate/fixtures/realized_world_guarded_branch.ri");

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
    let (status, _, stderr) =
        eval_baseline("tests/prd-gate/fixtures/realized_world_override_instance_datum.ri");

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

/// The line `reify eval` printed for `cell`, as `<cell> = <value>`.
fn displayed<'s>(stdout: &'s str, cell: &str) -> Option<&'s str> {
    let prefix = format!("{cell} = ");
    stdout.lines().find(|line| line.starts_with(&prefix))
}

/// `reify eval` over the PRD baseline at the workspace-relative `fixture`
/// exits 0 with no error; its stdout.
#[track_caller]
fn eval_builds(fixture: &str) -> String {
    let (status, stdout, stderr) = eval_baseline(fixture);
    assert!(
        status.success() && error_lines(&stderr).is_empty(),
        "{fixture} must build cleanly\nstdout: {stdout}\nstderr: {stderr}"
    );
    stdout
}

/// B2: `let a : Axis = cyl.axis` feeds the pattern, and `a` displays as it
/// did before the slot resolved it.
#[test]
fn eval_of_a_let_bound_axis_datum_builds_the_pattern() {
    let stdout = eval_builds("tests/prd-gate/fixtures/realized_world_datum_axis_let.ri");

    assert_eq!(
        displayed(&stdout, "P.a"),
        Some("P.a = axis(point(-0.01 m, -0.005 m, 0 m), dir(0, 1, 0))")
    );
}

/// B5, let form: `let p : Plane = top.plane` feeds the mirror.
#[test]
fn eval_of_a_let_bound_plane_datum_builds_the_mirror() {
    let stdout = eval_builds("tests/prd-gate/fixtures/realized_world_datum_plane_let.ri");

    assert_eq!(
        displayed(&stdout, "P.p"),
        Some("P.p = plane(point(-0.005 m, -0.01 m, 0.015 m), dir(0, 0, 1))")
    );
}

/// B1 and B5, inline forms: `mirror(b, top.plane)` and
/// `mirror(b, single(faces_by_normal(..)).plane)` both build.
#[test]
fn eval_of_inline_plane_datums_builds_both_mirrors() {
    eval_builds("tests/prd-gate/fixtures/realized_world_datum_plane_inline.ri");
}

/// B4, let form: `let a = ax_of(cyl)`, whose datum is projected inside a
/// user fn's body, displays an axis.
#[test]
fn eval_of_a_datum_projected_in_a_user_fn_let_displays_an_axis() {
    let stdout = eval_builds("tests/prd-gate/fixtures/realized_world_datum_user_fn.ri");

    let a = displayed(&stdout, "P.a");
    assert!(
        a.is_some_and(|line| line.starts_with("P.a = axis(")),
        "P.a must display an axis, got {a:?}"
    );
}

/// B9 (declared change, undef -> value): `h = v / 25mm^2` over
/// `v = volume(g)` reaches the extrude, and `h` displays as before.
#[test]
fn eval_of_a_let_derived_from_a_geometry_query_builds_the_extrude() {
    let stdout = eval_builds("tests/prd-gate/fixtures/realized_world_derived_let.ri");

    assert_eq!(displayed(&stdout, "P.h"), Some("P.h = 0.005 m"));
}

/// B7, the floor: `let e = single(shared_edges(top, side))` then
/// `fillet(b, [e], 1mm)` still builds.
#[test]
fn eval_of_a_single_relational_edge_fillet_still_builds() {
    eval_builds("tests/prd-gate/fixtures/realized_world_single_relational_edge.ri");
}

/// `reify eval`'s value lines for examples/geometric_relations/bolt_plate.ri
/// at the branch base, before any realized-world slot existed. They are
/// compared by [`same_display`], so the kernel's floating-point residue in a
/// datum's coordinates may drift.
const BOLT_PLATE_BASELINE: &[&str] = &[
    "Bolt.seat = <Geometry: Bolt#realization[1]>",
    "Bolt.seat_plane = plane(point(-0.0000000000000000002823443157514335 m, 0.0000000000000000002823443157514335 m, 0 m), dir(0, 0, 1))",
    "Bolt.shank = <Geometry: Bolt#realization[0]>",
    "Bolt.shank_axis = axis(point(0 m, 0 m, 0 m), dir(0, 0, 1))",
    "BoltPlate.bolt = Bolt { seat: <Geometry: Bolt#realization[1]>, seat_plane: undef, shank: <Geometry: Bolt#realization[0]>, shank_axis: undef }",
    "BoltPlate.bolt.__auto_pose = frame(point(0 m, 0 m, 0 m), [1, 0, 0, 0]q)",
    "BoltPlate.bolt.__self = Bolt { seat: <Geometry: Bolt#realization[1]>, seat_plane: undef, shank: <Geometry: Bolt#realization[0]>, shank_axis: undef }",
    "BoltPlate.bolt.seat = <Geometry: Bolt#realization[1]>",
    "BoltPlate.bolt.seat_plane = undef",
    "BoltPlate.bolt.shank = <Geometry: Bolt#realization[0]>",
    "BoltPlate.bolt.shank_axis = undef",
    "BoltPlate.plate = Plate { body: <Geometry: Plate#realization[0]>, hole: <Geometry: Plate#realization[1]>, hole_axis: undef, top: <Geometry: Plate#realization[2]>, top_plane: undef }",
    "BoltPlate.plate.__self = Plate { body: <Geometry: Plate#realization[0]>, hole: <Geometry: Plate#realization[1]>, hole_axis: undef, top: <Geometry: Plate#realization[2]>, top_plane: undef }",
    "BoltPlate.plate.body = <Geometry: Plate#realization[0]>",
    "BoltPlate.plate.hole = <Geometry: Plate#realization[1]>",
    "BoltPlate.plate.hole_axis = undef",
    "BoltPlate.plate.top = <Geometry: Plate#realization[2]>",
    "BoltPlate.plate.top_plane = undef",
    "Plate.body = <Geometry: Plate#realization[0]>",
    "Plate.hole = <Geometry: Plate#realization[1]>",
    "Plate.hole_axis = axis(point(0 m, 0 m, 0 m), dir(0, 0, 1))",
    "Plate.top = <Geometry: Plate#realization[2]>",
    "Plate.top_plane = plane(point(0.0000000000000000006776263578034403 m, -0.0000000000000000006776263578034403 m, 0 m), dir(0, 0, 1))",
];

/// A display line with each number in it replaced by `#`, and those numbers
/// in order. A digit run that continues a word is text.
fn text_and_numbers(line: &str) -> (String, Vec<f64>) {
    let mut text = String::new();
    let mut numbers = Vec::new();
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let continues_word = text.ends_with(|p: char| p.is_alphanumeric() || p == '_');
        let len = if continues_word { 0 } else { number_len(rest) };
        if len > 0 {
            numbers.push(rest[..len].parse().expect("a number token parses as f64"));
            text.push('#');
            rest = &rest[len..];
        } else {
            text.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    (text, numbers)
}

/// The length of the decimal number `s` starts with: `-?digits(.digits)?`,
/// or 0 when it starts with none.
fn number_len(s: &str) -> usize {
    let digits_from =
        |from: usize| from + s[from..].bytes().take_while(|b| b.is_ascii_digit()).count();
    let start = usize::from(s.starts_with('-'));
    let int_end = digits_from(start);
    if int_end == start {
        return 0;
    }
    match s[int_end..].strip_prefix('.') {
        Some(after) if after.starts_with(|c: char| c.is_ascii_digit()) => digits_from(int_end + 1),
        _ => int_end,
    }
}

/// Whether two `reify eval` value lines display the same value: the same
/// text, with every number agreeing to within 1e-9 (1 nm for a length in
/// metres).
fn same_display(got: &str, expected: &str) -> bool {
    let (got_text, got_numbers) = text_and_numbers(got);
    let (expected_text, expected_numbers) = text_and_numbers(expected);
    got_text == expected_text
        && got_numbers.len() == expected_numbers.len()
        && got_numbers
            .iter()
            .zip(&expected_numbers)
            .all(|(g, e)| (g - e).abs() <= 1e-9)
}

/// B16: the relate-solved bolt plate, whose relate reads datum cells, builds
/// and displays as it did before the realized-world slots: every cell
/// defined or undef as before, and every value equal up to the kernel's
/// floating-point residue.
#[test]
fn eval_of_the_bolt_plate_relate_is_unchanged() {
    let path = common::example_path("geometric_relations/bolt_plate.ri");
    let (status, stdout, stderr) = common::run_subcommand("eval", &path);

    assert!(
        status.success() && error_lines(&stderr).is_empty(),
        "bolt_plate.ri must build cleanly\nstderr: {stderr}"
    );
    let values: Vec<&str> = stdout
        .lines()
        .filter(|line| {
            ["Bolt.", "BoltPlate.", "Plate."]
                .iter()
                .any(|entity| line.starts_with(entity))
        })
        .collect();
    assert!(
        values.len() == BOLT_PLATE_BASELINE.len()
            && values
                .iter()
                .zip(BOLT_PLATE_BASELINE)
                .all(|(got, expected)| same_display(got, expected)),
        "bolt_plate.ri's values must match the baseline\n\
         got: {values:#?}\nexpected: {BOLT_PLATE_BASELINE:#?}"
    );
}
