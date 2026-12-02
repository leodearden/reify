//! Value and core-struct builders shared by the trajectory submodules' test modules.

use reify_core::DimensionVector;
use reify_ir::{PersistentMap, StructureInstanceData, StructureTypeId, Value};

use super::simulate::{EndEffectorTrackData, Pose3};

/// A registry-free `Value::StructureInstance` with `type_name` + fields,
/// mirroring the eval-side `mint_instance` shape (same fixture pattern as
/// `dynamics/trampoline.rs` tests). Used to build distinguishable `Value`
/// inputs whose `content_hash` folds in every field.
pub(super) fn instance(type_name: &str, fields: Vec<(String, Value)>) -> Value {
    let fields: PersistentMap<String, Value> = fields.into_iter().collect();
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: type_name.to_string(),
        version: 1,
        fields,
    }))
}

/// Loose tolerance for marshalled-spline knot-interpolation assertions
/// (the spline math itself is tested to 1e-12 in `spline.rs`; here we only
/// confirm the `Value`→core marshalling wired the right knots/values).
pub(super) const SPLINE_TOL: f64 = 1e-9;

/// A `Time` scalar `Value` (SI seconds), the shape a `Waypoint.t` field
/// carries on the eval path.
pub(super) fn time(s: f64) -> Value {
    Value::Scalar {
        si_value: s,
        dimension: DimensionVector::TIME,
    }
}

/// A per-joint `List<Real>` `Value` (a `Waypoint.values` or velocity list).
pub(super) fn reals(vs: &[f64]) -> Value {
    Value::List(vs.iter().map(|&v| Value::Real(v)).collect())
}

/// An `Option<List<JointValue>>` field — `Value::Option(Some(List))` when
/// supplied, `Value::Option(None)` otherwise (the eval-layer encoding of a
/// Reify `Option`, per `reify_ir::Value::Option`).
fn opt_reals(o: Option<&[f64]>) -> Value {
    match o {
        Some(vs) => Value::Option(Some(Box::new(reals(vs)))),
        None => Value::Option(None),
    }
}

/// A `Waypoint` `Value::StructureInstance` (t scalar SI; values List<Real>;
/// vels/accels Option<List<Real>>) as `value_to_multijoint_spline` reads it.
pub(super) fn waypoint(t: f64, values: &[f64], vels: Option<&[f64]>, accels: Option<&[f64]>) -> Value {
    instance(
        "Waypoint",
        vec![
            ("t".to_string(), time(t)),
            ("values".to_string(), reals(values)),
            ("vels".to_string(), opt_reals(vels)),
            ("accels".to_string(), opt_reals(accels)),
        ],
    )
}

/// A `SplineKind` enum `Value` (`variant` ∈ {`CubicSpline`, `QuinticSpline`}).
pub(super) fn spline_kind(variant: &str) -> Value {
    Value::Enum {
        type_name: "SplineKind".to_string(),
        variant: variant.to_string(),
        payload: vec![],
    }
}

/// A `PiecewisePolynomialProfile` `Value::StructureInstance` with the four
/// eval-path fields (mechanism / waypoints / boundary / spline_kind).
pub(super) fn pp_profile(waypoints: Vec<Value>, boundary: Value, kind: Value) -> Value {
    instance(
        "PiecewisePolynomialProfile",
        vec![
            ("mechanism".to_string(), Value::Real(0.0)),
            ("waypoints".to_string(), Value::List(waypoints)),
            ("boundary".to_string(), boundary),
            ("spline_kind".to_string(), kind),
        ],
    )
}

/// A per-node `Vector3` `Value::Vector([Real, Real, Real])` — the modal
/// `Mode.shape` element shape, per `modal_ops::mode_shape_value`.
fn vec3(c: [f64; 3]) -> Value {
    Value::Vector(c.iter().map(|&x| Value::Real(x)).collect())
}

/// A `Mode` `Value::StructureInstance` (frequency Hz; damping_ratio ζ;
/// shape List<Vector3>) as the modal eval path emits it.
pub(super) fn mode(freq_hz: f64, zeta: f64, shape: &[[f64; 3]]) -> Value {
    instance(
        "Mode",
        vec![
            ("frequency".to_string(), Value::Real(freq_hz)),
            ("damping_ratio".to_string(), Value::Real(zeta)),
            (
                "shape".to_string(),
                Value::List(shape.iter().map(|&c| vec3(c)).collect()),
            ),
        ],
    )
}

/// A `ModalResult` `Value::StructureInstance` wrapping a `modes` list.
pub(super) fn modal_result(modes: Vec<Value>) -> Value {
    instance("ModalResult", vec![("modes".to_string(), Value::List(modes))])
}

/// A `Pose3` whose Z position carries the per-`(location, time)` marker `z`
/// (orientation identity). `track_data_to_value` flattens `position` to its
/// Z component — the core maps scalar modal vibration onto the Z axis
/// (`[0, 0, s]`, `simulate.rs`), so Z is the only pose component the
/// `EndEffectorTrack` `Value` preserves.
fn pose_z(z: f64) -> Pose3 {
    Pose3 {
        position: [0.0, 0.0, z],
        quaternion: [1.0, 0.0, 0.0, 0.0],
    }
}

/// A populated `EndEffectorTrackData` with `n_loc` locations × `n_times`
/// times in the core's `[location][time]` convention: nominal Z = 0;
/// vibration Z = the scalar marker `10·loc + t`; combined = nominal +
/// vibration (so the flattened combined Z equals the marker and
/// `combined − nominal` equals the vibration scalar).
pub(super) fn populated_track(n_loc: usize, n_times: usize) -> EndEffectorTrackData {
    let t_samples: Vec<f64> = (0..n_times).map(|t| t as f64 * 0.5).collect();
    let nominal_pose: Vec<Vec<Pose3>> = (0..n_loc)
        .map(|_| (0..n_times).map(|_| pose_z(0.0)).collect())
        .collect();
    let vibration_offset: Vec<Vec<[f64; 3]>> = (0..n_loc)
        .map(|loc| {
            (0..n_times)
                .map(|t| [0.0, 0.0, (10 * loc + t) as f64])
                .collect()
        })
        .collect();
    let combined_pose: Vec<Vec<Pose3>> = (0..n_loc)
        .map(|loc| {
            (0..n_times)
                .map(|t| pose_z((10 * loc + t) as f64))
                .collect()
        })
        .collect();
    EndEffectorTrackData {
        t_samples,
        nominal_pose,
        vibration_offset,
        combined_pose,
    }
}

/// Read a `Value::Real`, panicking otherwise (the three marshalled matrices
/// must be `List<List<Real>>`).
pub(super) fn as_real(v: &Value) -> f64 {
    match v {
        Value::Real(r) => *r,
        other => panic!("expected a Real, got {other:?}"),
    }
}
