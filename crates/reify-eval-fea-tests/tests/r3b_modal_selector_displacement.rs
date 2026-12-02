//! Task 4122 (R3b): modal location readers resolve a symbolic `Selector` `at` /
//! `location` to a mesh node against the carried result topology — the capability
//! flip over task 3823's global-antinode fallback.
//!
//! These integration tests drive `reify_eval::modal_ops::displacement_at_trampoline`
//! directly with a constructed `DisplacementTimeHistory` fixture whose echoed
//! `ModalResult` carries a populated `topology` field (a `CarriedTopology` encoding,
//! task 4654 R3a). The fixture is built so the GLOBAL fundamental antinode (the
//! argmax‖Φ₀‖ node 3823 falls back to) is node **A=0**, while the `faces_by_normal(+Z)`
//! selector resolves to a face attached to nodes **{1, 2}** — EXCLUDING A — whose
//! peak-response representative is node **B=2**.
//!
//! Verdict-shaped acceptance (no tuned float tolerance on a response magnitude —
//! the fixture's projections are exact small integers; equality is discrete by
//! construction):
//!   (a) the outcome is a non-Undef, non-empty `List` with all entries finite —
//!       list shape and magnitudes only, since the series is read through a
//!       dimension-blind fold; the entries' LENGTH dimension is pinned by the
//!       two guards named on `read_series_list`;
//!   (b) the Selector-driven series equals the projection at the selector-resolved
//!       representative node B and NOT the global antinode A (the flip);
//!   (c) a `String` location still yields the node-A antinode series (3823 preserved).
//!
//! Was RED before step-07 wired the Selector dispatch: `displacement_at_trampoline`
//! read `value_inputs[1]` only as `Value::String` (else `""`), so a `Value::Selector`
//! fell through the `_ => ""` arm → `resolve_location_node("", …)` →
//! `dominant_antinode_index` → node A, and the flip assertion (b) failed.
//! `resolve_location_value` (reify-eval/src/modal_ops.rs) now branches on
//! `Value::Selector` and resolves it against the carried topology — this suite
//! guards that flip rather than expecting it to fail.

use reify_core::DimensionVector;
use reify_core::identity::RealizationNodeId;
use reify_core::ty::SelectorKind;
use reify_ir::boundary_attachment::{BoundaryAssociation, NodeAttachment};
use reify_ir::geometry::{ElementOrderTag, GeometryHandleId, VolumeConnectivity, VolumeMesh};
use reify_ir::value::{GeometryHandleRef, LeafQuery, SelectorValue};
use reify_ir::{OpaqueState, PersistentMap, StructureInstanceData, StructureTypeId, Value};

use reify_eval::compute_targets::result_topology::{CarriedTopology, from_realized_mesh};
use reify_eval::{CancellationHandle, ComputeOutcome, RealizationReadHandle};
use reify_test_support::{
    CTOR_DIAGNOSTIC_ARG_PREFIX, compile_source_with_stdlib, ctor_diagnostic_names_arg, errors_only,
};

// ── Fixture constants ─────────────────────────────────────────────────────────

/// A dimensioned value, as the compiler lowers `1Hz` / `10N` / `0s`.
fn scalar(si_value: f64, dimension: DimensionVector) -> Value {
    Value::Scalar {
        si_value,
        dimension,
    }
}

/// Per-node mode-0 displacement shape Φ₀ (one `[x,y,z]` per node). Node 0 has the
/// largest norm → it is the GLOBAL antinode A (what `dominant_antinode_index`
/// picks). Node 2 is the largest WITHIN the +Z face's node-set {1,2} → the
/// selector representative B.
const MODE0_SHAPE: [[f64; 3]; 4] = [
    [10.0, 0.0, 0.0], // node 0 — global antinode A (‖Φ‖²=100)
    [3.0, 0.0, 0.0],  // node 1 — on +Z face (‖Φ‖²=9)
    [5.0, 0.0, 0.0],  // node 2 — on +Z face, representative B (‖Φ‖²=25)
    [1.0, 0.0, 0.0],  // node 3 — off +Z face (‖Φ‖²=1)
];

/// One modal coordinate series ξ₀(tⱼ) (non-zero). The reconstructed displacement
/// is `coeff₀ · ξ₀`, where `coeff₀ = Φ₀[node]·direction`.
const MODE_COORDS0: [f64; 3] = [1.0, 2.0, 3.0];

