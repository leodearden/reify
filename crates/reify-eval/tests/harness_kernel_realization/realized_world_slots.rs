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
use reify_core::{DiagnosticCode, RealizationNodeId, Severity, ValueCellId};
use reify_eval::cache::NodeId;
use reify_eval::{
    BuildResult, CancellationHandle, ComputeFn, ComputeOutcome, Engine, RealizationReadHandle,
};
use reify_ir::{ExportFormat, OpaqueState, UndefCause, Value};
use reify_test_support::{errors_only, make_simple_engine, parse_and_compile_with_stdlib};

use crate::fixture_scaffolding::{
    assert_realized, build_source_with_occt, compile_and_build_with_occt, read_and_compile_fixture,
};

const CYLINDER: &str = "revolve(rectangle(20mm, 10mm), point3(-10mm, 0mm, 0mm), \
                        dir(0.0, 1.0, 0.0), 6.283185307179586rad)";

/// The PRD baseline at the workspace-relative `fixture`.
fn baseline_path(fixture: &str) -> PathBuf {
    reify_test_support::workspace_root::workspace_root().join(fixture)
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

/// B5, inline: the compiler's `single(ResolveSelector(..))` resolves through
/// the world's selector coercion at the mirror's Realize slot, then the
/// selected face's feature datum, `.plane`, feeds the mirror.
#[test]
fn an_inline_plane_datum_of_a_single_face_selection_feeds_mirror() {
    let source = "structure P {
    let b = box(10mm, 20mm, 30mm)
    let r = mirror(b, single(faces_by_normal(b, dir(0, 0, 1), 1deg)).plane)
}";
    let Some(result) = build_source_with_occt(source, "inline plane datum of a single face (B5)")
    else {
        return;
    };

    assert_r_built(&result);
}

/// A selector bound to a `List<Geometry>` fn parameter resolves inside the
/// callee. `P.n == 6` is the assertion that decides it: unresolved, `fs.count`
/// on the selector is undef. The mirror half shows only that a face returned
/// from a callee can feed an op; it would build without the parameter
/// resolving, since `fs[0]` on a selector resolves through the index coercion.
#[test]
fn a_selector_bound_to_a_list_of_geometry_fn_param_resolves_inside_the_callee() {
    let source = "fn count_of(fs : List<Geometry>) -> Int { fs.count }
fn first_of(fs : List<Geometry>) -> Geometry { fs[0] }
structure P {
    let b = box(10mm, 20mm, 30mm)
    let n = count_of(faces(b))
    let r = mirror(b, first_of(faces_by_normal(b, dir(1, 0, 0), 1deg)).plane)
}";
    let Some(result) = build_source_with_occt(source, "selector at a List<Geometry> fn param")
    else {
        return;
    };

    assert_r_built(&result);
    assert_eq!(
        result.values.get(&ValueCellId::new("P", "n")),
        Some(&Value::Int(6))
    );
}

/// B17: the default `Inner` instance builds; the param-overridden `Outer.a`
/// re-realizes with no realized world, so its inline datum awaits
/// realization and its per-instance compile error carries that code.
#[test]
fn an_overridden_instance_inline_datum_is_a_coded_error() {
    let name = "tests/prd-gate/fixtures/realized_world_override_instance_datum.ri";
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
    let name = "tests/prd-gate/fixtures/realized_world_datum_axis_let.ri";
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

/// Revising `P.o`'s undef cause asks for the box's ambiguous axis before
/// `Q`'s pattern does. The revision reports nothing, so it must leave the
/// walk's one report of that ambiguity to the pattern.
#[test]
fn revising_an_undef_cause_leaves_the_datum_report_to_a_later_op() {
    let source = "structure P {
    let body = box(2mm, 2mm, 2mm)
    param o : Point3<Length> = body.axis.origin
}

structure Q {
    sub a = P()
    let r = circular_pattern(self.a.body, self.a.body.axis, 4, 90deg)
}";
    let Some((compiled, mut engine)) = occt_engine(source, "revised cause, later op") else {
        return;
    };
    engine.set_capture_undef_causes(true);
    let result = engine.build(&compiled, ExportFormat::Step);

    let ambiguous: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.code == Some(DiagnosticCode::FeatureDatumAmbiguous))
        .collect();
    assert_eq!(
        ambiguous.len(),
        1,
        "the pattern reports the ambiguous axis once, got {:#?}",
        result.diagnostics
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
    let cause = engine.undef_causes().get(&a);
    assert!(
        matches!(
            cause,
            Some(UndefCause::OpContractFailed {
                code: DiagnosticCode::ReceiverRealizationFailed,
                ..
            })
        ),
        "P.a must carry its receiver's failure, got {cause:?}"
    );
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
    assert_eq!(
        result.values.get(&m),
        Some(&Value::Real(7.0)),
        "the compute node owns P.m, so it holds the trampoline's 7, not the fn body's 1"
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

// ── B7: a curated selection resolves at its op's Realize slot ───────────────

/// A 50 × 30 × 10 mm box `b`, the members `lets`, the fillet `r` written as
/// `fillet`, and `v`, the fillet's volume.
fn filleted_box(lets: &str, fillet: &str) -> String {
    format!(
        "structure P {{
    let b = box(50mm, 30mm, 10mm)
    {lets}
    let r = {fillet}
    let v = volume(r)
}}"
    )
}

