//! Conversion of trajectory stdlib `Value`s to and from the pure-Rust core
//! types (profile → `MultiJointSpline`, `ModalResult` → `ModalModel`,
//! mechanism → `MechanismModel`, `EndEffectorTrackData` → `Value`), plus the
//! profile-sampling accessors built on that conversion.

use reify_core::DimensionVector;
use reify_ir::arg_acceptance::{FieldRejection, read_arg, read_field, time_spec};
use reify_ir::{PersistentMap, StructureInstanceData, Value};

use crate::dynamics::spatial::{Frame3, SpatialTransform6, SpatialVector6};
use super::simulate::{
    EffectorLocation, EndEffectorTrackData, LinkDesc, MechanismModel, ModalModel, ModeDesc, Pose3,
};
use super::spline::{BoundaryCondition, CubicSpline, KnotData, MultiJointSpline, QuinticSpline};

// ── Value→core marshalling ──────────────────────────────────────────────────

/// Read a numeric stdlib field as `f64` — a dimensioned `Scalar` (SI magnitude),
/// a `Real`, or an `Int`. Any other variant yields `None`. Dimension-blind, so
/// it serves only the positions whose dimension is not checked here
/// (`JointValue` lists, mode fields, accessor arguments, the location index);
/// a waypoint's `t` and every shaper field go through `arg_acceptance`.
pub(super) fn read_scalar_si(val: &Value) -> Option<f64> {
    match val {
        Value::Scalar { si_value, .. } => Some(*si_value),
        Value::Real(r) => Some(*r),
        Value::Int(n) => Some(*n as f64),
        _ => None,
    }
}

/// Read a `Value::List<numeric>` into `Vec<f64>` (each element via
/// [`read_scalar_si`]). `None` if `val` is not a `List` or any element is
/// non-numeric.
pub(super) fn read_real_list(val: &Value) -> Option<Vec<f64>> {
    let Value::List(items) = val else {
        return None;
    };
    items.iter().map(read_scalar_si).collect()
}

/// Read an optional per-waypoint `List<JointValue>` field (`vels` / `accels`):
/// `Value::Option(Some(list))` → `Some(vec)`; `Value::Option(None)`, an absent
/// field, or a non-numeric list → `None`. The `None` return is the "no
/// per-knot derivative data" case the cubic path tolerates and the quintic
/// path rejects.
fn read_opt_real_list(val: Option<&Value>) -> Option<Vec<f64>> {
    match val {
        Some(Value::Option(Some(inner))) => read_real_list(inner),
        _ => None,
    }
}

/// Marshal a `PiecewisePolynomialProfile` `Value` into a [`MultiJointSpline`]
/// — the deferred β `Value`→spline boundary (PRD §4.1).
///
/// Reads the four eval-path fields:
/// - `waypoints : List<Waypoint>` — each `Waypoint` carries a `t` (`Time`
///   scalar, SI seconds), a `values : List<JointValue>` (per-joint positions),
///   and optional `vels` / `accels` (`Option<List<JointValue>>`). At least two
///   waypoints are required; all must share the same joint count (≥ 1).
/// - `spline_kind : SplineKind` — the enum tag selects degree:
///   `CubicSpline` → [`CubicSpline::fit`] per joint; `QuinticSpline` →
///   [`QuinticSpline::fit`] per joint (which needs every waypoint's `vels` AND
///   `accels`).
/// - `boundary : BoundaryCondition` — for the cubic path, the `StructureInstance`
///   `type_name` dispatches the [`BoundaryCondition`]: `NaturalSpline` →
///   `Natural`, `PeriodicSpline` → `Periodic`, `ClampedSpline` → `Clamped`
///   (reading the per-joint `start_velocity` / `end_velocity` lists, which must
///   match the joint count). The quintic Hermite path is fully determined by
///   per-knot value/vel/accel and ignores `boundary`.
///
/// `Err` names a waypoint `t` that is present but not a TIME
/// ([`waypoint_times`]). `Ok(None)` (never a panic) for any other malformed /
/// degenerate input: a non-`StructureInstance`, a missing / non-`List`
/// `waypoints`, `< 2` waypoints, an inconsistent or empty joint count, an
/// unresolved `t` or a non-numeric value, an unrecognised `boundary` tag
/// (cubic path) or `spline_kind` variant, a degenerate knot set
/// (`CubicSpline::fit` / `QuinticSpline::fit` returning `None`), or a quintic
/// profile missing per-waypoint `vels` / `accels`.
pub(super) fn value_to_multijoint_spline(
    profile: &Value,
) -> Result<Option<MultiJointSpline>, FieldRejection> {
    let Value::StructureInstance(data) = profile else {
        return Ok(None);
    };
    let Some(Value::List(wps)) = data.fields.get("waypoints") else {
        return Ok(None);
    };
    let Some(ts) = waypoint_times(wps)? else {
        return Ok(None);
    };
    Ok(fit_profile_spline(data, wps, ts))
}

