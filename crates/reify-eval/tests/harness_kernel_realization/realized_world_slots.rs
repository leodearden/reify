//! Realized-world α #10154 (PRD `docs/prds/v0_6/realized-world-evaluation.md`
//! §5.5): a feature datum evaluates at the slot that reads it.
//!
//! - At a Realize slot an op's arguments are evaluated with the walk's
//!   realized world, so a datum nested in an argument, or projected inside a
//!   lambda's body, reaches the op as a value.
//! - At a HydrateCell slot a let whose dependency cone reaches a realization
//!   is evaluated with the walk's world, so a let-bound or derived datum
//!   reaches the op that reads it. A datum that fails is reported once per
//!   walk, and a cell the slot must not touch (a bound param, a cell a
//!   compute node owns) keeps its value.
//! - Where no realized world exists the datum is Undef with
//!   `UndefCause::AwaitingRealization`: on a kernel-less `Engine::eval`, and
//!   on the override paths, whose per-instance compile error carries
//!   `DiagnosticCode::AwaitingRealization`.
//!
//! The CLI halves over the PRD's committed baselines are in reify-cli's
//! `harness_cli/cli_realized_world.rs`.

use std::path::PathBuf;

use reify_compiler::CompiledModule;
use reify_core::{DiagnosticCode, Severity, ValueCellId};
use reify_eval::{
    BuildResult, CancellationHandle, ComputeFn, ComputeOutcome, Engine, RealizationReadHandle,
};
use reify_ir::{ExportFormat, OpaqueState, UndefCause, Value};
use reify_test_support::{errors_only, make_simple_engine, parse_and_compile_with_stdlib};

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
    pattern_with("", axis)
}

/// [`pattern_about`] with the further member declarations `lets`.
fn pattern_with(lets: &str, axis: &str) -> String {
    format!(
        "structure P {{
    let cyl = {CYLINDER}
    let g = box(2mm, 2mm, 2mm)
    {lets}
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

/// B3, let-bound: a let derived from a let-bound datum, `o = a.origin`.
#[test]
fn a_let_derived_from_a_let_bound_datum_feeds_an_op() {
    let source = pattern_with("let a : Axis = cyl.axis\n    let o = a.origin", "axis_z(o)");
    let Some(result) = build_source_with_occt(&source, "derived datum let (B3)") else {
        return;
    };

    assert_r_built(&result);
}

/// B1: the pattern about an inline `cyl.axis` is the same solid as the
/// pattern about the let-bound `a : Axis = cyl.axis`.
#[test]
fn an_inline_datum_pattern_equals_the_let_bound_form() {
    let measures = "let vr = volume(r)\n    let bb = bounding_box(r)";
    let inline = pattern_with(measures, "cyl.axis");
    let let_bound = pattern_with(&format!("let a : Axis = cyl.axis\n    {measures}"), "a");
    let Some(inline) = build_source_with_occt(&inline, "inline datum pattern (B1)") else {
        return;
    };
    let let_bound = build_source_with_occt(&let_bound, "let-bound datum pattern (B1)")
        .expect("OCCT was available for the inline build");

    assert_r_built(&inline);
    assert_r_built(&let_bound);
    for measure in ["vr", "bb"] {
        let id = ValueCellId::new("P", measure);
        let inline_value = inline.values.get(&id);
        assert!(
            inline_value.is_some_and(|v| !v.is_undef()),
            "P.{measure} must be measured, got {inline_value:?}"
        );
        assert_eq!(
            inline_value,
            let_bound.values.get(&id),
            "P.{measure} must not depend on whether the axis is let-bound"
        );
    }
}

/// B13: a box has no axis. Displayed as `a`, read by `o` and consumed
/// inline by the pattern, the ambiguous datum is reported once per build.
#[test]
fn an_ambiguous_datum_read_by_a_let_and_an_op_reports_once() {
    let source = "structure P {
    let b = box(2mm, 2mm, 2mm)
    let a = b.axis
    let o = a.origin
    let r = circular_pattern(b, b.axis, 4, 90deg)
}";
    let Some(result) = build_source_with_occt(source, "ambiguous datum (B13)") else {
        return;
    };

    let ambiguous: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::FeatureDatumAmbiguous))
        .collect();
    assert_eq!(
        ambiguous.len(),
        1,
        "one FeatureDatumAmbiguous per build, got {ambiguous:#?}"
    );
}

