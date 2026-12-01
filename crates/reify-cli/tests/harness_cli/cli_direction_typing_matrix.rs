//! The direction-typing boundary matrix (`docs/prds/v0_6/direction-typing.md`
//! §6) at the CLI surface, task 9651: one test per row or row half, each
//! running `reify check` / `reify eval` over a committed `direction_b<NN>_*.ri`
//! prd-gate fixture.
//!
//! Rows asserted elsewhere:
//! - B6, B8, the B9 vector case, the B10 `origin` case, the B21 String case and
//!   B22 are struct-ctor / param-default rejections. Their check probes live in
//!   `tests/prd-gate/struct-ctor-conformance-probe-set.json`.
//! - B4 and B5 across the public decoders (`reify_ir::decode_direction`,
//!   `reify_ir::frame_basis`): reify-eval harness_geometry
//!   `direction_typing_boundary_e2e`.
//! - Rust-only halves, pinned by the leaf that produced them:
//!   - B4 `normal`: reify-eval geometry_ops tests
//!     `try_eval_topology_selector_normal_kernel_reply_returns_direction`;
//!   - B9 tip force: elastic_static `collect_loads_accumulates_per_axis_force_vector`;
//!   - B11: elastic_static `identity_frame_at_material_d_global_is_bitwise_d_local`
//!     and `a_frame_reaching_rotate_voigt_is_orthonormal_through_frame_basis`;
//!   - B12 byte identity: geometry_ops tests
//!     `direction_forms_pass_signed_basis_axes_through_bit_identically`;
//!   - B12′: reify-eval harness_geometry `sweep_direction_forms_e2e`;
//!   - B12″: reify-eval harness_geometry `direction_pattern_primitive_forms_e2e`;
//!   - B13 arity ledger: reify-compiler builtin_signatures
//!     `lowering_arity_ledger_is_pinned_and_coupled_to_the_slot_table`;
//!   - B21 `Fixed` ≡ `Normal` byte identity: reify-eval-fea-tests
//!     `fixed_pressure_directions_against_normal_on_a_box`;
//!   - B24: reify-compiler harness_doc_chunks `fence_gate`.

use std::process::ExitStatus;

use crate::common;

const B01: &str = "tests/prd-gate/fixtures/direction_b01_dir_constructors.ri";
const B02: &str = "tests/prd-gate/fixtures/direction_b02_degenerate_dir.ri";
const B03: &str = "tests/prd-gate/fixtures/direction_b03_dimensioned_dir.ri";
const B04_STDLIB: &str = "tests/prd-gate/fixtures/direction_b04_stdlib_datum_directions.ri";
const B04_NORMAL: &str = "tests/prd-gate/fixtures/direction_b04_normal_is_direction.ri";
const B05: &str = "tests/prd-gate/fixtures/direction_b05_frame_at_basis.ri";
const B18: &str = "tests/prd-gate/fixtures/direction_b18_direction_operators.ri";
const B19: &str = "tests/prd-gate/fixtures/direction_b19_direction_operator_errors.ri";
const B20: &str = "tests/prd-gate/fixtures/direction_b20_vector_conversion.ri";

/// `reify <subcommand>` over the workspace-relative `fixture`, which must exist
/// so that no assertion over its output can pass vacuously.
fn run(subcommand: &str, fixture: &str) -> (ExitStatus, String, String) {
    let path = common::workspace_root().join(fixture);
    assert!(
        path.exists(),
        "{} is missing; if it was renamed or relocated, update this module's const",
        path.display()
    );
    common::run_subcommand(subcommand, &path.to_string_lossy())
}

fn error_lines(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|line| line.starts_with("error:"))
        .collect()
}

/// The value `reify eval` printed for `cell` on its `<cell> = <value>` line.
fn value_of<'s>(stdout: &'s str, cell: &str) -> Option<&'s str> {
    let prefix = format!("{cell} = ");
    stdout.lines().find_map(|line| line.strip_prefix(&prefix))
}

