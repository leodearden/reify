// SPDX-License-Identifier: AGPL-3.0-or-later

//! Trampoline-level integration test for `fdm::as_printed_material_r0`
//! (task θ / 3790, step-9 RED → step-10 GREEN).
//!
//! Builds the trampoline inputs by hand — `value_inputs = [Value::String(gcode),
//! FDMProcess, AsPrintedOptions]`, NO realization handles (the R0 rung derives
//! its AABB from the parsed toolpath beads, not a body mesh) — invokes the R0
//! trampoline directly, and asserts the produced
//! `Value::Field { source: AsPrintedZones }` carries:
//!   * codomain `AnisotropicMaterial`,
//!   * the 7-element zone payload,
//!   * an AABB derived from the toolpath bead centerlines (mm→SI), and
//!   * per-zone laws that are `OrthotropicMaterial` with build-Z (`e3`) weakest.
//!
//! It then calls the R-fast trampoline on equivalent inputs and asserts the R0
//! field DIFFERS structurally: R0 is orthotropic (law `OrthotropicMaterial`,
//! `e1 ≠ e2`) with a bead-direction frame x-axis, whereas R-fast is
//! transverse-isotropic with an arbitrary build-Z complement x-axis.
//!
//! Fails until step-10 adds `as_printed_material_r0_trampoline` (the symbol is
//! absent, so the test target does not compile — the RED state).

use std::sync::Arc;

use crate::common::as_printed::{
    as_printed_options, assert_coded_failure, assert_quiet_failure, box_mesh, fdm_process, length,
    r0_toolpath_gcode, structure, vec3_dimensionless, with_field,
};
use reify_core::{ContentHash, DiagnosticCode, DimensionVector, RealizationNodeId, Severity, Type};
use reify_eval::compute_targets::as_printed_material::as_printed_material_r_fast_trampoline;
use reify_eval::compute_targets::as_printed_material_r0::as_printed_material_r0_trampoline;
use reify_eval::{CancellationHandle, ComputeOutcome, RealizationReadHandle, RealizedContent};
use reify_fdm::parse_prusaslicer_gcode;
use reify_ir::{FieldSourceKind, Value};
use reify_test_support::make_simple_engine;
use reify_test_support::stdlib_defaults::stdlib_instance;

/// mm → SI metres (mirrors the trampoline's own conversion).
const MM_TO_M: f64 = 1.0e-3;

fn body_handle() -> RealizationReadHandle {
    RealizationReadHandle::new(
        RealizationNodeId::new("body", 0),
        ContentHash(1),
        Some(RealizedContent::SurfaceMesh(Arc::new(box_mesh()))),
    )
}

/// Run the R0 trampoline on arbitrary `value_inputs` (no realization handles —
/// the R0 rung derives its field domain from the toolpath, not a body mesh).
fn run_r0_inputs(value_inputs: &[Value]) -> ComputeOutcome {
    as_printed_material_r0_trampoline(
        value_inputs,
        &[],
        &Value::Undef,
        None,
        &CancellationHandle::new(),
    )
}

/// Run the R0 trampoline on `gcode` + default process/options.
fn run_r0_outcome(gcode: &str) -> ComputeOutcome {
    run_r0_inputs(&[
        Value::String(gcode.to_string()),
        fdm_process(),
        as_printed_options(),
    ])
}

/// The result of a `Completed` R0 run on `gcode` + default process/options.
fn run_r0(gcode: &str) -> Value {
    match run_r0_outcome(gcode) {
        ComputeOutcome::Completed { result, .. } => result,
        other => panic!("expected ComputeOutcome::Completed, got {other:?}"),
    }
}

/// The R0 run on the multi-role gcode with `process` in place of the
/// default.
fn run_r0_process(process: Value) -> ComputeOutcome {
    run_r0_inputs(&[
        Value::String(r0_toolpath_gcode().to_string()),
        process,
        as_printed_options(),
    ])
}

/// Destructure a `Value::Field`, returning `(codomain, source, lambda items)`.
fn field_parts(result: &Value) -> (Type, FieldSourceKind, Vec<Value>) {
    match result {
        Value::Field {
            codomain_type,
            source,
            lambda,
            ..
        } => {
            let items = match lambda.as_ref() {
                Value::List(items) => items.clone(),
                other => panic!("expected lambda Value::List, got {other:?}"),
            };
            (codomain_type.clone(), source.clone(), items)
        }
        other => panic!("expected Value::Field, got {other:?}"),
    }
}