/// The volume, in m³, of the fillet `filleted_box(lets, fillet)` builds,
/// from a build that reported no error and realized `P.r`.
#[track_caller]
fn fillet_volume(lets: &str, fillet: &str) -> Option<f64> {
    let source = filleted_box(lets, fillet);
    let result = build_source_with_occt(&source, fillet)?;
    assert_r_built(&result);
    match result.values.get(&ValueCellId::new("P", "v")) {
        Some(Value::Scalar { si_value, .. }) => Some(*si_value),
        other => panic!("`{fillet}`: P.v must be the fillet's volume, got {other:?}"),
    }
}

/// The box's volume, 15000 mm³, in m³.
const BOX_VOLUME: f64 = 1.5e-5;

/// What a 1 mm fillet removes along a straight edge `length_m` long, in m³.
fn fillet_removal(length_m: f64) -> f64 {
    (1.0 - std::f64::consts::FRAC_PI_4) * 1e-6 * length_m
}

#[track_caller]
fn assert_volume(got: f64, expected: f64, what: &str) {
    assert!(
        (got - expected).abs() <= 1e-6 * expected,
        "{what}: volume {got:e} m³, expected {expected:e} m³"
    );
}

/// B7: the inline and let-bound all-edges selections fillet exactly what the
/// 2-arg all-edges form does.
#[test]
fn an_inline_or_let_bound_edge_selector_fillets_the_edges_it_selects() {
    let Some(all_edges) = fillet_volume("", "fillet(b, 1mm)") else {
        return;
    };
    assert!(
        all_edges < BOX_VOLUME,
        "the all-edges fillet removes material"
    );

    let inline = fillet_volume("", "fillet(b, edges(b), 1mm)").expect("OCCT is available");
    let let_bound =
        fillet_volume("let e = edges(b)", "fillet(b, e, 1mm)").expect("OCCT is available");

    assert_volume(inline, all_edges, "inline `fillet(b, edges(b), 1mm)`");
    assert_volume(let_bound, all_edges, "let-bound `fillet(b, e, 1mm)`");
}

/// B7: a composed selection, inline or let-bound, fillets both operands'
/// edges: more than either operand alone.
#[test]
fn a_composed_edge_selector_fillets_both_operands_edges() {
    let lets = "let e1 = edges_parallel_to(b, dir(0, 0, 1), 1deg)
    let e2 = edges_parallel_to(b, dir(1, 0, 0), 1deg)";
    let Some(vertical) = fillet_volume(lets, "fillet(b, e1, 1mm)") else {
        return;
    };
    assert_volume(
        vertical,
        BOX_VOLUME - 4.0 * fillet_removal(0.01),
        "the four vertical edges",
    );

    let inline = fillet_volume(lets, "fillet(b, union(e1, e2), 1mm)").expect("OCCT is available");
    let let_bound = fillet_volume(
        &format!("{lets}\n    let u = union(e1, e2)"),
        "fillet(b, u, 1mm)",
    )
    .expect("OCCT is available");

    assert!(
        inline < vertical,
        "`fillet(b, union(e1, e2), 1mm)` must fillet more than e1's edges: \
         {inline:e} m³ vs {vertical:e} m³"
    );
    assert_volume(let_bound, inline, "let-bound `fillet(b, u, 1mm)`");
}

/// B7: an argument that is already a list (`[e]`) fillets its one edge.
#[test]
fn a_list_of_one_relational_edge_fillets_that_edge() {
    let lets = "let top = single(faces_by_normal(b, dir(0, 0, 1), 1deg))
    let side = single(faces_by_normal(b, dir(1, 0, 0), 1deg))
    let e = single(shared_edges(top, side))";
    let Some(one_edge) = fillet_volume(lets, "fillet(b, [e], 1mm)") else {
        return;
    };

    assert_volume(
        one_edge,
        BOX_VOLUME - fillet_removal(0.03),
        "the 30 mm edge shared by the top and +X faces",
    );
}

