//! A-posteriori adaptive refinement loop control + budget enforcement.
//!
//! PRD reference: `docs/prds/v0_4/a-posteriori-error-estimation.md`
//! (Task decomposition #2, task 2997).
//!
//! This module implements the v0.4 a-posteriori outer refinement loop —
//! `solve → estimate → mark → refine → re-solve` — with three budget knobs
//! ("any of these stops it"), Dörfler bulk marking (θ = 0.5), and a
//! `>10%`-stall-drop termination rule, plus the `ConvergenceStatus` /
//! `BudgetReason` termination-reason bookkeeping this task OWNS.
//!
//! # Distinct from `progressive`
//!
//! [`crate::progressive`] (v0.3 task #15) is a DIFFERENT refinement scheme — a
//! `mesh_tol`/`cg_tol` pass schedule with yield-proximity auto-refine, carrying
//! its own `TerminationReason`/`AdvanceDecision` vocabulary. This module is the
//! distinct v0.4 a-posteriori Dörfler + Z-Z + budget + stall model with its own
//! [`ConvergenceStatus`]/[`BudgetReason`] vocabulary (mirroring the DSL enum
//! from task 2998). The two termination models are NOT interchangeable.
//!
//! # Kernel-form primitives; eval threading deferred
//!
//! Following the crate convention ([`crate::error_estimator`],
//! [`crate::volume_refine`], [`crate::progressive`]): this module ships
//! plain-`f64` kernel-form primitives. The `reify_ir::Value::Enum` bridge that
//! maps a Rust [`ConvergenceStatus`] into the DSL enum, and running the loop
//! inside reify-eval's elastic-static compute target, are OUT OF SCOPE here
//! (mirroring the `progressive` → engine-integration split). The Rust enums
//! mirror the DSL variant/payload-field names exactly so the future bridge is
//! mechanical.

use reify_ir::{Mesh, VolumeMesh};
use reify_kernel_gmsh::MeshingOptions;

use crate::volume_refine::{RefineError, refine_with_size_field_validated, tet_shape};

// ---------------------------------------------------------------------------
// Termination-reason data model (mirrors solver_elastic.ri exactly).
// ---------------------------------------------------------------------------

/// Why an a-posteriori adaptive refinement loop stopped before reaching its
/// accuracy target.
///
/// Mirrors the DSL `enum BudgetReason` in
/// `crates/reify-compiler/stdlib/solver_elastic.ri` — the variant set and the
/// canonical order `[TargetMissed, MaxIterations, MaxDofs, Stalled]` match
/// exactly so the future `reify_ir::Value::Enum` bridge is mechanical.
#[derive(Debug, Clone, PartialEq)]
pub enum BudgetReason {
    /// Budget exhausted with the error estimate still above `target_accuracy`.
    ///
    /// **Reserved for DSL mirroring — not emitted by [`run_adaptive_refinement`].**
    /// The Rust driver always reports the *specific* cap it hit
    /// ([`MaxIterations`](BudgetReason::MaxIterations),
    /// [`MaxDofs`](BudgetReason::MaxDofs)) or [`Stalled`](BudgetReason::Stalled)
    /// rather than this catch-all, so the loss of accuracy is attributable. This
    /// variant exists only to keep the enum 1:1 with the DSL `BudgetReason` in
    /// `solver_elastic.ri` (which a future eval bridge or alternative driver may
    /// surface); the variant-construction contract test pins it.
    TargetMissed,
    /// Hit the `max_refinement_iterations` cap.
    MaxIterations,
    /// The next refinement would exceed the `max_dofs` cap.
    MaxDofs,
    /// The global error indicator stopped improving iteration-over-iteration,
    /// with budget remaining.
    Stalled,
}

/// The a-posteriori solve's confidence signal.
///
/// Mirrors the DSL `enum ConvergenceStatus` (a data-carrying enum, DCE) in
/// `solver_elastic.ri`: the variant names and the `final_indicator` payload
/// field name match exactly so the future eval `Value::Enum` bridge is a 1:1
/// mapping with no renaming.
#[derive(Debug, Clone, PartialEq)]
pub enum ConvergenceStatus {
    /// The solve reached its accuracy target; `final_indicator` carries the
    /// [`AdaptiveEstimate::relative_error`] (dimensionless).
    Converged { final_indicator: f64 },
    /// The adaptive loop stopped before hitting the target; `reason` explains
    /// why (budget cap or stall). Per the PRD this is a warning + downgraded
    /// confidence, never a hard error.
    NotConverged { reason: BudgetReason },
}

/// The three budget knobs that bound the adaptive loop ("any of these stops
/// it"), mirroring `ElasticOptions` in `solver_elastic.ri`.
#[derive(Debug, Clone, PartialEq)]
pub struct RefinementBudget {
    /// Relative error target FOR THE SELECTED ESTIMATOR; the loop converges
    /// once [`AdaptiveEstimate::relative_error`] is `<=` this value.
    /// (`ElasticOptions.target_accuracy`.)
    pub target_accuracy: f64,
    /// Upper bound on refinement iterations. `0` is legitimate (one solve, no
    /// refinement). (`ElasticOptions.max_refinement_iterations`.)
    pub max_refinement_iterations: usize,
    /// Degrees-of-freedom budget cap. (`ElasticOptions.max_dofs`.)
    pub max_dofs: usize,
}

// ---------------------------------------------------------------------------
// Per-probe target_accuracy contract (task 3000 / PRD
// `docs/prds/v0_4/a-posteriori-error-estimation.md` Task decomposition #5,
// part (a)).
// ---------------------------------------------------------------------------

/// [`RefinementBudget::target_accuracy`] for an auto-resolve probe classified
/// as **far** from any constraint boundary.
///
/// A coarse solve at this looser tolerance converges immediately (no
/// refinement loop needed) — the common case, where the probe's feasibility
/// is not in question. This is a PRD-specified contract constant, not a
/// measured tolerance.
pub const FAR_FROM_BOUNDARY_TARGET_ACCURACY: f64 = 0.10;

/// [`RefinementBudget::target_accuracy`] for an auto-resolve probe classified
/// as **near** a constraint boundary.
///
/// The tighter tolerance drives [`run_adaptive_refinement`]'s refinement
/// loop, so a probe whose feasibility is uncertain gets the accuracy needed
/// to trust the near-boundary classification. This is a PRD-specified
/// contract constant, not a measured tolerance.
pub const NEAR_BOUNDARY_TARGET_ACCURACY: f64 = 0.01;

/// Choose the per-probe [`RefinementBudget::target_accuracy`] from a
/// near-constraint-boundary classification.
///
/// `near_boundary` is the caller's `near_constraint_boundary` result (see
/// [`crate::progressive::near_constraint_boundary`]) or an equivalent
/// classification: `true` selects [`NEAR_BOUNDARY_TARGET_ACCURACY`] (0.01),
/// `false` selects [`FAR_FROM_BOUNDARY_TARGET_ACCURACY`] (0.10).
///
/// # Eval-threading scope note
///
/// This is a pure kernel-form primitive (see the module's "Kernel-form
/// primitives; eval threading deferred" doc section above): a live call site
/// that computes `near_boundary` per auto-resolve probe and feeds this value
/// into a [`RefinementBudget`] is deferred future work. Today the auto-resolve
/// loop (`reify-eval`'s symbolic Nelder-Mead dimensional constraint solver)
/// has no FEA-per-probe call site to wire this into.
pub fn probe_target_accuracy(near_boundary: bool) -> f64 {
    if near_boundary {
        NEAR_BOUNDARY_TARGET_ACCURACY
    } else {
        FAR_FROM_BOUNDARY_TARGET_ACCURACY
    }
}

/// The event that might trigger an a-posteriori adaptive refinement pass.
///
/// [`should_run_refinement`] maps each variant to the PRD's lazy-refinement
/// timing rule. Mirrors the interaction sources a live caller distinguishes:
/// two "cheap, frequent, don't refine" sources
/// ([`ParameterProbe`](RefineTrigger::ParameterProbe),
/// [`ParameterSlide`](RefineTrigger::ParameterSlide)) and three "settled
/// moment, refine now" sources
/// ([`AutoResolveAccept`](RefineTrigger::AutoResolveAccept),
/// [`ExplicitRequest`](RefineTrigger::ExplicitRequest),
/// [`UserPause`](RefineTrigger::UserPause)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefineTrigger {
    /// An intermediate probe inside the auto-resolve loop (symbolic
    /// dimensional constraint solve) — many per resolve, not a settled
    /// answer.
    ParameterProbe,
    /// An interactive parameter drag/slide — many per second while the user
    /// is mid-gesture.
    ParameterSlide,
    /// Auto-resolve accepted a final answer.
    AutoResolveAccept,
    /// The user (or an API caller) explicitly asked for a refine-now pass.
    ExplicitRequest,
    /// A user-pause heuristic fired (interaction has settled).
    UserPause,
}

