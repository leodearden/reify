//! Closure guard for the Contract C length-dimension gate over every geometry
//! builtin (PRD `docs/prds/v0_6/units-length-gate-completion.md` task ι,
//! contracts C5 + C7, decisions D6 / D14, INV-SF-5 `placeholders-owned-and-loud`).
//!
//! Contract C's completeness claim used to be PROSE — a hand-maintained
//! enumeration in `reify_ir::arg_acceptance`'s module doc of which positions are
//! gated, which are deliberately not, and who owns the rest. D6 replaces that
//! enumeration with the machine check in this file: a behavioural probe over the
//! WHOLE builtin universe that asserts every numeric position it reaches is
//! EITHER rejected by Contract C when handed a bare number, OR carries a
//! justified allowlist entry or an owned residual row. A prose list cannot go
//! red; this can.
//!
//! # The universe, and why it is read at test time
//!
//! [`probe_universe`] returns `reify_compiler::GEOMETRY_FUNCTION_NAMES`
//! verbatim. The names are NOT restated here: a copied list is a second source
//! of truth that drifts silently the first time a builtin is added. The const is
//! reachable cross-crate through the crate-ROOT re-export in
//! `reify-compiler/src/lib.rs` (`pub use units::{… GEOMETRY_FUNCTION_NAMES …}`,
//! widened from `pub(crate)` by task 5055 γ for exactly this purpose). `mod
//! units` itself is PRIVATE, so the `reify_compiler::units::…` spelling used in
//! the PRD text does not resolve — `reify_compiler::GEOMETRY_FUNCTION_NAMES`
//! does.
//!
//! # The vacuity lesson C5 encodes
//!
//! The probe universe and the assertion target are INDEPENDENT. The universe
//! comes from the COMPILER's builtin-name registry; what is asserted is the
//! EVAL-side gate behaviour observed through
//! `reify_eval::geometry_op_characterization_probe::compile_geometry_op_probe`.
//! Neither list is derived from the other, so a builtin cannot hide from this
//! guard by being absent from the thing the guard checks.
//!
//! Contrast `arg_slot_keys_are_registered_builtin_names`
//! (`reify-compiler/src/builtin_signatures.rs:2208`), which draws its universe
//! from the very list it asserts over and therefore cannot fail for an entry
//! that is missing from both. That shape is the vacuity C5 was written against.
//!
//! # Methodology
//!
//! Three banners segment the body, and they are also the order in which the
//! machinery is introduced:
//!
//! * **Step-1 — the universe.** [`probe_universe`] plus the arity bound, and the
//!   seeded floor test that keeps the sweep from silently collapsing.
//! * **Step-2 — the registry and the classifier.** `Position`, `Justification`,
//!   `Expectation`, `AllowEntry`, `Residual`, `Registry`, `Violation` and the
//!   pure `classify_all`, exercised by SEEDED in-memory self-tests that prove
//!   the classifier FIRES, that an entry suppresses EXACTLY its own position,
//!   that a gate is judged at the DIMENSION it fired at, and that a stubbed-out
//!   gate is caught. These tests build their observations by hand; they compile
//!   no source and touch no filesystem.
//! * **Step-3 — the real tree.** The sweep over the shipped universe and the
//!   shipped registry, plus its anti-vacuity companions (shrink the allowlist by
//!   one entry; stub one observed gate; shrink the ANGLE census) which prove the
//!   green result in between them is load-bearing.
//!
//! # Extension points — what a row's `Expectation` means
//!
//! `Registry` is a PARAMETER of [`classify_all`], never a global, and the
//! classifier reads each [`AllowEntry`]'s [`Expectation`]. A position with NO
//! row is expected to be gated at [`CONTRACT_C_DIMENSION`], LENGTH, so the
//! length gates PRD 1 ships need none. `Expectation::GatedAt(d)` declares a gate
//! at any other dimension: the ANGLE positions of
//! `docs/prds/v0_6/angle-units-surface-convergence.md` (PRD 3, task ν) landed as
//! `ANGLE_ALLOWLIST`. `Expectation::Dimensionless(reading)` is decision D14's
//! licence for a bare number, and the only row that is one.
//!
//! Every angle gate raises the same `DimensionedArgRejected` code as a length
//! gate, so the code cannot tell them apart. The sweep instead records the
//! dimension of the filler its rejection-free baseline holds at each position,
//! which is the dimension that position's gate accepts (on the footing ACCEPTED
//! LIMITATIONS states), and the classifier compares that with the row. An angle
//! slot wrongly gated with `length_spec()` therefore fires, and so does a new
//! angle gate no row registers.
//!
//! A SECOND universe joins as a second `probe_universe`-shaped source, DERIVED
//! from every reify-stdlib `eval_builtin` match arm (PRD 5,
//! `docs/prds/v0_6/dimension-checked-readers.md` decision 10): `plane_*` /
//! `axis_*`, the construction-datum constructors and `prb_*` are examples of
//! its members, not its bound.
//!
//! # C7 drift-guard registrations — answered here, not deferred
//!
//! **`tests/infra/harness-layout-baseline.manifest`: nothing owed, because this
//! file is not standalone.** A NEW top-level `crates/reify-eval/tests/*.rs`
//! binary is a C1 layout violation, not a baseline candidate: the manifest is a
//! shrinking ratchet, so `scripts/check-harness-baseline-registration.sh` routes
//! a new test into the consolidated harness for its subsystem instead. This
//! guard therefore lives at `tests/harness_geometry/units_length_closure_guard.rs`,
//! declared from `harness_geometry.rs` with the mandatory `#[path]`, alongside
//! the Contract C length-units siblings (`geometry_length_args_units_e2e`,
//! `primitive_profile_length_units_e2e`, `modify_sweep_length_units_e2e`,
//! `transform_translation_length_units_e2e`) it generalizes. Consequences to
//! know: its tests are named `units_length_closure_guard::<test>` in the
//! `reify-eval::harness_geometry` binary, not bare in a binary of their own, and
//! the whole `harness_geometry` compile unit measures ~12.8 kLOC against
//! `test_harness_kloc_cap.sh`'s `CAP_LINES=20000` — well under the 90% advisory
//! warn line, so no `_KLOC_WARN_KNOWN` row is owed either.
//!
//! **`.config/nextest.toml`: no override, deliberately.** That file is read by
//! `cargo nextest`, so the runner that decides the question is nextest, which
//! gives each test its own process: every sweeping test pays the sweep itself.
//! The sweep is IR-build-only and never constructs a kernel, so the module stays
//! far inside `[profile.default]`'s `120s x 10` = 1200s ceiling.
//! `harness_geometry` carries no override block today, and adding one would be
//! dead config AND would owe a paired row in `GATE_RESIDENT_FILTERS`
//! (`tests/infra/test_nextest_slow_priority.sh`), whose Assertion K reds on an
//! override classifying as neither heavy nor gate-resident. A block that does
//! not exist cannot red.
//!
//! **`tests/infra/run-all-classification.manifest`: nothing owed.** No
//! `tests/infra/test_*.sh` is added — this is a Rust integration test, reached
//! by `cargo test -p reify-eval` (the `test-instrumentation` self-dev-dep
//! activates the probe seam, so no `--features` flag is needed).
//!
//! **`tests/infra/test_no_new_wallclock_upper_bounds.sh`: nothing owed.** This
//! file asserts no elapsed-time bound at all, which is what C7 prefers and what
//! `version_id_discipline_gate.rs` set the precedent for. The counts it DOES
//! bound — observations, rejections, ANGLE gates, universe size — are FLOORS on
//! evidence, not deadlines, so they cannot flake with machine load.
//!
//! # ACCEPTED LIMITATIONS — read these before trusting a green run
//!
//! **This guard is IR-BUILD ONLY.** It compiles `.ri` source to
//! `CompiledGeometryOp`s and drives them through the eval-side op compiler. No
//! geometry kernel is ever constructed, so behaviour BELOW that boundary — what
//! OCCT, Manifold or OpenVDB do with an accepted value — is out of its reach
//! entirely, and a green run says nothing about it.
//!
//! **A position this guard cannot REACH is recorded, never silently passed.**
//! The probe synthesizes calls from scalar literals. A builtin whose arguments
//! are geometry operands, lists or grids has positions no scalar literal can
//! occupy; an arity whose baseline cannot be made rejection-free has no clean
//! reading at all. Every such case becomes a [`Residual`] row with a live task
//! cite — which is what makes the gap visible to the PTODO detector, and
//! therefore loud when its owner closes. A `ProbeOutcome::NotReached` position
//! raises no violation; that is the one place this guard is deliberately silent,
//! and it is bounded by the residual rows that name the builtins it covers.
//!
//! **A rejection is credited to the planted position by INFERENCE wherever the
//! baseline still fails.** The sweep plants a bare number at one position of a
//! rejection-free baseline and reads any dimension rejection that follows as that
//! position's own. Against a CLEAN baseline (no diagnostic, the op compiles) every
//! position has been read, so that is exact. A scalar ladder cannot make a
//! selector, a datum or a count valid, so some baselines still op-fail; the
//! positions behind the failure read `OpCompileFailed` and need an owner, but a
//! plant that repairs the failure can surface a rejection belonging to a slot it
//! hid, and a plant that merely preempts the failure looks the same from the
//! diagnostics' code and count. Telling them apart takes a slot the diagnostics do
//! not carry, so it is not checked: a row expecting another dimension than the
//! filler's still reds such a position, but a row-less one credited as a length
//! gate would not.

// -- Step-1: the universe --

/// Every geometry builtin this guard sweeps, read from the compiler's registry.
///
/// Returning the const itself (rather than a copy) is the point: there is no
/// second list here to fall out of step with the first.
fn probe_universe() -> &'static [&'static str] {
    reify_compiler::GEOMETRY_FUNCTION_NAMES
}

/// Inclusive upper bound on the arity swept for each builtin.
///
/// Matches the sibling bound in `reify-compiler/src/builtin_signatures.rs:1308`,
/// which guards the arity sweeps of the arg-slot table. That one lives INSIDE
/// `mod tests` and so is test-private and not importable across the crate
/// boundary; this const is therefore a deliberate restatement, not an oversight.
/// Both leave headroom above the largest arity any builtin arm guards on today
/// (4, `draft`, `revolve` and `orient_euler`). Raise them together.
const MAX_PROBED_ARITY: usize = 14;

/// The headroom claim above, enforced rather than asserted in prose: an
/// arity-guarded builtin arm cannot hide from the sweep by sitting just above
/// the bound.
const _: () = assert!(MAX_PROBED_ARITY > 4);