/// Global antinode node index (3823 fallback target).
const NODE_A: usize = 0;
/// Selector-resolved representative node index (peak within the +Z face set {1,2}).
const NODE_B: usize = 2;

/// One degree in radians — the `faces_by_normal` cone tolerance.
fn one_degree_rad() -> f64 {
    1.0_f64.to_radians()
}

// ── Fixture builders ────────────────────────────────────────────────────────────

/// A symbolic part reference (kernel_handle: None) — the carried topology's identity.
fn symbolic_part() -> GeometryHandleRef {
    GeometryHandleRef {
        realization_ref: RealizationNodeId::new("beam", 0),
        upstream_values_hash: [7u8; 32],
        kernel_handle: None,
    }
}

/// Build the carried topology: a +Z face = id(10) attached to nodes {1, 2} and a
/// +Y face = id(11) attached to nodes {0, 3}. `faces_by_normal(+Z)` therefore
/// selects id(10) → node-set {1, 2}, which EXCLUDES the global antinode A=0.
fn make_carried() -> CarriedTopology {
    let part = symbolic_part();

    // Flat XYZ for 4 nodes (coords are immaterial to resolution; finite values).
    let vertices: Vec<f32> = vec![
        0.0, 0.0, 0.0, // node 0
        1.0, 0.0, 0.0, // node 1
        0.0, 1.0, 0.0, // node 2
        0.0, 0.0, 1.0, // node 3
    ];

    let mut boundary = BoundaryAssociation::default();
    boundary.associate(0, NodeAttachment::OnFace(GeometryHandleId(11))); // +Y face
    boundary.associate(1, NodeAttachment::OnFace(GeometryHandleId(10))); // +Z face
    boundary.associate(2, NodeAttachment::OnFace(GeometryHandleId(10))); // +Z face
    boundary.associate(3, NodeAttachment::OnFace(GeometryHandleId(11))); // +Y face

    let mesh = VolumeMesh {
        vertices,
        connectivity: VolumeConnectivity::Tet {
            indices: vec![0, 1, 2, 3],
            order: ElementOrderTag::P1,
        },
        normals: None,
        boundary: Some(boundary),
    };

    let face_normals = vec![
        (GeometryHandleId(10), [0.0_f64, 0.0, 1.0]), // +Z
        (GeometryHandleId(11), [0.0_f64, 1.0, 0.0]), // +Y
    ];

    from_realized_mesh(part, &mesh, face_normals)
}

/// The mode-0 `shape` field — a `List<Vector3>` of per-node displacements.
fn mode0_shape_value() -> Value {
    Value::List(
        MODE0_SHAPE
            .iter()
            .map(|c| Value::Vector(vec![Value::Real(c[0]), Value::Real(c[1]), Value::Real(c[2])]))
            .collect(),
    )
}

/// A single-mode `ModalResult` StructureInstance carrying the mode-0 shape and the
/// populated `topology` field (so the Selector path can read the carried topology).
fn make_modal_result(carried: &CarriedTopology) -> Value {
    make_modal_result_with_topology(carried.to_value())
}

/// As [`make_modal_result`] but with an explicit `topology` field value — lets a
/// test exercise the absent-topology honest-fallback path (`topology = Undef` →
/// `carried_topology_from_result` → `None`).
fn make_modal_result_with_topology(topology: Value) -> Value {
    let mode_fields: PersistentMap<String, Value> = [
        ("shape".to_string(), mode0_shape_value()),
        // Dynamics for the transient forcing solve (step-08). Harmless to
        // displacement_at, which reads only `shape`: a 1 Hz lightly-damped mode.
        (
            "frequency".to_string(),
            scalar(1.0, DimensionVector::FREQUENCY),
        ),
        ("damping_ratio".to_string(), Value::Real(0.05)),
    ]
    .into_iter()
    .collect();
    let mode = Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "Mode".to_string(),
        version: 1,
        fields: mode_fields,
    }));

    let result_fields: PersistentMap<String, Value> = [
        ("modes".to_string(), Value::List(vec![mode])),
        ("topology".to_string(), topology),
    ]
    .into_iter()
    .collect();
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "ModalResult".to_string(),
        version: 1,
        fields: result_fields,
    }))
}

