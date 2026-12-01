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
//!
//! Not observable at the CLI: B16's "first solves". `reify check` registers no
//! constraint for a `relate { parallel(..) }` relation, so a violated relation
//! and a deleted one print the same `All constraints satisfied.` (measured).
//! B16's accept half therefore asserts only that the Direction form checks and
//! evaluates clean.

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
const B07_ACCEPTS: &str = "tests/prd-gate/fixtures/direction_b07_fn_slot_accepts_directions.ri";
const B07_REJECTS: &str = "tests/prd-gate/fixtures/direction_b07_fn_slot_rejects_vector.ri";
const B09: &str = "tests/prd-gate/fixtures/direction_b09_point_load_dir.ri";
const B10: &str = "tests/prd-gate/fixtures/direction_b10_mass_properties_no_origin.ri";
const B12: &str = "tests/prd-gate/fixtures/direction_b12_transforms.ri";
const B12P: &str = "tests/prd-gate/fixtures/direction_b12p_sweeps.ri";
const B12PP: &str = "tests/prd-gate/fixtures/direction_b12pp_patterns_primitives.ri";
const B13: &str = "tests/prd-gate/fixtures/direction_b13_scalar_forms_retired.ri";
const B14_ACCEPTS: &str = "tests/prd-gate/fixtures/direction_b14_orient_axis_angle_dir.ri";
const B14_REJECTS: &str =
    "tests/prd-gate/fixtures/direction_b14_orient_axis_angle_vector_rejected.ri";
const B15_ACCEPTS: &str = "tests/prd-gate/fixtures/direction_b15_selectors_dir.ri";
const B15_REJECTS: &str =
    "tests/prd-gate/fixtures/direction_b15_faces_by_normal_vector_rejected.ri";
const B16_ACCEPTS: &str = "tests/prd-gate/fixtures/direction_b16_relate_parallel_dir.ri";
const B16_REJECTS: &str = "tests/prd-gate/fixtures/direction_b16_relate_vector_operand_rejected.ri";
const B17: &str = "tests/prd-gate/fixtures/direction_b17_datum_ops.ri";
const B21: &str = "tests/prd-gate/fixtures/direction_b21_pressure_direction_enum.ri";
const B23: &str = "tests/prd-gate/fixtures/direction_b23_frame_at_vector_rejected.ri";
const B25_ACCEPTS: &str = "tests/prd-gate/fixtures/direction_b25_angle_directions.ri";
const B25_REJECTS: &str = "tests/prd-gate/fixtures/direction_b25_angle_vector_rejected.ri";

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
        let cause =
            format!("{cell} is undef (because: op contract failed (DimensionedArgRejected))");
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

/// `stderr` carries `line` as exactly one `error:` line.
#[track_caller]
fn assert_one_error(stderr: &str, line: &str) {
    let expected = format!("error: {line}");
    assert_eq!(
        error_lines(stderr)
            .iter()
            .filter(|l| **l == expected)
            .count(),
        1,
        "expected one `{expected}`\nstderr: {stderr}"
    );
}

/// Each `cell` printed a realized geometry.
#[track_caller]
fn assert_geometry_cells(stdout: &str, cells: &[&str]) {
    for cell in cells {
        let shown = value_of(stdout, cell);
        assert!(
            shown.is_some_and(|value| value.starts_with("<Geometry: ")),
            "`{cell}` must evaluate to a geometry, got {shown:?}\nstdout: {stdout}"
        );
    }
}

/// B7: a Vector3 at a user `fn f(d: Direction)` slot finds no overload.
#[test]
fn b07_a_vector_at_a_user_direction_slot_has_no_overload() {
    let stderr = check_rejects(B07_REJECTS);
    assert_one_error(
        &stderr,
        "no matching overload for f(Vector3<Real>), candidates: f(Direction) -> Direction",
    );
}

/// B7: a projected `a.dir` and a written `dir(..)` both fill the slot.
#[test]
fn b07_projected_and_written_directions_fill_a_user_direction_slot() {
    let stdout = evaluates_clean(B07_ACCEPTS);
    assert_values(
        &stdout,
        &[
            ("B07.from_projection", "dir(0, 1, 0)"),
            ("B07.from_dir", "dir(0, 1, 0)"),
        ],
    );
}

