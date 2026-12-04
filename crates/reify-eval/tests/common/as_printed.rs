// SPDX-License-Identifier: AGPL-3.0-or-later

//! Shared FDM as-printed fixture builders for `reify-eval` integration tests.

use reify_core::{DiagnosticCode, DimensionVector, Severity};
use reify_eval::ComputeOutcome;
use reify_ir::{Mesh, PersistentMap, StructureInstanceData, Value};

// 40×40×10 mm box (SI metres); Z is the build axis.
pub const BOX_MIN: [f64; 3] = [0.0, 0.0, 0.0];
pub const BOX_MAX: [f64; 3] = [0.040, 0.040, 0.010];

pub fn structure(type_name: &str, fields: Vec<(&str, Value)>) -> Value {
    let fields: PersistentMap<String, Value> =
        fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    Value::StructureInstance(Box::new(StructureInstanceData::registry_free(
        type_name, fields,
    )))
}

/// `value` (a StructureInstance fixture) with its `key` field replaced.
pub fn with_field(value: Value, key: &str, field: Value) -> Value {
    match value {
        Value::StructureInstance(mut data) => {
            data.fields.insert(key.to_string(), field);
            Value::StructureInstance(data)
        }
        other => panic!("with_field expects a StructureInstance, got {other:?}"),
    }
}

pub fn scalar(si: f64, dim: DimensionVector) -> Value {
    Value::Scalar {
        si_value: si,
        dimension: dim,
    }
}

pub fn length(m: f64) -> Value {
    scalar(m, DimensionVector::LENGTH)
}

/// `vec3(x,y,z)` as a `Vector3<Dimensionless>`: the spelling an
/// `FDMProcess.build_direction`, a `Direction`, no longer accepts.
pub fn vec3_dimensionless(v: [f64; 3]) -> Value {
    Value::Vector(vec![Value::Real(v[0]), Value::Real(v[1]), Value::Real(v[2])])
}

/// The zone-params slot (lambda items[2]) of an `AsPrintedZones` field:
/// `[walls, top_bottom_layers, layer_height, line_width, bx, by, bz]`.
pub fn zone_params(field: &Value) -> &[Value] {
    let Value::Field { lambda, .. } = field else {
        panic!("expected an AsPrintedZones Value::Field, got {field:?}");
    };
    let Value::List(items) = lambda.as_ref() else {
        panic!("expected the 7-element zone payload, got {lambda:?}");
    };
    let Value::List(params) = &items[2] else {
        panic!("expected the params list at items[2], got {:?}", items[2]);
    };
    params
}

/// The build axis packed into an `AsPrintedZones` field's zone params
/// (`[bx, by, bz]`), as the bits of each component.
pub fn packed_build_axis_bits(field: &Value) -> [u64; 3] {
    let params = zone_params(field);
    std::array::from_fn(|k| match &params[4 + k] {
        Value::Real(x) => x.to_bits(),
        other => panic!("a build-axis component must be a Value::Real, got {other:?}"),
    })
}

/// `outcome` is `Failed` with exactly one diagnostic: an Error carrying
/// `code` whose message names `path`.
pub fn assert_coded_failure(outcome: &ComputeOutcome, code: DiagnosticCode, path: &str) {
    let ComputeOutcome::Failed { diagnostics, .. } = outcome else {
        panic!("expected Failed with one {code:?} naming {path}, got {outcome:?}");
    };
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected exactly one diagnostic naming {path}, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.severity, Severity::Error, "{diagnostic:?}");
    assert_eq!(diagnostic.code, Some(code), "{diagnostic:?}");
    assert!(
        diagnostic.message.contains(path),
        "the message must name {path}: {:?}",
        diagnostic.message
    );
}

/// `outcome` is `Failed` quietly: no diagnostic and no structured detail.
pub fn assert_quiet_failure(outcome: &ComputeOutcome) {
    let ComputeOutcome::Failed {
        diagnostics,
        structured_detail,
    } = outcome
    else {
        panic!("expected a quiet Failed, got {outcome:?}");
    };
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(structured_detail.is_empty(), "{structured_detail:?}");
}