/// The `t` of every waypoint in `wps`, in SI seconds — the ONE reader of a
/// waypoint's time, shared by the spline and the TOTS marshalling. `Err` names
/// a `t` that is present but not a TIME; `Ok(None)` when a waypoint is not a
/// `StructureInstance` or its `t` is absent or unresolved.
pub(super) fn waypoint_times(wps: &[Value]) -> Result<Option<Vec<f64>>, FieldRejection> {
    let mut ts = Vec::with_capacity(wps.len());
    for wp in wps {
        let Value::StructureInstance(wp_data) = wp else {
            return Ok(None);
        };
        let Some(t) = read_field(wp_data, "t", &time_spec())? else {
            return Ok(None);
        };
        ts.push(t);
    }
    Ok(Some(ts))
}

/// Fit the spline of a profile whose waypoint times `ts` are already read
/// (see [`value_to_multijoint_spline`] for the `None` cases).
fn fit_profile_spline(
    data: &StructureInstanceData,
    wps: &[Value],
    ts: Vec<f64>,
) -> Option<MultiJointSpline> {
    if wps.len() < 2 {
        return None;
    }

    // Parse each waypoint's values / (optional) vels / accels.
    let mut vals: Vec<Vec<f64>> = Vec::with_capacity(wps.len()); // [waypoint][joint]
    let mut vels: Vec<Option<Vec<f64>>> = Vec::with_capacity(wps.len());
    let mut accels: Vec<Option<Vec<f64>>> = Vec::with_capacity(wps.len());
    for wp in wps {
        let Value::StructureInstance(wp_data) = wp else {
            return None;
        };
        let v = read_real_list(wp_data.fields.get(&"values".to_string())?)?;
        vals.push(v);
        vels.push(read_opt_real_list(wp_data.fields.get(&"vels".to_string())));
        accels.push(read_opt_real_list(wp_data.fields.get(&"accels".to_string())));
    }

    // Consistent, non-empty joint count across all waypoints.
    let n_joints = vals[0].len();
    if n_joints == 0 || vals.iter().any(|v| v.len() != n_joints) {
        return None;
    }

    // spline_kind enum tag selects polynomial degree.
    let Some(Value::Enum { variant, .. }) = data.fields.get(&"spline_kind".to_string()) else {
        return None;
    };

    match variant.as_str() {
        "CubicSpline" => {
            // boundary dispatch (per-joint velocities for Clamped).
            let Value::StructureInstance(b) = data.fields.get(&"boundary".to_string())? else {
                return None;
            };
            let clamped_vels: Option<(Vec<f64>, Vec<f64>)> = if b.type_name == "ClampedSpline" {
                let start = read_real_list(b.fields.get(&"start_velocity".to_string())?)?;
                let end = read_real_list(b.fields.get(&"end_velocity".to_string())?)?;
                if start.len() != n_joints || end.len() != n_joints {
                    return None;
                }
                Some((start, end))
            } else {
                None
            };

            let mut joints = Vec::with_capacity(n_joints);
            for j in 0..n_joints {
                let values_j: Vec<f64> = vals.iter().map(|v| v[j]).collect();
                let bc = match b.type_name.as_str() {
                    "NaturalSpline" => BoundaryCondition::Natural,
                    "PeriodicSpline" => BoundaryCondition::Periodic,
                    "ClampedSpline" => {
                        let (start, end) = clamped_vels.as_ref().unwrap();
                        BoundaryCondition::Clamped {
                            start_vel: start[j],
                            end_vel: end[j],
                        }
                    }
                    _ => return None, // unrecognised boundary tag
                };
                joints.push(CubicSpline::fit(&ts, &values_j, &bc)?);
            }
            MultiJointSpline::new_cubic(joints)
        }
        "QuinticSpline" => {
            let mut joints = Vec::with_capacity(n_joints);
            for j in 0..n_joints {
                let mut knots = Vec::with_capacity(wps.len());
                for i in 0..wps.len() {
                    // Quintic Hermite needs every waypoint's vel AND accel.
                    let vel = vels[i].as_ref()?;
                    let acc = accels[i].as_ref()?;
                    if vel.len() != n_joints || acc.len() != n_joints {
                        return None;
                    }
                    knots.push(KnotData {
                        t: ts[i],
                        value: vals[i][j],
                        vel: vel[j],
                        accel: acc[j],
                    });
                }
                joints.push(QuinticSpline::fit(&knots)?);
            }
            MultiJointSpline::new_quintic(joints)
        }
        _ => None, // unrecognised spline_kind variant
    }
}