/// A `DisplacementTimeHistory` echoing the `ModalResult` plus the stored modal
/// coordinates ξ₀(tⱼ) (one mode → one series).
fn make_history(carried: &CarriedTopology) -> Value {
    make_history_with_modal_result(make_modal_result(carried))
}

/// As [`make_history`] but echoing an explicit `modal_result` — lets a test feed a
/// ModalResult whose `topology` is absent/`Undef` (absent-topology fallback path).
fn make_history_with_modal_result(modal_result: Value) -> Value {
    let mode_coords = Value::List(vec![Value::List(
        MODE_COORDS0.iter().copied().map(Value::Real).collect(),
    )]);

    let fields: PersistentMap<String, Value> = [
        ("modal_result".to_string(), modal_result),
        ("mode_coords".to_string(), mode_coords),
    ]
    .into_iter()
    .collect();
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "DisplacementTimeHistory".to_string(),
        version: 1,
        fields,
    }))
}

/// A `faces_by_normal(+Z)` leaf selector over the carried symbolic part.
fn plus_z_selector(carried: &CarriedTopology) -> Value {
    let sv = SelectorValue::leaf(
        SelectorKind::Face,
        carried.part().clone(),
        LeafQuery::ByNormal {
            dir: [0.0, 0.0, 1.0],
            tol_rad: one_degree_rad(),
        },
    )
    .expect("Face kind matches ByNormal required kind");
    Value::Selector(sv)
}

/// The query direction +X — the displacement axis along which Φ is projected.
fn direction_x() -> Value {
    reify_test_support::values::direction_val(1.0, 0.0, 0.0)
}

/// Drive `displacement_at_trampoline([history, location, direction])` and read the
/// reconstructed series as `Vec<f64>`.
fn run_displacement_at(history: &Value, location: Value, direction: Value) -> Vec<f64> {
    let value_inputs = vec![history.clone(), location, direction];
    let no_realization: &[RealizationReadHandle] = &[];
    let no_warm_state: Option<&OpaqueState> = None;

    let outcome = reify_eval::modal_ops::displacement_at_trampoline(
        &value_inputs,
        no_realization,
        &Value::Undef,
        no_warm_state,
        &CancellationHandle::new(),
    );
    match outcome {
        ComputeOutcome::Completed { result, .. } => read_series_list(&result),
        other => panic!("expected ComputeOutcome::Completed, got: {:?}", other),
    }
}

/// Read the trampoline's series `Value::List` into `Vec<f64>`, accepting
/// `Real`/`Int`/`Scalar` entries of any dimension; panics if the value is not
/// a List (so assertion (a)'s non-Undef contract is enforced at the read
/// site).
///
/// The fold is dimension-BLIND on purpose, so no assertion in this suite would
/// notice the series being retyped away from LENGTH. Two guards elsewhere pin
/// the two halves, which are checked nowhere against each other:
///   - RUNTIME — `displacement_at_series_entries_are_length_dimensioned`
///     (in-module in `reify-eval/src/modal_ops.rs`) drives the trampoline and
///     asserts every entry is a `Value::Scalar` of `DimensionVector::LENGTH`;
///   - DECLARED — `displacement_at_overloads_take_a_direction_and_return_list_of_length`
///     (`reify-compiler/tests/harness_mechanics/modal_analysis_stdlib_compile.rs`)
///     asserts both stdlib overloads declare `-> List<Length>`.
///
/// Those are tests. `displacement_series_outcome` — which wraps the series in
/// LENGTH-dimensioned scalars — is the IMPLEMENTATION both of them pin, so it
/// is no use as a citation here: retype it and the supposed pin moves with the
/// behaviour it was meant to catch.
fn read_series_list(v: &Value) -> Vec<f64> {
    match v {
        Value::List(items) => items
            .iter()
            .map(|x| match x {
                Value::Real(r) => *r,
                Value::Scalar { si_value, .. } => *si_value,
                Value::Int(n) => *n as f64,
                other => panic!("series entry must be Real, Int, or Scalar, got: {:?}", other),
            })
            .collect(),
        other => panic!("displacement_at must return a Value::List, got: {:?}", other),
    }
}

