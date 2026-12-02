use reify_ir::Value;

use crate::eval_builtin;

use super::super::test_support::{
    as_real, instance, modal_result, mode, populated_track, pp_profile, reals, spline_kind, time,
    waypoint, SPLINE_TOL,
};

// ── steps 5/6: value_to_multijoint_spline ───────────────────────────────────

use reify_core::DimensionVector;

use super::super::spline::MultiJointSpline;
use super::value_to_multijoint_spline;

/// (a) A well-formed 2-joint, 2-waypoint natural-cubic profile marshals to a
/// `MultiJointSpline::Cubic` whose duration is the knot span and whose
/// sampled `q` at each knot equals that waypoint's `values`.
#[test]
fn value_to_spline_natural_cubic_interpolates_at_knots() {
    let profile = pp_profile(
        vec![
            waypoint(0.0, &[1.0, 5.0], None, None),
            waypoint(2.0, &[3.0, 9.0], None, None),
        ],
        instance("NaturalSpline", vec![]),
        spline_kind("CubicSpline"),
    );
    let spline = value_to_multijoint_spline(&profile)
        .expect("every waypoint t is a Time")
        .expect("a well-formed natural-cubic profile must marshal to Some");
    assert!(
        matches!(spline, MultiJointSpline::Cubic(_)),
        "SplineKind::CubicSpline must select a cubic spline"
    );
    assert!(
        (spline.duration() - 2.0).abs() < SPLINE_TOL,
        "duration must equal last-first knot t (2.0), got {}",
        spline.duration()
    );
    let q0 = spline.eval(0.0);
    assert_eq!(q0.len(), 2, "two joints");
    assert!(
        (q0[0] - 1.0).abs() < SPLINE_TOL && (q0[1] - 5.0).abs() < SPLINE_TOL,
        "q at the first knot must equal waypoint[0].values, got {q0:?}"
    );
    let q1 = spline.eval(2.0);
    assert!(
        (q1[0] - 3.0).abs() < SPLINE_TOL && (q1[1] - 9.0).abs() < SPLINE_TOL,
        "q at the last knot must equal waypoint[1].values, got {q1:?}"
    );
}

/// Boundary dispatch: a `ClampedSpline` (per-joint start/end velocity lists)
/// is read into `BoundaryCondition::Clamped`, so the marshalled spline
/// reproduces the prescribed zero endpoint tangents (which a `NaturalSpline`
/// over the same data — a slope-1 line — would NOT).
#[test]
fn value_to_spline_clamped_cubic_dispatches_boundary() {
    let profile = pp_profile(
        vec![
            waypoint(0.0, &[0.0], None, None),
            waypoint(1.0, &[1.0], None, None),
        ],
        instance(
            "ClampedSpline",
            vec![
                ("start_velocity".to_string(), reals(&[0.0])),
                ("end_velocity".to_string(), reals(&[0.0])),
            ],
        ),
        spline_kind("CubicSpline"),
    );
    let spline = value_to_multijoint_spline(&profile)
        .expect("every waypoint t is a Time")
        .expect("a well-formed clamped-cubic profile must marshal to Some");
    assert!(matches!(spline, MultiJointSpline::Cubic(_)));
    assert!(
        spline.eval_dot(0.0)[0].abs() < SPLINE_TOL,
        "clamped start tangent must be the prescribed 0"
    );
    assert!(
        spline.eval_dot(1.0)[0].abs() < SPLINE_TOL,
        "clamped end tangent must be the prescribed 0"
    );
}

/// Boundary dispatch: a `PeriodicSpline` is read into
/// `BoundaryCondition::Periodic` and marshals. The cyclic periodic solver
/// needs ≥3 unknowns (`n-1 ≥ 3`, i.e. ≥4 waypoints) and matching endpoint
/// values to close the loop — mirror `spline.rs`'s own periodic fixture (a
/// sine sampled over one full period, endpoints equal).
#[test]
fn value_to_spline_periodic_cubic_dispatches_boundary() {
    let profile = pp_profile(
        vec![
            waypoint(0.0, &[0.0], None, None),
            waypoint(1.0, &[1.0], None, None),
            waypoint(2.0, &[0.0], None, None),
            waypoint(3.0, &[-1.0], None, None),
            waypoint(4.0, &[0.0], None, None),
        ],
        instance("PeriodicSpline", vec![]),
        spline_kind("CubicSpline"),
    );
    let spline = value_to_multijoint_spline(&profile)
        .expect("every waypoint t is a Time")
        .expect("a well-formed periodic-cubic profile must marshal to Some");
    assert!(matches!(spline, MultiJointSpline::Cubic(_)));
    assert!((spline.duration() - 4.0).abs() < SPLINE_TOL);
}