// ── evaluate_profile* / profile_duration composers (task 4539) ─────────────
//
// Thin `Value`→`Value` adapters that call `value_to_multijoint_spline` + the
// `MultiJointSpline` evaluators. Routed from `eval_trajectory` for both the
// public name and the `*_at` undeclared-delegate name (same two-name pattern
// as `gcode_import`/`gcode_import_lower`). Return `Value::Undef` on any
// unmarshalable / degenerate input, a refused waypoint `t`, or a sample time
// that is not a TIME — the not-computed signal rather than a numeric
// placeholder. This builtin path names none of those refusals: no Undef
// classifier in reify-expr's `emit_undef_builtin_diagnostics` covers the
// trajectory names, so only the `@optimized` compute-node trampolines report
// a refused field.
//
// TODO(perf): each call re-fits the spline from scratch (O(n_knots) via // ptodo:allow permanent perf note, no live owner task
// value_to_multijoint_spline). Dense sampling loops pay that cost N times.
// A future fitted-spline cache keyed on the profile Value (mirroring
// InputShapeCacheKey) would amortize the fit to once per profile.

/// The sample time `t` of the `evaluate_profile*` accessors in SI seconds: a
/// TIME, read with the same spec as a waypoint's `t`.
fn sample_time(t: &Value) -> Option<f64> {
    read_arg(t, &time_spec()).ok().flatten()
}

/// Sample a profile at time `t` (a TIME), returning a `Value::List` of
/// `Value::Real` per joint — or `Value::Undef` on unmarshalable input.
pub(super) fn evaluate_profile_value(profile: &Value, t: &Value) -> Value {
    let Ok(Some(spline)) = value_to_multijoint_spline(profile) else {
        return Value::Undef;
    };
    let Some(t_si) = sample_time(t) else {
        return Value::Undef;
    };
    Value::List(spline.eval(t_si).into_iter().map(Value::Real).collect())
}

/// First-derivative companion: returns `[q̇(t)]` per joint, or `Value::Undef`.
pub(super) fn evaluate_profile_dot_value(profile: &Value, t: &Value) -> Value {
    let Ok(Some(spline)) = value_to_multijoint_spline(profile) else {
        return Value::Undef;
    };
    let Some(t_si) = sample_time(t) else {
        return Value::Undef;
    };
    Value::List(spline.eval_dot(t_si).into_iter().map(Value::Real).collect())
}

/// Second-derivative companion: returns `[q̈(t)]` per joint, or `Value::Undef`.
pub(super) fn evaluate_profile_ddot_value(profile: &Value, t: &Value) -> Value {
    let Ok(Some(spline)) = value_to_multijoint_spline(profile) else {
        return Value::Undef;
    };
    let Some(t_si) = sample_time(t) else {
        return Value::Undef;
    };
    Value::List(
        spline.eval_ddot(t_si).into_iter().map(Value::Real).collect(),
    )
}

/// Duration accessor: returns `Value::Scalar{TIME, si_value: spline.duration()}`
/// — the `[t_first, t_last]` knot span — or `Value::Undef` on unmarshalable input.
pub(super) fn profile_duration_value(profile: &Value) -> Value {
    let Ok(Some(spline)) = value_to_multijoint_spline(profile) else {
        return Value::Undef;
    };
    Value::Scalar {
        si_value: spline.duration(),
        dimension: DimensionVector::TIME,
    }
}

/// Flatten a `Mode.shape` (`List<Vector3<Dimensionless>>`) into a flat
/// `Vec<f64>` of length `3·n_nodes` — each per-node `Value::Vector` / `List`'s
/// three components read via [`read_scalar_si`]. A non-`List` / malformed shape
/// yields an empty vector; non-numeric components are skipped.
#[allow(dead_code)]
fn flatten_shape(shape: &Value) -> Vec<f64> {
    let Value::List(nodes) = shape else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(nodes.len() * 3);
    for node in nodes {
        let comps = match node {
            Value::Vector(c) | Value::List(c) => c,
            _ => continue,
        };
        out.extend(comps.iter().filter_map(read_scalar_si));
    }
    out
}

