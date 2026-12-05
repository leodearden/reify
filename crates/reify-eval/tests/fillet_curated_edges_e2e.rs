//! Unified-only OCCT acceptance e2e for curated fillet (η; re-homed from 3205 per PRD D6).
//!
//! Under `BuildScheduler::UnifiedDag` with a real OCCT kernel, a curated
//! `fillet(b, edges_at_height(b, 7.5mm, 0.1mm), 2mm)` must:
//!
//! - Dispatch with **4 curated edges** recorded in the kernel-op stream.
//! - Produce a non-Undef Solid with a **finite** `Scalar<Volume>`.
//! - Produce a volume **distinct** from both the original box and an all-edges fillet
//!   (absolute ε = 1e-10 m³ = 0.1 mm³; real differences are tens of mm³).
//!
//! **Geometry:** `box(w, h, d)` is origin-centered. For `box(20mm, 10mm, 15mm)` the
//! top face is at z = +7.5 mm (= depth/2), so `edges_at_height(b, 7.5mm, 0.1mm)`
//! selects exactly the 4 horizontal top edges. The task's literal `15mm` height on a
//! 15mm-deep box would be above the box top (z = 15mm > 7.5mm) and select 0 edges.
//!
//! **Volume fallback:** The engine-level `volume(f)` DSL cell may return `Undef` for a
//! Modify result under the current unified-DAG path (the engine's geometry-query
//! dispatch relies on `named_steps` being populated in a specific way for Modify ops).
//! The `RecordingKernel` therefore caches volumes directly — immediately after each
//! successful `execute`/`execute_with_history` call — bypassing the engine's dispatch
//! path entirely. This is the documented fallback (plan design decision 3).
//!
//! **Gate:** self-skips when OCCT is absent (early-return on `!OCCT_AVAILABLE`).
//! The `#[cfg_attr(not(feature = "unified-dag"), ignore)]` gate was dropped at the
//! Stage-4 cutover (#4362 ι) — UnifiedDag is now the production default.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use reify_constraints::SimpleConstraintChecker;
use reify_eval::{BuildScheduler, Engine};
use reify_ir::{
    AttributeHistory, ExportError, ExportFormat, ExportOptions, ExportWarning, GeometryError,
    GeometryHandle, GeometryHandleId, GeometryKernel, GeometryOp, GeometryQuery,
    KernelAttributeHook, Mesh, QueryError, SampledField, TessError, Value,
};
use reify_test_support::{compile_source_with_stdlib, errors_only};