/// (e) The probe universe is READ from the compiler-side registry, never
/// restated here, and is asserted against a FLOOR rather than an equality.
///
/// An equality would turn every new geometry builtin into a failure of this
/// guard instead of a new position for it to sweep — the opposite of what a
/// closure guard is for. The floor still catches the failure mode that matters:
/// a universe that has silently collapsed to a handful of names, or to none,
/// would make every downstream assertion vacuous.
#[test]
fn probe_universe_is_the_compiler_registry_and_clears_the_floor() {
    let universe = probe_universe();

    assert!(
        !universe.is_empty(),
        "the probe universe is empty — every assertion in this file would be vacuous"
    );
    assert!(
        universe.len() >= 60,
        "probe universe shrank to {} names; the floor is 60 and the count measured \
         when this guard was written was 65. A DROP below the floor means geometry \
         builtins disappeared from `reify_compiler::GEOMETRY_FUNCTION_NAMES` and this \
         guard has stopped sweeping them. ADDING builtins must never break this guard, \
         which is why the assertion is a floor and not an equality.",
        universe.len()
    );
    assert_eq!(
        universe,
        reify_compiler::GEOMETRY_FUNCTION_NAMES,
        "the universe must be the compiler's registry itself, read at test time — \
         a literal list copied into this file would drift silently"
    );
}

// -- Step-2: the registry and the classifier --

/// One numeric argument position of one builtin at one arity.
///
/// This tuple is the ONLY suppression key in this file. Nothing is waved
/// through by builtin name alone, because a builtin's gated and un-gated slots
/// routinely sit next to each other: a gated length beside a dimensionless
/// count, ratio or datum.
///
/// `arity` is part of the key because Contract C's gated spans are
/// arity-dependent: `nurbs` gates `2 .. 2 + 3·n_points`, a range computed from
/// an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    builtin: &'static str,
    /// Count of NUMERIC arguments supplied after any geometry target operand.
    arity: usize,
    /// 0-based index into those numeric arguments.
    index: usize,
}

/// Why a dimensionless position is legitimately dimensionless — decision D14's
/// CLOSED taxonomy.
///
/// Closed on purpose. A free-text rationale would let the next un-gated position
/// be waved through with improvised prose; a variant list forces a new reading
/// to be argued once, here, where every existing entry is visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Justification {
    /// A component of a DIRECTION vector. Normalised by the consumer, so the
    /// vector's scale is meaningless and a bare component is correct `.ri`.
    UnitVectorComponent,
    /// A cardinality — how many instances, points or spans.
    Count,
    /// A rational blending weight.
    Weight,
    /// A knot: a parameter-space coordinate, not a coordinate in metres.
    Knot,
    /// A polynomial degree.
    Degree,
    /// A dimensionless scale factor.
    Factor,
    /// An index or handle selecting an entity — a face, an edge, a step, a
    /// datum, a transform — rather than measuring a quantity.
    Index,
    /// A mode or flag selecting BEHAVIOUR: it neither measures a quantity nor
    /// names an entity.
    ///
    /// The ONE reading this guard's sweep added to D14's original seven, and it
    /// was added because a measured position fit none of them — `isosurface`'s
    /// boolean `adaptive`. (`extrude_infinite`'s retired `direction` side
    /// selector was its second case until direction-typing ι-b made the sense
    /// the builtin's name.) Recorded here rather than bent into `Index` so the
    /// extension is visible: a variant is the unit in which a new reading gets
    /// argued.
    ModeFlag,
}

impl std::fmt::Display for Justification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reading = match self {
            Justification::UnitVectorComponent => "a unit-vector component",
            Justification::Count => "a count",
            Justification::Weight => "a blending weight",
            Justification::Knot => "a parameter-space knot",
            Justification::Degree => "a polynomial degree",
            Justification::Factor => "a dimensionless factor",
            Justification::Index => "an entity selector",
            Justification::ModeFlag => "a behaviour mode flag",
        };
        f.write_str(reading)
    }
}

/// What the registry expects to find at a position it has a row for.
///
/// The two shapes are different KINDS of row, not two values of one field: only
/// a `Dimensionless` row carries a D14 reading and only it licenses a bare
/// number, while a `GatedAt` row asserts that the gate fires and at which
/// dimension. Making them one enum leaves an ANGLE row with a D14 reading, or a
/// dimensionless row without one, unrepresentable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expectation {
    /// A bare number is correct here, for the given D14 reason.
    Dimensionless(Justification),
    /// The Contract C gate fires here and accepts this dimension.
    GatedAt(reify_core::DimensionVector),
}

impl Expectation {
    /// The dimension the gate at this position must accept if it fires.
    fn dimension(self) -> reify_core::DimensionVector {
        match self {
            Expectation::Dimensionless(_) => reify_core::DimensionVector::DIMENSIONLESS,
            Expectation::GatedAt(dimension) => dimension,
        }
    }
}

/// The dimension a gated position accepts when no registry row says otherwise.
///
/// Contract C is PRD 1's LENGTH gate, so the length gates it ships need no row;
/// any other dimension is a row's business.
const CONTRACT_C_DIMENSION: reify_core::DimensionVector = reify_core::DimensionVector::LENGTH;

/// One position the registry has a row for, and what it expects there.
#[derive(Clone, Copy, Debug)]
struct AllowEntry {
    position: Position,
    expected: Expectation,
}

impl std::fmt::Display for AllowEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Position {
            builtin,
            arity,
            index,
        } = self.position;
        write!(f, "{builtin}/{arity}[{index}] ")?;
        match self.expected {
            Expectation::Dimensionless(reading) => {
                write!(f, "expects DIMENSIONLESS because it is {reading}")
            }
            Expectation::GatedAt(dimension) => write!(f, "is gated at {dimension}"),
        }
    }
}

/// What is wrong with one observed position.
///
/// A structured reason rather than a message string: the renderer below is the
/// single place that turns it into prose, so no consumer has to parse one back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViolationReason {
    /// The op compiled and the bare value was taken — the gate is absent.
    BareValueAccepted,
    /// The op did not compile, but no Contract C rejection was raised, so
    /// whatever stopped it was NOT the dimension gate.
    FailedWithoutDimensionRejection,
    /// The gate fired, but at a different dimension than the registry expects
    /// for the position.
    GateDimensionMismatch {
        expected: reify_core::DimensionVector,
        observed: reify_core::DimensionVector,
    },
}

impl std::fmt::Display for ViolationReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ViolationReason::BareValueAccepted => f.write_str("a bare number was ACCEPTED"),
            ViolationReason::FailedWithoutDimensionRejection => {
                f.write_str("op compile failed WITHOUT a Contract C rejection")
            }
            ViolationReason::GateDimensionMismatch { expected, observed } => {
                write!(f, "gated at {observed} but the registry expects {expected}")
            }
        }
    }
}

/// One un-gated, unjustified position.
#[derive(Clone, Copy, Debug)]
struct Violation {
    position: Position,
    reason: ViolationReason,
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}/{}[{}]: {}",
            self.position.builtin, self.position.arity, self.position.index, self.reason
        )
    }
}

/// What driving one position through the eval-side op compiler produced.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ProbeOutcome {
    /// A `DiagnosticCode::DimensionedArgRejected` diagnostic was raised — the
    /// Contract C gate fired. This is the only outcome that needs no entry.
    ContractCRejected,
    /// The op compiled and kept the bare value.
    Accepted,
    /// The op did NOT compile, but no dimension rejection was raised — so
    /// whatever stopped it was something other than the gate.
    ///
    /// Deliberately DISTINCT from [`ProbeOutcome::ContractCRejected`]. Folding
    /// the two together is the exact false-green this guard exists to prevent:
    /// an op that fails for an unrelated reason would be read as a gate firing,
    /// and a position whose gate had been deleted would stay green for as long
    /// as anything else about the call was broken.
    OpCompileFailed(String),
    /// The position was not consumed — no op compiled for this call, or the
    /// value never reached the op's argument list. Raises no violation; the
    /// residual rows are what bound this silence.
    NotReached,
}

/// Read the probe's result and diagnostics into an outcome.
///
/// A Contract C rejection is identified by
/// `reify_core::DiagnosticCode::DimensionedArgRejected` — the code task 5743
/// attached to every `ArgSpec`-backed rejection in `geometry_ops`, asserted some
/// twenty times across `crates/reify-eval/src/geometry_ops/tests.rs`. The code
/// is the structured contract; matching on message text instead would be the
/// ad-hoc parser this codebase bans, and would break the moment the shared
/// `ArgRejection::message` template is reworded.
fn outcome_from_probe(
    result: &Result<reify_ir::GeometryOp, String>,
    diagnostics: &[reify_core::Diagnostic],
    position: &Position,
) -> ProbeOutcome {
    let rejected = diagnostics
        .iter()
        .any(|d| d.code == Some(reify_core::DiagnosticCode::DimensionedArgRejected));
    if rejected {
        return ProbeOutcome::ContractCRejected;
    }
    match result {
        Ok(_) => ProbeOutcome::Accepted,
        Err(message) => ProbeOutcome::OpCompileFailed(format!(
            "{}/{}[{}]: {message}",
            position.builtin, position.arity, position.index
        )),
    }
}

/// One position, and what the probe saw at it.
#[derive(Clone, Debug)]
struct Observation {
    position: Position,
    outcome: ProbeOutcome,
    /// The dimension of the filler the rejection-free baseline held at this
    /// position. Where the gate fired, it is the dimension that gate accepts:
    /// the baseline raises no rejection, so the filler it holds is one the gate
    /// takes. That reading is exact against a CLEAN baseline and an inference
    /// against one that still fails (ACCEPTED LIMITATIONS in the module doc).
    baseline_dimension: reify_core::DimensionVector,
}

impl std::fmt::Display for Observation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Position {
            builtin,
            arity,
            index,
        } = self.position;
        write!(
            f,
            "{builtin}/{arity}[{index}]: {:?} with a {} baseline",
            self.outcome, self.baseline_dimension
        )
    }
}

/// The allowlist, keyed by [`Position`].
///
/// A VALUE passed to [`classify_all`], never a global. That is what makes both
/// the seeded self-tests below and the shrink-the-shipped-allowlist anti-vacuity
/// test expressible without mutating shipped state.
#[derive(Clone, Debug, Default)]
struct Registry {
    allowed: std::collections::BTreeMap<Position, AllowEntry>,
    residuals: Vec<Residual>,
}

impl Registry {
    fn from_allow(entries: impl IntoIterator<Item = AllowEntry>) -> Self {
        Registry::from_parts(entries, [])
    }

    /// Panics if two entries claim one position: the map would otherwise keep
    /// the later row and silently hide the earlier one.
    fn from_parts(
        entries: impl IntoIterator<Item = AllowEntry>,
        residuals: impl IntoIterator<Item = Residual>,
    ) -> Self {
        let mut allowed = std::collections::BTreeMap::new();
        for entry in entries {
            if let Some(earlier) = allowed.insert(entry.position, entry) {
                panic!("two allowlist rows for one position: `{earlier}` and `{entry}`");
            }
        }
        Registry {
            allowed,
            residuals: residuals.into_iter().collect(),
        }
    }

    fn allow(&self, position: &Position) -> Option<&AllowEntry> {
        self.allowed.get(position)
    }