/// Should this [`RefineTrigger`] start an a-posteriori adaptive refinement
/// pass?
///
/// Per the PRD, refinement fires on a settled moment — auto-resolve's final
/// accepted answer, an explicit user request, or a user-pause heuristic —
/// and **never** on every intermediate parameter probe or interactive slide.
///
/// # Perf trade
///
/// A refinement pass invalidates the entity's morph cache (see
/// `reify-eval`'s `Engine::invalidate_morph_source`), forcing the next
/// `VolumeMesh` production to do a full remesh instead of a cheap morph. This
/// rule is what keeps that cost paid once per settled moment rather than once
/// per probe or slide: [`ParameterProbe`](RefineTrigger::ParameterProbe) and
/// [`ParameterSlide`](RefineTrigger::ParameterSlide) always return `false`
/// here, so the morph cache survives the many cheap, frequent triggers and is
/// only invalidated on the few settled-moment ones.
pub fn should_run_refinement(trigger: RefineTrigger) -> bool {
    matches!(
        trigger,
        RefineTrigger::AutoResolveAccept
            | RefineTrigger::ExplicitRequest
            | RefineTrigger::UserPause
    )
}

/// The scalar result of a goal-oriented (dual-weighted) estimate.
///
/// PRD `docs/prds/v0_6/goal-oriented-error-estimation.md` §5.5. Carried by
/// [`AdaptiveEstimate::qoi`] when the loop is driven by a quantity of
/// interest; absent on the energy-norm path.
#[derive(Debug, Clone, PartialEq)]
pub struct QoiEstimate {
    /// `J(u_h)` — the quantity of interest on the current discrete solution,
    /// in the QoI's own units (a length, a pressure, …).
    pub value: f64,
    /// Signed estimate of `J(u) − J(u_h)`, from
    /// [`crate::error_estimator::DualWeightedIndicator::qoi_error_estimate`].
    pub error_estimate: f64,
    /// Cancellation-free bound `Σ |η_K| ≥ |error_estimate|`, from
    /// [`crate::error_estimator::DualWeightedIndicator::qoi_error_bound`].
    pub error_bound: f64,
}

/// One iteration's solve-and-estimate output.
///
/// The loop is estimator-AGNOSTIC: it compares `relative_error` against
/// `target_accuracy`, marks on `per_element`, and gates on `n_dofs`, without
/// knowing which estimator produced them.
#[derive(Debug, Clone, PartialEq)]
pub struct AdaptiveEstimate {
    /// The estimator-defined DIMENSIONLESS quantity compared against
    /// [`RefinementBudget::target_accuracy`] and fed to [`is_stalled`].
    ///
    /// For the Z-Z estimator this is
    /// [`crate::error_estimator::ZzIndicator::global_relative_energy_error`];
    /// for a goal-oriented one it is a QoI-relative error. The name
    /// deliberately does not say which — its predecessor, `global_indicator`,
    /// baked the energy norm into a seam both estimators pass through.
    ///
    /// # Must be FINITE
    ///
    /// A `NaN` slips past every termination test in
    /// [`run_adaptive_refinement`]: both `relative_error <= target_accuracy`
    /// and [`is_stalled`]'s `curr >= (1 − drop) · prev` are `false` for
    /// `NaN`, so the loop takes NEITHER exit and burns
    /// `max_refinement_iterations` full remesh-and-solve cycles on a value
    /// that means nothing. Non-finite is easy to produce on the
    /// goal-oriented path, whose natural definition is
    /// `error_bound / |J(u_h)|` and whose `J(u_h)` is exactly zero for a
    /// displacement QoI evaluated at a symmetry point. An estimator that
    /// cannot form a meaningful ratio must report a conservative FINITE
    /// value, or fail with its own typed error, rather than pass the
    /// division through — which is what the Z-Z path's zero-energy guard
    /// ([`crate::error_estimator::compute_zz_indicator`]) already does.
    pub relative_error: f64,

    /// Per-element NON-NEGATIVE marking weights (element order), the
    /// [`mark_dorfler`] input.
    ///
    /// `η_e` for the Z-Z estimator;
    /// [`crate::error_estimator::DualWeightedIndicator::marking_weights`]
    /// (`|η_K|`) for the dual-weighted one.
    ///
    /// # Marked-set sizes are NOT comparable across estimators
    ///
    /// PRD §5.2: the two are not homogeneous of the same degree — Z-Z marks
    /// on a square root, the dual-weighted indicator on an energy — and
    /// Dörfler's prefix rule is not invariant under squaring. The same mesh
    /// and the same θ can therefore mark a different NUMBER of elements
    /// depending on the estimator, by design. No test may assert that the
    /// two agree on marked-set size.
    pub per_element: Vec<f64>,

    /// Degrees of freedom of the current mesh.
    pub n_dofs: usize,

    /// The goal-oriented estimate, when one was computed.
    ///
    /// `None` on the energy-norm path. The loop CARRIES this without reading
    /// it — nothing in the termination, marking or stall logic branches on it
    /// — so that the landed Z-Z behaviour cannot drift as the goal-oriented
    /// path is built out around it.
    pub qoi: Option<QoiEstimate>,
}

/// Dependency-injection seam for the adaptive refinement loop.
///
/// [`run_adaptive_refinement`] drives an implementor through
/// `solve → estimate → mark → refine → re-solve` without knowing how a solve
/// or a refine is performed. The real implementation wires a CG solve +
/// [`crate::error_estimator::compute_zz_indicator`] into `solve_and_estimate`
/// and [`refine_marked_elements`] into `refine`; the test suite supplies
/// deterministic synthetic stubs. This decoupling is what lets the loop
/// control be exercised with the task's "stub indicator + refiner" strategy,
/// independent of the heavy solve pipeline.
pub trait AdaptiveProblem {
    /// Error type returned by BOTH seam methods (e.g.
    /// [`crate::volume_refine::RefineError`], or `Infallible` for stubs that
    /// cannot fail either way).
    type Error;

    /// Solve on the current mesh and return the a-posteriori estimate.
    ///
    /// # Errors
    ///
    /// Estimation is fallible because a goal-oriented estimator can stop
    /// being computable part-way through a run: a coordinate-addressed QoI
    /// (`crate::qoi`) is re-resolved against every mesh the loop produces,
    /// and one of them may place its point outside the body. An infallible
    /// signature left such an estimator only two options — panic, or invent
    /// a number — and an invented error estimate is indistinguishable from
    /// convergence.
    fn solve_and_estimate(&mut self) -> Result<AdaptiveEstimate, Self::Error>;

    /// Refine the mesh, targeting the Dörfler-`marked` elements.
    fn refine(&mut self, marked: &[usize]) -> Result<(), Self::Error>;
}

/// Canonical Dörfler bulk-marking fraction θ = 0.5 (the task default).
///
/// θ is the fraction of `Σ_e w_e` — the per-element marking weights,
/// accumulated linearly — that the marked set must reach. For Z-Z weights
/// `w_e = η_e` that set also captures at least θ of `Σ_e η_e²`, the energy the
/// global indicator is built from (see [`mark_dorfler`]). Pass this to
/// [`mark_dorfler`] / [`run_adaptive_refinement`] unless a caller overrides it.
pub const DORFLER_THETA: f64 = 0.5;

