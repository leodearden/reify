// SPDX-License-Identifier: AGPL-3.0-or-later

//! Trampoline for `fdm::as_printed_material_r_fast` — the R-fast (bottom-rung)
//! producer of a heterogeneous `Field<Point3<Length>, AnisotropicMaterial>`
//! for an FDM-printed body (task δ / 3786).
//!
//! # Why a ComputeNode and not a plain builtin
//!
//! Computing the wall / skin / infill zones needs the body's geometry — its
//! axis-aligned bounding box. Only compute-node trampolines receive
//! [`RealizationReadHandle`]s, so the AABB (from the realization mesh vertices)
//! is reachable only here. R-fast uses the AABB faces as the γ distance-probe
//! surface — exact for box bodies (the δ user-observable signal), an R-fast
//! approximation for general bodies (face-partitioned OCCT probes are a
//! higher-rung concern).
//!
//! # Data flow
//!
//! `value_inputs = [body, FDMProcess, AsPrintedOptions]` (the stdlib fn arg
//! order). The trampoline:
//!   1. decodes the FDMProcess (walls / top_bottom_layers / layer_height /
//!      build_direction / infill_density / infill_pattern / base material) and
//!      AsPrintedOptions (line_width / coupon / orthotropic) through
//!      [`super::stdlib_inputs`],
//!   2. derives the body AABB from `realization_inputs[0]`'s mesh vertices,
//!   3. runs the β effective-property correlation once per zone — dense
//!      (Wall & Skin, ρ = 1) and infill (ρ = infill_density),
//!   4. builds three `AnisotropicMaterial` values (a transverse-isotropic — or,
//!      opt-in, orthotropic — law plus one shared `Frame` datum whose
//!      axial / z-axis is the build direction, so build-Z is the weakest axis),
//!      and
//!   5. packs them as a `Value::Field { source: AsPrintedZones, .. }` whose
//!      lambda slot is the 7-element zone payload documented on
//!      [`reify_ir::FieldSourceKind::AsPrintedZones`].
//!
//! Sampling (`reify_expr::sample_field_at`) reconstructs the γ box + params,
//! classifies the query point, and returns the matching precomputed material.
//! The solver-side consumption of the heterogeneous field is task ε's scope;
//! δ produces the value only.

use std::sync::Arc;

use reify_core::{DimensionVector, Type};
use reify_fdm::{
    AxisAlignedBox, DEFAULT_TOP_BOTTOM_NORMAL_THRESHOLD, OrthotropicConstants,
    TransverseIsoConstants, Zone, ZoneProcessParams, effective_orthotropic,
    effective_transverse_isotropic, zone_solid_fraction,
};
use reify_ir::{FieldSourceKind, OpaqueState, UnitVec3, Value};

use super::stdlib_inputs::{
    AsPrintedOptions, DecodeStdlibInput, FdmProcess, InputDecodeError, positional,
};
use super::structure;
use crate::{CancellationHandle, ComputeOutcome, RealizationReadHandle};

/// `@optimized("fdm::as_printed_material_r_fast")` ComputeNode trampoline.
///
/// Returns [`ComputeOutcome::Completed`] with a
/// `Value::Field { source: AsPrintedZones }`, or the [`degraded_field`] while
/// the body has no realized mesh content. A faulty `FDMProcess` or
/// `AsPrintedOptions` is a coded [`ComputeOutcome::Failed`], and an unresolved
/// one a quiet `Failed`, through [`InputDecodeError::into_failed`].
pub fn as_printed_material_r_fast_trampoline(
    value_inputs: &[Value],
    realization_inputs: &[RealizationReadHandle],
    _options: &Value,
    _prior_warm_state: Option<&OpaqueState>,
    _cancellation: &CancellationHandle,
) -> ComputeOutcome {
    match build_as_printed_field(value_inputs, realization_inputs) {
        Ok(field) => ComputeOutcome::Completed {
            result: field,
            new_warm_state: None,
            cost_per_byte: None,
            diagnostics: Vec::new(),
            structured_detail: vec![],
        },
        Err(err) => err.into_failed(AS_PRINTED_MATERIAL),
    }
}