/// cubic-vs-quintic selection: `SplineKind::QuinticSpline` + per-waypoint
/// `vels` AND `accels` marshals to a `MultiJointSpline::Quintic` that
/// reproduces the prescribed endpoint value/velocity exactly.
#[test]
fn value_to_spline_quintic_selects_quintic_and_reproduces_knots() {
    let profile = pp_profile(
        vec![
            waypoint(0.0, &[0.0], Some(&[0.0]), Some(&[0.0])),
            waypoint(1.0, &[1.0], Some(&[0.0]), Some(&[0.0])),
        ],
        instance("NaturalSpline", vec![]),
        spline_kind("QuinticSpline"),
    );
    let spline = value_to_multijoint_spline(&profile)
        .expect("every waypoint t is a Time")
        .expect("a well-formed quintic profile with vels+accels must marshal to Some");
    assert!(
        matches!(spline, MultiJointSpline::Quintic(_)),
        "SplineKind::QuinticSpline must select a quintic spline"
    );
    assert!((spline.eval(0.0)[0] - 0.0).abs() < SPLINE_TOL);
    assert!((spline.eval(1.0)[0] - 1.0).abs() < SPLINE_TOL);
    assert!(
        spline.eval_dot(0.0)[0].abs() < SPLINE_TOL,
        "quintic start vel must equal the prescribed 0"
    );
    assert!(
        spline.eval_dot(1.0)[0].abs() < SPLINE_TOL,
        "quintic end vel must equal the prescribed 0"
    );
}

/// (b) Degenerate / malformed inputs all return `None` (no panic): empty or
/// `<2` waypoints, a non-`StructureInstance`, an unrecognised boundary tag,
/// an unrecognised `spline_kind`, and a quintic profile missing vels/accels.
#[test]
fn value_to_spline_rejects_degenerate_inputs() {
    let nat = || instance("NaturalSpline", vec![]);
    let cubic = || spline_kind("CubicSpline");
    let two_wp = || {
        vec![
            waypoint(0.0, &[0.0], None, None),
            waypoint(1.0, &[1.0], None, None),
        ]
    };

    // Empty waypoint list.
    assert!(
        value_to_multijoint_spline(&pp_profile(vec![], nat(), cubic()))
            .is_ok_and(|spline| spline.is_none()),
        "empty waypoints → Ok(None)"
    );
    // Fewer than 2 waypoints.
    assert!(
        value_to_multijoint_spline(&pp_profile(
            vec![waypoint(0.0, &[0.0], None, None)],
            nat(),
            cubic()
        ))
        .is_ok_and(|spline| spline.is_none()),
        "<2 waypoints → Ok(None)"
    );
    // Non-StructureInstance profile.
    assert!(
        value_to_multijoint_spline(&Value::Real(1.0)).is_ok_and(|spline| spline.is_none()),
        "a bare scalar is not a profile → Ok(None)"
    );
    // Unrecognised boundary type-tag (the cubic path validates the boundary).
    assert!(
        value_to_multijoint_spline(&pp_profile(
            two_wp(),
            instance("FooSpline", vec![]),
            cubic()
        ))
        .is_ok_and(|spline| spline.is_none()),
        "unrecognised boundary → Ok(None)"
    );
    // Unrecognised spline_kind variant.
    assert!(
        value_to_multijoint_spline(&pp_profile(
            two_wp(),
            nat(),
            spline_kind("SepticSpline")
        ))
        .is_ok_and(|spline| spline.is_none()),
        "unrecognised spline_kind → Ok(None)"
    );
    // Quintic without per-waypoint vels/accels (cannot build KnotData).
    assert!(
        value_to_multijoint_spline(&pp_profile(
            two_wp(),
            nat(),
            spline_kind("QuinticSpline")
        ))
        .is_ok_and(|spline| spline.is_none()),
        "quintic without vels/accels → Ok(None)"
    );
}

// ── steps 7/8: value_to_modal_model ─────────────────────────────────────────