/// B7: the committed baseline builds.
#[test]
fn the_single_relational_edge_baseline_builds() {
    let Some(result) = compile_and_build_with_occt(
        &baseline_path("tests/prd-gate/fixtures/realized_world_single_relational_edge.ri"),
        "realized_world_single_relational_edge.ri",
    ) else {
        return;
    };

    assert_r_built(&result);
}

/// D16: a curated selection that does not resolve is reported once, by the
/// op: the resolver's own report of why it did not resolve is dropped.
#[test]
fn a_curated_selection_that_does_not_resolve_is_reported_once_by_its_op() {
    let source = "structure P {
    let b = box(50mm, 30mm, 10mm)
    let r = shell_open(b, 1mm, mid_surface(b))
}";
    let Some(result) = build_source_with_occt(source, "unresolved curated faces (D16)") else {
        return;
    };

    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.len() == 1
            && errors[0]
                .message
                .contains("the face selector did not resolve to a concrete face list"),
        "the shell_open op is the one reporter, got {errors:#?}"
    );
    let resolver_reports: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| {
            d.message
                .contains("topology-attribute selector matched no entities")
        })
        .collect();
    assert!(
        resolver_reports.is_empty(),
        "the resolver must not report beside the op, got {resolver_reports:#?}"
    );
}

// ── B8: a selector read by an op and a composition ──────────────────────────

/// `e` feeds both the fillet `r` and the composition `u`.
const SHARED_SELECTOR: &str = "structure P {
    param radius : Length = 1mm
    let b = box(50mm, 30mm, 10mm)
    let e = edges_parallel_to(b, dir(0, 0, 1), 1deg)
    let e2 = edges_parallel_to(b, dir(1, 0, 0), 1deg)
    let r = fillet(b, e, radius)
    let u = union(e, e2)
}";

/// `P.e` and `P.u` hold their selector descriptors.
#[track_caller]
fn assert_selector_descriptors_kept(values: &reify_ir::ValueMap, what: &str) {
    for member in ["e", "u"] {
        let value = values.get(&ValueCellId::new("P", member));
        assert!(
            matches!(value, Some(Value::Selector(_))),
            "{what}: P.{member} must hold its selector descriptor, got {value:?}"
        );
    }
}

/// A render shipped a mesh for the fillet `P.r`, realization 1.
#[track_caller]
fn assert_fillet_rendered(result: &reify_eval::TessellateResult, what: &str) {
    assert_no_errors(&result.diagnostics, what);
    assert!(
        result
            .meshes
            .iter()
            .any(|m| m.entity_path == "P#realization[1]"),
        "{what}: the fillet must be rendered, got meshes for {:?}",
        result
            .meshes
            .iter()
            .map(|m| &m.entity_path)
            .collect::<Vec<_>>()
    );
    assert_selector_descriptors_kept(&result.values, what);
}

#[track_caller]
fn assert_no_errors(diagnostics: &[reify_core::Diagnostic], what: &str) {
    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "{what}: no error expected, got {errors:#?}"
    );
}

#[test]
fn a_shared_selector_keeps_its_descriptor_through_build() {
    let Some(result) = build_source_with_occt(SHARED_SELECTOR, "shared selector (B8)") else {
        return;
    };

    assert_r_built(&result);
    assert_selector_descriptors_kept(&result.values, "build");
}

#[test]
fn a_shared_selector_keeps_its_descriptor_through_a_cold_tessellate() {
    let Some((compiled, mut engine)) = occt_engine(SHARED_SELECTOR, "shared selector (B8)") else {
        return;
    };

    let result = engine.tessellate_realizations(&compiled);

    assert_fillet_rendered(&result, "cold tessellate");
}

#[test]
fn a_shared_selector_keeps_its_descriptor_through_selective_warm_renders() {
    let Some((compiled, mut engine)) = occt_engine(SHARED_SELECTOR, "shared selector (B8)") else {
        return;
    };
    let fillet = NodeId::Realization(RealizationNodeId::new("P", 1));
    engine.eval(&compiled);
    engine.set_demand_selective([fillet]);

    let first = engine
        .tessellate_snapshot(&compiled)
        .expect("tessellate_snapshot answers after eval()");
    assert_fillet_rendered(&first, "first render");
    // Nothing changed, so nothing is re-rendered.
    let second = engine
        .tessellate_snapshot(&compiled)
        .expect("tessellate_snapshot answers again");
    assert_no_errors(&second.diagnostics, "second render");
    assert_selector_descriptors_kept(&second.values, "second render");

    engine
        .edit_param(ValueCellId::new("P", "radius"), Value::length(0.002))
        .expect("editing the fillet radius succeeds");
    let result = engine
        .tessellate_snapshot(&compiled)
        .expect("tessellate_snapshot answers after the edit");
    assert_fillet_rendered(&result, "render after the radius edit");
}