/// A real-OCCT engine over `source`, which must compile cleanly, or `None`
/// (after the standard skip line) when OCCT is absent.
fn occt_engine(source: &str, what: &str) -> Option<(CompiledModule, Engine)> {
    let compiled = parse_and_compile_with_stdlib(source);
    assert!(
        errors_only(&compiled).is_empty(),
        "{what} must compile cleanly, got {:#?}",
        errors_only(&compiled)
    );
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping real-OCCT assertions for {what}: OCCT not available");
        return None;
    }
    let mut planner = reify_geometry::SingleKernelHolder::new();
    planner.register_kernel(Box::new(reify_kernel_occt::OcctKernelHandle::spawn()));
    let engine = Engine::new(
        reify_eval::SolverPosture::SolverFree,
        Box::new(reify_constraints::SimpleConstraintChecker),
        Some(Box::new(planner)),
    );
    Some((compiled, engine))
}

/// B19: the datum of a realization that failed is Undef because its
/// receiver failed, not because it awaits a realization; the failure is
/// reported once, by the realization.
#[test]
fn a_datum_of_a_failed_realization_carries_the_failure() {
    let source = "structure P {
    let base = box(2mm, 2mm, 2mm)
    let c = fillet(base, edges(base), 5mm)
    let a = c.axis
}";
    let Some((compiled, mut engine)) = occt_engine(source, "failed receiver (B19)") else {
        return;
    };
    engine.set_capture_undef_causes(true);
    let result = engine.build(&compiled, ExportFormat::Step);

    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.len() == 1 && errors[0].message.contains("geometry error"),
        "the failed fillet is the one error, got {errors:#?}"
    );
    let a = ValueCellId::new("P", "a");
    assert_eq!(result.values.get(&a), Some(&Value::Undef));
    match engine.undef_causes().get(&a) {
        None
        | Some(UndefCause::OpContractFailed {
            code: DiagnosticCode::ReceiverRealizationFailed,
            ..
        }) => {}
        other => panic!("P.a must carry its receiver's failure, got {other:?}"),
    }
}

/// B20, param: a `Param` whose default reads a datum keeps the value an
/// override bound, through the build. `cyl.axis.origin` is matched by no
/// post-pass, so only the HydrateCell rung could reach it.
#[test]
fn a_bound_param_whose_default_reads_a_datum_keeps_its_binding() {
    let source = format!(
        "structure P {{
    let cyl = {CYLINDER}
    param o : Point3<Length> = cyl.axis.origin
}}"
    );
    let Some((compiled, mut engine)) = occt_engine(&source, "bound param (B20)") else {
        return;
    };
    let mm = |v: f64| Value::Scalar {
        si_value: v * 1e-3,
        dimension: reify_core::DimensionVector::LENGTH,
    };
    let bound = Value::Point(vec![mm(1.0), mm(2.0), mm(3.0)]);
    let o = ValueCellId::new("P", "o");
    let _ = engine.eval(&compiled);
    engine.set_param_and_invalidate(&o, bound.clone());
    let result = engine.build(&compiled, ExportFormat::Step);

    assert_eq!(result.values.get(&o), Some(&bound));
}