/// The builtin both as-printed rungs (R-fast and R0) implement, named in their
/// rejection diagnostics.
pub(crate) const AS_PRINTED_MATERIAL: &str = "as_printed_material";

/// Build the `AsPrintedZones` material field from the decoded inputs, or the
/// [`degraded_field`] while the body has no realized mesh content.
fn build_as_printed_field(
    value_inputs: &[Value],
    realization_inputs: &[RealizationReadHandle],
) -> Result<Value, InputDecodeError> {
    // Both decodes run before the realization lookup, so a fault never
    // depends on whether the body has mesh content yet.
    let process = FdmProcess::decode(positional(value_inputs, 1, "process")?)?;
    let options = AsPrintedOptions::decode(positional(value_inputs, 2, "options")?)?;
    let Some(aabb) = body_aabb(realization_inputs) else {
        return Ok(degraded_field());
    };

    // The build axis is the (weak) axial direction; align the material frame's
    // z-axis with it so build-Z is the weakest axis (PRD C4 invariant).
    let cos_threshold = DEFAULT_TOP_BOTTOM_NORMAL_THRESHOLD;
    let frame = material_frame(process.build_direction);
    let (base, pattern, coupon) = (process.material, process.infill_pattern, &options.coupon);

    // ── Per-zone β correlation: dense (Wall & Skin) vs infill ──────────────────
    let dense_rho = zone_solid_fraction(Zone::Wall, process.infill_density); // 1.0
    let infill_rho = zone_solid_fraction(Zone::Infill, process.infill_density);

    let (mat_dense, mat_infill) = if options.orthotropic {
        (
            orthotropic_material(
                effective_orthotropic(base, dense_rho, pattern, coupon),
                &frame,
            ),
            orthotropic_material(
                effective_orthotropic(base, infill_rho, pattern, coupon),
                &frame,
            ),
        )
    } else {
        (
            transverse_iso_material(
                effective_transverse_isotropic(base, dense_rho, pattern, coupon),
                &frame,
            ),
            transverse_iso_material(
                effective_transverse_isotropic(base, infill_rho, pattern, coupon),
                &frame,
            ),
        )
    };
    // Walls and skins are both dense perimeters / solid layers.
    let mat_wall = mat_dense.clone();
    let mat_skin = mat_dense;

    // ── Pack the AsPrintedZones lambda payload (storage contract on
    //    reify_ir::FieldSourceKind::AsPrintedZones) ──────────────────────────────
    let params_list = zone_params_value(&ZoneProcessParams {
        walls: process.walls,
        top_bottom_layers: process.top_bottom_layers,
        layer_height: process.layer_height,
        line_width: options.line_width,
        build_direction: process.build_direction.components(),
    });
    let lambda = Value::List(vec![
        super::point3_length(aabb.min),
        super::point3_length(aabb.max),
        params_list,
        Value::Real(cos_threshold),
        mat_wall,
        mat_skin,
        mat_infill,
    ]);
    Ok(as_printed_field_value(lambda))
}

/// The positional `params` slot of the `AsPrintedZones` lambda,
/// `[walls, top_bottom_layers, layer_height, line_width, bx, by, bz]`: the two
/// band widths are typed `Length` (SI metres); the counts and the unit build
/// direction are dimensionless `Value::Real`. Both rungs pass decoded, hence
/// finite, params; debug builds assert it.
pub(crate) fn zone_params_value(params: &ZoneProcessParams) -> Value {
    debug_assert!(params.is_finite(), "non-finite zone params {params:?}");
    let [bx, by, bz] = params.build_direction;
    Value::List(vec![
        Value::Real(f64::from(params.walls)),
        Value::Real(f64::from(params.top_bottom_layers)),
        super::length(params.layer_height),
        super::length(params.line_width),
        Value::Real(bx),
        Value::Real(by),
        Value::Real(bz),
    ])
}

/// Wrap a lambda payload as the `Field<Point3<Length>, AnisotropicMaterial>`
/// produced by this node.
pub(crate) fn as_printed_field_value(lambda: Value) -> Value {
    Value::Field {
        domain_type: Type::point3(Type::length()),
        codomain_type: Type::StructureRef("AnisotropicMaterial".to_string()),
        source: FieldSourceKind::AsPrintedZones,
        lambda: Arc::new(lambda),
    }
}