/// Marshal a `ModalResult` `Value` into a [`ModalModel`] (PRD §6.2): map each
/// `Mode` (`frequency` → `freq_hz` (Hz), `damping_ratio` → `zeta`, flattened
/// `shape` → `force_projection`) to a [`ModeDesc`].
///
/// Degenerate inputs yield an EMPTY [`ModalModel`] (never panics): a
/// non-`StructureInstance`, a missing / non-`List` `modes` field, or an empty
/// `modes` list. Individual non-`StructureInstance` mode entries are skipped.
/// The θ core handles an empty modal model gracefully (zero vibration), so an
/// empty result is the right "no modal data" signal rather than a hard error.
pub(super) fn value_to_modal_model(modal: &Value) -> ModalModel {
    let Value::StructureInstance(data) = modal else {
        return ModalModel { modes: Vec::new() };
    };
    let Some(Value::List(modes)) = data.fields.get(&"modes".to_string()) else {
        return ModalModel { modes: Vec::new() };
    };
    let mut out = Vec::with_capacity(modes.len());
    for m in modes {
        let Value::StructureInstance(mode) = m else {
            continue;
        };
        let freq_hz = mode
            .fields
            .get(&"frequency".to_string())
            .and_then(read_scalar_si)
            .unwrap_or(0.0);
        let zeta = mode
            .fields
            .get(&"damping_ratio".to_string())
            .and_then(read_scalar_si)
            .unwrap_or(0.0);
        let force_projection = mode
            .fields
            .get(&"shape".to_string())
            .map(flatten_shape)
            .unwrap_or_default();
        out.push(ModeDesc {
            freq_hz,
            zeta,
            force_projection,
        });
    }
    ModalModel { modes: out }
}

/// Read a body's `mass` field (a `StructureInstance` field or a `Map` entry) as
/// `f64`. `None` if the body is neither shape, the field is absent, or the value
/// is non-numeric — the caller then defaults to unit mass.
#[allow(dead_code)]
fn body_mass(body: &Value) -> Option<f64> {
    match body {
        Value::StructureInstance(d) => d.fields.get(&"mass".to_string()).and_then(read_scalar_si),
        Value::Map(m) => m
            .get(&Value::String("mass".to_string()))
            .and_then(read_scalar_si),
        _ => None,
    }
}

/// Build one placeholder [`LinkDesc`]: an identity parent-to-child transform, a
/// single prismatic-X motion DOF, the given mass, and a point-mass inertia (COM
/// at the body origin, zero rotational inertia).
///
/// This is the uniform-`Real`-placeholder link shape used until the
/// kinematic-completion PRD lands a real per-link inertia tensor (an OCCT
/// geometry-kernel property not exposed at the `Value` layer). The θ core
/// handles point-mass / minimal links gracefully (its mandated tests use exactly
/// this single-link unit-mass fixture).
#[allow(dead_code)]
fn placeholder_link(mass: f64) -> LinkDesc {
    LinkDesc {
        parent_to_child: SpatialTransform6::from_frame3(&Frame3::identity()),
        subspace: vec![SpatialVector6::from_array([0.0, 0.0, 0.0, 1.0, 0.0, 0.0])],
        mass,
        com: [0.0; 3],
        inertia_about_com: [[0.0; 3]; 3],
    }
}

