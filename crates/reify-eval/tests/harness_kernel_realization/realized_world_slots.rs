//! Realized-world α #10154 (PRD `docs/prds/v0_6/realized-world-evaluation.md`
//! §5.5): a feature datum evaluates at the slot that reads it.
//!
//! - At a Realize slot an op's arguments are evaluated with the walk's
//!   realized world, so a datum nested in an argument, or projected inside a
//!   lambda's body, reaches the op as a value.
//! - Where no realized world exists the datum is Undef with
//!   `UndefCause::AwaitingRealization`: on a kernel-less `Engine::eval`, and
//!   on the override paths, whose per-instance compile error carries
//!   `DiagnosticCode::AwaitingRealization`.
//!
//! The CLI halves over the PRD's committed baselines are in reify-cli's
//! `harness_cli/cli_realized_world.rs`.

use std::path::PathBuf;

use reify_core::{DiagnosticCode, Severity, ValueCellId};
use reify_eval::BuildResult;
use reify_ir::{UndefCause, Value};
use reify_test_support::make_simple_engine;

use crate::fixture_scaffolding::{
    build_source_with_occt, compile_and_build_with_occt, read_and_compile_fixture,
};

const CYLINDER: &str = "revolve(rectangle(20mm, 10mm), point3(-10mm, 0mm, 0mm), \
                        dir(0.0, 1.0, 0.0), 6.283185307179586rad)";

fn baseline_path(name: &str) -> PathBuf {
    reify_test_support::workspace_root::workspace_root()
        .join("tests/prd-gate/fixtures")
        .join(name)
}

/// A structure `P` that patterns a box about `axis`, an expression over the
/// revolved cylinder `cyl`.
fn pattern_about(axis: &str) -> String {
    format!(
        "structure P {{
    let cyl = {CYLINDER}
    let g = box(2mm, 2mm, 2mm)
    let r = circular_pattern(g, {axis}, 4, 90deg)
}}"
    )
}

/// `entity.member` holds a handle the kernel produced.
#[track_caller]
fn assert_realized(result: &BuildResult, entity: &str, member: &str) {
    let value = result.values.get(&ValueCellId::new(entity, member));
    assert!(
        matches!(
            value,
            Some(Value::GeometryHandle {
                kernel_handle: Some(_),
                ..
            })
        ),
        "{entity}.{member} must hold a realized handle, got {value:?}"
    );
}

/// The build reported no error and realized `P.r`.
#[track_caller]
fn assert_r_built(result: &BuildResult) {
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "the build must report no error; got {errors:#?}"
    );
    assert_realized(result, "P", "r");
}

/// The floor the other build assertions stand on: a pattern whose axis needs
/// no realized world builds today.
#[test]
fn a_pattern_about_a_literal_axis_builds() {
    let source = pattern_about("axis_z(point3(0mm, 0mm, 0mm))");
    let Some(result) = build_source_with_occt(&source, "pattern about a literal axis") else {
        return;
    };

    assert_r_built(&result);
}

/// B3, inline: a datum of a datum, `cyl.axis.origin`, nested in an op argument.
#[test]
fn an_inline_nested_datum_feeds_an_op() {
    let source = pattern_about("axis_z(cyl.axis.origin)");
    let Some(result) = build_source_with_occt(&source, "inline nested datum (B3)") else {
        return;
    };

    assert_r_built(&result);
}

/// B4, lambda: the datum is projected inside a lambda's body.
#[test]
fn a_datum_projected_in_a_lambda_body_feeds_an_op() {
    let source = pattern_about("flat_map([cyl], |c : Solid| [c.axis])[0]");
    let Some(result) = build_source_with_occt(&source, "datum in a lambda body (B4)") else {
        return;
    };

    assert_r_built(&result);
}

/// B1, plane: the datum of a let-bound face, `top.plane`, as an op argument.
#[test]
fn an_inline_plane_datum_of_a_face_feeds_mirror() {
    let source = "structure P {
    let b = box(10mm, 20mm, 30mm)
    let top = single(faces_by_normal(b, dir(0, 0, 1), 1deg))
    let r = mirror(b, top.plane)
}";
    let Some(result) = build_source_with_occt(source, "inline plane datum (B1)") else {
        return;
    };

    assert_r_built(&result);
}

/// B17: the default `Inner` instance builds; the param-overridden `Outer.a`
/// re-realizes with no realized world, so its inline datum awaits
/// realization and its per-instance compile error carries that code.
#[test]
fn an_overridden_instance_inline_datum_is_a_coded_error() {
    let name = "realized_world_override_instance_datum.ri";
    let Some(result) = compile_and_build_with_occt(&baseline_path(name), name) else {
        return;
    };

    assert_realized(&result, "Inner", "body");
    let instance_error = result
        .diagnostics
        .iter()
        .find(|d| {
            d.message
                .contains("per-instance re-realization compile error for Outer.a.body")
        })
        .unwrap_or_else(|| {
            panic!(
                "the overridden instance must still fail, naming the instance; got {:#?}",
                result.diagnostics
            )
        });
    assert_eq!(instance_error.severity, Severity::Error);
    assert_eq!(
        instance_error.code,
        Some(DiagnosticCode::AwaitingRealization),
        "the per-instance error must say its datum awaited a realized world: {instance_error:?}"
    );
}

/// B18: the let-bound datum evaluated by a kernel-less `Engine::eval`, which
/// runs no realization walk, is Undef awaiting realization.
#[test]
fn a_datum_evaluated_without_a_realization_walk_awaits_realization() {
    let name = "realized_world_datum_axis_let.ri";
    let module = read_and_compile_fixture(&baseline_path(name), name);
    let mut engine = make_simple_engine();
    engine.set_capture_undef_causes(true);
    let result = engine.eval(&module);

    let a = ValueCellId::new("P", "a");
    assert_eq!(result.values.get(&a), Some(&Value::Undef));
    assert_eq!(
        engine.undef_causes().get(&a),
        Some(&UndefCause::AwaitingRealization)
    );
}