    /// Whether some residual row OWNS `position`.
    ///
    /// Matching is on the structured [`ResidualSubject`] alone — a row's `note`
    /// is never searched, so a position cannot become "covered" by being named
    /// in someone else's prose.
    fn residual(&self, position: &Position) -> Option<&Residual> {
        self.residuals.iter().find(|r| match r.subject {
            ResidualSubject::Position(p) => p == *position,
            ResidualSubject::Builtin(name) => name == position.builtin,
            ResidualSubject::OutOfUniverse(_) => false,
        })
    }

    /// Whether `position` may be observed NOT rejecting a bare number without a
    /// violation: a `Dimensionless` row licenses it, and so does a residual that
    /// owns the position. A `GatedAt` row does not — it asserts a gate.
    fn covers(&self, position: &Position) -> bool {
        let licensed = matches!(
            self.allow(position).map(|entry| entry.expected),
            Some(Expectation::Dimensionless(_))
        );
        licensed || self.residual(position).is_some()
    }

    /// The dimension the gate at `position` must accept if it fires.
    fn expected_gate(&self, position: &Position) -> reify_core::DimensionVector {
        self.allow(position)
            .map_or(CONTRACT_C_DIMENSION, |entry| entry.expected.dimension())
    }
}

/// Every observation that `registry` does not account for, in observation
/// order.
///
/// Pure: no I/O, no globals, no interior mutation. Both inputs are borrowed
/// values, which is what lets the anti-vacuity tests re-run it against a
/// deliberately weakened registry or a deliberately stubbed observation.
fn classify_all(observations: &[Observation], registry: &Registry) -> Vec<Violation> {
    observations
        .iter()
        .filter_map(|obs| {
            violation_reason(obs, registry).map(|reason| Violation {
                position: obs.position,
                reason,
            })
        })
        .collect()
}

fn violation_reason(obs: &Observation, registry: &Registry) -> Option<ViolationReason> {
    match obs.outcome {
        ProbeOutcome::NotReached => None,
        ProbeOutcome::ContractCRejected => gate_mismatch(obs, registry),
        ProbeOutcome::Accepted => {
            (!registry.covers(&obs.position)).then_some(ViolationReason::BareValueAccepted)
        }
        ProbeOutcome::OpCompileFailed(_) => (!registry.covers(&obs.position))
            .then_some(ViolationReason::FailedWithoutDimensionRejection),
    }
}

/// The gate fired: it is settled only if it fired at the dimension `registry`
/// expects there, or a residual owns the position.
fn gate_mismatch(obs: &Observation, registry: &Registry) -> Option<ViolationReason> {
    let expected = registry.expected_gate(&obs.position);
    let mismatched =
        obs.baseline_dimension != expected && registry.residual(&obs.position).is_none();
    mismatched.then_some(ViolationReason::GateDimensionMismatch {
        expected,
        observed: obs.baseline_dimension,
    })
}

#[cfg(test)]
mod seeded_classifier {
    use super::*;

    const SEED: Position = Position {
        builtin: "half_space",
        arity: 6,
        index: 3,
    };

    fn accepted_at(position: Position) -> Observation {
        Observation {
            position,
            outcome: ProbeOutcome::Accepted,
            baseline_dimension: reify_core::DimensionVector::LENGTH,
        }
    }

    fn allow(position: Position) -> AllowEntry {
        AllowEntry {
            position,
            expected: Expectation::Dimensionless(Justification::UnitVectorComponent),
        }
    }

    /// (a) With an EMPTY registry an accepted position produces exactly one
    /// violation, and that violation names the builtin, the arity and the index.
    ///
    /// This is the guard FIRING. Every green result the Step-3 tests report is
    /// only meaningful because this path exists.
    #[test]
    fn an_accepted_position_with_an_empty_registry_yields_one_named_violation() {
        let violations = classify_all(&[accepted_at(SEED)], &Registry::default());

        assert_eq!(violations.len(), 1, "expected exactly one violation");
        let rendered = violations[0].to_string();
        assert!(
            rendered.contains("half_space/6[3]"),
            "violation must name builtin, arity and index; got {rendered:?}"
        );
    }

    /// (b) An entry for EXACTLY the observed position suppresses it, and
    /// removing that entry restores the violation.
    ///
    /// The shrink-by-one shape at seed scale: suppression is not a one-way
    /// switch that could be stuck on.
    #[test]
    fn an_entry_suppresses_its_position_and_removing_it_restores_the_violation() {
        let observations = [accepted_at(SEED)];

        let with = Registry::from_allow([allow(SEED)]);
        assert!(
            classify_all(&observations, &with).is_empty(),
            "an entry for the observed position must suppress it"
        );

        let without = Registry::default();
        assert_eq!(
            classify_all(&observations, &without).len(),
            1,
            "removing the only entry must restore the violation"
        );
    }

    /// (c) An entry for a NEIGHBOURING index of the SAME builtin does not
    /// suppress.
    ///
    /// Pins that suppression is keyed by the whole `(builtin, arity, index)`
    /// tuple. A name-keyed allowlist would wave through a builtin's gated
    /// positions along with its bare neighbour.
    #[test]
    fn an_entry_for_a_neighbouring_index_does_not_suppress() {
        let neighbour = Position {
            index: SEED.index + 1,
            ..SEED
        };
        let registry = Registry::from_allow([allow(neighbour)]);

        let violations = classify_all(&[accepted_at(SEED)], &registry);

        assert_eq!(
            violations.len(),
            1,
            "an entry for {neighbour:?} must not suppress {SEED:?}"
        );
        assert_eq!(violations[0].position, SEED);
    }

    /// (d) Two allowlist rows for ONE position are refused, not silently
    /// collapsed to whichever came last.
    ///
    /// Two tables now feed the one map — the D14 rows and the gated-at rows — so
    /// a position listed in both would otherwise keep only the later row and hide
    /// the earlier one.
    #[test]
    #[should_panic(expected = "half_space/6[3]")]
    fn duplicate_allow_positions_are_refused() {
        let _ = Registry::from_allow([
            AllowEntry {
                position: SEED,
                expected: Expectation::Dimensionless(Justification::UnitVectorComponent),
            },
            AllowEntry {
                position: SEED,
                expected: Expectation::GatedAt(reify_core::DimensionVector::ANGLE),
            },
        ]);
    }
}

/// Gate dimensions: the classifier reads WHICH dimension a gate fired at, not
/// merely THAT it fired.
///
/// Every angle gate raises the same `DimensionedArgRejected` code as the length
/// gates, so without this an angle slot wrongly gated with `length_spec()` would
/// stay green. These tests hand-build observations and registries for the pure
/// [`classify_all`]; they compile no source and touch no filesystem.
#[cfg(test)]
mod seeded_gate_dimension {
    use super::*;

    const ANGLE: reify_core::DimensionVector = reify_core::DimensionVector::ANGLE;
    const LENGTH: reify_core::DimensionVector = reify_core::DimensionVector::LENGTH;

    /// `rotate`'s angle — measured gated at ANGLE on this tree.
    const SEED: Position = Position {
        builtin: "rotate",
        arity: 2,
        index: 1,
    };

    fn observed(
        outcome: ProbeOutcome,
        baseline_dimension: reify_core::DimensionVector,
    ) -> Observation {
        Observation {
            position: SEED,
            outcome,
            baseline_dimension,
        }
    }

    fn registry_with(expected: Expectation) -> Registry {
        Registry::from_allow([AllowEntry {
            position: SEED,
            expected,
        }])
    }

    fn the_only_violation(observation: Observation, registry: &Registry) -> Violation {
        let violations = classify_all(&[observation], registry);
        assert_eq!(
            violations.len(),
            1,
            "expected exactly one violation; got {violations:?}"
        );
        violations[0]
    }

    /// (a) A shrunken angle allowlist makes the classifier fire.
    ///
    /// The observation is the gate firing at ANGLE. With its `GatedAt(ANGLE)` row
    /// the position is settled; with the row removed it defaults to Contract C's
    /// dimension and the angle gate reads as a mismatch naming the position.
    #[test]
    fn a_shrunken_angle_allowlist_makes_the_classifier_fire() {
        let gate_at_angle = observed(ProbeOutcome::ContractCRejected, ANGLE);

        assert!(
            classify_all(
                std::slice::from_ref(&gate_at_angle),
                &registry_with(Expectation::GatedAt(ANGLE))
            )
            .is_empty(),
            "an ANGLE gate with its ANGLE row must be settled"
        );

        let violation = the_only_violation(gate_at_angle, &Registry::default());
        assert_eq!(violation.position, SEED);
        assert_eq!(
            violation.reason,
            ViolationReason::GateDimensionMismatch {
                expected: CONTRACT_C_DIMENSION,
                observed: ANGLE,
            }
        );
        let rendered = violation.to_string();
        assert!(
            rendered.contains("rotate/2[1]"),
            "violation must name builtin, arity and index; got {rendered:?}"
        );
    }

    /// (b) An ANGLE row is no license for a bare number.
    ///
    /// With the row PRESENT, an accepted value is still a missing gate, and an op
    /// that failed for an unrelated reason (draft's face or plane error, say) is
    /// still not the angle gate firing.
    #[test]
    fn an_angle_row_does_not_license_a_bare_number() {
        let registry = registry_with(Expectation::GatedAt(ANGLE));

        let accepted = the_only_violation(observed(ProbeOutcome::Accepted, ANGLE), &registry);
        assert_eq!(accepted.reason, ViolationReason::BareValueAccepted);

        let unrelated = ProbeOutcome::OpCompileFailed("the face selector did not resolve".into());
        let failed = the_only_violation(observed(unrelated, ANGLE), &registry);
        assert_eq!(
            failed.reason,
            ViolationReason::FailedWithoutDimensionRejection
        );
    }

    /// (c) An ANGLE row on a position gated at LENGTH fires: the regression an
    /// angle slot wrongly gated with `length_spec()` would be.
    #[test]
    fn an_angle_row_on_a_length_gated_position_fires() {
        let violation = the_only_violation(
            observed(ProbeOutcome::ContractCRejected, LENGTH),
            &registry_with(Expectation::GatedAt(ANGLE)),
        );
        assert_eq!(
            violation.reason,
            ViolationReason::GateDimensionMismatch {
                expected: ANGLE,
                observed: LENGTH,
            }
        );
    }

    /// (d) The length gates PRD 1 ships keep needing no row.
    #[test]
    fn a_length_gated_position_needs_no_row() {
        let violations = classify_all(
            &[observed(ProbeOutcome::ContractCRejected, LENGTH)],
            &Registry::default(),
        );
        assert!(
            violations.is_empty(),
            "a position gated at LENGTH must need no registry row; got {violations:?}"
        );
    }

    /// (e) A NEW builtin that ships a correctly gated but unregistered angle slot
    /// fires until its census row is added.
    #[test]
    fn a_non_length_gate_with_no_row_fires() {
        let unregistered = Position {
            builtin: "a_future_builtin",
            arity: 2,
            index: 1,
        };
        let violation = the_only_violation(
            Observation {
                position: unregistered,
                outcome: ProbeOutcome::ContractCRejected,
                baseline_dimension: ANGLE,
            },
            &Registry::default(),
        );
        assert_eq!(violation.position, unregistered);
        assert_eq!(
            violation.reason,
            ViolationReason::GateDimensionMismatch {
                expected: CONTRACT_C_DIMENSION,
                observed: ANGLE,
            }
        );
    }