/// The `type_name` of an `AnisotropicMaterial`'s nested `law` StructureInstance
/// (e.g. `OrthotropicMaterial` vs `TransverseIsotropicMaterial`).
fn law_type_name(aniso: &Value) -> String {
    let Value::StructureInstance(data) = aniso else {
        panic!("expected AnisotropicMaterial StructureInstance, got {aniso:?}");
    };
    assert_eq!(data.type_name, "AnisotropicMaterial");
    let law = data.fields.get("law").expect("AnisotropicMaterial.law");
    let Value::StructureInstance(law) = law else {
        panic!("expected law StructureInstance, got {law:?}");
    };
    law.type_name.clone()
}

/// Read a dimensioned `law` constant (e.g. `e1`) from an `AnisotropicMaterial`.
fn law_constant(aniso: &Value, key: &str) -> f64 {
    let Value::StructureInstance(data) = aniso else {
        panic!("expected AnisotropicMaterial StructureInstance, got {aniso:?}");
    };
    let law = data.fields.get("law").expect("AnisotropicMaterial.law");
    let Value::StructureInstance(law) = law else {
        panic!("expected law StructureInstance, got {law:?}");
    };
    match law.fields.get(key) {
        Some(Value::Scalar { si_value, .. }) => *si_value,
        other => panic!("expected law.{key} to be a Scalar, got {other:?}"),
    }
}

/// Read the material frame's x axis (the dominant bead direction for R0, an
/// arbitrary build-Z complement for R-fast).
fn frame_x_axis(aniso: &Value) -> [f64; 3] {
    let Value::StructureInstance(data) = aniso else {
        panic!("expected AnisotropicMaterial StructureInstance, got {aniso:?}");
    };
    let frame = data.fields.get("frame").expect("AnisotropicMaterial.frame");
    reify_ir::frame_basis(frame)
        .unwrap_or_else(|e| panic!("AnisotropicMaterial.frame must be a Frame: {e}"))[0]
}

fn point_components(v: &Value) -> [f64; 3] {
    match v {
        Value::Point(c) | Value::Vector(c) if c.len() == 3 => [
            c[0].as_f64().unwrap(),
            c[1].as_f64().unwrap(),
            c[2].as_f64().unwrap(),
        ],
        other => panic!("expected 3-component Point/Vector, got {other:?}"),
    }
}