use super::super::simulate::{ModalModel, ModeDesc};
use super::value_to_modal_model;

/// (a) A one-mode `ModalResult` marshals to a one-mode `ModalModel` whose
/// `freq_hz` / `zeta` come straight from the `Mode` and whose
/// `force_projection` is the flattened mode shape.
#[test]
fn value_to_modal_one_mode_maps_fields_and_flattens_shape() {
    let modal = modal_result(vec![mode(10.0, 0.05, &[[1.0, 0.0, 0.0], [0.0, 2.0, 0.0]])]);
    let mm: ModalModel = value_to_modal_model(&modal);
    assert_eq!(mm.modes.len(), 1, "one input Mode → one ModeDesc");
    let md: &ModeDesc = &mm.modes[0];
    assert!(
        (md.freq_hz - 10.0).abs() < SPLINE_TOL,
        "frequency → freq_hz (Hz), got {}",
        md.freq_hz
    );
    assert!(
        (md.zeta - 0.05).abs() < SPLINE_TOL,
        "damping_ratio → zeta, got {}",
        md.zeta
    );
    assert_eq!(
        md.force_projection,
        vec![1.0, 0.0, 0.0, 0.0, 2.0, 0.0],
        "shape List<Vector3> flattens to force_projection"
    );
}

/// (b) An empty `modes` list → an empty `ModalModel` (no panic).
#[test]
fn value_to_modal_empty_modes_is_empty_model() {
    let mm = value_to_modal_model(&modal_result(vec![]));
    assert!(mm.modes.is_empty(), "empty modes → empty ModalModel");
}

/// (c) A non-`StructureInstance` modal `Value` → an empty `ModalModel`.
#[test]
fn value_to_modal_non_instance_is_empty_model() {
    let mm = value_to_modal_model(&Value::Real(3.0));
    assert!(
        mm.modes.is_empty(),
        "non-StructureInstance modal → empty ModalModel"
    );
}

// ── steps 9/10: value_to_mechanism_model ────────────────────────────────────

use std::collections::BTreeMap;

use super::super::simulate::{EffectorLocation, MechanismModel};
use super::value_to_mechanism_model;

/// A structured mechanism `Value::Map(kind="mechanism")` carrying a `bodies`
/// list — one `Body` `StructureInstance` per supplied mass. The schema is the
/// forward-looking shape the kinematic-completion PRD will emit; until it
/// lands `mechanism` stays a `Real` placeholder, so this exercises the
/// structured arm in isolation.
fn mechanism_map(masses: &[f64]) -> Value {
    let bodies: Vec<Value> = masses
        .iter()
        .map(|&m| instance("Body", vec![("mass".to_string(), Value::Real(m))]))
        .collect();
    let mut map = BTreeMap::new();
    map.insert(
        Value::String("kind".to_string()),
        Value::String("mechanism".to_string()),
    );
    map.insert(Value::String("bodies".to_string()), Value::List(bodies));
    Value::Map(map)
}