    /// (f) A `Dimensionless` row on a position observed GATED is stale and fires.
    ///
    /// The row licenses a bare number, which a position that rejects one no
    /// longer takes; it expects DIMENSIONLESS and the gate says otherwise.
    #[test]
    fn a_dimensionless_row_on_a_gated_position_fires() {
        let violation = the_only_violation(
            observed(ProbeOutcome::ContractCRejected, LENGTH),
            &registry_with(Expectation::Dimensionless(
                Justification::UnitVectorComponent,
            )),
        );
        assert_eq!(
            violation.reason,
            ViolationReason::GateDimensionMismatch {
                expected: reify_core::DimensionVector::DIMENSIONLESS,
                observed: LENGTH,
            }
        );
    }

    /// (g) A residual that owns a position waives every outcome there, a gate
    /// firing at an unexpected dimension included.
    #[test]
    fn a_residual_owned_position_is_never_a_violation() {
        let owned = Registry::from_parts(
            [],
            [Residual {
                subject: ResidualSubject::Position(SEED),
                cite: TaskCite(7714),
                note: "seeded",
            }],
        );
        for outcome in [
            ProbeOutcome::ContractCRejected,
            ProbeOutcome::Accepted,
            ProbeOutcome::OpCompileFailed("seeded failure".into()),
            ProbeOutcome::NotReached,
        ] {
            let violations = classify_all(&[observed(outcome.clone(), ANGLE)], &owned);
            assert!(
                violations.is_empty(),
                "a residual owns {SEED:?}, so {outcome:?} must raise nothing; got {violations:?}"
            );
        }
    }
}

// -- Step-2b: residual cites --

/// A reference to a Taskmaster task, in the ONE spelling the PTODO detector
/// accepts.
///
/// The canonical form (`docs/prds/reify-audit-ptodo-detector.md` §8) is `#NNNN`.
/// Holding the number and rendering it is what makes the banned spellings —
/// `task ε`, `task-5`, `task 4553` — UNREPRESENTABLE here rather than merely
/// rejected at runtime: there is no way to construct a `TaskCite` that renders
/// as any of them.
///
/// Liveness is the half this guard cannot check: a test cannot query
/// Taskmaster. It is delegated deliberately. Each shipped [`Residual`] also
/// carries a marker comment on its entry in the canonical PTODO form, meeting
/// the rule in `reify_test_support::ptodo_cite_marker`, so the
/// PTODO detector — which DOES resolve task state — performs the liveness
/// check, and a residual whose
/// owner closes orphans its cite and reds the fingerprint ratchet in
/// `tests/infra/test_reify_audit_ptodo.sh`. That is INV-SF-5
/// (`placeholders-owned-and-loud`) working, not a defect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct TaskCite(u32);

impl std::fmt::Display for TaskCite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// What a residual is ABOUT, distinguished structurally rather than by prose.
///
/// The three shapes are genuinely different kinds of gap and a reader must not
/// have to infer which one a note means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResidualSubject {
    /// One numeric position the sweep reaches but cannot read cleanly.
    Position(Position),
    /// A builtin of the universe for which the probe synthesizes no compiling
    /// call at any arity, so none of its positions are swept.
    Builtin(&'static str),
    /// A length-semantic site OUTSIDE this guard's universe entirely. Recorded
    /// so nobody reads a green sweep as covering it.
    OutOfUniverse(&'static str),
}

/// A gap that is OWNED rather than justified.
///
/// An [`AllowEntry`] says "this position is dimensionless and here is why". A
/// `Residual` says "this is not settled, and here is who settles it".
#[derive(Clone, Copy, Debug)]
struct Residual {
    subject: ResidualSubject,
    cite: TaskCite,
    note: &'static str,
}

impl std::fmt::Display for Residual {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let subject = match self.subject {
            ResidualSubject::Position(p) => format!("{}/{}[{}]", p.builtin, p.arity, p.index),
            ResidualSubject::Builtin(name) => format!("{name} (whole builtin)"),
            ResidualSubject::OutOfUniverse(what) => format!("{what} (outside the universe)"),
        };
        write!(f, "{subject} — {} [{}]", self.note, self.cite)
    }
}