/// B9: a PointLoad carries its `dir(..)` direction.
#[test]
fn b09_point_load_carries_its_direction() {
    let stdout = evaluates_clean(B09);
    let load = value_of(&stdout, "B09.load");
    assert!(
        load.is_some_and(
            |value| value.starts_with("PointLoad {") && value.contains("direction: dir(0, 0, -1)")
        ),
        "the load must carry `direction: dir(0, 0, -1)`, got {load:?}\nstdout: {stdout}"
    );
}

/// B10: neither `mass_properties(..)` nor the ctor yields an `origin`.
#[test]
fn b10_mass_properties_has_no_origin() {
    let stdout = evaluates_clean(B10);
    for cell in ["B10.from_fn", "B10.from_ctor"] {
        let shown = value_of(&stdout, cell);
        assert!(
            shown.is_some_and(|value| value.starts_with("MassProperties { com: ")
                && value.ends_with("mass: 2.5 kg }")),
            "`{cell}` must print a MassProperties of com, inertia and mass, got {shown:?}"
        );
    }
    assert!(
        !stdout.contains("origin"),
        "no MassProperties may carry an origin\nstdout: {stdout}"
    );
}

/// B12: the Direction forms of rotate, rotate_around and mirror build.
#[test]
fn b12_transform_direction_forms_build() {
    let stdout = evaluates_clean(B12);
    assert_geometry_cells(
        &stdout,
        &["B12.rotated", "B12.rotated_around", "B12.mirrored"],
    );
}

/// B12′: the Direction and Axis forms of the sweeps build.
#[test]
fn b12p_sweep_direction_forms_build() {
    let stdout = evaluates_clean(B12P);
    assert_geometry_cells(
        &stdout,
        &[
            "B12P.revolved",
            "B12P.revolved_about_axis",
            "B12P.revolved_full",
            "B12P.extruded",
            "B12P.extruded_symmetric",
        ],
    );
}

/// B12″: the Direction forms of the linear patterns, half_space and arc build.
#[test]
fn b12pp_pattern_and_primitive_direction_forms_build() {
    let stdout = evaluates_clean(B12PP);
    assert_geometry_cells(
        &stdout,
        &["B12PP.row", "B12PP.grid", "B12PP.upper", "B12PP.quarter"],
    );
}

/// B13: each retired bare-scalar axis form is a compile error naming its
/// Direction form.
#[test]
fn b13_retired_scalar_forms_name_their_direction_form() {
    let stderr = check_rejects(B13);
    for (callee, form) in [
        ("rotate", "rotate(geo, dir(x, y, z), angle)"),
        ("mirror", "mirror(geo, point3(x, y, z), dir(x, y, z))"),
        (
            "extrude_infinite",
            "extrude_infinite(profile, dir(x, y, z))",
        ),
        (
            "linear_pattern",
            "linear_pattern(geo, dir(x, y, z), count, spacing)",
        ),
    ] {
        let arity_error = format!("error: {callee}() expects ");
        assert_eq!(
            error_lines(&stderr)
                .iter()
                .filter(|line| line.starts_with(&arity_error) && line.contains(form))
                .count(),
            1,
            "the retired `{callee}` form must be rejected naming `{form}`\nstderr: {stderr}"
        );
    }
}

/// B14: a Vector3 axis at `orient_axis_angle` is rejected; a Direction axis
/// gives main's quaternion.
#[test]
fn b14_orient_axis_angle_takes_a_direction_axis() {
    let stderr = check_rejects(B14_REJECTS);
    assert_one_error(
        &stderr,
        "orient_axis_angle: axis argument expects Direction, got Vector3<Scalar[m]>; \
         write dir(x, y, z)",
    );

    let stdout = evaluates_clean(B14_ACCEPTS);
    assert_values(
        &stdout,
        &[("B14.q", "[0.7071067811865476, 0.7071067811865475, 0, 0]q")],
    );
}

