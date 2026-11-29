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
//!   1. derives the body AABB from `realization_inputs[0]`'s mesh vertices,
//!   2. reads the FDMProcess (walls / top_bottom_layers / layer_height /
//!      build_direction / infill_density / infill_pattern / base material) and
//!      AsPrintedOptions (line_width / coupon / orthotropic),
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
    AxisAlignedBox, BaseElastic, CouponOverride, DEFAULT_TOP_BOTTOM_NORMAL_THRESHOLD, InfillPattern,
    OrthotropicConstants, TransverseIsoConstants, Zone, ZoneProcessParams, effective_orthotropic,
    effective_transverse_isotropic, zone_solid_fraction,
};
use reify_ir::{FieldSourceKind, OpaqueState, StructureInstanceData, Value};

use reify_solver_elastic::IsotropicElastic;

use super::stdlib_inputs::{DecodeStdlibInput, InputDecodeError};
use super::{struct_data, structure};
use crate::arg_acceptance::{
    FieldRejection, density_spec, dimensionless_spec, length_spec, pressure_spec, read_field,
};
use crate::{CancellationHandle, ComputeOutcome, RealizationReadHandle};

/// `@optimized("fdm::as_printed_material_r_fast")` ComputeNode trampoline.
///
/// Returns [`ComputeOutcome::Completed`] with a
/// `Value::Field { source: AsPrintedZones }`. When the inputs are incomplete,
/// the body realization is unavailable, or `layer_height` / `line_width` / a
/// `build_direction` component is non-finite, it degrades honestly to a field
/// whose lambda is [`Value::Undef`] (every sample returns `Undef`) rather than
/// panicking — matching the Undef-for-Field convention of the stdlib surface.
/// A present numeric field the reader refuses — a number of the wrong dimension
/// or a value that is not a number at all — is [`ComputeOutcome::Failed`] with
/// that field's `DimensionedArgRejected` Error (`read_field`'s refusal rule),
/// and a base material missing a declared field is a `ComputeInputMalformed`
/// one.
pub fn as_printed_material_r_fast_trampoline(
    value_inputs: &[Value],
    realization_inputs: &[RealizationReadHandle],
    _options: &Value,
    _prior_warm_state: Option<&OpaqueState>,
    _cancellation: &CancellationHandle,
) -> ComputeOutcome {
    match build_as_printed_field(value_inputs, realization_inputs) {
        Ok(field) => ComputeOutcome::Completed {
            result: field.unwrap_or_else(degraded_field),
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

/// Build the `AsPrintedZones` material field: `Ok(None)` if any required input
/// is missing, unresolved or non-finite (caller degrades to
/// [`degraded_field`]), `Err` if a present numeric field is refused or the
/// base material lacks a declared field.
fn build_as_printed_field(
    value_inputs: &[Value],
    realization_inputs: &[RealizationReadHandle],
) -> Result<Option<Value>, InputDecodeError> {
    let (Some(process), Some(options)) = (
        value_inputs.get(1).and_then(struct_data),
        value_inputs.get(2).and_then(struct_data),
    ) else {
        return Ok(None);
    };

    // Every dimension-checked read runs before the realization lookup, so a
    // rejection never depends on whether the body has realized yet.
    let layer_height = read_field(process, "layer_height", &length_spec()).map_err(in_process)?;
    let infill_density =
        read_field(process, "infill_density", &dimensionless_spec()).map_err(in_process)?;
    let base = read_base_elastic(process)?;
    let line_width = read_field(options, "line_width", &length_spec()).map_err(in_options)?;
    let coupon = read_coupon(options).map_err(in_options)?;

    let (
        Some(layer_height),
        Some(infill_density),
        Some(base),
        Some(line_width),
        Some(walls),
        Some(top_bottom_layers),
        Some(build_direction),
        Some(aabb),
    ) = (
        layer_height,
        infill_density,
        base,
        line_width,
        field_int(process, "walls"),
        field_int(process, "top_bottom_layers"),
        field_vec3(process, "build_direction"),
        body_aabb(realization_inputs),
    )
    else {
        return Ok(None);
    };
    let walls = walls.max(0) as u32;
    let top_bottom_layers = top_bottom_layers.max(0) as u32;
    let pattern = read_pattern(process);
    let orthotropic = matches!(options.fields.get("orthotropic"), Some(Value::Bool(true)));

    // The build axis is the (weak) axial direction; align the material frame's
    // z-axis with it so build-Z is the weakest axis (PRD C4 invariant). A
    // finite but zero-length build_direction falls back to +Z.
    let build_unit = unit3(build_direction).unwrap_or([0.0, 0.0, 1.0]);
    let cos_threshold = DEFAULT_TOP_BOTTOM_NORMAL_THRESHOLD;
    let frame = material_frame(build_unit);

    // ── Per-zone β correlation: dense (Wall & Skin) vs infill ──────────────────
    let dense_rho = zone_solid_fraction(Zone::Wall, infill_density); // 1.0
    // Guard the β domain (ρ ∈ (0, 1]) so a malformed infill_density cannot trip
    // the correlation's debug_assert in test/debug builds.
    let infill_rho = zone_solid_fraction(Zone::Infill, infill_density).clamp(f64::MIN_POSITIVE, 1.0);

    let (mat_dense, mat_infill) = if orthotropic {
        (
            orthotropic_material(
                effective_orthotropic(base, dense_rho, pattern, &coupon),
                &frame,
            ),
            orthotropic_material(
                effective_orthotropic(base, infill_rho, pattern, &coupon),
                &frame,
            ),
        )
    } else {
        (
            transverse_iso_material(
                effective_transverse_isotropic(base, dense_rho, pattern, &coupon),
                &frame,
            ),
            transverse_iso_material(
                effective_transverse_isotropic(base, infill_rho, pattern, &coupon),
                &frame,
            ),
        )
    };
    // Walls and skins are both dense perimeters / solid layers.
    let mat_wall = mat_dense.clone();
    let mat_skin = mat_dense;

    // ── Pack the AsPrintedZones lambda payload (storage contract on
    //    reify_ir::FieldSourceKind::AsPrintedZones) ──────────────────────────────
    let Some(params_list) = zone_params_value(&ZoneProcessParams {
        walls,
        top_bottom_layers,
        layer_height,
        line_width,
        build_direction: build_unit,
    }) else {
        return Ok(None);
    };
    let lambda = Value::List(vec![
        super::point3_length(aabb.min),
        super::point3_length(aabb.max),
        params_list,
        Value::Real(cos_threshold),
        mat_wall,
        mat_skin,
        mat_infill,
    ]);
    Ok(Some(as_printed_field_value(lambda)))
}

/// The positional `params` slot of the `AsPrintedZones` lambda,
/// `[walls, top_bottom_layers, layer_height, line_width, bx, by, bz]`: the two
/// band widths are typed `Length` (SI metres); the counts and the unit build
/// direction are dimensionless `Value::Real`. A non-finite length or direction
/// has no meaningful zone classification, so it yields `None` and the caller
/// degrades to its Undef-lambda field.
pub(crate) fn zone_params_value(params: &ZoneProcessParams) -> Option<Value> {
    let [bx, by, bz] = params.build_direction;
    params.is_finite().then(|| {
        Value::List(vec![
            Value::Real(f64::from(params.walls)),
            Value::Real(f64::from(params.top_bottom_layers)),
            super::length(params.layer_height),
            super::length(params.line_width),
            Value::Real(bx),
            Value::Real(by),
            Value::Real(bz),
        ])
    })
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

/// Honest-degradation field: a well-typed `AsPrintedZones` field whose lambda is
/// `Undef`, so every `sample_field_at` falls through to `Undef`.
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

// ── FDMProcess / AsPrintedOptions field marshalling ─────────────────────────

/// Read an `Int` field; also accepts a `Real` (truncated).
pub(crate) fn field_int(data: &StructureInstanceData, key: &str) -> Option<i64> {
    match data.fields.get(key) {
        Some(Value::Int(i)) => Some(*i),
        Some(Value::Real(r)) => Some(*r as i64),
        _ => None,
    }
}

/// Read a 3-component `Vector` / `Point` / `Direction` field; `None` if any
/// component is non-numeric or non-finite, so a NaN / ±Inf `build_direction`
/// degrades the rung instead of normalising to the degenerate +Z fallback.
pub(crate) fn field_vec3(data: &StructureInstanceData, key: &str) -> Option<[f64; 3]> {
    let v = match data.fields.get(key) {
        Some(Value::Vector(c) | Value::Point(c)) if c.len() == 3 => {
            [c[0].as_f64()?, c[1].as_f64()?, c[2].as_f64()?]
        }
        Some(Value::Direction(u)) => u.components(),
        _ => return None,
    };
    v.iter().all(|c| c.is_finite()).then_some(v)
}

/// Map the FDMProcess `infill_pattern` enum to the β [`InfillPattern`].
/// Unknown / absent → `Gyroid` (the near-isotropic structural default).
fn read_pattern(process: &StructureInstanceData) -> InfillPattern {
    match process.fields.get("infill_pattern") {
        Some(Value::Enum { variant, .. }) => match variant.as_str() {
            "Cubic" => InfillPattern::Cubic,
            "Grid" => InfillPattern::Grid,
            "Triangular" => InfillPattern::Triangular,
            "Honeycomb" => InfillPattern::Honeycomb,
            _ => InfillPattern::Gyroid,
        },
        _ => InfillPattern::Gyroid,
    }
}

/// A refused `FDMProcess` field.
pub(crate) fn in_process(rejection: FieldRejection) -> InputDecodeError {
    InputDecodeError::refused("FDMProcess", rejection)
}

/// A refused `AsPrintedOptions` field.
fn in_options(rejection: FieldRejection) -> InputDecodeError {
    InputDecodeError::refused("AsPrintedOptions", rejection)
}

/// Read the base filament `ElasticMaterial` into a β [`BaseElastic`].
///
/// `youngs_modulus` / `poisson_ratio` decode as an `ElasticMaterial`, so a
/// missing one or a refused one is an `Err`. `Ok(None)` (degrade) when the
/// `material` is not a struct, when a decoded field is unresolved, or when
/// `density` is absent or unresolved (the FDM base-material read υ #9293 owns).
pub(crate) fn read_base_elastic(
    process: &StructureInstanceData,
) -> Result<Option<BaseElastic>, InputDecodeError> {
    let Some(material) = process.fields.get("material").and_then(struct_data) else {
        return Ok(None);
    };
    let elastic = match IsotropicElastic::decode_fields(material) {
        Ok(elastic) => Some(elastic),
        Err(err) if err.is_unresolved() => None,
        Err(err) => return Err(err),
    };
    let density = read_field(material, "density", &density_spec())
        .map_err(|r| InputDecodeError::refused(IsotropicElastic::STRUCTURE, r))?;
    Ok(match (elastic, density) {
        (Some(elastic), Some(density)) => Some(BaseElastic {
            youngs_modulus: elastic.youngs_modulus,
            poisson_ratio: elastic.poisson_ratio,
            density,
        }),
        _ => None,
    })
}

/// Read the optional `FDMCouponOverride` into a β [`CouponOverride`]. An absent
/// or non-struct coupon, and each `none` field, is no override.
fn read_coupon(options: &StructureInstanceData) -> Result<CouponOverride, FieldRejection> {
    let Some(coupon) = options.fields.get("coupon").and_then(struct_data) else {
        return Ok(CouponOverride::default());
    };
    let modulus = |key| read_field(coupon, key, &pressure_spec());
    Ok(CouponOverride {
        ex: modulus("ex")?,
        ey: modulus("ey")?,
        ez: modulus("ez")?,
        gxy: modulus("gxy")?,
        infill_c: read_field(coupon, "infill_gibson_ashby_c", &dimensionless_spec())?,
        infill_n: read_field(coupon, "infill_gibson_ashby_n", &dimensionless_spec())?,
    })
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
fn material_frame(build_z: [f64; 3]) -> Value {
    let (x_axis, y_axis) = orthonormal_complement(build_z);
    material_frame_value([x_axis, y_axis, build_z])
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

/// A `Vector3<Dimensionless>` — what the stdlib `vec3(0, 0, 1)` literals
/// evaluate to. Components are `Value::Real`, the house spelling for a
/// dimensionless quantity (Invariant V).
#[cfg(test)]
pub(crate) fn vec3_dimensionless(v: [f64; 3]) -> Value {
    Value::Vector(vec![
        Value::Real(v[0]),
        Value::Real(v[1]),
        Value::Real(v[2]),
    ])
}

/// Normalize a 3-vector to unit length; `None` if degenerate/non-finite.
fn unit3(v: [f64; 3]) -> Option<[f64; 3]> {
    let mag = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (mag.is_finite() && mag > 1e-12).then(|| [v[0] / mag, v[1] / mag, v[2] / mag])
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
    let x = unit3(cross(reference, z)).unwrap_or([1.0, 0.0, 0.0]);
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

    #[test]
    fn a_zero_build_direction_fails_naming_its_path() {
        let zero = reify_test_support::vec3_dimensionless(0.0, 0.0, 0.0);
        for (_, trampoline) in RUNGS {
            assert_one_coded_error(
                &run(trampoline, process_with("build_direction", zero.clone())),
                DiagnosticCode::ComputeInputMalformed,
                "FDMProcess.build_direction",
            );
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
                Value::Undef,
            ] {
                assert_quiet_failure(&run(trampoline, process));
            }
        }
    }

    /// R-fast's one degraded path: complete inputs whose body has not
    /// realized yet.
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
            let frame = material_frame(build_z);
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