/// `reify check` and `reify eval` both exit 0 with no `error:` line; eval's stdout.
#[track_caller]
fn evaluates_clean(fixture: &str) -> String {
    let (status, stdout, stderr) = run("check", fixture);
    assert!(
        status.success() && error_lines(&stderr).is_empty(),
        "`reify check` must accept {fixture}\nstdout: {stdout}\nstderr: {stderr}"
    );
    let (status, stdout, stderr) = run("eval", fixture);
    assert!(
        status.success() && error_lines(&stderr).is_empty(),
        "`reify eval` must evaluate {fixture} cleanly\nstdout: {stdout}\nstderr: {stderr}"
    );
    stdout
}

/// `reify check` exits non-zero on `fixture`; its stderr.
#[track_caller]
fn check_rejects(fixture: &str) -> String {
    let (status, stdout, stderr) = run("check", fixture);
    assert!(
        !status.success(),
        "`reify check` must reject {fixture}\nstdout: {stdout}\nstderr: {stderr}"
    );
    stderr
}

/// The `error:` lines of `stderr` that contain `needle`.
fn errors_containing<'s>(stderr: &'s str, needle: &str) -> Vec<&'s str> {
    error_lines(stderr)
        .into_iter()
        .filter(|line| line.contains(needle))
        .collect()
}

#[track_caller]
fn assert_values(stdout: &str, expected: &[(&str, &str)]) {
    for (cell, value) in expected {
        assert_eq!(
            value_of(stdout, cell),
            Some(*value),
            "`{cell}` must print `{value}`\nstdout: {stdout}"
        );
    }
}

/// B1: every `dir(..)` form prints a unit `dir(..)`, and each is a `Direction`
/// at a user `fn take(d: Direction)` slot.
#[test]
fn b01_dir_forms_print_unit_directions_and_fill_a_direction_slot() {
    let stdout = evaluates_clean(B01);
    assert_values(
        &stdout,
        &[
            ("B01.from_ints", "dir(0, 1, 0)"),
            ("B01.from_reals", "dir(0, 1, 0)"),
            ("B01.from_vector", "dir(0, 0, 1)"),
            ("B01.took_ints", "dir(0, 1, 0)"),
            ("B01.took_reals", "dir(0, 1, 0)"),
            ("B01.took_vector", "dir(0, 0, 1)"),
        ],
    );
}

/// B2: a zero, sub-floor or non-finite `dir(..)` is `E_DegenerateDirection`,
/// fails both drivers, and leaves its cell undef with a cause.
#[test]
fn b02_degenerate_dir_is_a_coded_error_and_an_undef_cell_with_a_cause() {
    let stderr = check_rejects(B02);
    for fault in ["magnitude 0e0", "magnitude 1e-13", "non-finite component"] {
        assert_eq!(
            errors_containing(&stderr, "E_DegenerateDirection")
                .iter()
                .filter(|line| line.contains(fault))
                .count(),
            1,
            "check must report one E_DegenerateDirection naming `{fault}`\nstderr: {stderr}"
        );
    }

    let (status, stdout, stderr) = run("eval", B02);
    assert!(
        !status.success(),
        "`reify eval` must exit non-zero\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert_eq!(
        errors_containing(&stderr, "E_DegenerateDirection").len(),
        3,
        "eval must report the three degenerate directions\nstderr: {stderr}"
    );
    for cell in ["B02.zero", "B02.tiny", "B02.not_finite"] {
        assert_eq!(
            value_of(&stdout, cell),
            Some("undef"),
            "`{cell}` must be undef\nstdout: {stdout}"
        );
        let cause = format!("{cell} is undef (because: op contract failed");
        assert!(
            format!("{stdout}{stderr}").contains(&cause),
            "`{cell}` must carry its cause `{cause}`\nstdout: {stdout}\nstderr: {stderr}"
        );
    }
}

/// B3: a dimensioned component is `DimensionedArgRejected`, never a
/// degenerate direction.
#[test]
fn b03_dimensioned_dir_components_are_rejected() {
    let (status, stdout, stderr) = run("eval", B03);
    let combined = format!("{stdout}{stderr}");
    assert!(
        !status.success(),
        "`reify eval` must exit non-zero\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert_eq!(
        errors_containing(&stderr, "dir: components must be dimensionless").len(),
        2,
        "both dimensioned forms must be rejected\nstderr: {stderr}"
    );
    for cell in ["B03.scalar_mm", "B03.vector_mm"] {
        let cause = format!("{cell} is undef (because: op contract failed (DimensionedArgRejected))");
        assert!(
            combined.contains(&cause),
            "`{cell}` must carry the cause `{cause}`\n{combined}"
        );
    }
    assert!(
        !combined.contains("E_DegenerateDirection"),
        "a dimensioned component is not a degenerate direction\n{combined}"
    );
}