/// B15: a Vector3 at `faces_by_normal` is rejected. With Directions,
/// `faces_by_normal` selects the one top face, and `edges_parallel_to` selects
/// the four x-parallel edges of a 20 × 10 × 10 mm box, measured by the volume a
/// 1 mm fillet over them leaves. An empty selection fails the fillet. One
/// x-parallel edge fewer leaves 4.3 mm³ more, and the four y- or z-parallel
/// edges leave 8.6 mm³ more, so a 1 mm³ tolerance tells them apart.
#[test]
fn b15_directional_selectors_take_directions_and_select() {
    let stderr = check_rejects(B15_REJECTS);
    assert_one_error(
        &stderr,
        "faces_by_normal: dir argument expects Direction, got Vector3<Real>; write dir(x, y, z)",
    );

    let stdout = evaluates_clean(B15_ACCEPTS);
    assert_values(&stdout, &[("B15.n", "dir(0, 0, 1)")]);

    const CUBIC_MM_IN_M3: f64 = 1e-9;
    let fillet_cut_per_x_edge_mm3 = (1.0 - std::f64::consts::FRAC_PI_4) * 20.0;
    let expected_m3 = (20.0 * 10.0 * 10.0 - 4.0 * fillet_cut_per_x_edge_mm3) * CUBIC_MM_IN_M3;
    let volume_m3 = value_of(&stdout, "B15.rounded_volume")
        .and_then(|value| value.strip_suffix(" m^3"))
        .and_then(|magnitude| magnitude.parse::<f64>().ok());
    assert!(
        volume_m3.is_some_and(|volume| (volume - expected_m3).abs() < CUBIC_MM_IN_M3),
        "filleting the four x-parallel edges must leave {expected_m3} m^3, got {volume_m3:?}\n\
         stdout: {stdout}"
    );
}

/// B16: the Direction form of `parallel` checks and evaluates clean; a
/// converted Vector3 operand has no Direction projection.
#[test]
fn b16_parallel_takes_a_direction_operand_not_a_vector() {
    evaluates_clean(B16_ACCEPTS);

    let stderr = check_rejects(B16_REJECTS);
    assert_one_error(
        &stderr,
        "parallel: operand Vector3<Real> has no Direction projection",
    );
}

/// B17: stdlib- and kernel-minted datums feed circular_pattern and mirror,
/// inline and let-bound, and the kernel-minted ones project Directions.
#[test]
fn b17_minted_datums_feed_datum_ops_inline_and_let_bound() {
    let stdout = evaluates_clean(B17);
    assert_geometry_cells(
        &stdout,
        &[
            "B17.stdlib_ring",
            "B17.kernel_ring",
            "B17.let_ring",
            "B17.mirrored",
            "B17.let_mirrored",
        ],
    );
    assert_values(
        &stdout,
        &[("B17.axd", "dir(0, 1, 0)"), ("B17.pln", "dir(0, 0, 1)")],
    );
}

/// B21: a PressureLoad takes `Normal` and a `Fixed` whose payload is a
/// runtime `frame.z`.
#[test]
fn b21_pressure_direction_takes_normal_and_a_runtime_fixed_payload() {
    let stdout = evaluates_clean(B21);
    for (cell, direction) in [
        ("B21.normal_load", "direction: PressureDirection::Normal,"),
        (
            "B21.fixed_load",
            "direction: PressureDirection::Fixed { dir: dir(0, 0, 1) },",
        ),
    ] {
        let shown = value_of(&stdout, cell);
        assert!(
            shown.is_some_and(
                |value| value.starts_with("PressureLoad {") && value.contains(direction)
            ),
            "`{cell}` must carry `{direction}`, got {shown:?}\nstdout: {stdout}"
        );
    }
}

/// B23: Vector3 axes at `frame_at` are rejected at both Direction slots.
#[test]
fn b23_frame_at_rejects_vector_axes_at_both_slots() {
    let stderr = check_rejects(B23);
    for slot in ["x", "z"] {
        assert_one_error(
            &stderr,
            &format!(
                "frame_at: {slot} argument expects Direction, got Vector3<Int>; write dir(x, y, z)"
            ),
        );
    }
}

/// B25: `angle` between two Directions is 90°; Vector3 operands are rejected
/// with the `dir(..)` hint.
#[test]
fn b25_angle_takes_directions() {
    let stdout = evaluates_clean(B25_ACCEPTS);
    assert_values(&stdout, &[("B25.between", "1.5707963267948966 rad")]);

    let stderr = check_rejects(B25_REJECTS);
    for operand in ["a", "b"] {
        let rejection = format!("error: angle: {operand} argument expects Direction, got Vector3<");
        assert_eq!(
            error_lines(&stderr)
                .iter()
                .filter(
                    |line| line.starts_with(&rejection) && line.ends_with("; write dir(x, y, z)")
                )
                .count(),
            1,
            "the `{operand}` operand must be rejected with the dir hint\nstderr: {stderr}"
        );
    }
}