/// The exact reconstructed series for a given query node: `Φ₀[node]·[1,0,0] · ξ₀`.
/// All values are exact small integers in f64 (no tuned tolerance needed).
fn expected_series_at(node: usize) -> Vec<f64> {
    let coeff = MODE0_SHAPE[node][0]; // dir = +X → coeff = Φ₀[node].x
    MODE_COORDS0.iter().map(|&xi| coeff * xi).collect()
}

/// Elementwise approximate equality (defensive 1e-9 floor; values are exact here).
fn series_approx_eq(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
}

// ── Selector-location dispatch tests (added step-06; guards the step-07 wiring) ──

/// (a)+(b): a `Selector` `location` resolves to the +Z face's representative node
/// B=2 (peak within {1,2}), NOT the global antinode A=0. The series is a non-empty,
/// all-finite `List` equal to node B's projection and distinct from node A's —
/// magnitudes only, per the dimension note on `read_series_list`.
///
/// Was RED before step-07 wired Selector dispatch: the Selector fell through
/// `value_inputs[1]`'s `_ => ""` arm → antinode A → the series equalled node A
/// and the flip assertion failed. Now guards against that regression.
#[test]
fn selector_location_flips_to_face_representative_node() {
    let carried = make_carried();
    let history = make_history(&carried);

    let series = run_displacement_at(&history, plus_z_selector(&carried), direction_x());

    // (a) non-empty, all-finite series.
    assert!(!series.is_empty(), "Selector series must be non-empty, got: {:?}", series);
    assert!(
        series.iter().all(|x| x.is_finite()),
        "Selector series must be all-finite, got: {:?}",
        series
    );

    // (b) equals node B's projection, NOT node A's (the capability flip).
    let expected_b = expected_series_at(NODE_B);
    let expected_a = expected_series_at(NODE_A);
    assert!(
        series_approx_eq(&series, &expected_b),
        "Selector(+Z) must resolve to representative node B={NODE_B}: \
         expected {:?}, got {:?}",
        expected_b,
        series
    );
    assert!(
        !series_approx_eq(&series, &expected_a),
        "Selector(+Z) must NOT fall back to the global antinode A={NODE_A} \
         (the capability flip over 3823): antinode series {:?}, got {:?}",
        expected_a,
        series
    );
}

/// (c) Control: a `String` location preserves the task-3823 behavior — a
/// non-numeric string resolves to the global fundamental antinode A=0. This must
/// hold both today and after the Selector overload lands (the String overload is
/// preserved, not replaced).
#[test]
fn string_location_preserves_antinode_3823() {
    let carried = make_carried();
    let history = make_history(&carried);

    let series = run_displacement_at(
        &history,
        Value::String("anything".to_string()),
        direction_x(),
    );

    let expected_a = expected_series_at(NODE_A);
    assert!(
        series_approx_eq(&series, &expected_a),
        "String location must keep the 3823 global-antinode behavior (node A={NODE_A}): \
         expected {:?}, got {:?}",
        expected_a,
        series
    );
}

// ── Selector-forcing dispatch test: resolves a Selector `at` (added step-08; guards the step-09 wiring) ──

/// A `StepForce`-shaped forcing source with the given `at` location and a +X
/// direction (magnitude 1 N from t=0).
fn make_step_force(at: Value) -> Value {
    let fields: PersistentMap<String, Value> = [
        ("magnitude".to_string(), scalar(1.0, DimensionVector::FORCE)),
        ("start_time".to_string(), scalar(0.0, DimensionVector::TIME)),
        ("at".to_string(), at),
        ("direction".to_string(), direction_x()),
    ]
    .into_iter()
    .collect();
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "StepForce".to_string(),
        version: 1,
        fields,
    }))
}

/// A `ForcingTimeHistory` carrying a single `StepForce` source at `at`.
fn make_forcing(at: Value) -> Value {
    let fields: PersistentMap<String, Value> =
        [("sources".to_string(), Value::List(vec![make_step_force(at)]))]
            .into_iter()
            .collect();
    Value::StructureInstance(Box::new(StructureInstanceData {
        type_id: StructureTypeId(u32::MAX),
        type_name: "ForcingTimeHistory".to_string(),
        version: 1,
        fields,
    }))
}