/// (a) The `mechanism : Real` placeholder (the only mechanism `Value` that
/// flows today) marshals to a single-link, unit-mass, prismatic-X mechanism
/// plus one `EffectorLocation` whose per-mode coefficients default to unit
/// participation, sized to the modal model (`n_modes`).
#[test]
fn value_to_mechanism_real_placeholder_single_link_unit_mass() {
    let (mech, locs): (MechanismModel, Vec<EffectorLocation>) =
        value_to_mechanism_model(&Value::Real(1.0), 3);

    assert_eq!(
        mech.links.len(),
        1,
        "the Real placeholder → single-link fallback"
    );
    let link = &mech.links[0];
    assert_eq!(link.mass, 1.0, "unit-mass placeholder link");
    assert_eq!(link.subspace.len(), 1, "one DOF (prismatic)");
    assert_eq!(
        link.subspace[0].as_array(),
        [0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        "prismatic-X motion subspace"
    );

    assert_eq!(locs.len(), 1, "one end-effector location");
    assert_eq!(
        locs[0].mode_coeffs,
        vec![1.0; 3],
        "unit per-mode coeffs sized to the modal model (n_modes = 3)"
    );
}

/// (b) A structured `Value::Map(kind="mechanism")` with a `bodies` list
/// marshals to one `LinkDesc` per body, reading each body's `mass` field
/// (point-mass placeholder inertia, unit mass when absent). The effector
/// location is still single, sized to `n_modes`.
#[test]
fn value_to_mechanism_structured_one_link_per_body() {
    let (mech, locs) = value_to_mechanism_model(&mechanism_map(&[2.0, 3.0]), 2);

    assert_eq!(mech.links.len(), 2, "one LinkDesc per body");
    assert_eq!(mech.links[0].mass, 2.0, "body 0 mass read from the Value");
    assert_eq!(mech.links[1].mass, 3.0, "body 1 mass read from the Value");

    assert_eq!(locs.len(), 1, "one end-effector location");
    assert_eq!(locs[0].mode_coeffs, vec![1.0; 2], "coeffs sized to n_modes");
}

/// (c) Degenerate inputs fall back to the single-link unit-mass mechanism
/// (never panics): an unrecognised `Value` variant, and a structured
/// mechanism whose `bodies` list is empty.
#[test]
fn value_to_mechanism_degenerate_single_link_fallback() {
    // An unrecognised Value variant → single-link fallback.
    let (mech, locs) = value_to_mechanism_model(&Value::Undef, 1);
    assert_eq!(mech.links.len(), 1, "Undef → single-link fallback");
    assert_eq!(mech.links[0].mass, 1.0);
    assert_eq!(locs.len(), 1);
    assert_eq!(locs[0].mode_coeffs, vec![1.0; 1]);

    // A structured mechanism with no bodies → single-link fallback.
    let (mech2, locs2) = value_to_mechanism_model(&mechanism_map(&[]), 1);
    assert_eq!(
        mech2.links.len(),
        1,
        "empty bodies → single-link fallback (no panic)"
    );
    assert_eq!(locs2.len(), 1);
}

// ── steps 11/12: track_data_to_value ────────────────────────────────────────

use super::super::simulate::EndEffectorTrackData;
use super::track_data_to_value;

/// (a) A populated track marshals to an `EndEffectorTrack`
/// `StructureInstance`: `t_samples` is a `List<Scalar TIME>` of length
/// `n_times` (SI values round-trip); each of nominal_pose / vibration_offset
/// / combined_pose is a `List<List<Real>>` with outer len == `n_locations`
/// and inner len == `n_times`.
#[test]
fn track_data_to_value_shapes_endeffectortrack_instance() {
    let (n_loc, n_times) = (2, 3);
    let track = populated_track(n_loc, n_times);
    let v = track_data_to_value(&track);

    let Value::StructureInstance(data) = &v else {
        panic!("track_data_to_value must yield a StructureInstance, got {v:?}");
    };
    assert_eq!(
        data.type_name, "EndEffectorTrack",
        "type_name must be EndEffectorTrack"
    );

    // t_samples : List<Scalar TIME>, length n_times, SI values round-trip.
    let Some(Value::List(ts)) = data.fields.get(&"t_samples".to_string()) else {
        panic!("t_samples must be a List");
    };
    assert_eq!(ts.len(), n_times, "t_samples length == n_times");
    for (i, item) in ts.iter().enumerate() {
        match item {
            Value::Scalar {
                si_value,
                dimension,
            } => {
                assert_eq!(
                    *dimension,
                    DimensionVector::TIME,
                    "t_samples elements carry the TIME dimension"
                );
                assert!(
                    (si_value - i as f64 * 0.5).abs() < SPLINE_TOL,
                    "t_samples[{i}] SI value must round-trip, got {si_value}"
                );
            }
            other => panic!("t_samples[{i}] must be a Scalar, got {other:?}"),
        }
    }

    // The three pose/offset matrices : List<List<Real>>, [location][time].
    for field in ["nominal_pose", "vibration_offset", "combined_pose"] {
        let Some(Value::List(outer)) = data.fields.get(&field.to_string()) else {
            panic!("{field} must be a List");
        };
        assert_eq!(outer.len(), n_loc, "{field} outer len == n_locations");
        for (loc, inner_v) in outer.iter().enumerate() {
            let Value::List(inner) = inner_v else {
                panic!("{field}[{loc}] must be a List");
            };
            assert_eq!(inner.len(), n_times, "{field}[{loc}] inner len == n_times");
            for (t, cell) in inner.iter().enumerate() {
                assert!(
                    matches!(cell, Value::Real(_)),
                    "{field}[{loc}][{t}] must be a Real, got {cell:?}"
                );
            }
        }
    }
}

/// The Z-flatten is faithful: vibration_offset[loc][t] == the scalar marker;
/// combined[loc][t] == nominal[loc][t] + vibration[loc][t]; nominal Z == 0.
/// This pins `deviation_from_nominal = |combined − nominal| = |vibration|`
/// (the Z-axis vibration mapping the ≥40 dB acceptance relies on).
#[test]
fn track_data_to_value_flattens_pose_position_to_z() {
    let (n_loc, n_times) = (2, 3);
    let v = track_data_to_value(&populated_track(n_loc, n_times));
    let Value::StructureInstance(data) = &v else {
        panic!("expected a StructureInstance");
    };
    let read = |name: &str| -> Vec<Vec<f64>> {
        let Some(Value::List(outer)) = data.fields.get(&name.to_string()) else {
            panic!("{name} must be a List");
        };
        outer
            .iter()
            .map(|row| match row {
                Value::List(inner) => inner.iter().map(as_real).collect(),
                other => panic!("{name} row must be a List, got {other:?}"),
            })
            .collect()
    };
    let nominal = read("nominal_pose");
    let vibration = read("vibration_offset");
    let combined = read("combined_pose");
    for loc in 0..n_loc {
        for t in 0..n_times {
            let marker = (10 * loc + t) as f64;
            assert!(nominal[loc][t].abs() < SPLINE_TOL, "nominal Z is 0");
            assert!(
                (vibration[loc][t] - marker).abs() < SPLINE_TOL,
                "vibration_offset Z == the scalar marker"
            );
            assert!(
                (combined[loc][t] - (nominal[loc][t] + vibration[loc][t])).abs() < SPLINE_TOL,
                "combined Z == nominal Z + vibration Z"
            );
        }
    }
}

/// (b) An empty track (no locations, no times) marshals to a well-formed
/// `EndEffectorTrack` whose t_samples and three pose matrices are all empty
/// `List`s (no panic).
#[test]
fn track_data_to_value_empty_track_is_well_formed_empty_lists() {
    let track = EndEffectorTrackData {
        t_samples: Vec::new(),
        nominal_pose: Vec::new(),
        vibration_offset: Vec::new(),
        combined_pose: Vec::new(),
    };
    let v = track_data_to_value(&track);
    let Value::StructureInstance(data) = &v else {
        panic!("an empty track must still yield a StructureInstance, got {v:?}");
    };
    assert_eq!(data.type_name, "EndEffectorTrack");
    for field in ["t_samples", "nominal_pose", "vibration_offset", "combined_pose"] {
        match data.fields.get(&field.to_string()) {
            Some(Value::List(items)) => {
                assert!(items.is_empty(), "{field} must be an empty List")
            }
            other => panic!("{field} must be an empty List, got {other:?}"),
        }
    }
}

// ── step-1 (task 4539): evaluate_profile position eval-boundary ─────────────

use super::super::test_polynomials::{cubic_p, cubic_dp, cubic_ddp};

/// Build a clamped-cubic `PiecewisePolynomialProfile` `Value` at 4 knots
/// ts = [0.0, 1.0, 2.5, 4.0] with values = cubic_p(t) and endpoint slopes
/// equal to the exact cubic derivative (cubic_dp(0) / cubic_dp(4)). A
/// clamped cubic whose boundary slopes equal the exact cubic derivatives
/// reproduces p, p', p'' exactly (tolerance 1e-12 in
/// `spline.rs::cubic_clamped_spline_reproduces_general_cubic_exactly`).
fn clamped_cubic_profile() -> Value {
    let ts = [0.0_f64, 1.0, 2.5, 4.0];
    let wps: Vec<Value> = ts
        .iter()
        .map(|&t| waypoint(t, &[cubic_p(t)], None, None))
        .collect();
    let boundary = instance(
        "ClampedSpline",
        vec![
            ("start_velocity".to_string(), reals(&[cubic_dp(0.0)])),
            ("end_velocity".to_string(), reals(&[cubic_dp(4.0)])),
        ],
    );
    pp_profile(wps, boundary, spline_kind("CubicSpline"))
}

/// `evaluate_profile(profile, t)` returns `Value::List([Value::Real(q)])` with
/// `q` within `SPLINE_TOL` of `cubic_p(t)` for all sampled `t` in `[0, 4]`.
/// The result must NOT be `[0.0]` (the stub value that the unwired
/// `.ri` body returned before task 4539).
#[test]
fn evaluate_profile_position_eval_boundary() {
    let profile = clamped_cubic_profile();
    let sample_ts = [0.0_f64, 0.5, 1.0, 2.5, 3.7, 4.0];

    for t in sample_ts {
        let result = eval_builtin("evaluate_profile", &[profile.clone(), time(t)]);
        let Value::List(items) = &result else {
            panic!(
                "evaluate_profile(t={t}) should return Value::List, got {result:?}"
            );
        };
        assert_eq!(
            items.len(),
            1,
            "evaluate_profile(t={t}): expected 1-element list (one joint), got {}",
            items.len()
        );
        let Value::Real(q) = items[0] else {
            panic!(
                "evaluate_profile(t={t}): list element should be Value::Real, got {:?}",
                items[0]
            );
        };
        let expected = cubic_p(t);
        assert!(
            (q - expected).abs() < SPLINE_TOL,
            "evaluate_profile(t={t}): got {q}, want {expected} (diff {})",
            (q - expected).abs()
        );
        assert!(
            q.abs() > SPLINE_TOL || expected.abs() < SPLINE_TOL,
            "evaluate_profile(t={t}): result is [0.0] — the stub body is still live"
        );
    }
}

/// The accessors' sample time is a TIME, read with a waypoint `t`'s spec:
/// a LENGTH or a bare number is never sampled as seconds.
#[test]
fn evaluate_profile_accessors_sample_only_at_a_time() {
    let profile = clamped_cubic_profile();
    for name in ["evaluate_profile", "evaluate_profile_dot", "evaluate_profile_ddot"] {
        assert!(
            matches!(eval_builtin(name, &[profile.clone(), time(1.0)]), Value::List(_)),
            "{name}: a TIME samples"
        );
        for t in [Value::length(1.0), Value::Real(1.0)] {
            assert!(
                eval_builtin(name, &[profile.clone(), t.clone()]).is_undef(),
                "{name}: {t:?} is not a sample time"
            );
        }
    }
}

// ── step-3 (task 4539): evaluate_profile_dot / _ddot eval-boundary ──────────

/// Helper: extract the single real from a `Value::List([Value::Real(r)])`.
fn single_real(v: &Value, ctx: &str) -> f64 {
    let Value::List(items) = v else {
        panic!("{ctx}: expected Value::List, got {v:?}");
    };
    assert_eq!(items.len(), 1, "{ctx}: expected 1-element list, got {}", items.len());
    let Value::Real(r) = items[0] else {
        panic!("{ctx}: list element should be Value::Real, got {:?}", items[0]);
    };
    r
}

/// `evaluate_profile_dot(profile, t)` returns `[cubic_dp(t)]` within
/// `SPLINE_TOL`. A clamped cubic whose endpoint slopes equal the exact
/// cubic first-derivative reproduces p' exactly
/// (`spline.rs::cubic_clamped_spline_reproduces_general_cubic_exactly`).
/// RED because `eval_trajectory` still returns `Some(Value::Undef)` for
/// `"evaluate_profile_dot"`.
#[test]
fn evaluate_profile_dot_eval_boundary() {
    let profile = clamped_cubic_profile();
    let sample_ts = [0.0_f64, 0.5, 1.0, 2.5, 3.7, 4.0];

    for t in sample_ts {
        let result = eval_builtin("evaluate_profile_dot", &[profile.clone(), time(t)]);
        let got = single_real(&result, &format!("evaluate_profile_dot(t={t})"));
        let expected = cubic_dp(t);
        assert!(
            (got - expected).abs() < SPLINE_TOL,
            "evaluate_profile_dot(t={t}): got {got}, want {expected} (diff {})",
            (got - expected).abs()
        );
    }
}

/// `evaluate_profile_ddot(profile, t)` returns `[cubic_ddp(t)]` within
/// `SPLINE_TOL`. A clamped cubic reproduces p'' exactly.
#[test]
fn evaluate_profile_ddot_eval_boundary() {
    let profile = clamped_cubic_profile();
    let sample_ts = [0.0_f64, 0.5, 1.0, 2.5, 3.7, 4.0];

    for t in sample_ts {
        let result = eval_builtin("evaluate_profile_ddot", &[profile.clone(), time(t)]);
        let got = single_real(&result, &format!("evaluate_profile_ddot(t={t})"));
        let expected = cubic_ddp(t);
        assert!(
            (got - expected).abs() < SPLINE_TOL,
            "evaluate_profile_ddot(t={t}): got {got}, want {expected} (diff {})",
            (got - expected).abs()
        );
    }
}

// ── step-5 (task 4539): profile_duration + loud-failure on bad input ─────────

/// `profile_duration(profile)` returns a `Value::Scalar{TIME}` whose
/// `si_value` equals the knot span of `clamped_cubic_profile()` (0..4 = 4s).
/// RED because `eval_trajectory` still returns `Some(Value::Undef)` for
/// `"profile_duration"`.
#[test]
fn profile_duration_eval_boundary() {
    let profile = clamped_cubic_profile();
    let result = eval_builtin("profile_duration", &[profile]);
    let Value::Scalar { si_value, dimension } = result else {
        panic!("profile_duration should return Value::Scalar, got {result:?}");
    };
    assert_eq!(
        dimension,
        reify_core::DimensionVector::TIME,
        "profile_duration should carry TIME dimension"
    );
    assert!(
        (si_value - 4.0).abs() < SPLINE_TOL,
        "profile_duration: got {si_value}s, want 4.0s"
    );
}

/// Bad inputs yield `Value::Undef` for all four public names — the loud
/// not-computed signal, not a numeric placeholder. Tested vectors:
/// - wrong arity (0 args for duration; 1 / 3 args for the position family)
/// - a non-`StructureInstance` first arg (`Value::Real(1.0)`)
/// - a degenerate `<2`-waypoint profile
#[test]
fn evaluate_profile_family_bad_args_return_undef() {
    let good_t = time(0.5);
    let bad_profile = Value::Real(1.0);
    let degenerate_profile = pp_profile(
        vec![waypoint(0.0, &[0.0], None, None)],
        instance("NaturalSpline", vec![]),
        spline_kind("CubicSpline"),
    );

    // profile_duration — wrong arity
    assert!(eval_builtin("profile_duration", &[]).is_undef(), "duration: 0 args");
    assert!(
        eval_builtin("profile_duration", &[bad_profile.clone(), good_t.clone()]).is_undef(),
        "duration: 2 args (wrong arity)"
    );
    // profile_duration — bad / degenerate profile
    assert!(
        eval_builtin("profile_duration", std::slice::from_ref(&bad_profile)).is_undef(),
        "duration: non-StructureInstance profile"
    );
    assert!(
        eval_builtin("profile_duration", std::slice::from_ref(&degenerate_profile))
            .is_undef(),
        "duration: <2-waypoint profile"
    );

    // evaluate_profile — wrong arity
    assert!(eval_builtin("evaluate_profile", &[]).is_undef(), "eval_profile: 0 args");
    assert!(
        eval_builtin("evaluate_profile", std::slice::from_ref(&bad_profile)).is_undef(),
        "eval_profile: 1 arg"
    );
    // evaluate_profile — bad profile
    assert!(
        eval_builtin("evaluate_profile", &[bad_profile.clone(), good_t.clone()]).is_undef(),
        "eval_profile: non-StructureInstance"
    );
    assert!(
        eval_builtin("evaluate_profile", &[degenerate_profile.clone(), good_t.clone()])
            .is_undef(),
        "eval_profile: <2-waypoint"
    );

    // evaluate_profile_dot — bad profile
    assert!(
        eval_builtin("evaluate_profile_dot", &[bad_profile.clone(), good_t.clone()]).is_undef(),
        "eval_dot: non-StructureInstance"
    );
    assert!(
        eval_builtin(
            "evaluate_profile_dot",
            &[degenerate_profile.clone(), good_t.clone()]
        )
        .is_undef(),
        "eval_dot: <2-waypoint"
    );

    // evaluate_profile_ddot — bad profile
    assert!(
        eval_builtin("evaluate_profile_ddot", &[bad_profile.clone(), good_t.clone()])
            .is_undef(),
        "eval_ddot: non-StructureInstance"
    );
    assert!(
        eval_builtin(
            "evaluate_profile_ddot",
            &[degenerate_profile.clone(), good_t.clone()]
        )
        .is_undef(),
        "eval_ddot: <2-waypoint"
    );
}