/// The field for a body with no realized mesh content, which is every case
/// [`body_aabb`] reads as `None`: no realization handle, no surface or volume
/// mesh, or an empty vertex buffer. It is a well-typed `AsPrintedZones` field
/// whose lambda is `Undef`, so every `sample_field_at` falls through to
/// `Undef`, and it carries no diagnostic.
fn degraded_field() -> Value {
    as_printed_field_value(Value::Undef)
}

// ── Realization → AABB ──────────────────────────────────────────────────────

/// Derive the body's axis-aligned bounding box from `realization_inputs[0]`'s
/// mesh vertices (surface or volume). `None` when no handle, no mesh content, or
/// an empty vertex buffer.
fn body_aabb(realization_inputs: &[RealizationReadHandle]) -> Option<AxisAlignedBox> {
    let handle = realization_inputs.first()?;
    if let Some(mesh) = handle.surface_mesh() {
        aabb_from_vertices(&mesh.vertices)
    } else if let Some(vol) = handle.volume_mesh() {
        aabb_from_vertices(&vol.vertices)
    } else {
        None
    }
}

/// Component-wise min/max over a flat stride-3 `[x, y, z, …]` vertex buffer.
/// `None` if the buffer holds no complete vertex.
fn aabb_from_vertices(vertices: &[f32]) -> Option<AxisAlignedBox> {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let mut any = false;
    for c in vertices.chunks_exact(3) {
        any = true;
        for k in 0..3 {
            let v = c[k] as f64;
            if v < min[k] {
                min[k] = v;
            }
            if v > max[k] {
                max[k] = v;
            }
        }
    }
    any.then_some(AxisAlignedBox { min, max })
}

// ── AnisotropicMaterial value construction ──────────────────────────────────

/// Build an `AnisotropicMaterial { law: TransverseIsotropicMaterial, frame }`
/// value from β transverse-isotropic constants.
fn transverse_iso_material(c: TransverseIsoConstants, frame: &Value) -> Value {
    let law = structure(
        "TransverseIsotropicMaterial",
        vec![
            ("e_in_plane", pressure(c.e_in_plane)),
            ("e_axial", pressure(c.e_axial)),
            ("nu_in_plane", Value::Real(c.nu_in_plane)),
            ("nu_axial", Value::Real(c.nu_axial)),
            ("g_axial", pressure(c.g_axial)),
            ("density", mass_density(c.density)),
            ("e_in_plane_provenance", empty_provenance()),
            ("e_axial_provenance", empty_provenance()),
            ("nu_in_plane_provenance", empty_provenance()),
            ("nu_axial_provenance", empty_provenance()),
            ("g_axial_provenance", empty_provenance()),
            ("density_provenance", empty_provenance()),
        ],
    );
    anisotropic_material(law, frame)
}

/// Build an `AnisotropicMaterial { law: OrthotropicMaterial, frame }` value from
/// β orthotropic constants (the opt-in known-unidirectional-raster path).
pub(crate) fn orthotropic_material(c: OrthotropicConstants, frame: &Value) -> Value {
    let law = structure(
        "OrthotropicMaterial",
        vec![
            ("e1", pressure(c.e1)),
            ("e2", pressure(c.e2)),
            ("e3", pressure(c.e3)),
            ("g12", pressure(c.g12)),
            ("g13", pressure(c.g13)),
            ("g23", pressure(c.g23)),
            ("nu12", Value::Real(c.nu12)),
            ("nu13", Value::Real(c.nu13)),
            ("nu23", Value::Real(c.nu23)),
            ("density", mass_density(c.density)),
            ("e1_provenance", empty_provenance()),
            ("e2_provenance", empty_provenance()),
            ("e3_provenance", empty_provenance()),
            ("g12_provenance", empty_provenance()),
            ("g13_provenance", empty_provenance()),
            ("g23_provenance", empty_provenance()),
            ("nu12_provenance", empty_provenance()),
            ("nu13_provenance", empty_provenance()),
            ("nu23_provenance", empty_provenance()),
            ("density_provenance", empty_provenance()),
        ],
    );
    anisotropic_material(law, frame)
}