/// Drive `solve_transient_response_trampoline([modal_result, forcing, 0s, 1s, 0.1s])`
/// and return the resulting `DisplacementTimeHistory`.
fn run_transient(modal_result: &Value, forcing: Value) -> Value {
    let value_inputs = vec![
        modal_result.clone(),
        forcing,
        scalar(0.0, DimensionVector::TIME), // t_start
        scalar(1.0, DimensionVector::TIME), // t_end
        scalar(0.1, DimensionVector::TIME), // dt → 11-point uniform grid
    ];
    let no_realization: &[RealizationReadHandle] = &[];
    let no_warm_state: Option<&OpaqueState> = None;

    let outcome = reify_eval::modal_ops::solve_transient_response_trampoline(
        &value_inputs,
        no_realization,
        &Value::Undef,
        no_warm_state,
        &CancellationHandle::new(),
    );
    match outcome {
        ComputeOutcome::Completed { result, .. } => result,
        other => panic!("expected ComputeOutcome::Completed, got: {:?}", other),
    }
}

/// Read a `DisplacementTimeHistory`'s `mode_coords` field (`List<List<Real>>`) into
/// `Vec<Vec<f64>>`.
fn read_mode_coords(history: &Value) -> Vec<Vec<f64>> {
    let coords = match history {
        Value::StructureInstance(d) => d.fields.get("mode_coords"),
        _ => None,
    };
    match coords {
        Some(Value::List(series)) => series.iter().map(read_series_list).collect(),
        _ => Vec::new(),
    }
}

/// Peak |value| across a `mode_coords` matrix (the response magnitude).
fn peak_abs(coords: &[Vec<f64>]) -> f64 {
    coords
        .iter()
        .flat_map(|s| s.iter())
        .fold(0.0_f64, |m, &x| m.max(x.abs()))
}

/// The transient FORCING path resolves a `Selector` `at` to the +Z face's
/// representative node B=2 — NOT the global antinode A=0. Verdict-shaped:
///   (a) the response is a non-Undef history whose `mode_coords` is non-empty and
///       all-finite;
///   (b) the Selector-forced response DIFFERS from the String-forced response
///       (which excites the antinode A), AND its peak magnitude is strictly
///       smaller (node B has a smaller Φ than the antinode A → smaller modal
///       forcing → smaller response). Both are exact, tolerance-free verdicts.
///
/// Was RED before step-09 routed `at` through `resolve_location_value`: the
/// forcing read `at` only as `Value::String` (else `""`), so the Selector and
/// String runs both excited antinode A → identical responses → (b) failed. Now
/// guards against that regression.
#[test]
fn forcing_selector_at_resolves_representative_node() {
    let carried = make_carried();
    let modal_result = make_modal_result(&carried);

    let selector_resp = run_transient(&modal_result, make_forcing(plus_z_selector(&carried)));
    let string_resp = run_transient(
        &modal_result,
        make_forcing(Value::String("anything".to_string())),
    );

    let sel_coords = read_mode_coords(&selector_resp);
    let str_coords = read_mode_coords(&string_resp);

    // (a) non-empty, all-finite modal-coordinate response.
    assert!(
        !sel_coords.is_empty() && sel_coords.iter().all(|s| !s.is_empty()),
        "Selector-forced response must have non-empty mode_coords, got: {:?}",
        sel_coords
    );
    assert!(
        sel_coords.iter().flat_map(|s| s.iter()).all(|x| x.is_finite()),
        "Selector-forced mode_coords must be all-finite, got: {:?}",
        sel_coords
    );

    // (b) the two responses differ (forcing applied at a different node).
    let differ = sel_coords.len() != str_coords.len()
        || sel_coords.iter().zip(&str_coords).any(|(a, b)| {
            a.len() != b.len() || a.iter().zip(b).any(|(x, y)| (x - y).abs() > 1e-9)
        });
    assert!(
        differ,
        "Selector `at` (node B={NODE_B}) and String `at` (antinode A={NODE_A}) must \
         excite DIFFERENT nodes → different responses; got identical mode_coords \
         (Selector fell back to the antinode): {:?}",
        sel_coords
    );

    // (b cont.) node B has a smaller Φ than antinode A → strictly smaller response.
    let sel_peak = peak_abs(&sel_coords);
    let str_peak = peak_abs(&str_coords);
    assert!(
        str_peak > sel_peak && sel_peak > 0.0,
        "antinode-A forcing (String) must yield a strictly larger non-zero peak than \
         the node-B forcing (Selector): str_peak={str_peak}, sel_peak={sel_peak}"
    );
}