/// This file, read from disk, so the shipped residual cites can be cross-checked
/// against the owner-cite marker comments that make them visible to the PTODO
/// detector.
///
/// Located from the run-time package dir rather than from the process's
/// working directory, mirroring `version_id_discipline_gate.rs`.
fn this_file() -> String {
    let path = reify_test_support::test_package::manifest_dir()
        .join("tests/harness_geometry/units_length_closure_guard.rs");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

// -- Step-2c: the shipped residual rows --

/// Builtins of the universe for which the probe synthesizes no compiling call at
/// any arity or target template, so NONE of their positions are swept.
///
/// Measured, not assumed: each of these yields no `CompiledGeometryOp` from
/// `<name>(<scalar literals>)` under any of the three target templates. Their
/// arguments are geometry operands, not quantities — the booleans take two
/// solids, `sweep`/`sweep_guided` a profile and a path — or they desugar into a
/// shape the probe's last-op attribution cannot read.
// TODO(#7714): deepen the probe's argument synthesis (geometry operands, Int
// counts, coordinate lists, grids) so these builtins are swept rather than
// recorded, then delete the rows they own here.
const UNSWEPT_BUILTINS: &[(&str, TaskCite)] = &[
    ("union", TaskCite(7714)),
    ("intersection", TaskCite(7714)),
    ("difference", TaskCite(7714)),
    ("union_all", TaskCite(7714)),
    ("intersection_all", TaskCite(7714)),
    ("sweep", TaskCite(7714)),
    ("sweep_guided", TaskCite(7714)),
    ("zone_annulus", TaskCite(7714)),
    ("zone_profile", TaskCite(7714)),
    ("rounded_box", TaskCite(7714)),
    ("rounded_rect", TaskCite(7714)),
];

/// Contiguous position spans the sweep REACHES but cannot read cleanly, each
/// with the reason and its owner.
///
/// `(builtin, arity, index range, cite, note)`.
// TODO(#7714): deepen the probe's argument synthesis (Int counts, coordinate
// lists, grid and Axis operands) so these positions are read rather than
// recorded, then delete the rows they own here.
const RESIDUAL_SPANS: &[(&str, usize, std::ops::Range<usize>, TaskCite, &str)] = &[
    (
        "nurbs",
        10,
        0..10,
        TaskCite(7714),
        "the gated pole span is `2 .. 2 + 3·n_points`, computed FROM an \
         argument, so a valid call needs a small-integer n_points plus exactly \
         3·n_points pole coordinates",
    ),
    (
        "nurbs_surface",
        6,
        0..1,
        TaskCite(7714),
        "`control_points` is a GRID gated through the decoded-value route (task \
         5745); a scalar literal cannot occupy it",
    ),
    (
        "revolve",
        3,
        0..1,
        TaskCite(7714),
        "`origin` is a Point3 gated through `accept_length_point3` under the \
         ox/oy/oz names; a scalar literal cannot occupy a decoded Point",
    ),
    (
        "revolve_full",
        2,
        0..1,
        TaskCite(7714),
        "`origin` is a Point3 gated through `accept_length_point3` under the \
         ox/oy/oz names; a scalar literal cannot occupy a decoded Point",
    ),
    (
        "mirror",
        2,
        0..1,
        TaskCite(7714),
        "origin — a Point3 origin no scalar filler produces; still gated at build \
         by accept_length_point3",
    ),
    (
        "arc",
        5,
        0..1,
        TaskCite(7714),
        "center — a Point3 centre no scalar filler produces; still gated at build \
         by accept_length_point3",
    ),
    (
        "half_space",
        2,
        0..1,
        TaskCite(7714),
        "origin — a Point3 origin no scalar filler produces; still gated at build \
         by accept_length_point3",
    ),
    (
        "rotate_around",
        3,
        0..1,
        TaskCite(7714),
        "pivot — a Point3 pivot no scalar filler produces; still gated at build by \
         accept_length_point3",
    ),
];

/// Length-semantic sites OUTSIDE this guard's universe, recorded so a green
/// sweep is never read as covering them.
// TODO(#5810): PRD 5's second universe of reify-stdlib `eval_builtin` names,
// the construction-datum constructors among them.
// TODO(#8001): the topology selectors' dimensioned arguments, read by the
// kernel-free selector builder rather than the op compiler.
const OUT_OF_UNIVERSE: &[(&str, TaskCite, &str)] = &[
    (
        "reify-stdlib eval_builtin names: plane_*/axis_*/point3, prb_*, joints, \
         trajectory, FEA",
        TaskCite(5810),
        "no compiler signature and no `.ri` declaration, so they are absent from \
         GEOMETRY_FUNCTION_NAMES; PRD 5 adds them as a SECOND universe",
    ),
    (
        "the rest of reify_compiler's DATUM_CONSTRUCTOR_NAMES (its plane_*/axis_* \
         are the row above): midplane / axis_through / plane_through / \
         offset(arity 2) / frame_at / bbox / bbox_size / bbox_center",
        TaskCite(5810),
        "absent from GEOMETRY_FUNCTION_NAMES; why, and how PRD 5's second \
         universe covers them instead: dimension-checked-readers.md, Leg E's \
         2026-10-11 amendment and row B11",
    ),
    (
        "the directional topology selectors' ANGLE `tol` (faces_by_normal, \
         edges_parallel_to, faces_perpendicular_to, edges_perpendicular_to) and \
         edges_at_height's LENGTH z/tol",
        TaskCite(8001),
        "members of GEOMETRY_TOPOLOGY_SELECTOR_NAMES, not of this universe, read \
         by the kernel-free selector builder that `compile_geometry_op` never \
         calls; gated today at eval and compile, but no closure guard sees them",
    ),
];

/// Every position the sweep reaches that is dimensionless BY DESIGN, with the
/// D14 reading that licenses it.
///
/// `(builtin, arity, index range, justification, the slots the range covers)`.
/// Authored from a measured sweep, never guessed: each row is a position the
/// probe observed accepting a bare number on a tree where its neighbours were
/// rejected for it.
const ALLOWLIST: &[(&str, usize, std::ops::Range<usize>, Justification, &str)] = &[
    // DIRECTIONS. The origin-vs-direction split, drawn the same way everywhere:
    // the ORIGIN triple of an axis or plane is gated, its DIRECTION triple is
    // not, because a unit vector legitimately has bare components and gating it
    // would reject correct `.ri`. This is the D3 adversary finding (BINDING).
    (
        "arc",
        5,
        4..5,
        Justification::Index,
        "normal — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "half_space",
        2,
        1..2,
        Justification::Index,
        "normal — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "linear_pattern",
        3,
        0..1,
        Justification::Index,
        "direction — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "linear_pattern_2d",
        6,
        0..1,
        Justification::Index,
        "direction1 — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "linear_pattern_2d",
        6,
        3..4,
        Justification::Index,
        "direction2 — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    // COUNTS.
    (
        "circular_pattern",
        3,
        1..2,
        Justification::Count,
        "count — how many instances",
    ),
    (
        "linear_pattern",
        3,
        1..2,
        Justification::Count,
        "count — how many instances",
    ),
    (
        "linear_pattern_2d",
        6,
        1..2,
        Justification::Count,
        "count1 — how many instances along direction1",
    ),
    (
        "linear_pattern_2d",
        6,
        4..5,
        Justification::Count,
        "count2 — how many instances along direction2",
    ),
    // ENTITY SELECTORS. These slots carry a handle, a selector list or a datum
    // VALUE; they name something rather than measure it.
    (
        "affine_apply",
        1,
        0..1,
        Justification::Index,
        "map — an AffineMap value",
    ),
    (
        "apply_transform",
        1,
        0..1,
        Justification::Index,
        "transform — a Transform value",
    ),
    (
        "arbitrary_pattern",
        1,
        0..1,
        Justification::Index,
        "transform_list — the LIST form's per-element transforms",
    ),
    (
        "chamfer",
        2,
        0..1,
        Justification::Index,
        "edges — an edge selector",
    ),
    (
        "chamfer_asymmetric",
        3,
        0..1,
        Justification::Index,
        "edges — an edge selector",
    ),
    (
        "circular_pattern",
        3,
        0..1,
        Justification::Index,
        "axis — an Axis datum",
    ),
    (
        "draft",
        2,
        1..2,
        Justification::Index,
        "plane — the neutral Plane datum",
    ),
    (
        "draft",
        3,
        0..1,
        Justification::Index,
        "faces — a face selector",
    ),
    (
        "draft",
        3,
        2..3,
        Justification::Index,
        "plane — the neutral Plane datum",
    ),
    (
        "fillet",
        2,
        0..1,
        Justification::Index,
        "edges — an edge selector",
    ),
    (
        "loft",
        1,
        0..1,
        Justification::Index,
        "profile_1 — a profile step handle",
    ),
    (
        "loft_guided",
        2,
        0..2,
        Justification::Index,
        "profile_1 and guide — step handles",
    ),
    (
        "mirror",
        1,
        0..1,
        Justification::Index,
        "plane — a Plane datum, the value form beside the point-direction one",
    ),
    (
        "mirror",
        2,
        1..2,
        Justification::Index,
        "normal — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "offset_curve",
        2,
        1..2,
        Justification::Index,
        "the third argument — a reference Surface handle or a Direction \
         (dir(x, y, z)), never a bare number; decode_direction rejects a \
         scalar filler",
    ),
    (
        "extrude_infinite",
        1,
        0..1,
        Justification::Index,
        "direction — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "extrude_infinite_symmetric",
        1,
        0..1,
        Justification::Index,
        "direction — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "revolve",
        2,
        0..1,
        Justification::Index,
        "axis — an Axis datum, the short form of the origin-and-direction call",
    ),
    (
        "revolve",
        3,
        1..2,
        Justification::Index,
        "direction — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "revolve_full",
        2,
        1..2,
        Justification::Index,
        "direction — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "rotate",
        1,
        0..1,
        Justification::Index,
        "orientation — an Orientation value, the form beside the axis-angle \
         one",
    ),
    (
        "rotate",
        2,
        0..1,
        Justification::Index,
        "axis — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "rotate_around",
        3,
        1..2,
        Justification::Index,
        "axis — a Direction (dir(x, y, z)), never a bare number; \
         decode_direction rejects a scalar filler",
    ),
    (
        "shell",
        2,
        1..2,
        Justification::Index,
        "face_0 — a face selector",
    ),
    (
        "shell_open",
        2,
        1..2,
        Justification::Index,
        "open_faces — a face selector",
    ),
    // THE REMAINING D14 READINGS.
    (
        "scale",
        1,
        0..1,
        Justification::Factor,
        "factor — a dimensionless scale factor",
    ),
    (
        "nurbs_surface",
        6,
        1..2,
        Justification::Weight,
        "weights — rational blending weights",
    ),
    (
        "nurbs_surface",
        6,
        2..4,
        Justification::Knot,
        "u_knots/v_knots — parameter-space values, not coordinates in metres",
    ),
    (
        "nurbs_surface",
        6,
        4..6,
        Justification::Degree,
        "u_degree/v_degree — polynomial degrees",
    ),
    (
        "isosurface",
        3,
        2..3,
        Justification::ModeFlag,
        "adaptive — the boolean that picks adaptive meshing (default false)",
    ),
];

/// Every position the sweep reaches that is gated at ANGLE — the producer angle
/// census of PRD 3 (`docs/prds/v0_6/angle-units-surface-convergence.md`, task ν).
///
/// `(builtin, arity, index range, the slots the range covers)`. Unlike an
/// [`ALLOWLIST`] row this is a gate, not a licence: each position must be
/// observed REJECTING a bare number with an ANGLE baseline, which is what tells
/// an angle gate from a length one. `circular_pattern`'s angle is reachable
/// beside a rejected `axis` filler because its reader reads every argument
/// before combining them (direction-typing ι-c).
const ANGLE_ALLOWLIST: &[(&str, usize, std::ops::Range<usize>, &str)] = &[
    ("arc", 5, 2..4, "start_angle/end_angle"),
    ("circular_pattern", 3, 2..3, "angle"),
    ("draft", 2, 0..1, "angle, the 3-arg form"),
    ("draft", 3, 1..2, "angle, the 4-arg form"),
    ("revolve", 2, 1..2, "angle, the Axis form"),
    ("revolve", 3, 2..3, "angle, the origin-and-direction form"),
    ("rotate", 2, 1..2, "angle"),
    ("rotate_around", 3, 2..3, "angle"),
];

/// One entry per index of `indices`, all expecting `expected`.
fn allow_entries(
    builtin: &'static str,
    arity: usize,
    indices: std::ops::Range<usize>,
    expected: Expectation,
) -> impl Iterator<Item = AllowEntry> {
    indices.map(move |index| AllowEntry {
        position: Position {
            builtin,
            arity,
            index,
        },
        expected,
    })
}

fn shipped_allowlist() -> Vec<AllowEntry> {
    let dimensionless =
        ALLOWLIST
            .iter()
            .flat_map(|(builtin, arity, indices, justification, _slots)| {
                let expected = Expectation::Dimensionless(*justification);
                allow_entries(builtin, *arity, indices.clone(), expected)
            });
    let angle = ANGLE_ALLOWLIST
        .iter()
        .flat_map(|(builtin, arity, indices, _slots)| {
            let expected = Expectation::GatedAt(reify_core::DimensionVector::ANGLE);
            allow_entries(builtin, *arity, indices.clone(), expected)
        });
    dimensionless.chain(angle).collect()
}

fn shipped_residuals() -> Vec<Residual> {
    let unswept = UNSWEPT_BUILTINS.iter().map(|&(builtin, cite)| Residual {
        subject: ResidualSubject::Builtin(builtin),
        cite,
        note: "no compiling call is synthesizable from scalar literals",
    });
    let spans = RESIDUAL_SPANS
        .iter()
        .flat_map(|(builtin, arity, indices, cite, note)| {
            indices.clone().map(move |index| Residual {
                subject: ResidualSubject::Position(Position {
                    builtin,
                    arity: *arity,
                    index,
                }),
                cite: *cite,
                note,
            })
        });
    let outside = OUT_OF_UNIVERSE
        .iter()
        .map(|&(subject, cite, note)| Residual {
            subject: ResidualSubject::OutOfUniverse(subject),
            cite,
            note,
        });
    unswept.chain(spans).chain(outside).collect()
}

/// The registry this guard ships: the justified allowlist plus the owned
/// residuals.
fn shipped_registry() -> Registry {
    Registry::from_parts(shipped_allowlist(), shipped_residuals())
}

#[cfg(test)]
mod seeded_cites {
    use super::*;
    use reify_test_support::ptodo_cite_marker::has_liveness_marker;

    /// (i) A cite renders in the canonical PTODO form, and nothing else is
    /// representable.
    #[test]
    fn a_cite_renders_as_hash_followed_by_digits_only() {
        assert_eq!(TaskCite(6089).to_string(), "#6089");

        for cite in [TaskCite(1), TaskCite(8001), TaskCite(7714)] {
            let rendered = cite.to_string();
            let mut chars = rendered.chars();
            assert_eq!(chars.next(), Some('#'), "{rendered:?} must start with '#'");
            assert!(
                chars.clone().count() > 0 && chars.all(|c| c.is_ascii_digit()),
                "{rendered:?} must be '#' followed by digits only — the Greek-letter, \
                 hyphenated and prose spellings the PTODO grammar rejects are \
                 unrepresentable by construction, not filtered at runtime"
            );
        }
    }

    /// (ii) A cite that appears only in a residual's free-text `note` registers
    /// nothing.
    ///
    /// Coverage comes from a structured [`ResidualSubject`], never from prose.
    /// Without this, a residual could be "created" by mentioning a position in
    /// someone else's note.
    #[test]
    fn a_position_named_only_in_free_text_is_not_covered() {
        let position = Position {
            builtin: "nurbs",
            arity: 10,
            index: 0,
        };
        let decoy = Residual {
            subject: ResidualSubject::OutOfUniverse("a different site entirely"),
            cite: TaskCite(7714),
            note: "prose mentioning nurbs arity 10 index 0 and #7714",
        };
        let registry = Registry::from_parts([], [decoy]);

        assert!(
            !registry.covers(&position),
            "a position named only in another row's note must not be covered"
        );
        assert_eq!(
            classify_all(
                &[Observation {
                    position,
                    outcome: ProbeOutcome::Accepted,
                    baseline_dimension: reify_core::DimensionVector::LENGTH,
                }],
                &registry
            )
            .len(),
            1
        );
    }

    /// (iii) Every shipped residual's cite is ALSO written as a sole-cite PTODO
    /// marker comment in this file (rule: `reify_test_support::ptodo_cite_marker`),
    /// so the PTODO detector performs the liveness check this test cannot.
    ///
    /// This is a cite-liveness mechanism, not a docstring-wording pin: it checks
    /// that a structured identifier is visible to another gate.
    #[test]
    fn every_shipped_residual_cite_has_a_todo_comment_in_this_file() {
        let residuals = shipped_registry().residuals;
        assert!(
            !residuals.is_empty(),
            "the shipped residual list is empty — this check would be vacuous"
        );

        for residual in &residuals {
            assert!(
                !residual.note.trim().is_empty(),
                "residual {residual} states no reason — a row with a cite but no \
                 stated gap is a placeholder with nothing in it"
            );
        }

        let source = this_file();
        let mut cites: Vec<TaskCite> = residuals.iter().map(|r| r.cite).collect();
        cites.sort_unstable();
        cites.dedup();

        for cite in cites {
            assert!(
                has_liveness_marker(&source, &cite.to_string()),
                "residual cite {cite} has no PTODO liveness marker in this file \
                 (rule: reify_test_support::ptodo_cite_marker). Without it \
                 nothing checks that the owning task is still live."
            );
        }
    }
}

// -- Step-3: the real tree --

/// The geometry operand a call needs before its numeric arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetTemplate {
    /// No operand — the builtin constructs geometry from numbers alone.
    None,
    /// A solid operand, for the modify / transform / pattern families.
    Solid,
    /// A planar profile operand, for the sweep family.
    Profile,
}

impl TargetTemplate {
    /// The table the sweep iterates, most-specific first.
    ///
    /// Every builtin is offered every template and keeps the ones that compile.
    /// Deliberately NOT a per-name map: a hand-written `name -> template` table
    /// would need maintaining alongside the compiler's signatures, and deriving
    /// one from the name's spelling would be exactly the ad-hoc string sniffing
    /// this codebase bans.
    const ALL: [TargetTemplate; 3] = [
        TargetTemplate::Solid,
        TargetTemplate::Profile,
        TargetTemplate::None,
    ];

    /// The operand's source text, including its trailing separator.
    fn prefix(self) -> &'static str {
        match self {
            TargetTemplate::None => "",
            TargetTemplate::Solid => "box(1mm, 1mm, 1mm), ",
            TargetTemplate::Profile => "circle(1mm), ",
        }
    }

    /// Geometry ops the operand itself contributes ahead of the call under test.
    fn contributed_ops(self) -> usize {
        match self {
            TargetTemplate::None => 0,
            TargetTemplate::Solid | TargetTemplate::Profile => 1,
        }
    }
}