#[test]
fn fillet_curated_edges_3205_e2e() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping fillet_curated_edges_3205_e2e: OCCT not available");
        return;
    }

    // box(20mm, 10mm, 15mm) is origin-centered → top face at z = +7.5mm.
    // edges_at_height(b, 7.5mm, 0.1mm) selects exactly the 4 horizontal top edges.
    let build = RecordedBuild::of(
        r#"pub structure S {
    let b = box(20mm, 10mm, 15mm)
    let e = edges_at_height(b, 7.5mm, 0.1mm)
    let f = fillet(b, e, 2mm)
    let fall = fillet(b, 2mm)
    let v_box = volume(b)
    let v_cur = volume(f)
    let v_all = volume(fall)
}"#,
    );

    // ── Assertion (b): exactly one Fillet op with 4 curated edges ──
    // Checked FIRST so a failed fillet (0 or wrong edge count) gives a clear
    // error rather than a confusing "volume = Undef".
    let is_four_edge_fillet =
        |op: &GeometryOp| matches!(op, GeometryOp::Fillet { edges, .. } if edges.len() == 4);
    let four_edge_fillets = build
        .ops
        .iter()
        .filter(|op| is_four_edge_fillet(op))
        .count();
    assert_eq!(
        four_edge_fillets,
        1,
        "expected exactly one Fillet op with 4 curated edges; all Fillet ops recorded: {:?}; \
         errors: {:#?}",
        build
            .ops
            .iter()
            .filter(|op| matches!(op, GeometryOp::Fillet { .. }))
            .collect::<Vec<_>>(),
        build.errors,
    );

    // ── Assertion (a): v_cur — curated fillet has a finite, positive volume ──
    // Volume is obtained from the RecordingKernel's direct-query cache, which
    // bypasses the engine's `result.values` dispatch path (the fallback documented
    // in the plan — `volume(f)` on a Modify result may stay Undef in the engine's
    // geometry-query post-process for the current unified-DAG implementation).
    let v_cur_si = build.volume_of_first("curated fillet", is_four_edge_fillet);
    assert!(
        v_cur_si.is_finite() && v_cur_si > 0.0,
        "curated fillet volume must be finite and positive, got {v_cur_si}"
    );

    // ── Assertion (c): volume distinctness ──
    // v_cur ≠ v_box: curated fillet removed material from the box.
    // v_cur ≠ v_all: curated (4 edges) fillet removed less than all-edges fillet.
    let v_box_si = build.volume_of_first("box", |op| matches!(op, GeometryOp::Box { .. }));

    // Distinguish the all-edges fillet from the curated one by edge count: the curated
    // fillet has exactly 4 edges (verified above); the back-compat 2-arg `fillet(b, 2mm)`
    // lowers to `edges.is_empty()` today, but if lowering ever changes to enumerate all
    // edges explicitly the count would still be != 4.  Matching `edges.len() != 4` is
    // therefore more stable than matching `edges.is_empty()` (which would silently miss
    // a re-encoded all-edges op).
    let v_all_si = build.volume_of_first(
        "all-edges fillet (edges.len() != 4; today edges.is_empty() from the back-compat \
         'fillet(b, r)' lowering)",
        |op| matches!(op, GeometryOp::Fillet { edges, .. } if edges.len() != 4),
    );

    // Physical invariants (directional) — these subsume the original abs-difference
    // distinctness checks and also catch regressions that *increase* volume or that
    // swap the curated/all-edges results:
    //
    //   v_cur < v_box  — curated fillet removes material from the box.
    //   v_all < v_cur  — all-edges fillet removes MORE material than the 4-edge curated one.
    assert!(
        v_cur_si < v_box_si - VOLUME_EPSILON_M3,
        "curated fillet must remove material from box (v_cur < v_box - ε): \
         v_cur={v_cur_si:.15e}, v_box={v_box_si:.15e}"
    );
    assert!(
        v_all_si < v_cur_si - VOLUME_EPSILON_M3,
        "all-edges fillet must remove more material than curated (v_all < v_cur - ε): \
         v_all={v_all_si:.15e}, v_cur={v_cur_si:.15e}"
    );
}