// ── DSL overload typecheck test (added step-10; guards the step-11 overload) ────

/// Compile a `structure` running modal_analysis → transient_response →
/// displacement_at, with the displacement_at `location` argument given by the DSL
/// expression `location_arg`. Mirrors the committed
/// examples/modal/transient_step_response.ri pipeline so the call site is reached
/// with a well-typed `DisplacementTimeHistory` history and a `Selector` tip_face.
fn compile_displacement_at_probe(location_arg: &str) -> reify_compiler::CompiledModule {
    let source = format!(
        r#"
structure R3bSelectorOverloadProbe {{
    param length : Length = 200mm
    param width  : Length = 10mm
    param height : Length = 2mm

    let material = Steel_AISI_1045()
    let mi = FEAMaterialInput(material: material)
    let root = FixedSupport(target: face(beam, "x_min"))
    let opts = ModalOptions(
        n_modes: 3,
        boundary_conditions: [root],
        damping: RayleighDamping(alpha: 0.0Hz, beta: 0.0003s),
        shift_frequency: 0Hz,
        tol: 0.000000001,
        max_iters: 200,
        reference_direction: dir(0.0, 0.0, 1.0),
        element_order: ElementOrder.P1
    )
    let result = modal_analysis(mi.material, length, width, height, opts)

    let beam = box(length, width, height)
    let tip_dir = dir(1, 0, 0)
    let tip_tol = 1deg
    let tip_face = faces_by_normal(beam, tip_dir, tip_tol)
    let tip_push = StepForce(
        at: tip_face,
        direction: dir(0.0, 0.0, 1.0),
        magnitude: 10N,
        start_time: 0s
    )
    let forcing = ForcingTimeHistory(part: Part(), sources: [tip_push])

    let t_start = 0s
    let t_end   = 0.25s
    let dt      = 0.0002s
    let response = transient_response(result, forcing, t_start, t_end, dt)

    let tip = displacement_at(response, {location_arg}, tip_push.direction)
}}
"#
    );
    // Non-asserting compile (parse_and_compile_with_stdlib panics on any error);
    // this returns the module so the test can inspect overload diagnostics.
    compile_source_with_stdlib(&source)
}

/// The `displacement_at` overload-resolution errors in a compiled module (PRD
/// expr.rs emits "no matching overload for displacement_at(…)").
fn displacement_at_overload_errors(module: &reify_compiler::CompiledModule) -> Vec<String> {
    errors_only(module)
        .iter()
        .filter(|d| d.message.contains("no matching overload for displacement_at"))
        .map(|d| d.message.clone())
        .collect()
}

/// A `FaceSelector` `location` (a let-bound `faces_by_normal`) must resolve the
/// `displacement_at` overload — no "no matching overload" diagnostic.
///
/// Was RED before step-11 added the `location : FaceSelector` overload sharing
/// the one trampoline: only the `location : String` overload existed, so the
/// selector call site yielded a no-matching-overload error. Now guards against
/// that regression.
///
/// `FaceSelector` is the param spelling on purpose, NOT the kind-agnostic
/// `Selector` / `AnySelector`: `resolve_function_overload` (type_compat.rs)
/// matches params by EXACT equality, so an `AnySelector` param would reject the
/// `FaceSelector` argument this test passes and reinstate the very
/// no-matching-overload failure guarded here — `stdlib/modal_analysis.ri`
/// carries the same warning above the declaration. The kind-agnostic shape
/// belongs one layer down, at runtime, where the shared trampoline branches on
/// `value_inputs[1]`'s `Value::Selector`.
#[test]
fn displacement_at_accepts_selector_location_overload() {
    let module = compile_displacement_at_probe("tip_face");
    let errs = displacement_at_overload_errors(&module);
    assert!(
        errs.is_empty(),
        "displacement_at(history, <Selector>, dir) must resolve an overload; got \
         overload errors: {:?}",
        errs
    );
}

// ── amendment: guard the two migrated RayleighDamping ctor sites this crate
//    reaches, which `examples_smoke`'s corpus walk does not ───────────────────