/// A value tried at a position NOT under test, and the dimension it carries.
///
/// The dimension is data recorded when the filler is chosen, so what a gated
/// position accepts is read from the baseline rather than parsed out of source
/// text.
#[derive(Clone, Copy, Debug)]
struct Filler {
    source: &'static str,
    dimension: reify_core::DimensionVector,
}

/// Values tried at the positions NOT under test, while a rejection-free baseline
/// is sought.
///
/// A baseline must raise ZERO dimension rejections before any position can be
/// read, so a call whose other arguments are themselves being rejected cannot be
/// mistaken for evidence about the one position under test. The ladder spans the
/// dimensions and shapes those other positions expect: a length, an angle, small
/// integers for counts and degrees, and a fraction. Its ORDER matters: the first
/// entry is the default start, and ties between equally good candidates go to
/// the earlier one.
const BASELINE_FILLERS: [Filler; 6] = [
    Filler {
        source: "1mm",
        dimension: reify_core::DimensionVector::LENGTH,
    },
    Filler {
        source: "1deg",
        dimension: reify_core::DimensionVector::ANGLE,
    },
    Filler {
        source: "2",
        dimension: reify_core::DimensionVector::DIMENSIONLESS,
    },
    Filler {
        source: "0.5",
        dimension: reify_core::DimensionVector::DIMENSIONLESS,
    },
    Filler {
        source: "3",
        dimension: reify_core::DimensionVector::DIMENSIONLESS,
    },
    Filler {
        source: "1",
        dimension: reify_core::DimensionVector::DIMENSIONLESS,
    },
];

fn filler_sources(fillers: &[Filler]) -> Vec<String> {
    fillers.iter().map(|f| f.source.to_string()).collect()
}

/// The bare, dimensionless value planted at the position under test.
///
/// Distinct per index so the value can be traced back to its position
/// structurally — by looking for it among the compiled op's literal arguments —
/// rather than by reading it out of a diagnostic's prose.
fn bare_sentinel(index: usize) -> String {
    format!("{}", 1000 + index)
}

/// `structure def S { let x = <name>(<operand>, <args>) }`.
fn probe_source(name: &str, template: TargetTemplate, args: &[String]) -> String {
    format!(
        "structure def S {{ let x = {}({}{}) }}",
        name,
        template.prefix(),
        args.join(", ")
    )
}

/// The geometry op the call under test compiled to, or `None` if it compiled to
/// no op of its own.
///
/// The call under test is the OUTERMOST one, so its op is the LAST emitted —
/// the operand's own ops come first. Requiring strictly more ops than the
/// template contributes is what keeps the operand's `box`/`circle` from being
/// mistaken for the call under test.
fn compile_call(
    source: &str,
    template: TargetTemplate,
) -> Option<reify_compiler::CompiledGeometryOp> {
    let compiled = reify_test_support::compile_source(source);
    let mut ops: Vec<reify_compiler::CompiledGeometryOp> = compiled
        .templates
        .iter()
        .flat_map(|t| t.realizations.iter())
        .flat_map(|r| r.operations.iter().cloned())
        .collect();
    (ops.len() > template.contributed_ops())
        .then(|| ops.pop())
        .flatten()
}

/// An op's named argument slots.
///
/// Exhaustive with no `_` arm: a new `CompiledGeometryOp` variant is a compile
/// error here until it is classified, rather than silently sweeping none of its
/// positions.
fn op_args(op: &reify_compiler::CompiledGeometryOp) -> &[(String, reify_ir::CompiledExpr)] {
    use reify_compiler::CompiledGeometryOp as Op;
    match op {
        Op::Primitive { args, .. }
        | Op::Modify { args, .. }
        | Op::Transform { args, .. }
        | Op::Pattern { args, .. }
        | Op::Sweep { args, .. }
        | Op::Curve { args, .. }
        | Op::Profile { args, .. }
        | Op::Surface { args, .. }
        | Op::Isosurface { args, .. } => args,
        // Two geometry operands and no numeric slot at all.
        Op::Boolean { .. } => &[],
    }
}

/// Whether `value` survived into one of the op's top-level literal arguments.
/// A curated edge or face selection slot holds its argument inside the
/// compiler's `ResolveSelector` coercion node, which evaluates a non-selector
/// to itself, so the literal there counts as top-level too.
fn op_carries_literal(op: &reify_compiler::CompiledGeometryOp, value: f64) -> bool {
    op_args(op).iter().any(|(_, expr)| {
        let expr = match &expr.kind {
            reify_ir::CompiledExprKind::ResolveSelector { selector } => selector.as_ref(),
            _ => expr,
        };
        matches!(&expr.kind, reify_ir::CompiledExprKind::Literal(v)
            if v.as_f64().is_some_and(|f| (f - value).abs() < 1e-9))
    })
}

/// One driven call: the op, and what the eval-side op compiler made of it.
struct Probed {
    op: reify_compiler::CompiledGeometryOp,
    result: Result<reify_ir::GeometryOp, String>,
    diagnostics: Vec<reify_core::Diagnostic>,
}

/// How unusable a call is as a BASELINE. Fields are declared worst first and the
/// derived `Ord` compares them in declaration order, so reordering them changes
/// which repair the search prefers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Badness {
    dimension_rejections: usize,
    other_diagnostics: usize,
    op_failed: bool,
}

/// A call with nothing left to repair. Nothing is strictly better than this.
const CLEAN_BASELINE: Badness = Badness {
    dimension_rejections: 0,
    other_diagnostics: 0,
    op_failed: false,
};

impl Probed {
    fn dimension_rejections(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.code == Some(reify_core::DiagnosticCode::DimensionedArgRejected))
            .count()
    }

    fn baseline_badness(&self) -> Badness {
        let dimension_rejections = self.dimension_rejections();
        Badness {
            dimension_rejections,
            other_diagnostics: self.diagnostics.len() - dimension_rejections,
            op_failed: self.result.is_err(),
        }
    }
}

/// Compile `args` for `name` and drive the resulting op through the eval-side op
/// compiler.
///
/// `values`, `functions`, `meta_map` and `named_steps` are empty and the step
/// handles are synthetic — the `run()` shape from
/// `tests/compile_geometry_op_characterization.rs`. IR-BUILD ONLY: no geometry
/// kernel is constructed anywhere on this path.
fn probe_call(name: &str, template: TargetTemplate, args: &[String]) -> Option<Probed> {
    let op = compile_call(&probe_source(name, template, args), template)?;
    let values = reify_ir::ValueMap::new();
    let meta_map: std::collections::HashMap<String, std::collections::HashMap<String, String>> =
        std::collections::HashMap::new();
    let named_steps: std::collections::HashMap<String, reify_ir::KernelHandle> =
        std::collections::HashMap::new();
    let step_handles: Vec<reify_ir::GeometryHandleId> =
        (0..8).map(reify_ir::GeometryHandleId).collect();
    let mut diagnostics: Vec<reify_core::Diagnostic> = Vec::new();
    let result = reify_eval::geometry_op_characterization_probe::compile_geometry_op_probe(
        &op,
        &values,
        &step_handles,
        &[],
        &meta_map,
        &named_steps,
        &mut diagnostics,
    );
    Some(Probed {
        op,
        result,
        diagnostics,
    })
}

/// Repair `arity` copies of `start` one position at a time, keeping any
/// [`BASELINE_FILLERS`] entry that strictly lowers the badness `score` gives
/// (`None` meaning the call compiles to no op). Two passes let a later repair
/// unblock an earlier one; the search stops the moment the call is clean.
/// `None` if the start itself compiles to no op.
fn greedy_repair(
    arity: usize,
    start: Filler,
    score: &impl Fn(&[Filler]) -> Option<Badness>,
) -> Option<(Vec<Filler>, Badness)> {
    let mut args = vec![start; arity];
    let mut badness = score(&args)?;
    for _ in 0..2 {
        for index in 0..arity {
            for filler in BASELINE_FILLERS {
                if badness == CLEAN_BASELINE {
                    return Some((args, badness));
                }
                let mut candidate = args.clone();
                candidate[index] = filler;
                let Some(candidate_badness) = score(&candidate) else {
                    continue;
                };
                if candidate_badness < badness {
                    badness = candidate_badness;
                    args = candidate;
                }
            }
        }
    }
    Some((args, badness))
}

/// The first ladder entry of each distinct dimension, in ladder order, so the
/// default start ([`BASELINE_FILLERS`]`[0]`) comes first.
fn start_fillers() -> Vec<Filler> {
    let mut starts: Vec<Filler> = Vec::new();
    for filler in BASELINE_FILLERS {
        if starts.iter().all(|s| s.dimension != filler.dimension) {
            starts.push(filler);
        }
    }
    starts
}

/// An argument vector of `arity` fillers that `score` finds free of dimension
/// rejections, or `None` if no start reaches one. It is rejection-free, not
/// necessarily CLEAN: scalar fillers cannot make a selector, a datum or a count
/// valid, so the op may still fail. The sweep scores through [`probe_call`]
/// ([`baseline_args`]); the `baseline_search_traps` tests score through fakes.
///
/// [`greedy_repair`] runs once per filler DIMENSION ([`start_fillers`]), default
/// start first, because a repair can score no better than the state it repairs
/// — fixing one member of a `?`-chained group exposes the next member's
/// rejection, and fixing an early slot exposes a later gate — so one start can
/// stall where another does not. The `baseline_search_traps` tests pin both. A
/// later start replaces the best so far only when strictly better, and a clean
/// result ends the search. `None` outright when the default start compiles to no
/// op: the arity decides that, not the values.
fn baseline_search(
    arity: usize,
    score: impl Fn(&[Filler]) -> Option<Badness>,
) -> Option<Vec<Filler>> {
    let mut starts = start_fillers().into_iter();
    let mut best = greedy_repair(arity, starts.next()?, &score)?;
    for start in starts {
        if best.1 == CLEAN_BASELINE {
            break;
        }
        let Some(repaired) = greedy_repair(arity, start, &score) else {
            continue;
        };
        if repaired.1 < best.1 {
            best = repaired;
        }
    }
    let (args, badness) = best;
    (badness.dimension_rejections == 0).then_some(args)
}