/// Dörfler ("bulk") marking: select the smallest set of elements whose summed
/// indicators reach `theta` × the total indicator.
///
/// # Algorithm
///
/// 1. `total = Σ_e indicators[e]`.
/// 2. Visit elements in order of indicator **descending**, ties broken by
///    **index ascending** (so the marked set is bit-deterministic).
/// 3. Accumulate from the largest, marking each visited element, and stop as
///    soon as the running sum reaches `theta * total`.
/// 4. Return the marked indices sorted **ascending**.
///
/// # Linear accumulation is deliberate
///
/// Mathematically — for non-negative reals in exact arithmetic — the
/// descending-prefix set marked here also satisfies `Σ_M w² ≥ θ Σ w²` at the
/// same θ, and contains the minimal such set: a valid, non-minimal Dörfler
/// set. In `f64` this can slip at the margins (rounding in the sums, or
/// distinct tiny weights whose squares tie or underflow to zero). Pinned in the
/// exact-arithmetic regime (integer weights, dyadic θ) by
/// `the_linear_dorfler_set_meets_the_squared_bulk_criterion_and_contains_the_minimal_squared_set`
/// in `tests/adaptive_refinement_tests.rs`; rationale and measurements in
/// `docs/prds/v0_4/a-posteriori-error-estimation.md` (Dörfler amendment).
///
/// # Fail-closed: non-finite indicators are excluded, not ordered
///
/// A NaN error indicator poisons `total` (`Σ` includes a NaN ⇒ NaN) and
/// scrambles `partial_cmp`-based ordering (NaN compares `Equal` against every
/// value); an infinite indicator poisons `total` to `±Inf`, which either
/// marks every element (`+Inf` ⇒ `cumulative >= threshold` never trips) or
/// marks none (`-Inf` ⇒ `cumulative(0) >= -Inf` trips immediately) — in
/// either case producing a marked set that does not reflect the finite error
/// field. This is upstream pathology in the solve's error indicator, not a
/// condition [`mark_dorfler`] can silently paper over: every non-finite
/// indicator is excluded from both `total` and the sort order (so it can
/// never be marked), a single WARN is emitted, and the finite sub-problem is
/// marked exactly as if the non-finite entries were never present. Mirrors
/// the fail-closed guard in
/// [`through_thickness_check`](reify_kernel_gmsh::through_thickness::through_thickness_check).
///
/// Summation overflow gets the same fail-closed treatment. Every individual
/// indicator folded into `total` can be finite yet their sum can still
/// overflow to `±Inf` (e.g. two indicators near `f64::MAX`), reproducing the
/// "every element marked" pathology above from a threshold that has itself
/// become infinite. `mark_dorfler` checks `total` for finiteness after the
/// fold and, if it overflowed, warns once and returns an empty `Vec` rather
/// than risk an over-marked set.
///
/// The "single WARN" guarantee above is **per-guard, not per-call**: a call
/// whose input is both non-finite-poisoned (at least one non-finite entry)
/// *and* overflow-poisoned (the finite remainder's sum still overflows)
/// trips both guards and emits **two** WARN events — one with `reason =
/// "non_finite_indicator"`, one with `reason = "non_finite_total"` —
/// distinguished by the `reason` field, before returning an empty `Vec`.
///
/// # Edge cases
///
/// An empty slice and an all-zero indicator vector both return an empty `Vec`:
/// when `total == 0` the threshold is `0`, and the empty set already satisfies
/// `cumulative(0) >= theta * 0`, so no element is marked. A zero-error field
/// (e.g. the Zienkiewicz patch test) therefore triggers no wasted refinement,
/// consistent with [`crate::error_estimator`]'s zero-energy guard. Non-finite
/// indicators compose with this: excluded per the fail-closed policy above
/// rather than contributing to `total`, so an all-non-finite slice behaves
/// like an all-zero one — an empty marked set, plus the single WARN.
pub fn mark_dorfler(indicators: &[f64], theta: f64) -> Vec<usize> {
    // Single pass over `indicators`: tally non-finite entries, sum the
    // finite ones, and collect the finite indices that will be sorted below.
    let mut n_non_finite = 0usize;
    let mut total = 0.0_f64;
    let mut order: Vec<usize> = Vec::new();
    for (i, &v) in indicators.iter().enumerate() {
        if v.is_finite() {
            order.push(i);
            total += v;
        } else {
            n_non_finite += 1;
        }
    }
    if n_non_finite > 0 {
        tracing::warn!(
            target: "reify_solver_elastic::adaptive",
            reason = "non_finite_indicator",
            n_non_finite = n_non_finite,
            n_indicators = indicators.len(),
            "Dörfler marking: excluded non-finite error indicator(s) from the \
             marked set (likely upstream pathology in the solve's error \
             field); finite indicators still marked per the Dörfler threshold"
        );
    }

    // Fail-closed against summation overflow: every value folded into
    // `total` above is individually finite, but the sum itself can still
    // overflow to `±Inf` (e.g. two indicators near `f64::MAX`). An infinite
    // `total` poisons `threshold` to `±Inf`, reproducing the same
    // "cumulative >= threshold never trips ⇒ every element marked" pathology
    // documented above for non-finite indicators — so it gets the same
    // fail-closed treatment: warn once and mark nothing rather than risk an
    // over-marked set.
    if !total.is_finite() {
        tracing::warn!(
            target: "reify_solver_elastic::adaptive",
            reason = "non_finite_total",
            n_indicators = indicators.len(),
            "Dörfler marking: finite indicators summed to a non-finite total \
             (summation overflow); marking nothing rather than risking an \
             over-marked set"
        );
        return Vec::new();
    }

    let threshold = theta * total;

    // Sort the finite indices by (indicator desc, index asc) — a total
    // order, so the result is deterministic regardless of sort stability.
    // Every entry in `order` is finite (non-finite indices were excluded
    // above; see "Fail-closed" above), so `total_cmp` is panic-free here and
    // agrees with the old `partial_cmp`-based order on any finite value — the
    // two orders diverge only on signed zero (`total_cmp` places -0.0 before
    // +0.0, while `partial_cmp` treats them as Equal). This function is
    // `pub` with no precondition barring negative indicators, but the
    // agreement holds regardless of sign, so no such precondition is needed.
    order.sort_by(|&a, &b| indicators[b].total_cmp(&indicators[a]).then(a.cmp(&b)));

    let mut cumulative = 0.0_f64;
    let mut marked: Vec<usize> = Vec::new();
    for &idx in &order {
        if cumulative >= threshold {
            break;
        }
        cumulative += indicators[idx];
        marked.push(idx);
    }

    marked.sort_unstable();
    marked
}

/// Minimum relative drop in the global error indicator required **between**
/// successive refinement iterations for the loop to keep going. A drop of this
/// fraction or less is treated as insufficient progress (a stall).
pub const STALL_MIN_RELATIVE_DROP: f64 = 0.10;

/// Stall detection: returns `true` when the relative drop in the global error
/// indicator from `prev_global` to `curr_global` is **at most**
/// [`STALL_MIN_RELATIVE_DROP`] (10%) — i.e. the loop stopped making enough
/// progress to justify another refinement.
///
/// # Boundary semantics
///
/// The rule requires a drop of *strictly more than* 10% to continue, so an
/// **exactly** 10% drop counts as stalled. Encoded as
/// `curr_global >= (1 - STALL_MIN_RELATIVE_DROP) * prev_global`, which avoids a
/// division (no `prev == 0` hazard: `prev` is only compared after a
/// non-converged iteration, where `global > target_accuracy > 0`). A grown
/// indicator (`curr > prev`) is likewise stalled.
pub fn is_stalled(prev_global: f64, curr_global: f64) -> bool {
    curr_global >= (1.0 - STALL_MIN_RELATIVE_DROP) * prev_global
}

/// Canonical h/2 size hints for a Dörfler-marked element set.
///
/// Returns one target characteristic size per element (in element order): each
/// `marked` element has its current size halved (h → h/2, the canonical
/// uniform refinement of a marked element), every unmarked element keeps its
/// current size. The returned `Vec` therefore feeds directly into
/// [`crate::volume_refine::refine_with_size_field`] (one hint per element).
///
/// `marked` is expected to hold distinct in-range indices (as produced by
/// [`mark_dorfler`]); each listed index halves the corresponding entry.
pub fn dorfler_size_hints(marked: &[usize], current_sizes: &[f64]) -> Vec<f64> {
    let mut sizes = current_sizes.to_vec();
    for &idx in marked {
        sizes[idx] *= 0.5;
    }
    sizes
}

/// Per-element characteristic size of a P1 tet mesh: one entry per `conns`
/// element, in `conns` order, each the mean of that tet's six edge lengths.
///
/// This is the canonical producer of [`refine_marked_elements`]'s
/// `current_sizes`. The mean edge is the length gmsh's background size field
/// targets, so feeding it back unchanged keeps a zero-mark refine close to the
/// input density on the measured fixtures (tet-count ratio 0.93-1.10). Coarse
/// or thin sections still densify through the MIN vertex projection (a unit
/// box at 0.25 reads 1.36; residual owned by #7702). Measurements:
/// `tests/volume_refine_tests.rs::zero_mark_refine_keeps_the_tet_count_within_band_of_the_input`.
///
/// # Panics
///
/// If a `conns` entry indexes past `nodes` (plain slice indexing — the same
/// contract as the solve pipeline).
pub fn tet_mean_edge_lengths(nodes: &[[f64; 3]], conns: &[[usize; 4]]) -> Vec<f64> {
    const EDGES: [(usize, usize); 6] = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
    conns
        .iter()
        .map(|conn| {
            let total: f64 = EDGES
                .iter()
                .map(|&(a, b)| {
                    let (p, q) = (nodes[conn[a]], nodes[conn[b]]);
                    let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
                    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
                })
                .sum();
            total / EDGES.len() as f64
        })
        .collect()
}