/// Marshal a mechanism `Value` into a [`MechanismModel`] plus the per-location
/// modal-participation descriptors ([`EffectorLocation`]) the forward simulator
/// needs (PRD §6.1; design-decision: placeholder / point-mass inertia).
///
/// `n_modes` is the modal model's mode count — the single end-effector
/// [`EffectorLocation`]'s `mode_coeffs` default to unit participation
/// (`vec![1.0; n_modes]`), so they must be sized to the modal model and cannot
/// be derived from `mech` alone; the `simulate_trajectory_value` composer
/// (which holds the marshalled [`ModalModel`]) passes its mode count.
///
/// Two arms:
/// - A structured `Value::Map(kind = "mechanism")` carrying a non-empty
///   `bodies : List` builds one [`placeholder_link`] per body, reading each
///   body's `mass` (unit when absent). Per-body transforms remain identity (a
///   documented placeholder — real `pose`/`world_transform` marshalling tightens
///   when the kinematic-completion PRD lands).
/// - Anything else — the `mechanism : Real` placeholder that flows across
///   `trajectory.ri` today, an unrecognised variant, or an empty `bodies` list —
///   falls back to a single identity-transform, unit-mass, prismatic-X link.
///
/// Never panics; always returns at least one link and exactly one effector
/// location.
pub(super) fn value_to_mechanism_model(
    mech: &Value,
    n_modes: usize,
) -> (MechanismModel, Vec<EffectorLocation>) {
    // The single end-effector location: unit per-mode participation, sized to
    // the modal model.
    let effector = vec![EffectorLocation {
        mode_coeffs: vec![1.0; n_modes],
    }];

    // Structured arm: Value::Map(kind="mechanism") with a non-empty bodies list.
    if let Value::Map(map) = mech {
        let is_mechanism = matches!(
            map.get(&Value::String("kind".to_string())),
            Some(Value::String(k)) if k == "mechanism"
        );
        let bodies: &[Value] = match map.get(&Value::String("bodies".to_string())) {
            Some(Value::List(bodies)) => bodies,
            _ => &[],
        };
        if is_mechanism && !bodies.is_empty() {
            let links = bodies
                .iter()
                .map(|b| placeholder_link(body_mass(b).unwrap_or(1.0)))
                .collect();
            return (MechanismModel { links }, effector);
        }
    }

    // Fallback: the Real placeholder / unrecognised / empty-bodies case → one
    // identity-transform, unit-mass, prismatic-X link.
    (
        MechanismModel {
            links: vec![placeholder_link(1.0)],
        },
        effector,
    )
}

// ── core→Value marshalling ───────────────────────────────────────────────────

/// Marshal an [`EndEffectorTrackData`] (the pure-Rust forward-pass output) into
/// an `EndEffectorTrack` `Value::StructureInstance` — the η output boundary
/// (PRD §6.2), minted by `StructureInstanceData::registry_free`.
///
/// Field mapping (the core's `[location][time]` indexing is preserved — outer =
/// location, inner = time):
/// - `t_samples : List<Time>` — each instant a `Value::Scalar` carrying the
///   `TIME` dimension;
/// - `nominal_pose` / `combined_pose : List<List<Real>>` — each [`Pose3`]
///   flattened to its Z position (`position[2]`). The core maps scalar modal
///   vibration onto the Z axis (`[0, 0, s]`), so Z is the only deviation-bearing
///   component and the flatten is lossless for the residual-vibration metric;
/// - `vibration_offset : List<List<Real>>` — each `[dx, dy, dz]` flattened to
///   `dz`, consistent with the same scalar→Z mapping. This makes
///   `deviation_from_nominal = |combined − nominal| = |vibration|`.
///
/// `mechanism` / `modal_result` are `Real` placeholders (the kinematic-/modal-
/// completion PRDs are not landed and nothing in η reads them). An empty track
/// yields well-formed empty `List`s — never panics.
#[allow(dead_code)]
pub(super) fn track_data_to_value(track: &EndEffectorTrackData) -> Value {
    // t_samples : List<Scalar TIME>.
    let t_samples = Value::List(
        track
            .t_samples
            .iter()
            .map(|&t| Value::Scalar {
                si_value: t,
                dimension: DimensionVector::TIME,
            })
            .collect(),
    );

    // Flatten a [location][time] Pose3 matrix to List<List<Real>> on the Z
    // position component (the core's scalar→Z vibration mapping).
    let poses_to_value = |matrix: &[Vec<Pose3>]| -> Value {
        Value::List(
            matrix
                .iter()
                .map(|row| Value::List(row.iter().map(|p| Value::Real(p.position[2])).collect()))
                .collect(),
        )
    };
    // Flatten a [location][time] vibration matrix to List<List<Real>> on dz.
    let offsets_to_value = |matrix: &[Vec<[f64; 3]>]| -> Value {
        Value::List(
            matrix
                .iter()
                .map(|row| Value::List(row.iter().map(|o| Value::Real(o[2])).collect()))
                .collect(),
        )
    };

    let fields: PersistentMap<String, Value> = [
        ("mechanism".to_string(), Value::Real(0.0)),
        ("modal_result".to_string(), Value::Real(0.0)),
        ("t_samples".to_string(), t_samples),
        (
            "nominal_pose".to_string(),
            poses_to_value(&track.nominal_pose),
        ),
        (
            "vibration_offset".to_string(),
            offsets_to_value(&track.vibration_offset),
        ),
        (
            "combined_pose".to_string(),
            poses_to_value(&track.combined_pose),
        ),
    ]
    .into_iter()
    .collect();

    Value::StructureInstance(Box::new(StructureInstanceData::registry_free(
        "EndEffectorTrack",
        fields,
    )))
}

#[cfg(test)]
mod tests;