/// [`baseline_search`] for `name` at `arity`, scored by driving each candidate
/// call through [`probe_call`].
fn baseline_args(name: &str, template: TargetTemplate, arity: usize) -> Option<Vec<Filler>> {
    baseline_search(arity, |fillers: &[Filler]| {
        probe_call(name, template, &filler_sources(fillers)).map(|p| p.baseline_badness())
    })
}

/// Baseline-search regression tests.
///
/// Each drives [`baseline_search`] with a FAKE scorer that exhibits one trap
/// the default start cannot escape, so the multi-start loop is pinned without
/// depending on any builtin still having that shape.
#[cfg(test)]
mod baseline_search_traps {
    use super::*;

    /// How a fake op judges one slot's filler.
    #[derive(Clone, Copy)]
    enum Slot {
        /// Requires this dimension; anything else is a dimension rejection.
        Gated(reify_core::DimensionVector),
        /// Requires a dimensionless integer of at least 1; anything else fails
        /// the op with an ordinary diagnostic, not a dimension rejection.
        Count,
    }

    fn slot_accepts(slot: Slot, filler: &Filler) -> Result<(), Badness> {
        match slot {
            Slot::Gated(dimension) if filler.dimension == dimension => Ok(()),
            Slot::Gated(_) => Err(Badness {
                dimension_rejections: 1,
                other_diagnostics: 0,
                op_failed: true,
            }),
            Slot::Count => {
                let integer = filler.dimension == reify_core::DimensionVector::DIMENSIONLESS
                    && filler
                        .source
                        .parse::<f64>()
                        .is_ok_and(|v| v >= 1.0 && v == v.floor());
                if integer {
                    Ok(())
                } else {
                    Err(Badness {
                        dimension_rejections: 0,
                        other_diagnostics: 1,
                        op_failed: true,
                    })
                }
            }
        }
    }

    /// A fake op that reads its slots in order and stops at the FIRST failing
    /// one, as a `?`-chained reader does: every later slot goes unread.
    fn short_circuiting(slots: &'static [Slot]) -> impl Fn(&[Filler]) -> Option<Badness> {
        move |fillers: &[Filler]| {
            assert_eq!(fillers.len(), slots.len(), "the fake op has a fixed arity");
            let first_failure = slots
                .iter()
                .zip(fillers)
                .find_map(|(slot, filler)| slot_accepts(*slot, filler).err());
            Some(first_failure.unwrap_or(CLEAN_BASELINE))
        }
    }

    fn assert_search_reaches_clean(arity: usize, score: impl Fn(&[Filler]) -> Option<Badness>) {
        let fillers = baseline_search(arity, &score).expect("no rejection-free baseline found");
        assert_eq!(
            score(&fillers),
            Some(CLEAN_BASELINE),
            "the search settled on {:?}, which is not clean",
            filler_sources(&fillers)
        );
    }

    /// TRAP: a `?`-chained group hides every member behind the first failing
    /// one, so fixing that member only exposes the next member's rejection and
    /// the count never strictly drops.
    ///
    /// From the default all-length start, an angle pair followed by a length
    /// stalls at one rejection; the angle start fixes the length in one step.
    #[test]
    fn the_baseline_search_escapes_a_short_circuiting_group() {
        const ANGLE: Slot = Slot::Gated(reify_core::DimensionVector::ANGLE);
        const LENGTH: Slot = Slot::Gated(reify_core::DimensionVector::LENGTH);
        assert_search_reaches_clean(3, short_circuiting(&[ANGLE, ANGLE, LENGTH]));
    }

    /// TRAP: an early op failure leaves later arguments unread, so repairing it
    /// surfaces a later slot's rejection, which a search accepting only strict
    /// improvements reads as worse and refuses.
    ///
    /// From the default all-length start, a count followed by an angle stalls
    /// at an invalid count; the angle start repairs the count to a clean call.
    #[test]
    fn the_baseline_search_escapes_a_repair_that_exposes_a_later_gate() {
        const ANGLE: Slot = Slot::Gated(reify_core::DimensionVector::ANGLE);
        assert_search_reaches_clean(2, short_circuiting(&[Slot::Count, ANGLE]));
    }
}

/// The argument-slot FAMILIES an op exposes — slot names with their trailing
/// digits removed.
///
/// A higher arity that introduces no new family only lengthens a variadic run
/// (`profile_1`, `profile_2`, … ; `face_0`, `face_1`, …) whose first member the
/// sweep has already read, so it can exercise no rule the lower arity did not.
/// Skipping those arities is what keeps the sweep from generating hundreds of
/// indistinguishable positions. ACCEPTED LIMITATION: a variadic run whose LATER
/// members are governed differently from its first would be missed.
fn slot_families(op: &reify_compiler::CompiledGeometryOp) -> std::collections::BTreeSet<String> {
    op_args(op)
        .iter()
        .map(|(name, _)| name.chars().filter(|c| !c.is_ascii_digit()).collect())
        .collect()
}

/// Sweep the whole universe once.
///
/// For each builtin, target template and arity: establish a rejection-free
/// baseline, then re-probe once per position with a bare number planted there.
/// A dimension rejection that appears against that baseline is read as the
/// planted position's own, which keeps per-position attribution structural
/// rather than a matter of reading diagnostic prose. The reading is exact when
/// the baseline is CLEAN and an inference when it still fails; see ACCEPTED
/// LIMITATIONS in the module doc.
fn sweep_universe() -> Vec<Observation> {
    let mut observations = Vec::new();
    for &builtin in probe_universe() {
        let mut families_seen: std::collections::BTreeSet<String> = Default::default();
        for template in TargetTemplate::ALL {
            for arity in 1..=MAX_PROBED_ARITY {
                let Some(fillers) = baseline_args(builtin, template, arity) else {
                    continue;
                };
                let args = filler_sources(&fillers);
                let Some(baseline) = probe_call(builtin, template, &args) else {
                    continue;
                };
                let families = slot_families(&baseline.op);
                if families.is_subset(&families_seen) {
                    continue;
                }
                families_seen.extend(families);

                for index in 0..arity {
                    let mut probe_args = args.clone();
                    probe_args[index] = bare_sentinel(index);
                    let position = Position {
                        builtin,
                        arity,
                        index,
                    };
                    let outcome = match probe_call(builtin, template, &probe_args) {
                        None => ProbeOutcome::NotReached,
                        Some(probed) if probed.dimension_rejections() > 0 => {
                            ProbeOutcome::ContractCRejected
                        }
                        Some(probed) if !op_carries_literal(&probed.op, (1000 + index) as f64) => {
                            ProbeOutcome::NotReached
                        }
                        Some(probed) => {
                            outcome_from_probe(&probed.result, &probed.diagnostics, &position)
                        }
                    };
                    observations.push(Observation {
                        position,
                        outcome,
                        baseline_dimension: fillers[index].dimension,
                    });
                }
            }
        }
    }
    observations
}

/// The sweep, run once per PROCESS and shared by every sweeping test in it.
///
/// Per process, not per binary: `cargo test` runs this binary's tests as
/// threads of one process, so one sweep serves all five sweeping tests, while
/// `cargo nextest` — the gate's runner — gives each test its own process and
/// each pays its own sweep. The module doc's C7 paragraph covers why that needs
/// no `.config/nextest.toml` override.
fn observe_universe() -> &'static [Observation] {
    static SWEEP: std::sync::OnceLock<Vec<Observation>> = std::sync::OnceLock::new();
    SWEEP.get_or_init(sweep_universe)
}

#[cfg(test)]
mod seeded_stubbed_gate {
    use super::*;

    /// `translate`'s displacement `dx` — a live LENGTH gate on this tree
    /// (measured), reached by a scalar filler.
    const GATED_TODAY: Position = Position {
        builtin: "translate",
        arity: 3,
        index: 0,
    };

    /// (b) A shipped gate reported as ACCEPTED produces a violation naming that
    /// position, and the same position reported as rejected produces none.
    ///
    /// The seed stubs the gate in the OBSERVATION, touching no production code.
    /// What it pins is that `classify_all` reads the OUTCOME and not merely the
    /// registry: a gate deleted from `geometry_ops` would show up here, not
    /// merely a row deleted from the allowlist.
    #[test]
    fn a_stubbed_out_gate_is_caught_and_a_live_one_is_not() {
        let registry = shipped_registry();

        let stubbed = classify_all(
            &[Observation {
                position: GATED_TODAY,
                outcome: ProbeOutcome::Accepted,
                baseline_dimension: reify_core::DimensionVector::LENGTH,
            }],
            &registry,
        );
        assert_eq!(
            stubbed.len(),
            1,
            "stubbing out {GATED_TODAY:?} must produce exactly one violation"
        );
        assert_eq!(stubbed[0].position, GATED_TODAY);
        let rendered = stubbed[0].to_string();
        assert!(
            rendered.contains("translate/3[0]"),
            "violation must name builtin, arity and index; got {rendered:?}"
        );

        let live = classify_all(
            &[Observation {
                position: GATED_TODAY,
                outcome: ProbeOutcome::ContractCRejected,
                baseline_dimension: reify_core::DimensionVector::LENGTH,
            }],
            &registry,
        );
        assert!(
            live.is_empty(),
            "a Contract-C-rejected position needs no entry; got {live:?}"
        );
    }

    /// An op that fails for a reason OTHER than the dimension gate is not read
    /// as the gate firing.
    ///
    /// Without this distinction a position could stay green purely because
    /// something unrelated about the call was broken.
    #[test]
    fn an_op_failure_without_a_dimension_rejection_is_not_a_gate_firing() {
        let failed = outcome_from_probe(
            &Err("unrelated failure".to_string()),
            &[reify_core::Diagnostic::error("some other problem")],
            &GATED_TODAY,
        );
        assert!(matches!(failed, ProbeOutcome::OpCompileFailed(_)));

        let violations = classify_all(
            &[Observation {
                position: GATED_TODAY,
                outcome: failed,
                baseline_dimension: reify_core::DimensionVector::LENGTH,
            }],
            &Registry::default(),
        );
        assert_eq!(violations.len(), 1);
        assert_eq!(
            violations[0].reason,
            ViolationReason::FailedWithoutDimensionRejection
        );
    }

