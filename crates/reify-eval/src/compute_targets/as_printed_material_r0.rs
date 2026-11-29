// SPDX-License-Identifier: AGPL-3.0-or-later

//! Trampoline for `fdm::as_printed_material_r0` — the **R0 fidelity rung** of
//! the FDM as-printed material field (task θ / 3790), the closed-form-physics
//! sibling of the δ R-fast rung ([`super::as_printed_material`]).
//!
//! # Why an R0 rung
//!
//! Where R-fast derives per-zone effective properties from the stdlib
//! `FDMProcess` alone (Gibson-Ashby infill knockdown + a fixed 0.67 build-Z
//! ratio) and reads the body AABB from the realization mesh, R0 maps a **real
//! sliced toolpath** (PrusaSlicer G-code, parsed via
//! [`reify_fdm::parse_prusaslicer_gcode`]) to per-zone *orthotropic* constants
//! using closed-form physics ([`reify_fdm::r0_region_materials`]): Rodríguez
//! 2003 orthotropy + Halpin-Tsai fibre (inert by default) + a lumped-cooling
//! build-Z knockdown. The field AABB and line width come from the toolpath bead
//! geometry — this crate owns the mm→SI conversion.
//!
//! # Data flow
//!
//! `value_inputs = [gcode: String, FDMProcess, AsPrintedOptions]`. **No**
//! realization handles are consumed — the geometry comes from the toolpath. The
//! trampoline:
//!   1. decodes the FDMProcess (build_direction / infill_density / walls /
//!      top_bottom_layers / layer_height / base material) through
//!      [`super::stdlib_inputs`],
//!   2. parses the G-code string into a [`reify_fdm::Toolpath`] that lays at
//!      least one bead,
//!   3. runs [`reify_fdm::r0_region_materials`] for per-zone
//!      [`reify_fdm::R0Region`] orthotropic constants + dominant bead directions,
//!   4. derives the field AABB + line width from the toolpath bead centerlines
//!      (mm→SI),
//!   5. builds three `AnisotropicMaterial { law: OrthotropicMaterial, frame }`
//!      values whose frame z-axis is the build direction (build-Z weakest) and
//!      x-axis is the zone's dominant bead direction, and
//!   6. packs them as the same 7-element `Value::Field { source: AsPrintedZones }`
//!      payload R-fast emits — so the existing `reify_expr::sample_as_printed_zones`
//!      sampler serves the R0 field with zero reify-ir / reify-expr change (only
//!      the per-zone constants + frames differ from R-fast).
//!
//! Registered as `fdm::as_printed_material_r0` (the R0 rung) alongside the
//! R-fast `fdm::as_printed_material_r_fast` — both coexist; the graph-level
//! progressive selection between them is the integration gate ι's concern, not
//! θ's.

use reify_fdm::{
    DEFAULT_TOP_BOTTOM_NORMAL_THRESHOLD, R0Options, R0Region, Toolpath, ZoneProcessParams,
    parse_prusaslicer_gcode, r0_region_materials,
};
use reify_ir::{OpaqueState, Value};

use super::MM_TO_M;
use super::as_printed_material::{
    AS_PRINTED_MATERIAL, as_printed_field_value, material_frame_value, orthotropic_material,
    zone_params_value,
};
use super::stdlib_inputs::{
    DecodeFailure, DecodeStdlibInput, FdmProcess, InputDecodeError, positional,
};
use crate::{CancellationHandle, ComputeOutcome, RealizationReadHandle};