/// The toolpath bead-centerline AABB (mm→SI), computed independently from the
/// parser so the test does not hardcode the trampoline's own arithmetic.
fn expected_toolpath_aabb(gcode: &str) -> ([f64; 3], [f64; 3]) {
    let tp = parse_prusaslicer_gcode(gcode).expect("gcode must parse");
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for bead in &tp.beads {
        for p in &bead.centerline {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
    }
    (
        [min[0] * MM_TO_M, min[1] * MM_TO_M, min[2] * MM_TO_M],
        [max[0] * MM_TO_M, max[1] * MM_TO_M, max[2] * MM_TO_M],
    )
}

#[test]
fn r0_trampoline_produces_orthotropic_as_printed_zones_field() {
    let gcode = r0_toolpath_gcode();
    let result = run_r0(gcode);

    // (1) Field<_, AnisotropicMaterial> sourced AsPrintedZones.
    let (codomain, source, items) = field_parts(&result);
    assert!(
        matches!(source, FieldSourceKind::AsPrintedZones),
        "field source must be AsPrintedZones, got {source:?}"
    );
    assert_eq!(
        codomain,
        Type::StructureRef("AnisotropicMaterial".to_string()),
        "field codomain must be AnisotropicMaterial"
    );

    // (2) The lambda slot is the 7-element zone payload.
    assert_eq!(items.len(), 7, "AsPrintedZones lambda must be a 7-element list");

    // (3) The stored AABB matches the toolpath bead extents (mm→SI).
    let (exp_min, exp_max) = expected_toolpath_aabb(gcode);
    let min = point_components(&items[0]);
    let max = point_components(&items[1]);
    for k in 0..3 {
        assert!(
            (min[k] - exp_min[k]).abs() < 1e-12,
            "aabb_min[{k}] {} != {} (toolpath-derived, mm→SI)",
            min[k],
            exp_min[k]
        );
        assert!(
            (max[k] - exp_max[k]).abs() < 1e-12,
            "aabb_max[{k}] {} != {} (toolpath-derived, mm→SI)",
            max[k],
            exp_max[k]
        );
    }
    // Sanity: the snippet spans 40×20 mm in XY → 0.040×0.020 m.
    assert!((max[0] - 0.040).abs() < 1e-12, "x extent 40 mm → 0.040 m");
    assert!((max[1] - 0.020).abs() < 1e-12, "y extent 20 mm → 0.020 m");

    // (4) Every zone law is OrthotropicMaterial with build-Z (e3) the weakest.
    for (name, idx) in [("wall", 4usize), ("skin", 5), ("infill", 6)] {
        let mat = &items[idx];
        assert_eq!(
            law_type_name(mat),
            "OrthotropicMaterial",
            "{name}: R0 zone law must be OrthotropicMaterial"
        );
        let e1 = law_constant(mat, "e1");
        let e2 = law_constant(mat, "e2");
        let e3 = law_constant(mat, "e3");
        assert!(e3 < e1, "{name}: build-Z e3 ({e3}) must be < e1 ({e1})");
        assert!(e3 < e2, "{name}: build-Z e3 ({e3}) must be < e2 ({e2})");
        assert!(e1 >= e2, "{name}: orthotropic e1 ({e1}) ≥ e2 ({e2})");

        // The frame x-axis is the dominant bead direction (+X), a unit vector.
        let x = frame_x_axis(mat);
        let n = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
        assert!((n - 1.0).abs() < 1e-9, "{name}: frame x-axis must be unit, got {x:?}");
    }
}

#[test]
fn r0_field_differs_structurally_from_r_fast() {
    // R0 on the toolpath; R-fast on the equivalent body + same process/options.
    let r0 = run_r0(r0_toolpath_gcode());
    let (_, _, r0_items) = field_parts(&r0);

    let rfast_outcome = as_printed_material_r_fast_trampoline(
        &[Value::Undef, fdm_process(), as_printed_options()],
        &[body_handle()],
        &Value::Undef,
        None,
        &CancellationHandle::new(),
    );
    let rfast = match rfast_outcome {
        ComputeOutcome::Completed { result, .. } => result,
        other => panic!("expected R-fast Completed, got {other:?}"),
    };
    let (_, _, rfast_items) = field_parts(&rfast);

    let r0_wall = &r0_items[4];
    let rfast_wall = &rfast_items[4];

    // (a) Law TYPE differs: R0 orthotropic, R-fast transverse-isotropic.
    assert_eq!(law_type_name(r0_wall), "OrthotropicMaterial");
    assert_eq!(law_type_name(rfast_wall), "TransverseIsotropicMaterial");
    assert_ne!(
        law_type_name(r0_wall),
        law_type_name(rfast_wall),
        "R0 and R-fast zone laws must be different constitutive types"
    );

    // (b) R0 carries a genuine in-plane orthotropy split (e1 ≠ e2) that the
    //     R-fast transverse-isotropic law structurally cannot represent.
    let e1 = law_constant(r0_wall, "e1");
    let e2 = law_constant(r0_wall, "e2");
    assert!(
        (e1 - e2).abs() > 1e-3 * e1,
        "R0 wall must be orthotropic: e1 ({e1}) ≠ e2 ({e2})"
    );

    // (c) The frame x-axis differs: R0 tracks the real bead direction (+X),
    //     R-fast uses an arbitrary build-Z complement.
    let r0_x = frame_x_axis(r0_wall);
    let rfast_x = frame_x_axis(rfast_wall);
    let dx = (r0_x[0] - rfast_x[0]).abs()
        + (r0_x[1] - rfast_x[1]).abs()
        + (r0_x[2] - rfast_x[2]).abs();
    assert!(
        dx > 1e-6,
        "R0 frame x-axis {r0_x:?} must differ from R-fast {rfast_x:?}"
    );
}

/// task 6940: the R0 zone-params slot (lambda items[2]) types its two band
/// widths as `Length` exactly as R-fast does; `line_width` is the mean wall bead
/// width (0.45 mm → SI). The counts and the unit build direction stay
/// dimensionless `Value::Real`.
#[test]
fn r0_trampoline_types_the_zone_param_lengths() {
    let (_, _, items) = field_parts(&run_r0(r0_toolpath_gcode()));
    let Value::List(p) = &items[2] else {
        panic!("expected the params list at items[2], got {:?}", items[2]);
    };
    assert_eq!(p.len(), 7, "params must be a 7-element list");
    assert_eq!(p[2], length(0.0002), "layer_height");
    match &p[3] {
        Value::Scalar {
            si_value,
            dimension,
        } => {
            assert_eq!(*dimension, DimensionVector::LENGTH, "line_width dimension");
            assert!(
                (si_value - 0.45 * MM_TO_M).abs() < 1e-12,
                "line_width {si_value} != mean bead width 0.45 mm"
            );
        }
        other => panic!("line_width must be a Length Scalar, got {other:?}"),
    }
    for idx in [0, 1, 4, 5, 6] {
        assert!(
            matches!(p[idx], Value::Real(_)),
            "params[{idx}] must stay a dimensionless Value::Real, got {:?}",
            p[idx]
        );
    }
}

/// υ #9293: a `;WIDTH:` directive with a non-numeric value is a hard toolpath
/// parse error, a coded `Failed` naming the `gcode` input; never a panic and no
/// longer a degraded field.
#[test]
fn r0_trampoline_fails_naming_gcode_on_malformed_gcode() {
    assert_coded_failure(
        &run_r0_outcome(";WIDTH:notanumber\n"),
        DiagnosticCode::ComputeInputMalformed,
        "gcode",
    );
}

/// task 6940 → υ #9293: every bead width parses to +inf, so no zone's mean
/// bead width, the `line_width` included, is finite and no zone
/// classification is meaningful: a coded `Failed` naming `gcode`. Spelled
/// `inf`, not `NaN`: the parser's width-change test `(new - w).abs() > POS_EPS`
/// is false for NaN, so a `;WIDTH:NaN` directive is silently dropped and the
/// width never becomes non-finite.
#[test]
fn r0_trampoline_fails_naming_gcode_on_a_non_finite_bead_width() {
    let gcode = r0_toolpath_gcode().replace(";WIDTH:0.45", ";WIDTH:inf");
    assert_coded_failure(
        &run_r0_outcome(&gcode),
        DiagnosticCode::ComputeInputMalformed,
        "gcode",
    );
}

/// υ #9293: finite bead widths whose total overflows leave the wall zone's
/// mean bead width, the `line_width`, non-finite: a coded `Failed` naming
/// `gcode`.
#[test]
fn r0_trampoline_fails_naming_gcode_on_bead_widths_with_no_finite_total() {
    let gcode = r0_toolpath_gcode().replace(";WIDTH:0.45", ";WIDTH:1e308");
    assert_coded_failure(
        &run_r0_outcome(&gcode),
        DiagnosticCode::ComputeInputMalformed,
        "gcode",
    );
}

/// υ #9293: a defined `gcode` that is not a `String` is a coded `Failed`
/// naming `gcode`.
#[test]
fn r0_trampoline_fails_naming_gcode_on_a_non_string_gcode() {
    assert_coded_failure(
        &run_r0_inputs(&[Value::Int(1), fdm_process(), as_printed_options()]),
        DiagnosticCode::ComputeInputMalformed,
        "gcode",
    );
}

/// υ #9293: a toolpath that lays no bead defines no field domain: a coded
/// `Failed` naming `gcode`.
#[test]
fn r0_trampoline_fails_naming_gcode_on_a_beadless_toolpath() {
    assert_coded_failure(
        &run_r0_outcome("M83\n"),
        DiagnosticCode::ComputeInputMalformed,
        "gcode",
    );
}

/// υ #9293: an unresolved `gcode` fails quietly.
#[test]
fn r0_trampoline_fails_quietly_on_an_undef_gcode() {
    assert_quiet_failure(&run_r0_inputs(&[
        Value::Undef,
        fdm_process(),
        as_printed_options(),
    ]));
}

/// task 6940 → υ #9293: a non-finite `layer_height` has no meaningful skin
/// band: a coded `Failed` naming the field.
#[test]
fn r0_trampoline_fails_on_a_non_finite_layer_height() {
    assert_coded_failure(
        &run_r0_process(with_field(fdm_process(), "layer_height", length(f64::NAN))),
        DiagnosticCode::ComputeInputMalformed,
        "FDMProcess.layer_height",
    );
}

/// direction-typing ζ-d: `build_direction` is a `Direction`, so a vector is
/// a coded `Failed` naming the field whatever it holds, the old +Z spelling
/// included.
#[test]
fn r0_trampoline_fails_on_a_vector_build_direction() {
    for vector in [[0.0, 0.0, 1.0], [0.0, 0.0, f64::INFINITY]] {
        assert_coded_failure(
            &run_r0_process(with_field(
                fdm_process(),
                "build_direction",
                vec3_dimensionless(vector),
            )),
            DiagnosticCode::ComputeInputMalformed,
            "FDMProcess.build_direction",
        );
    }
}

/// direction-typing ζ-d: on R0 too, the stdlib `FDMProcess()` default and an
/// explicit `dir(0, 0, 1)` pack the same zones, the params slot's build axis
/// (lambda items[2][4..7]) bit for bit [0, 0, 1].
#[test]
fn r0_an_explicit_dir_build_direction_packs_the_default_zones_bit_for_bit() {
    let from_default = run_r0_process(stdlib_instance("FDMProcess()"));
    let from_explicit =
        run_r0_process(stdlib_instance("FDMProcess(build_direction: dir(0, 0, 1))"));
    let (
        ComputeOutcome::Completed {
            result: default_field,
            ..
        },
        ComputeOutcome::Completed {
            result: explicit_field,
            ..
        },
    ) = (&from_default, &from_explicit)
    else {
        panic!("both runs must complete: {from_default:?} / {from_explicit:?}");
    };
    assert_eq!(default_field, explicit_field);

    let (_, _, items) = field_parts(default_field);
    let Value::List(params) = &items[2] else {
        panic!("expected the params list at items[2], got {:?}", items[2]);
    };
    let axis: Vec<u64> = params[4..7]
        .iter()
        .map(|component| match component {
            Value::Real(x) => x.to_bits(),
            other => panic!("a build-axis component must be a Value::Real, got {other:?}"),
        })
        .collect();
    assert_eq!(axis, [0.0f64, 0.0, 1.0].map(f64::to_bits));
}

/// υ #9293: `infill_density` is a volume fraction in (0, 1]. A value outside
/// it is a coded `Failed` naming the field; a NaN one never reaches the R0
/// laws' domain assertion.
#[test]
fn r0_trampoline_fails_on_an_infill_density_outside_zero_to_one() {
    for outside in [f64::NAN, 0.0, 1.5] {
        assert_coded_failure(
            &run_r0_process(with_field(
                fdm_process(),
                "infill_density",
                Value::Real(outside),
            )),
            DiagnosticCode::ComputeInputMalformed,
            "FDMProcess.infill_density",
        );
    }
}

/// The trampoline marshals an arbitrary value graph, so the second input may
/// not be resolved yet: an `Undef` process fails quietly, never panics.
#[test]
fn r0_trampoline_fails_quietly_on_an_undef_process() {
    assert_quiet_failure(&run_r0_process(Value::Undef));
}

/// An `FDMProcess` struct missing every field fails on the first one the
/// decoder reads, as a coded `Failed` naming an `FDMProcess.` path.
#[test]
fn r0_trampoline_fails_on_an_fdm_process_missing_its_fields() {
    assert_coded_failure(
        &run_r0_process(structure("FDMProcess", vec![])),
        DiagnosticCode::ComputeInputMalformed,
        "FDMProcess.",
    );
}

/// step-11: `register_compute_fns` installs the R0 rung under
/// `fdm::as_printed_material_r0` — the "register as the R0 rung" deliverable —
/// while the existing R-fast rung (`fdm::as_printed_material_r_fast`) stays
/// registered, so both fidelity rungs coexist in the dispatch registry.
///
/// RED until step-12 adds the registration line: `compute_dispatch` returns
/// `None` for the R0 key.
#[test]
fn register_compute_fns_installs_fdm_as_printed_material_r0() {
    let mut engine = make_simple_engine();
    reify_eval::compute_targets::register_compute_fns(&mut engine);

    assert!(
        engine
            .compute_dispatch("fdm::as_printed_material_r0")
            .is_some(),
        "register_compute_fns must install the R0 rung under 'fdm::as_printed_material_r0'"
    );
    // Both rungs coexist: the δ R-fast rung must remain registered alongside R0.
    assert!(
        engine
            .compute_dispatch("fdm::as_printed_material_r_fast")
            .is_some(),
        "the R-fast rung must remain registered alongside the R0 rung"
    );
}

/// task 6922 η: the R0 rung reads `FDMProcess.layer_height` through the same
/// dimension-checked reader as R-fast, so a bare number is a coded `Failed`.
#[test]
fn r0_trampoline_rejects_a_bare_layer_height() {
    let process = with_field(fdm_process(), "layer_height", Value::Real(0.0002));
    let outcome = as_printed_material_r0_trampoline(
        &[
            Value::String(r0_toolpath_gcode().to_string()),
            process,
            as_printed_options(),
        ],
        &[],
        &Value::Undef,
        None,
        &CancellationHandle::new(),
    );
    let ComputeOutcome::Failed { diagnostics, .. } = &outcome else {
        panic!("a bare layer_height must yield Failed, got {outcome:?}");
    };
    assert_eq!(
        diagnostics.len(),
        1,
        "exactly one diagnostic, got {diagnostics:?}"
    );
    assert_eq!(diagnostics[0].severity, Severity::Error);
    assert_eq!(
        diagnostics[0].code,
        Some(DiagnosticCode::DimensionedArgRejected)
    );
    assert!(
        diagnostics[0].message.contains("FDMProcess.layer_height"),
        "got {:?}",
        diagnostics[0].message
    );
}