/// step-7 (task 5208): PRODUCTION-BUILD integration e2e over the committed
/// designer example `examples/topology_selectors/bottom_deck_selectors.ri` —
/// the whole 7-curated-fillet program, not an isolated scenario.
///
/// The example composes all three previously-unreachable shapes at once:
/// three blank-box lets filleted via `edges_parallel_to` on the same let, one
/// curated fillet over a doubly-nested `difference` result, and a four-stage
/// chain of curated fillets each referencing the prior stage. Every selector is
/// written INLINE, which is the authoring form that was unreachable before
/// step-2 (and the reason `fillet_curated_edges_3205_e2e` above passed while
/// the production pipeline did not — it binds its selector to a `let`).
///
/// Assertions:
///   (a) NO `Severity::Error` diagnostic across the whole program;
///   (b) all 7 curated fillets dispatch with a RESOLVED (non-empty) edge list —
///       an empty list is the all-edges back-compat path, i.e. a silently
///       degraded selector, so a degraded build cannot satisfy this;
///   (c) the DIRECTIONAL volume invariant `v_filleted < v_blank` on the same
///       [`VOLUME_EPSILON_M3`] basis as `fillet_curated_edges_3205_e2e`, taking
///       the outermost blank (`outer_blank`, the largest recorded Box) as the
///       un-filleted reference. Material removal is the whole point of a
///       fillet, so a build that "succeeds" without shrinking the body has not
///       actually applied one.
///
/// GREEN ON ARRIVAL, not RED-first (esc-5208-2): step-2's inline-selector
/// hydration already closed every seam this example exercises. Verified to be a
/// genuine discriminator rather than assumed — with only the two src files
/// reverted to the pre-fix parent `838f4ab8d4`, `reify eval` on this same file
/// exits 1 with 6 geometry-op errors, and after the fix exits 0 reporting
/// `mass = 1.5142278520072925 kg`.
#[test]
fn bottom_deck_selectors_example_builds_clean_e2e() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping bottom_deck_selectors_example_builds_clean_e2e: OCCT not available");
        return;
    }

    // The example declares a `Material(... youngs_modulus: 2.1GPa)` and
    // conforms to `Physical`, both of which need the stdlib prelude.
    let build = RecordedBuild::of_example("topology_selectors/bottom_deck_selectors.ri");

    // ── (a) no build/realization-time geometry-op errors ──
    build.assert_no_errors("bottom_deck_selectors.ri");

    // ── (b) all 7 curated fillets resolved to a non-empty edge subset ──
    // Counted by DISTINCT (target, radius), not by raw dispatch count. The build
    // re-dispatches the three blank-box `edges_parallel_to` fillets a second time
    // (each of `outer`/`recess_cut`/`main_cut` is both its own named realization
    // AND an operand of the `difference` chain, and the RealizationCache only
    // probes for an entity's TERMINAL realization), so 7 authored fillets record
    // 10 ops. That duplication is an orthogonal efficiency property; pinning the
    // raw count here would make this test fail on any future de-duplication that
    // is otherwise a pure improvement.
    let curated = build.curated_fillets();
    assert_eq!(
        curated.len(),
        7,
        "all 7 curated fillets in the example must dispatch with a RESOLVED \
         (non-empty) edge list; distinct curated fillets seen: {curated:?}",
    );

    // ── (c) directional volume invariant: filleted body < un-filleted blank ──
    // The largest recorded Box is `outer_blank`, the envelope every later op
    // cuts or rounds down from; the last curated fillet's result is the final
    // `geometry` body. Both volumes come from the RecordingKernel's immediate
    // post-execute query (same basis as fillet_curated_edges_3205_e2e, which
    // documents why the `volume(...)` DSL cell is not used for Modify results).
    let v_blank = build
        .volumes_of(|op| matches!(op, GeometryOp::Box { .. }))
        .into_iter()
        .flatten()
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(
        v_blank.is_finite() && v_blank > 0.0,
        "the un-filleted blank envelope must have a cached finite positive volume, got {v_blank}"
    );

    let v_filleted = build.volume_of_last("final curated-fillet body", is_curated_fillet);
    assert!(
        v_filleted.is_finite() && v_filleted > 0.0,
        "the final filleted body must have a finite, positive volume, got {v_filleted}"
    );
    assert!(
        v_filleted < v_blank - VOLUME_EPSILON_M3,
        "filleting + hollowing must REMOVE material from the blank envelope: \
         v_filleted={v_filleted:.15e} must be < v_blank={v_blank:.15e} \
         (VOLUME_EPSILON_M3={VOLUME_EPSILON_M3:e})"
    );
}

/// Task #7270: production-build e2e over the committed
/// `examples/topology_selectors/fillet_top_edges.ri`, whose one-liner
/// `fillet(b, top_edges(b), 1mm)` (task #5202) must resolve through the real
/// kernel to the four top-perimeter edges, with the filleted body smaller than
/// the box.
#[test]
fn fillet_top_edges_example_builds_clean_e2e() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping fillet_top_edges_example_builds_clean_e2e: OCCT not available");
        return;
    }
    let build = RecordedBuild::of_example("topology_selectors/fillet_top_edges.ri");
    build.assert_no_errors("fillet_top_edges.ri");

    let fillet = build.only_curated_fillet("fillet_top_edges.ri");
    assert_eq!(
        fillet.edges.len(),
        4,
        "the one curated fillet must round the 4 top-perimeter edges: {fillet:?}"
    );
    let v_blank = build.volume_of_first("box", |op| matches!(op, GeometryOp::Box { .. }));
    let v_filleted = fillet_volume("fillet_top_edges.ri", &fillet);
    assert!(
        v_filleted < v_blank - VOLUME_EPSILON_M3,
        "filleting the top edges must REMOVE material: v_filleted={v_filleted:.15e} \
         must be < v_blank={v_blank:.15e} (VOLUME_EPSILON_M3={VOLUME_EPSILON_M3:e})"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Task #5202: the edge-class selectors as inline fillet arguments, through the
// production build.
// ─────────────────────────────────────────────────────────────────────────────

/// `fillet(b, top_edges(b), r)` rounds exactly the edges the hand-rolled
/// relational walk picks, the four top-perimeter edges. Both fillets come from
/// one build at distinct radii, so their edge handles, all minted by
/// `extract_edges(b)`, compare directly.
#[test]
fn top_edges_one_liner_matches_the_hand_rolled_walk_e2e() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!(
            "skipping top_edges_one_liner_matches_the_hand_rolled_walk_e2e: OCCT not available"
        );
        return;
    }
    let build = RecordedBuild::of(
        r#"pub structure S {
    let b = box(50mm, 30mm, 10mm)
    let one_liner = fillet(b, top_edges(b), 1mm)
    let top = single(faces_by_normal(b, dir(0, 0, 1), 1deg))
    let walked = flat_map(adjacent_faces(b, top), |f| shared_edges(top, f))
    let walk = fillet(b, walked, 2mm)
}"#,
    );
    build.assert_no_errors("top_edges one-liner and hand-rolled walk");
    let fillets = build.curated_fillets();
    let [one_liner, walk] = &fillets[..] else {
        panic!(
            "the 1mm one-liner and the 2mm walk must each dispatch a curated fillet: {fillets:?}"
        );
    };
    assert_eq!(
        one_liner.edges.len(),
        4,
        "top_edges(b) of a box is its 4 top edges: {one_liner:?}"
    );
    let edge_set = |f: &CuratedFillet| f.edges.iter().copied().collect::<HashSet<_>>();
    assert_eq!(
        edge_set(one_liner),
        edge_set(walk),
        "top_edges(b) must pick exactly the walk's edges: {one_liner:?} vs {walk:?}"
    );
    let v_box = build.volume_of_first("box", |op| matches!(op, GeometryOp::Box { .. }));
    let v_one_liner = fillet_volume("top_edges one-liner", one_liner);
    assert!(
        v_one_liner < v_box - VOLUME_EPSILON_M3,
        "filleting must remove material: {v_one_liner:e} vs box {v_box:e}"
    );
}