fn anisotropic_material(law: Value, frame: &Value) -> Value {
    structure(
        "AnisotropicMaterial",
        vec![("law", law), ("frame", frame.clone())],
    )
}

/// One shared material frame whose z-axis is the (weak) build axis; the
/// in-plane x/y axes are an arbitrary orthonormal complement (the
/// transverse-isotropic isotropy plane makes their in-plane orientation
/// observationally irrelevant).
fn material_frame(build_z: UnitVec3) -> Value {
    let z = build_z.components();
    let (x_axis, y_axis) = orthonormal_complement(z);
    material_frame_value([x_axis, y_axis, z])
}

/// The `Frame` datum at the origin whose x, y and z axes are `axes`, as
/// `AnisotropicMaterial.frame` declares it. `Value::Undef`, with a logged
/// warning naming the failed check, if `axes` is not a right-handed orthonormal
/// basis. Both as-printed constructions start from a unit z and orthogonalise
/// to rounding for every input, so reaching that arm is a minter bug.
pub(crate) fn material_frame_value(axes: [[f64; 3]; 3]) -> Value {
    match reify_ir::basis_quaternion(axes) {
        Ok([w, x, y, z]) => Value::Frame {
            origin: Box::new(super::point3_length([0.0, 0.0, 0.0])),
            basis: Box::new(Value::Orientation { w, x, y, z }),
        },
        Err(not_a_rotation) => {
            tracing::warn!(
                ?axes,
                %not_a_rotation,
                "as-printed material frame is not a rotation; the zone material degrades to Undef"
            );
            Value::Undef
        }
    }
}

/// An empty-citation `MaterialPropertyProvenance` (structurally present, content
/// blank) — the δ correlations are Rust-side; the user-facing citation surface
/// is the stdlib `FDMCorrelationDefaults`.
fn empty_provenance() -> Value {
    structure(
        "MaterialPropertyProvenance",
        vec![
            ("source", Value::String(String::new())),
            ("reference", Value::String(String::new())),
            ("notes", Value::String(String::new())),
        ],
    )
}

// ── small value/geometry helpers ────────────────────────────────────────────

fn pressure(si: f64) -> Value {
    Value::Scalar {
        si_value: si,
        dimension: DimensionVector::PRESSURE,
    }
}