/// Drive the a-posteriori adaptive refinement loop over an injected
/// [`AdaptiveProblem`]:
/// `solve → estimate → terminate? → mark → refine → re-solve`.
///
/// Each iteration solves on the current mesh, then evaluates the termination
/// conditions in **first-match precedence**; if none fire it Dörfler-marks the
/// per-element weights (fraction `theta`) and refines before re-solving.
///
/// # Errors
///
/// Propagates `P::Error` from EITHER seam — `solve_and_estimate` as well as
/// `refine` — at the point of failure, leaving the problem in whatever state
/// the failing call left it.
///
/// # Panics
///
/// If any [`AdaptiveEstimate::relative_error`] is not finite, immediately on
/// the solve that produced it. That field's own doc makes finiteness a
/// contract, and this is where it is enforced: the violation is a defect in
/// the injected estimator, not user data, so it follows the crate's
/// unconditional-`assert!` convention rather than becoming a
/// [`ConvergenceStatus`]. The alternative was rejected on both counts —
/// [`BudgetReason`] is a 1:1 mirror of the DSL enum in
/// `solver_elastic.ri` (pinned variant-for-variant, with a wire discriminant
/// in `reify-compute-contract`), so a new "non-finite estimate" variant is
/// not this seam's to mint; and reporting one as `NotConverged` would dress
/// an estimator bug as an ordinary budget outcome.
///
/// The check is deliberately NOT a `debug_assert!`. A `NaN` takes neither
/// the target nor the stall exit, so the loop would spend its entire
/// `max_refinement_iterations` on full remesh-and-solve cycles against a
/// meaningless number — and it would do so only in RELEASE, which is exactly
/// where real solves run and where the wasted budget costs minutes to hours.
/// Same reasoning, same strength as
/// [`crate::qoi::QoiError::DegenerateContributingSet`].
///
/// # Termination precedence: target > max-iter > max-dofs > stall
///
/// 1. **Target** — `relative_error <= target_accuracy` ⇒
///    [`ConvergenceStatus::Converged`]. Success outranks every budget reason,
///    so a solve that meets the target while also tripping a cap still reports
///    `Converged`.
/// 2. **Max iterations** — `iter >= max_refinement_iterations` ⇒
///    [`BudgetReason::MaxIterations`]. `max_refinement_iterations == 0` is
///    legitimate: one solve, zero refinements.
/// 3. **Max dofs** — `n_dofs >= max_dofs` ⇒ [`BudgetReason::MaxDofs`]. The
///    operational reading of "the next refinement would exceed `max_dofs`":
///    any refine only grows the dof count, so being at/over the ceiling means
///    the next refine necessarily exceeds it.
/// 4. **Stall** (only after the first solve) — [`is_stalled`] of the previous
///    vs current `relative_error` ⇒ [`BudgetReason::Stalled`]. Stall is the
///    early-stop rule, evaluated only when the budget would have allowed
///    another refine, so `Stalled` always means "stopped with budget
///    remaining".
///
/// The two caps are hard facts that no further refine is possible, so either
/// is reported whenever it binds, even on an iteration that also stalled.
/// Rationale: `docs/prds/v0_4/a-posteriori-error-estimation.md`, Resolved
/// decisions → Budget knobs amendment (task 7449).
///
/// The stall check is skipped on the first solve (`prev_global` is `None`),
/// since there is no prior iteration to compare against. `prev_global` is
/// updated to the current indicator only after a refinement actually runs.
pub fn run_adaptive_refinement<P: AdaptiveProblem>(
    problem: &mut P,
    budget: &RefinementBudget,
    theta: f64,
) -> Result<ConvergenceStatus, P::Error> {
    let mut iter: usize = 0;
    let mut prev_global: Option<f64> = None;

    loop {
        let est = problem.solve_and_estimate()?;
        assert!(
            est.relative_error.is_finite(),
            "AdaptiveEstimate::relative_error must be finite (see its doc); \
             got {} on solve {} — a non-finite value takes neither the target \
             nor the stall exit, so the loop would spend its whole iteration \
             budget refining against a meaningless number",
            est.relative_error,
            iter + 1,
        );

        // (1) Target — success outranks every budget reason.
        if est.relative_error <= budget.target_accuracy {
            return Ok(ConvergenceStatus::Converged {
                final_indicator: est.relative_error,
            });
        }
        // (2) Iteration cap (0 ⇒ one solve, no refinement).
        if iter >= budget.max_refinement_iterations {
            return Ok(ConvergenceStatus::NotConverged {
                reason: BudgetReason::MaxIterations,
            });
        }
        // (3) Dof ceiling — at/over the cap, any refine would exceed it.
        if est.n_dofs >= budget.max_dofs {
            return Ok(ConvergenceStatus::NotConverged {
                reason: BudgetReason::MaxDofs,
            });
        }
        // (4) Stall — only meaningful once there is a prior iteration.
        if let Some(prev) = prev_global
            && is_stalled(prev, est.relative_error)
        {
            return Ok(ConvergenceStatus::NotConverged {
                reason: BudgetReason::Stalled,
            });
        }

        let marked = mark_dorfler(&est.per_element, theta);
        problem.refine(&marked)?;
        prev_global = Some(est.relative_error);
        iter += 1;
    }
}