/// The tray's concave edges are its 4 floor-wall edges and 4 inner corners; a
/// concave fillet adds material.
#[test]
fn concave_edges_fillet_of_a_tray_adds_material_e2e() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!("skipping concave_edges_fillet_of_a_tray_adds_material_e2e: OCCT not available");
        return;
    }
    let build = RecordedBuild::of(
        r#"pub structure S {
    let outer = box(100mm, 60mm, 30mm)
    let cut = translate(box(90mm, 50mm, 30mm), 0mm, 0mm, 5mm)
    let tray = difference(outer, cut)
    let f = fillet(tray, concave_edges(tray), 5mm)
}"#,
    );
    build.assert_no_errors("tray concave fillet");
    let fillet = build.only_curated_fillet("tray concave fillet");
    assert_eq!(
        fillet.edges.len(),
        8,
        "the tray has 8 concave edges: {fillet:?}"
    );
    let v_tray = build.volume_of_first("tray", |op| matches!(op, GeometryOp::Difference { .. }));
    let v_filleted = fillet_volume("tray concave fillet", &fillet);
    assert!(
        v_filleted > v_tray + VOLUME_EPSILON_M3,
        "a concave fillet must add material: {v_filleted:e} vs tray {v_tray:e}"
    );
}

/// Three fillets of one box at distinct radii, one per remaining class.
#[test]
fn vertical_bottom_and_convex_edges_fillets_of_a_box_e2e() {
    if !reify_kernel_occt::OCCT_AVAILABLE {
        eprintln!(
            "skipping vertical_bottom_and_convex_edges_fillets_of_a_box_e2e: OCCT not available"
        );
        return;
    }
    let build = RecordedBuild::of(
        r#"pub structure S {
    let b = box(50mm, 30mm, 10mm)
    let rounded_corners = fillet(b, vertical_edges(b), 1mm)
    let rounded_bottom = fillet(b, bottom_edges(b), 1.5mm)
    let rounded_all = fillet(b, convex_edges(b), 0.5mm)
}"#,
    );
    build.assert_no_errors("box edge-class fillets");
    let by_radius: Vec<(f64, usize)> = build
        .curated_fillets()
        .iter()
        .map(|f| ((f.radius_m * 1e4).round() / 10.0, f.edges.len()))
        .collect();
    assert_eq!(
        by_radius,
        vec![(0.5, 12), (1.0, 4), (1.5, 4)],
        "(radius mm, edge count): convex_edges @0.5mm, vertical_edges @1mm, bottom_edges @1.5mm"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// RecordedBuild: one UnifiedDag build of a source through RecordingKernel.
// ─────────────────────────────────────────────────────────────────────────────

/// 0.1 mm³ in m³: real fillet volume changes here are tens of mm³, far above
/// float noise.
const VOLUME_EPSILON_M3: f64 = 1e-10;

/// A curated (non-empty edge list) fillet as dispatched to the kernel.
#[derive(Debug)]
struct CuratedFillet {
    radius_m: f64,
    edges: Vec<GeometryHandleId>,
    volume_m3: Option<f64>,
}

/// A fillet over a resolved edge list; an empty list is the all-edges
/// back-compat path.
fn is_curated_fillet(op: &GeometryOp) -> bool {
    matches!(op, GeometryOp::Fillet { edges, .. } if !edges.is_empty())
}

/// What one UnifiedDag build of a source recorded through [`RecordingKernel`].
struct RecordedBuild {
    errors: Vec<String>,
    ops: Vec<GeometryOp>,
    op_handles: Vec<GeometryHandleId>,
    volumes: HashMap<GeometryHandleId, f64>,
}

impl RecordedBuild {
    fn of(source: &str) -> Self {
        let compiled = compile_source_with_stdlib(source);
        let compile_errors = errors_only(&compiled);
        assert!(
            compile_errors.is_empty(),
            "the fixture must compile with no errors, got: {compile_errors:#?}"
        );
        let recording_kernel =
            RecordingKernel::new(Box::new(reify_kernel_occt::OcctKernelHandle::spawn()));
        let ops_ref = recording_kernel.ops_ref();
        let op_handles_ref = recording_kernel.op_handles_ref();
        let volumes_ref = recording_kernel.volumes_ref();
        let mut engine = Engine::new(
            reify_eval::SolverPosture::SolverFree,
            Box::new(SimpleConstraintChecker),
            Some(Box::new(recording_kernel)),
        );
        engine.set_build_scheduler(BuildScheduler::UnifiedDag);
        let result = engine.build(&compiled, ExportFormat::Step);
        let errors = result
            .diagnostics
            .iter()
            .filter(|d| d.severity == reify_core::Severity::Error)
            .map(|d| d.message.clone())
            .collect();
        let ops = ops_ref.lock().unwrap().clone();
        let op_handles = op_handles_ref.lock().unwrap().clone();
        let volumes = volumes_ref.lock().unwrap().clone();
        Self {
            errors,
            ops,
            op_handles,
            volumes,
        }
    }

    /// [`Self::of`] the committed example at `relative_path` under `examples/`.
    fn of_example(relative_path: &str) -> Self {
        let path = reify_test_support::examples_corpus::examples_dir().join(relative_path);
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        Self::of(&source)
    }

    fn assert_no_errors(&self, label: &str) {
        assert!(
            self.errors.is_empty(),
            "{label}: the build must emit no Severity::Error diagnostic; errors={:#?}",
            self.errors
        );
    }

    /// Curated fillets, one per distinct (target, radius) and sorted by radius:
    /// a re-dispatch of the same fillet is not a second fillet, so two
    /// same-radius fillets of one body read as one.
    fn curated_fillets(&self) -> Vec<CuratedFillet> {
        let distinct: std::collections::BTreeMap<String, CuratedFillet> = self
            .ops
            .iter()
            .zip(&self.op_handles)
            .filter_map(|(op, handle)| match op {
                GeometryOp::Fillet {
                    target,
                    edges,
                    radius,
                } if !edges.is_empty() => Some((
                    format!("{target:?}|{radius:?}"),
                    CuratedFillet {
                        radius_m: radius.as_f64().expect("a fillet radius is numeric"),
                        edges: edges.clone(),
                        volume_m3: self.volumes.get(handle).copied(),
                    },
                )),
                _ => None,
            })
            .collect();
        let mut fillets: Vec<CuratedFillet> = distinct.into_values().collect();
        fillets.sort_by(|a, b| a.radius_m.total_cmp(&b.radius_m));
        fillets
    }

    /// The single curated fillet this build must have dispatched.
    fn only_curated_fillet(&self, label: &str) -> CuratedFillet {
        let mut fillets = self.curated_fillets();
        assert_eq!(
            fillets.len(),
            1,
            "{label}: exactly one curated fillet must dispatch; got {fillets:?}; ops: {:?}",
            self.ops
        );
        fillets.remove(0)
    }

    /// The cached volume of every recorded op matching `is_op`, in dispatch
    /// order; `None` where the kernel gave no finite positive volume.
    fn volumes_of(&self, is_op: impl Fn(&GeometryOp) -> bool) -> Vec<Option<f64>> {
        self.ops
            .iter()
            .zip(&self.op_handles)
            .filter(|(op, _)| is_op(op))
            .map(|(_, handle)| self.volumes.get(handle).copied())
            .collect()
    }

    /// The volume of the first recorded op matching `is_op`.
    fn volume_of_first(&self, label: &str, is_op: impl Fn(&GeometryOp) -> bool) -> f64 {
        self.expect_volume(label, self.volumes_of(is_op).first().copied())
    }

    /// The volume of the last recorded op matching `is_op`.
    fn volume_of_last(&self, label: &str, is_op: impl Fn(&GeometryOp) -> bool) -> f64 {
        self.expect_volume(label, self.volumes_of(is_op).last().copied())
    }

    fn expect_volume(&self, label: &str, matched: Option<Option<f64>>) -> f64 {
        matched
            .unwrap_or_else(|| panic!("{label}: no matching op recorded; ops: {:?}", self.ops))
            .unwrap_or_else(|| {
                panic!(
                    "{label}: the op's volume must be cached; volumes: {:?}",
                    self.volumes
                )
            })
    }
}

fn fillet_volume(label: &str, fillet: &CuratedFillet) -> f64 {
    fillet
        .volume_m3
        .unwrap_or_else(|| panic!("{label}: the fillet's volume must be cached: {fillet:?}"))
}

// ─────────────────────────────────────────────────────────────────────────────
// RecordingKernel: transparent GeometryKernel proxy that captures executed ops,
// their result handles, and — via immediate post-execute kernel query — their
// volumes. The volume cache is the fallback for when `result.values["v_cur"]`
// returns Undef for Modify-op results under the current unified-DAG path.
// ─────────────────────────────────────────────────────────────────────────────

/// A transparent [`GeometryKernel`] proxy that records every SUCCESSFUL
/// [`GeometryOp`] dispatched through [`execute`](GeometryKernel::execute) and
/// [`execute_with_history`](GeometryKernel::execute_with_history), forwarding
/// ALL calls to the inner kernel unchanged.
///
/// **Ops are recorded only on success** (after the delegate call returns `Ok`).
/// Failed ops (kernel error) are NOT recorded — this keeps `ops` and `op_handles`
/// in sync with the realizations that actually produced a valid handle.
///
/// **Volume caching:** immediately after a successful execute, the proxy queries
/// `Volume(handle.id())` on the inner kernel and caches the result. This lets the
/// test use real OCCT volumes for ALL realized geometry (box, curated fillet,
/// all-edges fillet) without going through the engine's `result.values` post-process,
/// which may leave Modify-op volume cells at Undef.
///
/// The curated `Fillet` op may dispatch through either path under the unified-DAG
/// executor (cf. `topology_attribute_local_features_e2e.rs` routing fillet through
/// `execute_with_history`), so **both** paths record + cache.
///
/// Clone the shared [`Arc`]s via [`ops_ref`](Self::ops_ref) /
/// [`op_handles_ref`](Self::op_handles_ref) / [`volumes_ref`](Self::volumes_ref)
/// **before** moving `self` into `Box<dyn GeometryKernel>` to retain visibility
/// after the move.
struct RecordingKernel {
    inner: Box<dyn GeometryKernel>,
    /// Successfully-executed ops (parallel to `op_handles`).
    ops: Arc<Mutex<Vec<GeometryOp>>>,
    /// Handle ID for each successfully-executed op (parallel to `ops`).
    op_handles: Arc<Mutex<Vec<GeometryHandleId>>>,
    /// Cached volumes (m³) for each handle that had a successful, finite, positive
    /// `GeometryQuery::Volume` response from the inner kernel.
    volumes: Arc<Mutex<HashMap<GeometryHandleId, f64>>>,
}

impl RecordingKernel {
    /// Wrap `inner` in a recording proxy with empty op log, handle list, and volume cache.
    fn new(inner: Box<dyn GeometryKernel>) -> Self {
        Self {
            inner,
            ops: Arc::new(Mutex::new(Vec::new())),
            op_handles: Arc::new(Mutex::new(Vec::new())),
            volumes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Clone the shared op-log [`Arc`]. Must be called **before** moving `self`.
    fn ops_ref(&self) -> Arc<Mutex<Vec<GeometryOp>>> {
        Arc::clone(&self.ops)
    }

    /// Clone the shared handle-list [`Arc`] (parallel to `ops`). Must be called
    /// **before** moving `self`.
    fn op_handles_ref(&self) -> Arc<Mutex<Vec<GeometryHandleId>>> {
        Arc::clone(&self.op_handles)
    }

    /// Clone the shared volume-cache [`Arc`]. Must be called **before** moving `self`.
    fn volumes_ref(&self) -> Arc<Mutex<HashMap<GeometryHandleId, f64>>> {
        Arc::clone(&self.volumes)
    }

    /// Record a successful op + its handle, and cache its volume from the inner kernel.
    ///
    /// Called only after `Ok(handle)` — failed ops are NOT recorded.
    fn record_success(&mut self, op: &GeometryOp, handle_id: GeometryHandleId) {
        self.ops.lock().unwrap().push(op.clone());
        self.op_handles.lock().unwrap().push(handle_id);
        // Query the volume immediately while we hold the kernel. The OCCT kernel
        // returns `Value::Real(v)` (m³) for Volume queries (see geometry.rs kernel
        // reply contract). Non-volume-queryable shapes (e.g. Sdf, Voxel) or errors
        // are silently skipped — the volume cache entry is simply absent.
        if let Ok(Value::Real(v)) = self.inner.query(&GeometryQuery::Volume(handle_id))
            && v.is_finite()
            && v > 0.0
        {
            self.volumes.lock().unwrap().insert(handle_id, v);
        }
    }
}

impl GeometryKernel for RecordingKernel {
    fn execute(&mut self, op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
        let result = self.inner.execute(op)?;
        self.record_success(op, result.id);
        Ok(result)
    }

    fn execute_with_history(
        &mut self,
        op: &GeometryOp,
    ) -> Result<(GeometryHandle, AttributeHistory), GeometryError> {
        let (handle, history) = self.inner.execute_with_history(op)?;
        self.record_success(op, handle.id);
        Ok((handle, history))
    }

    fn query(&self, query: &GeometryQuery) -> Result<Value, QueryError> {
        self.inner.query(query)
    }

    fn query_many(&self, queries: &[GeometryQuery]) -> Result<Vec<Value>, QueryError> {
        self.inner.query_many(queries)
    }

    fn export(
        &self,
        handle: GeometryHandleId,
        format: ExportFormat,
        writer: &mut dyn std::io::Write,
    ) -> Result<(), ExportError> {
        self.inner.export(handle, format, writer)
    }

    fn export_with_options(
        &self,
        handle: GeometryHandleId,
        format: ExportFormat,
        options: &ExportOptions,
        writer: &mut dyn std::io::Write,
    ) -> Result<Vec<ExportWarning>, ExportError> {
        self.inner
            .export_with_options(handle, format, options, writer)
    }

    fn tessellate(&self, handle: GeometryHandleId, tolerance: f64) -> Result<Mesh, TessError> {
        self.inner.tessellate(handle, tolerance)
    }

    fn extract_edges(
        &mut self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        self.inner.extract_edges(handle)
    }

    fn extract_faces(
        &mut self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        self.inner.extract_faces(handle)
    }

    fn extract_vertices(
        &mut self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        self.inner.extract_vertices(handle)
    }

    fn densify_grid_to_sampled(
        &mut self,
        handle: GeometryHandleId,
    ) -> Result<SampledField, QueryError> {
        self.inner.densify_grid_to_sampled(handle)
    }

    fn execute_split(&mut self, op: &GeometryOp) -> Result<Vec<GeometryHandleId>, GeometryError> {
        self.inner.execute_split(op)
    }

    fn make_compound(
        &mut self,
        handles: &[GeometryHandleId],
    ) -> Result<GeometryHandle, GeometryError> {
        self.inner.make_compound(handles)
    }

    fn ingest_mesh(&mut self, mesh: &Mesh) -> Result<GeometryHandle, GeometryError> {
        self.inner.ingest_mesh(mesh)
    }

    fn attribute_hook(&self) -> Option<&dyn KernelAttributeHook> {
        self.inner.attribute_hook()
    }

    fn measure_mesh_deviation(&self, handle: GeometryHandleId, mesh: &Mesh) -> Option<f64> {
        self.inner.measure_mesh_deviation(handle, mesh)
    }
}