/// B4, stdlib producers: `axis_through`, `plane_through` and `axis_x` mint
/// Direction-bearing datums whose projections print `dir(..)`.
#[test]
fn b04_stdlib_datums_carry_and_project_directions() {
    let stdout = evaluates_clean(B04_STDLIB);
    assert_values(
        &stdout,
        &[
            ("B04.axd", "dir(0, 1, 0)"),
            ("B04.pln", "dir(0, 0, 1)"),
            ("B04.xad", "dir(1, 0, 0)"),
        ],
    );
    for (datum, inner) in [
        ("B04.ax", "dir(0, 1, 0))"),
        ("B04.pl", "dir(0, 0, 1))"),
        ("B04.xa", "dir(1, 0, 0))"),
    ] {
        let shown = value_of(&stdout, datum);
        assert!(
            shown.is_some_and(|value| value.ends_with(inner)),
            "`{datum}` must print its inner direction `{inner}`, got {shown:?}\nstdout: {stdout}"
        );
    }
}

/// B4, `normal(s, at)`: statically a `Direction`, so adding two is a check
/// error that hints the conversion.
#[test]
fn b04_normal_is_statically_a_direction() {
    let stderr = check_rejects(B04_NORMAL);
    assert_eq!(
        errors_containing(
            &stderr,
            "operator `+` is undefined for operand kinds `Direction` and `Direction`; write vector(d)"
        )
        .len(),
        1,
        "`normal(s, at) + normal(s, at)` must be rejected as Direction + Direction\nstderr: {stderr}"
    );
}

/// B5: the identity `frame_at` projects its `y` axis as `dir(0, 1, 0)`.
#[test]
fn b05_frame_at_projects_its_basis_as_directions() {
    let stdout = evaluates_clean(B05);
    assert_values(&stdout, &[("B05.y", "dir(0, 1, 0)")]);
}

/// B18: the defined Direction operators evaluate to the right values.
#[test]
fn b18_direction_operators_evaluate() {
    let stdout = evaluates_clean(B18);
    assert_values(
        &stdout,
        &[
            ("B18.scaled_length", "vec(0 m, 0 m, 0.002 m)"),
            ("B18.scaled_real", "vec(0, 0, 2)"),
            ("B18.self_dot", "1"),
            ("B18.crossed", "vec(0, 1, 0)"),
            ("B18.negated", "dir(0, 0, -1)"),
            ("B18.normalized", "dir(0, 0, 1)"),
            ("B18.crossed_dir", "dir(0, 1, 0)"),
        ],
    );
}

/// B19: each undefined Direction operator is a check error ending
/// `write vector(d)`.
#[test]
fn b19_undefined_direction_operators_hint_the_conversion() {
    let stderr = check_rejects(B19);
    for rejected in [
        "operator `+` is undefined for operand kinds `Direction` and `Direction`",
        "operator `*` is undefined for operand kinds `Direction` and `Direction`",
        "magnitude: undefined for argument types (Direction)",
        "dot: undefined for argument types (Direction, Vector3<Real>)",
        "operator `/` is undefined for operand kinds `Direction` and `Int`",
    ] {
        let line = format!("error: {rejected}; write vector(d)");
        assert_eq!(
            error_lines(&stderr).iter().filter(|l| **l == line).count(),
            1,
            "check must report `{line}` once\nstderr: {stderr}"
        );
    }
}

/// B20: `vector(d)` converts, and the converted vectors add.
#[test]
fn b20_vector_conversion_evaluates() {
    let stdout = evaluates_clean(B20);
    assert_values(
        &stdout,
        &[
            ("B20.as_vector", "vec(0, 0, 1)"),
            ("B20.summed", "vec(1, 0, 1)"),
        ],
    );
}