/// B12: a displayed history-only datum, built twice under a demanded
/// tolerance with its op consumer declared before the receiver. The
/// cache-served second build equals the first and reports no ambiguity.
#[test]
fn a_history_only_datum_read_by_an_earlier_op_survives_a_second_build() {
    let source = "structure def P {
    let d : Direction = e.dir
    let r = linear_pattern(box(1mm, 1mm, 1mm), d, 3, 2mm)
    let e = extrude(rectangle(20mm, 10mm), 5mm)
}";
    let Some((mut compiled, mut engine)) = occt_engine(source, "twice-built datum (B12)") else {
        return;
    };
    compiled
        .compiled_purposes
        .push(reify_test_support::manufacturing_purpose("mfg", 1e-6));
    let _ = engine.eval(&compiled);
    engine.activate_purpose("mfg", "P");

    let first = engine.build(&compiled, ExportFormat::Step);
    let second = engine.build(&compiled, ExportFormat::Step);

    let d = ValueCellId::new("P", "d");
    assert!(
        matches!(first.values.get(&d), Some(Value::Direction(_))),
        "build 1 resolves e.dir, got {:?}",
        first.values.get(&d)
    );
    assert_eq!(second.values.get(&d), first.values.get(&d));
    for result in [&first, &second] {
        assert_r_built(result);
        let ambiguous: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| d.code == Some(DiagnosticCode::FeatureDatumAmbiguous))
            .collect();
        assert!(
            ambiguous.is_empty(),
            "no FeatureDatumAmbiguous, got {ambiguous:#?}"
        );
    }
}

/// The `test::marker` trampoline: answers 7 whatever it is given, so a cell
/// it owns is told apart from its fn body's 1.
fn marker_compute(
    _value_inputs: &[Value],
    _realization_inputs: &[RealizationReadHandle],
    _options: &Value,
    _prior_warm_state: Option<&OpaqueState>,
    _cancellation: &CancellationHandle,
) -> ComputeOutcome {
    ComputeOutcome::Completed {
        result: Value::Real(7.0),
        new_warm_state: None,
        cost_per_byte: None,
        diagnostics: vec![],
        structured_detail: vec![],
    }
}

/// B20, compute: a cell an `@optimized` call owns reads a datum, so its
/// cone reaches a realization; the build never evaluates the fn's body for it.
#[test]
fn a_compute_owned_cell_that_reads_a_datum_is_not_body_evaluated() {
    let source = format!(
        "@optimized(\"test::marker\")
fn marked(a : Axis) -> Real {{ 1.0 }}

structure P {{
    let cyl = {CYLINDER}
    let m = marked(cyl.axis)
}}"
    );
    let Some((compiled, mut engine)) = occt_engine(&source, "compute-owned cell (B20)") else {
        return;
    };
    engine.register_compute_fn("test::marker", marker_compute as ComputeFn);
    let result = engine.build(&compiled, ExportFormat::Step);

    let compute_targets: Vec<String> = engine
        .eval_state()
        .expect("the build evaluated the module")
        .snapshot
        .graph
        .compute_nodes
        .iter()
        .map(|(_, node)| node.target.clone())
        .collect();
    assert!(
        compute_targets
            .iter()
            .any(|target| target == "test::marker"),
        "premise: a compute node owns P.m, got {compute_targets:?}"
    );
    let m = ValueCellId::new("P", "m");
    assert_ne!(
        result.values.get(&m),
        Some(&Value::Real(1.0)),
        "the compute node owns P.m; its fn body must not run"
    );
}

/// #9457's second repro: a ctor's Geometry field fed a let-bound face of a
/// realized body holds that face's realized handle.
#[test]
fn a_ctor_field_fed_a_let_bound_face_holds_its_handle() {
    let source = "structure def H2 { param g : Geometry }

structure Plate {
    let body = box(10mm, 10mm, 10mm)
    let f0 = faces(body)[0]
    let h = H2(g: f0)
}";
    let Some(result) = build_source_with_occt(source, "ctor field of a face (#9457)") else {
        return;
    };

    let h = result.values.get(&ValueCellId::new("Plate", "h"));
    let g = match h {
        Some(Value::StructureInstance(data)) => data.fields.get("g"),
        other => panic!("Plate.h must be an H2 instance, got {other:?}"),
    };
    assert!(
        matches!(
            g,
            Some(Value::GeometryHandle {
                kernel_handle: Some(_),
                ..
            })
        ),
        "H2.g must hold f0's realized handle, got {g:?}"
    );
}