/// A box surface mesh covering `[BOX_MIN, BOX_MAX]`. Only the vertex extent
/// matters to the trampoline (it derives the AABB from the vertices); the
/// triangle indices are irrelevant here, so we ship just the 8 corners.
pub fn box_mesh() -> Mesh {
    let [x0, y0, z0] = BOX_MIN;
    let [x1, y1, z1] = BOX_MAX;
    let corners = [
        [x0, y0, z0],
        [x1, y0, z0],
        [x1, y1, z0],
        [x0, y1, z0],
        [x0, y0, z1],
        [x1, y0, z1],
        [x1, y1, z1],
        [x0, y1, z1],
    ];
    let vertices: Vec<f32> = corners
        .iter()
        .flat_map(|c| c.iter().map(|&x| x as f32))
        .collect();
    Mesh {
        vertices,
        indices: vec![],
        normals: None,
    }
}

/// An ABS-like base filament (E ≈ 2.0 GPa, ν = 0.35, ρ ≈ 1040 kg/m³).
pub fn abs_like_material() -> Value {
    structure(
        "ABS_Plastic",
        vec![
            ("youngs_modulus", scalar(2.0e9, DimensionVector::PRESSURE)),
            ("poisson_ratio", Value::Real(0.35)),
            ("density", scalar(1040.0, DimensionVector::MASS_DENSITY)),
        ],
    )
}

/// Isotropic material with the given Young's modulus (Pa), fixed ν = 0.35,
/// ρ = 1040 kg/m³.  For isotropic elasticity K(αE) = α·K(E) exactly
/// (D-matrix is linear in E for fixed ν), so ONLY youngs_modulus varies
/// between operators when using this fixture — making the cold-start heuristic
/// achievability basis (‖K(αE)·u_E − f‖ = |α−1|·‖f‖) exact.
pub fn isotropic_material(youngs_pa: f64) -> Value {
    structure(
        "ABS_Plastic",
        vec![
            ("youngs_modulus", scalar(youngs_pa, DimensionVector::PRESSURE)),
            ("poisson_ratio", Value::Real(0.35)),
            ("density", scalar(1040.0, DimensionVector::MASS_DENSITY)),
        ],
    )
}

/// Default (all-`none`) coupon — no measured-property overrides.
pub fn coupon_default() -> Value {
    structure(
        "FDMCouponOverride",
        vec![
            ("ex", Value::Option(None)),
            ("ey", Value::Option(None)),
            ("ez", Value::Option(None)),
            ("gxy", Value::Option(None)),
            ("infill_gibson_ashby_c", Value::Option(None)),
            ("infill_gibson_ashby_n", Value::Option(None)),
        ],
    )
}

/// A walled+infilled FDM process: 3 walls, 4 top/bottom layers, 0.2mm layers,
/// 20% gyroid infill, Z build axis, ABS-like base material.
pub fn fdm_process() -> Value {
    structure(
        "FDMProcess",
        vec![
            (
                "build_direction",
                reify_test_support::values::direction_val(0.0, 0.0, 1.0),
            ),
            ("layer_height", length(0.0002)),
            ("walls", Value::Int(3)),
            ("top_bottom_layers", Value::Int(4)),
            ("infill_density", Value::Real(0.2)),
            (
                "infill_pattern",
                Value::Enum {
                    type_name: "InfillPattern".to_string(),
                    variant: "Gyroid".to_string(),
                    payload: vec![],
                },
            ),
            ("material", abs_like_material()),
        ],
    )
}