fn mass_density(si: f64) -> Value {
    Value::Scalar {
        si_value: si,
        dimension: DimensionVector::MASS_DENSITY,
    }
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Two unit vectors forming a right-handed orthonormal basis with the unit
/// `z` axis. Picks a reference axis not parallel to `z`, then crosses.
fn orthonormal_complement(z: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let reference = if z[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let x = UnitVec3::from_vector(cross(reference, z)).map_or([1.0, 0.0, 0.0], |x| x.components());
    let y = cross(z, x);
    (x, y)
}

// ── Rung → compute-key bridge (task ι / 3791, step-3 RED → step-4 GREEN) ────

/// Map a [`reify_fdm::Rung`] to the name of the registered compute-target
/// that produces the corresponding `AsPrintedZones` material field.
///
/// The returned string is the exact target string passed to
/// [`crate::compute_targets::register_compute_fns`] for the matching
/// trampoline:
/// - `Rung::RFast` → `"fdm::as_printed_material_r_fast"` (δ / 3786)
/// - `Rung::R0`    → `"fdm::as_printed_material_r0"` (θ / 3790)
///
/// This is the eval-side bridge from the abstract rung (domain knowledge in
/// `reify-fdm`) to the concrete registered producer (registry in `reify-eval`).
pub fn rung_compute_key(rung: reify_fdm::Rung) -> &'static str {
    match rung {
        reify_fdm::Rung::RFast => "fdm::as_printed_material_r_fast",
        reify_fdm::Rung::R0 => "fdm::as_printed_material_r0",
    }
}

#[cfg(test)]
mod iota_tests {
    use super::rung_compute_key;
    use reify_fdm::Rung;

    /// step-3 RED: `rung_compute_key` maps each rung to the exact registered
    /// target string. Fails to compile until step-4 adds `rung_compute_key`.
    #[test]
    fn rung_compute_key_r_fast_matches_registered_name() {
        assert_eq!(
            rung_compute_key(Rung::RFast),
            "fdm::as_printed_material_r_fast",
            "RFast rung must map to the δ registered target name"
        );
    }

    #[test]
    fn rung_compute_key_r0_matches_registered_name() {
        assert_eq!(
            rung_compute_key(Rung::R0),
            "fdm::as_printed_material_r0",
            "R0 rung must map to the θ registered target name"
        );
    }

    /// step-3 RED: both rung keys returned by `rung_compute_key` must be
    /// registered in `register_compute_fns`.
    #[test]
    fn rung_keys_are_registered_in_compute_dispatch() {
        use reify_test_support::mocks::MockConstraintChecker;
        let mut engine = crate::Engine::new(crate::SolverPosture::SolverFree, Box::new(MockConstraintChecker::new()), None);
        crate::compute_targets::register_compute_fns(&mut engine);
        for rung in [Rung::RFast, Rung::R0] {
            let key = rung_compute_key(rung);
            assert!(
                engine.compute_dispatch(key).is_some(),
                "rung {rung:?} key {key:?} must be registered in compute dispatch"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── S15 α T1/T2 (task 8674) and υ (task 9293): a faulty FDM input fails
    //    through `into_failed` on both rungs

    use reify_core::DiagnosticCode;
    use reify_core::direction::DIRECTION_MIGRATION_HINT;

    use super::super::as_printed_material_r0::as_printed_material_r0_trampoline;
    use super::super::stdlib_inputs::test_support::{
        as_printed_options, assert_one_coded_error, assert_quiet_failure, fdm_process,
        hand_built_material, material_missing_poisson_ratio, material_with_length_youngs_modulus,
        steel_density, with_field, without_field,
    };

    type Trampoline = fn(
        &[Value],
        &[RealizationReadHandle],
        &Value,
        Option<&OpaqueState>,
        &CancellationHandle,
    ) -> ComputeOutcome;

    /// Both rungs, each fed `[gcode, FDMProcess, AsPrintedOptions]` and no
    /// realization: R-fast ignores the G-code, R0 reads no realization.
    const RUNGS: [(&str, Trampoline); 2] = [
        ("R-fast", as_printed_material_r_fast_trampoline),
        ("R0", as_printed_material_r0_trampoline),
    ];

    /// One external-perimeter bead, which R0 parses to a non-empty toolpath.
    const ONE_BEAD_GCODE: &str = "\
M83
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
G1 Z0.2 F7200
;TYPE:External perimeter
;WIDTH:0.45
G1 X0 Y0 F9000
G1 X40 Y0 E2.0
";

    fn run(rung: Trampoline, process: Value) -> ComputeOutcome {
        rung(
            &[
                Value::String(ONE_BEAD_GCODE.to_string()),
                process,
                as_printed_options(),
            ],
            &[],
            &Value::Undef,
            None,
            &CancellationHandle::new(),
        )
    }

    fn process_with(key: &str, field: Value) -> Value {
        with_field(fdm_process(), key, field)
    }

    fn process_with_material(material: Value) -> Value {
        process_with("material", material)
    }

    #[test]
    fn a_hand_built_base_material_missing_a_field_fails_naming_the_trait_path() {
        for (_, trampoline) in RUNGS {
            let outcome = run(
                trampoline,
                process_with_material(material_missing_poisson_ratio()),
            );
            assert_one_coded_error(
                &outcome,
                DiagnosticCode::ComputeInputMalformed,
                "ElasticMaterial.poisson_ratio",
            );
        }
    }

    #[test]
    fn a_length_base_youngs_modulus_is_rejected_naming_the_trait_path() {
        for (_, trampoline) in RUNGS {
            let outcome = run(
                trampoline,
                process_with_material(material_with_length_youngs_modulus()),
            );
            assert_one_coded_error(
                &outcome,
                DiagnosticCode::DimensionedArgRejected,
                "ElasticMaterial.youngs_modulus",
            );
        }
    }

    #[test]
    fn a_none_or_missing_layer_height_fails_naming_its_path() {
        for (_, trampoline) in RUNGS {
            for process in [
                process_with("layer_height", Value::Option(None)),
                without_field(fdm_process(), "layer_height"),
            ] {
                assert_one_coded_error(
                    &run(trampoline, process),
                    DiagnosticCode::ComputeInputMalformed,
                    "FDMProcess.layer_height",
                );
            }
        }
    }

    /// A vector build direction, the old `vec3(0, 0, 1)` +Z spelling
    /// included, is the Direction decoder's refusal on both rungs, never +Z.
    #[test]
    fn a_vector_build_direction_fails_naming_its_path_on_both_rungs() {
        for (rung, trampoline) in RUNGS {
            for vector in [
                reify_test_support::vec3_dimensionless(0.0, 0.0, 1.0),
                reify_test_support::vec3_dimensionless(0.0, 0.0, 0.0),
            ] {
                let outcome = run(trampoline, process_with("build_direction", vector));
                let diagnostic = assert_one_coded_error(
                    &outcome,
                    DiagnosticCode::ComputeInputMalformed,
                    "FDMProcess.build_direction",
                );
                assert!(
                    diagnostic.message.ends_with(DIRECTION_MIGRATION_HINT),
                    "{rung}: {:?}",
                    diagnostic.message
                );
            }
        }
    }

    #[test]
    fn a_process_without_a_material_fails_naming_its_path() {
        for (_, trampoline) in RUNGS {
            assert_one_coded_error(
                &run(trampoline, without_field(fdm_process(), "material")),
                DiagnosticCode::ComputeInputMalformed,
                "FDMProcess.material",
            );
        }
    }

    /// Undef in, a quiet `Failed` out: an unresolved modulus, material or
    /// process is no Error, and no degraded field either.
    #[test]
    fn an_unresolved_modulus_material_or_process_fails_quietly() {
        let undef_modulus = hand_built_material(vec![
            ("youngs_modulus", Value::Undef),
            ("poisson_ratio", Value::Real(0.35)),
            ("density", steel_density()),
        ]);
        for (_, trampoline) in RUNGS {
            for process in [
                process_with_material(undef_modulus.clone()),
                process_with_material(Value::Undef),
                process_with("build_direction", Value::Undef),
                Value::Undef,
            ] {
                assert_quiet_failure(&run(trampoline, process));
            }
        }
    }

    /// R-fast's one degraded path: complete inputs whose body has no
    /// realized mesh content (here, no realization handle at all).
    #[test]
    fn complete_inputs_on_an_unrealized_body_degrade_on_r_fast() {
        match run(as_printed_material_r_fast_trampoline, fdm_process()) {
            ComputeOutcome::Completed {
                result: Value::Field { lambda, .. },
                diagnostics,
                ..
            } => {
                assert!(matches!(*lambda, Value::Undef), "{lambda:?}");
                assert!(diagnostics.is_empty(), "{diagnostics:?}");
            }
            other => panic!("expected the degraded Completed field, got {other:?}"),
        }
    }

    #[test]
    fn material_frame_is_a_frame_datum_carrying_the_build_direction_and_its_complement() {
        let n = 14.0_f64.sqrt();
        for build_z in [[0.0, 0.0, 1.0], [1.0 / n, 2.0 / n, 3.0 / n]] {
            let frame =
                material_frame(UnitVec3::from_vector(build_z).expect("a unit build direction"));
            assert!(
                matches!(frame, Value::Frame { .. }),
                "the as-printed frame must be the Frame datum, not a MaterialFrame \
                 StructureInstance: {frame:?}"
            );
            let rows = reify_ir::frame_basis(&frame).expect("a Frame has a basis");
            let (x_axis, y_axis) = orthonormal_complement(build_z);
            for (axis, want) in [x_axis, y_axis, build_z].into_iter().enumerate() {
                for c in 0..3 {
                    assert!(
                        (rows[axis][c] - want[c]).abs() <= 1e-12,
                        "{build_z:?} axis {axis}: got {rows:?}, want {want:?}"
                    );
                }
            }
        }
    }
}