/// The adaptive loop's concrete refine step: halve the Dörfler-`marked`
/// elements (h → h/2) and remesh the volume via the kernel-gmsh size-field
/// refiner.
///
/// This is the live, non-test caller of [`refine_with_size_field`] (task A4 /
/// #2999) — the production `AdaptiveProblem::refine` wires through here, turning
/// a marked-element set + the current per-element characteristic sizes into a
/// freshly remeshed [`VolumeMesh`].
///
/// # Arguments
///
/// * `surface` — the closed surface boundary the volume was meshed from
///   (forwarded to the remesher for a full remesh from surface).
/// * `volume_mesh` — the current mesh; its element count and order drive the
///   size-hint length check and the projection inside the remesher.
/// * `marked` — the Dörfler-marked element indices (from [`mark_dorfler`]) to
///   refine; each has its target size halved.
/// * `current_sizes` — one current characteristic size per element of
///   `volume_mesh`, in element order; produce it with
///   [`tet_mean_edge_lengths`].
/// * `options` — forwarded to the kernel-gmsh mesher unchanged.
///
/// # Errors
///
/// Five malformed-input guards run **before** any gmsh work (and before
/// [`dorfler_size_hints`] indexes the sizes), so a bad call fails fast and
/// build-agnostically:
///
/// * [`RefineError::UnsupportedConnectivity`] when `volume_mesh`'s
///   connectivity is `Hex` or `Wedge` — this refinement pipeline is tet-only.
/// * [`RefineError::MalformedTetIndices`] when the tet index buffer length is
///   not a whole multiple of the per-element node count, so it describes no
///   whole number of elements.
/// * [`RefineError::InvalidTetIndex`] when an index addresses a vertex that
///   does not exist (`>= volume_mesh.vertices.len() / 3`).
///
///   Those three are the shared `tet_shape` chokepoint and run **first**,
///   ahead of both checks below: it is called before either the length or the
///   marked-index validation.
/// * [`RefineError::SizeHintsLengthMismatch`] when
///   `current_sizes.len() != element_count`.
/// * [`RefineError::MarkedIndexOutOfRange`] when any `marked` index is
///   `>= element_count`.
///
/// Otherwise propagates whatever [`refine_with_size_field`] returns
/// (non-positive/non-finite hint validation and Gmsh errors) — this function
/// reaches that body through the shared `refine_with_size_field_validated`
/// core, passing on the `TetShape` it gated above so the gate is not re-run.
///
/// [`refine_with_size_field`]: crate::volume_refine::refine_with_size_field
pub fn refine_marked_elements(
    surface: &Mesh,
    volume_mesh: &VolumeMesh,
    marked: &[usize],
    current_sizes: &[f64],
    options: &MeshingOptions,
) -> Result<VolumeMesh, RefineError> {
    // The mesh-shape gate: rejects a Hex/Wedge, non-multiple-of-stride or
    // out-of-range `volume_mesh` here, before any size-hint/marked-index
    // validation or gmsh call runs.
    //
    // This seam reads only `n_elements`; the `shape` as a whole is forwarded
    // to `refine_with_size_field_validated` below, whose stride and order it
    // carries. Forwarding it — rather than tail-calling the public
    // `refine_with_size_field`, which would re-run this gate — is what keeps
    // `tet_shape` to ONE O(n_indices) validation scan per refine, instead of
    // walking the whole tet index buffer twice for an identical result on
    // every adaptive iteration.
    let shape = tet_shape(volume_mesh)?;
    let n_elements = shape.n_elements();

    // Length guard BEFORE any gmsh work: one current size per element.
    if current_sizes.len() != n_elements {
        return Err(RefineError::SizeHintsLengthMismatch {
            got: current_sizes.len(),
            expected: n_elements,
        });
    }

    // Bounds-check the marked indices BEFORE indexing. `marked` is an
    // independent parameter (e.g. a stale set carried over from a previously
    // larger mesh could hold an out-of-range index), and dorfler_size_hints
    // indexes `current_sizes[idx]` unguarded — so an out-of-range mark would
    // otherwise panic. The length guard above only proves
    // `current_sizes.len() == n_elements`; it does NOT constrain `marked`.
    if let Some(&idx) = marked.iter().find(|&&idx| idx >= n_elements) {
        return Err(RefineError::MarkedIndexOutOfRange {
            index: idx,
            element_count: n_elements,
        });
    }

    // Canonical h/2 for marked elements; unmarked keep their current size.
    let size_hints = dorfler_size_hints(marked, current_sizes);
    refine_with_size_field_validated(surface, shape, &size_hints, options)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::*;

    // -----------------------------------------------------------------------
    // step-1: mark_dorfler — Dörfler bulk marking
    // -----------------------------------------------------------------------

    #[test]
    fn mark_dorfler_half_marks_largest_until_half_total() {
        // total = 10, threshold = 0.5 * 10 = 5.0.
        // Accumulate descending: 4 (<5), 4+3 = 7 (>=5) ⇒ mark {3, 2}.
        let marked = mark_dorfler(&[1.0, 2.0, 3.0, 4.0], 0.5);
        assert_eq!(marked, vec![2, 3], "θ=0.5 marks the two largest, sorted asc");
    }

    #[test]
    fn mark_dorfler_theta_one_marks_all() {
        // threshold = 10.0; must accumulate every element to reach it.
        let marked = mark_dorfler(&[1.0, 2.0, 3.0, 4.0], 1.0);
        assert_eq!(marked, vec![0, 1, 2, 3], "θ=1.0 marks all indices");
    }

    #[test]
    fn mark_dorfler_small_theta_marks_only_top() {
        // threshold = 0.3 * 10 = 3.0; the single largest (4.0) already clears it.
        let marked = mark_dorfler(&[1.0, 2.0, 3.0, 4.0], 0.3);
        assert_eq!(marked, vec![3], "θ=0.3 marks only the largest element");
    }

    #[test]
    fn mark_dorfler_tie_break_is_index_ascending() {
        // total = 5, threshold = 2.5. Two equal 2.0 leaders: desc-by-value then
        // index-asc visits index 0 then 1. 2.0 (<2.5), 2.0+2.0 = 4.0 (>=2.5).
        let marked = mark_dorfler(&[2.0, 2.0, 1.0], 0.5);
        assert_eq!(marked, vec![0, 1], "ties break by index ascending");
    }

    #[test]
    fn mark_dorfler_empty_slice_marks_nothing() {
        let marked = mark_dorfler(&[], 0.5);
        assert!(marked.is_empty(), "empty input ⇒ empty marked set");
    }

    #[test]
    fn mark_dorfler_all_zero_marks_nothing() {
        // total = 0; the empty set satisfies cumulative(0) >= θ*0 = 0 ⇒ no
        // wasted refinement on a zero-error field.
        let marked = mark_dorfler(&[0.0, 0.0, 0.0], 0.5);
        assert!(marked.is_empty(), "all-zero indicators ⇒ empty marked set");
    }

    // -----------------------------------------------------------------------
    // E2 (PRD docs/prds/compute-fea-hardening.md, §Sketch §4, INV-FEA-3):
    // mark_dorfler — fail-closed non-finite indicator exclusion + single WARN.
    //
    // Mirrors the fail-closed guard-test structure at
    // `crates/reify-kernel-gmsh/tests/through_thickness_tests.rs:382-466`,
    // adapted from "empty Vec + 1 warn" (whole-function early return) to
    // "non-finite index excluded from the marked set + finite sub-vector
    // still Dörfler-marks correctly + 1 warn" (per-element exclusion).
    // -----------------------------------------------------------------------

    /// Runs `f` under a WARN-counting subscriber targeting
    /// `reify_solver_elastic::adaptive` and returns `f`'s result alongside
    /// the number of WARN events it emitted.
    ///
    /// Shared by every `mark_dorfler` fail-closed guard test below so each
    /// one only states its call + assertions, rather than re-inlining the
    /// prime-cache / build-subscriber / with_default / load-counter
    /// boilerplate.
    fn run_under_warn_counter<F: FnOnce() -> Vec<usize>>(f: F) -> (Vec<usize>, usize) {
        // Prime the callsite cache so per-test with_default subscribers see
        // events even if a prior test thread hit the callsite with no
        // subscriber active.
        reify_test_support::prime_tracing_callsite_cache();

        let (subscriber, counters) = reify_test_support::CountingSubscriberBuilder::new()
            .count_level(tracing::Level::WARN)
            .target_prefix("reify_solver_elastic::adaptive")
            .build();
        let warn_arc = Arc::clone(&counters[&tracing::Level::WARN]);

        let result = tracing::subscriber::with_default(subscriber, f);
        let warn_count = warn_arc.load(Ordering::Acquire);
        (result, warn_count)
    }

    /// Shared scaffold for the three non-finite-indicator guard tests.
    ///
    /// Feeds `[bad, 1.0, 2.0, 3.0, 4.0]` (θ=0.5) through `mark_dorfler` under a
    /// WARN-counting subscriber and asserts:
    ///
    /// - (a) the returned marked set does not contain index 0 (the non-finite
    ///   element) — it is excluded outright, never left in with an undefined
    ///   sort position;
    /// - (b) the finite sub-vector `{1.0, 2.0, 3.0, 4.0}` (indices 1..4) still
    ///   Dörfler-marks exactly as `mark_dorfler_half_marks_largest_until_half_total`
    ///   does for `[1.0, 2.0, 3.0, 4.0]` (marks `{2, 3}`), index-shifted by the
    ///   prepended non-finite element ⇒ `{3, 4}`;
    /// - (c) exactly one WARN event is emitted at the
    ///   `reify_solver_elastic::adaptive` target.
    fn assert_non_finite_indicator_excluded_and_warns(bad: f64) {
        let (marked, warn_count) =
            run_under_warn_counter(|| mark_dorfler(&[bad, 1.0, 2.0, 3.0, 4.0], 0.5));

        // (a) The non-finite element must never enter the marked set. This
        // is technically subsumed by the exact-equality check (b) below
        // (if `marked == vec![3, 4]` then index 0 is provably absent), but
        // is kept as its own assertion so a regression that only breaks the
        // exclusion (rather than the finite ordering) gets a more specific
        // failure message.
        assert!(
            !marked.contains(&0),
            "non-finite indicator (bad={bad}) must be excluded from the marked \
             set, not left in with an undefined sort position; got {marked:?}"
        );

        // (b) The finite sub-vector {1,2,3,4} still Dörfler-marks its two
        // largest (index-shifted by the prepended non-finite element).
        assert_eq!(
            marked,
            vec![3, 4],
            "finite indicators must still mark correctly per the Dörfler \
             threshold with the non-finite indicator (bad={bad}) excluded"
        );

        // (c) Exactly one WARN event must be emitted at the named target.
        assert_eq!(
            warn_count, 1,
            "expected exactly 1 WARN event at reify_solver_elastic::adaptive \
             (bad={bad}); got {warn_count}"
        );
    }

    /// A NaN indicator must be excluded from the marked set — NaN poisons
    /// `total`/`threshold` via `sum()` (so `cumulative >= threshold` never
    /// trips and every element gets marked) and scrambles the `partial_cmp`
    /// sort order. The finite indicators must still mark correctly, and
    /// exactly one WARN must be emitted at the `reify_solver_elastic::adaptive`
    /// target.
    #[test]
    fn mark_dorfler_nan_indicator_excluded_and_warns() {
        assert_non_finite_indicator_excluded_and_warns(f64::NAN);
    }

    /// A +Inf indicator must be excluded from the marked set (Inf poisons
    /// `total`/`threshold` to Inf, so `cumulative >= threshold` never trips
    /// and every element — including the Inf one — would otherwise be
    /// marked).
    #[test]
    fn mark_dorfler_pos_infinity_indicator_excluded_and_warns() {
        assert_non_finite_indicator_excluded_and_warns(f64::INFINITY);
    }

    /// A -Inf indicator must be excluded from the marked set. -Inf takes a
    /// slightly different arithmetic path than +Inf (avoids any
    /// +Inf + -Inf = NaN interaction that could mask the failure mode), so it
    /// is tested separately to close the `!is_finite()` predicate's coverage.
    #[test]
    fn mark_dorfler_neg_infinity_indicator_excluded_and_warns() {
        assert_non_finite_indicator_excluded_and_warns(f64::NEG_INFINITY);
    }

    /// Multiple non-finite indicators in the same call must still emit
    /// exactly ONE WARN event — the guard is a single guarded statement per
    /// call, not one emission per non-finite element.
    #[test]
    fn mark_dorfler_multiple_non_finite_still_warns_once() {
        let (_marked, warn_count) =
            run_under_warn_counter(|| mark_dorfler(&[f64::NAN, f64::NAN, 1.0, 2.0], 0.5));

        assert_eq!(
            warn_count, 1,
            "two non-finite indicators in one call must still emit exactly 1 \
             WARN (fires once per call, not once per bad element); got {warn_count}"
        );
    }

    /// An all-non-finite slice must behave like an all-zero one, per the
    /// "Edge cases" contract documented on `mark_dorfler` above: every
    /// indicator is excluded, so `order` ends up empty ⇒ `total == 0` ⇒
    /// `threshold == 0`, and the already-empty marked set trivially
    /// satisfies `cumulative(0) >= 0`. This pins that composed path
    /// distinctly from the "some finite, some not" cases above — an
    /// all-non-finite input is the boundary between the exclusion logic and
    /// the marking loop, not just a bigger version of the mixed case (e.g. a
    /// naive implementation could special-case "at least one finite
    /// survivor" and mishandle zero survivors).
    #[test]
    fn mark_dorfler_all_non_finite_marks_nothing_and_warns_once() {
        let (marked, warn_count) = run_under_warn_counter(|| {
            mark_dorfler(&[f64::NAN, f64::INFINITY, f64::NEG_INFINITY], 0.5)
        });

        assert!(
            marked.is_empty(),
            "an all-non-finite slice must behave like an all-zero one — empty \
             marked set; got {marked:?}"
        );
        assert_eq!(
            warn_count, 1,
            "an all-non-finite slice must still emit exactly 1 WARN (fires \
             once per call, not once per non-finite element); got {warn_count}"
        );
    }

    /// Summation overflow must be treated as fail-closed too: every
    /// individual indicator can be finite while their sum still overflows to
    /// `±Inf` (e.g. two indicators near `f64::MAX`), which would otherwise
    /// poison `threshold` to `±Inf` and mark every element. `mark_dorfler`
    /// must instead warn exactly once and mark nothing.
    #[test]
    fn mark_dorfler_summation_overflow_marks_nothing_and_warns() {
        // Both indicators are individually finite (well under f64::MAX), but
        // their sum overflows to +Inf.
        let (marked, warn_count) = run_under_warn_counter(|| mark_dorfler(&[1e308, 1e308], 0.5));

        assert!(
            marked.is_empty(),
            "summation overflow must fail closed to an empty marked set; got {marked:?}"
        );
        assert_eq!(
            warn_count, 1,
            "summation overflow must emit exactly 1 WARN; got {warn_count}"
        );
    }

    // -----------------------------------------------------------------------
    // step-3: is_stalled — >10%-drop-required termination
    // -----------------------------------------------------------------------

    #[test]
    fn is_stalled_exactly_ten_percent_drop_is_stalled() {
        // A 10% drop is NOT more than 10%, so it is insufficient ⇒ stalled.
        assert!(is_stalled(1.0, 0.9), "exactly 10% drop counts as stalled");
    }

    #[test]
    fn is_stalled_eleven_percent_drop_continues() {
        // 11% > 10% ⇒ enough progress to keep refining.
        assert!(!is_stalled(1.0, 0.89), "11% drop is not stalled");
    }

    #[test]
    fn is_stalled_fifty_percent_drop_continues() {
        assert!(!is_stalled(1.0, 0.5), "50% drop is healthy progress");
    }

    #[test]
    fn is_stalled_no_drop_is_stalled() {
        assert!(is_stalled(1.0, 1.0), "no improvement ⇒ stalled");
    }

    #[test]
    fn is_stalled_indicator_grew_is_stalled() {
        assert!(is_stalled(1.0, 1.2), "indicator grew ⇒ stalled");
    }

    // -----------------------------------------------------------------------
    // step-5: dorfler_size_hints — canonical h/2 refinement
    // -----------------------------------------------------------------------

    #[test]
    fn dorfler_size_hints_halves_single_marked_element() {
        let hints = dorfler_size_hints(&[1], &[1.0, 1.0, 1.0]);
        assert_eq!(hints, vec![1.0, 0.5, 1.0], "only the marked element halves");
    }

    #[test]
    fn dorfler_size_hints_empty_marked_keeps_all_sizes() {
        let hints = dorfler_size_hints(&[], &[1.0, 1.0, 1.0]);
        assert_eq!(hints, vec![1.0, 1.0, 1.0], "no marks ⇒ sizes unchanged");
    }

    #[test]
    fn dorfler_size_hints_all_marked_halves_all() {
        let hints = dorfler_size_hints(&[0, 1, 2], &[1.0, 1.0, 1.0]);
        assert_eq!(hints, vec![0.5, 0.5, 0.5], "every element halves");
    }

    #[test]
    fn dorfler_size_hints_respects_nonuniform_current_sizes() {
        let hints = dorfler_size_hints(&[0], &[0.8, 0.4]);
        assert_eq!(hints, vec![0.4, 0.4], "marked 0.8 → 0.4; unmarked 0.4 kept");
    }

    // -----------------------------------------------------------------------
    // tet_mean_edge_lengths — the per-element size convention behind
    // `current_sizes`
    // -----------------------------------------------------------------------

    /// `tet_mean_edge_lengths` yields, per tet and in `conns` order, the mean of
    /// that tet's six edge lengths.
    #[test]
    fn tet_mean_edge_lengths_is_the_mean_of_each_tets_six_edges() {
        let close = |got: f64, want: f64, what: &str| {
            assert!(
                (got - want).abs() <= 1e-12,
                "{what}: got {got}, want {want}"
            );
        };

        // Regular tet of edge a: all six edges equal a, so their mean is a.
        // `(6V)^(1/3)` would report a * 2^(-1/6) ≈ 0.891a here.
        let a = 0.3_f64;
        let regular = [
            [0.0, 0.0, 0.0],
            [a, 0.0, 0.0],
            [a / 2.0, a * 3.0_f64.sqrt() / 2.0, 0.0],
            [
                a / 2.0,
                a * 3.0_f64.sqrt() / 6.0,
                a * (2.0_f64 / 3.0).sqrt(),
            ],
        ];
        let sizes = tet_mean_edge_lengths(&regular, &[[0, 1, 2, 3]]);
        assert_eq!(sizes.len(), 1, "one size per tet");
        close(sizes[0], a, "regular tet");

        // Right-corner reference tet: three unit legs, three sqrt(2) hypotenuses.
        // A fifth node below the shared face (0,1,2) gives a second tet with a
        // different mean edge, so the output order is observable.
        let nodes = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -2.0],
        ];
        let corner_mean = (1.0 + 2.0_f64.sqrt()) / 2.0;
        let sizes = tet_mean_edge_lengths(&nodes, &[[0, 1, 2, 3]]);
        close(sizes[0], corner_mean, "right-corner reference tet");

        // Edges of (0,1,2,4): 1, 1, 2, sqrt(2), sqrt(5), sqrt(5).
        let deep_mean = (4.0 + 2.0_f64.sqrt() + 2.0 * 5.0_f64.sqrt()) / 6.0;
        let conns = [[0, 1, 2, 4], [0, 1, 2, 3]];
        let sizes = tet_mean_edge_lengths(&nodes, &conns);
        assert_eq!(sizes.len(), 2, "one size per tet");
        close(sizes[0], deep_mean, "first conn (apex at z = -2)");
        close(sizes[1], corner_mean, "second conn (apex at z = +1)");

        // Edge lengths are homogeneous of degree 1 in the coordinates.
        let doubled: Vec<[f64; 3]> = nodes.iter().map(|p| p.map(|c| 2.0 * c)).collect();
        let doubled_sizes = tet_mean_edge_lengths(&doubled, &conns);
        for (e, (d, s)) in doubled_sizes.iter().zip(&sizes).enumerate() {
            close(
                *d,
                2.0 * s,
                &format!("tet {e} with every coordinate doubled"),
            );
        }
    }

    // -----------------------------------------------------------------------
    // step-7: ConvergenceStatus / BudgetReason data-model contract.
    //
    // These mirror the DSL enums in solver_elastic.ri exactly (variant names +
    // the `final_indicator` payload field) so the future eval Value::Enum
    // bridge is a mechanical 1:1 mapping. A rename here is a deliberate ABI
    // change, surfaced by these pins.
    // -----------------------------------------------------------------------

    #[test]
    fn convergence_status_converged_binds_final_indicator() {
        let status = ConvergenceStatus::Converged { final_indicator: 0.04 };
        match status {
            ConvergenceStatus::Converged { final_indicator } => {
                assert_eq!(final_indicator, 0.04, "Converged binds final_indicator");
            }
            ConvergenceStatus::NotConverged { .. } => panic!("expected Converged"),
        }
    }

    #[test]
    fn convergence_status_notconverged_carries_budget_reason() {
        let status = ConvergenceStatus::NotConverged {
            reason: BudgetReason::Stalled,
        };
        match status {
            ConvergenceStatus::NotConverged { reason } => {
                assert_eq!(reason, BudgetReason::Stalled, "NotConverged carries reason");
            }
            ConvergenceStatus::Converged { .. } => panic!("expected NotConverged"),
        }
    }

    #[test]
    fn budget_reason_has_all_four_variants() {
        // Construct each variant so a removed/renamed variant trips compilation.
        let variants = [
            BudgetReason::TargetMissed,
            BudgetReason::MaxIterations,
            BudgetReason::MaxDofs,
            BudgetReason::Stalled,
        ];
        // PartialEq + distinctness: a variant equals only itself.
        assert_eq!(variants[0], BudgetReason::TargetMissed);
        assert_ne!(variants[0], variants[1]);
    }

    #[test]
    fn convergence_status_clone_partialeq_round_trip() {
        // Pins the Converged variant + its `final_indicator` payload field and
        // that the type derives Clone + PartialEq (a removed derive won't compile).
        let a = ConvergenceStatus::Converged { final_indicator: 0.04 };
        let b = a.clone();
        assert_eq!(a, b);
    }

    // -----------------------------------------------------------------------
    // step-1: probe_target_accuracy — per-probe target_accuracy contract
    // (task 3000 / PRD a-posteriori-error-estimation.md Task decomposition #5,
    // part (a)).
    // -----------------------------------------------------------------------

    #[test]
    fn probe_target_accuracy_near_boundary_is_near_const() {
        assert_eq!(
            probe_target_accuracy(true),
            NEAR_BOUNDARY_TARGET_ACCURACY,
            "near-boundary probes use the near-boundary contract constant"
        );
        assert_eq!(probe_target_accuracy(true), 0.01, "near-boundary value is 0.01");
    }

    #[test]
    fn probe_target_accuracy_far_from_boundary_is_far_const() {
        assert_eq!(
            probe_target_accuracy(false),
            FAR_FROM_BOUNDARY_TARGET_ACCURACY,
            "far-from-boundary probes use the far-from-boundary contract constant"
        );
        assert_eq!(
            probe_target_accuracy(false),
            0.10,
            "far-from-boundary value is 0.10"
        );
    }

    #[test]
    fn probe_target_accuracy_consts_are_distinct_and_ordered() {
        assert_ne!(
            NEAR_BOUNDARY_TARGET_ACCURACY, FAR_FROM_BOUNDARY_TARGET_ACCURACY,
            "the two contract constants must be distinct"
        );
        // Both operands are `const`, so the comparison is compile-time
        // foldable; a runtime `assert!` on it trips
        // `clippy::assertions_on_constants`. A `const` block makes the check
        // (and the lint-satisfying intent) explicit: this pins the ordering
        // at compile time rather than at test-run time.
        const {
            assert!(
                NEAR_BOUNDARY_TARGET_ACCURACY < FAR_FROM_BOUNDARY_TARGET_ACCURACY,
                "near-boundary is a tighter (smaller) target than far-from-boundary"
            )
        };
    }

    // -----------------------------------------------------------------------
    // step-3: RefineTrigger / should_run_refinement — lazy-refinement timing
    // contract (task 3000 / PRD a-posteriori-error-estimation.md Task
    // decomposition #5, part (b)).
    // -----------------------------------------------------------------------

    #[test]
    fn should_run_refinement_fires_on_auto_resolve_accept() {
        assert!(should_run_refinement(RefineTrigger::AutoResolveAccept));
    }

    #[test]
    fn should_run_refinement_fires_on_explicit_request() {
        assert!(should_run_refinement(RefineTrigger::ExplicitRequest));
    }

    #[test]
    fn should_run_refinement_fires_on_user_pause() {
        assert!(should_run_refinement(RefineTrigger::UserPause));
    }

    #[test]
    fn should_run_refinement_never_fires_on_parameter_probe() {
        assert!(!should_run_refinement(RefineTrigger::ParameterProbe));
    }

    #[test]
    fn should_run_refinement_never_fires_on_parameter_slide() {
        assert!(!should_run_refinement(RefineTrigger::ParameterSlide));
    }

    #[test]
    fn refine_trigger_has_all_five_variants() {
        // Construct each variant so a removed/renamed variant trips compilation.
        let variants = [
            RefineTrigger::ParameterProbe,
            RefineTrigger::ParameterSlide,
            RefineTrigger::AutoResolveAccept,
            RefineTrigger::ExplicitRequest,
            RefineTrigger::UserPause,
        ];
        // PartialEq + distinctness: a variant equals only itself.
        assert_eq!(variants[0], RefineTrigger::ParameterProbe);
        assert_ne!(variants[0], variants[1]);
    }

    // -----------------------------------------------------------------------
    // step-9: the fallible, estimator-agnostic AdaptiveProblem seam (§5.5)
    // -----------------------------------------------------------------------

    /// Which seam of a [`ScriptedProblem`] failed, and on which call.
    ///
    /// ONE error type spanning both seams, with a payload that names the
    /// failing one. That is what lets these tests assert the two are
    /// DISTINGUISHABLE to a caller: before this step `solve_and_estimate`
    /// was infallible, so a QoI that became unresolvable on iteration 3 had
    /// no exit at all and could only panic or fabricate a value.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum SeamError {
        /// `solve_and_estimate` failed on this 1-based call.
        Estimate(usize),
        /// `refine` failed on this 1-based call.
        Refine(usize),
    }

    /// An [`AdaptiveProblem`] driven by a fixed script of per-call outcomes.
    ///
    /// Deliberately NOT `Infallible`: the whole point of this step is that a
    /// problem whose ESTIMATE can fail is now expressible, so the stub's
    /// `Error` has to be a type that can actually carry a failure.
    struct ScriptedProblem {
        /// One outcome per `solve_and_estimate` call, consumed in order.
        estimates: Vec<Result<AdaptiveEstimate, SeamError>>,
        solve_calls: usize,
        refine_calls: usize,
        /// 1-based `refine` call to fail on, if any.
        fail_refine_on_call: Option<usize>,
        /// Every marked set handed to `refine`, in order — the record the
        /// marking assertions read.
        marked_log: Vec<Vec<usize>>,
    }

    impl ScriptedProblem {
        fn new(estimates: Vec<Result<AdaptiveEstimate, SeamError>>) -> Self {
            Self {
                estimates,
                solve_calls: 0,
                refine_calls: 0,
                fail_refine_on_call: None,
                marked_log: Vec::new(),
            }
        }

        fn failing_refine_on(mut self, call: usize) -> Self {
            self.fail_refine_on_call = Some(call);
            self
        }
    }

    impl AdaptiveProblem for ScriptedProblem {
        type Error = SeamError;

        fn solve_and_estimate(&mut self) -> Result<AdaptiveEstimate, Self::Error> {
            self.solve_calls += 1;
            self.estimates
                .get(self.solve_calls - 1)
                .unwrap_or_else(|| {
                    panic!(
                        "script exhausted: the loop ran {} solves but only {} \
                         were scripted",
                        self.solve_calls,
                        self.estimates.len(),
                    )
                })
                .clone()
        }

        fn refine(&mut self, marked: &[usize]) -> Result<(), Self::Error> {
            self.refine_calls += 1;
            self.marked_log.push(marked.to_vec());
            if self.fail_refine_on_call == Some(self.refine_calls) {
                return Err(SeamError::Refine(self.refine_calls));
            }
            Ok(())
        }
    }

    /// An estimate with no QoI attached — the Z-Z path's shape.
    fn zz_estimate(relative_error: f64, per_element: Vec<f64>, n_dofs: usize) -> AdaptiveEstimate {
        AdaptiveEstimate {
            relative_error,
            per_element,
            n_dofs,
            qoi: None,
        }
    }

    /// A budget that stops nothing, so a test isolates the one rule it means
    /// to exercise.
    fn permissive_budget() -> RefinementBudget {
        RefinementBudget {
            target_accuracy: 1e-6,
            max_refinement_iterations: 10,
            max_dofs: 1_000_000,
        }
    }

    /// §5.5 — a failure in the ESTIMATE seam propagates out of the loop, and
    /// is distinguishable from a failure in the refine seam.
    ///
    /// This is the exit that did not exist before: `solve_and_estimate` was
    /// infallible, so an estimator that could fail part-way through a run —
    /// a coordinate-addressed QoI whose point falls outside the body on the
    /// mesh iteration 3 produces, say — had nowhere to report it. Its only
    /// options were to panic or to fabricate a number, and a fabricated
    /// error estimate is indistinguishable from convergence.
    ///
    /// The earlier iterations must still have run: this asserts the loop
    /// fails at the point of failure rather than pre-flighting, so a run that
    /// dies on iteration 3 has really done two refinements and the caller's
    /// mesh state is what the error message implies.
    ///
    /// The `relative_error` script drops by 5× per iteration, comfortably
    /// past `STALL_MIN_RELATIVE_DROP`, so the run reaches the scripted
    /// failure instead of stopping early as `Stalled`.
    ///
    /// # TDD red→green
    ///
    /// **RED** (step-9): `solve_and_estimate` returns a bare
    /// `AdaptiveEstimate`, and `AdaptiveEstimate` has no `relative_error` or
    /// `qoi` field, so this fails to COMPILE. **GREEN** (step-10).
    #[test]
    fn an_estimate_seam_failure_propagates_out_of_the_loop_distinguishably_from_a_refine_failure() {
        let budget = permissive_budget();

        let mut failing_estimate = ScriptedProblem::new(vec![
            Ok(zz_estimate(0.5, vec![3.0, 1.0], 100)),
            Ok(zz_estimate(0.1, vec![3.0, 1.0], 200)),
            Err(SeamError::Estimate(3)),
        ]);
        let estimate_err = run_adaptive_refinement(&mut failing_estimate, &budget, DORFLER_THETA);
        assert_eq!(
            estimate_err,
            Err(SeamError::Estimate(3)),
            "the estimate seam's error must surface verbatim, not as a status",
        );
        assert_eq!(
            (failing_estimate.solve_calls, failing_estimate.refine_calls),
            (3, 2),
            "the two earlier iterations must have run to completion before \
             the failing third solve",
        );

        let mut failing_refine = ScriptedProblem::new(vec![
            Ok(zz_estimate(0.5, vec![3.0, 1.0], 100)),
            Ok(zz_estimate(0.1, vec![3.0, 1.0], 200)),
            Ok(zz_estimate(0.02, vec![3.0, 1.0], 400)),
        ])
        .failing_refine_on(2);
        let refine_err = run_adaptive_refinement(&mut failing_refine, &budget, DORFLER_THETA);
        assert_eq!(refine_err, Err(SeamError::Refine(2)));

        assert_ne!(
            estimate_err, refine_err,
            "a caller must be able to tell WHICH seam failed; identical \
             errors from the two would make the estimate seam's new \
             fallibility unusable for diagnosis",
        );
    }

    /// `AdaptiveEstimate.qoi` is carried through the loop WITHOUT being read.
    ///
    /// β widens the seam to carry a QoI result; γ is what will consume it.
    /// Until then the loop's control flow must be provably independent of
    /// the new field, or the Z-Z path's landed behaviour could drift under a
    /// change that only meant to add a channel.
    ///
    /// Asserted behaviourally rather than by inspection: two runs whose
    /// scripts are IDENTICAL except for `qoi` must produce the same status
    /// and the same sequence of marked sets. A loop that branched on `qoi`
    /// anywhere — termination, marking, stall — would have to differ in one
    /// of those two observables.
    #[test]
    fn the_qoi_field_is_carried_through_the_loop_without_being_read() {
        let budget = permissive_budget();
        let script = |qoi: Option<QoiEstimate>| {
            vec![
                Ok(AdaptiveEstimate {
                    relative_error: 0.5,
                    per_element: vec![4.0, 3.0, 2.0, 1.0],
                    n_dofs: 100,
                    qoi: qoi.clone(),
                }),
                Ok(AdaptiveEstimate {
                    relative_error: 1e-9,
                    per_element: vec![1.0],
                    n_dofs: 200,
                    qoi,
                }),
            ]
        };

        let mut without = ScriptedProblem::new(script(None));
        let mut with = ScriptedProblem::new(script(Some(QoiEstimate {
            value: -3.25e-4,
            error_estimate: 7.5e-6,
            error_bound: 9.0e-6,
        })));

        let status_without = run_adaptive_refinement(&mut without, &budget, DORFLER_THETA);
        let status_with = run_adaptive_refinement(&mut with, &budget, DORFLER_THETA);

        assert_eq!(
            status_without, status_with,
            "attaching a QoI must not change the loop's outcome",
        );
        assert_eq!(
            without.marked_log, with.marked_log,
            "attaching a QoI must not change which elements get marked",
        );
        assert!(
            !without.marked_log.is_empty(),
            "the comparison must cover at least one refinement, or it is \
             vacuous",
        );
    }

    /// Marking still runs on `per_element`, unconditionally and unchanged.
    ///
    /// `per_element` is the ONE input `mark_dorfler` sees, and §5.2 makes it
    /// non-negative marking weights for both estimators (η_e for Z-Z, |η_K|
    /// for the dual-weighted one). This pins that the loop passes it through
    /// verbatim: a loop that pre-filtered, re-sorted or rescaled it would
    /// diverge from `mark_dorfler`'s own contract, which is separately
    /// tested.
    #[test]
    fn every_iteration_marks_on_per_element_exactly_as_mark_dorfler_would() {
        let per_element_by_iteration = [vec![4.0, 3.0, 2.0, 1.0], vec![9.0, 1.0, 1.0]];
        let mut p = ScriptedProblem::new(vec![
            Ok(zz_estimate(0.5, per_element_by_iteration[0].clone(), 100)),
            Ok(zz_estimate(0.1, per_element_by_iteration[1].clone(), 200)),
            Ok(zz_estimate(1e-9, vec![1.0], 400)),
        ]);

        let status = run_adaptive_refinement(&mut p, &permissive_budget(), DORFLER_THETA);
        assert!(status.is_ok(), "the script converges on its third solve");
        assert_eq!(
            p.marked_log.len(),
            per_element_by_iteration.len(),
            "one marking per refinement",
        );
        for (i, (logged, per_element)) in p
            .marked_log
            .iter()
            .zip(&per_element_by_iteration)
            .enumerate()
        {
            assert_eq!(
                *logged,
                mark_dorfler(per_element, DORFLER_THETA),
                "iteration {i}: the loop must mark exactly what mark_dorfler \
                 returns for that iteration's per_element",
            );
        }
    }

    /// A non-finite `relative_error` stops the loop AT ONCE, in every build
    /// profile.
    ///
    /// `AdaptiveEstimate::relative_error` documents finiteness as a contract;
    /// this pins that the contract is actually enforced. `NaN` is false under
    /// both `<=` and `is_stalled`'s `>=`, so without the check the loop takes
    /// neither exit and burns `max_refinement_iterations` full
    /// remesh-and-solve cycles — and it would do so only where the check is
    /// compiled out, which is release, which is where real solves run.
    ///
    /// The scripted budget allows ten iterations and the script supplies
    /// exactly ONE estimate, so a loop that merely limped past the bad value
    /// would panic on `ScriptedProblem`'s "script exhausted" arm instead —
    /// a different message, which is why the expected panic text is matched
    /// rather than left open.
    ///
    /// `#[cfg(debug_assertions)]` is deliberately ABSENT: the point of the
    /// amendment is that this holds in release too.
    #[test]
    #[should_panic(expected = "AdaptiveEstimate::relative_error must be finite")]
    fn a_non_finite_relative_error_aborts_the_loop_rather_than_burning_the_budget() {
        let mut p = ScriptedProblem::new(vec![Ok(zz_estimate(f64::NAN, vec![1.0], 100))]);
        let _ = run_adaptive_refinement(&mut p, &permissive_budget(), DORFLER_THETA);
    }
}