    /// The rejection signal is the structured `DiagnosticCode`, not the message.
    #[test]
    fn the_rejection_signal_is_the_diagnostic_code() {
        let coded = reify_core::Diagnostic::error("wording that may change")
            .with_code(reify_core::DiagnosticCode::DimensionedArgRejected);
        assert_eq!(
            outcome_from_probe(&Err("dropped".to_string()), &[coded], &GATED_TODAY),
            ProbeOutcome::ContractCRejected
        );

        let uncoded = reify_core::Diagnostic::error(
            "argument 'dx' for translate expects Length, got Int; pass a \
             dimensioned length such as `5mm`",
        );
        assert!(
            matches!(
                outcome_from_probe(&Err("dropped".to_string()), &[uncoded], &GATED_TODAY),
                ProbeOutcome::OpCompileFailed(_)
            ),
            "a rejection-shaped MESSAGE without the code must not count — the code \
             is the contract"
        );
    }
}

#[cfg(test)]
mod real_tree {
    use super::*;

    fn render(violations: &[Violation]) -> String {
        violations
            .iter()
            .map(|v| format!("  {v}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// THE GATE. Every position the sweep reaches is Contract-C-rejected at the
    /// dimension the registry expects there, or allowlisted with a D14 reading,
    /// or owned by a residual row.
    ///
    /// The two tests below it are what make a green run here mean something:
    /// one proves no allowlist entry is dead weight, the other proves the
    /// rejections are observed rather than assumed.
    #[test]
    fn closure_guard_is_green_over_the_whole_universe() {
        let observations = observe_universe();
        let violations = classify_all(observations, &shipped_registry());

        assert!(
            violations.is_empty(),
            "{} position(s) the registry does not account for:\n{}\n\n\
             A numeric slot that ACCEPTS a bare number is un-gated. Either gate \
             it — route it through `accept_arg(&value, &length_spec())` in \
             `geometry_ops`, the Contract C chokepoint, or through \
             `angle_spec()` for an angle — or, if it is legitimately \
             dimensionless, add a row to ALLOWLIST with the D14 `Justification` \
             that licenses it. A slot gated at a dimension the registry does not \
             expect is a census gap or a mis-gate: a position gated at ANGLE \
             needs a row in ANGLE_ALLOWLIST, and a bare angle slot is gated \
             through `angle_spec()`, never `length_spec()`. If it is neither \
             settled nor justified, add a `Residual` row with a LIVE task cite \
             and its matching PTODO marker comment. Do not add a row whose \
             justification you cannot defend: that is the prose completeness \
             claim this guard replaced.",
            violations.len(),
            render(&violations)
        );
    }

    /// The sweep actually swept something.
    ///
    /// A `classify_all` over an empty or tiny observation set is trivially
    /// green, so the green above is only worth having with a floor under the
    /// evidence it rests on. The ANGLE census is vacuous over an empty set too,
    /// so its floor lives here, where it consults no allowlist row. Floors, not
    /// equalities: adding builtins or arities must never red this.
    #[test]
    fn the_sweep_observes_a_substantial_gated_surface() {
        let observations = observe_universe();
        let rejected = observations
            .iter()
            .filter(|o| o.outcome == ProbeOutcome::ContractCRejected)
            .count();

        assert!(
            observations.len() >= 150,
            "the sweep produced {} observations; 196 were measured when the \
             ANGLE rows landed and the floor is 150. A collapse means the probe \
             stopped compiling its synthesized calls, which would make the gate \
             above vacuously green.",
            observations.len()
        );
        assert!(
            rejected >= 80,
            "only {rejected} of {} observed positions are Contract-C-rejected; \
             113 were measured and the floor is 80. A drop means gates \
             disappeared from `geometry_ops`.",
            observations.len()
        );
        let angle_gated = observed_angle_gates(observations).len();
        assert!(
            angle_gated >= 8,
            "only {angle_gated} observed positions are gated at ANGLE; 8 were \
             measured and the floor is 8. A drop means the sweep stopped reaching \
             an angle gate. Deleting its ANGLE_ALLOWLIST row would only hide \
             that: repair the probe."
        );
    }

    /// ANTI-VACUITY I — no allowlist entry is dead weight.
    ///
    /// Removing any single entry must make the guard fire at exactly that
    /// position. An entry that survives its own removal is describing a
    /// position the sweep never reaches, and is documentation pretending to be
    /// a gate.
    #[test]
    fn shrinking_the_shipped_allowlist_by_one_entry_makes_the_guard_fire() {
        let observations = observe_universe();
        let entries = shipped_allowlist();
        assert!(!entries.is_empty(), "the shipped allowlist is empty");

        for dropped in &entries {
            let weakened = Registry::from_parts(
                entries
                    .iter()
                    .filter(|e| e.position != dropped.position)
                    .copied(),
                shipped_residuals(),
            );
            let violations = classify_all(observations, &weakened);

            assert!(
                violations.iter().any(|v| v.position == dropped.position),
                "dropping the allowlist entry `{dropped}` produced no violation \
                 naming it, so that entry suppresses nothing. Either the sweep \
                 no longer reaches the position — in which case delete the row \
                 — or the position is now gated at Contract C's own dimension, \
                 which needs no row. That makes a stale ALLOWLIST row \
                 deletable, but an ANGLE_ALLOWLIST row means the slot is gated \
                 with `length_spec()` where it needs `angle_spec()`: fix the \
                 gate and keep the row. Violations seen:\n{}",
                render(&violations)
            );
        }
    }

    /// The positions the shipped registry expects to be gated at ANGLE.
    fn angle_positions() -> std::collections::BTreeSet<Position> {
        shipped_allowlist()
            .into_iter()
            .filter(|e| e.expected == Expectation::GatedAt(reify_core::DimensionVector::ANGLE))
            .map(|e| e.position)
            .collect()
    }

    /// Every `GatedAt` row is observed rejecting a bare number at exactly its
    /// position, with a baseline of its own dimension.
    fn assert_every_gated_row_is_observed(observations: &[Observation]) {
        for entry in shipped_allowlist() {
            let Expectation::GatedAt(dimension) = entry.expected else {
                continue;
            };
            let observed = observations.iter().find(|o| o.position == entry.position);
            assert!(
                matches!(observed, Some(o)
                    if o.outcome == ProbeOutcome::ContractCRejected
                        && o.baseline_dimension == dimension),
                "`{entry}` is not observed rejecting a bare number with a {dimension} \
                 baseline; the sweep saw {}",
                observed.map_or_else(|| "nothing there".to_string(), |o| o.to_string())
            );
        }
    }

    /// Every observation where the gate rejected a bare number and the baseline
    /// held an ANGLE: the positions the sweep found gated at ANGLE.
    fn observed_angle_gates(observations: &[Observation]) -> Vec<&Observation> {
        observations
            .iter()
            .filter(|o| {
                o.outcome == ProbeOutcome::ContractCRejected
                    && o.baseline_dimension == reify_core::DimensionVector::ANGLE
            })
            .collect()
    }

    /// No position gated at ANGLE is missing from `angle_rows`.
    fn assert_no_angle_gate_is_unregistered(
        observed_gates: &[&Observation],
        angle_rows: &std::collections::BTreeSet<Position>,
    ) {
        let unregistered: Vec<String> = observed_gates
            .iter()
            .filter(|o| !angle_rows.contains(&o.position))
            .map(|o| format!("  {o}"))
            .collect();
        assert!(
            unregistered.is_empty(),
            "positions gated at ANGLE that no ANGLE_ALLOWLIST row registers; add \
             each one to ANGLE_ALLOWLIST:\n{}",
            unregistered.join("\n")
        );
    }

    /// Shrinking the angle rows to nothing makes the guard fire at exactly the
    /// removed positions, each read as a length gate, and raises nothing else.
    fn assert_shrunken_angle_census_fires(
        observations: &[Observation],
        angle_rows: &std::collections::BTreeSet<Position>,
    ) {
        let without_angle_rows = Registry::from_parts(
            shipped_allowlist()
                .into_iter()
                .filter(|e| !angle_rows.contains(&e.position)),
            shipped_residuals(),
        );
        let violations = classify_all(observations, &without_angle_rows);
        let angle_gate_read_as_length = ViolationReason::GateDimensionMismatch {
            expected: CONTRACT_C_DIMENSION,
            observed: reify_core::DimensionVector::ANGLE,
        };
        let fired: std::collections::BTreeSet<Position> = violations
            .iter()
            .filter(|v| v.reason == angle_gate_read_as_length)
            .map(|v| v.position)
            .collect();
        assert_eq!(
            &fired,
            angle_rows,
            "shrinking the angle allowlist to nothing must make the guard fire at \
             exactly the removed positions. Violations seen:\n{}",
            render(&violations)
        );
        assert_eq!(
            violations.len(),
            angle_rows.len(),
            "shrinking only the angle rows must raise nothing else. Violations \
             seen:\n{}",
            render(&violations)
        );
    }

    /// THE ANGLE CENSUS (B11) — every gated row is observed gated AT its
    /// dimension, and shrinking the angle rows fires.
    ///
    /// Affirmative evidence, not the mere absence of violations: a `GatedAt` row
    /// whose position the sweep no longer reaches fails here naming it, so a
    /// census row cannot outlive the reading it was authored from. One test, not
    /// one per check, because each sweeping test pays the sweep in its own
    /// nextest process.
    #[test]
    fn every_gated_row_is_observed_at_its_dimension_and_the_angle_census_is_complete() {
        let observations = observe_universe();
        assert_every_gated_row_is_observed(observations);

        let angle_rows = angle_positions();
        assert_no_angle_gate_is_unregistered(&observed_angle_gates(observations), &angle_rows);
        assert_shrunken_angle_census_fires(observations, &angle_rows);
    }

    /// ANTI-VACUITY II — the gates are OBSERVED, not assumed.
    ///
    /// Flipping one observed rejection to an acceptance — a gate stubbed out in
    /// the observation, with no edit to production code — must be caught. This
    /// is what distinguishes the green above from "the registry happens to
    /// cover everything the sweep noticed".
    #[test]
    fn stubbing_out_one_shipped_gate_makes_the_guard_fire() {
        let observations = observe_universe();
        let registry = shipped_registry();

        let gated: Vec<&Observation> = observations
            .iter()
            .filter(|o| o.outcome == ProbeOutcome::ContractCRejected)
            .collect();
        assert!(
            !gated.is_empty(),
            "no observed position is Contract-C-rejected — there is no gate to stub"
        );

        for target in gated {
            let stubbed: Vec<Observation> = observations
                .iter()
                .map(|o| Observation {
                    position: o.position,
                    outcome: if o.position == target.position {
                        ProbeOutcome::Accepted
                    } else {
                        o.outcome.clone()
                    },
                    baseline_dimension: o.baseline_dimension,
                })
                .collect();
            let violations = classify_all(&stubbed, &registry);

            assert!(
                violations.iter().any(|v| v.position == target.position),
                "stubbing out the gate at {:?} produced no violation naming it — \
                 a registry row is shadowing a live gate, so that gate could be \
                 deleted without this guard noticing. Violations seen:\n{}",
                target.position,
                render(&violations)
            );
        }
    }
}