/// A multi-role PrusaSlicer G-code snippet for the R0 (θ / 3790) trampoline:
/// two layers (Z 0.2 / 0.4 mm), each depositing one `External perimeter`
/// (→ wall), one `Top solid infill` (→ skin), and one `Internal infill`
/// (→ infill) bead. Every bead runs along **+X** (0→40 mm) at width 0.45 mm,
/// so the dominant bead direction is `[1, 0, 0]` — distinct from the R-fast
/// frame's arbitrary build-Z complement (`[0, -1, 0]` for a +Z build axis).
///
/// The bead centerlines span X∈[0,40], Y∈[0,20], Z∈[0.2,0.4] mm, so the
/// toolpath-derived AABB (mm→SI) is `[0,0,0.0002] … [0.040,0.020,0.0004]`.
pub fn r0_toolpath_gcode() -> &'static str {
    "\
M83
M104 S210
;LAYER_CHANGE
;Z:0.2
;HEIGHT:0.2
G1 Z0.2 F7200
;TYPE:External perimeter
;WIDTH:0.45
G1 X0 Y0 F9000
G1 X40 Y0 E2.0
;TYPE:Top solid infill
;WIDTH:0.45
G1 X0 Y10 F9000
G1 X40 Y10 E2.0
;TYPE:Internal infill
;WIDTH:0.45
G1 X0 Y20 F9000
G1 X40 Y20 E2.0
;LAYER_CHANGE
;Z:0.4
;HEIGHT:0.2
G1 Z0.4 F7200
;TYPE:External perimeter
;WIDTH:0.45
G1 X0 Y0 F9000
G1 X40 Y0 E2.0
;TYPE:Top solid infill
;WIDTH:0.45
G1 X0 Y10 F9000
G1 X40 Y10 E2.0
;TYPE:Internal infill
;WIDTH:0.45
G1 X0 Y20 F9000
G1 X40 Y20 E2.0
"
}

/// Default consumer options: 0.4mm line width, no coupon, transverse-isotropic.
pub fn as_printed_options() -> Value {
    structure(
        "AsPrintedOptions",
        vec![
            ("line_width", length(0.0004)),
            ("coupon", coupon_default()),
            ("orthotropic", Value::Bool(false)),
            ("target_fidelity", Value::Int(0)),
        ],
    )
}

// ── FEA cantilever fixture constants ─────────────────────────────────────────
//
// Cantilever dimensions: 0.8 × 0.1 × 0.1 m.  Matches the dimensions used by
// `solve_elastic_static_heterogeneous_e2e.rs` so the warm-start tests can
// drive the exact same mesh (FEA mesh is derived from the (L,W,H) scalars
// inside the trampoline — fixed across field swaps, which is the warm-start
// precondition).

/// Cantilever length (SI metres).
pub const FEA_L: f64 = 0.8;

/// Cantilever width (SI metres).
pub const FEA_W: f64 = 0.1;

/// Cantilever height (SI metres).
pub const FEA_H: f64 = 0.1;

/// The ctor-built `ElasticOptions(deterministic: <deterministic>)`: every
/// other knob at its declared default (`threads` none → host CPU count).
///
/// For bit-stability tests pass `deterministic: true`; for warm-start tests
/// pass `deterministic: false`.
pub fn elastic_options(deterministic: bool) -> Value {
    reify_test_support::stdlib_defaults::with_fields(
        reify_test_support::stdlib_defaults::stdlib_default_instance("ElasticOptions"),
        &[("deterministic", Value::Bool(deterministic))],
    )
}

/// A single `PointLoad { force: force_n N, direction: −Z }` inside a
/// `Value::List`, as expected by `solve_elastic_static_trampoline`'s
/// `value_inputs[4]`.
pub fn point_load_list(force_n: f64) -> Value {
    let fields: PersistentMap<String, Value> = [
        ("force".to_string(), scalar(force_n, DimensionVector::FORCE)),
        (
            "direction".to_string(),
            reify_test_support::values::direction_val(0.0, 0.0, -1.0),
        ),
    ]
    .into_iter()
    .collect();
    Value::List(vec![Value::StructureInstance(Box::new(
        StructureInstanceData::registry_free("PointLoad", fields),
    ))])
}

/// A single `FixedSupport(target: face(body, "root"))` inside a `Value::List`,
/// as expected by `solve_elastic_static_trampoline`'s `value_inputs[5]`.
pub fn support_list() -> Value {
    let target = reify_test_support::selector_fixtures::named_leaf_selector(
        reify_core::ty::SelectorKind::Face,
        "root",
    );
    let fields: PersistentMap<String, Value> =
        [("target".to_string(), target)].into_iter().collect();
    Value::List(vec![Value::StructureInstance(Box::new(
        StructureInstanceData::registry_free("FixedSupport", fields),
    ))])
}