/// The `RayleighDamping` params task #6093 retyped to `Frequency` / `Time`.
const RAYLEIGH_PARAMS: [&str; 2] = ["alpha", "beta"];

/// Diagnostics in `module` naming a `RayleighDamping` ctor arg, at ANY severity.
///
/// Matched on the QUOTED label (`argument 'beta'`), never a bare
/// `contains(param)`: a module compiled through `compile_source_with_stdlib`
/// carries the diagnostics of the probe source AND of the whole stdlib prelude,
/// so an unquoted match would also catch any prelude message that merely
/// contains the word.
///
/// Code-AGNOSTIC on purpose: it deliberately does NOT filter on
/// `is_ctor_conformance_code`. The quoted label is the discriminator that
/// survives BOTH the planned `Warning`→`Error` flip of
/// `CTOR_FIELD_CONFORMANCE_SEVERITY` and any re-classification of the emitted
/// `DiagnosticCode` — including a re-emission that carries no code at all,
/// which a code-set filter would miss entirely.
fn rayleigh_ctor_arg_diagnostics(module: &reify_compiler::CompiledModule) -> Vec<String> {
    module
        .diagnostics
        .iter()
        .filter(|d| {
            RAYLEIGH_PARAMS
                .iter()
                .any(|p| ctor_diagnostic_names_arg(&d.message, p))
        })
        .map(|d| format!("{:?}: {}", d.severity, d.message))
        .collect()
}