/// `@optimized("fdm::as_printed_material_r0")` ComputeNode trampoline.
///
/// Returns [`ComputeOutcome::Completed`] with a `Value::Field { source:
/// AsPrintedZones }`; R0 has no degraded path. A faulty `FDMProcess` is a
/// coded [`ComputeOutcome::Failed`], exactly as on the R-fast rung, and so is
/// G-code that does not parse, lays no bead or has a non-finite bead width: a
/// `ComputeInputMalformed` naming `gcode`. An unresolved input is a quiet
/// `Failed`; every failure goes through [`InputDecodeError::into_failed`].
pub fn as_printed_material_r0_trampoline(
    value_inputs: &[Value],
    _realization_inputs: &[RealizationReadHandle],
    _options: &Value,
    _prior_warm_state: Option<&OpaqueState>,
    _cancellation: &CancellationHandle,
) -> ComputeOutcome {
    match build_r0_field(value_inputs) {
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

/// The R0 rung's positional G-code input.
const GCODE: &str = "gcode";

/// Build the R0 `AsPrintedZones` material field from the decoded inputs.
fn build_r0_field(value_inputs: &[Value]) -> Result<Value, InputDecodeError> {
    // value_inputs = [gcode String, FDMProcess, AsPrintedOptions]; R0 reads no
    // AsPrintedOptions param. The process decodes first, so its faults never
    // depend on whether the G-code parses.
    let process = FdmProcess::decode(positional(value_inputs, 1, "process")?)?;
    let (toolpath, [aabb_min, aabb_max]) = decode_toolpath(positional(value_inputs, 0, GCODE)?)?;

    // The build axis is the frame z-axis / weakest axis.
    let build_unit = process.build_direction;

    let opts = R0Options {
        // Guard the β/R0 domain (ρ ∈ (0, 1]); the inert default fibre keeps the
        // Halpin-Tsai factor at exactly 1.0 (no fibre fields in FDMProcess yet).
        infill_density: process.infill_density.clamp(f64::MIN_POSITIVE, 1.0),
        fibre: None,
        build_direction: build_unit,
        ..R0Options::default()
    };
    let regions = r0_region_materials(&toolpath, process.material, &opts);

    // line_width derives from the measured wall bead width (already SI metres).
    let line_width = regions.wall.mean_width_m;
    if !line_width.is_finite() {
        return Err(InputDecodeError::wrong_shape(
            GCODE,
            None,
            "a finite bead width",
            line_width.to_string(),
        ));
    }

    // ── Per-zone orthotropic AnisotropicMaterial values (bead-direction frame) ──
    let mat_wall = r0_zone_material(&regions.wall, build_unit);
    let mat_skin = r0_zone_material(&regions.skin, build_unit);
    let mat_infill = r0_zone_material(&regions.infill, build_unit);

    // ── Pack the AsPrintedZones lambda (same 7-element contract as R-fast) ───────
    let params_list = zone_params_value(&ZoneProcessParams {
        walls: process.walls,
        top_bottom_layers: process.top_bottom_layers,
        layer_height: process.layer_height,
        line_width,
        build_direction: build_unit,
    });
    let lambda = Value::List(vec![
        super::point3_length(aabb_min),
        super::point3_length(aabb_max),
        params_list,
        Value::Real(DEFAULT_TOP_BOTTOM_NORMAL_THRESHOLD),
        mat_wall,
        mat_skin,
        mat_infill,
    ]);
    Ok(as_printed_field_value(lambda))
}

/// The positional `gcode` input: a PrusaSlicer G-code `String` that parses to
/// a toolpath laying at least one bead, with that toolpath's bead-centerline
/// AABB in SI metres.
fn decode_toolpath(gcode: &Value) -> Result<(Toolpath, [[f64; 3]; 2]), InputDecodeError> {
    let source = match gcode {
        Value::String(source) => source,
        Value::Undef => {
            return Err(InputDecodeError::new(
                GCODE,
                None,
                DecodeFailure::Unresolved,
            ));
        }
        other => {
            return Err(InputDecodeError::wrong_shape(
                GCODE,
                None,
                "a G-code String",
                format!("{other:?}"),
            ));
        }
    };
    let toolpath = parse_prusaslicer_gcode(source).map_err(|err| {
        InputDecodeError::wrong_shape(GCODE, None, "PrusaSlicer G-code", err.to_string())
    })?;
    let aabb = toolpath_aabb(&toolpath).ok_or_else(|| {
        InputDecodeError::wrong_shape(
            GCODE,
            None,
            "a toolpath that lays a bead",
            "no bead".to_string(),
        )
    })?;
    Ok((toolpath, aabb))
}

/// Build one zone's `AnisotropicMaterial { law: OrthotropicMaterial, frame }`
/// from its R0 constants + a frame whose z-axis is the build direction and
/// x-axis is the zone's dominant bead direction.
fn r0_zone_material(region: &R0Region, build_unit: [f64; 3]) -> Value {
    let frame = r0_material_frame(build_unit, region.bead_direction);
    orthotropic_material(region.constants, &frame)
}

/// The R0 material frame (Contract C3): z-axis = the unit build direction
/// (build-Z weakest), x-axis = the zone's dominant bead-centerline direction projected
/// into the plane ⊥ z, y = z × x. A bead direction parallel to z (degenerate)
/// falls back to an arbitrary in-plane complement.
///
/// The projection runs twice. One pass leaves a rounding residue along z that
/// normalising scales by 1/|x_perp|, so a bead within ~1e-10 rad of z would
/// leave x more than 1e-6 off perpendicular and the basis would not be a
/// rotation; the second pass reduces the residue to rounding.
fn r0_material_frame(z: [f64; 3], bead_dir: [f64; 3]) -> Value {
    let x_perp = reject(reject(bead_dir, z), z);
    let x = unit3(x_perp).unwrap_or_else(|| complement_x(z));
    let y = cross(z, x);
    material_frame_value([x, y, z])
}

/// The toolpath bead-centerline AABB `[min, max]` in SI metres (native mm ×
/// 1e-3), or `None` if the toolpath has no beads.
///
/// A beadless toolpath defines **no field domain**, so [`decode_toolpath`]
/// refuses it as a malformed `gcode`. This is the trampoline's half of the
/// single zero-bead policy: it refuses at the domain-owning layer *before*
/// [`reify_fdm::r0_region_materials`]'s unit-level dense fallback
/// (`fallback_stats`) would be consulted, so that library net is intentionally
/// not exercised through the FDMPrint path — it stays a robustness guarantee
/// for direct `reify-fdm` callers that supply their own domain.
fn toolpath_aabb(toolpath: &Toolpath) -> Option<[[f64; 3]; 2]> {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let mut any = false;
    for bead in &toolpath.beads {
        for p in &bead.centerline {
            any = true;
            for k in 0..3 {
                if p[k] < min[k] {
                    min[k] = p[k];
                }
                if p[k] > max[k] {
                    max[k] = p[k];
                }
            }
        }
    }
    any.then(|| [min.map(|c| c * MM_TO_M), max.map(|c| c * MM_TO_M)])
}

// ── small geometry helpers (frame math) ─────────────────────────────────────

/// Normalize a 3-vector to unit length; `None` if degenerate / non-finite.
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

/// `v` with its component along the unit `z` removed.
fn reject(v: [f64; 3], z: [f64; 3]) -> [f64; 3] {
    let d = v[0] * z[0] + v[1] * z[1] + v[2] * z[2];
    [v[0] - d * z[0], v[1] - d * z[1], v[2] - d * z[2]]
}

/// An in-plane unit x-axis for the degenerate case (bead direction parallel to
/// z): cross a reference axis not parallel to z with z.
fn complement_x(z: [f64; 3]) -> [f64; 3] {
    let reference = if z[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    unit3(cross(reference, z)).unwrap_or([1.0, 0.0, 0.0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    /// Projecting a bead that lies within ~1e-10 rad of the build axis leaves a
    /// rounding residue along z that normalising scales by 1/|x_perp|, past
    /// `basis_quaternion`'s 1e-6 orthogonality tolerance. The frame must still
    /// be minted, with its x-axis following the bead.
    #[test]
    fn a_bead_nearly_parallel_to_the_build_axis_still_mints_a_frame_along_the_bead() {
        let z = unit3([0.3, -0.5, 0.8]).expect("a non-zero build axis");
        let toward = cross(z, complement_x(z));
        for angle in [1e-4_f64, 1e-8, 1e-10, 1e-11] {
            let bead = std::array::from_fn(|k| z[k] * angle.cos() + toward[k] * angle.sin());
            let frame = r0_material_frame(z, bead);
            let rows = reify_ir::frame_basis(&frame)
                .unwrap_or_else(|e| panic!("bead {angle} rad off the build axis: {e}"));
            assert!(
                (dot(rows[2], z) - 1.0).abs() <= 1e-12,
                "bead {angle} rad off: z-axis {:?} is not the build axis {z:?}",
                rows[2]
            );
            assert!(
                dot(rows[0], toward) >= 1.0 - 1e-6,
                "bead {angle} rad off: x-axis {:?} does not follow the bead toward {toward:?}",
                rows[0]
            );
        }
    }
}