/// Both `RayleighDamping` ctor sites reachable from this crate carry UNIT
/// literals (`alpha: 0.0Hz, beta: 0.0003s`), not bare `Real`s.
///
/// MEASURED GAP this closes. `examples_smoke::
/// no_example_emits_ctor_field_conformance_diagnostics` walks `examples/` only,
/// so task #6093's three migrated sites under `examples/` were guarded and
/// these two were not: reverting either back to `(alpha: 0.0, beta: 0.0003)`
/// left the whole `r3b_modal_selector_displacement` suite green. Nor would the
/// revert break the build — `CTOR_FIELD_CONFORMANCE_SEVERITY` is `Warning`
/// pre-δ — so the regression would sit silent until the Warning→Error flip.
///
/// The two sites:
///   - the inline probe source built by [`compile_displacement_at_probe`],
///     which no test outside this file reaches;
///   - `tests/prd-gate/fixtures/r3b_displacement_at_selector_grammar.ri`, whose
///     other consumers judge two axes: PARSE shape (`EXPECTED_CLEAN` in
///     `gui/src/__tests__/reifyGrammarCorpus.test.ts`, plus `verify.sh`'s
///     `_GUI_COUPLED_RI_FIXTURES`), and — since task #5305, after the
///     measurement above — ctor CONFORMANCE by diagnostic-CODE identity
///     (`CTOR_CONFORMANCE_PINNED_CLEAN`, asserted gate-resident by
///     `pinned_clean_files_emit_no_ctor_conformance_diagnostic` in
///     `harness_ctor_conformance_survey/disposition.rs`).
///
/// That code-keyed pin and this prose-keyed one overlap on the fixture
/// DELIBERATELY — the survey's own doc says so and leaves this one alone —
/// because they go red on disjoint drifts. The pin filters on
/// `is_ctor_conformance_code`, so a re-emission carrying a re-classified code,
/// or none, slips past it and is caught here; this helper keys on the message
/// wording, so an `emit_arg_type_mismatch` reword slips past it and is caught
/// there. The inline probe site has no such second guard.
///
/// The fixture now typechecks cleanly — `reify check` on it exits 0 — since
/// the R3b `location: FaceSelector` overload landed (it no longer raises "no
/// matching overload for displacement_at"). This still judges the ctor-arg
/// axis ONLY, never `errors_only(..).is_empty()`, because it is a targeted
/// conformance guard scoped to catching a `RayleighDamping` ctor-arg
/// regression, not a whole-pipeline health check.
///
/// Opens with a POSITIVE CONTROL, because both site assertions below are
/// emptiness assertions over a PROSE-matched helper: [`rayleigh_ctor_arg_diagnostics`]
/// is deliberately code-agnostic, so it keys on the literal
/// [`CTOR_DIAGNOSTIC_ARG_PREFIX`] wording of `emit_arg_type_mismatch`
/// (`reify-compiler/src/conformance/mod.rs`). Reword that emitter — backtick
/// quoting, `arg 'x'`, a structured label — and the helper returns an empty Vec
/// for EVERY input, both assertions pass vacuously forever, and a reverted
/// `alpha: 0.0` site goes unnoticed. Unlike the sibling in
/// `modal_options_validation_tests.rs`, this crate has no other test asserting a
/// NON-empty result on the same const, so the control has to live right here.
#[test]
fn migrated_rayleigh_ctor_sites_emit_no_ctor_arg_diagnostics() {
    // (0) POSITIVE CONTROL — a deliberately UN-migrated ctor must produce
    // exactly one hit per dimensioned slot. Proves the matcher is live before
    // either emptiness assertion below is trusted; goes red on a wording drift
    // in `emit_arg_type_mismatch` instead of going quietly green.
    let unmigrated = compile_source_with_stdlib(
        r#"
structure R3bUnmigratedRayleighCtorControl {
    let damping = RayleighDamping(alpha: 0.0, beta: 0.0003)
}
"#,
    );
    let control_hits = rayleigh_ctor_arg_diagnostics(&unmigrated);
    assert_eq!(
        control_hits.len(),
        RAYLEIGH_PARAMS.len(),
        "POSITIVE CONTROL: a bare-Real arg at each of the two dimensioned \
         RayleighDamping slots must raise exactly one ctor-arg diagnostic \
         naming that slot. Zero hits means `rayleigh_ctor_arg_diagnostics` has \
         gone blind — most likely `emit_arg_type_mismatch` no longer words the \
         `{CTOR_DIAGNOSTIC_ARG_PREFIX}<param>'` prefix this helper matches on — \
         and the two emptiness assertions below are now VACUOUS. Fix the \
         helper, do not delete this arm. Got {:#?} out of module diagnostics \
         {:#?}",
        control_hits,
        unmigrated.diagnostics
    );
    for param in RAYLEIGH_PARAMS {
        assert!(
            control_hits
                .iter()
                .any(|m| ctor_diagnostic_names_arg(m, param)),
            "POSITIVE CONTROL: one ctor-arg diagnostic must name `{param}`; \
             got: {:#?}",
            control_hits
        );
    }

    let probe = compile_displacement_at_probe("tip_face");
    let probe_hits = rayleigh_ctor_arg_diagnostics(&probe);
    assert!(
        probe_hits.is_empty(),
        "the inline r3b probe's RayleighDamping ctor must carry unit literals; \
         got ctor-arg diagnostics: {:#?}",
        probe_hits
    );

    let fixture_file = reify_test_support::workspace_root::workspace_root()
        .join("tests/prd-gate/fixtures/r3b_displacement_at_selector_grammar.ri");
    let fixture_path = fixture_file.display();
    let fixture_source = std::fs::read_to_string(&fixture_file)
        .unwrap_or_else(|e| panic!("fixture {fixture_path} must be readable: {e}"));
    // Guard the guard: with no RayleighDamping ctor in the fixture the
    // assertion below would pass vacuously, which is exactly the silent-hole
    // shape this test exists to remove.
    assert!(
        fixture_source.contains("RayleighDamping("),
        "{fixture_path} must still construct a RayleighDamping — otherwise the \
         ctor-arg assertion below is vacuous"
    );
    let fixture = compile_source_with_stdlib(&fixture_source);
    let fixture_hits = rayleigh_ctor_arg_diagnostics(&fixture);
    assert!(
        fixture_hits.is_empty(),
        "{fixture_path}'s RayleighDamping ctor must carry unit literals; got \
         ctor-arg diagnostics: {:#?}",
        fixture_hits
    );
}

/// The existing `location: String` form still compiles cleanly (the String
/// overload is preserved, not replaced) — passes now that step-11 added the
/// Selector overload alongside it. Asserts the WHOLE pipeline is error-free,
/// validating the probe source's health.
#[test]
fn displacement_at_string_location_overload_preserved() {
    let module = compile_displacement_at_probe("\"tip\"");
    let errs = errors_only(&module);
    assert!(
        errs.is_empty(),
        "displacement_at(history, String, dir) must compile cleanly (String overload \
         preserved); got errors: {:?}",
        errs.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}
