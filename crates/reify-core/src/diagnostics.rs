use std::fmt;

mod unbounded_auto;
pub use unbounded_auto::{BoundSide, UnboundedSide, unbounded_auto_clause};

/// A byte-offset span in source code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceSpan {
    /// Byte offset of the start of the span.
    pub start: u32,
    /// Byte offset of the end of the span (exclusive).
    pub end: u32,
}

impl SourceSpan {
    pub fn new(start: u32, end: u32) -> Self {
        debug_assert!(start <= end);
        Self { start, end }
    }

    pub fn empty(offset: u32) -> Self {
        Self {
            start: offset,
            end: offset,
        }
    }

    pub fn len(&self) -> u32 {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// The raw `usize` byte-offset value that identifies the prelude sentinel.
    ///
    /// Equals `u32::MAX as usize` — the value you get when casting
    /// `SourceSpan::prelude().start` or `SourceSpan::prelude().end` to `usize`.
    /// Both `reify_core::byte_offset_to_line_col` and
    /// `gui::engine::offset_to_line_col_fast` check for this exact value and
    /// return `(1, 1)` without further computation.
    ///
    /// Prefer this constant over a bare `u32::MAX as usize` literal so the
    /// sentinel contract is expressed in one canonical location.
    pub const PRELUDE_SENTINEL_OFFSET: usize = u32::MAX as usize;

    /// A sentinel span used for prelude-originated entries that have no
    /// meaningful byte-offset in the current compilation unit.
    ///
    /// The value `{ start: u32::MAX, end: u32::MAX }` is guaranteed to fall
    /// outside any real source (files are bounded well below 4 GiB in
    /// practice).  Use [`SourceSpan::is_prelude`] to detect this sentinel
    /// before converting offsets to line/column positions.
    ///
    /// # Renderer behaviour
    ///
    /// - Both `reify_types::byte_offset_to_line_col` and the GUI/LSP fast path
    ///   (`gui::engine::offset_to_line_col_fast`) short-circuit the prelude
    ///   sentinel ([`SourceSpan::PRELUDE_SENTINEL_OFFSET`]) to `(1, 1)` — the
    ///   same "no user-file location" fallback the GUI's `diagnostics_to_info`
    ///   (`gui/src-tauri/src/engine.rs`) uses when no labels are present.  This
    ///   prevents a `debug_assert` panic
    ///   (debug builds) and a silent past-last-line mis-report (release builds).
    /// - Ad-hoc offset converters that do **not** route through one of those
    ///   helpers (e.g. `reify_lsp::convert::offset_to_position`) apply
    ///   `offset.min(source.len())` clamping instead, producing an EOF-position
    ///   rather than `(1, 1)`.  Callers using such converters must guard with
    ///   [`SourceSpan::is_prelude`] before the offset conversion.
    /// - The provenance truth for prelude-originated entries is carried by the
    ///   label *message* (e.g. "defined in stdlib prelude"), not the span
    ///   coordinates.  For explicit control over presentation, check
    ///   [`SourceSpan::is_prelude`] and substitute a "no user-file location"
    ///   message rather than relying on any numeric fallback.
    pub fn prelude() -> Self {
        Self {
            start: u32::MAX,
            end: u32::MAX,
        }
    }

    /// Returns `true` if this span is the prelude sentinel produced by
    /// [`SourceSpan::prelude`].
    pub fn is_prelude(&self) -> bool {
        self.start == u32::MAX && self.end == u32::MAX
    }

    /// Merge two spans into one covering both.
    pub fn merge(self, other: SourceSpan) -> SourceSpan {
        SourceSpan {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

/// Severity level for diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
// Explicit rename keeps wire format PascalCase even if a future variant uses a non-PascalCase identifier.
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
pub enum Severity {
    /// Informational note.
    Info,
    /// Warning — something suspicious but not an error.
    Warning,
    /// Error — prevents compilation or evaluation.
    Error,
}

impl Severity {
    /// Canonical wire/log format string for this severity.
    ///
    /// Returns `"Error"`, `"Warning"`, or `"Info"` (PascalCase).
    ///
    /// This is the **single source of truth** for how severity appears in
    /// `DiagnosticInfo.severity` (wire format) and in structured log fields.
    /// It MUST stay in lock-step with the `#[serde(rename_all = "PascalCase")]`
    /// derive on this enum — a feature-gated cross-check in the inline tests
    /// (`#[cfg(feature = "serde")]`) is pinned by a unit test.
    ///
    /// Note: `Display` intentionally keeps lowercase (`"error"`, `"warning"`,
    /// `"info"`) for CLI/human-readable output (`reify check`/`build` print
    /// `{severity}: {message}`); the MCP wire uses `as_wire_str` alone. The CLI
    /// MCP transport that once put `Display` on the wire (#2638) was deleted by #6665.
    #[inline]
    pub fn as_wire_str(self) -> &'static str {
        match self {
            Severity::Error => "Error",
            Severity::Warning => "Warning",
            Severity::Info => "Info",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Severity::Info => write!(f, "info"),
            Severity::Warning => write!(f, "warning"),
            Severity::Error => write!(f, "error"),
        }
    }
}

/// Typed identifier for the *kind* of diagnostic emitted, decoupled from the
/// human-readable message text.
///
/// Test assertions and downstream tooling (e.g. the MCP wire layer) match on
/// `DiagnosticCode` rather than on substrings of `Diagnostic.message`, so
/// reword-the-message changes do not break tests or downstream consumers.
///
/// `#[non_exhaustive]` lets future variants be added without breaking external
/// match exhaustiveness. The serde derives are feature-gated to mirror the
/// `Severity` enum, and `rename_all = "PascalCase"` keeps the wire identifier
/// stable (e.g. `"TraitNotImplemented"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "PascalCase"))]
#[non_exhaustive]
pub enum DiagnosticCode {
    /// Origin: `crates/reify-compiler/src/expr.rs` (instance qualified-access).
    /// Replaces canonical message:
    /// `"sub-component '<name>' (type '<structure>') does not implement trait '<trait>'"`.
    TraitNotImplemented,
    /// Origin: `crates/reify-compiler/src/trait_requirements.rs::collect_all_requirements`.
    /// Replaces canonical message: `"unresolved trait: '<name>'"`.
    UnresolvedTrait,
    /// Origin: `crates/reify-compiler/src/trait_requirements.rs::collect_all_requirements`.
    /// Replaces canonical message:
    /// `"trait refinement chain too deep (exceeded <N> levels) at '<trait>'"`.
    TraitRefinementChainTooDeep,
    /// Origin: `crates/reify-compiler/src/trait_requirements.rs` (Param/Let path).
    /// Replaces canonical message:
    /// `"conflicting trait requirements for '<name>': trait '…' requires …, trait '…' requires …"`.
    ConflictingTraitRequirements,
    /// Origin: `crates/reify-compiler/src/trait_requirements.rs` (Sub path).
    /// Replaces canonical message:
    /// `"conflicting trait sub requirements for '<name>': trait '…' requires sub '…', …"`.
    ConflictingTraitSubRequirements,
    /// Origin: `crates/reify-compiler/src/trait_requirements.rs` (Let-binding default conflict).
    /// Replaces canonical message:
    /// `"conflicting trait let bindings for '<name>': trait '…' and trait '…' provide different expressions"`.
    ConflictingTraitLetBindings,
    /// Origin: `crates/reify-compiler/src/trait_requirements.rs` (Param/Constraint default conflict).
    /// Replaces canonical message:
    /// `"conflicting trait defaults for '<name>': trait '…' has …, trait '…' has …"`.
    ConflictingTraitDefaults,
    /// Origin: `crates/reify-compiler/src/conformance` (forward-completeness; not yet wired).
    /// Reserved for the conformance-checker producer that emits "missing required member …".
    MissingRequiredMember,
    /// Origin: `crates/reify-compiler/src/conformance` (forward-completeness; not yet wired).
    /// Reserved for the conformance-checker producer that emits "missing required sub-component …".
    MissingRequiredSubComponent,
    /// Origin: `crates/reify-compiler/src/conformance` (forward-completeness; not yet wired).
    /// Reserved for the conformance-checker producer that emits "type mismatch for trait member …".
    TypeMismatchForTraitMember,
    /// Origin: `crates/reify-compiler/src/conformance` (forward-completeness; not yet wired).
    /// Reserved for the conformance-checker producer that emits "type does not conform to trait …".
    TypeNotConformingToTrait,
    /// Origin: `crates/reify-compiler/src/conformance/mod.rs` (call-site Bounded check
    /// at trait-typed parameters of `Type::Geometry` arguments — task 2312).
    /// Canonical message form:
    /// `"geometry argument '<name>' is not Bounded; required by trait parameter"`.
    ///
    /// Emitted when a parameter has a trait-object type whose required trait is
    /// `Bounded` (the compile-inferred geometry trait declared in
    /// `crates/reify-compiler/stdlib/geometry_traits.ri`) and the argument's
    /// inferred [`InferredTraits`](../../reify_compiler/geometry_traits_inference/struct.InferredTraits.html)
    /// set lacks `bounded`. The PRD-prose mnemonic is `E_GEOMETRY_UNBOUNDED`
    /// (see `docs/prds/geometry-traits.md` §"Architectural decisions" point 2).
    ///
    /// Reserved for the Bounded case only. `Connected` and `Convex` violations
    /// at the same call-site shape reuse [`TypeNotConformingToTrait`] per the
    /// task's design decision §2.
    GeometryUnbounded,
    /// Origin: `crates/reify-compiler/src/conformance/mod.rs::emit_geometry_profile_required`,
    /// called by the profile-consumer arms in `crates/reify-compiler/src/geometry.rs`
    /// (`extrude`/`extrude_symmetric`/`revolve`/`loft`/`loft_guided`/`sweep`/
    /// `sweep_guided`/`pipe`).
    /// Canonical message form:
    /// `"geometry argument '<name>' must be <requirement>"`.
    ///
    /// Emitted when a profile-consuming geometry op receives a statically-known
    /// operand whose inferred dimensionality refinement violates the op's
    /// precondition: a profile slot requires a 2-D `Surface` (Closed ∧ Planar),
    /// a sweep/pipe path slot requires a 1-D `Curve` (see
    /// [`GeomDim`](../../reify_compiler/geometry_traits_inference/enum.GeomDim.html)).
    /// Permissive (PRD decision 5): the check fires only for operands that are
    /// nested geometry constructors (FunctionCall `CompiledExpr`s resolved via
    /// `try_infer_traits_for_function_call`); `param`/`let` value-refs are
    /// accepted. Non-fatal — the op is still lowered (mirrors [`GeometryUnbounded`]).
    /// See `docs/prds/geometry-primitive-constructors.md` task α.
    GeometryProfileRequired,
    /// Origin: the eval `ModifyKind::Fillet` 3-arg arm in
    /// `crates/reify-eval/src/geometry_ops.rs` (curated-fillet anti-zero-edges guard).
    /// Canonical message form:
    /// `"fillet(...): edge selector resolved to zero edges"`.
    ///
    /// Emitted as a `Severity::Error` when a *present* (3-arg
    /// `fillet(solid, edges, radius)`) edge selector resolves to an **empty**
    /// vector. This is a hard user error: the op must NEVER silently fall through
    /// to the all-edges path (which would fake-complete the build with an
    /// unintended geometry — the task-3295 trap). The 2-arg back-compat form
    /// `fillet(solid, radius)` has no selector argument, so its empty edge list
    /// legitimately means all-edges and does NOT emit this code.
    ///
    /// The PRD-prose mnemonic is `E_EMPTY_SELECTION` (see
    /// `docs/prds/geometry-modify-sweep-completion.md`); per the `E_*` → Error
    /// severity convention this is always a blocking error.
    EmptyEdgeSelection,
    /// Origin: `crates/reify-constraints/src/lib.rs::SimpleConstraintChecker::check`.
    /// Replaces canonical messages:
    /// - `"constraint <id> violated"` (Bool(false) branch, Severity::Error)
    /// - `"constraint <id> evaluated to non-boolean value"` (non-bool fallback, Severity::Error)
    ///
    /// Note: Both the Bool(false) case (semantically violated predicate) and the non-bool
    /// fallback (expression is not a predicate at all) intentionally share this code. Both
    /// set `Satisfaction::Violated` and `Severity::Error`. If downstream tooling needs to
    /// distinguish "predicate returned false" from "expression was not boolean", a separate
    /// `ConstraintNotBoolean` variant can be added additively (the `#[non_exhaustive]` flag
    /// makes that non-breaking).
    ConstraintViolated,
    /// Origin: `crates/reify-constraints/src/lib.rs::SimpleConstraintChecker::check`.
    /// Replaces two canonical message forms (Undef branch, Severity::Warning):
    ///
    /// - `"constraint <id> indeterminate: undefined inputs: <cells>"` — emitted when
    ///   ≥1 leaf `ValueRef` in the constraint expression resolves to `Value::Undef`
    ///   (data is absent). `<cells>` is a comma-separated list of the undefined cell
    ///   names (deduped, sorted alphabetically) via `ValueCellId::Display`
    ///   (`"entity.member"` format). Note: `collect_value_refs()` also returns
    ///   `CrossSubGeometryRef` IDs; those are treated the same as ordinary cell IDs
    ///   and will appear here if absent from the `ValueMap`.
    ///
    /// - `"constraint <id> indeterminate: operator undefined for these operand kinds: <kinds>"`
    ///   — emitted when all leaf `ValueRef`s are defined but the operator is undefined
    ///   for the given operand kinds (e.g. comparing a Tensor to a Scalar, or comparing
    ///   scalars of mismatched dimensions). `<kinds>` is a comma-separated list of the
    ///   distinct operand kinds (deduped, sorted alphabetically) such as `"Tensor"`,
    ///   `"Scalar<m>"`, `"Enum<MyType>"`. When the expression has no `ValueRef` leaves
    ///   (literal-only), the `": <kinds>"` suffix is omitted.
    ConstraintIndeterminate,
    /// Origin: `crates/reify-constraints/src/solver.rs::DimensionalSolver`,
    ///          `crates/reify-constraints/src/solvespace.rs::SolveSpaceSolver`, and
    ///          `crates/reify-constraints/src/cpsat.rs::CpSatSolver`.
    /// Replaces canonical messages:
    /// - `"constraints could not be satisfied (max absolute residual: …)"` (solver.rs, Severity::Error)
    /// - `"geometric constraints are inconsistent (<n> failed)"` (solvespace.rs, Severity::Error)
    /// - `"CpSatSolver: no satisfying assignment found for … auto params with … constraints"` (cpsat.rs, Severity::Error)
    ///
    /// Also the code of a trust-region STALL in the relate-solve
    /// (`reify_ir::SolveFailureCause::Stalled`, rendered by
    /// `crates/reify-constraints/src/relate_solve.rs::frame_failure_diagnostic`):
    /// the step collapsed at a point that is neither a root nor certified
    /// stationary — a search failure, not a proof. Likewise of a NON-FINITE
    /// evaluation (`reify_ir::SolveFailureCause::NonFinite`, rendered with its
    /// relation label by `crates/reify-eval/src/relate_solve.rs`): a residual row
    /// or Jacobian entry was NaN or ±∞ where the solve stood, so it could judge
    /// nothing there.
    ConstraintUnsatisfiable,
    /// Origin: three producers, all carrying the shared "not uniquely determined" phrase:
    /// - `crates/reify-constraints/src/solver.rs::verify_uniqueness`, perturbation re-solve
    ///   (`Determinedness::NotDetermined`). Canonical message:
    ///   `"strict auto parameter resolution is not uniquely determined — consider using auto(free) for exploration"`.
    /// - the same file's per-param default-bound evidence path
    ///   (`Determinedness::DefaultBoundsDetermined`, rendered by `finalise_uniqueness`), reached
    ///   from both the γ `cost_robustness_tradeoff` bracketing branch and the
    ///   `centrality_corner_picks` screen. Its message adds one clause per param, rendered by
    ///   [`unbounded_auto_clause`].
    /// - the compile-time static arm,
    ///   `crates/reify-compiler/src/compile_builder/post_passes/one_sided_auto.rs::phase_one_sided_auto_check`
    ///   (Severity::Error), with the same per-param clause.
    ///
    /// Why a one-sided strict auto reuses this code rather than a new one:
    /// `docs/prds/v0_6/solver-driver-parity.md` §4.6 case 2 and §13 item 4.
    ///
    /// Semantically distinct from [`Self::ConstraintUnsatisfiable`]: non-uniqueness means
    /// *multiple* valid solutions exist (the system is underdetermined), not zero. A
    /// strictly-auto parameter requires a unique solution.
    ConstraintNonUnique,
    /// Origin: `crates/reify-constraints/src/solver.rs::DimensionalSolver`, the
    /// pre-solve interval refutation (task #6655), Severity::Error at the
    /// construction site.
    ///
    /// A PROOF that no point satisfies the constraints within the solver's own
    /// acceptance (`FEASIBILITY_THRESHOLD` for order rows, the
    /// [`crate::scalar_tolerance`] policy for `==`), found by HC4 contraction
    /// before any solver iteration. The message renders
    /// `reify_ir::Completeness::Refuted`, naming the narrowing constraint.
    ///
    /// Distinct from [`Self::ConstraintUnsatisfiable`], which reports a SEARCH
    /// failure rather than a proof (solution-set-completeness C3).
    ConstraintRefuted,
    /// Origin: `crates/reify-constraints/src/trust_region.rs::solve` via
    /// `reify_ir::SolveFailureCause::Infeasible` (task η #6675); rendered by
    /// `crates/reify-constraints/src/relate_solve.rs::frame_failure_diagnostic`
    /// (the `SolveResult` adapter's renderer) and
    /// `crates/reify-eval/src/relate_solve.rs`. Severity::Error at the
    /// construction site.
    ///
    /// The continuous solve stopped at a stationary point of `‖r̃‖²` that is not a
    /// root and that no descent probe around it lowers: the range cosine
    /// `‖P r̃‖ / ‖r̃‖` (`P` the orthogonal projector onto the range of `J̃`) is
    /// within the solver's tolerance while some scaled row still exceeds its bar.
    /// The message carries that certificate and blames the rows (and the
    /// relations they came from) that remain violated.
    ///
    /// The PRD-prose mnemonic is `E_SOLVER_INFEASIBLE`
    /// (`docs/prds/v0_6/geometry-algebra-solver-unification.md` §7.5).
    SolverInfeasible,
    /// Origin: `crates/reify-constraints/src/trust_region.rs::solve` via
    /// `reify_ir::SolveFailureCause::BudgetExhausted` (task η #6675); rendered by
    /// `crates/reify-constraints/src/relate_solve.rs::frame_failure_diagnostic`
    /// (shared by the `SolveResult` adapter and reify-eval's relate pass).
    /// Severity::Error at the construction site.
    ///
    /// The continuous solve used its whole iteration budget without converging
    /// and without certifying infeasibility. The message states the iteration
    /// count against the budget and the trend of the step norms, so a slow-but-
    /// progressing solve reads differently from a stuck one.
    ///
    /// The PRD-prose mnemonic is `E_SOLVER_BUDGET_EXHAUSTED`
    /// (`docs/prds/v0_6/geometry-algebra-solver-unification.md` §7.5).
    SolverBudgetExhausted,
    /// Origin: `crates/reify-compiler/src/entity.rs::expand_constraint_inst`
    ///          (param-level argument type check, task 4546).
    ///
    /// Emitted when a constraint instantiation passes an argument whose
    /// compile-time type does not conform to the declared parameter type. The
    /// acceptance policy is the Rules list of
    /// `crates/reify-compiler/src/type_compat.rs::constraint_arg_type_conforms`.
    /// A rejection short-circuits the instantiation, so no predicate-body
    /// comparison diagnostic doubles it.
    ///
    /// Canonical message form:
    /// `"type mismatch: argument '<arg>' for constraint '<def>' has type \
    ///   <actual> but parameter expects <expected>"`.
    ///
    /// The PRD-prose mnemonic is `E_CONSTRAINT_ARG_TYPE`.
    ConstraintArgTypeMismatch,
    /// Origin: `crates/reify-compiler/src/functions.rs::compile_field`.
    /// Emitted when a field declaration uses the `sampled { ... }` source form,
    /// which is deferred to v0.2 (v0.1 supports `analytical` and `composed` only).
    FieldSampledV02,
    /// Origin: `crates/reify-compiler/src/functions.rs::compile_field`.
    /// Emitted when a field declaration uses the `imported { ... }` source form,
    /// which is deferred to v0.2 (v0.1 supports `analytical` and `composed` only).
    FieldImportedV02,
    /// Origin: `crates/reify-eval/src/engine_eval.rs::elaborate_field` (Imported arm).
    /// Emitted as a `Severity::Error` at eval time when an `imported` field's
    /// source file cannot be read (file not found, wrong grid name, FFI not
    /// compiled in, etc.).  The field's lambda becomes `Value::Undef` and any
    /// subsequent `sample(...)` call returns `Undef`.
    ///
    /// Canonical message form:
    /// `"field '<name>': failed to import VDB file: <detail>"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_FIELD_IMPORT_FAILED`.
    /// Registered in task 3576 (PRD §9 / GR-003 task θ step-8).
    FieldImportFailed,
    /// Origin: `crates/reify-expr/src/sampled.rs::sample_at_point`.
    /// Emitted as a `Severity::Warning` once per Sampled field per session
    /// when a `sample(field, point)` query falls outside the configured
    /// `BoundingBox` bounds; the result is `Value::Undef`.
    ///
    /// Canonical message form:
    /// `"sampled field '<name>' query is out of bounds; returning Undef"`.
    ///
    /// The PRD-prose mnemonic for this code is `W_FIELD_OUT_OF_BOUNDS`.
    /// Once-per-field-per-session emission is enforced by an `AtomicBool`
    /// `oob_emitted` flag on the runtime `SampledField` value
    /// (see `crates/reify-types/src/value.rs::SampledField`).
    FieldOutOfBounds,
    /// Origin: `crates/reify-eval/src/engine_eval.rs::build_sampled_field`.
    /// Emitted as a `Severity::Warning` when a `sampled` field's runtime
    /// config fails to parse (typo'd grid kind, wrong interpolation name,
    /// non-string slot for a string-keyed key, non-list `data`, etc.) or
    /// violates a runtime invariant required by the interpolation primitives
    /// (mismatched `data` length, axis grid with fewer than 2 nodes,
    /// non-positive or non-finite spacing).
    ///
    /// On emission the field's lambda becomes `Value::Undef` and any
    /// `sample(...)` call returns `Undef` — the warning gives the user a
    /// clear message naming the field, the offending value, and (where
    /// applicable) the allowed-set hint, instead of letting
    /// `interp::interpolate_Nd`'s `assert!` panic the eval loop.
    ///
    /// Canonical message form:
    /// `"sampled field '<name>': invalid <key>: expected <hint>, got <short_value>"`
    /// (parse failure) or
    /// `"sampled field '<name>': data length <N> does not match grid shape (<...>); expected <M> elements"`
    /// (runtime invariant violation).
    ///
    /// The PRD-prose mnemonic for this code is `W_FIELD_SAMPLED_INVALID_CONFIG`.
    /// Severity is `Warning` (not `Error`) for consistency with the sibling
    /// `W_FIELD_OUT_OF_BOUNDS` and `W_INTERPOLATION_DEFERRED` warnings emitted
    /// from the same dispatch path; downstream tooling that wants to surface
    /// these as harder failures can filter by code at the consumer side.
    FieldSampledInvalidConfig,
    /// Origin: `crates/reify-expr/src/lib.rs::eval_from_samples`.
    /// Canonical message form:
    /// `"from_samples: points must form a uniformly-spaced 1-D regular grid (<reason>)"`.
    ///
    /// Emitted when the `points` argument to `from_samples(points, values, method)` is not
    /// a valid 1-D regular grid. Reasons include: non-scalar elements (e.g. Point2/Point3),
    /// length mismatch between points and values, fewer than 2 points, non-positive or
    /// non-uniform spacing. The builtin returns `Value::Undef` when this code fires.
    ///
    /// The PRD-prose mnemonic is `E_FIELD_SAMPLES_NOT_GRID`. Severity is `Error`
    /// (unlike the sibling `W_FIELD_SAMPLED_INVALID_CONFIG` which is a Warning).
    FieldSamplesNotGrid,
    /// Origin: `crates/reify-compiler/src/functions.rs::compile_field`.
    /// Replaces canonical message:
    /// `"field '<name>' codomain mismatch: declared codomain '<C>', lambda body produces '<T>'"`.
    ///
    /// Emitted when the inferred type of an `analytical` lambda body does not
    /// implicitly convert to the declared codomain type. The human-readable
    /// mnemonic used in PRD prose is `E_FIELD_CODOMAIN_MISMATCH`.
    FieldCodomainMismatch,
    /// Origin: `crates/reify-compiler/src/functions.rs::compile_function`.
    ///
    /// Canonical message form:
    /// `"function '<fn>' param '<p>' default type mismatch: declared param type '<P>', default expression produces '<D>'"`.
    ///
    /// Emitted when the compiled default expression for a function parameter has a
    /// `result_type` that does not exactly equal the resolved parameter type. The check
    /// uses strict equality (matching the policy used by `resolve_function_overload` and
    /// `try_default_padding`'s prefix check) rather than bidirectional `type_compatible`.
    /// The diagnostic is anchored to the default expression's span so the user sees the
    /// offending literal or sub-expression, not just the param declaration.
    ///
    /// The human-readable mnemonic used in task prose is `E_FN_PARAM_DEFAULT_TYPE_MISMATCH`.
    FnParamDefaultTypeMismatch,
    /// Origin: `crates/reify-compiler/src/fn_return_check.rs::reconcile_fn_return`.
    ///
    /// Canonical message form:
    /// `"function '<fn>' declares return type `<D>` but its body produces `<B>`"`.
    ///
    /// Emitted when a fn's EXPLICIT return annotation resolves to an `Int`/`Scalar{..}`
    /// type that the compiled body's result type is not `type_compatible` with. Call
    /// sites type the result from the signature, and evaluation returns the body value
    /// unconverted, so the two must agree. Labels anchor the return annotation and the
    /// body's result expression.
    ///
    /// Severity comes from `FN_RETURN_RECONCILE_SEVERITY`: `Warning` during the
    /// warn-mode phase; the promotion to `Error` is #7007.
    ///
    /// The human-readable mnemonic used in task prose is `E_FN_RETURN_TYPE_MISMATCH`.
    FnReturnTypeMismatch,
    /// Origin: `crates/reify-compiler/src/fn_return_check.rs` (`reconcile_fn_return`
    /// and `require_bodyless_return_annotation`).
    ///
    /// Canonical message form:
    /// `"function '<fn>' has no return type annotation, so callers type its result as `Real`, but its body produces `<B>`; annotate its return type"`.
    ///
    /// Emitted when a fn has NO return annotation and either (a) its body's type
    /// contradicts the `Real` the signature defaults to (call sites type from that
    /// default), or (b) it is a bodyless required trait assoc fn, which has no body
    /// that could ever reconcile it.
    ///
    /// Severity comes from `FN_RETURN_RECONCILE_SEVERITY`: `Warning` during the
    /// warn-mode phase; the promotion to `Error` is #7007.
    ///
    /// The human-readable mnemonic used in task prose is `E_FN_RETURN_TYPE_UNANNOTATED`.
    FnReturnTypeUnannotated,
    /// Origin: `crates/reify-compiler/src/entity.rs::check_param_default_type`.
    ///
    /// Canonical message form:
    /// `"parameter '<name>' declared `<declared>` but its initializer evaluates to `<init>`; declared type and initializer dimension must agree"`.
    ///
    /// Emitted when a structure `param` has an explicit type annotation whose
    /// dimension is incompatible with the compiled initializer's `result_type`.
    /// The check uses bidirectional `type_compatible` (Int→Real widening; `Type::Error`
    /// anti-cascade wildcard) and is restricted to scalar-comparable declared types
    /// (`Real | Int | Scalar{..}`). The diagnostic is anchored at `param.span` so
    /// the user sees the offending declaration, not a downstream consumer.
    ///
    /// The human-readable mnemonic used in task prose is `E_PARAM_DEFAULT_TYPE_MISMATCH`.
    ParamDefaultTypeMismatch,
    /// Origin: `crates/reify-compiler/src/expr.rs` — the `ListLiteral`, `SetLiteral`,
    /// and `MapLiteral` arms of `compile_expr_guarded_with_expected`.
    ///
    /// Canonical message form:
    /// `"<kind> literal cannot satisfy annotation `<annotation>`"`.
    ///
    /// Emitted as a `Severity::Error` when a collection literal's kind (list/set/map)
    /// does not match the kind of a present expected type (e.g. a list literal `[]`
    /// against an annotation of `Set<Length>` or `Length`). The check fires at
    /// let-binding position in β (#4702) and at call-argument position in δ (#4704).
    /// The literal retains its natural bottom-up element type — no `Type::Error` poison
    /// is injected (mirrors the `ParamDefaultTypeMismatch` precedent). The diagnostic
    /// is anchored at the literal's span.
    ///
    /// The PRD-prose mnemonic for this code is `E_COLLECTION_LITERAL_KIND_MISMATCH`.
    CollectionLiteralKindMismatch,
    /// Origin: `crates/reify-compiler/src/entity.rs::check_let_annotation_type`.
    ///
    /// Canonical message form:
    /// `"let binding '<name>' declared `<declared>` but its initializer evaluates to `<init>`; declared type and initializer type must agree"`.
    ///
    /// Emitted when a structure `let` binding has an explicit type annotation that is
    /// incompatible with the compiled initializer's `result_type`. This is the let
    /// analogue of `ParamDefaultTypeMismatch` (#4318). The check uses bidirectional
    /// `type_compatible` (Int→Real widening; `Type::Error` anti-cascade wildcard) and is
    /// restricted to scalar-comparable declared types (`Int | Scalar{..}`). Collection-literal
    /// RHS is excluded (β/#4702 owns collection-literal-vs-annotation via
    /// `CollectionLiteralKindMismatch`). The check engages only when the let annotation
    /// resolves successfully. The diagnostic is anchored at `let_decl.span` so the user
    /// sees the offending declaration, not a downstream consumer.
    ///
    /// Fired at two sites: (1) structure-body let (entity.rs ~1916) and (2) port-member
    /// let (entity.rs ~2810). NOT fired at trait-default-injected lets (those use
    /// `TypeMismatchForTraitMember`).
    ///
    /// The PRD-prose mnemonic for this code is `E_LET_ANNOTATION_TYPE_MISMATCH`.
    LetAnnotationTypeMismatch,
    /// Origin: `crates/reify-compiler/src/compile_builder/dot_chain_lint.rs`.
    /// Emitted as a Warning when a left-associative `MemberAccess` chain in
    /// the parsed AST exceeds the configured depth threshold (currently
    /// `DEEP_DOT_CHAIN_THRESHOLD = 4`). Implements spec §5.7's
    /// "deep dot-chain" lint: counts `.field` hops only, treats
    /// `IndexAccess`/`FunctionCall`/`EnumAccess` and any other
    /// non-`MemberAccess` expression as a fresh chain root.
    DeepDotChain,
    /// Origin: `crates/reify-expr/src/interp.rs`.
    /// Emitted as a Warning when an interpolation call selects
    /// `InterpolationMethod::Rbf` or `InterpolationMethod::Kriging`, both of
    /// which are deferred to post-v0.1. The call falls back to
    /// `InterpolationMethod::Linear` and emits a single diagnostic of the form:
    ///
    /// `"interpolation method '<RBF|Kriging>' is deferred to post-v0.1; falling back to Linear"`.
    ///
    /// The PRD-prose mnemonic for this code is `W_INTERPOLATION_DEFERRED`.
    InterpolationDeferred,
    /// Origin: `crates/reify-expr/src/lib.rs::eval_from_samples`.
    /// Canonical message form:
    /// `"from_samples: interpolation method '<variant>' is not supported by from_samples \
    ///  (supported: Linear, NearestNeighbor, Cubic)"`.
    ///
    /// Emitted when the `method` argument to `from_samples(points, values, method)` is a
    /// `Value::Enum { type_name: "InterpolationMethod", .. }` variant that `from_samples`
    /// does not support. Currently fires for `"RBF"` and `"Kriging"` (and any
    /// unrecognized variant). These are HARD errors in `from_samples` — unlike
    /// `interp::resolve_method`, which falls back to Linear with a Warning. The builtin
    /// returns `Value::Undef` when this code fires.
    ///
    /// The PRD-prose mnemonic is `E_INTERP_METHOD_UNSUPPORTED`. Severity is `Error`.
    InterpMethodUnsupported,
    /// Origin: `crates/reify-compiler/src/expr.rs` (binary-op `Add`/`Sub` site and
    ///          range-bounds site), via `crates/reify-compiler/src/type_compat::format_dimension_mismatch_diagnostic`.
    /// Canonical message form: `"dimension mismatch in {op}: {left} vs {right}"`.
    ///
    /// Emitted when two `Type::Scalar` operands carry different, incompatible
    /// dimensions (e.g. Money vs Force). The diagnostic may carry an optional
    /// secondary label naming the canonical dimensions when both are known
    /// (e.g. `"Money and Force are different dimensions and cannot be combined directly"`).
    DimensionMismatch,
    /// Origin: `crates/reify-compiler/src/type_resolution.rs`
    ///          (`resolve_type_expr_with_aliases_kinded`, bare-Scalar guard, task 4375 γ).
    /// Canonical message form:
    /// `"bare \`Scalar\` is not a valid type: write \`Scalar<Q>\` or a named dimension like \`Length\`"`.
    ///
    /// Emitted as `Severity::Error` when the resolver encounters the unparameterized
    /// identifier `Scalar` (i.e. `type_args.is_empty()`) at a type-expression position.
    /// The guard returns `Some(Type::Error)` (poison sentinel) so callers suppress their
    /// generic `UnresolvedType` cascade — the user sees exactly one clean E_BARE_SCALAR
    /// diagnostic rather than two cascaded errors.
    ///
    /// Note: `Scalar<Q>` with valid or invalid type args is **not** covered by this code —
    /// `Scalar<Length>` is fine; `Scalar<NotADimension>` surfaces a precise dimension error
    /// emitted by the parameterized-builtin path. The `type_args.is_empty()` guard enforces
    /// the distinction.
    ///
    /// PRD mnemonic: `E_BARE_SCALAR`. See `docs/prds/v0_6/real-dimensionless-unification.md`.
    BareScalarType,
    /// Origin: `crates/reify-compiler/src/compile_builder/shadow_lint.rs`.
    /// Emitted as a Warning when a child-scope binder (e.g. lambda parameter,
    /// quantifier-bound variable) uses the same name as a name visible from an
    /// enclosing parent scope.
    ///
    /// Canonical message form:
    /// `"declaration of '<name>' shadows enclosing declaration"`.
    ///
    /// Two labels accompany the warning: the child binder site
    /// (`"shadows the enclosing declaration"`) and the original parent decl site
    /// (`"originally declared here"`). The PRD-prose mnemonic for this code is
    /// `W_SHADOW`. See `docs/prds/shadowing-warning.md` and spec §8.5.
    Shadowing,
    /// Origin: `crates/reify-compiler/src/compile_builder/stdlib_shadow_lint.rs`.
    /// Emitted once per `(kind, name)` when a module's own definition wins a
    /// name that a std module also defines in the same kind (enum, structure or
    /// occurrence, trait, function signature, type alias, constraint def,
    /// purpose). The local definition binds; this reports the shadowing.
    ///
    /// Canonical message form:
    /// `"<kind> '<name>' in module '<local module>' shadows '<name>' from std module '<std module>'; the local definition wins"`.
    ///
    /// Two labels: the local declaration (primary) and the prelude sentinel
    /// span (`"defined in std module '<std module>'"`).
    ///
    /// Severity is `Error` when the shadowed std module is one the module
    /// chose (a declared import, or one such an import re-exports) and the
    /// module is a user module: D-2 stage 2, landed by stdlib-namespace κ
    /// #5503 (PRD `docs/prds/v0_6/stdlib-namespace.md` D-2). It is `Warning`
    /// under the ambient whole-stdlib compile, where no std name was chosen.
    /// The PRD-prose mnemonic for this code is `W_STDLIB_NAME_SHADOWED`.
    StdlibNameShadowed,
    /// Origin: `crates/reify-compiler/src/import_headers/fixit.rs`
    /// (`std_import_fixits`), attached to every user module a strict program
    /// compile compiles (stdlib-namespace NS-V2, PRD
    /// `docs/prds/v0_6/stdlib-namespace.md` §3.2).
    /// Emitted once per written name that only std modules define when none of
    /// those modules is visible: the module neither imports one of them nor
    /// imports a module that re-exports one through `pub import`.
    ///
    /// Canonical message form, for one defining module:
    /// `"'<name>' is defined in <module>, which this module does not import; add `import <module>`[ or `import std.prelude`]"`;
    /// for several: `"'<name>' is defined in <m1>, … and <mN>, none of which this module imports; add `import <m1>`, … or `import <mN>`"`.
    /// Either ends with `"; a #cfg-gated import that would make it visible is not in effect under the active cfg"`
    /// when the module declares such an import.
    ///
    /// One label: the name's first written occurrence (primary).
    ///
    /// `candidates` lists the import paths as independent pick-one
    /// alternatives, each of which makes the name visible: the defining std
    /// module(s) first, in path order, then `std.prelude` last, present only
    /// when the facade's re-export closure holds one of them. This is the
    /// payload an LSP auto-import action reads (PRD §9).
    ///
    /// Severity is `Error`. The PRD-prose mnemonic for this code is
    /// `E_STD_NAME_NOT_IMPORTED`.
    StdNameNotImported,
    /// Origin: `crates/reify-compiler/src/module_dag.rs`
    /// (`unknown_std_module_diag`), raised when a strict program compile
    /// follows a `std.*` import the embedded stdlib has no module for
    /// (stdlib-namespace κ #5503). It surfaces on the program entry like any
    /// other failed import.
    ///
    /// Canonical message form:
    /// `"unknown std module '<path>': the standard library has no module at that path"`.
    /// Embedded-only resolution reads no file, so the message names no
    /// filesystem path.
    ///
    /// No labels. Severity is `Error`. The PRD-prose mnemonic for this code is
    /// `E_UNKNOWN_STD_MODULE`.
    UnknownStdModule,
    /// Origin: `crates/reify-compiler/src/module_dag.rs`
    /// (`bare_std_import_diag`), raised when a module compile follows a bare
    /// `import std` (stdlib-namespace §10 Q3, decided in κ #5503: explicit is
    /// the point, and an alias of `std` to the facade would be a second
    /// spelling of `std.prelude`). It surfaces on the program entry like any
    /// other failed import; a cfg-gated-out `import std` never reaches it.
    ///
    /// Canonical message form:
    /// `"bare `import std` is not allowed; write `import std.prelude` for the curated core, or import the `std.*` module that defines a name"`,
    /// prefixed `"in imported module '<key>' (<path>): "` when an import unit
    /// declares it.
    ///
    /// No labels. `candidates` is `["std.prelude"]`. Severity is `Error`. The
    /// PRD-prose mnemonic for this code is `E_BARE_STD_IMPORT`.
    BareStdImport,
    /// Origin: `crates/reify-compiler/src/name_env.rs` (`collision_warning`),
    /// raised by the compiler's prelude seeds of units
    /// (`compile_builder/units_phase.rs`) and pub type aliases
    /// (`PreludeContext`), and by the evaluator's resolution environment
    /// collision report (`reify_eval::DefEnv`).
    /// Emitted as a `Warning` when two modules a compile or program sees define
    /// one name in one kind: the first in precedence order binds and the other
    /// is shadowed (resolution-unification I6/D-6, stdlib-namespace NS-P1).
    ///
    /// Canonical message form:
    /// `"<kind> '<name>' declared in both '<winner module>' and '<shadowed module>'; first-wins: '<winner module>' binds"`.
    ///
    /// One label: the prelude sentinel span (`"definition collision"`).
    ///
    /// The PRD-prose mnemonic for this code is `W_DEFINITION_COLLISION`.
    DefinitionCollision,
    /// Origin: `crates/reify-compiler/src/entity.rs` (trait_bound iteration).
    /// Canonical message form:
    /// `"geometry trait '<TraitName>' on '<EntityName>' is treated as a user assertion; runtime conformance check is suppressed"`.
    ///
    /// Emitted as a `Warning` once per `(structure_def, geometry_marker_bound)` pair
    /// when a structure (or occurrence) explicitly declares one of the seven stdlib
    /// geometry-conformance marker traits (`Bounded`, `Closed`, `Manifold`,
    /// `Orientable`, `Convex`, `Connected`, `Watertight`) in its `trait_bounds`
    /// list. The declaration is treated as a user assertion that bypasses any future
    /// runtime conformance check (PRD tasks 4/5 — OCCT BRepCheck hook — are not
    /// yet wired; today the warning is the only observable effect).
    ///
    /// Detection is name-based against the canonical seven (case-sensitive) — see
    /// [`crates/reify-compiler/src/geometry_traits.rs`]'s
    /// `is_geometry_marker_trait` helper and the design decision in task 2321.
    ///
    /// The PRD-prose mnemonic for this code is `W_TRAIT_USER_ASSERTED`
    /// (see `docs/prds/geometry-traits.md` §"Scope" point 5).
    TraitUserAsserted,
    /// Emitted as a `Warning` by the `LeafQuery::Named` arm in
    /// `crates/reify-eval/src/topology_selectors.rs`: persistent-naming-v2
    /// name→handle resolution is not yet wired up, so a named topology
    /// selector resolves to the empty selection rather than panicking.
    ///
    /// Canonical message form:
    /// `"named topology selectors are not yet resolvable (persistent naming
    /// v2); selector resolved to empty"`.
    ///
    /// The PRD-prose mnemonic for this code is `W_TOPOLOGY_TAG_STALE`
    /// (see `docs/prds/topology-selectors.md` task 6).
    TopologyTagStale,
    /// Origin: `crates/reify-compiler/src/units.rs` (`selector_composition_result_type`),
    /// called from `crates/reify-compiler/src/expr.rs` (selector-composition ladder arm).
    /// Emitted as an `Error` when a selector composition (`union`/`intersect`/`difference`)
    /// violates the K1 kind-closure invariant (all operands must share the same
    /// `SelectorKind`).
    ///
    /// Two message variants are emitted under this code (distinguished by message text):
    ///
    /// 1. **Mixed-kind composition** — all operands are selectors but of different kinds
    ///    (e.g. `Face` and `Edge`):
    ///    `"selector composition kind mismatch: cannot compose <KindA> and <KindB>"`
    ///    Label at the composition call site: `"mixed-kind selector composition"`.
    ///
    /// 2. **Non-selector operand mixed with selectors** — at least one operand is not a
    ///    `Type::Selector` at all (e.g. `union(faces(b), box(…))`):
    ///    `"selector composition requires all operands to be selectors; N non-selector \
    ///     operand(s) found"`
    ///    Label at the composition call site: `"non-selector operand in selector composition"`.
    ///
    /// Exactly one diagnostic is emitted per composition call site in both cases; the
    /// result type is inferred as `Type::Selector(first_kind)` for downstream anti-cascade.
    ///
    /// The PRD-prose mnemonic for this code is `E_SELECTOR_KIND_MISMATCH`
    /// (see `docs/prds/topology-selector-value-type.md` §11.2).
    SelectorKindMismatch,
    /// Origin: `crates/reify-compiler/src/expr.rs`, the
    /// `OverloadResolution::NoMatch` arm (task 5476).
    /// Emitted as `Severity::Error` when user functions with the called name exist
    /// but none of their signatures accepts the argument types at the call site.
    ///
    /// Canonical message form:
    /// `"no matching overload for {name}({arg_types}), candidates: {candidate_sigs}"`
    /// Label at the call span: `"no matching overload"`.
    ///
    /// The diagnostic is pushed through `make_poison_literal`, so the call's result
    /// type becomes a poison sentinel — the anti-cascade contract from
    /// tasks 448/1912/1921 that stops one bad call from spraying follow-on errors.
    ///
    /// **Non-clobber rule.** This code tags only the GENERAL no-match case. When
    /// `coerce::is_selector_kind_mismatch_nomatch` holds — i.e. the no-match is
    /// specifically a wrong-kind `Selector`→`Selector` param mismatch — the
    /// diagnostic keeps [`DiagnosticCode::SelectorKindMismatch`] instead, so the
    /// composition path (BT1, `units.rs`) and the param-binding path (BT6) report
    /// the same code (task 4581 / esc-4120-17). Message and label are identical in
    /// both branches; only the code differs.
    ///
    /// The PRD-prose mnemonic for this code is `E_NO_MATCHING_OVERLOAD`
    /// (severity convention: `E_*` → `Error`); see
    /// `docs/prds/v0_6/placeholder-type-eradication-ratchet.md` §3.3 / INV-SF-6.
    NoMatchingOverload,
    /// Origin: `crates/reify-compiler/src/builtin_signatures.rs` (task 4493,
    /// type-hygiene ζ).
    /// Emitted as `Severity::Error` when a call site passes a statically-known
    /// argument whose type is a DEFINITE mismatch with the builtin's expected
    /// dimensioned-scalar arg type.
    ///
    /// Canonical message form:
    /// `"{builtin}: {arg_name} argument expects {type_name}, got {actual}"`
    ///
    /// where:
    /// - `{builtin}` — the builtin function name (e.g., `"moment_of_inertia"`).
    /// - `{arg_name}` — the parameter name (e.g., `"density"`, `"tol"`, `"h"`).
    /// - `{type_name}` — the expected physical quantity name (e.g., `"Density"`,
    ///   `"Angle"`, `"Length"`), mirroring the γ runtime `ArgRejection::message`
    ///   wording so compile-time and runtime diagnostics read consistently.
    /// - `{actual}` — the actual resolved argument type (`Type::Display`), e.g.,
    ///   `"Real"` for a bare `7850.0`, `"Bool"` for a boolean, `"Scalar[m]"` for
    ///   a length scalar.
    ///
    /// Distinct from [`DimensionMismatch`] (which has Add/Sub-specific semantics)
    /// and [`SelectorKindMismatch`] (selector-composition invariant): minted as a
    /// dedicated code because the builtin-arg mismatch can be a *kind* mismatch
    /// (e.g., `Bool` where `Density` is expected), not only a dimension mismatch,
    /// and because it names the builtin's parameter contract rather than an
    /// operator-level invariant — following the `SelectorKindMismatch` minting
    /// precedent (diagnostics.rs §"minting rationale").
    ///
    /// Gradualism (PRD decision 6): `Type::Error` (poison) and `Type::TypeParam`
    /// (unresolved generic) are silently skipped; only concrete types fire.
    ///
    /// The PRD-prose mnemonic for this code is `E_ARG_TYPE_MISMATCH`
    /// (see `docs/prds/type-hygiene.md` ζ §"Compile-time arg-type guard").
    ArgTypeMismatch,
    /// Origin: `crates/reify-compiler/src/expr.rs` (the `StructureInstanceCtor`
    /// by-name binder reached from the `ExprKind::FunctionCall` arm; task 5303,
    /// struct-ctor-conformance ε).
    /// Emitted when a structure-constructor call supplies a NAMED argument whose
    /// name matches no DECLARED parameter of the target structure — the site that
    /// previously appended the argument leniently as `__arg{i}` with no
    /// diagnostic at all.
    ///
    /// The suppressing predicate is the structure's `Param` PLUS `Auto { .. }`
    /// value cells, at any visibility — the same externally-settable member-set
    /// predicate used by `crates/reify-compiler/src/connect.rs` and
    /// `crates/reify-compiler/src/traits.rs`. `param x : T = auto` / `auto(free)`
    /// lowers to `ValueCellKind::Auto { free }`, so a named argument for an
    /// `auto`-declared param is NOT an unknown field: it names a parameter the
    /// author visibly wrote. (Counting only `Param` cells made this code assert
    /// the opposite of the source on every auto-param structure.)
    ///
    /// That set is deliberately WIDER than the declared-parameter set, and is not
    /// a claim about what a param is. `let m : T = auto` inside a structure lowers
    /// to the SAME `Auto` cell as an auto param, and today's IR carries no
    /// discriminator — so this code counts every `Auto` cell as possibly-declared
    /// and stays SILENT on a named argument that targets one. Over-inclusion here
    /// can only cost a diagnostic; it can never make this code state a falsehood,
    /// which is the one failure mode it must not have. A named argument targeting
    /// an auto LET is therefore leniently accepted, not diagnosed — the residual
    /// `Auto`-slot binding gap is owned by #6705; the IR change that would make
    /// the origin knowable is tracked by its own follow-up task. Contrast
    /// [`Self::CtorArity`], which must print a NUMBER and so uses the narrower
    /// visibility-keyed view.
    ///
    /// The lenient `__arg{i}` push is deliberately NOT gated by that predicate —
    /// it keys off the positionally-bindable slot set, as it always did — so the
    /// emitted IR is byte-for-byte the same whether or not this diagnostic fires.
    ///
    /// Canonical message form:
    /// `"E_CTOR_UNKNOWN_FIELD: unknown named argument '{field}' in call to
    /// '{Ctor}'; '{Ctor}' has no parameter with that name"`
    ///
    /// The `E_CTOR_UNKNOWN_FIELD: ` prefix is part of the message because
    /// `reify check` renders `{severity}: {message}` and never prints the
    /// `DiagnosticCode`; the prefix is what makes the mnemonic observable at the
    /// CLI (in-file emit-site precedent: `E_FALLBACK_TYPE: ` / `E_PRIV_MEMBER_ACCESS`).
    /// The label sits at the offending argument's own span (PRD §6 C3), reading
    /// `"unknown named argument"`.
    ///
    /// Multiplicity: exactly ONE diagnostic per unknown named argument (an
    /// unknown field name is a per-argument author error and each typo needs its
    /// own span to be actionable), satisfying PRD §6 C2(ii) "at most one
    /// diagnostic per (arg, fact)". A duplicate of a *known* parameter is NOT an
    /// unknown field and keeps its own pre-existing duplicate-named-arg Error.
    ///
    /// Severity: emitted at the task-5302 `CTOR_FIELD_CONFORMANCE_SEVERITY` knob
    /// (`crates/reify-compiler/src/conformance/mod.rs`) — **Warning at ε, Error
    /// at δ**. The emit site never hard-codes a severity, so δ stays a literal
    /// one-const flip. PRD §6 C2(i) type anti-cascade deliberately does NOT gate
    /// this code: an unknown field name is a structural fact decidable without
    /// reference to any argument's type, so a poisoned argument must not suppress
    /// it (the typo often *caused* the downstream type error).
    ///
    /// Distinct from [`Self::ArgTypeMismatch`] (and not folded into it): that code
    /// reports an expected-vs-found TYPE for an argument that legitimately binds
    /// to a parameter, whereas here the named parameter does not exist at all —
    /// there is no expected type to report, and the fix is a rename rather than a
    /// value change. Minting a dedicated code (following the `SelectorKindMismatch`
    /// minting precedent) lets the β corpus survey and the δ flip count
    /// structural author errors separately from type errors.
    ///
    /// The PRD-prose mnemonic for this code is `E_CTOR_UNKNOWN_FIELD`
    /// (see `docs/prds/struct-ctor-field-type-conformance.md` §7 row 11).
    CtorUnknownField,
    /// Origin: `crates/reify-compiler/src/expr.rs` (the `StructureInstanceCtor`
    /// by-name binder reached from the `ExprKind::FunctionCall` arm; task 5303,
    /// struct-ctor-conformance ε).
    /// Emitted when a structure-constructor call supplies more arguments than the
    /// target structure DECLARES parameters, and at least one positional argument
    /// found no slot — the site that previously appended each surplus argument
    /// leniently as `__arg{call_idx}` with no diagnostic at all.
    ///
    /// Canonical message form:
    /// `"E_CTOR_ARITY: {Ctor}() expects at most {ndeclared} {argument|arguments},
    /// got {nargs}"`
    ///
    /// `{ndeclared}` is the DECLARED parameter count — every `Param` cell, plus
    /// each `Auto { .. }` cell whose `visibility` is `Public` — and the
    /// singular/plural noun keys off that same count. It is deliberately not the
    /// count of positionally-bindable slots: reporting the slot count made this
    /// message state a ceiling the source contradicts (`expects at most 1
    /// argument` on a structure declaring two, one of them `auto`).
    ///
    /// The visibility conjunct is what keeps an auto LET out of the ceiling.
    /// `let m : T = auto` lowers to the SAME `ValueCellKind::Auto { free }` cell
    /// as `param m : T = auto`, so counting every `Auto` cell inflated the ceiling
    /// into a second false-message class — `expects at most 2 arguments` on a
    /// structure declaring ONE param beside an auto let — and silenced the
    /// param-less case outright. A param defaults to `Public`, a let to `Private`,
    /// so visibility separates them for every shape in the corpus. It is a
    /// heuristic, not a proof: `priv param x : T = auto` is read as a let and
    /// understates the ceiling by one. No predicate over today's IR can be right
    /// for both — the cells are byte-identical — and `priv`'s own meaning favours
    /// this reading, since a private member is not part of the constructor's
    /// externally-settable surface. Carrying the origin explicitly in the IR (a
    /// `from_param` discriminant on the `Auto` variant, or a declared-param name
    /// list on `TopologyTemplate`) is what removes the ambiguity, and is tracked by
    /// its own follow-up task. Unlike [`Self::CtorUnknownField`], this code cannot
    /// simply widen its view: it prints the count, so an over-wide view is itself
    /// a false statement.
    ///
    /// Residual scope: a call whose argument count is WITHIN the declared count
    /// but which still overflows the positionally-bindable slots — because `auto`
    /// params are not positionally bindable today — is deliberately NOT diagnosed
    /// here. That is a binding defect, not an arity one (the surplus argument
    /// lands in a garbage `__arg{i}` member), and this code cannot state a true
    /// fact about it. It is owned by #6705.
    ///
    /// The `{argument|arguments}` noun and the `"expects … , got …"` shape are
    /// reused verbatim from `crates/reify-compiler/src/arg_check.rs` so ctor
    /// arity reads identically to builtin arity; the accompanying label text is
    /// that module's centralised `"wrong number of arguments"`. The
    /// `E_CTOR_ARITY: ` prefix is part of the message for the same CLI-visibility
    /// reason described on [`Self::CtorUnknownField`].
    ///
    /// Multiplicity: exactly ONE diagnostic per CALL SITE, anchored at the FIRST
    /// over-arity positional argument. Arity is a call-level fact — `W("a","b","c")`
    /// against a 1-param structure is one mistake, not three — matching every
    /// existing arity diagnostic in the repo (`arg_check.rs` emits one per call,
    /// never one per surplus argument).
    ///
    /// Severity: emitted at the task-5302 `CTOR_FIELD_CONFORMANCE_SEVERITY` knob
    /// (`crates/reify-compiler/src/conformance/mod.rs`) — **Warning at ε, Error
    /// at δ**, never a hard-coded severity, so δ stays a literal one-const flip.
    /// PRD §6 C2(i) type anti-cascade does NOT gate this code either: an argument
    /// count is decidable with no reference to any argument's type.
    ///
    /// Distinct from [`Self::ArgTypeMismatch`]: a surplus positional argument has no
    /// parameter slot, hence no expected type to compare against — the fact
    /// reported is the call's shape, not a value's type. Distinct also from the
    /// `arg_check.rs` builtin arity errors, which are hard-coded `Severity::Error`
    /// for *builtin* calls; this code covers structure constructors and must move
    /// with the ctor-conformance knob.
    ///
    /// The PRD-prose mnemonic for this code is `E_CTOR_ARITY`
    /// (see `docs/prds/struct-ctor-field-type-conformance.md` §7 row 12).
    CtorArity,
    /// Origin: `crates/reify-eval/src/topology_attribute_resolver.rs::resolve_unique_by_attribute`.
    /// Emitted as a `Warning` when the v0.2 attribute-based selector resolver matches
    /// zero or multiple sub-shapes after a topology change (i.e. the unique-attribute
    /// invariant is violated for the supplied `AttributeQuery`), specifically for
    /// genuine-ambiguity outcomes (zero-match or mixed parent-keys).
    ///
    /// Canonical message form:
    ///   - `"topology-attribute selector matched <N> sub-shapes (expected exactly 1; topology may have changed)"`
    ///     — emitted on a zero-match miss or a multi-match where the matched
    ///     candidates have MIXED parent-keys (genuine ambiguity, e.g. label
    ///     collision across distinct features). Resolution outcome:
    ///     `AttributeResolution::Unresolved`.
    ///
    /// Two labels accompany the warning where information is available:
    ///   - a primary label at the selector call site (`"selector call"`); and
    ///   - (optionally, when an originating `source_span` becomes available on
    ///     `TopologyAttribute` in a later task) a secondary label at the
    ///     originating-feature span (`"feature originally produced here"`).
    ///
    /// Today only the primary label is emitted because `TopologyAttribute` carries
    /// no `source_span` field.
    ///
    /// Coexists with [`TopologyTagStale`] during the v0.1→v0.2 migration window
    /// (see PRD `docs/prds/v0_2/persistent-naming-v2.md`). Distinct codes let
    /// test assertions and downstream tooling distinguish a v0.1 selector failure
    /// from a v0.2 attribute-resolver failure during the migration window.
    ///
    /// The split-cluster sub-form (post-split-cluster outcome) has its own typed
    /// variant: see [`TopologyAttributeAmbiguousAfterSplit`]. The local-index
    /// reassignment sub-form (ordering-shuffle rebind, no split) likewise has
    /// its own typed variant: see [`TopologyAttributeLocalIndexReassigned`].
    ///
    /// The PRD-prose mnemonic for this code is `W_TOPOLOGY_ATTRIBUTE_STALE`.
    TopologyAttributeStale,
    /// Origin: `crates/reify-eval/src/topology_attribute_resolver.rs::emit_split_children_diagnostic`.
    ///
    /// Emitted as a `Warning` when the v0.2 attribute resolver encounters a
    /// multi-match where ALL matched candidates share the same parent-key
    /// (`feature_id`, `role`, `local_index`, `user_label`) and differ only in
    /// `mod_history` — the signature of a post-split cluster. Resolution outcome:
    /// `AttributeResolution::AmbiguousAfterSplit { children }`.
    ///
    /// Canonical message form:
    ///   `"topology-attribute selector matched <N> split children of the same parent (disambiguate via split_by(...) selector once vocabulary v2 lands)"`
    ///
    /// Per PRD `docs/prds/v0_2/persistent-naming-v2.md` line 64, the resolver
    /// surfaces the children set for user disambiguation rather than silently
    /// rebinding. This is the typed disambiguation of the post-split-cluster
    /// outcome introduced in task #2653, distinct from the genuine-ambiguity
    /// case which retains [`TopologyAttributeStale`].
    ///
    /// A primary label is emitted at the selector call site (`"selector call"`).
    ///
    /// The PRD-prose mnemonic for this code is `W_TOPOLOGY_ATTRIBUTE_AMBIGUOUS_AFTER_SPLIT`.
    TopologyAttributeAmbiguousAfterSplit,
    /// Origin: `crates/reify-eval/src/topology_attribute_propagation.rs::detect_local_index_reassignment_diagnostics`.
    ///
    /// **Construction-time fragility detection (interim implementation).** The
    /// PRD-prose intent (line 72) is "emit when an existing selector's resolved
    /// topology changes after an edit purely due to ordering shuffle". A strict
    /// reading of that prose requires a *prior-vs-current* comparison across two
    /// builds. The current emitter is a forward-looking *risk* detector:
    /// constructed at populator time, it fires when two `(feature_id, role)`-
    /// peer entries with DISTINCT `local_index` values have geometrically
    /// tied centroids within a kernel-epsilon tolerance — meaning the
    /// kernel's enumeration order is the only thing disambiguating which of
    /// the two distinct indices ends up assigned to which physical face, and
    /// a future edit could shuffle them. So the variant currently warns that
    /// resolution **may** shuffle under a future edit, not that it **did**
    /// shuffle since a prior build. Cross-build delta comparison is recorded
    /// as a deferred follow-up (see task #2654 design decisions); this
    /// variant doc-comment will be updated when that lands.
    ///
    /// **Equal-index peers are excluded (task #5196).** Peers that already
    /// share the same `local_index` have an identity key
    /// `(feature_id, role, local_index)` that already collides, so there is
    /// no enumeration-order disambiguation happening for them in the first
    /// place — `union_all` legitimately mass-produces equal indices since
    /// they are per-primitive-relative (PRD line 81 scopes the
    /// construction-order tiebreak to genuine geometric ties, not
    /// group-unique indices). Only near-coincident DISTINCT-index pairs are
    /// reported.
    ///
    /// Canonical message form (current construction-time emitter):
    ///   `"topology-attribute selector for (feature '<feature_id>', role '<role>') has geometrically tied local_index assignments at indices <i> and <j>; selector resolution may shuffle after edits"`
    ///
    /// Per PRD `docs/prds/v0_2/persistent-naming-v2.md` line 72 ("Diagnostic
    /// on local_index reassignment"), the system surfaces ordering-shuffle
    /// rebinds rather than silently re-resolving. Symmetric splits (e.g.
    /// fillet of a full circular edge) accept arbitrary tiebreak with this
    /// diagnostic per PRD line 66.
    ///
    /// A primary label is emitted at the realization's source span
    /// (`"realization producing geometrically tied attributes"`); detection
    /// runs at realization-construction time, before any selector resolution.
    ///
    /// Distinct from [`TopologyAttributeAmbiguousAfterSplit`] (which covers
    /// post-split clusters where `mod_history` lengthens) and from
    /// [`TopologyAttributeStale`] (which covers genuine ambiguity / zero-match).
    ///
    /// The PRD-prose mnemonic for this code is `W_TOPOLOGY_ATTRIBUTE_LOCAL_INDEX_REASSIGNED`.
    TopologyAttributeLocalIndexReassigned,
    /// Origin: `crates/reify-eval/src/engine_build.rs::execute_realization_ops`
    /// (accumulated per-op and flushed per-realization via
    /// `TopologyCorrespondenceDropTally`, task #5196 L4).
    ///
    /// Emitted as `Severity::Info` (task #5196; was `Severity::Warning` under
    /// task #4545) when a kernel history record reports a non-zero
    /// topology-correspondence-loss counter after a boolean, sweep, or
    /// local-feature operation. The following counters are covered:
    ///
    /// - `BooleanOpHistoryRecords::silent_drop_count` — a child subshape was
    ///   absent from the kernel's result correspondence map.
    /// - `SweepOpHistoryRecords::silent_drop_count` — same for sweep ops
    ///   (extrude / revolve / sweep).
    /// - `SweepOpHistoryRecords::unsynthesized_profile_edge_count` — a profile
    ///   edge produced no result-face correspondence record.
    /// - `SweepOpHistoryRecords::duplicate_parent_subshape_index_count` — a
    ///   generated-face correspondence record was dropped by dedup.
    /// - `LocalFeatureOpHistoryRecords::silent_drop_count` — same for fillet /
    ///   chamfer ops.
    ///
    /// All five counter kinds share this single code; the specific counter and
    /// count are named in the diagnostic message. The geometry is valid; only
    /// persistent-naming correspondence tracking is degraded.
    ///
    /// Canonical message form:
    /// `"topology correspondence dropped: {op_kind} {counter_name}={count} context={context}"`
    ///
    /// The PRD-prose mnemonic for this code is `W_TOPOLOGY_CORRESPONDENCE_DROPPED`.
    TopologyCorrespondenceDropped,
    /// Origin: `crates/reify-compiler/src/compile_builder/specialization_scope_check.rs`.
    ///
    /// Emitted as an `Error` when a `param`, `port`, or `sub` declaration appears
    /// directly inside a specialization-scope body (`sub name : T { … }`).
    /// Specialization scopes (spec §8.7) permit only `let`, `constraint`, `connect`,
    /// `chain`, and similar override/binding forms — they may not introduce new
    /// structural members.
    ///
    /// Canonical message form:
    /// `"'<kind>' declaration '<name>' is not permitted in a specialization scope (spec §8.7)"`
    /// where `<kind>` is one of `param`, `port`, or `sub`.
    ///
    /// A single label accompanies the error at the offending declaration's span:
    /// `"forbidden in specialization scope"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_SPECIALIZATION_FORBIDDEN_DECL`
    /// (see `docs/prds/specialization-scope.md` and spec §8.7).
    SpecializationForbiddenDecl,
    /// Origin: `crates/reify-compiler/src/auto_type_param.rs`
    /// (Phase A candidate enumeration — `enumerate_candidates`).
    ///
    /// Canonical message form:
    /// `"auto type parameter has more than 10 candidates satisfying bound '<TraitNames>'; first 10 alphabetically: <names>"`.
    ///
    /// Emitted as `Severity::Error` when the pool of in-scope structures
    /// satisfying an `auto: TraitName` bound exceeds the cap of 10. The
    /// diagnostic carries the alphabetically-first 10 FQNs both in the
    /// human-readable message and in the structured
    /// [`Diagnostic::candidates`] field, so LSP / MCP consumers can read
    /// the list without parsing message text.
    ///
    /// The PRD-prose mnemonic for this code is `E_AUTO_TYPE_PARAM_POOL_OVERFLOW`
    /// (see `docs/prds/auto-type-param-resolution.md` §"Phase A").
    AutoTypeParamPoolOverflow,
    /// Origin: `crates/reify-compiler/src/auto_type_param.rs`
    /// (Phase C selection logic — `select_candidate`).
    ///
    /// Canonical message form:
    /// `"auto type parameter has no feasible candidates for bound '<TraitNames>': <rejection_summary>"`
    /// where `<rejection_summary>` lists each rejected candidate paired with
    /// the violated constraint id(s) (e.g.,
    /// `"'X' rejected by constraint <id>, 'Y' rejected by constraint <id>"`).
    ///
    /// Emitted as `Severity::Error` when Phase B's
    /// [`crate::Satisfaction`]-based feasibility filter rejects every
    /// candidate produced by Phase A. The diagnostic carries the rejected
    /// candidate FQNs in the structured [`Diagnostic::candidates`] field
    /// (input order, alphabetical) so LSP / MCP consumers can read the
    /// list without parsing message text. A single label is attached at
    /// the `auto:` use-site span.
    ///
    /// The PRD-prose mnemonic for this code is `E_AUTO_TYPE_PARAM_NO_CANDIDATE`
    /// (see `docs/prds/auto-type-param-resolution.md` §"Phase C").
    ///
    /// **Multi-param cross-product no-feasible (v0.2 backtracking).** When
    /// `resolve_auto_type_params_with_backtracking` exhausts the cross-product
    /// DFS with `feasible_assignments.is_empty()` (the `0 =>` arm), it emits
    /// a richer message in place of the v0.1 zero-rejections form. Canonical
    /// template:
    ///
    /// ```text
    /// auto type-parameter cross-product search found no feasible assignment
    /// for parameters [<names>]: candidates per parameter: <T=N, U=M, …>;
    /// cross-product size: <total>; depth: <n> (max_depth = <m>);
    /// first-param prefix illustration: <T=fqn> (lex-first level-1 prefix;
    /// sub-tree size <count>; entire cross-product is infeasible — no
    /// specific conflict localized)
    /// ```
    ///
    /// The "first-param prefix illustration" is **NOT conflict
    /// localization** — backjumping (task 2660) guarantees the entire
    /// cross-product is infeasible whenever this arm fires, so every level-1
    /// prefix is identically "infeasible". The illustration is a fixed-shape
    /// labeling anchor (lex-first level-1 prefix), and the message wording
    /// explicitly tells the user no specific conflict was localized so the
    /// illustration is not mistaken for a help-channel signal. True
    /// conflict-localization work (inspecting rejected leaves' violated
    /// constraints) is intentionally deferred.
    ///
    /// The structured [`Diagnostic::candidates`] field carries the **prefix
    /// illustration's FQN list** in declared parameter order (length 1 for
    /// the level-1 prefix — every multi-param cross-product no-feasible
    /// diagnostic collapses to a level-1 prefix post-backjumping; see PRD
    /// `docs/prds/v0_2/auto-resolution-backtracking.md` §"Resolved design
    /// decisions"). The bare FQN goes through the structured field; the
    /// human-readable `T=fqn` rendering with param-name pairing lives in
    /// the message only — preserving the FQN-only invariant on `candidates`
    /// (see field doc-comment). A single label is attached on
    /// `params[0].use_site_span` (first-param anchoring convention shared
    /// with v0.1 BFS strict-Ambiguous and post-2659 cross-product
    /// Ambiguous). Mirrors the multi-param shape under `AutoTypeParamAmbiguous`
    /// — single code, two message forms (v0.1 single-param vs. v0.2
    /// cross-product). Emission site:
    /// `crates/reify-compiler/src/auto_type_param.rs::emit_no_feasible_cross_product_diagnostic`.
    AutoTypeParamNoCandidate,
    /// Origin: `crates/reify-compiler/src/auto_type_param.rs`
    /// (Phase C selection logic — `select_candidate`).
    ///
    /// Canonical message form:
    /// `"auto type parameter has multiple feasible candidates for bound '<TraitNames>': <names>; consider an explicit substitution like '<lex_first>' instead of 'auto:'"`.
    ///
    /// Emitted as `Severity::Error` when, under strict (`free = false`)
    /// resolution, Phase B yields ≥2 feasible candidates. The diagnostic
    /// carries every feasible FQN in the structured
    /// [`Diagnostic::candidates`] field (input/alphabetical order) and
    /// surfaces the lexicographically-first FQN as the suggested explicit
    /// substitution in the human-readable message. A single label is
    /// attached at the `auto:` use-site span.
    ///
    /// The PRD-prose mnemonic for this code is `E_AUTO_TYPE_PARAM_AMBIGUOUS`
    /// (see `docs/prds/auto-type-param-resolution.md` §"Phase C").
    ///
    /// **Multi-param cross-product Ambiguous (v0.2 backtracking).** When
    /// `resolve_auto_type_params_with_backtracking` finds ≥2 feasible
    /// cross-product assignments under strict mode, the structured
    /// [`Diagnostic::candidates`] field carries the **lex-first feasible
    /// cross-product leaf's FQN list** (in declared parameter order),
    /// NOT the per-leaf composite witness summaries. Per-leaf witnesses
    /// (e.g. `"T=ORingSeal,U=AirCooled"`) appear only in the
    /// human-readable [`Diagnostic::message`] field. This preserves the
    /// FQN-only invariant on `candidates` (see field doc-comment) so LSP
    /// quick-fixes can offer the lex-first leaf as a coherent explicit
    /// substitution. Task 2663 (search-failure diagnostic format)
    /// inherits this contract.
    AutoTypeParamAmbiguous,
    /// Origin: `crates/reify-compiler/src/auto_type_param.rs`
    /// (Phase C selection logic — `select_candidate`).
    ///
    /// Canonical message form:
    /// `"auto(free) type parameter has multiple feasible candidates for bound '<TraitNames>': <names>; selected lexicographically-first '<lex_first>'"`.
    ///
    /// Emitted as `Severity::Warning` when, under `auto(free)` resolution,
    /// Phase B yields ≥2 feasible candidates. The diagnostic carries every
    /// feasible FQN in the structured [`Diagnostic::candidates`] field
    /// (input/alphabetical order) and names the lexicographically-first
    /// FQN — which Phase C selects — in the human-readable message.
    /// A single label is attached at the `auto:` use-site span.
    ///
    /// Severity is `Warning` (not `Error`) because `auto(free)` semantics
    /// permit the compiler to choose: the warning surfaces the choice for
    /// auditability without blocking compilation. This is the load-bearing
    /// distinction from `AutoTypeParamAmbiguous`.
    ///
    /// The PRD-prose mnemonic for this code is `W_AUTO_TYPE_PARAM_NON_UNIQUE`
    /// (see `docs/prds/auto-type-param-resolution.md` §"Phase C").
    AutoTypeParamNonUnique,
    /// Origin: `crates/reify-compiler/src/auto_type_param.rs::resolve_auto_type_params_with_backtracking`.
    ///
    /// Canonical message form:
    /// `"auto type-parameter search exceeded depth bound: <N> auto-type-params declared, max_depth = <M>; falling back to per-parameter BFS (v0.1 algorithm). NOTE: the BFS fallback is sound - a jointly-infeasible assignment is rejected with a hard E_AUTO_TYPE_PARAM_BOUNDED_INFEASIBLE error (joint-recheck, #4434), so no wrong substitution is silently accepted - but BFS is less COMPLETE than the full DFS over the cross-product, so a feasible binding that DFS would find may be missed; raise the configured bound to recover completeness."`
    /// where `<N>` is `params.len()` and `<M>` is the configured `max_depth`.
    ///
    /// Emitted as `Severity::Warning` when the v0.2 DFS-over-cross-product
    /// algorithm receives more `auto:` type-parameters than the configured
    /// depth bound (`params.len() > max_depth`). The DFS falls back to the
    /// v0.1 per-parameter BFS (`resolve_auto_type_params`) immediately after
    /// emission, so the user always has a working compile — the warning is
    /// for auditability that the cross-product search did not run.
    ///
    /// Severity is `Warning` (not `Error`) because the fallback is
    /// functionally correct (BFS is sound, just less complete than DFS over
    /// the cross-product). The default `max_depth` is `6` per
    /// [`reify_config::DEFAULT_AUTO_TYPE_PARAM_MAX_DEPTH`]; a single label is
    /// attached at the first param's `auto:` use-site span.
    ///
    /// The PRD-prose mnemonic for this code is
    /// `W_AUTO_TYPE_PARAM_DEPTH_BOUND_EXCEEDED` (see
    /// `docs/prds/v0_2/auto-resolution-backtracking.md` §"Resolved design
    /// decisions").
    AutoTypeParamDepthBoundExceeded,
    /// Origin: `crates/reify-compiler/src/auto_type_param.rs::resolve_auto_type_params_with_backtracking`.
    ///
    /// Canonical message form:
    /// `"auto type-parameter cross-product search exceeded size cap: <N> auto-type-params declared (<P1>, <P2>, ...) with per-param candidate counts [<k1>, <k2>, ...] yielding cross-product size <S>, max_cross_product_size = <C>; falling back to per-parameter BFS (v0.1 algorithm). NOTE: the BFS fallback is sound - a jointly-infeasible assignment is rejected with a hard E_AUTO_TYPE_PARAM_BOUNDED_INFEASIBLE error (joint-recheck, #4434), so no wrong substitution is silently accepted - but BFS is less COMPLETE than the full DFS over the cross-product, so a feasible binding that DFS would find may be missed; raise the configured bound to recover completeness."`
    /// where `<N>` is `params.len()`, `<P*>` are the param names, `<k*>` are
    /// the per-param Phase A candidate counts, `<S>` is the computed
    /// cross-product size (`per_param_candidates.iter().map(|v| v.len()).fold(1, checked_mul)`),
    /// and `<C>` is the configured `max_cross_product_size`.
    ///
    /// Emitted as `Severity::Warning` when the v0.2 DFS-over-cross-product
    /// algorithm's per-param Phase A candidate enumeration completes
    /// successfully and the resulting cross-product size strictly exceeds
    /// the configured cap (`cross_product_size > max_cross_product_size`).
    /// The DFS falls back to the v0.1 per-parameter BFS
    /// (`resolve_auto_type_params`) immediately after emission, so the user
    /// always has a working compile — the warning is for auditability that
    /// the cross-product search did not run.
    ///
    /// Severity is `Warning` (not `Error`) because the fallback is
    /// functionally correct (BFS is sound, just less complete than DFS over
    /// the cross-product). The default `max_cross_product_size` is `100_000`
    /// per [`reify_config::DEFAULT_AUTO_TYPE_PARAM_MAX_CROSS_PRODUCT_SIZE`];
    /// a single label is attached at the first param's `auto:` use-site span
    /// (declared-order halt anchors on the first param — same convention as
    /// `AutoTypeParamDepthBoundExceeded`).
    ///
    /// The PRD-prose mnemonic for this code is
    /// `W_AUTO_TYPE_PARAM_CROSS_PRODUCT_SIZE_EXCEEDED` (see
    /// `docs/prds/v0_2/auto-resolution-backtracking.md` §"Resolved design
    /// decisions").
    AutoTypeParamCrossProductSizeExceeded,
    /// Origin: `crates/reify-compiler/src/auto_type_param.rs::emit_fallback_warning_and_delegate_to_bfs`.
    ///
    /// Canonical message form:
    /// `"auto type-parameter BFS fallback assignment is jointly infeasible:
    /// parameters [<names>] exceed <bound> (depth bound max_depth=<N>|cross-product
    /// cap max_cross_product_size=<C>); BFS assignment [<T=fqn>, …] violates
    /// constraint(s) [<id>, …] under joint check. No substitution produced."`
    ///
    /// Where:
    /// - `<names>` lists the `auto:` type-parameter names (declared order).
    /// - The `<bound>` clause identifies which fallback fired: either
    ///   `depth bound max_depth=<N>` (from `AutoTypeParamDepthBoundExceeded`)
    ///   or `cross-product cap max_cross_product_size=<C>` (from
    ///   `AutoTypeParamCrossProductSizeExceeded`) — derived from the `code`
    ///   argument passed to the helper.
    /// - `[<T=fqn>, …]` is the per-param assignment BFS returned.
    /// - `[<id>, …]` are the `ConstraintNodeId`s that returned `Violated`
    ///   in the single joint `check_constraints_leaf` call.
    ///
    /// Emitted as `Severity::Error` when:
    /// 1. The v0.2 DFS-over-cross-product falls back to v0.1 BFS (depth-bound
    ///    or cross-product-cap guard fires).
    /// 2. BFS returns a COMPLETE assignment (`substitution.len() == params.len()`).
    /// 3. The joint recheck (`check_constraints_leaf` with a full ValueMap seeded
    ///    from all candidates' literal defaults via `seed_candidate_value_map`)
    ///    finds at least one `Violated` constraint.
    ///
    /// On this path **no substitution is produced** for the declaration — the
    /// BFS assignment is discarded entirely because it is jointly infeasible.
    /// The caller returns a `MultiParamResolutionOutcome` with an empty
    /// `substitution`.  The Error is emitted INSTEAD of (not in addition to)
    /// the depth-bound/cap `Warning`.
    ///
    /// Severity is `Error` (not `Warning`) because the BFS assignment is
    /// unsound: accepting it would substitute a cross-product-infeasible
    /// combination into the parameterized template.  A Warning would
    /// mis-signal that compilation succeeded.
    ///
    /// The PRD-prose mnemonic for this code is
    /// `E_AUTO_TYPE_PARAM_BOUNDED_INFEASIBLE` (see
    /// `docs/prds/v0_3/auto-type-param-resolution-completion.md` §6.2).
    AutoTypeParamBoundedInfeasible,
    /// Origin: `crates/reify-compiler/src/compile_builder/auto_type_param_phase.rs`
    /// (monomorph-build pass, per-cell synthesis guard — task 4435 δ).
    ///
    /// Canonical message form:
    /// `"auto type parameter resolved candidate '<Candidate>' is not constructible: \
    ///   required parameter '<param>' has no default; cannot synthesize a zero-arg \
    ///   instance for 'param <member> : <T>'"`.
    ///
    /// Emitted as `Severity::Error` when the monomorph-build pass finds that a
    /// resolved candidate has ≥1 required (non-defaulted) `Param` cell.
    /// A zero-arg StructureInstanceCtor synthesized over such a candidate would
    /// produce a `Value::StructureInstance` silently missing the required field —
    /// a fake-completion trap.  The Error names the first missing param so the
    /// user can provide an explicit default or a zero-arg-constructible candidate.
    ///
    /// The cell's `default_expr` is left `None` (no synthesized ctor), preserving
    /// the existing `Value::Undef` fallthrough at `unfold.rs` for that cell.
    ///
    /// The PRD-prose mnemonic for this code is
    /// `E_AUTO_TYPE_PARAM_CANDIDATE_NOT_CONSTRUCTIBLE` (see
    /// `docs/prds/v0_3/auto-type-param-resolution-completion.md` §δ).
    AutoTypeParamCandidateNotConstructible,
    /// Origin: `crates/reify-compiler/src/auto_type_param.rs::emit_unevaluated_constraint_warnings`.
    ///
    /// Canonical message form (as emitted by `emit_unevaluated_constraint_warnings`):
    /// `"auto: constraint '{entity}[{idx}]' reads cell '{cell}' whose default is \
    ///   a computed expression not reducible at compile time; the cell is skipped \
    ///   by the literal-only seeder so the constraint evaluates to Indeterminate \
    ///   (W_AUTO_TYPE_PARAM_CONSTRAINT_UNEVALUATED — Gap-C, task #4616)"`.
    ///
    /// Where `{entity}[{idx}]` identifies the constraint (entity name + index
    /// within that entity) and `{cell}` is the member name of the skipped cell.
    ///
    /// Emitted as `Severity::Warning` when the template-side literal-only seeder
    /// (`seed_template_literal_params`) skips a cell whose `default_expr` is a
    /// computed (non-literal) expression (Gap C), and that cell is referenced by
    /// an `auto:` resolution constraint. Because the seeder leaves the cell
    /// unseeded, the constraint's evaluation is `Indeterminate` — treated as
    /// feasible by the resolver's monotonic design (arch §2.5: only `Violated`
    /// rejects a candidate) — so the constraint provides no filtering signal.
    /// The warning names the constraint and the computed-default cell so the
    /// user can inspect the precision loss without a selection-outcome change.
    ///
    /// Severity is `Warning` (not `Error`) because the monotonic feasibility
    /// rule keeps selection sound: `Indeterminate = feasible` never picks an
    /// infeasible candidate — it only loses precision. Invariant 3 (selection
    /// outcome unchanged) is preserved — the warning is informational.
    ///
    /// The PRD-prose mnemonic for this code is
    /// `W_AUTO_TYPE_PARAM_CONSTRAINT_UNEVALUATED`
    /// (see `docs/prds/v0_3/auto-type-param-constraint-seeding-gaps.md` §6).
    AutoTypeParamConstraintUnevaluated,
    /// Origin: `crates/reify-compiler/src/traits.rs::compile_purpose` (Let arm).
    ///
    /// Canonical message form:
    /// `"let bindings in purpose bodies are not yet supported: '<name>'"`.
    ///
    /// Emitted as `Severity::Error` when `compile_purpose` encounters a
    /// `MemberDecl::Let` inside a purpose body. This is an *unsupported-feature*
    /// error — `CompiledPurpose` has no storage for let expressions, and
    /// `activate_purpose` only injects constraints. Any constraint referencing a
    /// let-bound name would produce a `ValueCellId` with no backing node in the
    /// eval graph. This is therefore not a `DuplicateDecl` error.
    ///
    /// A single label accompanies the error at the offending `let` declaration's
    /// span: `"unsupported in purpose"`.
    ///
    /// Design rationale for coexistence with `Shadowing`: when a purpose-body `let`
    /// also shadows a purpose param, both diagnostics fire at the same span — see
    /// `shadowing_warning_tests.rs::purpose_body_let_shadow_coexists_with_unsupported_let_error_intentional`.
    PurposeLetUnsupported,
    /// Origin: `crates/reify-stdlib/src/mechanism.rs` (task 2528 — `mechanism().body(...)`
    /// builder). Originally reserved for a closed-chain detector that would reject
    /// mechanisms whose joint-parent graph has a conflict (joint J recorded with two
    /// different parents) or a cycle (DFS reaches J again before reaching the world
    /// sentinel).
    ///
    /// **v0.2: not currently emitted — see `docs/prds/v0_2/kinematic-constraints.md`.**
    /// Closed kinematic chains are no longer treated as errors: the v0.2 mechanism
    /// builder (task 2671) records each closing edge as a `loop_closure` constraint
    /// in the Mechanism Map's `loop_closures` field and continues normal construction.
    /// The Mechanism Map shape no longer carries `error`, `error_path1`, `error_path2`,
    /// or `error_message` fields for closed-chain detection — closed chains are valid
    /// v0.2 mechanisms.
    ///
    /// The PRD-prose mnemonic for this code is `E_KINEMATIC_CLOSED_CHAIN`
    /// (see `docs/prds/kinematic-constraints.md` task 3 and
    /// `docs/reify-stdlib-reference.md` §13.2).
    ///
    /// The variant is RESERVED for a hypothetical future use case — for example, a
    /// user-opt-in strict mode (e.g. a purpose annotation rejecting closed chains) or
    /// a downstream consumer that wants to surface closed-chain detection as a
    /// diagnostic — but is NOT currently emitted by any path in the v0.2 builder.
    /// Removing the variant would require a wider refactor across reify-types and
    /// any downstream tooling (LSP / MCP / IDE error UIs) that pattern-matches on
    /// it; out of scope for the v0.2 closed-chain → loop-closure migration.
    KinematicClosedChain,
    /// Origin: `crates/reify-stdlib/src/mechanism.rs` (task 2528 — `mechanism().body(...)`
    /// builder). Emitted when a `body()` call attaches a solid that is already recorded
    /// in the same Mechanism (detected by structural `Value::Eq`; the docs spec says
    /// referential identity — gap documented in mechanism.rs and tracked in task 2538).
    ///
    /// Canonical message form (sourced verbatim from the Map's `error_message` field,
    /// as produced by `make_duplicate_solid_error` in `mechanism.rs`):
    /// `"duplicate solid: solid value already attached to a body in this mechanism"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_MECHANISM_DUPLICATE_SOLID`
    /// (see `docs/prds/kinematic-constraints.md` task 3 and
    /// `docs/reify-stdlib-reference.md` §13.2).
    ///
    /// **Emitted** at the `reify-eval` eval boundary by
    /// `detect_mechanism_errors` in `engine_eval.rs` (task 4308), which scans
    /// the evaluated `ValueMap` for mechanism Maps carrying `error="duplicate_solid"`
    /// and maps each distinct errored Map to one `Severity::Error` diagnostic.
    /// Wired into both `Engine::eval` and `Engine::eval_cached` so the error
    /// surfaces on `reify check` (no kernel) and in the GUI diagnostics panel.
    MechanismDuplicateSolid,
    /// Origin (L1/eval): `crates/reify-stdlib/src/snapshot.rs` — `bind` arm
    /// guard (task 4309 α) and `crates/reify-stdlib/src/sweep.rs` — `dim` /
    /// `sweep` / `sweep_grid` arm guards (task 4309 α).
    /// Origin (L2/compile): `crates/reify-compiler` — DrivingJoint-bound
    /// enforcement (task γ; not yet landed).
    ///
    /// Canonical message form:
    /// `"non-driving joint passed to bind/dim/sweep: coupling and fixed joints \
    ///   have no free motion variable; use a driving joint (prismatic, revolute, \
    ///   cylindrical, planar, or spherical)"`.
    ///
    /// Emitted as a `Severity::Error` by `detect_nondriving_joint_errors` in
    /// `engine_eval.rs` (task 4309) when any top-level evaluated cell holds a
    /// `Value::Map` carrying `error = "nondriving_joint"`.  Wired into both
    /// `Engine::eval` and `Engine::eval_cached` so the diagnostic surfaces on
    /// `reify check` (no kernel) and in the GUI diagnostics panel.
    ///
    /// Per PRD D6: **one code, two emission sites** — L1 (eval, task α/4309)
    /// and L2 (compile, task γ/4310) share this same variant.
    ///   - L1: `detect_nondriving_joint_errors` in `engine_eval.rs` (task α) — landed
    ///   - L2: `check_expr_mechanism_joint_bound` in `conformance/mod.rs` (task γ) — **LANDED**
    ///
    /// The PRD-prose mnemonic for this code is `E_MECHANISM_NONDRIVING_JOINT`.
    MechanismNonDrivingJoint,
    /// Origin: `crates/reify-stdlib/src/loop_closure_solver.rs::solve_loop_closure_with_diagnostics`
    /// (task 2677 — PRD `docs/prds/v0_2/kinematic-constraints.md`
    /// §"Singularity, over/under-constraint diagnostics").
    ///
    /// Canonical message form:
    /// `"kinematic singularity detected: rank-deficient Jacobian; last-converged config returned"`.
    ///
    /// Emitted as a `Severity::Warning` when the loop-closure Newton solver
    /// returns [`NewtonOutcome::Singular`](../../reify_stdlib/loop_closure_solver/enum.NewtonOutcome.html#variant.Singular)
    /// (LDLᵀ pivot below `NewtonConfig::singularity_pivot_eps`).
    /// `LoopClosureReport::is_singular()` returns `true` (derived from `outcome`)
    /// and the `Singular` variant's `x` field carries the last-converged config
    /// the PRD requires the snapshot to surface.
    ///
    /// The PRD-prose mnemonic for this code is `W_KINEMATIC_SINGULARITY`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    ///
    /// Surfaced (task 3580 — GR-039 / cluster C-37): `snapshot()` routes each
    /// closed-chain loop's solve through `solve_loop_closure_with_diagnostics`
    /// and bakes an `is_singular = Value::Bool(true)` key onto the Snapshot
    /// Map whenever ≥1 loop's outcome is `Singular` (falling back to the
    /// plain `solve_loop_closure` for the FK outcome when the wrapper's
    /// over-constrained short-circuit fired, so low-DOF FK numerics are
    /// preserved — see `reify-stdlib::snapshot`'s solver-choice comment).
    /// Because `sweep()`/`sweep_grid()` delegate to `snapshot()` per grid
    /// tuple, the signal is available on both APIs. The engine-side
    /// `detect_kinematic_singularity` pass (`engine_eval.rs`) scans the
    /// evaluated `ValueMap` — recursing into `List<Snapshot>` for swept
    /// cells — and emits one `Severity::Warning` of this code per top-level
    /// cell containing a singular snapshot. Wired into both `Engine::eval`
    /// and `Engine::eval_cached`, outside the solver gate, so it surfaces on
    /// kernel-less `reify check` and in the GUI diagnostics panel.
    KinematicSingularity,
    /// Origin: `crates/reify-stdlib/src/loop_closure_solver.rs::solve_loop_closure_with_diagnostics`
    /// (task 2677 — PRD `docs/prds/v0_2/kinematic-constraints.md`
    /// §"Singularity, over/under-constraint diagnostics").
    ///
    /// Canonical message form:
    /// `"kinematic system over-constrained: <N> free DOFs vs 6 loop residuals"`.
    ///
    /// Emitted as a `Severity::Error` when a single-loop closure problem has
    /// fewer free DOFs than the 6-component twist residual (`free_b.len() < 6`).
    /// The wrapper short-circuits the Newton solve and returns
    /// `NewtonOutcome::NotConverged { x, residual_norm: f64::INFINITY }` —
    /// the diagnostic, not a plausible-looking config, is the user-facing
    /// signal of structural infeasibility.
    ///
    /// The PRD-prose mnemonic for this code is `E_KINEMATIC_OVERCONSTRAINED`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    ///
    /// Note (task 3580 — GR-039 / cluster C-37): remains reserved and is
    /// intentionally NOT surfaced from the `snapshot()`/`sweep()` path.
    /// `snapshot()` inspects `LoopClosureReport::diagnostics` only to detect
    /// this code — the trigger for its FK fallback to the plain
    /// `solve_loop_closure` (see `reify-stdlib::snapshot`'s solver-choice
    /// comment) — and then discards it. The wrapper's `free_dof_count < 6`
    /// pre-check is a false positive for sub-6 effective-DOF
    /// translational/planar loops, exactly the well-posed low-DOF closed
    /// chains the existing fixtures exercise, so surfacing this as an
    /// `Error` would break their `eval_errors.is_empty()` expectations.
    /// Principled surfacing pends the translational/rotational
    /// residual-subspace decomposition this task defers.
    KinematicOverconstrained,
    /// Origin: `crates/reify-stdlib/src/loop_closure_solver.rs::solve_loop_closure_with_diagnostics`
    /// (task 2677 — PRD `docs/prds/v0_2/kinematic-constraints.md`
    /// §"Singularity, over/under-constraint diagnostics").
    ///
    /// Canonical message form:
    /// `"kinematic system under-constrained: <N> free DOFs vs 6 loop residuals; consider adding an explicit binding"`.
    ///
    /// Emitted as a `Severity::Warning` when a single-loop closure problem has
    /// more free DOFs than the 6-component twist residual (`free_b.len() > 6`).
    /// The Newton solver still runs; the warning suggests an explicit binding.
    /// The "closest-to-previous config" semantics the PRD describes are
    /// realised by the caller's choice of
    /// [`StartStrategy::WarmStart`](../../reify_stdlib/loop_closure_solver/enum.StartStrategy.html#variant.WarmStart),
    /// not by extra logic in the wrapper.
    ///
    /// The PRD-prose mnemonic for this code is `W_KINEMATIC_UNDERCONSTRAINED`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    ///
    /// Note (task 3580 — GR-039 / cluster C-37): remains reserved and is
    /// intentionally NOT surfaced from the `snapshot()`/`sweep()` path, for
    /// the same reason as `KinematicOverconstrained`: the wrapper's
    /// `free_dof_count` vs. 6-component twist-count check is a false
    /// positive for sub-6 effective-DOF translational/planar loops (the
    /// well-posed low-DOF closed chains the existing fixtures exercise).
    /// Principled surfacing pends the translational/rotational
    /// residual-subspace decomposition this task defers.
    KinematicUnderconstrained,
    /// Origin: `crates/reify-eval/src/tolerance_promise.rs::imported_tolerance_promise_diagnostic`
    /// (task 2651 — PRD `docs/prds/v0_2/per-purpose-tolerance.md`
    /// §"Resolved design decisions" → "Imported geometry promise"; arch §10.4 / §14.5).
    ///
    /// Canonical message form:
    /// `"imported geometry '<input_template>' tolerance promise <promise_si>m is insufficient for downstream demand <demanded_si>m; proceeding with as-imported realization"`.
    ///
    /// Emitted as a `Severity::Warning` when the tolerance promise carried by an
    /// `Input` occurrence template (via its `param tolerance : Length = …`
    /// declaration) is strictly looser than the demanded tolerance computed by
    /// `Engine::demanded_tolerance_for_output` (output-bound + active-purpose
    /// combined under "tighter satisfies looser" min-fold). The runtime cannot
    /// verify the imported representation error for arbitrary STEP/STL input,
    /// so the contract is a *promise*: the runtime emits a warning (not an
    /// error) and proceeds with the as-imported realization. Users opt into
    /// explicit re-meshing/healing through a stdlib helper rather than the
    /// runtime silently doing it.
    ///
    /// The PRD-prose mnemonic for this code is `W_IMPORTED_TOLERANCE_INSUFFICIENT`
    /// (severity convention: `W_*` → Warning, `E_*` → Error). Mirrors the
    /// advisory-warning posture established by `FieldOutOfBounds`,
    /// `TraitUserAsserted`, and `TopologyTagStale`: downstream tooling that
    /// wants to surface these as harder failures can filter by code at the
    /// consumer side.
    ImportedTolerancePromiseInsufficient,
    /// Origin: `crates/reify-eval/src/tolerance_promise.rs::input_tolerance_promise_is_zero_diagnostic`
    /// (task 2833 — PRD `docs/prds/v0_2/per-purpose-tolerance.md`
    /// §"Resolved design decisions" → "Imported geometry promise").
    ///
    /// Canonical message form:
    /// `"imported geometry '<input_template>' carries a zero tolerance promise \
    /// (`tolerance = 0m`) but downstream demand is <demanded_str>; the zero promise \
    /// vacuously satisfies any non-negative demand, suppressing the \
    /// ImportedTolerancePromiseInsufficient warning. Omit the `tolerance` parameter \
    /// to opt out of making a promise."`.
    ///
    /// Emitted as a `Severity::Warning` by `Engine::check_imported_tolerance_promise`
    /// when the imported-geometry tolerance promise carried by an `Input` occurrence
    /// template is **exactly `0.0`** AND the demanded tolerance is **strictly positive**
    /// (`demanded > 0.0`). This surfaces the placeholder-default footgun where
    /// `param tolerance : Length = 0m` would otherwise silently disable the
    /// `ImportedTolerancePromiseInsufficient` warning via the strict-`<` rule
    /// (when `promise == 0.0`, `demanded < 0.0` is false for every `demanded >= 0.0`,
    /// so the insufficient branch never fires).
    ///
    /// The PRD-prose mnemonic for this code is `W_INPUT_TOLERANCE_PROMISE_IS_ZERO`
    /// (severity convention: `W_*` → Warning, `E_*` → Error). Mirrors the advisory-warning
    /// posture of `ImportedTolerancePromiseInsufficient` and `FieldOutOfBounds`:
    /// the realization proceeds; the warning gives the author visibility so they can
    /// either remove the `tolerance` parameter (the recommended opt-out — omitting
    /// it causes `extract_input_tolerance_promise` to return `None` via Gate 1, the
    /// same path as a missing binding) or replace `0m` with the true measured tolerance.
    InputTolerancePromiseIsZero,
    /// Origin: `crates/reify-eval/src/dispatcher.rs::long_chain_diagnostic`
    /// (task 2646 — PRDs `docs/prds/v0_2/multi-kernel.md`
    /// §"Resolved design decisions" → "Long-chain diagnostic" and
    /// `docs/prds/v0_2/per-purpose-tolerance.md`
    /// §"Resolved design decisions" → "Long-chain diagnostic gating").
    ///
    /// Canonical message form:
    /// `"long-chain realization (<N> stages, elapsed <ms>ms > <threshold_ms>ms): \
    /// <kernel_a>: <from>→<to> → <kernel_b>: <from>→<to> → … → <final_kernel>"`.
    ///
    /// Emitted as a `Severity::Warning` when the dispatcher selects a chain
    /// **longer than 2 conversion stages** (strict `>` 2 ⇒ ≥3 stages) AND
    /// elapsed realization wall time **exceeds the configured threshold**
    /// (strict `>`; default 500 ms, override via the `REIFY_LONG_CHAIN_THRESHOLD_MS`
    /// environment variable). Both gates must hold; short-chain pain is
    /// self-evident and a sub-threshold long chain is not user-visible budget
    /// pressure, so suppressing those cases is intentional ergonomics.
    ///
    /// The diagnostic NAMES THE CHAIN — each conversion stage's kernel and
    /// `from→to` repr transition, plus the final-stage kernel — so users can
    /// see exactly where the conversion budget is going (PRD: "names the
    /// chain so users can see budget pressure"). Strict-`>` gating mirrors
    /// the canonical decision in
    /// `reify_eval::tolerance_promise::is_promise_insufficient`
    /// (task 2651): boundary cases (exactly 2 stages, exactly 500 ms) do
    /// NOT warn — consistent with the "tighter satisfies looser" partial-order
    /// vocabulary throughout the tolerance subsystem. The link is rendered
    /// as plain code-formatted prose (not an intra-doc link) because
    /// `reify-types` is a *dependency* of `reify-eval`, not vice-versa, so
    /// rustdoc cannot resolve a real link in this direction.
    ///
    /// The PRD-prose mnemonic for this code is `W_LONG_CHAIN_REALIZATION`
    /// (severity convention: `W_*` → Warning, `E_*` → Error). Mirrors the
    /// advisory-warning posture established by
    /// `ImportedTolerancePromiseInsufficient`, `FieldOutOfBounds`, and
    /// `KinematicSingularity`: the realization completed; the user just
    /// deserves visibility into budget pressure. Downstream tooling that
    /// wants to surface this as a harder failure (e.g. CI gate) can filter
    /// by code at the consumer side.
    LongChainRealization,
    /// Origin: `crates/reify-eval/src/dispatcher.rs::no_kernel_chain_diagnostic`
    /// (task 3434 — PRD `docs/prds/v0_3/multi-kernel-phase-3.md` §8 task γ +
    /// §2 "failing closed is the failure mode").
    ///
    /// Canonical message form:
    /// `"no kernel chain found for op '<Operation:?>' to produce '<ReprKind:?>'; \
    /// available reprs: [<ReprKind:?>, ...]"`.
    ///
    /// Emitted as a `Severity::Error` when the multi-kernel dispatcher's BFS
    /// over reachable [`ReprKind`](super::ReprKind) states exhausts without
    /// reaching the demanded repr (or no registered kernel claims `(op,
    /// demanded)` in its supports table). Mirrors PRD §2: the dispatcher
    /// fails closed rather than silently picking an incompatible kernel —
    /// the user gets a typed error and can adjust their kernel set or
    /// `#kernel(...)` pragma. Available reprs are rendered from a
    /// [`BTreeSet`](std::collections::BTreeSet) for deterministic ordering
    /// across runs (the underlying `HashSet<ReprKind>` iteration is
    /// hash-seeded; see `dispatch_seeding_order_is_deterministic` at
    /// `dispatcher.rs:1010-1080`).
    ///
    /// The PRD-prose mnemonic for this code is `E_NO_KERNEL_CHAIN`
    /// (severity convention: `W_*` → Warning, `E_*` → Error). Consumed by
    /// downstream tasks δ/ε (IDs 3435/3436) which wire the dispatcher None-
    /// return into op-execution; until then this is scaffolding alongside
    /// `LongChainRealization`'s established precedent (task 2646).
    NoKernelChain,
    /// Origin: `crates/reify-eval/src/dispatcher.rs::kernel_pragma_unsatisfiable_diagnostic`
    /// (task 3434 — PRD `docs/prds/v0_3/multi-kernel-phase-3.md` §8 task γ +
    /// §5 "pragma steers").
    ///
    /// Canonical message form:
    /// `"#kernel('<pragma_kernel>') cannot serve op '<Operation:?>' producing \
    /// '<ReprKind:?>'; falling through to default kernel selection"`.
    ///
    /// Emitted as a `Severity::Warning` when a `#kernel(...)` pragma names
    /// a kernel that does not support the demanded `(op, demanded)` pair.
    /// Per PRD §5: "warning, not error — fall through to default lex-min
    /// selection so the user's design still evaluates" — the realization
    /// proceeds via the default selection path; the warning gives the author
    /// visibility into the unmet preference. Mirrors the advisory-warning
    /// posture established by `LongChainRealization` and
    /// `ImportedTolerancePromiseInsufficient`.
    ///
    /// The PRD-prose mnemonic for this code is `W_KERNEL_PRAGMA_UNSATISFIABLE`
    /// (severity convention: `W_*` → Warning, `E_*` → Error). Consumed by
    /// downstream task ο (ID 3443) which wires the `#kernel(...)` pragma
    /// surface into the dispatcher's preference path.
    KernelPragmaUnsatisfiable,
    /// Origin: `crates/reify-eval/src/dispatcher.rs::pinned_kernel_missing_diagnostic`
    /// (task 3434 — PRD `docs/prds/v0_3/multi-kernel-phase-3.md` §8 task γ +
    /// §5 "Pin name not in registry").
    ///
    /// Canonical message form:
    /// `"kernel '<kernel_id>' is pinned in reify.toml but not registered in \
    /// this build; rebuild with the required kernel feature enabled"`.
    ///
    /// Emitted as a `Severity::Error` when `reify.toml` `[kernels]` names a
    /// kernel that the current build did not register (typically because the
    /// corresponding Cargo feature was not enabled). Per PRD §5: "error;
    /// engine refuses to start" — the build's determinism contract requires
    /// every pinned kernel to be present, so the engine fails closed at
    /// startup rather than silently downgrading to a different kernel set.
    ///
    /// The PRD-prose mnemonic for this code is `E_PINNED_KERNEL_MISSING`
    /// (severity convention: `W_*` → Warning, `E_*` → Error). Consumed by
    /// downstream task π (ID 3444) which wires `reify.toml` parsing into
    /// `Engine::with_registered_kernels`.
    PinnedKernelMissing,
    /// Origin: `crates/reify-eval/src/dispatcher.rs::unpinned_kernel_loaded_diagnostic`
    /// (task 3434 — PRD `docs/prds/v0_3/multi-kernel-phase-3.md` §8 task γ +
    /// §5 "Registry name not pinned").
    ///
    /// Canonical message form:
    /// `"kernel '<kernel_id>' is registered but not listed in reify.toml \
    /// [kernels]; consider pinning it for build determinism"`.
    ///
    /// Emitted as a `Severity::Warning` when a kernel is present in the
    /// registry but not listed in `reify.toml` `[kernels]`. Per PRD §5:
    /// "warning; engine starts" — the realization proceeds (the kernel is
    /// usable), but the missing pin weakens the determinism contract: a
    /// future build that omits the same kernel feature could shift kernel
    /// selection unexpectedly. Mirrors the advisory-warning posture of
    /// `LongChainRealization` and `ImportedTolerancePromiseInsufficient`.
    ///
    /// The PRD-prose mnemonic for this code is `W_UNPINNED_KERNEL_LOADED`
    /// (severity convention: `W_*` → Warning, `E_*` → Error). Consumed by
    /// downstream task π (ID 3444) which wires `reify.toml` parsing into
    /// `Engine::with_registered_kernels`.
    UnpinnedKernelLoaded,
    /// Origin: `crates/reify-eval/src/dispatcher.rs::kernel_version_mismatch_diagnostic`
    /// (task 3434 — PRD `docs/prds/v0_3/multi-kernel-phase-3.md` §8 task γ +
    /// §5 "Pin version mismatch with adapter VERSION constant").
    ///
    /// Canonical message form:
    /// `"kernel '<kernel_id>' version mismatch: reify.toml pins '<pinned>' \
    /// but adapter VERSION = '<actual>'; determinism contract requires \
    /// matching versions"`.
    ///
    /// Emitted as a `Severity::Error` when `reify.toml` pins a kernel
    /// version that disagrees with the adapter's compiled-in `VERSION`
    /// constant. Per PRD §5: "error. Determinism contract enforcement" —
    /// matching versions is load-bearing for reproducible realization
    /// across build hosts; the engine fails closed rather than silently
    /// using a different adapter than the project pins.
    ///
    /// The PRD-prose mnemonic for this code is `E_KERNEL_VERSION_MISMATCH`
    /// (severity convention: `W_*` → Warning, `E_*` → Error). Consumed by
    /// downstream task π (ID 3444) which wires `reify.toml` parsing into
    /// `Engine::with_registered_kernels`.
    KernelVersionMismatch,
    /// Origin: `crates/reify-eval/src/geometry_ops.rs::gate_query_capability`
    /// (task 3623 — PRD `docs/prds/v0_3/kernel-geometry-queries.md` §5.4).
    ///
    /// Canonical message form (the 'requires' clause is capability-dependent):
    /// - `BRepOnly` query: `"'<helper>' requires BRep representation; this geometry is realized as <Repr>"`
    /// - `MeshOnly` query: `"'<helper>' requires Mesh representation; this geometry is realized as <Repr>"`
    /// - `BRepAndMesh` query: `"'<helper>' requires BRep or Mesh representation; this geometry is realized as <Repr>"`
    ///
    /// Emitted as a `Severity::Error` by `gate_query_capability` when a query
    /// is dispatched against an unsupported realization
    /// (`ReprKind::Mesh`/`Sdf`/`Voxel`/`VolumeMesh`). The gate fails closed:
    /// the caller maps `CapabilityRoute::Unsupported` → `None` → the cell
    /// retains `Value::Undef` (the existing fall-through-is-preservation
    /// contract). The helper name (`<helper>`) is the user-written `.ri`
    /// function name (e.g. `"curvature"`, `"edge_length"`); the repr token
    /// is the `Debug` representation of `ReprKind` (e.g. `"Mesh"`, `"Voxel"`).
    ///
    /// The PRD-prose mnemonic for this code is `E_QUERY_NOT_SUPPORTED_ON_REPR`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    QueryNotSupportedOnRepr,
    /// A declared type name failed to resolve in any compile-time context.
    ///
    /// Origin sites (all carry this code):
    /// - `crates/reify-compiler/src/functions.rs:34` — function parameter type (KEY site)
    /// - `crates/reify-compiler/src/functions.rs:122` — function return type
    /// - `crates/reify-compiler/src/functions.rs:280,290,301` — field domain type
    ///   (DimensionalOp / IntegerLiteral / Auto arms)
    /// - `crates/reify-compiler/src/functions.rs:319,333,347` — field codomain type
    ///   (DimensionalOp / IntegerLiteral / Auto arms)
    /// - `crates/reify-compiler/src/guards.rs:155` — purpose-guard parameter type
    /// - `crates/reify-compiler/src/entity.rs:487` — entity-member parameter type
    /// - `crates/reify-compiler/src/entity.rs:742-743` — port parameter type
    /// - `crates/reify-compiler/src/expr.rs:2294-2300` — lambda parameter type (Named arm)
    /// - `crates/reify-compiler/src/expr.rs:2305-2311` — lambda parameter type (non-Named arm)
    /// - `crates/reify-compiler/src/traits.rs:34-42` — trait member type (DimensionalOp)
    /// - `crates/reify-compiler/src/traits.rs:87-92` — trait member type (resolve-fail)
    /// - `crates/reify-compiler/src/conformance/checker.rs:132-138` — conformance type (DimensionalOp)
    /// - `crates/reify-compiler/src/conformance/checker.rs:185-188` — conformance type (resolve-fail)
    /// - `crates/reify-compiler/src/type_resolution.rs:1015-1021` — type-alias argument
    ///
    /// Canonical message forms (context prefix only annotates the declaration site;
    /// the root semantic — a declared type name failed to resolve — is identical
    /// across all forms, so they share one code rather than per-context codes):
    /// - `"unresolved type: <name>"` (bare form)
    /// - `"unresolved return type: <name>"`
    /// - `"unresolved field type: <expr>"`
    /// - `"unresolved type in lambda param '<p>': <name>"`
    /// - `"unresolved type in trait '<t>': <name>"`
    /// - `"unresolved type in conformance check: <name>"`
    /// - `"unresolved type argument '<arg>' for alias '<alias>'"`
    /// - `"unresolved type name '<n>' in port parameter"`
    ///
    /// The PRD-prose mnemonic for this code is `E_UNRESOLVED_TYPE`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    UnresolvedType,
    /// A generic function signature references a type name that is neither a
    /// declared type parameter of that function nor a known type alias, builtin,
    /// or structure.
    ///
    /// Origin site: `crates/reify-compiler/src/functions.rs::compile_function`
    /// (param-type and return-type resolution failure arms, gated on
    /// `!type_param_names.is_empty()`).
    ///
    /// Only emitted when the enclosing function IS generic (`<T, …>`). Non-generic
    /// functions with an unknown type name continue to emit `UnresolvedType` so
    /// that the existing "unresolved type: <name>" message and code are preserved
    /// bit-for-bit (INV-6 regression pin — see `fn_generic_signature_tests.rs`
    /// `nongeneric_unknown_type_keeps_unresolved_type`).
    ///
    /// Canonical message form:
    /// `"type '<expr>' in the signature of generic function '<name>' is not a declared type parameter or a known type"`
    ///
    /// The PRD-prose mnemonic for this code is `E_FN_UNKNOWN_TYPE_PARAM`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FnUnknownTypeParam,
    /// A generic enum's variant payload field type names an identifier that is
    /// neither a declared type parameter of that enum nor a known type alias,
    /// builtin, structure, trait, or in-scope enum.
    ///
    /// Origin site: `crates/reify-compiler/src/compile_builder/enums_phase.rs`
    /// (variant payload-field type resolution failure arm, gated on
    /// `!type_param_names.is_empty()`).
    ///
    /// Only emitted when the enclosing enum IS generic (`<T, …>`). Non-generic
    /// enums with an unknown payload field type name continue to resolve
    /// silently to `Type::Error` with no diagnostic (pre-existing behavior,
    /// unchanged — see `enum_unknown_type_param_tests.rs` regression pins).
    ///
    /// Canonical message form:
    /// `"type '<expr>' in variant '<variant>' of generic enum '<enum>' is not a declared type parameter or a known type"`
    ///
    /// The PRD-prose mnemonic for this code is `E_ENUM_UNKNOWN_TYPE_PARAM`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    EnumUnknownTypeParam,
    /// A non-dimension-kinded type parameter is used in a dimension slot
    /// (`Scalar<T>`, `Vector3<T>`, or `Point3<T>` where `T` is not declared
    /// with a `Dimension` bound), OR a dimension-kinded type parameter is
    /// used as an ordinary type (bare `Q` in a non-dimension position).
    ///
    /// Both misuse cases produce a single root-cause DimParamKind Error and
    /// return `Some(Type::Error)` so no competing `FnUnknownTypeParam` or
    /// `UnresolvedType` Error is emitted (anti-cascade pattern).
    ///
    /// Origin site: `crates/reify-compiler/src/type_resolution.rs` —
    /// `resolve_parameterized_builtin_type` (Scalar/Vector3/Point3 arms via the
    /// `try_dim_param_slot_or_kind_error` classifier) and
    /// `resolve_type_expr_with_aliases_kinded` (bare-name path).
    ///
    /// The PRD-prose mnemonic for this code is `E_DIM_PARAM_KIND`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    DimParamKind,
    /// A generic function call binds the same type parameter to two different
    /// concrete types across its arguments (call-site type-argument inference
    /// conflict).
    ///
    /// Origin site: `crates/reify-compiler/src/expr.rs::compile_expr_guarded`
    /// (the `OverloadResolution::Resolved` arm for a generic callee), emitted
    /// when the call-site `type_compat::unify` pass returns
    /// `Err(TypeArgConflict)` — i.e. an earlier argument bound type parameter
    /// `P` to one type and a later argument requires a different one.
    ///
    /// Only reachable for generic user functions (`fn f<T>(…)`); non-generic
    /// calls bypass unification entirely (INV-6).
    ///
    /// Canonical message form:
    /// `"conflicting type arguments for type parameter '<P>' in call to '<name>': <existing> vs <incoming>"`
    ///
    /// The PRD-prose mnemonic for this code is `E_FN_TYPE_ARG_CONFLICT`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FnTypeArgConflict,
    /// An Option-recovery or Map-recovery combinator call supplies a default
    /// value whose type does not unify with the subject's element type.
    /// The authoritative combinator set is `FALLBACK_COMBINATORS` in
    /// `crates/reify-compiler/src/expr.rs` (currently: `unwrap_or`,
    /// `or_default`, `fallback`, `get_or`).  Edit that constant to add or
    /// remove members — the doc comments here do not need to be kept in sync.
    ///
    /// Origin site: `crates/reify-compiler/src/expr.rs::compile_expr_guarded`
    /// (the `OverloadResolution::Resolved` generic type-arg-conflict arm),
    /// emitted when `type_compat::unify` returns `Err(TypeArgConflict)` for a
    /// call whose name is in the recovery-combinator set
    /// (`is_fallback_combinator`).  The conflict is between the default-value
    /// argument type and the element type bound by the subject argument.
    ///
    /// Canonical message form:
    /// `"E_FALLBACK_TYPE: conflicting type arguments for type parameter '<P>' in call to '<name>': <existing> vs <incoming>"`
    ///
    /// The PRD-prose mnemonic is `E_FALLBACK_TYPE`; contract C-3 of
    /// `docs/prds/v0_6/result-and-fallback.md`.
    FallbackType,
    /// A generic function call's type argument(s) cannot be inferred from the
    /// supplied arguments, leaving the call's result type wholly undetermined.
    ///
    /// Origin site: `crates/reify-compiler/src/expr.rs::compile_expr_guarded`
    /// (the `OverloadResolution::Resolved` arm for a generic callee), emitted
    /// when the fully-substituted return type is a BARE top-level
    /// `Type::TypeParam(_)` — nothing in the arguments pinned it (e.g.
    /// `fn make<T>() -> T` called as `make()`). A NESTED unbound parameter
    /// (e.g. `Field<TypeParam(D), Real>`) is tolerated, since an enclosing call
    /// can still pin it.
    ///
    /// Only reachable for generic user functions (`fn f<T>(…)`); non-generic
    /// calls keep `return_type.clone()` verbatim (INV-6).
    ///
    /// Canonical message form:
    /// `"cannot infer type argument(s) for generic call to '<name>': result type is undetermined"`
    ///
    /// The PRD-prose mnemonic for this code is `E_FN_TYPE_ARG_UNRESOLVED`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FnTypeArgUnresolved,
    /// An expression references an unbound identifier at compile time.
    ///
    /// Origin sites (all carry this code):
    /// - `crates/reify-compiler/src/expr.rs:670-681` — unbound identifier in expression
    ///   context (KEY site; also emits the `"did you mean \`<canonical>\`?"` hint variant)
    /// - `crates/reify-compiler/src/annotations.rs:321` — solver-hint collection reference
    ///   (relocated from old line 500 in a file reorganisation)
    ///
    /// Canonical message forms:
    /// - `"unresolved name: <name>"`
    /// - `"unresolved name: <name> (did you mean \`<canonical>\`?)"` (builtin-hint variant)
    ///
    /// The PRD-prose mnemonic for this code is `E_UNRESOLVED_NAME`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    UnresolvedName,
    /// Origin: `crates/reify-compiler/src/expr.rs` — the **terminal first-arg
    /// fallback** of the `NoUserFunctions` arm of the `FunctionCall` ladder.
    ///
    /// Emitted as `Severity::Warning` when a call's CALLEE is neither
    ///
    /// 1. a builtin name in the closed-world union computed by
    ///    `reify_compiler::is_known_builtin` (every classification family, plus
    ///    the `FIRST_ARG_TYPED_NAMES` allowlist and the
    ///    `EVAL_DEFERRED_BUILTIN_NAMES` manifest), NOR
    /// 2. a name the enclosing module DECLARES — its `fn`s (local + prelude)
    ///    and its structures, whose constructors share call syntax.
    ///
    /// The warning is additionally withheld when the callee names a local of
    /// `Type::Function` — a function-typed value applied by bare name, as in
    /// `fn apply(f: (Real) -> Real) -> Real = f(1.0)`.
    ///
    /// Condition 2 is not redundant, and reading it as such was the original
    /// defect: a **fn body** compiles against a function table that is still
    /// being built in source order, so a call to a later-declared sibling
    /// arrives here with a perfectly real name. The full account lives beside
    /// the field that carries the vocabulary,
    /// `reify_compiler::scope::CompilationScope::declared_callable_names`, and
    /// is deliberately not restated here.
    ///
    /// Before task #5371 such a call compiled with ZERO diagnostics and
    /// silently adopted its first argument's type — `line(point3(1mm,2mm,3mm),
    /// …)` type-checked clean as `Scalar<LENGTH>`.
    ///
    /// Canonical message form:
    /// `"unresolved function: <name>"`
    ///
    /// # How this differs from [`DiagnosticCode::UnresolvedName`]
    ///
    /// They are neighbours, not synonyms, and consumers matching on the code
    /// depend on the split:
    ///
    /// | | `UnresolvedName` | `UnresolvedFunction` |
    /// |---|---|---|
    /// | mnemonic | `E_UNRESOLVED_NAME` | `W_UNRESOLVED_FUNCTION` |
    /// | severity | Error | Warning |
    /// | what is unresolved | an unbound IDENTIFIER in expression context | the CALLEE of a `FunctionCall`, declared nowhere in the module |
    /// | origin | `expr.rs:670-681`, `annotations.rs:321` | the terminal fallback in `expr.rs` |
    ///
    /// It is also distinct from [`DiagnosticCode::FnTypeArgUnresolved`], which
    /// concerns an unresolved TYPE ARGUMENT of a call that *did* resolve.
    ///
    /// # Why a Warning, and what changes it
    ///
    /// The mnemonic is `W_UNRESOLVED_FUNCTION` per the crate's severity
    /// convention (`W_*` → Warning, `E_*` → Error). Warn-mode is deliberate and
    /// interim: #5371 changes NO typing, so the existing corpus cannot break on
    /// it, and the corpus sweep must be green before the severity can move.
    /// **#5997 flips this to `E_UNRESOLVED_FUNCTION`/`Severity::Error` behind a
    /// break-glass env knob**; #6014 (registry ω) then deletes the fallback
    /// itself, at which point this code becomes the sole outcome of a
    /// lookup miss rather than a warning layered over a guess.
    UnresolvedFunction,
    /// Origin: `crates/reify-compiler/src/expr.rs` — the same **terminal
    /// first-arg fallback** as [`DiagnosticCode::UnresolvedFunction`], one
    /// check earlier.
    ///
    /// Emitted as `Severity::Warning` when the callee IS a known builtin but
    /// an **arg-aware** ladder arm declined the call because its ARGUMENT
    /// SHAPE was not the family's. Three arms are arg-aware:
    ///
    /// | family | resolver | declines when |
    /// |---|---|---|
    /// | list-helper | `list_helpers::infer_list_helper_return_type` | arg0 is not a `List`, or the lambda's return type is wrong |
    /// | field-op | `units::field_op_result_type` | arg0 is not a `Field` (or not a `Function`, for `fn_field`) |
    /// | affine-algebra | `units::affine_map_algebra_result_type` | arg0 is not an `AffineMap` / `Point` |
    ///
    /// Each returns `None` for anti-cascade reasons, and at the call site that
    /// `None` is indistinguishable from "not my name" — so the call slid to
    /// the fallback and was typed from arg0 with **no diagnostic at all**.
    /// Measured pre-#5371: `single(42)` and `sample(42, 7)` both compiled
    /// clean as `Int`.
    ///
    /// Canonical message form:
    /// `"builtin '<name>' does not recognise this argument shape"`, with the
    /// expected shape carried in the label. The mnemonic is
    /// `W_BUILTIN_ARG_SHAPE`.
    ///
    /// # Mutually exclusive with `UnresolvedFunction`
    ///
    /// The two are complements, never a hierarchy: "I have never heard of this
    /// name" and "I know this name and you called it wrong" cannot both hold
    /// of one call. All three families above are inside `is_known_builtin`'s
    /// closed world, so a call carrying this code is by construction not
    /// unresolved. It also suppresses the legacy bare zero-arg warning, on the
    /// same one-defect-one-line reasoning.
    ///
    /// # The fallback has THREE outcomes, and the third is silence
    ///
    /// A callee the enclosing module declares but that this body cannot yet
    /// resolve (a forward-referenced sibling `fn`, a constructor inside any
    /// trait fn body — static or assoc, or a function-typed local applied by
    /// bare name) emits neither this code nor `UnresolvedFunction` nor the
    /// legacy zero-arg warning, and is still typed from arg0. Pinned by
    /// `forward_referenced_sibling_emits_neither_warning` and
    /// `forward_reference_typing_is_byte_identical`.
    ///
    /// That silence is narrower than the pre-#5371 open-world silence in the
    /// general case — it is granted only to names the module demonstrably
    /// declares — but it is **strictly WIDER for one case**, and #5997 must not
    /// discover that by surprise: a ZERO-ARG call to such a name used to earn
    /// the legacy "cannot infer return type of zero-arg function" warning, and
    /// now earns nothing. `known` is false (it is not a builtin) so the legacy
    /// warning is suppressed, and the name is declared so `UnresolvedFunction`
    /// is suppressed too. The result is a silent `dimensionless_scalar()`
    /// default for a call the compiler could not resolve.
    ///
    /// That is a deliberate ruling, not an oversight — the alternative is to
    /// tell the user their forward-referenced sibling has an uninferrable
    /// return type, which is a mechanical consequence of a compiler-internal
    /// ordering rather than anything they can act on. It is called out here
    /// because it is the one place #5371 removed a signal outright, and is
    /// recorded as an explicit precondition on #5997 in
    /// `docs/notes/unresolved-function-warn-sweep-2026-08-29.md`.
    ///
    /// # Interim, and deliberately non-poisoning
    ///
    /// This code changes NO typing — the fallback still adopts arg0. That is
    /// what makes it corpus-safe. **#6002 introduces a sibling
    /// `E_BuiltinArgShape` that POISONS the cell to `Type::Error`**; this code
    /// is not that, and must not be conflated with it by a consumer matching
    /// on either. #6014 (registry ω) supersedes both by deleting the fallback
    /// outright, at which point an unrecognised arg shape becomes an ordinary
    /// signature mismatch against the builtin's registry row.
    BuiltinArgShapeUnrecognized,
    /// Origin: `crates/reify-eval/src/shell_extract_compute/phase_diagnostics.rs`
    /// (`phase_diagnostics::segmentation`, the
    /// [`reify_shell_extract::SegmentationError::InvalidThreshold`] arm), reached
    /// from `shell_extract_compute_fn`.
    ///
    /// Emitted as `Severity::Error` when the `shell_threshold` option supplied
    /// to `"shell-extract::extract"` is ≤ 0 or ≥ 1. The producer's
    /// `segment_regions` function requires `shell_threshold ∈ (0.0, 1.0)`.
    ///
    /// Canonical message form:
    /// `"shell_threshold = <value> must be in (0.0, 1.0)."`
    ///
    /// Introduced in task γ (#3834, `shell-extract-engine-bridge.md` §7 row 3).
    /// The remaining six PRD §7 codes were added in task ε (#3837).
    ///
    /// The PRD-prose mnemonic for this code is `E_SHELL_BAD_THRESHOLD`.
    ShellBadThreshold,
    /// Origin: `crates/reify-eval/src/shell_extract_compute/phase_diagnostics.rs`
    /// (`phase_diagnostics::medial` / `phase_diagnostics::mid_surface`, the
    /// `GridValidationError::EmptyAxisGrid` arm), reached from
    /// `shell_extract_compute_fn`.
    ///
    /// Emitted as `Severity::Error` when the `SampledField` supplied to the
    /// `"shell-extract::extract"` trampoline has an empty axis grid along one
    /// or more dimensions (i.e. no voxel grid exists). The producer cannot
    /// compute a medial mask or extract a mid-surface from a zero-extent grid.
    ///
    /// Illustrative message form (Phase 1 — medial-mask):
    /// `"shell-extract::extract: voxel grid is empty on axis {axis}; cannot compute medial mask. Verify the body geometry produces a valid voxel grid."`.
    ///
    /// Illustrative message form (Phase 2 — mid-surface):
    /// `"shell-extract::extract: voxel grid is empty on axis {axis}; cannot extract mid-surface. Verify the body geometry produces a valid voxel grid."`.
    ///
    /// The exact text is not a stable contract — use the `code` field to match
    /// programmatically. The PRD-prose mnemonic for this code is
    /// `E_SHELL_NO_VOXEL_GRID` (severity convention: `W_*` → Warning, `E_*` → Error).
    ShellNoVoxelGrid,
    /// Origin: `crates/reify-eval/src/shell_extract_compute/phase_diagnostics.rs`
    /// (`phase_diagnostics::mid_surface`, the
    /// `MidSurfaceError::MaskVoxelOutOfBounds` arm), reached from
    /// `shell_extract_compute_fn`.
    ///
    /// Emitted as `Severity::Error` when the medial-axis mask contains a voxel
    /// index that falls outside the SDF grid bounds during mid-surface
    /// extraction. This indicates an internal grid/mask size mismatch.
    ///
    /// Illustrative message form:
    /// `"shell-extract::extract: medial-mask voxel [{vx}, {vy}, {vz}] is outside the SDF grid extent [{ex}, {ey}, {ez}]."`.
    ///
    /// The exact text is not a stable contract — use the `code` field to match
    /// programmatically. The PRD-prose mnemonic for this code is
    /// `E_SHELL_MEDIAL_MASK_OOB` (severity convention: `W_*` → Warning, `E_*` → Error).
    ShellMedialMaskOob,
    /// Origin: `crates/reify-eval/src/shell_extract_compute/phase_diagnostics.rs`
    /// (`phase_diagnostics::prune`, any `PruneError`), reached from
    /// `shell_extract_compute_fn`.
    ///
    /// Emitted as `Severity::Error` when the branch-pruning step on the raw
    /// mid-surface mesh fails. Pruning removes dangling branches from the
    /// medial-surface skeleton; a failure here indicates an ill-conditioned
    /// mesh or degenerate geometry.
    ///
    /// Illustrative message form:
    /// `"shell-extract::extract: branch-pruning failed: {prune_error}"`.
    ///
    /// The exact text is not a stable contract — use the `code` field to match
    /// programmatically. The PRD-prose mnemonic for this code is
    /// `E_SHELL_PRUNE_FAILED` (severity convention: `W_*` → Warning, `E_*` → Error).
    ShellPruneFailed,
    /// Origin: `crates/reify-eval/src/shell_extract_compute/phase_diagnostics.rs`
    /// (`phase_diagnostics::mesh`, the `MesherError::QualityBelowThreshold`
    /// arm), reached from `shell_extract_compute_fn`.
    ///
    /// Emitted as `Severity::Error` when the mid-surface mesher produces a mesh
    /// whose worst-element quality falls below the configured `min_angle_degrees`
    /// threshold, making the mesh unusable for FEA.
    ///
    /// Illustrative message form:
    /// `"shell-extract::extract: mid-surface mesh quality is below threshold (worst aspect ratio: {min_aspect_ratio:.4}, worst min angle: {min_angle_degrees:.2}°). The shell geometry may be too complex or degenerate for meshing."`.
    ///
    /// The exact text is not a stable contract — use the `code` field to match
    /// programmatically. The PRD-prose mnemonic for this code is
    /// `E_SHELL_MESH_QUALITY` (severity convention: `W_*` → Warning, `E_*` → Error).
    ShellMeshQuality,
    /// Origin: `crates/reify-eval/src/compute_targets/elastic_static.rs`
    /// (`solve_elastic_static_trampoline` — too-thick dispatch-site policy,
    /// added in task ε #3837).
    ///
    /// Emitted when a body's thickness/extent ratio (`height / min(length,
    /// width)`) is ≥ `shell_threshold` (default 0.2), indicating the body is
    /// too thick to be meaningfully solved as a thin shell.
    ///
    /// - `ShellForce::On` (`@shell`): emitted as `Severity::Error`; the solve
    ///   aborts immediately with no tet fallback (`FailurePolicy::HardError`).
    ///   PRD-prose mnemonic `E_SHELL_TOO_THICK`.
    /// - `ShellForce::Auto`: emitted as `Severity::Warning`; the solve falls
    ///   back to the tet/solid path (`FailurePolicy::TetFallbackWithWarning`).
    ///
    /// Canonical message form:
    /// `"body thickness/extent ratio <ratio:.2> ≥ shell_threshold <threshold:.2>: body is too thick for shell solve (ratio must be < <threshold:.2>). Use ElasticOptions(shell_force: ShellForce.Off) / @solid to suppress this <error/warning>."`.
    ///
    /// The PRD-prose mnemonic for this code is `E_SHELL_TOO_THICK` /
    /// `W_SHELL_TOO_THICK` depending on severity.
    ShellTooThick,
    /// Origin: `crates/reify-eval/src/shell_extract_compute/phase_diagnostics.rs`
    /// (`phase_diagnostics::no_medial_axis`), reached from
    /// `shell_extract_compute_fn`'s empty-medial-mask guard.
    ///
    /// Emitted as `Severity::Error` when `compute_medial_mask` succeeds but
    /// returns a mask with zero medial voxels (geometry fully solid or voxel
    /// resolution too coarse), short-circuiting before mid-surface extraction.
    ///
    /// Canonical message form:
    /// `"shell-extract::extract: medial-mask phase: no medial axis found — body '<name>' may be too degenerate for shell extraction (geometry fully solid or voxel resolution too coarse)"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_SHELL_NO_MEDIAL`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    ShellNoMedial,
    /// Origin: `crates/reify-eval/src/shell_extract_compute/phase_diagnostics.rs`
    /// (`phase_diagnostics::no_body_sdf`), reached from `shell_extract_compute_fn`.
    ///
    /// Emitted as `Severity::Error` when neither `realization_inputs[0].sdf()`
    /// nor `value_inputs[1]` (`Value::SampledField`) is present, so the
    /// trampoline has no body SDF to extract a shell from.
    ///
    /// Canonical message form:
    /// `"shell-extract::extract: no body SDF available — neither realization_inputs[0].sdf() nor value_inputs[1] (Value::SampledField) is present. …"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_SHELL_NO_BODY_SDF`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    ///
    /// Minting rationale: not `ComputeInputMalformed`, whose one origin is
    /// `InputDecodeError::into_failed` over stdlib input structures; the SDF is
    /// an engine-wired input, not a stdlib structure. `DiagnosticCode` is
    /// `#[non_exhaustive]` and never matched exhaustively, so the variant is
    /// purely additive.
    ShellNoBodySdf,
    /// Origin: `crates/reify-eval/src/shell_extract_compute/phase_diagnostics.rs`
    /// (the catch-all arm of `phase_diagnostics::medial` and the
    /// `GridValidation(_)` arm of `phase_diagnostics::mid_surface`, each via
    /// `phase_error`), reached from `shell_extract_compute_fn`.
    ///
    /// Emitted as `Severity::Error` when the body SDF is present but is not a
    /// usable Regular3D voxel grid: any `GridValidationError` other than
    /// `EmptyAxisGrid` (an unsupported grid kind, an axis-vector length
    /// mismatch), and any `MedialError` that is not `GridValidation`
    /// (`InvalidAxisGeometry`, `DataLengthMismatch`, `AxisExtentsOverflow`).
    /// ν #8714 moves those three into `GridValidationError`; the mapping
    /// already routes them to this code either way.
    ///
    /// Canonical message form:
    /// `"shell-extract::extract: <phase> phase: {error}"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_SHELL_MALFORMED_VOXEL_GRID`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    ///
    /// Minting rationale: distinct from `ShellNoVoxelGrid`, which is an empty
    /// axis, i.e. no grid at all — one code per reason (esc-5791-3).
    /// `DiagnosticCode` is `#[non_exhaustive]` and never matched exhaustively,
    /// so the variant is purely additive.
    ShellMalformedVoxelGrid,
    /// Origin: `crates/reify-eval/src/shell_extract_compute/phase_diagnostics.rs`
    /// (`phase_diagnostics::mid_surface`, `mesh`, `segmentation` and
    /// `result_assembly`), reached from `shell_extract_compute_fn`.
    ///
    /// Emitted as `Severity::Error` when a shell-extract phase refuses an input
    /// that an earlier phase, or the trampoline's own fixed options, produced:
    /// - `MidSurfaceError::MaskGridMismatch`, and any future `MidSurfaceError`
    ///   that is not `GridValidation` or `MaskVoxelOutOfBounds`;
    /// - every `MesherError` except `QualityBelowThreshold` (parameter errors
    ///   on the trampoline-fixed `MesherOptions`, and inconsistent, non-finite
    ///   or out-of-range meshes handed on by branch pruning);
    /// - `SegmentationError::MeshLengthMismatch`;
    /// - any `ShellExtractionResultError`.
    ///
    /// This is a reify defect, not an input fault, for every SDF whose
    /// `axis_grids` coordinates are all finite. Grid validation does not check
    /// that finiteness, so a caller SDF with a non-finite coordinate (and
    /// valid spacing and bounds) can reach the mesher as
    /// `MesherError::NonFiniteVertex` and land here. `ShellMedialMaskOob` and
    /// `ShellPruneFailed` keep their own arms.
    ///
    /// Canonical message forms:
    /// `"shell-extract::extract: <phase> phase: {error}"`, and
    /// `"shell-extract::extract: length invariant violated: {error}"` for
    /// result assembly.
    ///
    /// The PRD-prose mnemonic for this code is
    /// `E_SHELL_PIPELINE_INVARIANT_VIOLATED` (severity convention: `W_*` →
    /// Warning, `E_*` → Error).
    ///
    /// Minting rationale: one code per reason (esc-5791-3). Per-phase
    /// catch-alls would mix a user-actionable input fault with reify defects
    /// under one identifier. `DiagnosticCode` is `#[non_exhaustive]` and never
    /// matched exhaustively, so the variant is purely additive.
    ShellPipelineInvariantViolated,
    /// Origin: `crates/reify-stdlib/src/stackup.rs` (classifier) +
    ///          `crates/reify-expr/src/lib.rs` (emission site).
    ///
    /// Emitted as `Severity::Error` when `stackup_worst_case`, `stackup_rss`,
    /// or `monte_carlo_stackup` receives an empty list (`[]`) as the chain
    /// argument.  An empty chain yields no contributors and no meaningful gap
    /// statistics.
    ///
    /// Canonical message form:
    /// `"E_StackupEmptyChain: tolerance chain must be non-empty"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_StackupEmptyChain`
    /// (see `docs/prds/v0_6/tolerance-stackup-analysis.md` §4.4).
    StackupEmptyChain,
    /// Origin: `crates/reify-stdlib/src/stackup.rs` (classifier) +
    ///          `crates/reify-expr/src/lib.rs` (emission site).
    ///
    /// Emitted as `Severity::Error` when a contributor entry in the chain
    /// is not a `Value::Map`, or when the `nominal`, `plus_tol`, or
    /// `minus_tol` field of a contributor map is not a finite LENGTH scalar.
    ///
    /// Canonical message form:
    /// `"E_StackupDimMismatch: contributor field must be a finite LENGTH scalar"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_StackupDimMismatch`
    /// (see `docs/prds/v0_6/tolerance-stackup-analysis.md` §4.4).
    StackupDimMismatch,
    /// Origin: `crates/reify-stdlib/src/stackup.rs` (classifier) +
    ///          `crates/reify-expr/src/lib.rs` (emission site).
    ///
    /// Emitted as `Severity::Error` when the `sign` field of a contributor
    /// map is not `Value::Int(1)` or `Value::Int(-1)`.
    ///
    /// Canonical message form:
    /// `"E_StackupBadSign: contributor sign must be Int(+1) or Int(-1)"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_StackupBadSign`
    /// (see `docs/prds/v0_6/tolerance-stackup-analysis.md` §4.4).
    StackupBadSign,
    /// Origin: `crates/reify-stdlib/src/stackup.rs` (classifier) +
    ///          `crates/reify-expr/src/lib.rs` (emission site).
    ///
    /// Emitted as `Severity::Error` when the `samples` argument to
    /// `monte_carlo_stackup` is not a positive `Value::Int` (i.e. ≤ 0
    /// or not an integer type).
    ///
    /// Canonical message form:
    /// `"E_StackupBadSamples: samples must be a positive integer"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_StackupBadSamples`
    /// (see `docs/prds/v0_6/tolerance-stackup-analysis.md` §4.4).
    StackupBadSamples,
    /// Origin: `crates/reify-expr/src/lib.rs` (`eval_solve_load_cases` emission
    /// site).
    ///
    /// Emitted as `Severity::Error` when `solve_load_cases` receives an empty
    /// `cases` list (`[]`). Multi-load-case analysis requires at least one
    /// `LoadCase`; single-case analysis should use `solve_elastic_static`.
    ///
    /// Canonical message form:
    /// `"Multi-load case analysis requires at least one LoadCase. Use solve_elastic_static for single-case analysis."`.
    ///
    /// Maps the PRD's illustrative `multi-load-case::empty-cases` code
    /// (v0.3.x multi-load-case FEA PRD task #10).
    MultiLoadEmptyCases,
    /// Origin: `crates/reify-expr/src/lib.rs` (`eval_solve_load_cases` emission
    /// site).
    ///
    /// Emitted as `Severity::Error` when two `LoadCase` values passed to a
    /// single `solve_load_cases` call share the same `name` field. Each load
    /// case must have a unique name so that downstream `linear_combine` weight
    /// maps can reference cases unambiguously.
    ///
    /// Canonical message form:
    /// `"Duplicate load case name: '<name>'. Each LoadCase in a single solve_load_cases call must have a unique name."`.
    ///
    /// Maps the PRD's illustrative `multi-load-case::duplicate-case-name` code
    /// (v0.3.x multi-load-case FEA PRD task #10).
    MultiLoadDuplicateCaseName,
    /// Origin: `crates/reify-stdlib/src/fea.rs` (`diagnose` classifier) +
    ///          `crates/reify-expr/src/lib.rs` (Undef-site emission).
    ///
    /// Emitted as `Severity::Error` when a `linear_combine` weights map
    /// references a case name that is not present in the `MultiCaseResult`
    /// being combined (typically a misspelled case name).
    ///
    /// Canonical message form:
    /// `"linear_combine: weights map references unknown case '<name>'. Available cases: [<list>]. Did you misspell the case name?"`.
    ///
    /// Maps the PRD's illustrative `multi-load-case::unknown-case-in-weights`
    /// code (v0.3.x multi-load-case FEA PRD task #10).
    MultiLoadUnknownCaseInWeights,
    /// Origin: `crates/reify-stdlib/src/fea.rs` (`diagnose` classifier) +
    ///          `crates/reify-expr/src/lib.rs` (Undef-site emission).
    ///
    /// Emitted as `Severity::Error` when two cases combined by
    /// `linear_combine` use incompatible meshes (different `mesh_size` or
    /// `element_order` in their `ElasticOptions`), detected structurally via a
    /// sampled-field grid/domain/codomain mismatch. Superposition requires
    /// matching mesh / element-order layouts.
    ///
    /// Canonical message form:
    /// `"linear_combine: cases '<name1>' and '<name2>' use incompatible meshes (different mesh_size or element_order in their ElasticOptions). Superposition requires matching mesh / element-order layouts. Re-solve with consistent options or compute envelopes instead."`.
    ///
    /// Maps the PRD's illustrative `multi-load-case::incompatible-meshes` code
    /// (v0.3.x multi-load-case FEA PRD task #10).
    MultiLoadIncompatibleMeshes,
    /// Origin: `crates/reify-stdlib/src/fea.rs` (`diagnose` classifier) +
    ///          `crates/reify-expr/src/lib.rs` (Undef-site emission).
    ///
    /// Emitted as `Severity::Error` when a `linear_combine` weights map is
    /// empty (`{}`). At least one weighted base case must be specified.
    ///
    /// Canonical message form:
    /// `"linear_combine: weights map is empty. Specify at least one weighted base case."`.
    ///
    /// Maps the PRD's illustrative `multi-load-case::empty-weights` code
    /// (v0.3.x multi-load-case FEA PRD task #10).
    MultiLoadEmptyWeights,
    /// Origin: `crates/reify-compiler/src/entity.rs` (main sub-lowering arm).
    ///
    /// Canonical message form:
    /// `"'at' placement is not supported on collection subs; per-element placement is out of scope in v1"`.
    ///
    /// Emitted as `Severity::Error` when a `sub` declaration marked as a
    /// collection (`sub name : List<T>`) also carries an `at <pose>` clause.
    /// Per PRD §10 and the AST doc-comment on `SubDecl.pose_expr`, per-element
    /// placement of collection subs requires per-instance realization handles
    /// deferred to spec §8.3; the grammar admits the syntax but the compiler
    /// rejects the combination semantically.
    ///
    /// The `at` clause's span is attached as a primary label
    /// (`"'at' not allowed on collection sub"`). The invalid pose expression
    /// is discarded (`SubComponentDecl.pose` is set to `None`); `aux` on the
    /// same collection sub remains valid and is lowered normally.
    ///
    /// The PRD-prose mnemonic for this code is `E_AT_ON_COLLECTION_SUB`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    AtOnCollectionSub,
    /// Origin: `crates/reify-compiler/src/expr.rs`, BinOp Pow+Scalar branch.
    ///
    /// Emitted as `Severity::Error` when a dimensioned (`Scalar<Q>`) value is
    /// raised to an exponent that is NOT an integer literal.  PRD §4.3 requires
    /// an integer LITERAL for `Scalar<Q> ^ n → Scalar<Q^n>` because the
    /// dimension vector `Q^n` must be computed at compile time; a runtime value
    /// or a real-valued literal cannot provide this.
    ///
    /// Accepted exponent forms:
    ///   - `ExprKind::NumberLiteral { is_real: false, .. }` (positive integer literal)
    ///   - `ExprKind::UnOp { op: "-", operand: NumberLiteral { is_real: false, .. } }`
    ///     (negative integer literal — `^` binds tighter than unary `-`)
    ///
    /// Rejected exponent forms (all produce this code):
    ///   - Real literals (`is_real: true`), even when integer-valued (e.g. `2.0`)
    ///   - Identifier references or any other non-literal expression
    ///
    /// Canonical message form:
    ///   `"non-integer exponent on dimensioned value `T`; only integer-literal
    ///    exponents are allowed (use sqrt for roots)"`
    /// with a label `"exponent must be an integer literal"` on the exponent span.
    ///
    /// Per PRD §11.2 Q2: a dedicated code is minted rather than reusing the
    /// Add/Sub-specific `DimensionMismatch` code, whose semantics ("dimension
    /// mismatch in op: L vs R") do not fit this case.
    ///
    /// The PRD-prose mnemonic for this code is `E_NONINT_EXP_ON_DIMENSIONED`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    NonIntegerExponentOnDimensioned,
    /// Origin: `crates/reify-compiler/src/expr.rs` (BinOp::Mod compile site).
    ///
    /// Emitted as a `Severity::Error` when a `%` expression has at least one
    /// non-`Int` operand.  Both operands must be `Type::Int` for modulo to be
    /// well-typed; `Real`, dimensioned scalars, `Bool`, and any other shape are
    /// rejected.  The result type is poisoned to `Type::Error` (anti-cascade).
    ///
    /// Canonical message form:
    ///   `"modulo \`%\` requires Int operands, got \`L\` % \`R\`"`
    /// with a label `"operands must be Int"` on the expression span.
    ///
    /// Applies spec §5.1 "modulo is Int % Int -> Int ONLY".  A dedicated code is
    /// minted rather than reusing `DimensionMismatch` because `DimensionMismatch`
    /// semantics ("dimension mismatch in op: L vs R") do not fit `Real % Int`
    /// (same reasoning task-3805 used for `NonIntegerExponentOnDimensioned`).
    ///
    /// The PRD-prose mnemonic for this code is `E_MODULO_REQUIRES_INT`
    /// (severity convention: `E_*` → Error).
    ModuloRequiresInt,
    /// Origin: `crates/reify-eval/src/engine_eval.rs` (post-eval MassProperties
    /// PSD hook in the RBD-α dynamics foundation pass).
    ///
    /// Emitted as a `Severity::Error` in two situations, both replacing the
    /// cell with `Value::Undef` so downstream dynamics consumers never operate
    /// on a physically invalid or unresolvable inertia tensor:
    ///
    /// 1. The `inertia` field is present but cannot be parsed as a 3×3 numeric
    ///    matrix (wrong shape, non-numeric cell).  Canonical message form:
    ///    `"MassProperties '<name>': inertia field cannot be parsed as a 3×3 numeric matrix"`.
    ///
    /// 2. The symmetric part `(M + Mᵀ)/2` has a minimum eigenvalue below −tol,
    ///    i.e. the inertia tensor is not positive semi-definite.  Canonical
    ///    message form:
    ///    `"MassProperties '<name>': inertia tensor is not positive semi-definite (min eigenvalue ≈ <λ_min>)"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_DynamicsInertiaNotPSD`.
    /// Registered in task 3822 (RBD-α, PRD §dynamics).
    DynamicsInertiaNotPSD,
    /// Origin: `crates/reify-eval/src/dynamics_ops.rs` (`resolve_body_density`
    /// in the RBD-β `body_mass_props` density ladder, ambient-default-material
    /// task C).
    ///
    /// Emitted as a `Severity::Error` once per body when `body_mass_props`
    /// cannot resolve any density — the call supplies no explicit `density`
    /// argument AND the body carries no `Material` with a `density` field (incl.
    /// no `default Material = …` in scope, which would have been injected at
    /// compile time by the conformance checker). Unlike the former water-default
    /// advisory warning, this is a hard error: no density is available, so no
    /// physically meaningful mass properties can be computed. The returned
    /// `MassProperties` instance carries `Value::Undef` for all geometric fields
    /// (`mass`, `com`, `inertia`) — the same degrade shape as a rejected explicit
    /// density argument.
    ///
    /// Canonical message form:
    /// `"body_mass_props('<name>'): no density resolvable — pass an explicit \
    ///  density argument, give the body a Material with a density, or declare \
    ///  \`default Material = …\` in scope"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_DynamicsNoDensity`
    /// (severity convention: `E_*` → Error). Registered in task 4498
    /// (ambient-default-material C, PRD
    /// `docs/prds/v0_6/ambient-default-material.md` §3 decision 4).
    DynamicsNoDensity,
    /// Origin: `crates/reify-eval/src/dynamics_ops.rs`
    /// (`try_eval_body_mass_props` dispatch arity guard in the RBD-β stdlib-fn
    /// pass).
    ///
    /// Emitted as a `Severity::Error` when a recognised `body_mass_props(...)`
    /// call reaches the eval-layer dispatch with the wrong number of arguments
    /// — zero, or more than two — for the `body_mass_props(body, density?)`
    /// signature. No `MassProperties` is assembled; the cell is left at the
    /// `Value::Undef` produced by the pure `eval_expr` path. This is the
    /// eval-layer safety net for the case where the compiler's name-recognition
    /// path (`crates/reify-compiler/src/expr.rs`) assigns the `MassProperties`
    /// result type without an arity check, so a malformed-arity call would
    /// otherwise leave a `MassProperties`-typed cell silently holding `Undef`.
    /// The primary arity gate remains the compiler `body_mass_props(body,
    /// density?)` signature.
    ///
    /// Canonical message form:
    /// `"body_mass_props expects 1 or 2 arguments (body, density?), got <n>"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_DynamicsBodyMassPropsArity`
    /// (severity convention: `E_*` → Error). Registered in task 3829 (RBD-β).
    DynamicsBodyMassPropsArity,
    /// Origin: `crates/reify-stdlib/src/dynamics/eval.rs` (`diagnose` hook,
    /// wired into `reify-expr::emit_undef_builtin_diagnostics`).
    ///
    /// Emitted as a `Severity::Error` when an `inverse_dynamics` call returns
    /// `Value::Undef` because at least one body in the spanning tree has no
    /// resolvable mass — i.e. `body.solid` is neither a `MassProperties`
    /// `Value::StructureInstance` nor a real-geometry solid with density (the
    /// derived rung is a stub until task 3620). The diagnostic names the
    /// first unresolvable body.
    ///
    /// Canonical message form:
    /// `"inverse_dynamics: body '<id>' has no resolvable mass (no MassProperties on body.solid)"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_DynamicsBodyMassUnresolved`.
    /// Registered in task 4278 (v0.3 flexures uniform-mass substrate).
    DynamicsBodyMassUnresolved,
    /// Origin: `crates/reify-stdlib/src/snapshot.rs` `diagnose` hook, wired
    /// into `reify-expr` as `emit_snapshot_diagnostics` (task 4471).
    ///
    /// Emitted as a `Severity::Warning` when a `center_of_mass` call falls
    /// back to the legacy density-weighted centroid because at least one
    /// snapshot body has no resolvable mass (neither an explicit
    /// `MassProperties` solid nor a build-baked `derived_mass_props` field)
    /// while at least one other body **does** carry resolvable mass (the
    /// mixed case). Pure-legacy snapshots (no body resolves) and
    /// all-resolved snapshots are silent.
    ///
    /// The diagnostic names the **first** unresolved body by its integer id.
    ///
    /// Canonical message form:
    /// `"center_of_mass: body '<id>' has no resolvable mass; falling back to
    ///   legacy density-weighted centroid (explicit point_mass/mass_properties
    ///   on other bodies ignored)"`.
    ///
    /// The PRD-prose mnemonic for this code is `W_SnapshotCenterOfMassDensityFallback`.
    /// Registered in task 4471 (v0.3 flexures snapshot center_of_mass rung).
    SnapshotCenterOfMassDensityFallback,
    /// Origin: `crates/reify-compiler/src/conformance` (assoc-fn satisfaction
    /// phase) and `crates/reify-compiler/src/trait_requirements.rs`.
    ///
    /// Canonical message form:
    /// `"trait '<Trait>' requires associated function '<fn>', but '<Structure>' does not provide it"`.
    ///
    /// Emitted as a `Severity::Error` when a structure declares conformance to a
    /// trait that has a bodyless required associated function
    /// (`RequirementKind::Fn`), the structure does not declare a `fn` member of
    /// that name, and the trait provides no default body (`DefaultKind::Fn`) for
    /// it. A single label is attached at the structure span naming the missing
    /// associated function.
    ///
    /// The PRD-prose mnemonic for this code is `E_TRAIT_FN_NOT_SATISFIED`
    /// (see `docs/prds/v0_6/trait-associated-functions.md` §5.4 / §8 Phase 3).
    TraitFnNotSatisfied,
    /// Origin: `crates/reify-compiler/src/conformance` (assoc-fn satisfaction
    /// phase, override check) and `crates/reify-compiler/src/trait_requirements.rs`
    /// (refinement signature-lock in `collect_all_requirements`).
    ///
    /// Canonical message form:
    /// `"associated function '<fn>' signature mismatch: trait requires <expected>, found <actual>"`
    /// (override case) or
    /// `"refining trait may not change inherited associated-function signature for '<fn>'"`
    /// (refinement case).
    ///
    /// Emitted as a `Severity::Error` in two situations, both PRD §5.4 / §8.8
    /// (associated-function signatures match exactly — self-ness, parameter
    /// types, and return type — with no subtyping):
    ///
    /// 1. A structure provides a `fn` of the required/default name but with a
    ///    different signature than the trait declares (override mismatch).
    /// 2. A refining trait re-declares an inherited associated function with a
    ///    different signature than the trait it refines (refinement
    ///    signature-lock).
    ///
    /// Distinct from [`TraitFnNotSatisfied`] (which covers the absent-fn case):
    /// here the function is present, just mis-typed. A dedicated code rather than
    /// reusing [`TypeMismatchForTraitMember`] gives the override-mismatch and
    /// refinement signature-lock tests an unambiguous signal.
    ///
    /// The PRD-prose mnemonic for this code is `E_TRAIT_FN_SIGNATURE_MISMATCH`.
    TraitFnSignatureMismatch,
    /// Origin: `crates/reify-compiler/src/expr.rs` (instance trait-method
    /// dispatch arm, `ExprKind::TraitMethodCall` lowering).
    ///
    /// Canonical message form:
    /// `"trait '<Trait>' has no associated function '<method>'"`.
    ///
    /// Emitted as a `Severity::Error` when an instance trait-method call
    /// `obj.(Trait::method)(...)` names a `Trait` that is unknown or that does
    /// not declare an associated function `method`. The dispatch site validates
    /// `(trait, method)` against `scope.trait_members`; on miss it produces an
    /// anti-cascade poison literal carrying this code so downstream type errors
    /// do not pile up. Distinct from [`TraitFnNotSatisfied`] (a conformer fails
    /// to provide a required fn) and [`TraitFnSignatureMismatch`] (the fn is
    /// present but mis-typed): here the *call site* names a method the trait
    /// never declared.
    ///
    /// The PRD-prose mnemonic for this code is `E_TRAIT_METHOD_UNKNOWN`
    /// (see `docs/prds/v0_6/trait-associated-functions.md` §5.1 / §8 Phase 4,
    /// task ζ #3941).
    TraitMethodUnknown,
    /// Origin: `crates/reify-compiler/src/expr.rs` (instance trait-method
    /// dispatch arm, `ExprKind::TraitMethodCall` lowering — task ε #3943).
    ///
    /// Canonical message form:
    /// `"ambiguous call to '<Trait>::<method>': <N> overloads match argument types (<types>); \
    ///  candidates: ..."`.
    ///
    /// Emitted as a `Severity::Error` (anti-cascade poison literal returned)
    /// when an instance trait-method call `obj.(Trait::method)(args...)` resolves
    /// to **two or more** overloads of `method` that all match the supplied argument
    /// types (via the exact-match + trait-object-wildcard semantics — no Int→Real
    /// promotion per spec §4.2.1). Distinct from [`TraitMethodUnknown`] (the method
    /// itself is absent) and a clean zero-match (no overload fits, different message).
    /// A dedicated code lets tests assert `code == Some(DiagnosticCode::AmbiguousCall)`
    /// rather than matching on message substrings (mirrors the
    /// `TraitFnSignatureMismatch` / `TraitMethodUnknown` precedent).
    ///
    /// The PRD-prose mnemonic for this code is `E_AMBIGUOUS_CALL`
    /// (see `docs/prds/v0_6/trait-associated-functions.md` §13 Q2,
    /// task ε #3943 Phase 5).
    AmbiguousCall,
    /// Origin: `crates/reify-compiler/src/conformance` and
    ///          `crates/reify-compiler/src/conformance/checker.rs`
    ///          (assoc-type satisfaction phase, check_phase_check_members_against_requirements).
    ///
    /// Canonical message form:
    /// `"trait '<Trait>' requires associated type '<Type>', but '<Structure>' does not bind it"`.
    ///
    /// Emitted as a `Severity::Error` when a structure declares conformance to a
    /// trait that has a required associated type (`RequirementKind::AssocType`),
    /// the structure does not declare a `type X = …` member binding it, and the
    /// trait provides no default (`DefaultKind::AssocType`) for it. A single label
    /// is attached at the structure span naming the missing associated type.
    ///
    /// The PRD-prose mnemonic for this code is `E_TRAIT_ASSOC_TYPE_NOT_BOUND`
    /// (see task 3972; trait-assoc-type iota-β).
    TraitAssocTypeNotBound,
    /// Origin: `crates/reify-compiler/src/trait_requirements.rs`
    ///          (assoc-type default conflict path in `collect_all_requirements`).
    ///
    /// Canonical message form:
    /// `"conflicting trait associated type for '<name>': trait '<A>' provides '<T1>', trait '<B>' provides '<T2>'"`.
    ///
    /// Emitted as a `Severity::Error` when two traits each provide a
    /// `DefaultKind::AssocType` default for the same associated-type name with
    /// different resolved types, and the conforming structure does not bind the
    /// name itself (which would suppress the conflict). Mirrors
    /// [`ConflictingTraitRequirements`] for param/let conflicts.
    ///
    /// The PRD-prose mnemonic for this code is `E_CONFLICTING_TRAIT_ASSOC_TYPE`
    /// (see task 3972; trait-assoc-type iota-β).
    ConflictingTraitAssocType,
    /// Origin: `crates/reify-compiler/src/type_resolution.rs`
    ///          (`resolve_qualified_assoc_type`, the qualified-assoc type-expr resolver).
    ///
    /// Canonical message form:
    /// `"ambiguous associated type '<Structure>::<Member>': declared by traits '<A>', '<B>'; \
    ///  qualify as '<Structure>::(<Trait>::<Member>)' to disambiguate"`.
    /// (Trait names are comma-joined; the phrasing is "qualify as".)
    ///
    /// Emitted as a `Severity::Error` when a bare qualified associated-type access
    /// `Base::Member` (a `TypeExprKind::QualifiedAssoc` with no `trait_name`) names a
    /// member that is declared by two or more of `Base`'s conformed traits, so the
    /// intended declaration is ambiguous. A single label is attached at the type-expr
    /// span suggesting the `Base::(Trait::Member)` paren disambiguator (FORK-G). The
    /// structure binds the associated type once, so the qualifier is
    /// disambiguation-only — every valid qualifier resolves to the same `Type`.
    ///
    /// Sibling of [`TraitAssocTypeNotBound`] / [`ConflictingTraitAssocType`] (the
    /// producer-side assoc-type diagnostics); this code is the consumer-side
    /// resolution diagnostic.
    ///
    /// The PRD-prose mnemonic for this code is `E_AMBIGUOUS_ASSOC_TYPE`
    /// (see task 3974; trait-assoc-type iota-ε).
    AmbiguousAssocType,
    /// Origin: `crates/reify-compiler/src/type_resolution.rs`
    /// (`check_applied_type_arg_bounds`, called from
    /// `phase_pending_bound_checks` in `entities_phase.rs` after all entities
    /// compile).
    ///
    /// Emitted as a `Severity::Error` when a structure type-annotation of the
    /// form `name<args…>` supplies a number of type arguments that does not
    /// match the declared arity of the named structure's type-param list.
    /// Covers both too-many-args and too-few-args, as well as zero declared
    /// type-params being given args (non-generic structure used with args).
    ///
    /// Canonical message form:
    ///   `"type '<name>' expects <N> type argument(s) but <M> were supplied"`
    /// with a label at the annotation span.
    ///
    /// Distinct from [`UnresolvedType`] (which fires when the name itself is
    /// unknown) and [`AmbiguousAssocType`] (associated-type resolution
    /// ambiguity). This code is ONLY emitted on the structure-member-annotation
    /// path (value_cells); sub-component and fn-call paths emit code-less
    /// diagnostics per PRD §7.3.
    ///
    /// PRD mnemonic: `E_TYPE_ARG_ARITY`.
    /// See `docs/prds/type-args-and-assoc-type-projection.md` §4.2, §9.
    TypeArgArity,
    /// Origin: `crates/reify-compiler/src/type_resolution.rs`
    /// (`check_applied_type_arg_bounds`, called from
    /// `phase_pending_bound_checks` in `entities_phase.rs` after all entities
    /// compile).
    ///
    /// Emitted as a `Severity::Error` when a type argument supplied to a
    /// generic structure (`name<arg>`) does not satisfy the declared bound on
    /// the corresponding type parameter (e.g. `Coupling<NotMotion>` when
    /// `Coupling<P: HasMotion>` requires `P` to conform to `HasMotion`).
    ///
    /// Canonical message form:
    ///   `"type argument '<arg>' for '<name>' does not satisfy bound '<Trait>'"`.
    /// with a label at the annotation span.
    ///
    /// Distinct from [`UnresolvedType`] / [`AmbiguousAssocType`]; those codes
    /// address name-resolution failures rather than bound violations.
    /// This code is ONLY emitted on the structure-member-annotation path
    /// (value_cells); sub-component and fn-call paths keep code-less
    /// diagnostics per PRD §7.3.
    ///
    /// PRD mnemonic: `E_TYPE_ARG_BOUND`.
    /// See `docs/prds/type-args-and-assoc-type-projection.md` §4.2, §9.
    TypeArgBound,
    /// Origin: `crates/reify-compiler/src/type_resolution.rs`
    /// (`validate_pub_parametric_alias_def_site` case (c), called from
    /// `phase_validate_pub_parametric_alias_defs` in `aliases_phase.rs`).
    ///
    /// Emitted as a `Severity::Error` at the definition of a `pub` parametric
    /// type alias whose body names a type alias the same module declares
    /// without `pub` (task 10297). This is a visibility policy: a pub alias's
    /// meaning must not depend on a name its importers cannot see or name. It
    /// does not prevent a resolution failure, since the exported body scope
    /// carries the non-pub alias and an importer would resolve the body
    /// correctly. Aliases seeded into the module from the stdlib or an import
    /// are pub where they are declared and are allowed.
    ///
    /// Canonical message form:
    ///   `"pub type alias '<pub>' names non-pub type alias '<name>'; a pub
    ///    alias must not depend on a name its importers cannot see — mark
    ///    '<name>' pub or make '<pub>' non-pub"`
    /// with a label at the pub alias's span.
    ///
    /// Distinct from [`UnresolvedType`], which fires when a name is unknown;
    /// here the name resolves, but only inside its own module.
    NonPubAliasInPubAlias,
    /// Origin: `crates/reify-compiler/src/type_resolution.rs`
    /// (`resolve_type_expr_with_aliases_kinded`, the trait-with-args
    /// intercept arm placed immediately after the 4603 structure-with-args
    /// arm and before simple-name resolution).
    ///
    /// Emitted as a `Severity::Error` when a type annotation of the form
    /// `name<args…>` names a **trait** (`name` ∈ `trait_names`) together with
    /// one or more type arguments. Trait type-arguments are not yet
    /// supported by the language; before this code existed, the resolver
    /// fell through to the simple-name path and silently produced a bare
    /// `Type::TraitObject(name)` with the arguments dropped and no
    /// diagnostic. A single label is attached at the type-expression span,
    /// and the resolver returns `Some(Type::Error)` (poison, anti-cascade —
    /// the `BareScalarType` pattern) so exactly one clean diagnostic is seen
    /// per occurrence.
    ///
    /// Canonical message form (the `E_TYPE_ARG_ON_TRAIT:` mnemonic is
    /// embedded in the message text itself, since `DiagnosticCode` has no
    /// code→mnemonic map and the CLI signal must be stderr-visible):
    ///   `"E_TYPE_ARG_ON_TRAIT: trait '<name>' does not accept type
    ///    arguments (given '<args-as-written>'); trait type-arguments are
    ///    not yet supported"`
    /// with the trait name and its type argument(s) rendered as written
    /// (via `TypeExpr`'s `Display` impl).
    ///
    /// Empty `type_args` keeps `Type::TraitObject` resolution byte-identical
    /// (this code is not emitted in that case). Structures keep the 4603
    /// `Type::Applied` path checked by [`TypeArgArity`] / [`TypeArgBound`] —
    /// the structure arm runs first, so a name that is both a structure and
    /// a trait with args resolves via `Type::Applied`, not this rejection.
    ///
    /// Distinct from [`TypeArgArity`] / [`TypeArgBound`] (structure-only
    /// `Type::Applied`-path arity/bound codes; this code instead fires on
    /// the trait-name path, before any `Type::Applied` is ever constructed)
    /// and from [`UnresolvedType`] (a name-resolution failure — here the
    /// name resolves fine, its type arguments are the problem).
    ///
    /// PRD mnemonic: `E_TYPE_ARG_ON_TRAIT`.
    /// See `docs/prds/v0_6/compiler-type-hygiene.md` §3 decision 1, §7.1.
    TypeArgOnTrait,
    /// Origin: `crates/reify-compiler/src/expr.rs` (BinOp::Pow + Scalar branch).
    ///
    /// Emitted as a `Severity::Error` when a dimensioned (`Scalar<Q>`) value is
    /// raised to an integer literal exponent whose value overflows `i8` (i.e. lies
    /// outside `[-128, 127]`).  PRD §4.3 requires the dimension vector `Q^n` to be
    /// computed at compile time, which requires the exponent to fit in the `i8`
    /// slot accepted by `DimensionVector::pow(i8)`.
    ///
    /// Distinct from [`NonIntegerExponentOnDimensioned`] (which rejects non-integer
    /// or non-literal exponents) and from [`UnitExponentOutOfRange`] (the exponent
    /// written inside a unit literal, e.g. `5mm^256` without spaces).  A dedicated
    /// code keeps the value-level path's coded-diagnostic convention and lets
    /// compile tests assert on `d.code` rather than on message substrings.
    ///
    /// Canonical message form:
    ///   `"exponent <n> is out of range for dimensioned `^`; must fit in i8 ([-128, 127])"`
    /// with a label `"exponent out of range"` on the exponent span.
    ///
    /// The result type is poisoned to `Type::Error` (anti-cascade), mirroring the
    /// adjacent [`NonIntegerExponentOnDimensioned`] branch.
    ///
    /// The PRD-prose mnemonic for this code is `E_EXPONENT_OUT_OF_RANGE`
    /// (severity convention: `E_*` → Error).
    ExponentOutOfRange,
    /// Origin: `crates/reify-compiler/src/expr.rs` (the `BinOp::Mul`/`BinOp::Div`
    /// arm), via `type_compat::infer_mul_div_result` returning
    /// `MulDivRefusal::DimensionOverflow`.
    ///
    /// Emitted as a `Severity::Error` when the combined dimension of a
    /// value-level `*` or `/` has an exponent that does not fit `Rational`
    /// (`i16/i16`). Example: `1m^1/31 * 1m^1/37 * 1m^1/41`, whose Length
    /// exponent needs denominator 47027.
    ///
    /// Canonical message form:
    ///   `"the combined dimension of `<left>` <op> `<right>` has an exponent out of range"`
    /// with a label `"combined dimension out of range"` on the operator node.
    ///
    /// The result type is poisoned to `Type::Error` (anti-cascade); the runtime
    /// `eval_mul`/`eval_div` arm yields `Undef`.
    ///
    /// Second origin: `crates/reify-compiler/src/expr.rs`
    /// (`poison_builtin_dimension_overflow`), when
    /// `math_signatures::math_fn_result_type` returns `ResultDimensionOverflow`
    /// for a `sqrt`, `dot`, `cross`, `outer`, `determinant` or `inverse` call
    /// whose result dimension has an exponent that does not fit `Rational`.
    /// Example: `sqrt(sqrt(1m^1/127 * 1m^1/126))`, whose Length exponent needs
    /// denominator 64008. Canonical message form, naming the builtin and its
    /// argument types:
    ///   `"the result dimension of `<name>(<arg type>, …)` has an exponent out of range"`
    /// with a label `"result dimension out of range"` on the call node. The
    /// result type is poisoned to `Type::Error`; the eval-side builtin yields
    /// `Undef`.
    ///
    /// Distinct from [`ExponentOutOfRange`], which is a WRITTEN `^` literal
    /// outside `i8`; this code is a COMPUTED exponent outside `Rational`. Also
    /// distinct from [`UnitDimensionOverflow`], the same overflow while folding
    /// the unit of a single quantity literal (`1m^1/127*m^1/126*m^1/125`).
    ///
    /// The PRD-prose mnemonic for this code is `E_DIMENSION_EXPONENT_OVERFLOW`
    /// (severity convention: `E_*` → Error).
    DimensionExponentOverflow,
    /// Origin: `crates/reify-compiler/src/units.rs`
    /// (`unit_resolve_error_to_diagnostic`, the `UnitResolveError::UnknownUnit`
    /// arm), reached from `expr.rs` (the `ExprKind::QuantityLiteral` arm, for
    /// a bare unit and for a compound one alike) and from `type_resolution.rs`
    /// (a unit declaration's compound conversion expression). Second origin:
    /// `crates/reify-compiler/src/type_resolution.rs` (`evaluate_const_expr`,
    /// the bare-unit arm of a unit declaration's conversion expression), which
    /// keeps its own message.
    ///
    /// Emitted as a `Severity::Error` when a quantity literal's unit, or an
    /// atom of a compound unit (`5xyz`, `5kgg/m`), names no unit. A name
    /// resolves against the module's unit registry first and then the builtin
    /// unit table (`lookup_unit_atom` for a compound atom), so this fires only
    /// when the name is in neither.
    ///
    /// Canonical message form:
    ///   `"unknown unit: <name>"`
    /// with a label `"unrecognized unit"` on the quantity literal. The bare
    /// conversion-expression arm instead says
    ///   `"unknown unit '<name>' in unit conversion expression"`
    /// with the same label.
    ///
    /// The PRD-prose mnemonic for this code is `E_UNKNOWN_UNIT`
    /// (severity convention: `E_*` → Error).
    UnknownUnit,
    /// Origin: `crates/reify-compiler/src/units.rs`
    /// (`unit_resolve_error_to_diagnostic`, the
    /// `UnitResolveError::AffineUnitInCompound` arm), reached from `expr.rs`
    /// (the `ExprKind::QuantityLiteral` compound arm) and from
    /// `type_resolution.rs` (a unit declaration's compound conversion
    /// expression).
    ///
    /// Emitted as a `Severity::Error` when a unit with an additive offset
    /// (`degC`, `degF`) appears inside a compound unit literal (`5degC/m`),
    /// where an offset has no meaning. A bare affine literal such as `20degC`
    /// is NOT this: it takes the standalone offset path and compiles.
    ///
    /// Canonical message form:
    ///   `"affine (offset) unit '<name>' cannot be used in a compound unit expression"`
    /// with a label `"affine unit in compound"` on the quantity literal.
    ///
    /// The PRD-prose mnemonic for this code is `E_AFFINE_UNIT_IN_COMPOUND`
    /// (severity convention: `E_*` → Error).
    AffineUnitInCompound,
    /// Origin: `crates/reify-compiler/src/units.rs`
    /// (`unit_resolve_error_to_diagnostic`, the
    /// `UnitResolveError::ExponentOutOfRange` arm), reached from `expr.rs`
    /// (the `ExprKind::QuantityLiteral` compound arm) and from
    /// `type_resolution.rs` (a unit declaration's compound conversion
    /// expression).
    ///
    /// Emitted as a `Severity::Error` when an exponent `^p/q` written inside a
    /// unit literal fails `reify_core::unit_exponent_in_range`, which bounds
    /// the numerator AND the denominator to `i8`. Example: `5mm^200`.
    ///
    /// Canonical message form:
    ///   `"unit exponent <p/q> out of range"`
    /// with a label `"exponent out of range"` on the quantity literal.
    ///
    /// Distinct from [`ExponentOutOfRange`], the spaced value-level `^`
    /// (`5mm ^ 200`) whose integer exponent must fit `i8`.
    ///
    /// The PRD-prose mnemonic for this code is `E_UNIT_EXPONENT_OUT_OF_RANGE`
    /// (severity convention: `E_*` → Error).
    UnitExponentOutOfRange,
    /// Origin: `crates/reify-compiler/src/units.rs`
    /// (`unit_resolve_error_to_diagnostic`, the
    /// `UnitResolveError::DimensionOverflow` arm), reached from `expr.rs`
    /// (the `ExprKind::QuantityLiteral` compound arm) and from
    /// `type_resolution.rs` (a unit declaration's compound conversion
    /// expression).
    ///
    /// Emitted as a `Severity::Error` when the folded dimension of a unit
    /// literal has an exponent that does not fit `Rational`, although each
    /// written exponent is in range. Example: `1m^1/127*m^1/126*m^1/125`, whose
    /// Length exponent needs denominator 2000250.
    ///
    /// Canonical message form:
    ///   `"the unit expression's combined dimension has an exponent out of range"`
    /// with a label `"dimension exponent out of range"` on the quantity literal.
    ///
    /// Distinct from [`DimensionExponentOverflow`], the same overflow from a
    /// value-level `*`/`/` between values or from a builtin's result dimension.
    ///
    /// The PRD-prose mnemonic for this code is `E_UNIT_DIMENSION_OVERFLOW`
    /// (severity convention: `E_*` → Error).
    UnitDimensionOverflow,
    /// Origin: `crates/reify-compiler/src/expr.rs`
    /// (`ExprKind::FunctionCall` arm — semantic gate for VALUE-position `auto`).
    ///
    /// Canonical message form:
    /// `"auto is not allowed in a function-call argument (function '<name>'); \
    ///  to expose a free parameter, declare `param <name> = auto` at a binding site instead"`.
    ///
    /// Emitted as `Severity::Error` when an `ExprKind::Auto` node reaches a
    /// FUNCTION-call argument position.  Structure construction (`Bolt(length: auto)`)
    /// is explicitly exempt: named-arg `auto` at a construction site adopts
    /// determinacy-Auto on the field cell, which is resolved by downstream task ε;
    /// only non-structure callees trigger this gate.
    ///
    /// The result is poisoned to `Type::Error` (anti-cascade), with a label at
    /// the offending `auto` argument's span.  Only the first offending argument
    /// is reported per call site (subsequent `auto` args are suppressed to avoid
    /// multiplied noise).
    ///
    /// The PRD-prose mnemonic for this code is `E_AUTO_NOT_AT_BINDING_SITE`
    /// (see `docs/prds/auto-binding-site-positions.md` §"δ — function-call gate").
    ///
    /// **Distinction from `AutoTypeParam*` family.** The existing
    /// `AutoTypeParam*` codes (`AutoTypeParamPoolOverflow`, `AutoTypeParamNoCandidate`,
    /// etc.) all concern TYPE-POSITION `auto:` bindings resolved during phase-C
    /// auto-type-param resolution.  This code is VALUE-POSITION: it fires when
    /// the `auto` keyword appears as a VALUE argument to a function, not as a
    /// type-bound annotation.
    AutoNotAtBindingSite,
    /// Origin: `crates/reify-stdlib/src/flexures/diagnostics.rs::flexure_diagnose`
    /// (task 3871 — PRD `docs/prds/v0_3/compliant-joints.md` §5.3 "max stress
    /// at declared range endpoint" / §10.1 worked examples).
    ///
    /// Canonical message form:
    /// `"flexure surface stress <max_stress> exceeds material yield <yield> at the declared range endpoint (safety factor <sf>); narrow the operating range to ±<safe_angle>"`.
    ///
    /// Emitted as a `Severity::Warning` by the PRB-ctor success-path hook
    /// (`flexure_diagnose`, dispatched from reify-expr's `FunctionCall` arm)
    /// when a flexure's cached `FlexureCompliance.at_yield` is `true` — i.e. the
    /// peak bending stress at the user-declared operating-range endpoint reaches
    /// or exceeds the material yield stress (PRD §5.3). The constructor still
    /// returns a valid joint; the warning, not a poisoned `Undef`, is the
    /// user-facing signal that the declared range over-stresses the flexure.
    ///
    /// The PRD-prose mnemonic for this code is `W_FLEXURE_YIELDING`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FlexureYielding,
    /// Origin: `crates/reify-stdlib/src/flexures/diagnostics.rs::flexure_diagnose`
    /// (task 3871 — PRD `docs/prds/v0_3/compliant-joints.md` §5.3 / §1; the ±5°
    /// PRB small-deflection validity bound, Howell §5).
    ///
    /// Canonical message form:
    /// `"flexure declared operating range ±<declared> exceeds the ±5° PRB small-deflection validity bound; results beyond this angle require nonlinear FEA (see docs/prds/v0_3/compliant-joints.md §5.3)"`.
    ///
    /// Emitted as a `Severity::Warning` by the PRB-ctor success-path hook when
    /// the user-declared operating range is wider than the pseudo-rigid-body
    /// small-deflection validity bound (±5°). The PRB closed-form stiffness loses
    /// fidelity past this angle; the warning cites the 5° bound and the
    /// bookmarked nonlinear-FEA escalation path.
    ///
    /// The PRD-prose mnemonic for this code is `W_FLEXURE_PRB_OUT_OF_RANGE`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FlexurePrbOutOfRange,
    /// Origin: `crates/reify-stdlib/src/flexures/diagnostics.rs::flexure_diagnose`
    /// (task 3871 — PRD `docs/prds/v0_3/compliant-joints.md` §1 fatigue-advisory).
    ///
    /// Canonical message form:
    /// `"flexure constructed without a fatigue check; cyclic flexures should be checked against the material endurance limit (informational)"`.
    ///
    /// Emitted as a `Severity::Info` once per eval session (deduped per
    /// diagnostics sink at the reify-expr emission layer) the first time any PRB
    /// flexure constructor is evaluated. It is a standing advisory that the v0.3
    /// flexure surface does not perform fatigue / endurance-limit checking, not a
    /// per-flexure defect — hence once-per-session, Info severity.
    ///
    /// The PRD-prose mnemonic for this code is `W_FLEXURE_FATIGUE_CHECK_MISSING`
    /// (the `W_*` prefix is the PRD spelling; this code is emitted at
    /// `Severity::Info` per §1's "informational" qualifier — the advisory must
    /// not fail a build or be filtered out as a hard warning).
    FlexureFatigueCheckMissing,
    /// Origin: `crates/reify-stdlib/src/flexures/diagnostics.rs::flexure_diagnose`
    /// (task 3871 — PRD `docs/prds/v0_3/compliant-joints.md` §1 geometry
    /// validity: thickness < length, t < 2r for notches, PRB aspect ratio).
    ///
    /// Canonical message form:
    /// `"flexure geometry is degenerate: <reason> (e.g. thickness ≥ length, or notch thickness ≥ 2·radius); no valid pseudo-rigid-body joint can be constructed"`.
    ///
    /// Emitted as a `Severity::Error` by the PRB-ctor hook when a constructor
    /// returns `Value::Undef` AND the argument geometry is degenerate per §1
    /// (re-classified from args by `common::classify_geometry_invalid`). Other
    /// `Undef` causes (bad material, bad axis, wrong arity) do NOT emit this code
    /// — only geometry violations, mirroring how `stackup_diagnose` re-classifies
    /// on the `Undef` path.
    ///
    /// The PRD-prose mnemonic for this code is `E_FLEXURE_GEOMETRY_INVALID`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FlexureGeometryInvalid,
    /// Origin: `crates/reify-stdlib/src/flexures/diagnostics.rs::flexure_diagnose`
    /// (task 4547 — Disposition 5; PRD `docs/prds/v0_3/compliant-joints.md` §4.2
    /// `flexure_compliance(joint)` accessor).
    ///
    /// Canonical message form:
    /// `"W_FLEXURE_NON_JOINT_ARG: flexure_compliance() was called on a value that is not a flexure joint; the accessor returns a sentinel-zero compliance record, masking the misuse"`.
    ///
    /// Emitted as a `Severity::Warning` by the eval-time `flexure_diagnose`
    /// `__flexure_compliance_get` arm when the accessor's argument is NOT a joint
    /// `Value::Map` carrying the reserved hidden `__flexure_compliance` record
    /// (e.g. a fabricated `FlexureJoint()`). A real joint argument emits nothing.
    ///
    /// RETAINED AS DEFENSE-IN-DEPTH, not superseded (task #5476, PRD
    /// `docs/prds/v0_6/placeholder-type-eradication-ratchet.md` §3.6). The DSL
    /// accessor is now `flexure_compliance(joint: FlexureJoint)`, so the bare-
    /// literal case this warning was originally written for — any `Length`, e.g.
    /// `5mm`, silently matching the old `joint: Length` placeholder and yielding a
    /// sentinel-zero record — is a hard compile Error carrying
    /// [`DiagnosticCode::NoMatchingOverload`]. What remains is the narrower
    /// residual hole the type cannot close: `FlexureJoint` must be spellable in
    /// that public signature, so a bare `FlexureJoint()` fabrication is
    /// statically legal while carrying no `__flexure_compliance` cache entry.
    /// This warning is the arm that keeps that case loud — INV-SF-5 bans a
    /// placeholder being both statically and dynamically silent.
    ///
    /// The PRD-prose mnemonic for this code is `W_FLEXURE_NON_JOINT_ARG`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FlexureNonJointArg,
    /// Origin: `crates/reify-compiler/src/entity.rs::compile_entity`
    /// (objective-build site, task 4010 — PRD
    /// `docs/prds/v0_6/constraint-solver-completion.md` task ζ §3.3/§6.3
    /// boundary-sketch B3).
    ///
    /// Canonical message prefix: `"E_OBJECTIVE_CONFLICT: ..."`.
    ///
    /// Emitted as a `Severity::Error` when an entity's `ObjectiveSet` has
    /// `combination == WeightedSum`, more than one term, every term at default
    /// weight (1.0) and priority (0), and at least one pair of terms with
    /// **opposite sense** (`Minimize` vs `Maximize`) over **distinct
    /// expressions** (compared by `CompiledExpr.content_hash`). This is the
    /// PRD §6.3 "conflict without weighting = error" predicate.
    ///
    /// Correctly excluded cases:
    /// - Two same-sense default-weight terms (`minimize mass` + `minimize cost`)
    ///   — equal-weight sum (B2); see β's `objective_set_lowering` test.
    /// - A single objective.
    /// - Mixed-sense over the **same** expression (`minimize mass` + `maximize mass`)
    ///   — the "distinct expressions" qualifier.
    /// - Any `Lexicographic` combination (not yet source-reachable per §5).
    ///
    /// The three escapes named in the diagnostic message are:
    /// (1) assign non-default weights, (2) assign non-default priorities,
    /// (3) combine objectives into one expression before `minimize`/`maximize`.
    ///
    /// The PRD-prose mnemonic is `E_OBJECTIVE_CONFLICT`
    /// (severity convention: `E_*` → Error).
    ObjectiveConflict,
    /// Origin: `crates/reify-compiler/src/entity.rs` (objective-build site,
    /// task α #5018 — PRD
    /// `docs/prds/v0_6/multi-aspect-objective-units-coherence.md`).
    ///
    /// Canonical message prefix: `"E_OBJECTIVE_MIXED_DIMENSION: ..."`, naming
    /// both the first term's dimension and the offending differing dimension
    /// (e.g. `"...objective terms have incoherent dimensions: 'Money' vs
    /// 'Mass'..."`), with a primary label on the offending term's span and a
    /// secondary label on the first term's span.
    ///
    /// Emitted as a `Severity::Error` when an entity's `ObjectiveSet` has
    /// `combination == WeightedSum`, more than one term, and
    /// `reify_ir::objective_terms_coherent(&obj.terms)` returns
    /// `Err(DimensionIncoherence { .. })` — i.e. not every term's
    /// `expr.result_type` shares the same `DimensionVector` (PRD D2/I-UNITS:
    /// "all terms share ONE dimension", not "each term dimensionless"). This
    /// is a STATIC check (no eval) so it fires at compile time, before any
    /// solve — covering every authored multi-term objective.
    ///
    /// Correctly excluded cases (mirroring `ObjectiveConflict`'s exclusions):
    /// - A single objective (no multi-term fold to be incoherent).
    /// - Multi-term sets that are all the same dimension, including all-Money
    ///   (the shipped single-aspect-cost pattern) and all-dimensionless.
    ///
    /// A dedicated code is minted rather than reusing `DimensionMismatch`
    /// (Add/Sub operator-level mismatch) or `ObjectiveConflict` (opposite-sense
    /// terms over the same unit) because the semantics differ: this code
    /// covers same-sense or unrelated-sense multi-term `WeightedSum` folds
    /// whose terms are not commensurable at all — summing them (each term
    /// contributes its weight times `v = eval_expr(term.expr).as_f64()`, which
    /// strips the dimension) produces a physically meaningless scalar with no
    /// prior diagnostic.
    ///
    /// The PRD-prose mnemonic for this code is `E_OBJECTIVE_MIXED_DIMENSION`
    /// (severity convention: `E_*` → Error).
    ObjectiveDimensionIncoherent,
    /// Origin:
    /// `crates/reify-compiler/src/compile_builder/post_passes.rs::phase_inert_objective_check`
    /// (module-level post-pass, task γ #5417 — PRD
    /// `docs/prds/v0_6/declared-intent-consumption-accounting.md` §3 decision 3
    /// / §4.2).
    ///
    /// Canonical message prefix: `"E_OBJECTIVE_INERT: ..."`, naming the
    /// entity, the objective sense, and the full set of never-auto cells the
    /// objective reads, with a label anchored on one of those cells'
    /// `ValueCellDecl.span`.
    ///
    /// Emitted as a `Severity::Error` when a template's declared
    /// `minimize`/`maximize` is *structurally inert*: every value it reads
    /// resolves, within the module, to a cell that can never be `auto` —
    /// so the objective can never influence any solved value (the INV-SF-3
    /// silently-useless-intent failure this PRD exists to eradicate). This is
    /// a STATIC check (no eval) and therefore gates `reify check`.
    ///
    /// The predicate fires only on a positive proof and bails conservatively
    /// on every ambiguity, so a false `ObjectiveInert` is structurally
    /// impossible. Correctly excluded cases:
    /// - Any objective term containing an opaque node (`MethodCall` such as
    ///   `minimize cost(self.descendants)`, structural query, `Lambda`,
    ///   `CrossSubGeometryRef`, or an `Error`-typed subexpr) — these carry
    ///   zero compile-time `ValueRef`s yet genuinely couple to a child's auto
    ///   at eval time.
    /// - A pure-literal objective (`minimize 1mm`) — empty resolvable-ref set.
    /// - Any ref that does not resolve to a cell of the template.
    /// - An objective transitively reaching an `auto` cell through a
    ///   `let`/`default_expr` chain.
    /// - An auto living in `guarded_groups[*].{members,else_members}` (a
    ///   `where`-clause auto) rather than in `value_cells`.
    /// - A cell auto-overridden at a sub-instance elsewhere in the module
    ///   (`sub c : Child { k = auto }`), which makes `Child`'s objective
    ///   genuinely governing.
    /// - Purpose objectives, which live on `CompiledPurpose.objective` and are
    ///   excluded structurally (the post-pass never touches them).
    ///
    /// The PRD-prose mnemonic for this code is `E_OBJECTIVE_INERT`
    /// (severity convention: `E_*` → Error).
    ObjectiveInert,
    /// Origin: `crates/reify-eval/src/engine_eval.rs` (the objective solve
    /// paths — single-scope and merged-cluster — beside the #4804
    /// `W_SOLVER_OPTIMALITY_UNPROVEN` sites; task γ #5417 — PRD
    /// `docs/prds/v0_6/declared-intent-consumption-accounting.md` §3 decision 3
    /// / §4.2).
    ///
    /// Canonical message prefix: `"E_OBJECTIVE_UNCONSUMED: ..."`, naming the
    /// scope, the declared objective, and the FULL set of unconsumed autos —
    /// one diagnostic per objective declaration (the #5014 aggregation rule),
    /// never one per component or per solver trial.
    ///
    /// Emitted as a `Severity::Error` at eval time when a *user-declared*
    /// objective transitively reaches at least one `auto` param, yet ZERO
    /// solver components consumed that objective — the
    /// `reify_constraints::objective_consumption` fact is `NoComponents`,
    /// `NoAutoParams`, or `FallbackComponentZero` — and at least one reached
    /// auto is still unbound after the run. The canonical shape is a purely
    /// unconstrained optimisation (`param a = auto(free)` +
    /// `minimize (a-3.0)*(a-3.0)` with no constraints), where the
    /// decomposition builds zero components and the registry drops the
    /// objective silently.
    ///
    /// Correctly excluded cases:
    /// - A governing objective whose autos a solving component consumed
    ///   (`Consumed { .. }`) — the healthy case.
    /// - The *vacuous-healthy* case: every objective-reachable auto is
    ///   concretely bound this run (connector-pinned autos are partitioned
    ///   out of `auto_params`; solver-bound autos land in `resolved_params`).
    /// - Synthesised Chebyshev-centre objectives (task 4013), which by
    ///   definition have `template.objective == None`; the gate keys off
    ///   `template.objective.is_some()`.
    /// - A let-indirected objective, which is already transitively consumed
    ///   through `ResolutionProblem.dependent_cells`.
    ///
    /// The PRD-prose mnemonic for this code is `E_OBJECTIVE_UNCONSUMED`
    /// (severity convention: `E_*` → Error).
    ObjectiveUnconsumed,
    /// Origin: `crates/reify-eval/src/engine_eval.rs::detect_scope_coupling`.
    ///
    /// Severity: Warning — detection-only; no automatic fixup is attempted.
    ///
    /// The PRD-prose mnemonic for this code is `W_SCOPE_COUPLING`
    /// (severity convention: `W_*` → Warning).
    ///
    /// Emitted when a bottom-up (leaf-first) per-scope auto-resolution walk is
    /// an approximation: an ALREADY-RESOLVED (frozen) scope's auto cell is read
    /// by a constraint or objective in a *different* scope that resolves LATER
    /// in the walk.  The diagnostic names the frozen scope (leaf), the later
    /// scope (reader), and the crossing `ValueCellId`.
    ///
    /// References: PRD `docs/prds/v0_6/constraint-solver-completion.md` task λ,
    /// §3.7 ("scope coupling"), §10.6 (detection-only boundary), and boundary
    /// sketch B11 (`reify check` prints `W_SCOPE_COUPLING`).
    ///
    /// **Detection-only**: coupling RESOLUTION (fixed-point iteration or
    /// re-ordering) is explicitly out of scope per PRD §10.  A future task may
    /// add resolution on top of this detection signal.
    ScopeCoupling,
    /// Origin: `crates/reify-eval/src/engine_eval.rs` cluster-degrade emission,
    /// reading `resolve_order`'s structural cluster set (M-WHOLE α, task #5013).
    ///
    /// Severity: Warning — advisory degrade notice; the merged solve is not
    /// attempted, so bottom-up approximate resolution continues.
    ///
    /// The PRD-prose mnemonic for this code is `W_COUPLING_APPROXIMATED`
    /// (severity convention: `W_*` → Warning).
    ///
    /// A *graduation* of [`Self::ScopeCoupling`] (PRD
    /// `docs/prds/v0_6/whole-model-objective-coupling.md` §3.4/§5.1, BT2):
    /// emitted once per over-cap (or, in β, un-mergeable) cluster — a group of
    /// mutually-coupled scopes whose merged auto-dimension exceeds
    /// `WHOLE_MODEL_CLUSTER_DIM_CAP`, so the whole-model merged solve is skipped
    /// and the cluster falls back to bottom-up approximate resolution.  The
    /// diagnostic names the member scopes, the merged auto-dimension, and the
    /// cap.  For an over-cap SCC this replaces `W_SCOPE_COUPLING` (never both);
    /// within-cap SCCs keep emitting the generic `W_SCOPE_COUPLING`.
    ///
    /// Never-silent (`feedback_silent_defaults_pattern`): a cluster silently
    /// downgraded to approximate resolution is a user-surprise that must be
    /// reported.
    CouplingApproximated,
    /// Origin: `crates/reify-eval/src/engine_eval.rs::detect_ambiguous_inherited_objectives`.
    ///
    /// Severity: Warning — detection-only; no automatic fixup is attempted.
    ///
    /// The PRD-prose mnemonic for this code is `W_OBJECTIVE_INHERIT_AMBIGUOUS`
    /// (severity convention: `W_*` → Warning).
    ///
    /// Emitted when an objective-less structure is reachable as a sub-component
    /// under ≥2 containers carrying DISTINCT objectives.  No objective is
    /// inherited (the scope falls to its centrality/feasibility default); the
    /// diagnostic names the structure and all containers.
    ///
    /// Granularity: one warning per ambiguous structure, listing all containers
    /// (resolves PRD §13 open question OQ3 — "per structure listing containers").
    ///
    /// Honors INV-6 (loud, not silent): a structure silently falling through to
    /// the centrality/feasibility default when it has two distinct parent
    /// objectives is a user-surprise that must be reported.
    ///
    /// References: PRD `docs/prds/v0_6/objective-scope-inheritance.md` task δ,
    /// §3.4 ("multi-container reuse"), §6.4 (ambiguous inheritance), and
    /// boundary test BT8 (`reify check` prints `W_OBJECTIVE_INHERIT_AMBIGUOUS`).
    ObjectiveInheritAmbiguous,
    /// Origin: `crates/reify-eval/src/compute_targets/buckling.rs`
    /// (`solve_buckling_trampoline` option extractor — `buckling_unsupported_option_diagnostics`).
    ///
    /// Canonical message form:
    /// `"BucklingOptions.<param> = <value> is declared but not yet honored by the solver::buckling trampoline (the buckling kernel has no <param> input yet); solve falls back to the default <default>"`.
    ///
    /// Emitted as a `Severity::Warning` (PRD-prose mnemonic `W_BucklingOptionUnsupported`)
    /// when a declared-but-not-yet-honored `BucklingOptions` param (`mode`, `sigma`,
    /// `auto_dense`) is present AND set to a non-default value:
    ///   - `mode != "shift_invert"` (default from `solver_buckling.ri:84`)
    ///   - `sigma != 0.0`           (default from `solver_buckling.ri:85`)
    ///   - `auto_dense != true`     (default from `solver_buckling.ri:88`)
    ///
    /// One Warning is emitted per non-default unsupported param.  Absent fields
    /// and default values produce no diagnostic — robust to whether the eval
    /// pipeline materializes defaulted params or omits them.
    ///
    /// Firing on ANY non-default value (not just out-of-allowlist values) is more
    /// honest than allowlist validation because even a valid value like
    /// `mode: "dense"` is silently dropped today — the user deserves to know it
    /// has no effect.  The solve continues with kernel defaults (this is advisory,
    /// not an error).
    BucklingOptionUnsupported,
    /// Origin: `crates/reify-eval/src/modal_ops.rs` (`run_mechanism_modal`, the
    /// lumped `mechanism_modal_analysis` trampoline —
    /// `mechanism_shift_unsupported_diagnostic`).
    ///
    /// Canonical message form:
    /// `"W_ModalOptionUnsupported: ModalOptions.<param> = <value> is declared but not yet honored by the mechanism_modal_analysis (lumped) trampoline (<note>; #7263); solve falls back to the default <default>"`.
    ///
    /// Emitted as a `Severity::Warning` (PRD-prose mnemonic
    /// `W_ModalOptionUnsupported`) when `shift_frequency` is present and
    /// non-zero. The FEA `modal_analysis` path honors the shift and never emits
    /// it. Owner #7263 (shift-invert leaf ζ,
    /// `docs/prds/v0_6/shift-invert-eigensolve.md`) retires it by honoring the
    /// shift on the lumped path. Advisory: the solve continues at the default.
    ModalOptionUnsupported,
    /// Origin: `crates/reify-eval/src/compute_targets/buckling.rs` and
    /// `crates/reify-eval/src/modal_ops.rs`, via the shift-honoring solve paths
    /// (leaves γ #7260 and δ #7261).  Minted here unemitted by leaf α (#7258) so
    /// the two sibling wiring leaves do not both edit this file (PRD §10 α).
    ///
    /// Canonical message form — ONE template with an OPTIONAL count, never two
    /// drifting messages (PRD §5.4 precision limit):
    /// `"W_ShiftSkippedModes: the shift sigma = <σ> skipped [<N> ]mode(s) below it; the result is a window around sigma, not the bottom of the spectrum"`.
    ///
    /// Emitted as a `Severity::Warning` (PRD-prose mnemonic `W_ShiftSkippedModes`)
    /// when a shifted solve reports `EigenSolverResult.shift_skipped_modes == true`
    /// — i.e. some eigenvalue of the pencil lies strictly between zero and σ and is
    /// absent from the returned set.
    ///
    /// Advisory, not an error: inspecting a frequency band around σ is a
    /// legitimate use, so a user who never asks "what is the first mode?" is
    /// warned once and otherwise unobstructed.  Refusal lands on the incorrect
    /// USE instead — see `FirstModeNotInShiftedResult`.
    ///
    /// The count is optional because the two implementations differ in precision:
    /// the dense path computes the whole spectrum via QZ and counts exactly, while
    /// the Lanczos path's Cholesky/LU discriminator yields only a boolean (an exact
    /// count would need an inertia-revealing LDL^T that faer's sparse LU does not
    /// expose).  Omitting the count is always correct; including it is only correct
    /// on the dense path.
    ///
    /// References: PRD `docs/prds/v0_6/shift-invert-eigensolve.md` §5.4, contract
    /// clause C5, and boundary test BT4.
    ShiftSkippedModes,
    /// Origin: `crates/reify-solver-elastic/src/eigensolve.rs`, the shift-invert
    /// `K − σB` factorization dispatch (leaf β #7259).  Minted here unemitted by
    /// leaf α (#7258).
    ///
    /// Canonical message form:
    /// `"E_ShiftAtEigenvalue: the shift sigma = <σ> lies on an eigenvalue of the pencil, so K − sigma·B is singular; move sigma off the eigenvalue"`.
    ///
    /// Emitted as a `Severity::Error` (PRD-prose mnemonic `E_ShiftAtEigenvalue`)
    /// when the shifted factorization detects a singular or numerically degenerate
    /// `K − σB`.  Detection is two-part, because faer's
    /// `LuError::SymbolicSingular` reports only STRUCTURAL rank deficiency —
    /// partial-pivot LU on a numerically tiny pivot returns `Ok` and yields
    /// garbage: (1) the symbolic-singular error directly, and (2) a
    /// post-factorization guard on the recovered spectrum (non-finite λ, or a
    /// back-substitution residual above the documented threshold).
    ///
    /// NO automatic perturbation is performed.  Nudging σ and continuing is
    /// exactly the silent-substitution class this PRD exists to close; if
    /// perturbation is ever wanted it arrives as an explicit opt-in knob, never as
    /// a default.  The message therefore names the offending σ and tells the author
    /// to move it.
    ///
    /// This code has no counterpart on the DENSE path: `solve_eigen_dense` never
    /// forms `K − σB` (σ is a sort key there, not a factorization), so contract
    /// clause C6 is satisfied vacuously and σ on an eigenvalue is a well-posed
    /// selection rather than a failure.
    ///
    /// References: PRD `docs/prds/v0_6/shift-invert-eigensolve.md` §5.3, contract
    /// clause C6, and boundary test BT5.
    ShiftAtEigenvalue,
    /// Origin: the three `modes[0]` helpers — `critical_load`,
    /// `safety_factor_buckling` (`crates/reify-eval/src/compute_targets/buckling.rs`)
    /// and `first_frequency` (`crates/reify-eval/src/modal_ops.rs`) — once leaf ε
    /// (#7262) converts them from pure `.ri` bodies to `@optimized` trampolines.
    /// Minted here unemitted by leaf α (#7258).
    ///
    /// Canonical message form:
    /// `"E_FirstModeNotInShiftedResult: <helper> cannot answer 'what is the first mode?' — the solve used shift sigma = <σ>, which skipped mode(s) below it, so the first mode is not in the result"`.
    ///
    /// Emitted as a `Severity::Error` (PRD-prose mnemonic
    /// `E_FirstModeNotInShiftedResult`) when one of those helpers is handed a
    /// result whose C5 provenance says modes were skipped.  Without the refusal the
    /// helper returns the multiplier of whichever mode was nearest σ, which is
    /// HIGHER than the true first mode — the unconservative direction: a column
    /// reported to hold 160 kN that buckles at 41 kN, or a fundamental reported at
    /// 300 Hz that is really at 30 Hz.
    ///
    /// The refusal mechanism is a coded Error, NOT `Value::Undef`: `Undef` is the
    /// silent-failure sentinel (INV-SF-1), which is the opposite of the loudness
    /// this PRD is for.  Per INV-SF-2 an `Error` exits `reify eval` non-zero, so the
    /// wrong number can never reach a report.
    ///
    /// References: PRD `docs/prds/v0_6/shift-invert-eigensolve.md` §5.4, contract
    /// clause C5, and boundary test BT4.
    FirstModeNotInShiftedResult,
    /// Origin: `crates/reify-compiler/src/diagnostics.rs::dup_member_key_error`,
    /// wired into the keyed-sub pre-pass in
    /// `crates/reify-compiler/src/entity.rs` (`MemberDecl::Sub` arm).
    ///
    /// Canonical message form:
    /// `"E_DUP_MEMBER_KEY: duplicate keyed member key '<key>' in keyed sub '<sub>'"`.
    ///
    /// Emitted as an `Error` when two members of the same `Keyed<T>`
    /// sub-collection declare the same author-assigned String key. Keys must be
    /// unique within one keyed collection (keys are author-assigned; no
    /// auto-keys), so a duplicate is a compile-time identity collision. Carries
    /// two labels: the duplicate occurrence ("duplicate key defined here") and
    /// the first occurrence ("first defined here"), mirroring the duplicate
    /// port-name / duplicate meta-key pre-pass diagnostics.
    ///
    /// The PRD-prose mnemonic for this code is `E_DUP_MEMBER_KEY`
    /// (see `docs/prds/keyed-collection-identity.md` task β).
    DuplicateMemberKey,
    /// Origin: `crates/reify-compiler/src/expr.rs` — `ExprKind::FunctionCall`
    /// compile path (task 4197 α).
    ///
    /// Canonical message form:
    /// `"E_DETERMINACY_INTRINSIC_SCOPE: <name> is a purpose-body determinacy
    /// intrinsic and may only appear as a top-level constraint inside a purpose body"`.
    ///
    /// Emitted as a `Severity::Error` when `AllParamsDetermined` or
    /// `AllGeometryDetermined` is used outside a purpose body (or in a nested
    /// sub-expression position that reaches `compile_expr` without being desugared
    /// by `compile_purpose`). These names are reserved as compiler-sugar intrinsics;
    /// they are not user-callable functions. The intrinsics are valid ONLY as
    /// direct top-level `constraint` members of a purpose body, where
    /// `compile_purpose` rewrites them to a `forall … determined(…)` AST before
    /// calling `compile_expr`.
    ///
    /// Returns a non-cascading poison literal (`Value::Undef, Type::Error`) so
    /// downstream expressions do not emit spurious follow-on errors.
    ///
    /// See also: `DeterminacyIntrinsicArg` (E_DETERMINACY_INTRINSIC_ARG) for
    /// the bad-argument variant fired when the intrinsic IS in a purpose body
    /// but with an invalid argument.
    DeterminacyIntrinsicScope,
    /// Origin: `crates/reify-compiler/src/traits.rs::compile_purpose` (task 4197 α).
    ///
    /// Canonical message form:
    /// `"E_DETERMINACY_INTRINSIC_ARG: <name> expects exactly one purpose-parameter
    /// (entity reference) argument"`.
    ///
    /// Emitted as a `Severity::Error` when `AllParamsDetermined` or
    /// `AllGeometryDetermined` appears as a top-level `constraint` in a purpose
    /// body but with an invalid argument: wrong arity (0 or ≥2 args), a
    /// non-identifier argument (e.g. a literal or computed expression), or an
    /// identifier that is not a registered purpose parameter. The argument MUST be
    /// exactly one bare identifier that resolves to a purpose parameter via
    /// `scope.purpose_param_root`.
    ///
    /// Returns a non-cascading poison placeholder constraint so constraint indices
    /// remain stable and exactly one diagnostic is emitted (anti-cascade policy).
    ///
    /// See also: `DeterminacyIntrinsicScope` (E_DETERMINACY_INTRINSIC_SCOPE) for
    /// the out-of-scope variant fired when the intrinsic is used outside a purpose
    /// constraint position entirely.
    DeterminacyIntrinsicArg,
    /// Origin: `crates/reify-eval/src/engine_fixpoint.rs::run_unified_pass`
    /// (task 4357 δ; unified build-DAG Stage B Tarjan-SCC discriminator).
    ///
    /// Canonical message form (one diagnostic per strongly-connected component):
    /// `"evaluation cycle detected: [<member>, <member>, …]"`, where each
    /// member is rendered via [`crate::NodeId::describe`] along a deterministic
    /// ordered path (mirroring the legacy `detect_let_cycle` `[a, b, c]` shape).
    ///
    /// Emitted as a `Severity::Error` when the online Kahn worklist leaves a
    /// residue whose induced subgraph contains a true cycle (`|SCC| > 1`, or a
    /// singleton carrying a self-edge). Singleton-no-self-edge residue members
    /// are stranded-downstream and do NOT emit this code. Kind-agnostic: detects
    /// value↔value, geom↔constraint, realization↔realization (GeomRef::Sub) and
    /// any other cross-kind cycle over the edges α's trace map encodes.
    ///
    /// Origin: `crates/reify-eval/src/engine_eval.rs::build_dependent_cells`
    /// stage (f) (task 5189 β; the JOINT-DRIVE SCC-admissibility guardrail, PRD
    /// `docs/prds/v0_6/whole-model-joint-drive-seam.md` §6.4).
    ///
    /// Canonical message form: `"circular value-cell dependency across the
    /// coupled solve scopes: [<entity.member>, …] -- …"`, sorted for
    /// determinism. Ids are rendered FULLY QUALIFIED because that detector is
    /// cross-template, so the bare member name the other sites use would be
    /// ambiguous.
    ///
    /// Emitted as a `Severity::Error` when the induced non-auto sub-DAG of the
    /// coupled dependent-cell set fails to sort completely. That length check IS
    /// the admissibility test: the node set excludes auto params by construction
    /// and the only admissible back-edge (the solver feedback edge) runs THROUGH
    /// an auto, so any Kahn drop is by construction an inadmissible data cycle.
    ///
    /// The PRD-prose mnemonic for this code is `E_EVAL_CYCLE`.
    EvalCycle,
    /// **Two disjoint emission sites** — shared code, disjoint code paths (no
    /// double-fire):
    ///
    /// **Origin 1:** `crates/reify-eval/src/engine_fixpoint.rs::run_unified_pass`
    /// (task 4357 δ; geometry-backed-constraint-on-auto guard).
    ///
    /// Canonical message form:
    /// `"unresolved constraint: <constraint-describe> transitively depends on
    /// auto parameter(s) through geometry-backed inputs"`.
    ///
    /// Emitted on the **build path** (`engine.build()` → `run_unified_pass`) as
    /// a `Severity::Error` when a constraint's transitive auto-read closure (its
    /// `realization_reads`, then each backing realization's `reads` +
    /// `realization_reads`, recursively) reaches an `auto` value cell
    /// (`ValueCellKind::is_auto`). The unified pass declines to solve that class.
    /// Independent of the cycle residue (a pure structural classifier over
    /// existing edges).
    ///
    /// **Origin 2:** `crates/reify-eval/src/engine_eval.rs::detect_unresolved_geometry_consumers`
    /// (task #4651 R1a; typed-consumption-site honest-decline).
    ///
    /// Canonical message form:
    /// `` "`<consumer>` could not be resolved: geometry-consumer builtins require
    /// a realized geometry kernel and are only resolvable on the
    /// build()/tessellate() path" ``.
    ///
    /// Emitted on the **pure value-eval surface** (`Engine::eval` /
    /// `eval_cached`) as a `Severity::Error` when a geometry-typed consumer
    /// builtin (`adjacent_faces`, `normal`, `closest_point`, `centroid`, `volume`,
    /// `area`, …) stays at `Value::Undef` after kernel-less evaluation — making
    /// the silent-Undef class loud (PRD §2 DD-4,
    /// `docs/prds/v0_6/value-eval-geometry-addressing.md`).
    ///
    /// The two surfaces are code-path-disjoint: `engine.build()` drives
    /// realization through `run_unified_pass` (Origin 1); `engine.eval()` /
    /// `eval_cached()` run the honest-decline detector (Origin 2). No
    /// double-fire is possible between them.
    ///
    /// The PRD-prose mnemonic for this code is `E_EVAL_UNRESOLVED`.
    EvalUnresolved,
    /// Origin: `crates/reify-eval/src/engine_constraints.rs::check_gdt_legality`
    /// (task 4475 β — GD&T zones β check-time legality diagnostics).
    ///
    /// Canonical message form:
    /// `"GD&T material modifier (MMC/LMC) is illegal for '<type_name>': this characteristic is RFS-only"`.
    ///
    /// Emitted as a `Severity::Error` when a callout instance (a `Value::StructureInstance`
    /// conforming to `GeometricTolerance`) carries `material_condition ∈ {MMC, LMC}` for a
    /// characteristic family that is RFS-only per ASME Y14.5-2018 — namely Form
    /// (`Flatness`, `Straightness`, `Circularity`, `Cylindricity`), Runout
    /// (`CircularRunout`, `TotalRunout`), and Profile (`ProfileOfSurface`,
    /// `ProfileOfLine`, `ProfileOfSurfaceRelated`, `ProfileOfLineRelated`).
    /// Orientation (`Parallelism`, `Perpendicularity`, `Angularity`) are FOS-eligible
    /// only when `zone_shape == Cylindrical`; when `zone_shape == Width` (the default)
    /// a modifier is also illegal and this code is emitted.
    ///
    /// The label is anchored at the ctor-let instantiation span (`ValueCellDecl.span`),
    /// which is the B7 "at the instantiation span" oracle.
    ///
    /// The PRD-prose mnemonic for this code is `E_GdtIllegalModifier`
    /// (severity convention: `E_*` → Error; see `docs/prds/v0_6/gdt-geometric-zones-and-containment.md` task β §11 Q3).
    GdtIllegalModifier,
    /// Origin: `crates/reify-eval/src/engine_constraints.rs::check_gdt_legality`
    /// (task 4475 β — GD&T zones β check-time legality diagnostics).
    ///
    /// Canonical message form:
    /// `"'<type_name>' was removed in ASME Y14.5-2018; use Position, ProfileOfSurface, or CircularRunout/TotalRunout instead"`.
    ///
    /// Emitted as a `Severity::Warning` (non-fatal) when a callout instance is of type
    /// `Concentricity` or `Symmetry`, both of which were removed from the standard in
    /// ASME Y14.5-2018. The warning fires unconditionally (independent of
    /// `material_condition`). `GdtIllegalModifier` is NOT additionally emitted for these
    /// types — the removal supersedes the modifier-legality question.
    ///
    /// The label is anchored at the ctor-let instantiation span (`ValueCellDecl.span`).
    ///
    /// The PRD-prose mnemonic for this code is `W_GdtRemoved2018`
    /// (severity convention: `W_*` → Warning; see `docs/prds/v0_6/gdt-geometric-zones-and-containment.md` task β §11 Q3).
    GdtRemoved2018,
    /// Origin: `crates/reify-compiler/src/expr.rs` (the `MemberAccess`
    /// datum-projection branch, geometric-relations β).
    ///
    /// Canonical message form:
    /// `"<type> has no projection '.<member>'"`, optionally followed by a
    /// `"; use .<member>"` redirect when an obvious alternative exists — e.g.
    /// `"Point3<Length> has no projection '.dir'"` (no redirect), but
    /// `"Plane has no projection '.dir'; use .normal"` (a plane's unique
    /// direction is its normal). The redirect hint is supplied by
    /// `datum_projection::datum_projection_unavailable_hint`.
    ///
    /// Emitted as a `Severity::Error` when a datum-projection member access
    /// (`.dir`/`.normal`/`.origin`/`.x`/`.y`/`.z`/`.xy_plane`) targets a receiver
    /// that has no such projection — e.g. `point.dir` (a `Point3` has no
    /// direction), or `plane.dir` (a `Plane` exposes `.normal`, not `.dir`). The
    /// access lowers to a poison literal (anti-cascade), so no further diagnostics
    /// fan out from the rejected member.
    ///
    /// Distinct from [`DatumProjectionAmbiguous`]: *unavailable* means the member
    /// does not exist on the receiver at all, whereas *ambiguous* means it could
    /// name several members and the author must pick one.
    ///
    /// The PRD-prose mnemonic for this code is `E_DATUM_PROJECTION_UNAVAILABLE`
    /// (severity convention: `E_*` → Error; see
    /// `docs/prds/v0_6/geometric-relations.md` §9 β).
    DatumProjectionUnavailable,
    /// Origin: `crates/reify-compiler/src/expr.rs` (the `MemberAccess`
    /// datum-projection branch, geometric-relations β).
    ///
    /// Canonical message form:
    /// `"ambiguous datum projection '.<member>' on <type>: it could be any of
    /// <members> — write one of those instead (e.g. write .<member>)"` (e.g.
    /// `"ambiguous datum projection '.dir' on Frame(3): it could be any of .x,
    /// .y, .z — write one of those instead (e.g. write .z)"`).
    ///
    /// Emitted as a `Severity::Error` when a *bare* datum projection could resolve
    /// to more than one member of the receiver — e.g. `frame.dir`/`frame.normal`
    /// on a `Frame(3)`, whose three basis directions `.x`/`.y`/`.z` are all
    /// candidates. The diagnostic names the disambiguating members; the access
    /// lowers to a poison literal (anti-cascade).
    ///
    /// Distinct from [`DatumProjectionUnavailable`]: *ambiguous* means the
    /// projection exists but is non-unique, whereas *unavailable* means it does
    /// not exist on the receiver at all.
    ///
    /// The PRD-prose mnemonic for this code is `E_DATUM_PROJECTION_AMBIGUOUS`
    /// (severity convention: `E_*` → Error; see
    /// `docs/prds/v0_6/geometric-relations.md` §9 β).
    DatumProjectionAmbiguous,
    /// Origin: `crates/reify-compiler/src/entity.rs` (the `MemberDecl::Relate`
    /// arm and the inline `SubDecl.relate_relations` check, geometric-relations δ).
    ///
    /// Canonical message form:
    /// `"relate member has type <T>, expected Relation"` — e.g. a Bool member
    /// (`relate { true }`) or a metric query (`relate { distance(p1, p2) }`,
    /// `Scalar<Length>`). A `relate { }` block — and its inline
    /// `sub … at … where { }` twin — accepts ONLY `Type::Relation` members
    /// (design §4/§7.3): a `drive` relation (`concentric`/`flush`/`offset`/…).
    ///
    /// Emitted as `Severity::Error` when a relate-block member's `result_type`
    /// is neither `Type::Relation` nor `Type::Error` (a `Type::Error` member is
    /// skipped — anti-cascade, so no second diagnostic piles onto an already-
    /// errored member). The 3-verb routing falls out of this single check with
    /// no name re-classification: a `check` verb types to `Bool` and a
    /// `derive`/`query` verb types to a metric, both failing the Relation check.
    ///
    /// The symmetric mirror is the constraint side rejecting `Type::Relation`
    /// (a Relation belongs in `relate {}`, not `constraint`; see the
    /// `MemberDecl::Constraint` arm).
    ///
    /// The PRD-prose mnemonic for this code is `E_RELATE_EXPECTS_RELATION`
    /// (severity convention: `E_*` → Error; see
    /// `docs/prds/v0_6/geometric-relations.md` §9 δ).
    RelateExpectsRelation,
    /// Origin: `crates/reify-compiler/src/relation_signatures.rs` (the `tangent`
    /// arm of `check_relation_arg_types`, geometric-relations tangent).
    ///
    /// Canonical message form:
    /// ``"tangent: no tangency between `Direction` and `Direction`; supported: \
    /// cylinder/cylinder tangent(Axis, Axis, r1, r2), …"``
    ///
    /// Emitted as `Severity::Error` when a `tangent` call's first two operand
    /// types do not classify into one of the four curated tangency combos
    /// (cylinder/cylinder `(Axis, Axis)`, cylinder/plane `(Axis, Plane)`,
    /// sphere/plane `(Point, Plane)`, sphere/sphere `(Point, Point)` — the plane
    /// combos in either operand order), or when the call's arity does not match
    /// the radius count that combo requires (one radius per CURVED surface: 3
    /// args for the plane combos, 4 for the curved/curved ones).
    ///
    /// Unlike the rest of the relation family, tangent's legality is a property
    /// of the operand PAIR rather than of either slot alone — `(Axis, Plane)` is
    /// a cylinder resting on a plane while `(Plane, Plane)` is two planes that
    /// never touch — so it cannot be policed through `relation_operand_datum`'s
    /// single-`ExpectedDatum`-across-both-slots table and gets its own arm.
    ///
    /// This must be a COMPILE-time rejection because the residual layer cannot
    /// fail loudly: an unhandled operand shape there contributes zero Jacobian
    /// rows, which the rank partition files as *redundant* with a 0 rank
    /// contribution and post-solve verification reads as residual `0.0` — a
    /// tangency request wholly ignored and reported as satisfied (the
    /// silent-failure class `docs/legibility/design-invariants.md` forbids).
    /// With this gate the residual layer's unsupported arm is unreachable from
    /// `.ri`.
    ///
    /// A radius slot carrying the wrong physical dimension is NOT this code — it
    /// draws the UNIT layer's `ArgTypeMismatch`, so a unit error and an
    /// unsupported geometry pairing stay distinguishable.
    ///
    /// The PRD-prose mnemonic for this code is `E_TANGENT_OPERANDS_UNSUPPORTED`
    /// (severity convention: `E_*` → Error).
    TangentOperandsUnsupported,
    /// Origin: `crates/reify-eval/src/relate_solve.rs` (the pre-solve
    /// trace-to-ground connectivity check in `solve_relate_scope`,
    /// geometric-relations η).
    ///
    /// Canonical message form:
    /// `"6 DOF — the assembly floats in `self`: ground a part"`. An assembly
    /// whose auto-placed (`at auto`) subs are not transitively connected to a
    /// grounded anchor — a non-auto ground sub, an explicit `ground(sub)`/`fix(sub)`,
    /// or any `self.*` datum operand — has no fixed reference frame: the whole
    /// relation cluster can rigidly translate/rotate in `self` (6 residual DOF),
    /// so the solver is globally under-constrained.
    ///
    /// Emitted as `Severity::Error` when the kernel-free connectivity check
    /// (union-find over the relation operand graph, nodes = auto subs ∪ a
    /// synthetic ground anchor) finds one or more auto subs unconnected to the
    /// anchor. The check runs *pre-solve* so the precise grounding error fires at
    /// `reify build` even when the OCCT kernel is unavailable, instead of an
    /// opaque under-constrained solver result.
    ///
    /// Distinct from θ's `W_UNDERDETERMINED` (a Warning about residual internal
    /// DOF after partial constraint): η's `E_ASSEMBLY_GLOBAL_FLOAT` is the Error
    /// for the assembly having NO ground reference at all.
    ///
    /// The PRD-prose mnemonic for this code is `E_ASSEMBLY_GLOBAL_FLOAT`
    /// (severity convention: `E_*` → Error; see
    /// `docs/prds/v0_6/geometric-relations.md` §9 η, design §6 B6).
    AssemblyGlobalFloat,
    /// Origin: `crates/reify-eval/src/relate_solve.rs` (the zero-auto static-
    /// verification arm of `solve_scopes`, DIC α).
    ///
    /// Canonical message form — the real text of the `dic_relate_static_violated`
    /// fixture's Error, pasted from
    /// `verify_static_scope_aggregates_violations_into_one_error`:
    /// `"relate: 2 relations not satisfied by the subs' fixed placements: \
    /// `concentric` requires bush.bore_axis and plate.boss_axis coincident \
    /// (0 mm apart) — off by 30 mm; `flush` requires bush.seat_plane and \
    /// plate.top_plane coplanar (flush, 0 mm offset) — off by 5 mm"` — ONE
    /// aggregated Error per relate block naming the full violated set, never one
    /// per relation. Each item names the relation, its operands, the geometric
    /// demand, and the measured MAGNITUDE in the unit the residual row carries
    /// (mm / degrees / a bare number).
    ///
    /// Only the header, up to the colon, is pinned by test
    /// (`verify_static_scope_headers_agree_in_number_at_both_sites`); the per-item
    /// tail here is illustrative. An earlier version of this example showed a
    /// wording the code never emitted.
    ///
    /// Emitted as `Severity::Error` when a relate scope has ZERO `at auto` subs
    /// — so there is nothing to solve for — and at least one of its relations
    /// evaluates to a residual ABOVE the assertion tolerance at the subs' fixed
    /// placements. Such a scope was previously skipped outright (the filter
    /// required a non-empty auto set), making a geometrically FALSE relate block
    /// a silent no-op that `reify check` reported as "All constraints
    /// satisfied." — the false green this code exists to kill
    /// (`docs/prds/v0_6/declared-intent-consumption-accounting.md` §3 decision 1,
    /// §4.4; `docs/legibility/design-invariants.md` INV-SF-3: a declared intent
    /// must be consumed or its non-consumption said out loud).
    ///
    /// Aggregation is load-bearing rather than stylistic: `dedup_diagnostics`
    /// (`crates/reify-cli/src/main.rs`) short-circuits on `code.is_some()`, so a
    /// CODED per-relation diagnostic would reach the user uncollapsed and spam
    /// one line per relation.
    ///
    /// Distinct from [`DiagnosticCode::AssemblyGlobalFloat`], which is about an
    /// auto-FUL scope having no ground reference; this code is the auto-FREE
    /// scope's verdict, where no pose is ever solved.
    ///
    /// The PRD-prose mnemonic for this code is `E_RELATE_STATIC_VIOLATED`
    /// (severity convention: `E_*` → Error; see
    /// `docs/prds/v0_6/declared-intent-consumption-accounting.md` §3 decision 1).
    RelateStaticViolated,
    /// Origin: `crates/reify-eval/src/relate_solve.rs` (the zero-auto static-
    /// verification arm of `solve_scopes`, DIC α).
    ///
    /// Canonical message form:
    /// `"relate: 1 relation could not be statically verified: `tangent` on \
    /// a.axis and b.plane could not be checked: there is no residual model for \
    /// `tangent` over these operand kinds"` — ONE aggregated Warning per relate
    /// block naming the full unverifiable set. Each item carries the REASON: an
    /// undecided relation's whole value to a reader is why it could not be
    /// decided.
    ///
    /// Only the header, up to the colon, is pinned by test
    /// (`verify_static_scope_headers_agree_in_number_at_both_sites`); the per-item
    /// tail here is illustrative. An earlier version of this example showed a
    /// wording the code never emitted.
    ///
    /// Emitted as `Severity::Warning` when a zero-auto relate scope carries a
    /// relation whose satisfaction this arm cannot DECIDE, rather than one it
    /// decided negatively. Two sources:
    /// 1. The relation was not MEASURED — no residual model covers its
    ///    name/operand-kind combination, an operand did not realize
    ///    (`Value::Undef` / absent), or it carries fewer than two realized sub
    ///    datums to compare (the `ground(sub)`/`fix(sub)` desugar's `self.frame`
    ///    anchor is the reachable case). The message says WHICH; the ordered arm
    ///    list lives with the code, in `verify_static_scope`.
    /// 2. An operand's sub carries a concrete `at <pose>` placement. Realized
    ///    datums are keyed by `(structure, member)` and are the structure's LOCAL
    ///    datums in its OWN identity frame — a declared sub pose is never
    ///    composed in — so judging such a scope would compare datums at the WRONG
    ///    configuration and yield a confidently WRONG verdict in either direction
    ///    (`docs/prds/v0_6/declared-intent-consumption-accounting.md` §10 open
    ///    question 5, decided as: say it is unverifiable and why).
    ///
    /// The empty-residual case MUST NOT be folded into "satisfied": an empty row
    /// vector and an all-zero row vector are different facts, and collapsing them
    /// would trade the false green this family exists to kill for a quieter one
    /// (INV-SF-3). Honest non-consumption beats a false verdict.
    ///
    /// The PRD-prose mnemonic for this code is `W_RELATE_STATIC_UNVERIFIABLE`
    /// (severity convention: `W_*` → Warning; see
    /// `docs/prds/v0_6/declared-intent-consumption-accounting.md` §4.4).
    ///
    /// NOT to be confused with the dropped `W_RELATE_NO_AUTO` of the
    /// placement-relations belt's δ leaf, which would have warned even when the
    /// assertion HOLDS; that leaf was superseded by this task at decompose
    /// (ratified 2026-07-25). A statically SATISFIED relate block is silent.
    RelateStaticUnverifiable,
    /// Origin: `crates/reify-compiler/src/conformance/mod.rs` (StructureRef nominal
    /// arg/default mismatch — task 4584).
    ///
    /// Emitted as `Severity::Error` in three sub-cases, differentiated by message text:
    /// 1. A constructor arg passed to a `Type::StructureRef` param has the wrong nominal
    ///    type (e.g. `ForcingTimeHistory(part: "beam", ...)` where `part : Part`).
    /// 2. A structure `param`'s default expression has the wrong nominal type for a
    ///    `Type::StructureRef`-typed cell (e.g. `param part : Part = "x"`).
    /// 3. A structure `param`'s default expression is not a geometry-producing expression
    ///    for a `Type::Geometry`-typed cell (e.g. `param g : Solid = 42`).
    ///
    /// Canonical message forms:
    /// - `"argument '<arg>' has type '<T>' but param '<p>' requires structure type '<S>'"` (sub-case 1/2)
    /// - `"param '<p>' has type 'Geometry' but its default expression has non-geometry type '<T>'"` (sub-case 3)
    ///
    /// One `DiagnosticCode` spans all three sub-cases per the established
    /// [`TypeNotConformingToTrait`] precedent (one code, message disambiguates).
    TypeNotConformingToStructureRef,
    /// Origin: `crates/reify-compiler/src/conformance/mod.rs` (Vector-param
    /// arg mismatch — task 4622).
    ///
    /// Emitted as a `Severity::Error` when a constructor arg passed to a
    /// `Type::Vector`-typed param is not vector-shaped (e.g. a bare scalar
    /// literal `1.0` passed where a `Vec3` / `Vector3<Length>` is required).
    ///
    /// Canonical message form:
    /// `"argument '<a>' has type '<T>' but param '<p>' requires vector type '<V>'"`
    ///
    /// Conformance is SHAPE-based (accepts any `Type::Vector { .. }` or
    /// `Type::Tensor { rank: 1, .. }`; rejects bare scalars, strings, bools,
    /// and other non-vector kinds), NOT `type_compatible`-based — the quantity
    /// slot on vectors is intentionally loose (see `ty.rs` Point/Vector
    /// quantity-slot convention), so a dimensionless `vec3(0,0,1)` arg is
    /// valid for a `Vector3<Length>` param.
    TypeNotConformingToVector,
    /// Origin: `crates/reify-eval/src/feature_datum.rs`
    /// (`feature_datum_projection`, geometric-relations ε).
    ///
    /// Emitted as `Severity::Error` at *resolve time* when a feature → datum
    /// projection (`feature.axis` / `.plane` / `.point` / `.dir`) cannot refine
    /// to a single datum: the realized feature's deduplicated
    /// `FeatureDatumBundle` carries either zero or several non-equivalent
    /// candidates for the requested projection target (e.g. `box.axis` →
    /// several non-coaxial edge axes). The projection evaluates to `Value::Undef`
    /// (the runtime analogue of β's poison literal) and the author must select a
    /// sub-feature to disambiguate.
    ///
    /// Canonical message form:
    /// `"ambiguous feature datum projection '.<member>': the feature carries <n>
    /// candidate <member> datums — select a sub-feature to disambiguate"`
    /// (`<n>` is the candidate count; the zero case reads "carries no <member>
    /// datum").
    ///
    /// This is the *resolve-time* (realized-geometry-dependent) sibling of the
    /// *compile-time* [`DatumProjectionAmbiguous`]: β's ambiguity is a static
    /// type-level non-uniqueness (`frame.dir`), whereas ε's depends on the dedup
    /// result of the realized geometry and so cannot be known at type-check time
    /// (design §7.2 — the ambiguous arm of the `Axis | Axis?` refinement). It is
    /// surfaced as a select-a-subfeature diagnostic rather than a static error or
    /// a new optional/union type.
    ///
    /// The PRD-prose mnemonic for this code is `E_FEATURE_DATUM_AMBIGUOUS`
    /// (severity convention: `E_*` → Error; see
    /// `docs/prds/v0_6/geometric-relations.md` §9 ε).
    FeatureDatumAmbiguous,

    /// Origin: `crates/reify-eval/src/engine_build.rs`, the per-instance
    /// override paths (`realize_overridden_instance_into`,
    /// `realize_sub_override_handles`); realized-world α (task 10154, PRD
    /// `docs/prds/v0_6/realized-world-evaluation.md` D10, row B17).
    ///
    /// Carried by `Severity::Error` on an existing "per-instance re-realization
    /// compile error for …" diagnostic when an argument of the op that failed to
    /// compile read a realization-dependent member (a feature datum such as
    /// `ref_cyl.axis`) where no realized world exists: the member evaluated to
    /// `Value::Undef` with `UndefCause::AwaitingRealization`, so the op had no
    /// value to compile. The override paths realize an instance without a
    /// realized world, so such a member is loud there rather than silently
    /// taking the default instance's value.
    ///
    /// The code adds no diagnostic of its own; the message is the per-instance
    /// compile error's.
    AwaitingRealization,

    /// Origin: `crates/reify-eval/src/engine_build.rs`, the realization walk
    /// drivers (realized-world α, task 10154, PRD
    /// `docs/prds/v0_6/realized-world-evaluation.md` §5.3, row B19).
    ///
    /// Not carried by any diagnostic. It is the `code` of the
    /// `UndefCause::OpContractFailed` a realization-dependent member carries when
    /// the realization of its receiver failed in this walk: the member is
    /// `Value::Undef` because its receiver has no geometry, not because it awaits
    /// a realization that has not run (`UndefCause::AwaitingRealization`). The
    /// receiver's own failure is reported once, by the realization.
    ReceiverRealizationFailed,

    // ── Geometric-joints diagnostics (task 4396 β) ───────────────────────

    /// Origin: `crates/reify-compiler/src/joint_self_check.rs` (the
    /// definition-time DOF self-check, geometric-joints β).
    ///
    /// Emitted as `Severity::Error` at *definition time* (before any solve) when
    /// a `joint NAME(datums) with <declared free DOF> = <relation body>`
    /// definition's declared free DOF does NOT match the body's geometric
    /// residual — by COUNT or by KIND. A mechanism nominally has 6 spatial DOF
    /// (3 rotational + 3 translational, PRD §7.1.2); each body relation removes a
    /// curated `(rot, trans)` codimension split, leaving a residual
    /// `(3 − Σrot, 3 − Σtrans)`. The declared DOF fields contribute their own
    /// kinds (`Angle` → rotational, `Length` → translational, `Orientation` → 3
    /// rotational). The law is exact-integer equality of the two `(rot, trans)`
    /// pairs — no tolerance (design §7.1; PRD §12 G6 numeric-floor is N/A).
    ///
    /// Canonical message form:
    /// `"declared <Nr> rotational [+ <Nt> translational] free DOF, but the
    /// relation leaves <Rr> rot + <Rt> trans; add a constraint or declare
    /// <field>: <Type>"` — naming the count and/or kind disagreement and a
    /// geometric remedy (add a constraint to remove a residual freedom, or
    /// declare the missing DOF field with its `Angle`/`Length`/`Orientation`
    /// type). An empty body (residual `(3, 3)`) cannot equal any sane declared
    /// multiset, so it surfaces here naturally rather than via a bespoke
    /// empty-body code.
    ///
    /// The PRD-prose mnemonic for this code is `E_JOINT_DOF_MISMATCH`
    /// (severity convention: `E_*` → Error; see
    /// `docs/prds/v0_6/geometric-joints.md` §7.1).
    JointDofMismatch,

    // ── FEA failure-mode diagnostics (task 2929) ─────────────────────────
    //
    // Origin: `crates/reify-eval/src/compute_targets/fea_diagnostics.rs`
    // (task 2929 — FEA diagnostic mapping for common failure modes).
    // Conversion: `fea_diagnostic_to_core` in the same file.
    //
    // Severity convention (matches FeaFailure::is_error()):
    //   W_FEA_* → Warning (advisory, solve still returns a result)
    //   E_FEA_* → Error   (degenerate / unresolvable, solve aborts)

    /// Origin: `crates/reify-eval/src/compute_targets/fea_diagnostics.rs`
    /// (task 2929). Emitted when no user-specified supports are provided
    /// (empty `supports` list); the fixed-cantilever trampoline auto-clamps
    /// the root face so the solve still returns an ElasticResult.
    ///
    /// The PRD-prose mnemonic for this code is `W_FEA_UNDER_CONSTRAINED`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FeaUnderConstrained,

    /// Origin: `crates/reify-eval/src/compute_targets/fea_diagnostics.rs`
    /// (task 2929). Emitted when one or more elements have near-zero volume
    /// (degenerate mesh); the stiffness matrix is singular and the solve
    /// cannot proceed. Returns `ComputeOutcome::Failed`.
    ///
    /// The PRD-prose mnemonic for this code is `E_FEA_SINGULAR_STIFFNESS`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FeaSingularStiffness,

    /// Origin: `crates/reify-eval/src/compute_targets/fea_diagnostics.rs`
    /// (task 2929). Emitted when the CG solver reaches its iteration limit
    /// without converging. The result is returned but may be inaccurate.
    ///
    /// The PRD-prose mnemonic for this code is `W_FEA_NON_CONVERGENCE`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FeaNonConvergence,

    /// Origin: `crates/reify-eval/src/compute_targets/fea_diagnostics.rs`
    /// (task 2929). Emitted when no loads are applied to the model (all
    /// applied forces are zero). The solve produces a trivial all-zero
    /// result.
    ///
    /// The PRD-prose mnemonic for this code is `W_FEA_NO_LOADS`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FeaNoLoads,

    /// Origin: `crates/reify-eval/src/compute_targets/fea_diagnostics.rs`
    /// (task 2929). Emitted when a load selector targets an interior node
    /// rather than a boundary face.
    ///
    /// **Not yet emitted.** The trampoline receives already-resolved
    /// `Load`/`Support` `StructureInstance` values (selector resolution is
    /// upstream); detection wiring is deferred to a follow-up task.  The
    /// variant and its `fea_diagnostic_to_core` arm are reserved so downstream
    /// tooling can match on the typed code the moment wiring lands.
    ///
    /// The PRD-prose mnemonic for this code is `E_FEA_LOAD_ON_INTERIOR`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FeaLoadOnInterior,

    /// Origin: `crates/reify-eval/src/compute_targets/fea_diagnostics.rs`
    /// (task 2929). Emitted when a selector matches no geometry nodes.
    ///
    /// **Not yet emitted.** The trampoline receives already-resolved
    /// `Load`/`Support` `StructureInstance` values (selector resolution is
    /// upstream); detection wiring is deferred to a follow-up task.  The
    /// variant and its `fea_diagnostic_to_core` arm are reserved so downstream
    /// tooling can match on the typed code the moment wiring lands.
    ///
    /// The PRD-prose mnemonic for this code is `E_FEA_SELECTOR_NO_MATCH`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FeaSelectorNoMatch,

    /// Origin: `crates/reify-eval/src/compute_targets/fea_diagnostics.rs`
    /// (task 2929). Emitted when the body bounding-box aspect ratio exceeds
    /// the thin-body threshold (~10); P1 solid elements perform poorly for
    /// very thin bodies. Advisory only — the solve still runs.
    ///
    /// The PRD-prose mnemonic for this code is `W_FEA_THIN_BODY`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FeaThinBody,

    /// Origin: `crates/reify-eval/src/compute_targets/elastic_static.rs`, the
    /// shell route (S15 γ #8683). `Severity::Warning`, emitted once per
    /// declared support the shell route cannot honour: every support other
    /// than a `FixedSupport` naming the synthetic clamp face (`"root"`).
    /// `shell_solve` clamps a synthesized `x == 0` root edge and reads no
    /// user support, so the solve runs without the dropped support; the
    /// message names the support's structure and target.
    ///
    /// Retired by S16 μ #9119, which refuses such a support before routing
    /// as `FeaSupportNotRealized`.
    ///
    /// The PRD-prose mnemonic for this code is `W_FEA_SHELL_SUPPORT_DROPPED`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FeaShellSupportDropped,

    /// Origin: `crates/reify-eval/src/compute_targets/elastic_static.rs`,
    /// load collection (S15 γ #8683). `Severity::Warning`, emitted once per
    /// `PressureLoad` whose `face` is set but is not one of the synthetic
    /// box's six named faces (`x_min` … `z_max`): an unreadable selector, a
    /// resolved handle list, or a `Named` leaf the box does not have. The
    /// load is not applied; the message names `PressureLoad.face` and the
    /// target. A face-less (`none`) `PressureLoad` is silent by design.
    ///
    /// The PRD-prose mnemonic for this code is `W_FEA_PRESSURE_FACE_UNRESOLVED`
    /// (severity convention: `W_*` → Warning, `E_*` → Error).
    FeaPressureFaceUnresolved,


    /// Origin: `crates/reify-compiler/src/compile_builder/entities_phase.rs`
    /// (ambient-default collection pre-pass — ambient-default-material task B).
    ///
    /// Emitted as a `Severity::Error` when two `default <TypeName> = <expr>`
    /// declarations name the same type within the same scope (file top-level,
    /// or a single `purpose` body). Two declarations for one type in one scope
    /// is an ambiguity; the first declaration is retained as the table entry.
    ///
    /// Two labels accompany the error, mirroring [`DuplicateMemberKey`]: the
    /// duplicate occurrence (`"duplicate default declared here"`) and the first
    /// occurrence (`"first defined here"`).
    ///
    /// The PRD-prose mnemonic for this code is `E_DUP_AMBIENT_DEFAULT`
    /// (see `docs/prds/ambient-default-material.md` §7 invariant (ii)).
    DuplicateAmbientDefault,

    /// Origin: `crates/reify-compiler/src/compile_builder/entities_phase.rs`
    /// (ambient-default collection pre-pass — ambient-default-material task B).
    ///
    /// Emitted as a `Severity::Error` when the value expression of a
    /// `default <TypeName> = <expr>` declaration does not
    /// `implicitly_converts_to` the named type. Attributed ONCE at the
    /// declaration span (DD4), not at the use sites the default would have
    /// filled, so the designer sees one clear error at the source of the
    /// mistake (e.g. `default Material = 5mm`).
    ///
    /// A single label accompanies the error at the declaration span.
    ///
    /// The PRD-prose mnemonic for this code is `E_AMBIENT_DEFAULT_TYPE_MISMATCH`
    /// (see `docs/prds/ambient-default-material.md` §7).
    AmbientDefaultTypeMismatch,

    /// Origin: `crates/reify-expr/src/lib.rs` op/builtin contract-failure reason
    /// sink — γ (task 4323, PRD `docs/prds/v0_6/undef-self-describing.md` §4.3/§8.2).
    ///
    /// Emitted when an op or builtin returns `Value::Undef` with **all inputs
    /// determined** (i.e. this is a genuine domain/contract failure, not a
    /// propagated undef). Arithmetic and math-builtin domain failures
    /// (sqrt domain, div/mod-by-zero, pow non-finite, dimension mismatch, Point+Point)
    /// emit no pre-existing `DiagnosticCode`, so a new generic code is minted.
    ///
    /// PRD-prose mnemonic: `E_OP_CONTRACT`.
    /// Minting rationale: `DiagnosticCode` is `#[non_exhaustive]` with no exhaustive
    /// match-on-self; a single generic code is honest for v1 — finer per-op codes are
    /// a follow-up. Follows the `SelectorKindMismatch`/`ArgTypeMismatch` minting
    /// precedent; `DiagnosticCode` is `#[non_exhaustive]` so adding one variant is
    /// non-breaking for downstream consumers.
    OpContractViolation,

    /// Origin: `crates/reify-expr/src/lib.rs` — `eval_generate_dispatch`, the
    /// `n < 0` branch of the free-function `generate(n, |i| …)` combinator
    /// (task 3994, structural-query ζ; PRD
    /// `docs/prds/v0_6/structural-query-traversal.md` §2.3).
    ///
    /// Emitted at EVAL time when `generate`'s count argument is a negative `Int`
    /// (e.g. `generate(-1, f)`, or `generate(k, f)` where `k` resolves to a
    /// negative value). A negative count is a runtime VALUE concern: the literal
    /// `-1` types as `Type::Int` (UnOp::Neg over Int) and so passes the
    /// compile-time `ExpectedArg::Int` count check — a *non-integer* count is the
    /// separate compile-time `ArgTypeMismatch`.
    ///
    /// PRD-prose mnemonic: `E_GENERATE_NEGATIVE_COUNT`.
    /// Minting rationale: `DiagnosticCode` is `#[non_exhaustive]` with no exhaustive
    /// match-on-self, so adding one variant is non-breaking for downstream
    /// consumers (follows the `OpContractViolation` / `ArgTypeMismatch` precedent).
    GenerateNegativeCount,

    /// Origin: `crates/reify-compiler/src/expr.rs` — `MemberAccess` handler,
    /// `Type::TypeParam` branch (task 4596).
    ///
    /// Canonical message forms (see `expr.rs`, `MemberAccess` handler):
    ///
    /// - When the type parameter has bound trait(s):
    ///   `"type parameter '<param>' (bound: <trait1>, <trait2>) has no member \
    ///    '<member>': the bound trait does not declare '<member>'"`
    /// - When the type parameter has NO bounds:
    ///   `"type parameter '<param>' (bound: (no bounds on type parameter \
    ///    '<param>')) has no member '<member>': the bound trait does not \
    ///    declare '<member>'"`
    ///
    /// Emitted as `Severity::Error` (anti-cascade: one diagnostic + poison
    /// literal via `make_poison_literal`) when a member-access expression
    /// `<param>.<member>` is compiled against an unresolved `Type::TypeParam`
    /// receiver and no bound trait on that type parameter declares `<member>`
    /// as a `RequirementKind::Param` or `RequirementKind::Let` member.
    ///
    /// Sub-cases that all produce this code:
    ///   1. The type parameter has NO bounds (`T` with no `: Trait`).
    ///   2. A bound trait name is absent from the scope's `trait_member_types`
    ///      (should not happen in a well-formed compilation unit, but handled
    ///      defensively).
    ///   3. The bound trait(s) exist but none declares `<member>`.
    ///
    /// Soundness contract: the branch NEVER returns a node whose `result_type`
    /// is `Type::TypeParam` and NEVER synthesizes a permissive placeholder type
    /// (e.g. `Type::dimensionless_scalar()`), so no unsound substitution can
    /// propagate through a trait-contract violation.
    ///
    /// The PRD-prose mnemonic for this code is
    /// `E_TYPE_PARAM_MEMBER_NOT_IN_BOUND` (see
    /// `docs/prds/v0_3/auto-type-param-resolution-completion.md` §4596).
    TypeParamMemberNotInBound,

    /// Origin: `crates/reify-compiler/src/compile_builder/reserved_name_lint.rs`.
    ///
    /// Emitted as a `Warning` when a user-declared `enum`, `structure`, `occurrence`,
    /// or `trait` declaration uses a name that is also resolvable by the builtin type
    /// resolver (`resolve_type_name`). The builtin type still wins in type-annotation
    /// position; this warning exists to alert the author that the user declaration is
    /// silently shadowed.
    ///
    /// Canonical message form:
    /// `"<kind> '<name>' shadows a builtin type name; the builtin takes precedence in type position"`
    ///
    /// One label accompanies the warning at the user declaration's span:
    /// `"shadows a builtin type name"`.
    ///
    /// Builtin names covered: the datum types (`Direction`, `Axis`, `Plane`, `Frame`),
    /// scalar primitives (`Bool`, `Int`, `Real`, `String`), the selector family
    /// (`Selector`, `FaceSelector`, `EdgeSelector`, `BodySelector`), geometry/solid types
    /// (`Geometry`, `Solid`, `DatumRef`), `Dimensionless`, and every named physical
    /// dimension (`Length`, `Mass`, `Force`, `Energy`, `Area`, `Volume`, `Angle`, …).
    ///
    /// The PRD-prose mnemonic for this code is `W_RESERVED_TYPE_NAME`.
    ReservedTypeName,

    /// Origin: `crates/reify-compiler/src/expr.rs` (BinOp::Eq/Ne/Lt/Le/Gt/Ge compile site).
    ///
    /// Emitted as a `Severity::Error` when a relational operator (any of `==`, `!=`,
    /// `<`, `<=`, `>`, `>=`) is applied to an operand whose type is not acceptable for
    /// that operator family:
    ///
    /// - ORDER ops (`<`, `<=`, `>`, `>=`): operand must be `Type::Int` or
    ///   `Type::Scalar { .. }` (`is_orderable_scalar`).
    /// - EQUALITY ops (`==`, `!=`): operand must be `Type::Bool`, `Type::Int`,
    ///   `Type::String`, `Type::Scalar { .. }`, or `Type::Enum(..)` (`is_equatable_kind`).
    ///
    /// Aggregate/structural kinds (`Tensor`, `Matrix`, `Vector`, `Point`, `List`, …)
    /// are rejected for ALL six operators — they produce `Value::Undef` at runtime,
    /// making any comparison silently indeterminate.
    ///
    /// When the offending operand is `Type::Tensor { .. }` or `Type::Matrix { .. }`,
    /// the message includes a fixit suggestion ("reduce to a scalar first, e.g.
    /// `eigenvalues(x)[0]` or `trace(x)`") and the candidates list is populated via
    /// [`Diagnostic::with_candidates`] for machine-readable IDE quick-fix support.
    ///
    /// Gradualism: operands typed `Type::Error` (poison) or `Type::TypeParam(_)`
    /// (unresolved auto/generic) pass through without emitting this code (anti-cascade).
    ///
    /// The result type is NOT poisoned — comparison ops return `Type::Bool` even on
    /// operand-kind errors (mirrors the Implies guard; avoids cascade noise in
    /// enclosing `constraint` expressions).
    ///
    /// Canonical message form (order op, left operand bad):
    ///   `"comparison \`<\` left operand must be a scalar or Int, got \`Tensor<2,3,Length>\`"`
    /// Canonical message form (equality op, left operand bad):
    ///   `"comparison \`==\` left operand is not a comparable kind, got \`Tensor<2,3,Length>\`; reduce to a scalar first, e.g. \`eigenvalues(x)[0]\` or \`trace(x)\`"`
    /// with a label `"not a comparable kind"` on the expression span.
    ///
    /// The PRD-prose mnemonic for this code is `E_CmpOperandKind`
    /// (severity convention: `E_*` → Error; see task 4490 type-hygiene α).
    CmpOperandKind,
    /// Origin: `crates/reify-compiler/src/expr.rs` (BinOp::And/Or/Implies compile site).
    ///
    /// Emitted as a `Severity::Error` when a logical operator (`and`, `or`, `implies`)
    /// is applied to an operand whose type is not `Type::Bool`.  All three logical
    /// operators require `Bool` operands; non-Bool values produce `Value::Undef` at
    /// runtime (Kleene three-valued logic: `Undef and false = false` / `Undef or true = true`,
    /// but `5 and flag` is an authoring mistake that always Undefs when `5` stays non-Bool).
    ///
    /// Generalizes the previously-uncoded Implies Bool guard (task 3921) to `And` and
    /// `Or` uniformly.  The Kleene RUNTIME eval (`eval_and`, `eval_or`, `eval_implies`
    /// in `reify-expr`) is NOT changed — only the compile-time diagnostic is added.
    ///
    /// Gradualism: operands typed `Type::Error` (poison) or `Type::TypeParam(_)`
    /// (unresolved auto/generic) pass through without emitting this code (anti-cascade).
    ///
    /// The result type is NOT poisoned — logical ops return `Type::Bool` even on
    /// operand errors (mirrors the prior Implies behavior).
    ///
    /// Canonical message form (left operand bad):
    ///   `"and left operand must be Bool, got \`Int\`"`
    /// with a label `"expected Bool here"` on the offending operand span.
    ///
    /// The PRD-prose mnemonic for this code is `E_LogicalRequiresBool`
    /// (severity convention: `E_*` → Error; see task 4490 type-hygiene α).
    LogicalOperandNotBool,
    /// Origin: `crates/reify-compiler/src/expr.rs` (`BinOp::Mul`/`BinOp::Div` compile
    /// site). REUSED (not a new code) by the `BinOp::Add`/`BinOp::Sub` compile site
    /// for the dimensioned-`Complex`-vs-bare-numeric guard (task
    /// compiler-type-hygiene follow-up 5163) — see the dedicated Add/Sub paragraph
    /// below.
    ///
    /// Emitted as a `Severity::Error` when `*` or `/` is applied to operand kinds
    /// the runtime evaluator (`eval_mul`/`eval_div` in `reify-expr`) has no
    /// intentional arm for — a **structural** `Value::Undef` (kind-level, true for
    /// every value of that kind pairing), NOT a data-dependent one (e.g.
    /// divide-by-zero is excluded from this code). The pinned supported/unsupported
    /// partition this diagnostic enforces lives in
    /// `crates/reify-expr/tests/mul_div_runtime_truth_table.rs` (task
    /// compiler-type-hygiene β1/β2, `INV-COMP-3`).
    ///
    /// Rejected operand-kind combinations include: an aggregate paired with another
    /// aggregate of the same or a mismatched kind (`Vector × Vector`, `Tensor ×
    /// Tensor`, `Point × Point`); the degenerate `Tensor × Vector` scale shape
    /// (nested tensor-of-vectors — PRD decision 5, not a deliberate design);
    /// `Vector × Transform` (order-sensitive: `Transform × Vector` IS supported,
    /// the reversed order is not); any `Matrix` operand, in either position (no
    /// intentional eval arm exists for `Value::Matrix` — PRD §10 open question 2);
    /// `List`/`String`/`Bool` operands; and, because `Div` is non-commutative,
    /// `Scalar / Vector` / `Real / Vector` (no reverse-scale arm exists for
    /// division, unlike `Mul`'s commutative aggregate-scale arms).
    ///
    /// **Add/Sub reuse** (task compiler-type-hygiene follow-up 5163): also
    /// emitted for `+`/`-` pairing a DIMENSIONED `Complex` with a bare
    /// dimensionless numeric, in either operand order. Implemented by
    /// `type_compat::add_sub_dimensioned_complex_reject` — see that
    /// predicate's doc for the full rationale. `Complex<Q1> ± Complex<Q2>`
    /// dimension mismatches are a separate, still-unguarded gap outside this
    /// task's scope.
    ///
    /// Canonical message form (naming the operator and BOTH operand types):
    ///   `"operator \`*\` is undefined for operand kinds \`Vector3<Length>\` and \
    ///    \`Vector3<Length>\`"`
    /// with a label `"unsupported operand kinds"` on the expression span.
    ///
    /// Gradualism: operands typed `Type::Error` (poison) or `Type::TypeParam(_)`
    /// (unresolved auto/generic) pass through without emitting this code
    /// (anti-cascade; PRD decision 3) — mirrors the `Cmp`/logical guards' skip.
    ///
    /// The result type IS poisoned to `Type::Error` (via `make_poison_type`,
    /// mirroring the `Pow`/`Mod` guards) — unlike [`CmpOperandKind`] and
    /// [`LogicalOperandNotBool`], which keep their unconditional result type
    /// (`Bool`). `Mul`/`Div` produce a value type, so poisoning the mistyped
    /// expression stops follow-on cascades on that value.
    ///
    /// Distinct from [`CmpOperandKind`] (comparison-operator operand rejection;
    /// result stays `Bool`) and from [`ModuloRequiresInt`] (the `%`-specific
    /// Int-only guard).
    ///
    /// The PRD-prose mnemonic for this code is `E_ArithOperandKind`
    /// (severity convention: `E_*` → Error; see
    /// `docs/prds/v0_6/compiler-type-hygiene.md` §7.2/§8, task compiler-type-hygiene β2).
    ArithOperandKind,
    /// Origin: `crates/reify-compiler/src/expr.rs` (the `COLLECTION_AGGREGATION_MEMBERS`
    /// wrong-receiver arms: `.sum` on a non-`List` receiver, or `.keys`/`.values` on a
    /// non-`Map` receiver; ds-sentinel L4, task #4649).
    ///
    /// Canonical message form:
    /// - `.sum`: `"'.sum' requires a List receiver, but got <type>"` with label `"wrong receiver type for aggregation"`.
    /// - `.keys`/`.values`: `"'.keys' requires a Map receiver, but got <type>"` (same label).
    ///
    /// Emitted as a `Severity::Error` when `.sum`, `.keys`, or `.values` is applied to a
    /// receiver that is not a `List` (for `.sum`) or a `Map` (for `.keys`/`.values`).  The
    /// access lowers into a `MethodCall` node whose `result_type` is `Type::Error` (poison,
    /// anti-cascade), so no further diagnostics fan out from the rejected aggregation.  The
    /// node shape (`CompiledExpr::method_call`) is unchanged from the non-error arms so eval
    /// behaviour is unaffected — the module simply carries an error and `reify check` reports it.
    ///
    /// Distinct from a missing struct member (the `:3445` / `:3385` sibling) and from a
    /// datum-projection error ([`DatumProjectionUnavailable`]).  The incoming-poison
    /// short-circuit at the top of the aggregation branch (`if compiled_obj.result_type.is_error()`
    /// `{ return propagate_poison(); }`) guarantees this code fires at most once per
    /// wrong-receiver site and never double-fires on an already-poisoned receiver.
    ///
    /// The PRD-prose mnemonic for this code is `E_AGGREGATION_RECEIVER_NOT_COLLECTION`
    /// (severity convention: `E_*` → Error; see `docs/prds/dimensionless-scalar-sentinel-stampout.md`
    /// §3 Tier-4 / §5 D6).
    AggregationReceiverNotCollection,
    /// Origin: `crates/reify-compiler/src/expr.rs` (two sibling "has no member" sites:
    /// the SIR-α entity-scope StructureRef member-access branch at `:3432`, and the
    /// purpose-subject member-access guard at `:3374`; ds-sentinel L4, task #4649).
    ///
    /// Canonical message form:
    ///   `"structure '<name>' has no member '<member>'"` with label `"unknown member"`.
    ///
    /// Emitted as a `Severity::Error` when a member access is attempted on a concrete
    /// `StructureRef`-typed value and the named member does not appear in the structure
    /// definition's `value_cells`, `ports`, or `sub_components`.  The access lowers to a
    /// poison literal (anti-cascade, `Type::Error`).  `TraitObject` receivers and structs
    /// not present in `template_registry` keep the existing permissive
    /// `dimensionless_scalar()` fallback — a static type is not knowable for those.
    ///
    /// Distinct from [`AggregationReceiverNotCollection`] (wrong receiver type for
    /// aggregation methods) and from [`DatumProjectionUnavailable`] (geometric datum
    /// projection failure).
    ///
    /// The PRD-prose mnemonic for this code is `E_STRUCTURE_MEMBER_NOT_FOUND`
    /// (severity convention: `E_*` → Error; see `docs/prds/dimensionless-scalar-sentinel-stampout.md`
    /// §3 Tier-4 / §5 D6).
    StructureMemberNotFound,

    /// Origin: `crates/reify-eval/src/cache.rs::CacheStore::write_intermediate`
    /// (task 3584 θ — GR-038 B6 PROGRESSIVE invariant cache-write guard).
    ///
    /// Emitted as a `Severity::Warning` when a node whose effective [`NodeTraits`]
    /// (resolved via `NodeTraitsMap::resolve`) lacks the `PROGRESSIVE` flag writes
    /// `Freshness::Intermediate` via the guarded deliberate-emission entry
    /// `CacheStore::write_intermediate`. This is a **soft invariant** (PRD §12 Q-5):
    /// the write always proceeds (to avoid dropping partial results), debug builds
    /// `debug_assert!`-panic instead of emitting, and only release builds emit this
    /// code and return `Some(Diagnostic)`.
    ///
    /// Canonical message form:
    /// `"node '<node>' wrote Freshness::Intermediate without the PROGRESSIVE trait"`
    ///
    /// `PROGRESSIVE` is the positive permit: tagging a node with `NodeTraits::PROGRESSIVE`
    /// (via `CacheStore::node_traits_mut().set_instance(node, NodeTraits::PROGRESSIVE)`)
    /// suppresses this diagnostic and allows deliberate progressive emission. The guard
    /// does NOT apply to the unguarded derivation/propagation path (`set_freshness`),
    /// which legitimately writes `Intermediate` to downstream Value cells.
    ///
    /// The PRD-prose mnemonic for this code is `W_PROGRESSIVE_INVARIANT_VIOLATED`
    /// (severity convention: `W_*` → Warning; see
    /// `docs/prds/v0_3/node-traits-unification.md` §5 B6 / §9 T7 / §12 Q-5).
    ProgressiveInvariantViolated,

    /// Origin: `crates/reify-core/src/diagnostics.rs::hex_wedge_mesh_diagnostic`
    /// (task #2992, PRD `docs/prds/v0_3/hex-wedge-meshing.md` task #11).
    ///
    /// Emitted as `Severity::Info` (never upgraded) when a swept body is
    /// successfully promoted to hex/wedge elements.
    ///
    /// Canonical message form:
    /// `"Body <body_label> meshed as <hex_count> hex / <wedge_count> wedge"`.
    ///
    /// The PRD-prose mnemonic for this code is `hex_wedge_promoted`.
    /// This is a success notice — `require_hex_wedge=true` does NOT upgrade it.
    HexWedgePromoted,

    /// Origin: `crates/reify-core/src/diagnostics.rs::hex_wedge_mesh_diagnostic`
    /// (task #2992, PRD `docs/prds/v0_3/hex-wedge-meshing.md` task #11).
    ///
    /// Emitted when a swept body has post-sweep modifications (finishing
    /// operations) that pure-sweep Phase A cannot promote, causing a fall-back
    /// to tetrahedral meshing.  Phase B (PRD task #14, axial-finishing
    /// operations) will eventually handle this case.
    ///
    /// Severity: `Info` by default; upgraded to `Error` when
    /// `require_hex_wedge=true` (the diagnostic code is preserved across
    /// the upgrade so downstream tooling can match the cause independently
    /// of severity).
    ///
    /// The PRD-prose mnemonic for this code is `hex_wedge_phase_a_finishing_ops`.
    HexWedgePhaseAFinishingOps,

    /// Origin: `crates/reify-core/src/diagnostics.rs::hex_wedge_mesh_diagnostic`
    /// (task #2992, PRD `docs/prds/v0_3/hex-wedge-meshing.md` task #11).
    ///
    /// Emitted when the swept-body geometry classifier rejects the body as
    /// a valid sweep (e.g. non-planar profile, non-translational axis),
    /// causing a fall-back to tetrahedral meshing.
    ///
    /// Severity: `Info` by default; upgraded to `Error` when
    /// `require_hex_wedge=true` (the diagnostic code is preserved across
    /// the upgrade).
    ///
    /// The PRD-prose mnemonic for this code is `hex_wedge_invalid_sweep_geometry`.
    HexWedgeInvalidSweepGeometry,

    /// Origin: `crates/reify-core/src/diagnostics.rs::hex_wedge_mesh_diagnostic`
    /// (task #2992, PRD `docs/prds/v0_3/hex-wedge-meshing.md` task #11).
    ///
    /// Emitted when the 2-D profile mesher fails for a swept body, causing
    /// a fall-back to tetrahedral meshing.
    ///
    /// Severity: `Info` by default; upgraded to `Error` when
    /// `require_hex_wedge=true` (the diagnostic code is preserved across
    /// the upgrade).
    ///
    /// The PRD-prose mnemonic for this code is `hex_wedge_2d_mesh_failure`.
    HexWedge2dMeshFailure,

    /// Origin: `crates/reify-core/src/diagnostics.rs::hex_wedge_mesh_diagnostic`
    /// (task #2992, PRD `docs/prds/v0_3/hex-wedge-meshing.md` task #11).
    ///
    /// Emitted when the `force_tet` debug flag suppresses hex/wedge promotion,
    /// forcing tetrahedral meshing regardless of sweep eligibility.
    ///
    /// Severity: always `Info` and upgrade-exempt (the `force_tet` and
    /// `require_hex_wedge` flags are mutually exclusive by stdlib constraint,
    /// so `require_hex_wedge=true` can never co-occur with this diagnostic at
    /// a real call site).  The PRD "debug" tier is realized as `Severity::Info`
    /// because `reify_core::Severity` has no `Debug` variant; adding one would
    /// require cross-cutting changes well outside this task's scope.
    ///
    /// The PRD-prose mnemonic for this code is `hex_wedge_force_tet`.
    HexWedgeForceTet,
    /// Origin: `crates/reify-compiler/src/expr.rs` (FunctionCall arm,
    /// argument-position push-down — task #4703 δ).
    ///
    /// Canonical message form:
    /// `"cannot determine element type of empty <kind> literal for type parameter <P>"`
    ///
    /// Emitted as `Severity::Error` when a call to a user-defined generic function
    /// passes an **empty** collection literal (list, set, or map) in an argument
    /// position whose corresponding parameter element/key/value type is a
    /// *function type-parameter* (`Type::TypeParam(P)`) that is **not bound by
    /// any other argument** of the same call.
    ///
    /// The push-down logic first builds a type-parameter substitution by unifying
    /// the candidate's parameter types against the call's non-empty arguments
    /// (`type_compat::unify`), then applies `type_resolution::substitute_type_params`
    /// to the empty literal's expected element type.  When the substituted element
    /// type still satisfies `type_carries_type_param` (an unbound `P` remains),
    /// the call is poisoned with this error and `make_poison_literal` — preventing
    /// the empty literal from silently defaulting to `List<Real>` and then binding
    /// `T ← Real` unsoundly via `resolve_function_overload`.
    ///
    /// Companion to `FnTypeArgUnresolved` (result-type undetermined) and
    /// `FnTypeArgConflict` (conflicting arg bindings) in the anti-cascade family.
    ///
    /// The PRD-prose mnemonic is `E_TYPE_UNDETERMINED`
    /// (severity convention: `E_*` → `Severity::Error`).
    TypeUndetermined,

    // ── Priv-member visibility diagnostics (task #3978 δ — module-and-visibility-hardening Slice C) ─

    /// Origin: `crates/reify-compiler/src/expr.rs` — external StructureRef
    /// member-access branch (task #3978 δ,
    /// `docs/prds/v0_6/module-and-visibility-hardening.md` §2 Slice C / §8).
    ///
    /// Emitted as a `Severity::Error` when a dot-access expression
    /// `obj.<member>` resolves to a `priv` member of the named structure —
    /// i.e. a value cell with `kind == ValueCellKind::Param &&
    /// visibility == Visibility::Private`, a sub-component with
    /// `visibility == Visibility::Private`, or a port with `is_priv == true`.
    /// The guard fires on the external member-access paths — the StructureRef /
    /// TraitObject dot-access branch, the function-body member-access path (via
    /// the structure's authoritative template), and the purpose-subject branch; `self.<member>`
    /// and bare-name references inside the defining structure body are resolved
    /// by an earlier branch and are exempt.
    ///
    /// Canonical message form:
    /// `"E_PRIV_MEMBER_ACCESS: member '<name>' of structure '<S>' is private"`
    /// with a label `"private member accessed here"` at the access-expression span.
    ///
    /// Returns a non-cascading poison literal (`Value::Undef, Type::Error`)
    /// so downstream expressions do not emit spurious follow-on errors.
    ///
    /// The PRD-prose mnemonic for this code is `E_PRIV_MEMBER_ACCESS`
    /// (severity convention: `E_*` → Error; see
    /// `docs/prds/v0_6/module-and-visibility-hardening.md` §8 δ).
    PrivMemberAccess,

    /// Origin: `crates/reify-compiler/src/compile_builder/priv_redundant_lint.rs`
    /// (task #3978 δ,
    /// `docs/prds/v0_6/module-and-visibility-hardening.md` §2 Slice C / §8).
    ///
    /// Emitted as a `Severity::Error` when a `let` or `constraint` member
    /// carries the `priv` keyword (`is_priv == true`). The `priv` modifier is
    /// ONLY meaningful on `param`, `sub`, and `port` members (it hides a member
    /// from external access); `let` and `constraint` are already inaccessible
    /// from outside a structure body, so `priv let` / `priv constraint` is
    /// always redundant and is rejected as a user error.
    ///
    /// The check is purely syntactic (no type resolution required) and is
    /// implemented as a dedicated recursive lint pass wired alongside
    /// `dot_chain_lint`, `shadow_lint`, and `reserved_name_lint`.
    ///
    /// Canonical message form:
    /// `"E_PRIV_REDUNDANT: 'priv' is not valid on let/constraint members"`
    /// with a label `"'priv' not allowed here"` at the decl span.
    ///
    /// The PRD-prose mnemonic for this code is `E_PRIV_REDUNDANT`
    /// (severity convention: `E_*` → Error; see
    /// `docs/prds/v0_6/module-and-visibility-hardening.md` §8 δ).
    PrivRedundant,

    /// Origin: `crates/reify-compiler/src/entity.rs` — `MemberDecl::Sub` arm.
    ///
    /// Severity: Warning — the objective is dropped and compilation proceeds.
    ///
    /// The PRD-prose mnemonic for this code is `W_SUBBODY_OBJECTIVE_IGNORED`
    /// (severity convention: `W_*` → Warning).
    ///
    /// Emitted when a sub's specialization body (`sub x : T { … }`) contains a
    /// `minimize` or `maximize` member declaration.  Per-occurrence objectives in a
    /// specialization body are currently ignored: the `MemberDecl::Sub` arm reads
    /// only `sub.spec_param_overrides` (param assignments) and never inspects
    /// `sub.body`'s minimize/maximize entries.
    ///
    /// Per-occurrence objectives are the responsibility of whole-model objective
    /// coupling (M-WHOLE, #4785, `docs/prds/v0_6/whole-model-objective-coupling.md`).
    /// This warning names M-WHOLE so the author knows where resolution is tracked.
    ///
    /// References: PRD `docs/prds/v0_6/objective-scope-inheritance.md` §3.4/§6.4,
    /// BT9 (capability-manifest binding).
    SubbodyObjectiveIgnored,
    /// Origin: `crates/reify-eval/src/appearance.rs::resolve_color` (task β #4761).
    ///
    /// Emitted as a `Severity::Warning` when `resolve_color` encounters a
    /// non-empty `named` field that is neither a valid `#RRGGBB`/`#RGB` hex
    /// color string nor a key in the seeded RAL Classic table.  The return
    /// value falls back to clamped-and-rounded `(r, g, b)` so no silent-black
    /// is produced.
    ///
    /// Canonical message form:
    /// `"resolve_color: unknown color name '<named>'; falling back to (r,g,b)"`.
    ///
    /// The PRD-prose mnemonic for this code is `W_UNKNOWN_COLOR_NAME`
    /// (see `docs/prds/v0_6/appearance-substrate.md` §7.3).
    UnknownColorName,
    /// Origin: `crates/reify-eval/src/compute_targets/fdm_slice.rs` — the
    /// `fdm::slice` ComputeNode trampoline (task η #3789).
    ///
    /// Emitted as a `Severity::Info` diagnostic when no PrusaSlicer binary is
    /// found on `$PATH`: the `fdm_slice` node degrades honestly to an empty
    /// `Toolpath` value rather than failing. Per
    /// `docs/prds/v0_5/fdm-as-printed-fea.md` open Q4 the absence of an optional
    /// external slicer is *informational, not fatal* — it mirrors
    /// `as_printed_material` topping out at the R-fast rung when no slicer is
    /// present, keeping the graph live and the "FDMSlice on a body emits a
    /// Toolpath" signal honest under absence.
    ///
    /// The PRD-prose mnemonic for this code is `W_FDM_SLICER_UNAVAILABLE`.
    /// Despite the conventional `W_` prefix the severity is deliberately `Info`,
    /// not `Warning` (open Q4): an absent optional external tool is not a defect
    /// in the user's model.
    FdmSlicerUnavailable,
    /// Origin: `crates/reify-eval/src/engine_eval.rs::optimality_unproven_finding`,
    /// called from both the main eval objective-solve path (inside
    /// `for template in &module.templates`) and its merged-cluster generalisation for
    /// spanning objectives.
    ///
    /// Emitted as a `Severity::Warning` when an objective solve returns
    /// `OptimalityStatus::BestFound` with a reason for which
    /// `BestFoundReason::stopped_at_budget()` holds — the one classification of which
    /// reasons fire. The solve still returns a best-found value (B5: byte-identical to
    /// `ConstraintSolver::solve()`), but optimality is unproven.
    ///
    /// The gate branches on the reason variant, not on the message text (task #4871,
    /// S2 — structurally immune to rewording); a converged `BestFound` solve must NOT
    /// trigger this warning (B6 — no false-positive).
    ///
    /// Canonical message prefix: `"W_SOLVER_OPTIMALITY_UNPROVEN: ..."`.
    /// The PRD-prose mnemonic is `W_SOLVER_OPTIMALITY_UNPROVEN` (task #4804).
    SolverOptimalityUnproven,
    /// Origin: `crates/reify-eval/src/engine_eval.rs::detect_underdetermined`
    /// (task κ #4019 — PRD `docs/prds/v0_6/constraint-solver-completion.md` §3.6/§10.2,
    /// boundary sketch B10).
    ///
    /// Canonical message form:
    /// `"W_UNDERDETERMINED: auto parameter '<cell>' in scope '<scope>' is not touched by \
    ///   any constraint (touching constraints: none); its value is underdetermined (free)"`
    ///
    /// Emitted as a `Severity::Warning` (PRD-prose mnemonic `W_UNDERDETERMINED`) when
    /// an `auto` value cell in a [`TopologyTemplate`] is absent from the global read-set
    /// built from every template's constraint expressions AND objective terms.  Such a cell
    /// has no constraint or objective pinning it, so its value is underdetermined (free).
    ///
    /// **Detection-only**: the pass does NOT attempt resolution (assigning a default or
    /// propagating a value for the free cell) — that is explicitly out of scope per PRD §10.
    /// A future task may add resolution on top of this detection signal.
    ///
    /// **Scope**: delivers the "auto params absent from any constraint" clause of PRD §3.6.
    /// The complementary `Solved{unique:false}` clause is already served by the pre-existing
    /// free-auto warning (`engine_eval.rs:~2832`) and is NOT duplicated here to avoid
    /// double-emit.
    Underdetermined,
    /// Origin: `crates/reify-eval/src/engine_eval.rs` —
    ///          `detect_robustness_floor_applied` post-pass in `pub fn eval`, wired
    ///          immediately after `detect_underdetermined`.
    /// Severity: `Info` (set at the construction site in the post-pass).
    ///
    /// Emitted once per qualifying template when the DimensionalSolver synthesises
    /// a robustness floor for a Money-dimensioned cost-minimisation objective
    /// (`RobustnessFloorApplied` ← scope_qualifies_for_robustness_floor: objective
    /// is Money + ≥1 inequality constraint).  The floor parks each resolved auto
    /// value OFF the constraint boundary by a default margin
    /// (max(REL_MARGIN × |bound|, ABS_FLOOR_SI)).
    ///
    /// See also: `RobustnessFloorInfeasible` (the Error counterpart emitted by the
    /// solver when the floor makes the problem infeasible).
    ///
    /// The PRD-prose mnemonic for this code is `I_ROBUSTNESS_FLOOR_APPLIED`
    /// (see `docs/prds/v0_6/continuous-cost-minimisation.md` §2.2 / §8.1).
    RobustnessFloorApplied,
    /// Origin: `crates/reify-constraints/src/solver.rs` — `DimensionalSolver`
    ///          `solve_core_with_sd_tolerance` Infeasible path.
    /// Severity: `Error` (set at the construction site in the solver).
    ///
    /// Emitted when the robustness floor added for a Money-dimensioned
    /// cost-minimisation objective makes the constraint system infeasible, while
    /// the un-floored constraint box is itself feasible.  The distinct code lets
    /// downstream tooling distinguish "inherently infeasible constraints" (which
    /// carry `ConstraintUnsatisfiable`) from "infeasible only because of the
    /// robustness margin" (this code), so the user can either relax the design
    /// or reduce the margin.
    ///
    /// See also: `RobustnessFloorApplied` (the Info counterpart emitted by eval
    /// when the floor is applied but the problem remains feasible).
    ///
    /// The PRD-prose mnemonic for this code is `E_ROBUSTNESS_FLOOR_INFEASIBLE`
    /// (see `docs/prds/v0_6/continuous-cost-minimisation.md` §2.2 / §8.1).
    RobustnessFloorInfeasible,
    /// Origin: `crates/reify-compiler/src/entity.rs` — special-form typing for
    ///          `minimize cost_robustness_tradeoff(cost_expr, λ)` (task γ #4791).
    /// Severity: `Error` (set at the construction site in the compiler).
    ///
    /// Emitted when the first argument of a `cost_robustness_tradeoff(cost_expr, λ)`
    /// call does not type as `Type::Scalar { dimension: MONEY }`. Independent of
    /// (co-emittable with) `CostTradeoffInvalidLambda` — a call can fail both checks
    /// at once (e.g. `cost_robustness_tradeoff(<length-expr>, 2.0)`).
    ///
    /// The PRD-prose mnemonic for this code is `E_COST_TRADEOFF_NON_MONEY`
    /// (see `docs/prds/v0_6/continuous-cost-minimisation.md` §2.4 / §8.1).
    CostTradeoffNonMoneyArg,
    /// Origin: `crates/reify-compiler/src/entity.rs` — special-form typing for
    ///          `minimize cost_robustness_tradeoff(cost_expr, λ)` (task γ #4791).
    /// Severity: `Error` (set at the construction site in the compiler).
    ///
    /// Emitted when the second argument (`λ`) of a `cost_robustness_tradeoff(cost_expr, λ)`
    /// call is not a compile-time numeric literal in `[0, 1]` — v1 requires λ to be
    /// compile-time-known for the two-anchor solve (PRD §9 Q4; runtime/auto λ is future
    /// work). Independent of (co-emittable with) `CostTradeoffNonMoneyArg`.
    ///
    /// The PRD-prose mnemonic for this code is `E_COST_TRADEOFF_INVALID_LAMBDA`
    /// (see `docs/prds/v0_6/continuous-cost-minimisation.md` §2.4 / §8.1).
    CostTradeoffInvalidLambda,
    /// Origin: `crates/reify-compiler/src/variant_construct.rs` — named-field
    ///          enum-variant construction field-set check (task δ #3942).
    /// Severity: `Error` (set at the construction site in the variant checker).
    ///
    /// Emitted when a brace-form variant construction `Variant { ... }`
    /// (e.g. `Rect { width: 20mm }`) omits a field that the variant declares
    /// in its named-field payload (`Rect` declares both `width` and `height`).
    /// Canonical message form:
    /// `"variant '<variant>' is missing field '<field>'"`.
    ///
    /// See also: `VariantUnknownField` (a supplied field not declared by the
    /// variant) and `VariantPayloadType` (a supplied field whose value type
    /// mismatches the declared field type).
    ///
    /// The PRD-prose mnemonic for this code is `E_VARIANT_MISSING_FIELD`
    /// (see `docs/prds/v0_6/data-carrying-enums.md` §7.3 / §11 Q1).
    VariantMissingField,
    /// Origin: `crates/reify-compiler/src/variant_construct.rs` — named-field
    ///          enum-variant construction field-set check (task δ #3942).
    /// Severity: `Error` (set at the construction site in the variant checker).
    ///
    /// Emitted when a brace-form variant construction `Variant { ... }` supplies
    /// a field name that the variant does not declare. This includes supplying
    /// any field to a bare/`Unit` variant (whose declared field set is empty),
    /// e.g. `Point { x: 1mm }` where `Point` carries no payload, as well as a
    /// misspelled or extraneous field on a named-field variant, e.g.
    /// `Circle { diameter: 5mm }` where `Circle` declares `radius`.
    /// Canonical message form:
    /// `"variant '<variant>' has no field '<field>'"`.
    ///
    /// See also: `VariantMissingField` (a declared field that was not supplied)
    /// and `VariantPayloadType` (a supplied field whose value type mismatches
    /// the declared field type).
    ///
    /// The PRD-prose mnemonic for this code is `E_VARIANT_UNKNOWN_FIELD`
    /// (see `docs/prds/v0_6/data-carrying-enums.md` §7.3 / §11 Q1).
    VariantUnknownField,
    /// Origin: `crates/reify-compiler/src/variant_construct.rs` — named-field
    ///          enum-variant construction payload type check (task δ #3942).
    /// Severity: `Error` (set at the construction site in the variant checker).
    ///
    /// Emitted when a brace-form variant construction supplies a declared field
    /// whose value expression has a type incompatible with the field's declared
    /// type, e.g. `Circle { radius: "x" }` where `radius` is declared `Length`
    /// but the supplied value is a `String`. The field-set is correct (the
    /// field is declared and supplied); only the value type mismatches. The
    /// check uses `type_compat::type_compatible(declared, actual)`.
    /// Canonical message form:
    /// `"field '<field>' of variant '<variant>' expects type <declared>, got <actual>"`.
    ///
    /// See also: `VariantMissingField` and `VariantUnknownField` (the field-set
    /// checks, which run before this type check).
    ///
    /// The PRD-prose mnemonic for this code is `E_VARIANT_PAYLOAD_TYPE`
    /// (see `docs/prds/v0_6/data-carrying-enums.md` §7.3 / §11 Q1).
    VariantPayloadType,
    /// Origin: `crates/reify-compiler/src/variant_construct.rs` — named-field
    ///          enum-variant construction field-set check (task δ #3942).
    /// Severity: `Error` (set at the construction site in the variant checker).
    ///
    /// Emitted when a brace-form variant construction `Variant { ... }` supplies
    /// the SAME field name more than once, e.g.
    /// `Rect { width: 20mm, width: 10mm, height: 5mm }`. The grammar permits the
    /// repeated key syntactically, but value assembly takes the FIRST occurrence
    /// in declaration order and would otherwise silently drop the rest — a quiet
    /// correctness footgun for a typo'd repeated field. One diagnostic is emitted
    /// per extra (2nd, 3rd, …) occurrence.
    /// Canonical message form:
    /// `"variant '<variant>' has duplicate field '<field>'"`.
    ///
    /// See also: `VariantMissingField`, `VariantUnknownField`, and
    /// `VariantPayloadType` (the other construction field-set / type checks).
    ///
    /// The PRD-prose mnemonic for this code is `E_VARIANT_DUPLICATE_FIELD`
    /// (illustrative, per `docs/prds/v0_6/data-carrying-enums.md` §11 Q1 —
    /// codes are tactical; this one is additive to the three illustrative codes).
    VariantDuplicateField,
    /// Origin: `crates/reify-compiler/src/expr.rs` — named-field enum-variant
    ///          match pattern field-set check (task ε #3944).
    /// Severity: `Error` (set at the match-arm site in the pattern compiler).
    ///
    /// Emitted when a brace-form variant match pattern `Variant { field: binder,
    /// ... }` binds a field name that the variant does not declare. This includes
    /// any field bound against a bare/`Unit` variant (whose declared set is empty),
    /// as well as a misspelled or extraneous field on a named-field variant, e.g.
    /// `Circle { diameter: d } => ...` where `Circle` declares `radius`.
    /// Canonical message form:
    /// `"pattern for variant '<variant>' binds unknown field '<field>'"`.
    ///
    /// See also: `PatternMissingField` (a declared field not bound by the pattern)
    /// and `VariantUnknownField` (the analogous construction-side check).
    ///
    /// The PRD-prose mnemonic for this code is `E_PATTERN_UNKNOWN_FIELD`
    /// (see `docs/prds/v0_6/data-carrying-enums.md` §7.3 / §11 Q1).
    PatternUnknownField,
    /// Origin: `crates/reify-compiler/src/expr.rs` — named-field enum-variant
    ///          match pattern field-set check (task ε #3944).
    /// Severity: `Error` (set at the match-arm site in the pattern compiler).
    ///
    /// Emitted when a brace-form variant match pattern `Variant { field: binder,
    /// ... }` omits a field that the variant declares in its named-field payload.
    /// For example `Rect { width: w } => ...` where `Rect` declares both `width`
    /// and `height` — the pattern must bind every declared field (PRD §4.3 / INV-1).
    /// Canonical message form:
    /// `"pattern for variant '<variant>' is missing field '<field>'"`.
    ///
    /// See also: `PatternUnknownField` (a bound field not declared by the variant)
    /// and `VariantMissingField` (the analogous construction-side check).
    ///
    /// The PRD-prose mnemonic for this code is `E_PATTERN_MISSING_FIELD`
    /// (see `docs/prds/v0_6/data-carrying-enums.md` §7.3 / §11 Q1).
    PatternMissingField,

    /// Origin: `crates/reify-eval/src/engine_eval.rs` (post-eval annotation-eval
    /// driver pass, annotation-args ε task #3556).
    ///
    /// Emitted as a `Severity::Error` when a `AtMaterialization` annotation arg
    /// expression evaluation fails at structure-instance materialization time.
    /// There are two failure modes, both replacing the instance cell with
    /// `Value::Undef` (Determined) so downstream consumers never observe a
    /// partially-materialized instance:
    ///
    /// 1. The compiled expression evaluates to `Value::Undef` — the expression
    ///    contained an unresolved identifier or other eval-time failure.
    ///    Canonical message form:
    ///    `"annotation @<name> arg '<arg>' on '<cell>': materialization-time evaluation failed (eval returned Undef)"`.
    ///
    /// 2. The evaluated value's kind does not match the schema `ArgType` (e.g.
    ///    the expression evaluated to `Value::Bool` but the arg expects `Real`).
    ///    Canonical message form:
    ///    `"annotation @<name> arg '<arg>' on '<cell>': materialization-time evaluation failed (type mismatch)"`.
    ///
    /// The PRD-prose mnemonic for this code is `E_ANNOTATION_EVAL_FAILED`
    /// (severity convention: `E_*` → Error). Registered in task #3556
    /// (annotation-args ε, PRD §4 Phase 2 LEAF).
    AnnotationEvalFailed,
    /// Origin: `crates/reify-compiler/src/variant_construct.rs` — generic-variant
    ///          construction type-argument inference (task γ #4031).
    /// Severity: `Error` (set at the construction site in the variant checker).
    ///
    /// Emitted when payload-driven type-argument inference for a generic enum's
    /// variant construction binds the same type parameter to two different
    /// concrete types across the supplied payload fields, e.g. for
    /// `enum Pair<T> { Both { a: T, b: T } }`, constructing
    /// `Both { a: 1mm, b: 1N }` binds `T` to `Length` (from `a`) and to `Force`
    /// (from `b`) at a single construction site (PRD §5 D3 / INV-3). Detected by
    /// the reused `type_compat::unify` call returning `Err(TypeArgConflict)` —
    /// the same conservative single-pass machinery `FnTypeArgConflict` uses for
    /// generic function call-site inference (task 4231). When this fires, value
    /// assembly is suppressed (anti-cascade).
    ///
    /// The recursive form `Node { left: Leaf{value:1mm}, right: Leaf{value:1N} }`
    /// cannot fire this code: under D1 type erasure a constructed `Leaf{..}` has
    /// result type `Type::Enum("Tree")` with no type-arg slot, so unifying the
    /// declared `Tree<T>` field against it binds nothing for `T` (PRD §7.3 note).
    /// Canonical message form:
    /// `"type parameter '<param>' bound to both <existing> and <incoming>"`.
    ///
    /// See also: `VariantPayloadType` (a supplied field whose value type
    /// mismatches its declared — possibly type-parameter-substituted — type)
    /// and `FnTypeArgConflict` (the analogous call-site check for generic
    /// functions).
    ///
    /// The PRD-prose mnemonic for this code is `E_ENUM_TYPE_ARG_CONFLICT`
    /// (see `docs/prds/v0_6/generic-data-carrying-enums.md` §5 D3 / §7.3 / §9 G6).
    EnumTypeArgConflict,

    /// Origin: `crates/reify-compiler/src/recursion_guard.rs` — the shared
    /// depth cap enforced at both compiler expression-recursion entry points
    /// (`compile_expr_guarded_with_expected` in `expr.rs` and
    /// `compile_geometry_call` in `geometry.rs`, task #5337).
    ///
    /// Emitted as a `Severity::Error` when the live cross-function compile
    /// recursion depth exceeds `MAX_COMPILE_RECURSION_DEPTH`, i.e. an
    /// expression (typically deeply-nested boolean geometry such as
    /// `difference(difference(…), …)`) nests past the cap. Rather than
    /// recursing further — which would eventually overflow the compile
    /// thread's stack and SIGSEGV the whole process (uncatchable by an
    /// embedder's `catch_unwind`) — the compiler bails loudly: the expression
    /// site is poisoned (`Type::Error`, anti-cascade) / the geometry call
    /// returns `None`.
    ///
    /// Reporting cardinality: **at most one per outermost compile entry**.
    /// A wide node at the cap boundary fails every over-deep child, but only
    /// the first pushes this diagnostic — `recursion_guard` latches emission
    /// and re-arms when the recursion depth returns to 0 — so the error panel
    /// shows one error per over-deep top-level expression, not one per child.
    ///
    /// Canonical message form:
    /// `"E_EXPR_NESTING_TOO_DEEP: expression nests too deeply (exceeded <N> levels); bind intermediate results with \`let\` to reduce nesting depth"`.
    ///
    /// PRD-prose mnemonic: `E_EXPR_NESTING_TOO_DEEP` (severity convention:
    /// `E_*` → Error).
    /// Minting rationale: `DiagnosticCode` is `#[non_exhaustive]` with no
    /// exhaustive match-on-self and derives serde `Serialize`/`Deserialize`, so
    /// adding one variant is non-breaking for downstream consumers and it
    /// round-trips automatically (follows the `TraitRefinementChainTooDeep`
    /// too-deep precedent).
    ExpressionNestingTooDeep,
    /// Origin: every `arg_acceptance`-backed chokepoint, on BOTH sides of the
    /// eval/stdlib split. The original (task 5743) is
    /// `crates/reify-eval/src/geometry_ops.rs` — `eval_named_arg_length` (every
    /// LENGTH-semantic geometry arg: primitive/profile dimensions, pattern
    /// spacing, mirror-plane and circular-pattern axis origins), plus the two
    /// quiet-degrade readers `resolve_spec_arg` and `resolve_density_arg`.
    ///
    /// Since task 5791 the origin ALSO covers the reify-stdlib READER and FIELD
    /// surface: `reify_ir::arg_acceptance::accept_field` (the struct-field
    /// sibling of `accept_arg`), the reify-stdlib `diagnose` classifiers (the 8
    /// `*_diagnose` re-exports in `crates/reify-stdlib/src/lib.rs`), and the
    /// `ComputeOutcome::Failed { diagnostics, .. }` transport that carries them
    /// out. That widening is not speculative: the `bbox` arm at
    /// `crates/reify-stdlib/src/geometry.rs:1670-1681` (task 6081) has carried
    /// this code since 2026-08-27, which is the already-shipped counter-example
    /// proving the old eval-only line was too narrow.
    ///
    /// One code for one rejection REASON, across both surfaces — BINDING ruling
    /// A7 (Leo, 2026-08-30, esc-5791-3) and PRD
    /// `docs/prds/v0_6/dimension-checked-readers.md` §6 decision 1's
    /// RECONCILIATION block (landed b3ba3228f5). `ArgDimensionMismatch` is
    /// deliberately NOT minted.
    ///
    /// Canonical message form:
    /// `"{builtin}: {arg_name} argument expects {expected}, got {got}; {hint}"`
    ///
    /// The wording is owned SOLELY by
    /// `crates/reify-ir/src/arg_acceptance.rs`'s `ArgRejection::message` — producers
    /// attach this code, they never re-phrase the text. That single-owner rule is
    /// what lets the ANGLE (PRD 3) and reader (PRD 5) follow-ups inherit
    /// byte-identical diagnostics, and it is why the migration hint (e.g.
    /// ``"pass a dimensioned length such as `5mm`"``) lives on the `ArgSpec`
    /// rather than at any call site.
    ///
    /// Emitted when a builtin argument that carries a PHYSICAL DIMENSION by
    /// contract is given a bare/dimensionless number or a value of the wrong
    /// dimension. The hazard is the silent 1000x one: `Value::as_f64` reads a
    /// bare `12` as SI **metres**, so `box(12, ...)` is a 12-metre box, not a
    /// 12mm one.
    ///
    /// SEVERITY-NEUTRAL: this code pins the *reason*, not the *severity*. It
    /// rides `Severity::Error` at the op-failing chokepoint (`eval_named_arg_length`,
    /// whose `Err` makes `compile_geometry_op` drop the op), and deliberately
    /// keeps `Severity::Warning` at the two legacy quiet-degrade readers
    /// (`resolve_spec_arg` / `resolve_density_arg`), which return `None` and let
    /// the build continue. Promoting those two is a real exit-code change for
    /// `edges_at_height` / `geo_equiv` / `faces_by_normal` / the density ladder
    /// and is tracked as its own follow-up — do not "fix" the asymmetry by
    /// reading this doc as a severity contract.
    ///
    /// The PRD-prose mnemonic for this code is `E_DIMENSIONED_ARG_REJECTED`
    /// (see `docs/prds/v0_6/units-length-gate-completion.md`).
    ///
    /// Minting rationale (PRD Open Question 1, DECIDED HERE by task 5743):
    /// - Distinct from [`DimensionMismatch`], whose documented origin is
    ///   reify-compiler's binary-op / range-bounds sites and whose canonical form
    ///   `"dimension mismatch in {op}: {left} vs {right}"` is an OPERATOR-level
    ///   invariant (Add/Sub-specific), not a builtin parameter contract.
    /// - Distinct from [`ArgTypeMismatch`], which was the closer candidate and
    ///   was considered seriously — its own doc says its `{type_name}`
    ///   deliberately mirrors this runtime `ArgRejection::message` wording. It is
    ///   rejected because its documented Origin is the COMPILE layer
    ///   (`builtin_signatures` / conformance), and PRD decision D2 keeps compile
    ///   and eval as two first-class, independently observable layers: PRD leaf
    ///   eta will emit `ArgTypeMismatch` at the compile layer for these very same
    ///   argument positions, so sharing one code would make "which layer rejected
    ///   this?" unanswerable from the code alone.
    /// - ONE shared runtime code, not one per dimension: PRDs 3 (ANGLE) and 5
    ///   (readers) are chartered to reuse THIS variant and must NOT mint
    ///   per-dimension siblings.
    ///
    /// Cost of minting is near zero: `DiagnosticCode` is `#[non_exhaustive]`,
    /// has no `impl` block anywhere in the workspace (no `as_str`/`Display`/
    /// `FromStr`/exhaustive match-on-self), no exhaustiveness test, no docs
    /// registry, no `reify-audit` check and no mirrored GUI enum — so this is a
    /// one-variant addition that serde round-trips automatically (same
    /// non-breaking argument as `ExpressionNestingTooDeep` above).
    DimensionedArgRejected,
    /// Origin: the `dir(...)` builtin (docs/prds/v0_6/direction-typing.md
    /// C4/C11) when `reify_ir::direction::UnitVec3::from_vector` returns a
    /// `DirectionFault` — a zero, sub-floor or non-finite vector has no unit
    /// Direction.
    ///
    /// Runtime `Severity::Error`; the message embeds the
    /// `E_DegenerateDirection` mnemonic because the CLI does not print codes.
    /// Distinct from `DimensionedArgRejected` (the wrong-units fault).
    DegenerateDirection,
    /// Origin:
    /// `crates/reify-eval/src/tolerance_combine.rs::unenforced_representation_bound_diagnostic`
    /// — the single shared refusal builder, emitted from BOTH export surfaces:
    /// `reify build -o <file>` (`cmd_build`'s `-o` arm, `crates/reify-cli/src/main.rs`)
    /// and the occurrence-driven `Engine::build_outputs_with_result`
    /// (`crates/reify-eval/src/engine_build.rs`).
    ///
    /// Emitted as a `Severity::Error` when the module declares a
    /// `RepresentationWithin` bound that the export path cannot demonstrate it
    /// honours. The artifact is then **REFUSED** — no bytes are written and no
    /// pre-existing file at the destination is truncated — rather than written
    /// and reported successful, which is the failure described in PRD
    /// `docs/prds/v0_6/precision-nominal-representation-guarantee.md` §1.1
    /// (task **η** / C-SURFACE (2)). `Error` severity is load-bearing, not
    /// cosmetic: it is what `cmd_build`'s existing
    /// `diagnostics.iter().any(|d| d.severity == Severity::Error)` gate keys
    /// on, so the refusal exits non-zero with no new CLI exit logic
    /// (PRD INV-SF-2: "η rides `cmd_build`'s existing gate rather than adding a
    /// per-code bolt-on").
    ///
    /// The refusal is a STATIC module-shape decision taken before any deviation
    /// is measured, so it fires for any declared bound, achievable or not.
    /// Narrowing it to genuinely unachievable bounds is follow-on task **θ**,
    /// which is hard-blocked on task 6085 giving the export path a real
    /// tessellation-tolerance measurement (PRD §5 dependency table, §9 task θ).
    ///
    /// Canonical message form:
    /// `"E_REPR_BOUND_UNENFORCED_ON_EXPORT: <subject>: <bound> …"` — built by
    /// `unenforced_representation_bound_diagnostic` from
    /// `compute_representation_bounds`' subject → tightest-bound table, so every
    /// bounded subject is named in deterministic `BTreeMap` order.
    ///
    /// PRD-prose mnemonic: `E_REPR_BOUND_UNENFORCED_ON_EXPORT` (severity
    /// convention: `E_*` → Error). Its message-embedded twin is
    /// `reify_eval::E_REPR_BOUND_UNENFORCED_ON_EXPORT`, which exists because the
    /// CLI integration tests observe only captured stderr TEXT and have no
    /// access to this typed code.
    ///
    /// Minting rationale: `DiagnosticCode` is `#[non_exhaustive]`, has no
    /// exhaustive match-on-self anywhere in the workspace (the only `match self`
    /// arms in this file are on `Severity`), and derives feature-gated serde
    /// `Serialize`/`Deserialize` with `rename_all = "PascalCase"` — so adding one
    /// variant is non-breaking for downstream consumers and round-trips
    /// automatically (same non-breaking argument as `ExpressionNestingTooDeep`
    /// and `DimensionedArgRejected` above).
    RepresentationBoundUnenforcedOnExport,
    /// Origin: `crates/reify-eval/src/engine_eval.rs::Engine::eval_cached`
    /// (task **5240**) — the guarded-groups fall-through at the head of that
    /// function.
    ///
    /// Emitted as a `Severity::Warning` when `eval_cached` is handed a module
    /// whose templates carry a non-empty `guarded_groups` (a `where`-block).
    /// The incremental path cannot evaluate guarded cells, so it delegates
    /// wholesale to the cold `eval()` — which handles them correctly — and
    /// tags the delegation with this code.
    ///
    /// **This is an INTERNAL engine note, not a user fault.** Unlike every
    /// other eval-time diagnostic (circular let-binding, param-override
    /// mismatch, sub-component lookup failure, solver Infeasible/NoProgress),
    /// nothing about the user's source is wrong when it fires: the values
    /// returned are the correct cold-eval ones. It exists so a caller can tell
    /// "the incremental cache was bypassed for this call" from "the cache
    /// served everything" — the two are otherwise indistinguishable, because
    /// the bypass branch's `CacheStats` hit/miss/early-cutoff counters are all
    /// zero either way.
    ///
    /// Because it is not user-facing, `reify-lsp`'s eval-diagnostic merge
    /// (`crates/reify-lsp/src/diagnostics.rs::compute_diagnostics_with_state`)
    /// is the one consumer that deliberately DROPS it: every valid `.ri` file
    /// using `where` — including the shipped stdlib
    /// `crates/reify-compiler/stdlib/determinacy_purposes.ri` and
    /// `examples/m5_guarded_enum.ri` — would otherwise show a spurious editor
    /// warning that flickers in and out as the user types, depending on
    /// whether that keystroke took the warm path. That filter matches on this
    /// code, never on the message prose, so a copy-edit to the wording cannot
    /// silently re-open the leak.
    ///
    /// Minting rationale: same as `RepresentationBoundUnenforcedOnExport`
    /// above — `DiagnosticCode` is `#[non_exhaustive]` with no exhaustive
    /// match-on-self anywhere in the workspace, so adding one variant is
    /// non-breaking and round-trips through the feature-gated serde derives
    /// automatically.
    EvalCachedGuardedGroupsFallback,
    /// Origin: all FOUR `@optimized`-target-not-registered emission sites, and
    /// only those:
    ///   - `crates/reify-eval/src/engine_eval.rs::evaluate_params_and_lets_unified` (SOFT)
    ///   - `crates/reify-eval/src/engine_eval.rs::evaluate_let_bindings` (SOFT)
    ///   - `crates/reify-eval/src/engine_admin.rs::dispatch_compute_node` (HARD)
    ///   - `crates/reify-eval/src/engine_compute.rs::run_compute_dispatch` (HARD)
    ///
    /// Two canonical message forms, both single-sourced from
    /// `engine_compute.rs`'s `NO_TRAMPOLINE_STEM` and built by the constructor
    /// pair beside it (`Engine::soft_no_trampoline_diagnostic`, a method so the
    /// empty-registry predicate below is spelled exactly once /
    /// `hard_no_trampoline_diagnostic`):
    /// - SOFT: `"@optimized target \"<t>\": no registered compute trampoline (falling back to body-inlining)"`
    /// - HARD: `"@optimized target \"<t>\": no registered compute trampoline"`
    ///
    /// The clause is present only at the SOFT sites because body-inlining is
    /// what those two call sites actually go on to do; the HARD sites return
    /// `Err` and never inline, so claiming a fallback there would be false.
    ///
    /// SEVERITY POLICY (task 5311; RULING in
    /// `docs/prds/v0_6/check-diagnostic-truthfulness.md` D4). At the two SOFT
    /// sites the severity is conditioned on the engine's compute registry:
    /// `Severity::Warning` iff the registry is entirely EMPTY, `Severity::Error`
    /// otherwise. An empty registry means the *driver* declared a
    /// trampoline-free posture — `reify-lsp` constructs its engine without
    /// calling `register_compute_trampolines` — so the missing trampoline is
    /// expected, not a defect, and reporting it as an error is a loud/silent
    /// mismatch. A driver that registered SOME trampolines (`reify check`,
    /// `reify eval`, `reify build`: 19 production targets) and is still missing
    /// THIS one is a genuine defect, so the severity stays `Severity::Error`
    /// there and keeps gating those exit codes.
    /// At the two HARD sites the severity is UNCONDITIONALLY `Severity::Error`
    /// — see `hard_no_trampoline_diagnostic`'s rustdoc for why the predicate is
    /// inapplicable there on the merits.
    ///
    /// The CODE is PRESERVED across that severity flip, deliberately: it names
    /// the CAUSE, while the severity reports how much the caller's posture
    /// makes that cause matter. Downstream tooling and tests should therefore
    /// match on this code rather than on the severity or on message substrings
    /// (the `hex_wedge_mesh_diagnostic` precedent below does the same).
    ///
    /// SIDE EFFECT OF CARRYING A CODE AT ALL — worth knowing before editing
    /// either constructor. `reify-cli`'s `dedup_diagnostics` short-circuits on
    /// `code.is_some()`, and its `merge_build_diagnostics` keys on the code, so
    /// a CODED entry is exempt from within-list collapsing while an UNCODED one
    /// is not. Before this variant existed the diagnostic was uncoded, so two
    /// byte-identical copies from two `@optimized` call sites collapsed into
    /// ONE printed line on `cmd_check`'s realization sub-path; they now both
    /// survive, so the line count under `check` is per CALL SITE rather than
    /// per distinct message. Measured while `check`'s compute registry was
    /// still empty, on `examples/anisotropic_bar.ri`: two
    /// `solver::elastic_static` lines; on `examples/fdm_bracket.ri`: three
    /// lines over two distinct targets. That is the behaviour
    /// `dedup_diagnostics`' own rationale asks for — a coded entry's
    /// multiplicity is a per-callout fact, not re-run noise — and the
    /// coded-vs-uncoded split is pinned by `dedup_collapses_only_uncoded_entries`
    /// and `dedup_exempts_the_coded_missing_trampoline_pair` in
    /// `crates/reify-cli/src/check_verdict/d2_pass_ordering_tests.rs`.
    ///
    /// Minting rationale: `DiagnosticCode` is `#[non_exhaustive]`, carries no
    /// `VARIANT_COUNT` backstop, and is never matched exhaustively anywhere in
    /// the workspace, so adding one variant is purely additive and round-trips
    /// through the feature-gated serde derives automatically.
    NoRegisteredComputeTrampoline,
    /// Origin: the FEA load-kind read surface,
    /// `crates/reify-eval/src/compute_targets/elastic_static.rs::extract_loads`
    /// (:4111-4152), whose `PointLoad` / `PressureLoad` / `Gravity`
    /// if/else-if chain has NO `else` arm and therefore silently DISCARDS every
    /// other `type_name`. The two kinds this code exists for are stdlib-declared
    /// but solver-unreachable: `TractionLoad`
    /// (`crates/reify-compiler/stdlib/fea_multi_case.ri:447`) and `BodyForce`
    /// (:477). An author who writes either one today gets a silently
    /// zero-contribution solve rather than a fault.
    ///
    /// Emitted at `Severity::Error`. Per PRD
    /// `docs/prds/v0_6/dimension-checked-readers.md` §6 decision 6, BOTH kinds
    /// self-identify in their own `.ri` comments as PLACEHOLDERS needing a
    /// type-surface extension this PRD does not own, so INV-SF-3 forbids the
    /// silent no-op and they get an explicit NAMED REJECTION rather than a
    /// wire-up. CONSTRUCTING a `TractionLoad`/`BodyForce` value stays legal —
    /// only passing one to a solver errors.
    ///
    /// Second origin, which widens the firing rule from FEA load kinds to any
    /// stdlib-input conformer kind a trampoline does not support:
    /// `reify_eval::compute_targets::stdlib_inputs::InputDecodeError::into_failed`,
    /// its `UnsupportedKind` arm (trampoline-decode α, task 8674). Its first
    /// producer is `transient_response`'s `ResolvedForcing::from_fields`
    /// (`crates/reify-eval/src/modal_ops.rs`), on a `ForcingFunction`
    /// conformer it has no sampler for.
    ///
    /// Canonical message forms:
    /// `"{solver}: unsupported FEA load kind '{type_name}'"` (the load-kind
    /// surface) and `"{target}: {input}: unsupported kind '{kind}'"` (the
    /// stdlib-input decode, e.g.
    /// `"transient_response: ForcingFunction: unsupported kind 'MyForce'"`).
    ///
    /// PRD-prose mnemonic: `E_FeaLoadKindUnsupported` (severity convention:
    /// `E_*` → Error).
    ///
    /// The load-kind surface's EMITTING call site is leaf γ3's, NOT task
    /// 5791's — α mints the vocabulary only. Note that the existing guard
    /// `extract_loads_unknown_type_name_is_silently_skipped`
    /// (`elastic_static.rs:8493-8524`) asserts ZERO NUMERIC CONTRIBUTION and
    /// NOT the absence of a diagnostic, so γ3 can start emitting without
    /// retargeting it.
    ///
    /// Minting rationale: `DiagnosticCode` is `#[non_exhaustive]` with no
    /// `impl` block anywhere in the workspace (no `as_str`/`Display`/`FromStr`/
    /// exhaustive match-on-self), no exhaustiveness test, no docs registry, no
    /// `reify-audit` check and no mirrored GUI enum
    /// (`crates/reify-lsp/src/convert.rs:435-459` is a deliberate 4-variant
    /// representative spread, not a census) — so this is a one-variant addition
    /// that is non-breaking for downstream consumers and round-trips through
    /// the feature-gated serde derives automatically (same measured argument as
    /// `DimensionedArgRejected` and `EvalCachedGuardedGroupsFallback` above).
    FeaLoadKindUnsupported,
    /// Origin:
    /// `reify_eval::compute_targets::stdlib_inputs::InputDecodeError::into_failed`
    /// (trampoline-decode α, task 8674), the one point where a compute
    /// trampoline's stdlib-input decode error becomes `ComputeOutcome::Failed`.
    ///
    /// Fires when a trampoline's stdlib input is not a structure
    /// (`NotAStructure`), lacks a declared non-`Option` field (`Missing`), or
    /// carries a value of the wrong shape for its position (`WrongShape`: not
    /// a list or vector, the wrong arity, a non-finite datum, a frame that
    /// does not decode, a Rust-minted payload element of the wrong variant or
    /// an `Undef` inside one, a zero direction, a negative count, a G-code
    /// toolpath that does not parse or lays no bead) or a scalar positional
    /// input that is not a number, or holds a value outside a string- or
    /// kind-typed position's closed set (`UnknownVariant`: an unknown
    /// `Support` type name, an unknown `PressureDirection` variant on a
    /// hand-built `PressureLoad`, an unknown `FDMProcess.infill_pattern`
    /// variant), naming the value and every supported spelling, or holds a
    /// value the shared datum decoder refuses at a `Direction`- or
    /// `Frame`-typed position (`DatumRefused`: e.g. a `Fixed` pressure
    /// direction whose `dir` is a raw vector).
    ///
    /// Ctor lowering fills every declared param, so a ctor-built value of the
    /// decoded structure never reaches the `Missing` arm. It is still
    /// reachable from a ctor-built value in one other way: a trait-typed
    /// position that falls back to a shape-based decoder the value does not
    /// fit. `solve_elastic_static`'s `material : ConstitutiveLaw` is one: a
    /// user `structure def MyLaw : ConstitutiveLaw { .. }` that is neither
    /// named anisotropic law falls back to the `ElasticMaterial` decoder and
    /// fails as `ElasticMaterial.youngs_modulus: missing`. Otherwise `Missing`
    /// fires only on hand-built `Value`s.
    ///
    /// Emitted at `Severity::Error`.
    ///
    /// Canonical message form: `"{target}: {input}[.{field}]: {reason}"`.
    ///
    /// Distinct from `DimensionedArgRejected` (the decode error's `Rejected`
    /// arm: every value a field's, component's or list entry's `ArgSpec`
    /// refuses, a wrong dimension or not a number at all; esc-5791-3, one
    /// code per reason) and from `FeaLoadKindUnsupported` (its
    /// `UnsupportedKind` arm).
    ComputeInputMalformed,
    /// Origin: `crates/reify-compiler/src/connect.rs::resolve_chain_endpoint`
    /// (spec §6.2 `chain` default-port inference).
    ///
    /// Canonical message:
    /// `"chain element '<name>' has no port usable as '<dir>'"` /
    /// `"chain element '<name>' has several ports usable as '<dir>' (…)"`.
    ///
    /// One code covers BOTH the zero- and several-candidate arms because they
    /// are one rule — "exactly one candidate port in this role" — and a reader
    /// acting on either takes the same remedy (name the port explicitly on
    /// that element). Splitting them would make the code a restatement of the
    /// message text rather than of the rule.
    ///
    /// PRD-prose mnemonic: `E_ChainPortNotUnique` (severity convention:
    /// `E_*` → Error).
    ChainPortNotUnique,
    /// Origin: `crates/reify-compiler/src/connect.rs::resolve_chain_endpoint`
    /// (spec §6.2 "a chain element must denote exactly one occurrence").
    ///
    /// Canonical message: `"chain element '<name>' names a whole collection,
    /// not one occurrence; chain its elements, e.g. 'forall v in <name>: chain
    /// v -> ...'"`.
    ///
    /// Distinct from `ChainPortNotUnique`: the element's port may well be
    /// unique — the defect is that the name denotes N occurrences, so the
    /// inferred port belongs to none of them. The remedies differ too (index
    /// the element or go through `forall`, rather than dot a port onto it).
    ///
    /// PRD-prose mnemonic: `E_ChainElementNotAnOccurrence` (severity
    /// convention: `E_*` → Error).
    ChainElementNotAnOccurrence,
    /// Origin: `crates/reify-compiler/src/geometry_list.rs::push_element_cap_error`
    /// (task #5385, geometry-list lets). One code for both emitters of the cap:
    /// the declaring geometry-list let, and an inline list passed straight to
    /// `union_all`/`intersection_all` — same condition, two places.
    ///
    /// Emitted at COMPILE time when a geometry list literal or a
    /// `generate(n, |i| <geometry>)` would unroll to more than
    /// `GEOMETRY_LIST_MAX_ELEMENTS` (256) elements. Each element becomes its own
    /// `RealizationDecl`, so the cap bounds the kernel work one list can mint.
    ///
    /// Canonical message:
    /// `"<subject> is limited to 256 geometry elements, but this one has <count>"`,
    /// where `<subject>` is `"a geometry list literal"` or
    /// `"generate() with a geometry-producing lambda"`.
    ///
    /// Severity: Error.
    ///
    /// Minting rationale (for this variant and the five `GeometryList*`
    /// variants below it): `DiagnosticCode` is `#[non_exhaustive]` with no
    /// exhaustive match-on-self, so adding variants is non-breaking for
    /// downstream consumers (follows the `GenerateNegativeCount` precedent). The
    /// six are separate codes because they are separate conditions with
    /// separate remedies; collapsing any of them would push a consumer that
    /// must tell them apart back onto message text.
    GeometryListTooManyElements,
    /// Origin: `crates/reify-compiler/src/geometry_list.rs::diagnose_unsupported_geometry_list`
    /// (task #5385).
    ///
    /// Emitted at COMPILE time for a let bound to `generate(<count>, |i|
    /// <geometry>)` whose count is not a non-negative `Int` LITERAL: each
    /// element becomes its own compile-time `RealizationDecl`, so the element
    /// count must be known when compiling. Distinct from
    /// `GenerateNegativeCount`, which is an EVAL-time check on a negative count
    /// VALUE for any `generate`, and fires only for a geometry-producing lambda
    /// — a scalar `generate` keeps accepting a computed count.
    ///
    /// Canonical message: `"generate() with a geometry-producing lambda
    /// requires a literal non-negative Int count"`.
    ///
    /// Severity: Error.
    GeometryListNonLiteralCount,
    /// Origin: `crates/reify-compiler/src/geometry_list.rs::diagnose_unsupported_geometry_list`
    /// (task #5385).
    ///
    /// Emitted at COMPILE time for a let bound to a list literal whose elements
    /// mix geometry and non-geometry expressions; the label anchors the first
    /// non-geometry element. Distinct from `CollectionLiteralKindMismatch`,
    /// which compares a literal's collection KIND (list/set/map) against an
    /// annotation rather than the kinds of its elements.
    ///
    /// Canonical message: `"list literal mixes geometry and non-geometry
    /// elements; a geometry list must contain only geometry expressions"`.
    ///
    /// Severity: Error.
    GeometryListMixedElements,
    /// Origin: `crates/reify-compiler/src/geometry_boolean.rs::compile_boolean_op`
    /// (task #5385), the single-argument `union_all`/`intersection_all` fold.
    ///
    /// Emitted at COMPILE time when the fold's sole argument is a geometry list
    /// that unrolls to ZERO elements, so there is no operand to fold.
    ///
    /// Canonical message: `"<op>() over an empty geometry list has nothing to
    /// fold; it needs at least one element"`.
    ///
    /// Severity: Error.
    GeometryListFoldEmpty,
    /// Origin: `crates/reify-compiler/src/geometry_boolean.rs::compile_boolean_op`
    /// (task #5385), the single-argument `union_all`/`intersection_all` fold.
    ///
    /// Emitted at COMPILE time when the fold's sole argument IS a collection,
    /// but not a statically unrollable geometry list — its elements are not
    /// geometry, or it cannot be unrolled at compile time. A single argument
    /// that is not a collection at all is NOT this code: it keeps the ordinary
    /// "expects at least 2 arguments" arity error.
    ///
    /// Canonical message: `"<op>()'s single argument must be a geometry list
    /// (a list literal of geometry, or generate(<literal>, |i| <geometry>))"`.
    ///
    /// Severity: Error.
    GeometryListFoldArgNotGeometry,
    /// Origin: `crates/reify-compiler/src/geometry_boolean.rs::compile_boolean_op`
    /// (task #5385), the multi-argument `union_all`/`intersection_all` form.
    ///
    /// Emitted at COMPILE time when a geometry list is passed ALONGSIDE other
    /// arguments. A geometry list is folded only as the sole argument, so the
    /// mixed call is rejected rather than treating the list as one operand.
    ///
    /// Canonical message: `"<op>() takes a geometry list only as its SOLE
    /// argument; fold this list on its own, or write out its elements alongside
    /// the other arguments"`.
    ///
    /// Severity: Error.
    GeometryListFoldMixedArgs,
    /// Origin: `crates/reify-compiler/src/geometry_operand.rs` (task #5425,
    /// PRD `docs/prds/v0_6/uniform-member-access.md` §5 C2), rendered for
    /// both geometry-position consumers: boolean operands
    /// (`geometry_boolean.rs`) and the geometry slots of every other geometry
    /// op (`geometry.rs`).
    ///
    /// Emitted at COMPILE time when an operand in a geometry position is
    /// statically NOT `Geometry`. When the operand is a structure instance the
    /// diagnostic's `candidates` list that structure's Geometry-typed members.
    ///
    /// Canonical message: `"<op>() argument <n> must be a geometry
    /// expression, found <Type>"`; a role-labelled slot names its role,
    /// `"<op>() <role> (argument <n>) must be a geometry expression, found
    /// <Type>"`. An operand whose type is not statically known is
    /// `GeometryOperandUntyped` instead.
    ///
    /// Severity: Error.
    GeometryOperandNotGeometry,
    /// Origin: `crates/reify-compiler/src/geometry_operand.rs` (task #5425,
    /// PRD `docs/prds/v0_6/uniform-member-access.md` §5 C2), rendered for
    /// both geometry-position consumers, like `GeometryOperandNotGeometry`.
    ///
    /// Emitted at COMPILE time when an operand in a geometry position has no
    /// static type verdict (an unknown callee, a trait-typed value, a path the
    /// member resolver cannot type), did not lower as geometry, and no other
    /// reporter said why. A poisoned operand never draws it: its poisoner
    /// already reported the defect. Distinct from `GeometryOperandNotGeometry`: no type
    /// was found, so none is named; a `Geometry`-typed operand never draws it.
    ///
    /// Canonical message: `"<op>() argument <n> must be a geometry
    /// expression"`; a role-labelled slot names its role, as above.
    ///
    /// Severity: Error.
    GeometryOperandUntyped,
    /// Origin: `crates/reify-compiler/src/geometry_operand.rs` (task #5425,
    /// PRD `docs/prds/v0_6/uniform-member-access.md` §5 C2).
    ///
    /// Emitted at COMPILE time when an operand in a geometry position IS
    /// `Geometry`-typed but has no geometry-position lowering yet: a geometry
    /// member reached through nested subs, a call to a user function returning
    /// `Geometry`, or a `Geometry`-typed value with no realization behind it.
    /// Distinct from `GeometryOperandNotGeometry`: the operand's type is right.
    ///
    /// Canonical message: `"<op>() argument <n>: <what> cannot be used in a
    /// geometry position yet"`.
    ///
    /// Severity: Error.
    GeometryOperandUnsupported,
    /// Origin: `crates/reify-compiler/src/module_dag.rs::ModuleDag::compile_module`
    /// (task #5516, PRD resolution-unification I2).
    ///
    /// Emitted when a DAG-walked (imported) module fails to parse; one per
    /// parse error. The entry still compiles, so the failure surfaces on the
    /// importing entry, attributed to the imported file.
    ///
    /// Canonical message: `"parse error in imported module '<key>' at
    /// <path>:<line>:<col>: <message>"`.
    ///
    /// Severity: Error.
    ImportedModuleParseError,
    /// Origin: `crates/reify-compiler/src/expr.rs::later_declared_structure_error`
    /// (task #5494, PRD stdlib-namespace D-8).
    ///
    /// Emitted at COMPILE time when a free fn's body or param default uses the
    /// template of a module-local `structure def` that is declared BELOW the fn
    /// — by constructing it (`Foo()`) or by member access on a param typed as it
    /// (`m.x`). Fn bodies compile in source order, interleaved with structure
    /// templates, so a fn may use a same-module structure's template only if the
    /// `structure def` is declared above the fn. The fix-it is to move it.
    ///
    /// Canonical message: `"structure '<Name>' is declared after this function;
    /// move `structure def <Name>` above it"`.
    ///
    /// Severity: Error.
    StructureDeclaredAfterFunction,
    /// Origin: `crates/reify-compiler/src/expr.rs::pending_default_error`
    /// (task #5494, PRD stdlib-namespace D-8).
    ///
    /// Emitted at COMPILE time when a call omits a defaulted arg of a
    /// same-module fn overload whose default uses a same-module structure, from
    /// a site that compiles before that fn's slot in the source-order pass (a
    /// field, a trait-static fn body, an ambient default, or a structure
    /// declared above the fn). Such a default only exists once the structure's
    /// template does, so only free fns and structures declared below the fn may
    /// omit it; fields, trait-static fns and ambient defaults never can.
    ///
    /// Canonical message: `"function '<fn>' param '<param>' default is not
    /// available here: it uses a same-module structure, so only free fns and
    /// structures declared below `fn <fn>` may omit it; fields, trait-static
    /// fns and ambient defaults must pass it explicitly"`.
    ///
    /// Severity: Error.
    FnDefaultNotYetAvailable,
    /// Origin: `crates/reify-compiler/src/compile_builder/entities_phase.rs::fn_tables_misaligned`
    /// (task #5494).
    ///
    /// INTERNAL COMPILER ERROR. The unified source-order pass found a `fn`
    /// declaration whose per-fn records (resolved signature, param-default
    /// outcome, or call-table signature stub, all indexed by declaration order)
    /// describe a different fn. Reported instead of silently skipping the fn's
    /// body or swapping the wrong call-table slot.
    ///
    /// Canonical message: `"internal compiler error: fn '<fn>' (fn declaration
    /// #<i>) does not match <record>; <consequence>"`.
    ///
    /// Severity: Error.
    FnDeclTablesMisaligned,
    /// Origin: `gui/src-tauri/src/engine.rs::unanchored_import_warning`, the GUI's
    /// buffer-only compile (task #5519, PRD resolution-unification D-10).
    ///
    /// Emitted when a compile with no file anchor (GUI `load_from_source`, or
    /// `update_source` before any `load_file`) contains imports a file-backed
    /// compile would follow, which it therefore cannot resolve. One per buffer,
    /// naming every such import, located at the first.
    ///
    /// Canonical message: `"import \"<a>\", \"<b>\" not resolved: imports
    /// require a file-backed buffer — open the .ri file to resolve them"`.
    ///
    /// Severity: Warning.
    ImportRequiresFileBackedBuffer,
    /// Origin: `crates/reify-stdlib/src/trajectory/trampoline.rs::ShapeInputFault::to_error`
    /// (the `UncoveredJoint` arm), task #6941.
    ///
    /// Emitted when a TOTS-arm profile joint has no `actuator_limits`
    /// `JointLimit` bounding it: the field is absent, the list is empty, or the
    /// only limits are on other joints. The solver never substitutes a default
    /// bound.
    ///
    /// Canonical message: `"<builtin>: actuator_limits has no entry for profile
    /// joint <j>; a TOTS shaper solves only the joints an actuator limit
    /// bounds"`.
    ///
    /// Severity: Error.
    ///
    /// Distinct from [`Self::DimensionedArgRejected`]: a missing bound, not a
    /// wrong-dimension field (one code per rejection reason).
    TotsJointUncovered,
    /// Origins: `crates/reify-compiler/src/conformance/sub_component_validation.rs`
    /// at check time and the `reify-eval` evaluation-graph build at eval time
    /// (task #5523, PRD resolution-unification boundary #15; PRD prose
    /// `E_UNKNOWN_SUB_STRUCTURE`). Both build it through
    /// `SubComponentDecl::unknown_structure_diagnostic`.
    ///
    /// Emitted when a `sub`'s structure (a keyed sub's element structure) names
    /// no template the declaring module's definition environment can see: its
    /// own, a direct import's `pub` ones, or the stdlib's.
    ///
    /// Canonical message: `"sub-component \"<sub>\" references unknown
    /// structure \"<structure>\""`.
    ///
    /// Severity: Error.
    UnknownSubStructure,
    /// Origin: `crates/reify-compiler/src/compile_builder/pre_pass.rs::module_path_decl_diag`
    /// (task #6953, PRD resolution-unification ξ, boundary #16; spec §7.1; PRD
    /// prose `E_MODULE_PATH_MISMATCH`).
    ///
    /// Emitted when a module's top-of-file `module` declaration names a path
    /// other than the one its location gives it, for every module a program or
    /// DAG compiles: the entry, each import unit (re-homed onto the entry,
    /// prefixed with the imported file's path) and the stdlib build. The
    /// message names the declaration that fixes it.
    ///
    /// Canonical message: ``"E_MODULE_PATH_MISMATCH: declared module path
    /// '<declared>' does not match expected path '<expected>' (<origin>);
    /// declare `module <expected>` instead (spec §7.1)"``.
    ///
    /// Severity: Error.
    ModulePathMismatch,
    /// Origin: `crates/reify-compiler/src/compile_builder/pre_pass.rs::module_path_decl_diag`
    /// (task #6953, PRD resolution-unification ξ, boundary #16; spec §7.1; PRD
    /// prose `W_MODULE_DECL_MISSING`).
    ///
    /// Emitted when a module has no top-of-file `module` declaration, for
    /// every module a program or DAG compiles: the entry, each import unit
    /// (re-homed onto the entry, prefixed with the imported file's path) and
    /// the stdlib build. The message names the declaration to add.
    ///
    /// Canonical message: ``"W_MODULE_DECL_MISSING: file has no top-of-file
    /// `module` declaration; expected `module <expected>` (spec §7.1)"``.
    ///
    /// Severity: Warning.
    ModuleDeclMissing,
    /// Origin: the existing compile, `reify-compiler`, at a `purpose Name(args)`
    /// member line (docs/prds/instances-on-the-core.md, decision D5).
    ///
    /// Emitted when a source applies a purpose. The parser is shared, so the
    /// line parses for the existing compile too, which does not check it; an
    /// error, not a warning, so a file that applies a purpose cannot pass
    /// `check` with the purpose unchecked.
    ///
    /// Canonical message: ``"applying purpose `<name>` needs the new evaluation
    /// engine, and this compile does not check it"``.
    ///
    /// Severity: Error.
    PurposeApplicationNeedsNewEngine,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.7).
    ///
    /// Emitted when a `minimize` or `maximize` is written inside a purpose's
    /// body: a purpose decides nothing.
    ///
    /// Canonical message: ``"an objective inside purpose `<purpose>`; write it in
    /// the definition"``.
    ///
    /// Severity: Error.
    ObjectiveInPurpose,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decision D13 item 22).
    ///
    /// Emitted when an `auto` is written inside a purpose's body: like an
    /// objective, it would make the purpose decide something.
    ///
    /// Canonical message: ``"`auto` inside purpose `<purpose>`; write it in the
    /// definition"``.
    ///
    /// Severity: Error.
    AutoInPurpose,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.7; design 15.2).
    ///
    /// Emitted at a purpose's declaration for a parameter of kind Constraint
    /// or Field.
    ///
    /// Canonical message: ``"a purpose's parameter may not be of kind <kind>"``.
    ///
    /// Severity: Error.
    PurposeParameterKindRefused,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decisions D2 and D10(e)).
    ///
    /// Emitted when the argument to a purpose's subject parameter does not
    /// name an instance: a value held in a cell, a whole collection, or an
    /// element whose index or key is not a literal. A subject that is not
    /// there to be named is `StructureMemberNotFound`.
    ///
    /// Canonical message: ``"a purpose's subject must name an instance (`self`,
    /// or a sub or element below it), not a value held in a cell; write `sub
    /// <name> : <Structure>`"``.
    ///
    /// Severity: Error.
    PurposeSubjectNotAnInstance,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decision D2; decision D13 item 23).
    ///
    /// Emitted when a `purpose Name(args)` line is written in a sub's braces,
    /// in a purpose's body or in a trait. In the braces `self` is the parent,
    /// so nothing there names the sub's instance; the message says to write
    /// the line in the parent with the sub as its subject.
    ///
    /// Canonical message: ``"a purpose applied in the braces of `<sub>`; write
    /// `purpose <name>(self.<sub>)` in `<Parent>`"``.
    ///
    /// Severity: Error.
    PurposeApplicationMisplaced,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decision D9).
    ///
    /// Emitted when a `purpose Name(args)` line names no purpose in scope. A
    /// subject that is not there to be named is `StructureMemberNotFound`.
    ///
    /// Canonical message: ``"unknown purpose `<name>`"``.
    ///
    /// Severity: Error.
    UnknownPurpose,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decision D9).
    ///
    /// Emitted when a `purpose Name(args)` line gives no argument for a
    /// parameter of the purpose that has no default. A subject that is not
    /// there to be named is `StructureMemberNotFound`.
    ///
    /// Canonical message: ``"purpose `<name>` is applied without its parameter
    /// `<parameter>`"``.
    ///
    /// Severity: Error.
    PurposeArgumentMissing,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decision D9).
    ///
    /// Emitted when a `purpose Name(args)` line gives an argument the purpose
    /// has no parameter for. A subject that is not there to be named is
    /// `StructureMemberNotFound`.
    ///
    /// Canonical message: ``"purpose `<name>` has no parameter `<parameter>`"``.
    ///
    /// Severity: Error.
    PurposeArgumentUnknown,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.7; design decision 9).
    ///
    /// Emitted when an end of a `connect` is not a place: a value held in a
    /// cell rather than a port of this instance or of one of its subs or
    /// elements.
    ///
    /// Canonical message: ``"a connect end must be a port of this instance or of
    /// one of its subs or elements; `<end>` is a value held in a cell, write it
    /// as a sub"``.
    ///
    /// Severity: Error.
    ConnectEndNotAPlace,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.7).
    ///
    /// Emitted when a guard's condition reads the very member it guards. A
    /// guard that reads some other guarded member compiles (decision D13
    /// item 5).
    ///
    /// Canonical message: ``"the guard of `<member>` reads `<member>`"``.
    ///
    /// Severity: Error.
    GuardReadsGuardedMember,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decision D13 item 13).
    ///
    /// Emitted for a single sub that has no guard of its own and none
    /// enclosing it, and whose definition reaches its declarer through sub
    /// edges: recursion with no guard never ends.
    ///
    /// Canonical message: ``"recursive sub `<sub>` has no termination
    /// condition: add a where clause (e.g., `where n > 0`)"``.
    ///
    /// Severity: Error.
    RecursiveSubWithoutGuard,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.7; rule E; decision D13
    /// item 6).
    ///
    /// Emitted when one name is declared, under different guards, as
    /// different kinds of member: a collection and a single sub, or a `let`
    /// and a sub. Two declarations of one kind present at once are a failure
    /// at run time, not this error.
    ///
    /// Canonical message: ``"`<name>` is declared as a <kind> and as a <kind>;
    /// declarations of one name must give the same kind of member"``.
    ///
    /// Severity: Error.
    OneNameDifferentMemberKinds,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.7; design decision 10).
    ///
    /// Emitted when a collection's count reads the collection's own elements,
    /// which exist only once the count is known.
    ///
    /// Canonical message: ``"the count of `<collection>` reads its own elements;
    /// write `let proto = <Structure>()` and read `proto.<member>`"``.
    ///
    /// Severity: Error.
    CollectionCountReadsOwnElements,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.7; design 6.3 and
    /// design decision 5).
    ///
    /// Emitted when an `auto` is written where it is not evaluated exactly
    /// once: in an arm of an `if` or a `match`, a lambda, a function body or a
    /// quantifier's body. An `auto` passed as a function-call argument is
    /// `AutoNotAtBindingSite`.
    ///
    /// Canonical message: ``"`auto` inside <place>; <fix>"``, e.g. ``"`auto`
    /// inside a function body; write `let u : Length = auto` outside it and
    /// pass `u` in"``.
    ///
    /// Severity: Error.
    AutoNotEvaluatedOnce,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.7; decision D13 item 21).
    ///
    /// Emitted for `let x : T = auto` written in a sub's braces, and for an
    /// `auto` as a constructor argument in a member written there. The `auto`
    /// is in the parent's text and the member would be the sub's, so it has
    /// no single owner.
    ///
    /// Canonical message: ``"`auto` in a `let` in the braces of `<sub>`; write
    /// `let <name> : <Type> = auto` in `<Parent>` and pass it"``.
    ///
    /// Severity: Error.
    AutoInSubBraces,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.7, the table of what a
    /// sub's braces may hold).
    ///
    /// Emitted for a `fn`, a `meta`, a `match` with declarations or a
    /// `sketch` written in a sub's braces. A `param`, `port` or `sub` there is
    /// `SpecializationForbiddenDecl`, which covers only those three.
    ///
    /// Canonical message: ``"a `<form>` cannot be written in the braces of
    /// `<sub>`"``.
    ///
    /// Severity: Error.
    MemberFormForbiddenInBraces,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decision D10(f)).
    ///
    /// Emitted when a `let` written in a sub's braces is read from anywhere
    /// but the other members written in those braces.
    ///
    /// Canonical message: ``"`<name>` is a `let` written in the braces of
    /// `<sub>` and can be read only there; write the `let` in `<Parent>`"``.
    ///
    /// Severity: Error.
    BracesLetReadFromOutside,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decision D10(f)).
    ///
    /// Emitted when a `let` written in a sub's braces repeats the name of a
    /// member of the sub's definition. The message names both declarations.
    ///
    /// Canonical message: ``"`<name>` is declared twice for `<sub>`, by
    /// `<Structure>` and in the braces of `<sub>`"``.
    ///
    /// Severity: Error.
    BracesLetRepeatsDefinitionMember,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.7; decision D13 item 14).
    ///
    /// Emitted when a `let` that is not `pub` is read from another
    /// definition's text: through a sub, through a value, from a sub's braces
    /// or from a purpose's body, which are all another definition's text.
    ///
    /// Canonical message: ``"`<reader>` reads `<name>`, a `let` of
    /// `<Structure>` that is not `pub`"``.
    ///
    /// Severity: Error.
    PrivateLetReadFromAnotherDefinition,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decision D13 item 2).
    ///
    /// Emitted when no count constraint (`xs.count == n`) gives a
    /// collection's count.
    ///
    /// Canonical message: ``"nothing gives the count of `<collection>`; write
    /// `constraint self.<collection>.count == <n>`"``.
    ///
    /// Severity: Error.
    CollectionCountHasNoSource,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, decision D13 item 2).
    ///
    /// Emitted when more than one count constraint (`xs.count == n`) present
    /// at once gives a collection's count.
    ///
    /// Canonical message: ``"the count of `<collection>` is given by more than
    /// one count constraint; keep one"``.
    ///
    /// Severity: Error.
    CollectionCountHasSeveralSources,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, design 6.3).
    ///
    /// Emitted for `let x = auto` with no declared type. The existing compile
    /// reports the same error with no code, in
    /// `crates/reify-compiler/src/member_cell_decls.rs::resolve_auto_let_cell_type`,
    /// and that site is not changed.
    ///
    /// Canonical message: ``"`let <name> = auto` needs a type, as in `let
    /// <name> : Length = auto`"``.
    ///
    /// Severity: Error.
    UntypedAutoLet,
    /// Origin: `crates/reify-compiler/src/expr.rs`, `compile_expr`'s
    /// geometry-query arm, through
    /// `crates/reify-compiler/src/geometry_query_hoist.rs::unhoisted_query_error`.
    ///
    /// Emitted, in the existing compile mode only, for a whole-handle geometry
    /// query (`volume`/`area`/`centroid`/`bounding_box`) whose argument is an
    /// inline geometry-constructing call the entity's hoist could not lift
    /// into a realized `let`. The hoist lifts only from the `let` values,
    /// `param` defaults and `constraint` predicates of a structure's body and
    /// of its guarded groups, and from its top-level constraint-def
    /// instantiations, outside binder scopes
    /// (`crates/reify-compiler/src/geometry_query_hoist.rs::hoist_scan_expr`).
    /// Every other position is refused: a binder-scoped position, a `forall`
    /// body, a purpose body, and any other expression of a structure's body,
    /// such as a `minimize`/`maximize` objective, a `sub` argument, a group
    /// guard or a member's `where` condition. Within the lifted slots too, an
    /// inline argument that reads a conditionally declared name, as
    /// `crates/reify-compiler/src/geometry_query_hoist.rs::conditionally_declared_names`
    /// defines one, is never lifted, because the lifted `let` is
    /// unconditional. Such a query could only ever evaluate Indeterminate. A
    /// query over a named geometry (a `let`, a subject path) is never refused.
    ///
    /// Canonical message: ``"the inline geometry argument of `<query>` is
    /// never realized in this position, so `<query>` can never be evaluated
    /// here …; declare the geometry as a `let` of the structure, outside any
    /// guarded group or `where` clause and reading only unconditionally
    /// declared names, and query that name"``.
    ///
    /// Severity: Error.
    InlineGeometryQueryNotHoisted,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.2).
    ///
    /// Emitted when a structure or occurrence definition repeats the name of
    /// an earlier one in the same module. The earlier definition is listed and
    /// the repeat is not.
    ///
    /// Canonical message: ``"`<Name>` is defined more than once in this
    /// module"``, with a label at the repeat ("defined again here") and one at
    /// the first definition ("first defined here").
    ///
    /// Severity: Error.
    DuplicateDefinition,
    /// Origin: the second output, `reify-eval-source`
    /// (docs/prds/instances-on-the-core.md, section 5.2).
    ///
    /// Emitted when a constraint's expression is typed neither `Bool` nor the
    /// poison `Error`. The constraint has no unit.
    ///
    /// Canonical message: ``"a constraint must be a `Bool`, but this
    /// expression is a `<type>`"``, labelled at the expression.
    ///
    /// Severity: Error.
    ConstraintExpressionNotBool,
}

/// A diagnostic message with location and optional labels.
///
/// # Construction
///
/// Use [`Diagnostic::error`], [`Diagnostic::warning`], or [`Diagnostic::info`] to
/// create a diagnostic, then chain [`Diagnostic::with_code`], [`Diagnostic::with_label`],
/// and/or [`Diagnostic::with_candidates`] as needed.
///
/// Direct struct-literal construction is not supported for external crates:
///
/// ```compile_fail,E0639
/// use reify_core::{Diagnostic, Severity};
/// let _ = Diagnostic {
///     severity: Severity::Error,
///     message: String::new(),
///     labels: vec![],
///     code: None,
///     candidates: vec![],
/// };
/// ```
///
/// **Note on the doctest above:** the `compile_fail,E0639` annotation documents the
/// expected error code but rustdoc does not validate it — the test only asserts that
/// the snippet fails to compile, not *why* it fails. The real enforcement comes from
/// `#[non_exhaustive]` itself: if the attribute is ever removed, this snippet would
/// compile successfully and the test would turn red, reliably signalling the regression.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    pub labels: Vec<DiagnosticLabel>,
    /// Typed kind of this diagnostic. `None` for legacy emissions that have
    /// not yet been migrated. Producers attach a code via [`Diagnostic::with_code`].
    pub code: Option<DiagnosticCode>,
    /// Machine-readable candidate set for "expected one of …" diagnostics.
    /// Empty for diagnostics that do not enumerate alternatives.
    /// Producers attach via [`Diagnostic::with_candidates`]; consumers
    /// (LSP quick-fixes, IDE error UIs) may read this without parsing the
    /// human-readable message.
    ///
    /// # Invariant: bare FQN entries only
    ///
    /// Each entry is a single bare FQN (e.g. `"foo::ORingSeal"`), NEVER a
    /// composite `name=value,name=value` tuple. Multi-valued or structured
    /// witness summaries (e.g. cross-product witnesses) belong in the
    /// human-readable [`Diagnostic::message`] field; producers that need
    /// to surface a multi-dimensional witness must collapse to the
    /// lex-first leaf's FQNs (or the flat FQN union) before calling
    /// [`Diagnostic::with_candidates`]. Downstream consumers in
    /// `crates/reify-lsp/src/convert.rs` flatten this list verbatim into
    /// the LSP `data` JSON `{"candidates": [...]}` — a quick-fix provider
    /// that splits entries on the FQN convention will silently mis-parse
    /// joined labels. See task 2860 for the contract origin.
    ///
    /// # Single-param vs. multi-param interpretation
    ///
    /// The *shape* of this list differs by emission context:
    ///
    /// - **Single-param "pick one" sites** (e.g. `AutoTypeParamPoolOverflow`,
    ///   `AutoTypeParamNoCandidate`) pack multiple alternative FQNs — a
    ///   consumer should offer each as an independent substitution choice.
    /// - **Multi-param "coherent assignment" sites** (e.g.
    ///   `AutoTypeParamAmbiguous` when ≥2 cross-product assignments exist)
    ///   pack the FQNs of a *single coherent assignment* — one FQN per
    ///   declared parameter in declared order. The entries must be applied
    ///   *together*, not as independent alternatives.
    ///
    /// Consumers that need to distinguish these two shapes must inspect the
    /// [`Diagnostic::code`] field (e.g. `AutoTypeParamAmbiguous` signals the
    /// multi-param case). Treating a multi-param "all-of-these-together" list
    /// as a "pick one" list will produce incoherent quick-fixes. Task 2663
    /// (search-failure diagnostic format) extended this contract to
    /// `AutoTypeParamNoCandidate`'s v0.2 cross-product `0 =>` arm — see that
    /// code's doc-comment for the multi-param prefix-illustration shape. The
    /// FQN-only invariant above is preserved across both multi-param sites;
    /// any future richer structured representation should layer on rather
    /// than violate it.
    pub candidates: Vec<String>,
}

impl Diagnostic {
    pub fn error(message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Error,
            message: message.into(),
            labels: Vec::new(),
            code: None,
            candidates: Vec::new(),
        }
    }

    pub fn warning(message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Warning,
            message: message.into(),
            labels: Vec::new(),
            code: None,
            candidates: Vec::new(),
        }
    }

    pub fn info(message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Info,
            message: message.into(),
            labels: Vec::new(),
            code: None,
            candidates: Vec::new(),
        }
    }

    pub fn with_label(mut self, label: DiagnosticLabel) -> Self {
        self.labels.push(label);
        self
    }

    /// Attach a typed [`DiagnosticCode`] to this diagnostic.
    ///
    /// Mirrors [`Diagnostic::with_label`]: builder-fluent, takes ownership,
    /// returns `Self`. Callers chain `.with_code(DiagnosticCode::X)` between
    /// `Diagnostic::error(...)` and `.with_label(...)`.
    pub fn with_code(mut self, code: DiagnosticCode) -> Self {
        self.code = Some(code);
        self
    }

    /// Attach a machine-readable candidate list to this diagnostic.
    ///
    /// Mirrors [`Diagnostic::with_code`]: builder-fluent, takes ownership,
    /// returns `Self`. Callers chain `.with_candidates(items)` to expose
    /// the "expected one of …" set as a structured field so downstream
    /// consumers (LSP quick-fixes, IDE error UIs) can read it without
    /// parsing the human-readable message.
    ///
    /// Accepts any `IntoIterator` whose items convert to `String`, so
    /// callers can pass `&[&str]`, an iterator of `&str`, or a
    /// pre-built `Vec<String>` without an intermediate allocation.
    pub fn with_candidates<I, S>(mut self, candidates: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.candidates = candidates.into_iter().map(Into::into).collect();
        self
    }
}

/// A label pointing to a specific location in source code.
#[derive(Debug, Clone)]
pub struct DiagnosticLabel {
    pub span: SourceSpan,
    pub message: String,
}

impl DiagnosticLabel {
    pub fn new(span: SourceSpan, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
        }
    }
}

/// A lightweight reference to a diagnostic (for constraint results etc.)
#[derive(Debug, Clone)]
pub struct DiagnosticRef {
    pub index: usize,
}

// ---------------------------------------------------------------------------
// Hex/wedge swept-mesh diagnostic mapping (task #2992)
// ---------------------------------------------------------------------------

/// Cause of a hex/wedge swept-mesh outcome — success or one of four fall-back
/// reasons — produced by the volume-mesh dispatcher and consumed by
/// [`hex_wedge_mesh_diagnostic`] to build a typed [`Diagnostic`].
///
/// Each variant maps to a distinct [`DiagnosticCode`] (PRD task #11 in
/// `docs/prds/v0_3/hex-wedge-meshing.md`).
///
/// # Dead-code note
///
/// This enum and [`hex_wedge_mesh_diagnostic`] are tested but not yet wired
/// into the dispatcher (`dispatch_volume_mesh` in `reify-eval/src/engine_build.rs`)
/// — that wiring is owned by #4746 (hex/wedge Phase A activation), mirroring
/// the accepted `#[allow(dead_code)]` status of `p2_substitution_diagnostic`
/// (task #2991).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HexWedgeMeshOutcome {
    /// Swept body successfully promoted to hex/wedge elements.
    ///
    /// `hex_count` and `wedge_count` are the element counts in the resulting
    /// mesh; both may be zero for degenerate cases (though this is unusual).
    Promoted {
        /// Number of hexahedral elements in the resulting mesh.
        hex_count: usize,
        /// Number of wedge (prism) elements in the resulting mesh.
        wedge_count: usize,
    },
    /// The swept body has post-sweep finishing operations that Phase A cannot
    /// promote; falls back to tetrahedral meshing.
    ///
    /// Phase B (PRD task #14, axial-finishing operations) will eventually
    /// handle this case.
    PhaseAFinishingOps,
    /// The body geometry is not a valid swept shape (e.g. non-planar profile or
    /// non-translational sweep axis); falls back to tetrahedral meshing.
    InvalidSweepGeometry,
    /// The 2-D profile mesher failed for this body; falls back to tetrahedral
    /// meshing.
    Mesh2dFailure,
    /// The `force_tet` debug flag suppressed hex/wedge promotion; tetrahedral
    /// meshing is used regardless of sweep eligibility.
    ///
    /// `force_tet` and `require_hex_wedge` are mutually exclusive by stdlib
    /// constraint, so this variant is upgrade-exempt under `require_hex_wedge`.
    ForceTet,
}

/// Map a hex/wedge mesh outcome to a typed [`Diagnostic`] with the appropriate
/// [`DiagnosticCode`] and [`Severity`].
///
/// # Severity policy (PRD task #11, `docs/prds/v0_3/hex-wedge-meshing.md`)
///
/// | Outcome               | Default severity | `require_hex_wedge=true` |
/// |-----------------------|-----------------|--------------------------|
/// | `Promoted`            | `Info`          | `Info` (never upgraded)  |
/// | `PhaseAFinishingOps`  | `Info`          | `Error`                  |
/// | `InvalidSweepGeometry`| `Info`          | `Error`                  |
/// | `Mesh2dFailure`       | `Info`          | `Error`                  |
/// | `ForceTet`            | `Info`          | `Info` (upgrade-exempt)  |
///
/// The [`DiagnosticCode`] is **preserved** across the `Info → Error` upgrade so
/// downstream tooling (e.g. the validation task #2993) can match the cause
/// independently of whether `require_hex_wedge` promoted it to an error.
///
/// # Wiring note
///
/// This function is `#[allow(dead_code)]` pending the live wiring of
/// `dispatch_volume_mesh`'s hex/wedge arm (#4746).  That arm will
/// construct a `HexWedgeMeshOutcome` from its internal state and call this fn
/// to obtain the diagnostic to push into `BuildResult.diagnostics`.
///
/// # Placement note
///
/// Unlike the sibling `p2_substitution_diagnostic` (in
/// `reify-eval/src/engine_build.rs` next to its dispatcher), this function and
/// `HexWedgeMeshOutcome` live here in `reify-core` because their inputs are
/// pure primitives (`usize`, `bool`, `&str`) with no `reify-eval`/`reify-solver`
/// dependency.  The future #4746 call site in `dispatch_volume_mesh`
/// should reach into `reify_core::diagnostics::{HexWedgeMeshOutcome,
/// hex_wedge_mesh_diagnostic}` rather than duplicating the mapping there.
#[allow(dead_code)]
pub fn hex_wedge_mesh_diagnostic(
    outcome: &HexWedgeMeshOutcome,
    require_hex_wedge: bool,
    body_label: &str,
) -> Diagnostic {
    // Invariant guard: force_tet=true and require_hex_wedge=true are mutually
    // exclusive by stdlib constraint.  A ForceTet outcome therefore must never
    // arrive with require_hex_wedge=true.  The guard fires only in debug builds,
    // so the production code path remains unchanged; it surfaces the violation
    // at the call site (#4746) rather than relying solely on the upstream
    // stdlib enforcement that is not yet wired.
    debug_assert!(
        !(require_hex_wedge && matches!(outcome, HexWedgeMeshOutcome::ForceTet)),
        "invariant violated: force_tet and require_hex_wedge are mutually exclusive; \
         a ForceTet outcome must never be paired with require_hex_wedge=true"
    );

    // Helper shared by the three genuine fall-back causes (PhaseAFinishingOps,
    // InvalidSweepGeometry, Mesh2dFailure).  Centralises the severity-upgrade
    // rule so that changing it in one place automatically applies to all three.
    // Promoted and ForceTet are upgrade-exempt and do NOT use this helper.
    fn fallback(msg: String, require: bool) -> Diagnostic {
        if require { Diagnostic::error(msg) } else { Diagnostic::info(msg) }
    }

    match outcome {
        HexWedgeMeshOutcome::Promoted { hex_count, wedge_count } => {
            // Success path — always Info regardless of require_hex_wedge.
            Diagnostic::info(format!(
                "Body {body_label} meshed as {hex_count} hex / {wedge_count} wedge"
            ))
            .with_code(DiagnosticCode::HexWedgePromoted)
        }
        HexWedgeMeshOutcome::PhaseAFinishingOps => {
            let msg = format!(
                "Body {body_label} has post-sweep finishing operations that Phase A \
                 cannot promote to hex/wedge; falling back to tetrahedral meshing. \
                 Phase B (PRD task #14, axial-finishing operations) will eventually \
                 handle this case."
            );
            fallback(msg, require_hex_wedge)
                .with_code(DiagnosticCode::HexWedgePhaseAFinishingOps)
        }
        HexWedgeMeshOutcome::InvalidSweepGeometry => {
            let msg = format!(
                "Body {body_label} is not a valid swept shape (invalid sweep geometry); \
                 falling back to tetrahedral meshing."
            );
            fallback(msg, require_hex_wedge)
                .with_code(DiagnosticCode::HexWedgeInvalidSweepGeometry)
        }
        HexWedgeMeshOutcome::Mesh2dFailure => {
            let msg = format!(
                "Body {body_label}: 2-D profile meshing failed; \
                 falling back to tetrahedral meshing."
            );
            fallback(msg, require_hex_wedge)
                .with_code(DiagnosticCode::HexWedge2dMeshFailure)
        }
        HexWedgeMeshOutcome::ForceTet => {
            // force_tet is upgrade-exempt; always Info regardless of require_hex_wedge.
            Diagnostic::info(format!(
                "Body {body_label}: hex/wedge promotion suppressed by force_tet debug flag; \
                 using tetrahedral meshing."
            ))
            .with_code(DiagnosticCode::HexWedgeForceTet)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Diagnostic, DiagnosticCode, SourceSpan};

    /// Task 4357 δ (step-3): the two additive diagnostic codes emitted by
    /// `engine_fixpoint::run_unified_pass` — `EvalCycle` (E_EVAL_CYCLE) and
    /// `EvalUnresolved` (E_EVAL_UNRESOLVED) — must exist, be distinct, and be
    /// attachable via `Diagnostic::error(..).with_code(..)` with the code
    /// reading back.
    ///
    /// RED until step-4 adds the variants.
    #[test]
    fn eval_cycle_and_unresolved_codes_exist_and_attach() {
        // Exist + distinct.
        assert_ne!(DiagnosticCode::EvalCycle, DiagnosticCode::EvalUnresolved);

        // Attachable via the builder; code reads back.
        let cyc = Diagnostic::error("cycle").with_code(DiagnosticCode::EvalCycle);
        assert_eq!(cyc.code, Some(DiagnosticCode::EvalCycle));
        let unr = Diagnostic::error("unresolved").with_code(DiagnosticCode::EvalUnresolved);
        assert_eq!(unr.code, Some(DiagnosticCode::EvalUnresolved));
    }

    /// Task 4357 δ (step-3): the additive codes serialize to their PascalCase
    /// wire identifiers under the `serde` feature (matching the enum's
    /// `rename_all = "PascalCase"`), so downstream tooling matches stable
    /// strings rather than message substrings.
    ///
    /// RED until step-4 adds the variants.
    #[cfg(feature = "serde")]
    #[test]
    fn eval_codes_serialize_to_pascalcase_wire_strings() {
        assert_eq!(
            serde_json::to_value(DiagnosticCode::EvalCycle).unwrap(),
            serde_json::Value::String("EvalCycle".to_owned())
        );
        assert_eq!(
            serde_json::to_value(DiagnosticCode::EvalUnresolved).unwrap(),
            serde_json::Value::String("EvalUnresolved".to_owned())
        );
    }

    /// Task 5415 (DIC α, prereq-1): the two additive codes emitted by the
    /// zero-auto static-verification arm of `solve_scopes` —
    /// `RelateStaticViolated` (E_RELATE_STATIC_VIOLATED, Error) and
    /// `RelateStaticUnverifiable` (W_RELATE_STATIC_UNVERIFIABLE, Warning) —
    /// must exist, be distinct from each other and from the sibling relate-family
    /// codes, and be attachable via the builder with the code reading back.
    ///
    /// The two must stay distinct because they carry opposite verdicts: one says
    /// "decided, and FALSE", the other "not decidable". Collapsing them would
    /// re-introduce the false green (INV-SF-3).
    #[test]
    fn relate_static_codes_exist_and_attach() {
        // Exist + distinct from each other.
        assert_ne!(
            DiagnosticCode::RelateStaticViolated,
            DiagnosticCode::RelateStaticUnverifiable
        );
        // Distinct from the sibling relate/assembly family they sit beside.
        assert_ne!(
            DiagnosticCode::RelateStaticViolated,
            DiagnosticCode::AssemblyGlobalFloat
        );
        assert_ne!(
            DiagnosticCode::RelateStaticUnverifiable,
            DiagnosticCode::RelateExpectsRelation
        );

        // Attachable via the builder; code reads back at the matching severity.
        let violated =
            Diagnostic::error("violated").with_code(DiagnosticCode::RelateStaticViolated);
        assert_eq!(violated.code, Some(DiagnosticCode::RelateStaticViolated));
        let unverifiable =
            Diagnostic::warning("unverifiable").with_code(DiagnosticCode::RelateStaticUnverifiable);
        assert_eq!(
            unverifiable.code,
            Some(DiagnosticCode::RelateStaticUnverifiable)
        );
    }

    /// Task 5415 (DIC α, prereq-1): the additive codes serialize to their
    /// PascalCase wire identifiers under the `serde` feature (matching the enum's
    /// `rename_all = "PascalCase"`), so downstream tooling — and this task's own
    /// e2e tests — match stable strings rather than message substrings.
    #[cfg(feature = "serde")]
    #[test]
    fn relate_static_codes_serialize_to_pascalcase_wire_strings() {
        assert_eq!(
            serde_json::to_value(DiagnosticCode::RelateStaticViolated).unwrap(),
            serde_json::Value::String("RelateStaticViolated".to_owned())
        );
        assert_eq!(
            serde_json::to_value(DiagnosticCode::RelateStaticUnverifiable).unwrap(),
            serde_json::Value::String("RelateStaticUnverifiable".to_owned())
        );
    }

    #[test]
    fn prelude_sentinel_is_prelude() {
        assert!(
            SourceSpan::prelude().is_prelude(),
            "SourceSpan::prelude() must satisfy is_prelude()"
        );
    }

    #[test]
    fn empty_zero_is_not_prelude() {
        assert!(
            !SourceSpan::empty(0).is_prelude(),
            "SourceSpan::empty(0) must NOT satisfy is_prelude()"
        );
    }

    #[test]
    fn regular_span_is_not_prelude() {
        assert!(
            !SourceSpan::new(0, 5).is_prelude(),
            "SourceSpan::new(0, 5) must NOT satisfy is_prelude()"
        );
    }

    #[test]
    fn prelude_distinct_from_empty_zero() {
        assert_ne!(
            SourceSpan::prelude(),
            SourceSpan::empty(0),
            "SourceSpan::prelude() must be distinct from SourceSpan::empty(0)"
        );
    }

    /// `Diagnostic::error` defaults `code` to `None` — opt-in via `with_code` only.
    #[test]
    fn diagnostic_default_code_is_none() {
        let d = Diagnostic::error("x");
        assert_eq!(d.code, None);
    }

    /// `with_code` attaches the supplied `DiagnosticCode` and is fluent (returns `Self`).
    #[test]
    fn diagnostic_with_code_attaches_code() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::TraitNotImplemented);
        assert_eq!(d.code, Some(DiagnosticCode::TraitNotImplemented));
    }

    /// `Diagnostic::error` defaults `candidates` to empty — opt-in via `with_candidates` only.
    #[test]
    fn diagnostic_default_candidates_is_empty() {
        let d = Diagnostic::error("x");
        assert_eq!(d.candidates, Vec::<String>::new());
    }

    /// `with_candidates` attaches the supplied candidate list and is fluent (returns `Self`).
    /// Verify that it chains with other builder methods.
    #[test]
    fn diagnostic_with_candidates_attaches_candidates() {
        let d = Diagnostic::error("x").with_candidates(vec!["A".to_string(), "B".to_string()]);
        assert_eq!(d.candidates, vec!["A".to_string(), "B".to_string()]);
        // Fluency check: with_candidates composes with with_code and with_label
        use super::DiagnosticLabel;
        use super::SourceSpan;
        let d2 = Diagnostic::error("y")
            .with_code(DiagnosticCode::TraitNotImplemented)
            .with_candidates(vec!["X".to_string()])
            .with_label(DiagnosticLabel::new(SourceSpan::prelude(), "lbl"));
        assert_eq!(d2.candidates, vec!["X".to_string()]);
        assert_eq!(d2.code, Some(DiagnosticCode::TraitNotImplemented));
        assert_eq!(d2.labels.len(), 1);
    }

    /// `DiagnosticCode` is `Copy + Clone + PartialEq + Eq + Hash + Debug`.
    /// (Compile-tested by exercising each of those bounds in the body.)
    #[test]
    fn diagnostic_code_derives() {
        use std::collections::HashSet;
        let a = DiagnosticCode::TraitNotImplemented;
        let b: DiagnosticCode = a; // Copy
        let c = a; // Copy again — `a` still usable below
        assert_eq!(a, b); // PartialEq
        assert_eq!(a, c); // PartialEq
        let _: DiagnosticCode = Clone::clone(&a); // Clone (explicit to bypass clippy::clone_on_copy)
        let mut set: HashSet<DiagnosticCode> = HashSet::new();
        assert!(set.insert(a)); // Hash + Eq
        assert!(!set.insert(b)); // dedup on Eq
        let _ = format!("{:?}", a); // Debug
    }

    /// Under `feature = "serde"`, `DiagnosticCode` serializes to its PascalCase variant name.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::TraitNotImplemented).unwrap();
        assert_eq!(s, "\"TraitNotImplemented\"");
    }

    /// `DiagnosticCode::DeepDotChain` is a real variant: it constructs, supports
    /// equality (mirrors `diagnostic_code_derives`), and Debug-prints as `"DeepDotChain"`.
    /// Pairs with the lint pass in
    /// `crates/reify-compiler/src/compile_builder/dot_chain_lint.rs`.
    #[test]
    fn diagnostic_code_deep_dot_chain_variant() {
        let a = DiagnosticCode::DeepDotChain;
        let b = a; // Copy
        assert_eq!(a, b); // PartialEq + Eq
        assert_eq!(format!("{:?}", a), "DeepDotChain");
    }

    // --- DimensionMismatch tests (step-3) ---
    // Note: Copy/Clone/PartialEq/Eq/Hash/Debug derives for DimensionMismatch are
    // already covered by the variant-agnostic `diagnostic_code_derives` test above.
    // Only the serde wire-format test is kept here because it is genuinely
    // variant-specific (PascalCase serialization of the exact string "DimensionMismatch").

    /// Under `feature = "serde"`, `DiagnosticCode::DimensionMismatch` serializes as
    /// `"DimensionMismatch"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_dimension_mismatch_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::DimensionMismatch).unwrap();
        assert_eq!(s, "\"DimensionMismatch\"");
    }

    // --- DimensionedArgRejected tests (units-length β, task 5743 step-1) ---
    //
    // This is the shared RUNTIME code for "a builtin argument that must carry a
    // physical dimension was given a bare / wrongly-dimensioned value", emitted
    // from the `crates/reify-ir/src/arg_acceptance.rs`-backed chokepoints in
    // `crates/reify-eval/src/geometry_ops.rs` and in reify-stdlib's `diagnose`
    // classifiers.
    //
    // As with `DimensionMismatch` above, Copy/Clone/PartialEq/Eq/Hash/Debug are
    // already covered by the variant-agnostic `diagnostic_code_derives` test, so
    // only the serde wire-format test is kept here — it is the one genuinely
    // variant-specific, genuinely falsifiable claim (the exact PascalCase string
    // the GUI reads).
    //
    // A reviewer amendment removed two tests that could not fail for any edit
    // that still compiles: a `Copy`/`PartialEq` round-trip on this variant, and
    // pairwise `assert_ne!`s against `DimensionMismatch` / `ArgTypeMismatch`
    // (discriminant inequality between distinct unit variants is guaranteed by
    // the `PartialEq` derive). The RULING those `assert_ne!`s were standing in
    // for is PRD Open Question 1, decided in task 5743 — the runtime
    // dimensioned-arg rejection gets its OWN code rather than reusing either
    // candidate, because `DimensionMismatch` is Add/Sub-operator-specific and
    // `ArgTypeMismatch` is the COMPILE-layer twin for the very same positions
    // (PRD leaf η), and sharing one code across both layers would make "which
    // layer rejected this?" unanswerable from the code alone (PRD decision D2).
    // That ruling lives in the variant's own doc comment and in
    // `docs/prds/v0_6/units-length-gate-completion.md`; it is a naming decision,
    // not a runtime behaviour a test can pin.

    // --- FeaLoadKindUnsupported tests (dimension-checked-readers α, task 5791) ---
    //
    // The ONE variant this task mints. Per BINDING ruling A7 (Leo, 2026-08-30,
    // esc-5791-3) `ArgDimensionMismatch` is NOT minted — the dimension
    // rejection reason reuses the shipped `DimensionedArgRejected` — so there
    // is deliberately no test for it here.
    //
    // No exhaustiveness test is written over `DiagnosticCode`. MEASURED: the
    // enum is `#[non_exhaustive]`, there is no `impl DiagnosticCode` anywhere
    // in the workspace, no `as_str`/`Display`/`FromStr`, no exhaustiveness
    // test, no docs registry and no mirrored GUI enum
    // (`crates/reify-lsp/src/convert.rs:435-459` is a deliberate 4-variant
    // representative spread, not a census). A variant addition therefore has
    // exactly zero other update obligations.

    /// Under `feature = "serde"`, `DiagnosticCode::FeaLoadKindUnsupported`
    /// serializes as `"FeaLoadKindUnsupported"` (PascalCase, from
    /// `rename_all = "PascalCase"`), and deserializes back to the same variant.
    /// This is the wire form downstream tooling reads as an opaque string, so
    /// it is a compatibility surface.
    ///
    /// RED until step-12 adds the variant.
    #[cfg(feature = "serde")]
    #[test]
    fn fea_load_kind_unsupported_serializes_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::FeaLoadKindUnsupported).unwrap();
        assert_eq!(s, "\"FeaLoadKindUnsupported\"");

        let back: DiagnosticCode = serde_json::from_str(&s).unwrap();
        assert_eq!(back, DiagnosticCode::FeaLoadKindUnsupported);
    }

    /// The variant attaches through the ordinary builder and reads back, at
    /// `Severity::Error` — PRD §6 decision 6: the stdlib-declared but
    /// solver-unreachable FEA load kinds get an explicit named REJECTION rather
    /// than the silent no-op INV-SF-3 forbids.
    ///
    /// RED until step-12 adds the variant.
    #[test]
    fn fea_load_kind_unsupported_attaches_to_a_diagnostic() {
        use super::Severity;

        let d = Diagnostic::error("unsupported FEA load kind 'TractionLoad'")
            .with_code(DiagnosticCode::FeaLoadKindUnsupported);
        assert_eq!(d.code, Some(DiagnosticCode::FeaLoadKindUnsupported));
        assert_eq!(d.severity, Severity::Error);
    }

    // --- ComputeInputMalformed tests (trampoline-decode α, task 8674) ---

    /// Under `feature = "serde"`, `DiagnosticCode::ComputeInputMalformed`
    /// serializes as `"ComputeInputMalformed"` and deserializes back to the
    /// same variant: the wire form downstream tooling reads.
    #[cfg(feature = "serde")]
    #[test]
    fn compute_input_malformed_serializes_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::ComputeInputMalformed).unwrap();
        assert_eq!(s, "\"ComputeInputMalformed\"");

        let back: DiagnosticCode = serde_json::from_str(&s).unwrap();
        assert_eq!(back, DiagnosticCode::ComputeInputMalformed);
    }

    #[test]
    fn compute_input_malformed_attaches_to_an_error_diagnostic() {
        use super::Severity;

        let d = Diagnostic::error(
            "solve_elastic_static_trampoline: ElasticMaterial.poisson_ratio: missing field",
        )
        .with_code(DiagnosticCode::ComputeInputMalformed);
        assert_eq!(d.code, Some(DiagnosticCode::ComputeInputMalformed));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::DimensionedArgRejected`
    /// serializes as `"DimensionedArgRejected"` (PascalCase, from
    /// `rename_all = "PascalCase"`). This is the wire form the GUI reads as an
    /// opaque string (`gui/src/types.ts`), so it is a compatibility surface.
    ///
    /// RED until step-2 adds the variant.
    #[cfg(feature = "serde")]
    #[test]
    fn dimensioned_arg_rejected_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::DimensionedArgRejected).unwrap();
        assert_eq!(s, "\"DimensionedArgRejected\"");
    }

    // --- DegenerateDirection tests (direction-typing α) ---

    #[cfg(feature = "serde")]
    #[test]
    fn degenerate_direction_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::DegenerateDirection).unwrap();
        assert_eq!(s, "\"DegenerateDirection\"");
    }

    // --- GeometryUnbounded tests (geometry-traits task 2312) ---
    // Pairs with the conformance-walker producer in
    // `crates/reify-compiler/src/conformance/mod.rs` for the call-site
    // Bounded check at trait-typed parameters of `Type::Geometry` arguments.

    /// `DiagnosticCode::GeometryUnbounded` round-trips through
    /// `Diagnostic::error(...).with_code(...)` (mirrors the variant-agnostic
    /// `diagnostic_code_derives` shape but targeted at the new variant so a
    /// future enum reorganisation that drops it is caught here).
    #[test]
    fn diagnostic_code_geometry_unbounded_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::GeometryUnbounded);
        assert_eq!(d.code, Some(DiagnosticCode::GeometryUnbounded));
        assert_eq!(
            format!("{:?}", DiagnosticCode::GeometryUnbounded),
            "GeometryUnbounded"
        );
    }

    /// Under `feature = "serde"`, `DiagnosticCode::GeometryUnbounded` serializes as
    /// `"GeometryUnbounded"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_geometry_unbounded_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::GeometryUnbounded).unwrap();
        assert_eq!(s, "\"GeometryUnbounded\"");
    }

    // --- GenerateNegativeCount tests (task 3994, structural-query ζ) ---
    // Pairs with the eval-time producer `push_eval_error(.., GenerateNegativeCount)`
    // in `crates/reify-expr/src/lib.rs` (`eval_generate_dispatch`, the `n < 0`
    // branch): `generate(n, |i| …)` with a negative count.

    /// `DiagnosticCode::GenerateNegativeCount` round-trips through
    /// `Diagnostic::error(...).with_code(...)` (mirrors the GeometryUnbounded shape
    /// so a future enum reorganisation that drops it is caught here).
    #[test]
    fn diagnostic_code_generate_negative_count_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::GenerateNegativeCount);
        assert_eq!(d.code, Some(DiagnosticCode::GenerateNegativeCount));
        assert_eq!(
            format!("{:?}", DiagnosticCode::GenerateNegativeCount),
            "GenerateNegativeCount"
        );
    }

    /// Under `feature = "serde"`, `DiagnosticCode::GenerateNegativeCount` serializes
    /// as `"GenerateNegativeCount"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_generate_negative_count_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::GenerateNegativeCount).unwrap();
        assert_eq!(s, "\"GenerateNegativeCount\"");
    }

    // --- GeometryProfileRequired tests (geometry-primitive-constructors task α) ---
    // Pairs with the `emit_geometry_profile_required` producer in
    // `crates/reify-compiler/src/conformance/mod.rs`, called by the profile-consumer
    // arms in `crates/reify-compiler/src/geometry.rs` (extrude/revolve/loft/sweep/pipe…).

    /// `DiagnosticCode::GeometryProfileRequired` round-trips through
    /// `Diagnostic::error(...).with_code(...)` (mirrors the GeometryUnbounded
    /// shape so a future enum reorganisation that drops it is caught here).
    #[test]
    fn diagnostic_code_geometry_profile_required_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::GeometryProfileRequired);
        assert_eq!(d.code, Some(DiagnosticCode::GeometryProfileRequired));
        assert_eq!(
            format!("{:?}", DiagnosticCode::GeometryProfileRequired),
            "GeometryProfileRequired"
        );
    }

    /// Under `feature = "serde"`, `DiagnosticCode::GeometryProfileRequired` serializes
    /// as `"GeometryProfileRequired"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_geometry_profile_required_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::GeometryProfileRequired).unwrap();
        assert_eq!(s, "\"GeometryProfileRequired\"");
    }

    // --- EmptyEdgeSelection tests (geom-modify curated-fillet task 3205) ---
    // Pairs with the anti-zero-edges guard in the eval ModifyKind::Fillet 3-arg
    // arm: a present (3-arg) edge selector that resolves to an empty vector emits
    // a blocking diagnostic with this code instead of silently filleting all edges.

    /// `DiagnosticCode::EmptyEdgeSelection` round-trips through
    /// `Diagnostic::error(...).with_code(...)` (mirrors the GeometryUnbounded
    /// shape so a future enum reorganisation that drops it is caught here).
    #[test]
    fn diagnostic_code_empty_edge_selection_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::EmptyEdgeSelection);
        assert_eq!(d.code, Some(DiagnosticCode::EmptyEdgeSelection));
    }

    // --- Shadowing tests (task 2310 — spec §8.5) ---
    // Pairs with the lint pass in
    // `crates/reify-compiler/src/compile_builder/shadow_lint.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::Shadowing` round-trips through
    /// `Diagnostic::warning(...).with_code(...)` and Debug-prints as `"Shadowing"`.
    /// Shape mirrors `diagnostic_code_geometry_unbounded_with_code_round_trips`
    /// (which targets a different variant); a future enum reorganisation that
    /// drops `Shadowing` is caught here.
    #[test]
    fn diagnostic_code_shadowing_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::Shadowing);
        assert_eq!(d.code, Some(DiagnosticCode::Shadowing));
        assert_eq!(format!("{:?}", DiagnosticCode::Shadowing), "Shadowing");
    }

    /// Under `feature = "serde"`, `DiagnosticCode::Shadowing` serializes as
    /// `"Shadowing"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_shadowing_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::Shadowing).unwrap();
        assert_eq!(s, "\"Shadowing\"");
    }

    // --- TraitUserAsserted tests (task 2321 — W_TRAIT_USER_ASSERTED) ---
    // Pairs with the per-bound lint in `crates/reify-compiler/src/entity.rs`
    // (trait_bound iteration). Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug
    // derives are already covered by `diagnostic_code_derives` above; only the
    // variant-specific round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::TraitUserAsserted` round-trips through
    /// `Diagnostic::warning(...).with_code(...)`.  Shape mirrors
    /// `diagnostic_code_shadowing_with_code_round_trips`; a future enum
    /// reorganisation that drops `TraitUserAsserted` is caught here.
    /// (The `Debug` rendering assertion is omitted — it would only pin the
    /// identifier spelling, which any rename touches on both sides simultaneously.
    /// The serde wire-format test below provides the real external-contract pin.)
    #[test]
    fn diagnostic_code_trait_user_asserted_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::TraitUserAsserted);
        assert_eq!(d.code, Some(DiagnosticCode::TraitUserAsserted));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::TraitUserAsserted` serializes as
    /// `"TraitUserAsserted"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_trait_user_asserted_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::TraitUserAsserted).unwrap();
        assert_eq!(s, "\"TraitUserAsserted\"");
    }

    // --- TopologyTagStale tests (task 2332 — W_TOPOLOGY_TAG_STALE) ---
    // Pairs with the `LeafQuery::Named` arm in
    // `crates/reify-eval/src/topology_selectors.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::TopologyTagStale` round-trips through
    /// `Diagnostic::warning(...).with_code(...)`.
    /// Shape mirrors `diagnostic_code_trait_user_asserted_with_code_round_trips`; a future
    /// enum reorganisation that drops `TopologyTagStale` is caught here.
    /// (The `Debug` rendering assertion is omitted — it would only pin the
    /// identifier spelling, which any rename touches on both sides simultaneously.
    /// The serde wire-format test below provides the real external-contract pin.)
    #[test]
    fn diagnostic_code_topology_tag_stale_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::TopologyTagStale);
        assert_eq!(d.code, Some(DiagnosticCode::TopologyTagStale));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::TopologyTagStale` serializes as
    /// `"TopologyTagStale"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_topology_tag_stale_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::TopologyTagStale).unwrap();
        assert_eq!(s, "\"TopologyTagStale\"");
    }

    // --- SpecializationForbiddenDecl tests (task 2369 — E_SPECIALIZATION_FORBIDDEN_DECL) ---
    // Pairs with the rejection rule in
    // `crates/reify-compiler/src/compile_builder/specialization_scope_check.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::SpecializationForbiddenDecl` round-trips through
    /// `Diagnostic::error(...).with_code(...)` and reports
    /// `Some(DiagnosticCode::SpecializationForbiddenDecl)`.
    /// Shape mirrors `diagnostic_code_topology_tag_stale_with_code_round_trips`;
    /// a future enum reorganisation that drops `SpecializationForbiddenDecl` is
    /// caught here.
    #[test]
    fn diagnostic_code_specialization_forbidden_decl_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::SpecializationForbiddenDecl);
        assert_eq!(d.code, Some(DiagnosticCode::SpecializationForbiddenDecl));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::SpecializationForbiddenDecl` serializes as
    /// `"SpecializationForbiddenDecl"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_specialization_forbidden_decl_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::SpecializationForbiddenDecl).unwrap();
        assert_eq!(s, "\"SpecializationForbiddenDecl\"");
    }

    // --- PurposeLetUnsupported tests (task 2537 — E_PURPOSE_LET_UNSUPPORTED) ---
    // Pairs with the unsupported-feature error in
    // `crates/reify-compiler/src/traits.rs::compile_purpose` (Let arm).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::PurposeLetUnsupported` round-trips through
    /// `Diagnostic::error(...).with_code(...)` and reports
    /// `Some(DiagnosticCode::PurposeLetUnsupported)`.
    /// Shape mirrors `diagnostic_code_specialization_forbidden_decl_with_code_round_trips`;
    /// a future enum reorganisation that drops `PurposeLetUnsupported` is caught here.
    /// (The `Debug` rendering assertion is omitted — it would only pin the identifier
    /// spelling, which any rename touches on both sides simultaneously. The serde
    /// wire-format test below provides the real external-contract pin.)
    #[test]
    fn diagnostic_code_purpose_let_unsupported_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::PurposeLetUnsupported);
        assert_eq!(d.code, Some(DiagnosticCode::PurposeLetUnsupported));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::PurposeLetUnsupported` serializes as
    /// `"PurposeLetUnsupported"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_purpose_let_unsupported_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::PurposeLetUnsupported).unwrap();
        assert_eq!(s, "\"PurposeLetUnsupported\"");
    }

    // --- FieldOutOfBounds tests (task 2341 — W_FIELD_OUT_OF_BOUNDS) ---
    // Pairs with the runtime out-of-bounds detector in
    // `crates/reify-expr/src/sampled.rs::sample_at_point`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and severity tests are added here.

    /// `DiagnosticCode::FieldOutOfBounds` round-trips through
    /// `Diagnostic::warning(...).with_code(...)` carrying both the expected
    /// `Severity::Warning` and `Some(DiagnosticCode::FieldOutOfBounds)`.
    /// Pins existence of the new variant for v0.2 sampled-field OOB detection.
    #[test]
    fn field_out_of_bounds_diagnostic_code_is_constructible() {
        use super::Severity;
        let d = Diagnostic::warning("oob").with_code(DiagnosticCode::FieldOutOfBounds);
        assert_eq!(d.severity, Severity::Warning);
        assert_eq!(d.code, Some(DiagnosticCode::FieldOutOfBounds));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::FieldOutOfBounds` serializes as
    /// `"FieldOutOfBounds"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_field_out_of_bounds_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::FieldOutOfBounds).unwrap();
        assert_eq!(s, "\"FieldOutOfBounds\"");
    }

    // --- FieldSampledInvalidConfig tests (task 2341 — W_FIELD_SAMPLED_INVALID_CONFIG) ---
    // Pairs with the runtime parse-failure / invariant-violation handler in
    // `crates/reify-eval/src/engine_eval.rs::build_sampled_field`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and severity tests are added here.

    /// `DiagnosticCode::FieldSampledInvalidConfig` round-trips through
    /// `Diagnostic::warning(...).with_code(...)` carrying both the expected
    /// `Severity::Warning` and `Some(DiagnosticCode::FieldSampledInvalidConfig)`.
    /// Pins existence of the new variant for v0.2 sampled-field parse-failure
    /// and runtime-invariant-violation diagnostics.
    #[test]
    fn field_sampled_invalid_config_diagnostic_code_is_constructible() {
        use super::Severity;
        let d = Diagnostic::warning("invalid").with_code(DiagnosticCode::FieldSampledInvalidConfig);
        assert_eq!(d.severity, Severity::Warning);
        assert_eq!(d.code, Some(DiagnosticCode::FieldSampledInvalidConfig));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::FieldSampledInvalidConfig`
    /// serializes as `"FieldSampledInvalidConfig"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_field_sampled_invalid_config_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::FieldSampledInvalidConfig).unwrap();
        assert_eq!(s, "\"FieldSampledInvalidConfig\"");
    }

    // --- FieldSamplesNotGrid tests (task 4221 — E_FIELD_SAMPLES_NOT_GRID) ---
    // Pairs with `eval_from_samples` in `crates/reify-expr/src/lib.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and severity tests are added here.

    /// `DiagnosticCode::FieldSamplesNotGrid` round-trips through
    /// `Diagnostic::error(...).with_code(...)` carrying both the expected
    /// `Severity::Error` and `Some(DiagnosticCode::FieldSamplesNotGrid)`.
    /// Pins the error-severity contract for E_FIELD_SAMPLES_NOT_GRID.
    #[test]
    fn field_samples_not_grid_diagnostic_code_is_constructible() {
        use super::Severity;
        let d = Diagnostic::error("not a 1-D regular grid").with_code(DiagnosticCode::FieldSamplesNotGrid);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, Some(DiagnosticCode::FieldSamplesNotGrid));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::FieldSamplesNotGrid`
    /// serializes as `"FieldSamplesNotGrid"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_field_samples_not_grid_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::FieldSamplesNotGrid).unwrap();
        assert_eq!(s, "\"FieldSamplesNotGrid\"");
    }

    // --- InterpMethodUnsupported tests (task 4221 — E_INTERP_METHOD_UNSUPPORTED) ---
    // Pairs with `eval_from_samples` in `crates/reify-expr/src/lib.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and severity tests are added here.

    /// `DiagnosticCode::InterpMethodUnsupported` round-trips through
    /// `Diagnostic::error(...).with_code(...)` carrying both the expected
    /// `Severity::Error` and `Some(DiagnosticCode::InterpMethodUnsupported)`.
    /// Pins the error-severity contract for E_INTERP_METHOD_UNSUPPORTED.
    #[test]
    fn interp_method_unsupported_diagnostic_code_is_constructible() {
        use super::Severity;
        let d = Diagnostic::error("interpolation method 'RBF' is not supported by from_samples")
            .with_code(DiagnosticCode::InterpMethodUnsupported);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, Some(DiagnosticCode::InterpMethodUnsupported));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::InterpMethodUnsupported`
    /// serializes as `"InterpMethodUnsupported"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_interp_method_unsupported_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::InterpMethodUnsupported).unwrap();
        assert_eq!(s, "\"InterpMethodUnsupported\"");
    }

    // --- RelateExpectsRelation tests (task 4384 δ — E_RELATE_EXPECTS_RELATION) ---
    // Pairs with the `MemberDecl::Relate` arm + `SubDecl.relate_relations` check
    // in `crates/reify-compiler/src/entity.rs`. Variant-agnostic
    // Copy/Clone/PartialEq/Eq/Hash/Debug derives are already covered by
    // `diagnostic_code_derives` above; only the variant-specific round-trip and
    // severity tests are added here.

    /// `DiagnosticCode::RelateExpectsRelation` round-trips through
    /// `Diagnostic::error(...).with_code(...)` carrying both the expected
    /// `Severity::Error` and `Some(DiagnosticCode::RelateExpectsRelation)`.
    /// Pins the error-severity contract for E_RELATE_EXPECTS_RELATION.
    #[test]
    fn relate_expects_relation_diagnostic_code_is_constructible() {
        use super::Severity;
        let d = Diagnostic::error("relate member has type Bool, expected Relation")
            .with_code(DiagnosticCode::RelateExpectsRelation);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, Some(DiagnosticCode::RelateExpectsRelation));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::RelateExpectsRelation`
    /// serializes as `"RelateExpectsRelation"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_relate_expects_relation_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::RelateExpectsRelation).unwrap();
        assert_eq!(s, "\"RelateExpectsRelation\"");
    }

    // --- TangentOperandsUnsupported tests (task 5540 — E_TANGENT_OPERANDS_UNSUPPORTED) ---
    // Pairs with the `tangent` arm of `check_relation_arg_types` in
    // `crates/reify-compiler/src/relation_signatures.rs`. Variant-agnostic
    // Copy/Clone/PartialEq/Eq/Hash/Debug derives are already covered by
    // `diagnostic_code_derives` above; only the variant-specific round-trip and
    // severity tests are added here.

    /// `DiagnosticCode::TangentOperandsUnsupported` round-trips through
    /// `Diagnostic::error(...).with_code(...)` carrying both the expected
    /// `Severity::Error` and `Some(DiagnosticCode::TangentOperandsUnsupported)`.
    /// Pins the error-severity contract for E_TANGENT_OPERANDS_UNSUPPORTED.
    #[test]
    fn tangent_operands_unsupported_diagnostic_code_is_constructible() {
        use super::Severity;
        let d = Diagnostic::error("tangent: no tangency between `Plane` and `Plane`")
            .with_code(DiagnosticCode::TangentOperandsUnsupported);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, Some(DiagnosticCode::TangentOperandsUnsupported));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::TangentOperandsUnsupported`
    /// serializes as `"TangentOperandsUnsupported"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_tangent_operands_unsupported_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::TangentOperandsUnsupported).unwrap();
        assert_eq!(s, "\"TangentOperandsUnsupported\"");
    }

    // --- AssemblyGlobalFloat tests (task 4387 η — E_ASSEMBLY_GLOBAL_FLOAT) ---
    // Pairs with the pre-solve trace-to-ground connectivity check in
    // `crates/reify-eval/src/relate_solve.rs::solve_relate_scope`. Variant-agnostic
    // Copy/Clone/PartialEq/Eq/Hash/Debug derives are already covered by
    // `diagnostic_code_derives` above; only the variant-specific round-trip and
    // severity tests are added here.

    /// `DiagnosticCode::AssemblyGlobalFloat` round-trips through
    /// `Diagnostic::error(...).with_code(...)` carrying both the expected
    /// `Severity::Error` and `Some(DiagnosticCode::AssemblyGlobalFloat)`.
    /// Pins the error-severity contract for E_ASSEMBLY_GLOBAL_FLOAT.
    #[test]
    fn assembly_global_float_diagnostic_code_is_constructible() {
        use super::Severity;
        let d = Diagnostic::error("6 DOF — the assembly floats in `self`: ground a part")
            .with_code(DiagnosticCode::AssemblyGlobalFloat);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, Some(DiagnosticCode::AssemblyGlobalFloat));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::AssemblyGlobalFloat`
    /// serializes as `"AssemblyGlobalFloat"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_assembly_global_float_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::AssemblyGlobalFloat).unwrap();
        assert_eq!(s, "\"AssemblyGlobalFloat\"");
    }

    // --- JointDofMismatch tests (task 4396 β — E_JOINT_DOF_MISMATCH) ---
    // Pairs with the definition-time DOF self-check in
    // `crates/reify-compiler/src/joint_self_check.rs` (geometric-joints β).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::JointDofMismatch` round-trips through
    /// `Diagnostic::error(...).with_code(...)` carrying both the expected
    /// `Severity::Error` and `Some(DiagnosticCode::JointDofMismatch)`.
    /// Pins the error-severity contract for E_JOINT_DOF_MISMATCH.
    #[test]
    fn joint_dof_mismatch_diagnostic_code_is_constructible() {
        use super::Severity;
        let d = Diagnostic::error(
            "declared 1 rotational free DOF, but the relation leaves 1 rot + 1 trans; \
             add a constraint or declare travel: Length",
        )
        .with_code(DiagnosticCode::JointDofMismatch);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, Some(DiagnosticCode::JointDofMismatch));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::JointDofMismatch`
    /// serializes as `"JointDofMismatch"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_joint_dof_mismatch_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::JointDofMismatch).unwrap();
        assert_eq!(s, "\"JointDofMismatch\"");
    }

    // --- TopologyAttributeAmbiguousAfterSplit tests (task 2721 — W_TOPOLOGY_ATTRIBUTE_AMBIGUOUS_AFTER_SPLIT) ---
    // Pairs with `emit_split_children_diagnostic` in
    // `crates/reify-eval/src/topology_attribute_resolver.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip, severity, and serde wire-format tests are added here.

    /// `DiagnosticCode::TopologyAttributeAmbiguousAfterSplit` round-trips through
    /// `Diagnostic::warning(...).with_code(...)` carrying both the expected
    /// `Severity::Warning` and `Some(DiagnosticCode::TopologyAttributeAmbiguousAfterSplit)`.
    /// Pins the warning-severity contract and variant existence for the typed
    /// disambiguation of the post-split-cluster outcome (`AttributeResolution::AmbiguousAfterSplit`).
    #[test]
    fn diagnostic_code_topology_attribute_ambiguous_after_split_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::warning("x")
            .with_code(DiagnosticCode::TopologyAttributeAmbiguousAfterSplit);
        assert_eq!(d.severity, Severity::Warning);
        assert_eq!(
            d.code,
            Some(DiagnosticCode::TopologyAttributeAmbiguousAfterSplit)
        );
    }

    /// Under `feature = "serde"`, `DiagnosticCode::TopologyAttributeAmbiguousAfterSplit`
    /// serializes as `"TopologyAttributeAmbiguousAfterSplit"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_topology_attribute_ambiguous_after_split_serde_pascal_case() {
        let s =
            serde_json::to_string(&DiagnosticCode::TopologyAttributeAmbiguousAfterSplit).unwrap();
        assert_eq!(s, "\"TopologyAttributeAmbiguousAfterSplit\"");
    }

    // --- AmbiguousAssocType tests (task 3974 — E_AMBIGUOUS_ASSOC_TYPE) ---
    // Pairs with `resolve_qualified_assoc_type` in
    // `crates/reify-compiler/src/type_resolution.rs` (qualified-assoc resolver).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip, severity, and serde wire-format tests are added here.

    /// `DiagnosticCode::AmbiguousAssocType` round-trips through
    /// `Diagnostic::error(...).with_code(...)` carrying both the expected
    /// `Severity::Error` and `Some(DiagnosticCode::AmbiguousAssocType)`.
    /// Pins the error-severity contract and variant existence for a bare
    /// qualified associated-type access ambiguous across two conformed traits
    /// (`Beam::Material` where two conformed traits each declare `Material`).
    #[test]
    fn diagnostic_code_ambiguous_assoc_type_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("x").with_code(DiagnosticCode::AmbiguousAssocType);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, Some(DiagnosticCode::AmbiguousAssocType));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::AmbiguousAssocType`
    /// serializes as `"AmbiguousAssocType"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_ambiguous_assoc_type_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::AmbiguousAssocType).unwrap();
        assert_eq!(s, "\"AmbiguousAssocType\"");
    }

    // --- TopologyAttributeLocalIndexReassigned tests (task 2654 — W_TOPOLOGY_ATTRIBUTE_LOCAL_INDEX_REASSIGNED) ---
    // Pairs with the local-index reassignment detector to be wired in
    // `crates/reify-eval/src/topology_attribute_propagation.rs` in a follow-up
    // step of task #2654. Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug
    // derives are already covered by `diagnostic_code_derives` above; only the
    // variant-specific round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::TopologyAttributeLocalIndexReassigned` round-trips through
    /// `Diagnostic::warning(...).with_code(...)`, carrying both the expected
    /// `Severity::Warning` and `Some(DiagnosticCode::TopologyAttributeLocalIndexReassigned)`.
    /// Pins builder mechanics and variant existence only — `.with_code()` never
    /// touches severity, so this is NOT a claim about the production emit
    /// site's severity. The production emitter
    /// (`detect_local_index_reassignment_diagnostics`) uses `Diagnostic::info`
    /// as of task #5196 (was `Diagnostic::warning` under task #2654); see the
    /// sibling round-trip test below.
    #[test]
    fn diagnostic_code_topology_attribute_local_index_reassigned_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::warning("x")
            .with_code(DiagnosticCode::TopologyAttributeLocalIndexReassigned);
        assert_eq!(d.severity, Severity::Warning);
        assert_eq!(
            d.code,
            Some(DiagnosticCode::TopologyAttributeLocalIndexReassigned)
        );
    }

    /// Production emit-site contract (task #5196):
    /// `detect_local_index_reassignment_diagnostics` constructs via
    /// `Diagnostic::info(...).with_code(...)`, so the code must round-trip
    /// under `Severity::Info` as well — `.with_code()` is independent of
    /// which severity constructor built the `Diagnostic`.
    #[test]
    fn diagnostic_code_topology_attribute_local_index_reassigned_with_code_round_trips_at_info() {
        use super::Severity;
        let d = Diagnostic::info("x")
            .with_code(DiagnosticCode::TopologyAttributeLocalIndexReassigned);
        assert_eq!(d.severity, Severity::Info);
        assert_eq!(
            d.code,
            Some(DiagnosticCode::TopologyAttributeLocalIndexReassigned)
        );
    }

    /// Under `feature = "serde"`, `DiagnosticCode::TopologyAttributeLocalIndexReassigned`
    /// serializes as `"TopologyAttributeLocalIndexReassigned"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_topology_attribute_local_index_reassigned_serde_pascal_case() {
        let s =
            serde_json::to_string(&DiagnosticCode::TopologyAttributeLocalIndexReassigned).unwrap();
        assert_eq!(s, "\"TopologyAttributeLocalIndexReassigned\"");
    }

    // --- ImportedTolerancePromiseInsufficient tests (task 2651 — W_IMPORTED_TOLERANCE_INSUFFICIENT) ---
    // Pairs with the imported-geometry tolerance-promise checker in
    // `crates/reify-eval/src/tolerance_promise.rs::imported_tolerance_promise_diagnostic`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::ImportedTolerancePromiseInsufficient` round-trips through
    /// `Diagnostic::warning(...).with_code(...)` carrying both the expected
    /// `Severity::Warning` and `Some(DiagnosticCode::ImportedTolerancePromiseInsufficient)`.
    /// Pins the warning-severity contract and variant existence for the imported-geometry
    /// tolerance-promise insufficient signal (PRD `docs/prds/v0_2/per-purpose-tolerance.md`
    /// §"Imported geometry promise"; arch §10.4 / §14.5).
    #[test]
    fn diagnostic_code_imported_tolerance_promise_insufficient_with_code_round_trips() {
        let d = Diagnostic::warning("x")
            .with_code(DiagnosticCode::ImportedTolerancePromiseInsufficient);
        assert_eq!(
            d.code,
            Some(DiagnosticCode::ImportedTolerancePromiseInsufficient)
        );
    }

    /// Under `feature = "serde"`, `DiagnosticCode::ImportedTolerancePromiseInsufficient`
    /// serializes as `"ImportedTolerancePromiseInsufficient"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_imported_tolerance_promise_insufficient_serde_pascal_case() {
        let s =
            serde_json::to_string(&DiagnosticCode::ImportedTolerancePromiseInsufficient).unwrap();
        assert_eq!(s, "\"ImportedTolerancePromiseInsufficient\"");
    }

    // --- InputTolerancePromiseIsZero tests (task 2833 — W_INPUT_TOLERANCE_PROMISE_IS_ZERO) ---
    // Pairs with the imported-geometry zero-promise lint in
    // `crates/reify-eval/src/tolerance_promise.rs::input_tolerance_promise_is_zero_diagnostic`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::InputTolerancePromiseIsZero` round-trips through
    /// `Diagnostic::warning(...).with_code(...)` carrying
    /// `Some(DiagnosticCode::InputTolerancePromiseIsZero)`.
    /// Pins the warning-severity contract and variant existence for the
    /// imported-geometry zero-promise lint (task 2833 — option-(b continuation);
    /// PRD `docs/prds/v0_2/per-purpose-tolerance.md`
    /// §"Resolved design decisions" → "Imported geometry promise").
    #[test]
    fn diagnostic_code_input_tolerance_promise_is_zero_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::InputTolerancePromiseIsZero);
        assert_eq!(d.code, Some(DiagnosticCode::InputTolerancePromiseIsZero));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::InputTolerancePromiseIsZero`
    /// serializes as `"InputTolerancePromiseIsZero"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_input_tolerance_promise_is_zero_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::InputTolerancePromiseIsZero).unwrap();
        assert_eq!(s, "\"InputTolerancePromiseIsZero\"");
    }

    // --- LongChainRealization tests (task 2646 — W_LONG_CHAIN_REALIZATION) ---
    // Pairs with the dispatcher long-chain diagnostic in
    // `crates/reify-eval/src/dispatcher.rs::long_chain_diagnostic`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::LongChainRealization` round-trips through
    /// `Diagnostic::warning(...).with_code(...)` carrying both the expected
    /// `Severity::Warning` and `Some(DiagnosticCode::LongChainRealization)`.
    /// Pins the warning-severity contract and variant existence for the
    /// dispatcher's long-chain realization diagnostic (PRD
    /// `docs/prds/v0_2/multi-kernel.md` §"Long-chain diagnostic" +
    /// `docs/prds/v0_2/per-purpose-tolerance.md` §"Long-chain diagnostic gating").
    #[test]
    fn diagnostic_code_long_chain_realization_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::LongChainRealization);
        assert_eq!(d.severity, Severity::Warning);
        assert_eq!(d.code, Some(DiagnosticCode::LongChainRealization));
        assert_eq!(
            format!("{:?}", DiagnosticCode::LongChainRealization),
            "LongChainRealization"
        );
    }

    /// Under `feature = "serde"`, `DiagnosticCode::LongChainRealization`
    /// serializes as `"LongChainRealization"` (PascalCase, from the existing
    /// `rename_all = "PascalCase"` derive on the enum). Pins the wire-format
    /// contract for downstream consumers (LSP / MCP) so a future variant
    /// rename is caught at the wire boundary, not buried in a downstream
    /// integration test.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_long_chain_realization_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::LongChainRealization).unwrap();
        assert_eq!(s, "\"LongChainRealization\"");
    }

    // --- AutoTypeParamDepthBoundExceeded tests (task 2659 — v0.2 backtracking) ---
    // Pairs with the depth-bound producer in
    // `crates/reify-compiler/src/auto_type_param.rs::resolve_auto_type_params_with_backtracking`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // serde wire-form round-trip is added here to lock the LSP/MCP contract.

    /// `DiagnosticCode::AutoTypeParamDepthBoundExceeded` round-trips through
    /// serde under `feature = "serde"`: the wire form is the PascalCase
    /// string `"AutoTypeParamDepthBoundExceeded"`, and deserializing that
    /// string back yields the original variant. Pins both directions of the
    /// LSP/MCP wire contract — the v0.2 BFS-fallback warning is consumed by
    /// downstream tooling that match-arms on this exact wire identifier.
    #[cfg(feature = "serde")]
    #[test]
    fn auto_type_param_depth_bound_exceeded_round_trips_via_serde() {
        let s = serde_json::to_string(&DiagnosticCode::AutoTypeParamDepthBoundExceeded).unwrap();
        assert_eq!(
            s, "\"AutoTypeParamDepthBoundExceeded\"",
            "serde wire form must equal PascalCase identifier"
        );
        let back: DiagnosticCode = serde_json::from_str(&s).unwrap();
        assert_eq!(
            back,
            DiagnosticCode::AutoTypeParamDepthBoundExceeded,
            "deserialize must round-trip back to AutoTypeParamDepthBoundExceeded"
        );
    }

    // --- AutoTypeParamBoundedInfeasible tests (task 4434 — E_AUTO_TYPE_PARAM_BOUNDED_INFEASIBLE) ---
    // Pairs with the joint-recheck emitter in
    // `crates/reify-compiler/src/auto_type_param.rs::emit_fallback_warning_and_delegate_to_bfs`.
    // The variant is registered in `crates/reify-core/src/diagnostics.rs` (not
    // reify-ir) alongside the other AutoTypeParam* siblings, per the design decision
    // recorded in task 4434's plan (reify-ir/src/diagnostics.rs does not exist).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // serde wire-form round-trip is added here to lock the LSP/MCP contract.

    /// `DiagnosticCode::AutoTypeParamBoundedInfeasible` round-trips through
    /// serde under `feature = "serde"`: the wire form is the PascalCase
    /// string `"AutoTypeParamBoundedInfeasible"`, and deserializing that
    /// string back yields the original variant.  Pins both directions of the
    /// LSP/MCP wire contract for the γ BFS-fallback joint-recheck hard error.
    ///
    /// Emitted (as `Severity::Error`) by
    /// `emit_fallback_warning_and_delegate_to_bfs` when BFS returns a complete
    /// assignment that the joint-recheck finds infeasible (any Violated
    /// constraint after seeding the full joint ValueMap).  Produces NO
    /// substitution (PRD §6.2 step 4 / mnemonic E_AUTO_TYPE_PARAM_BOUNDED_INFEASIBLE).
    #[cfg(feature = "serde")]
    #[test]
    fn auto_type_param_bounded_infeasible_round_trips_via_serde() {
        let s =
            serde_json::to_string(&DiagnosticCode::AutoTypeParamBoundedInfeasible).unwrap();
        assert_eq!(
            s, "\"AutoTypeParamBoundedInfeasible\"",
            "serde wire form must equal PascalCase identifier"
        );
        let back: DiagnosticCode = serde_json::from_str(&s).unwrap();
        assert_eq!(
            back,
            DiagnosticCode::AutoTypeParamBoundedInfeasible,
            "deserialize must round-trip back to AutoTypeParamBoundedInfeasible"
        );
    }

    // --- AutoTypeParamCandidateNotConstructible tests (task 4435 — E_AUTO_TYPE_PARAM_CANDIDATE_NOT_CONSTRUCTIBLE) ---
    // Pairs with the synthesis guard in
    // `crates/reify-compiler/src/compile_builder/auto_type_param_phase.rs`.
    // The variant is registered in `crates/reify-core/src/diagnostics.rs`
    // alongside the other AutoTypeParam* siblings per the task 4435 DIAGNOSTIC
    // HOME CORRECTION.  Variant-agnostic derives are covered by
    // `diagnostic_code_derives`; only the variant-specific serde wire-form
    // round-trip is added here to lock the LSP/MCP contract.

    /// `DiagnosticCode::AutoTypeParamCandidateNotConstructible` round-trips
    /// through serde under `feature = "serde"`: the wire form is the PascalCase
    /// string `"AutoTypeParamCandidateNotConstructible"`, and deserializing that
    /// string back yields the original variant.  Pins both directions of the
    /// LSP/MCP wire contract for the δ constructibility guard.
    ///
    /// Emitted (as `Severity::Error`) by the monomorph-build pass when a
    /// resolved candidate has ≥1 required (non-defaulted) Param cell, making
    /// it impossible to synthesize a zero-arg StructureInstanceCtor default
    /// (mnemonic E_AUTO_TYPE_PARAM_CANDIDATE_NOT_CONSTRUCTIBLE).
    #[cfg(feature = "serde")]
    #[test]
    fn auto_type_param_candidate_not_constructible_round_trips_via_serde() {
        let s = serde_json::to_string(
            &DiagnosticCode::AutoTypeParamCandidateNotConstructible,
        )
        .unwrap();
        assert_eq!(
            s, "\"AutoTypeParamCandidateNotConstructible\"",
            "serde wire form must equal PascalCase identifier"
        );
        let back: DiagnosticCode = serde_json::from_str(&s).unwrap();
        assert_eq!(
            back,
            DiagnosticCode::AutoTypeParamCandidateNotConstructible,
            "deserialize must round-trip back to AutoTypeParamCandidateNotConstructible"
        );
    }

    // --- AutoTypeParamConstraintUnevaluated tests (task 4616 — W_AUTO_TYPE_PARAM_CONSTRAINT_UNEVALUATED) ---
    // Pairs with the Gap-C honesty emit helper in
    // `crates/reify-compiler/src/auto_type_param.rs::emit_unevaluated_constraint_warnings`.
    // The variant is registered in `crates/reify-core/src/diagnostics.rs`
    // alongside the other AutoTypeParam* siblings per task 4616's plan.
    // Variant-agnostic derives are covered by `diagnostic_code_derives`; only
    // the variant-specific serde wire-form round-trip is added here to lock the
    // LSP/MCP contract.

    /// `DiagnosticCode::AutoTypeParamConstraintUnevaluated` round-trips through
    /// serde under `feature = "serde"`: the wire form is the PascalCase string
    /// `"AutoTypeParamConstraintUnevaluated"`, and deserializing that string
    /// back yields the original variant. Pins both directions of the LSP/MCP
    /// wire contract for the Gap-C honesty warning
    /// (mnemonic W_AUTO_TYPE_PARAM_CONSTRAINT_UNEVALUATED).
    ///
    /// Emitted (as `Severity::Warning`) by `emit_unevaluated_constraint_warnings`
    /// when a template-side auto: resolution constraint references a cell whose
    /// default expression is non-literal (computed) and was therefore skipped
    /// by the literal-only seeder `seed_template_literal_params`.
    #[cfg(feature = "serde")]
    #[test]
    fn auto_type_param_constraint_unevaluated_round_trips_via_serde() {
        let s = serde_json::to_string(
            &DiagnosticCode::AutoTypeParamConstraintUnevaluated,
        )
        .unwrap();
        assert_eq!(
            s,
            "\"AutoTypeParamConstraintUnevaluated\"",
            "serde wire form must equal PascalCase identifier"
        );
        let back: DiagnosticCode = serde_json::from_str(&s).unwrap();
        assert_eq!(
            back,
            DiagnosticCode::AutoTypeParamConstraintUnevaluated,
            "deserialize must round-trip back to AutoTypeParamConstraintUnevaluated"
        );
    }

    // --- Multi-kernel dispatch failure variant tests (task 3434) ---
    //
    // Pairs with the five builders in
    // `crates/reify-eval/src/dispatcher.rs` (no_kernel_chain_diagnostic,
    // kernel_pragma_unsatisfiable_diagnostic, pinned_kernel_missing_diagnostic,
    // unpinned_kernel_loaded_diagnostic, kernel_version_mismatch_diagnostic)
    // per PRD `docs/prds/v0_3/multi-kernel-phase-3.md` §8 task γ.
    //
    // Test surface is split deliberately:
    //   • Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives —
    //     already covered by `diagnostic_code_derives` above.
    //   • Per-variant severity + code round-trip — already pinned by each
    //     `<builder>_carries_<severity>_severity_and_code` test in
    //     `crates/reify-eval/src/dispatcher.rs` (the builders construct
    //     `Diagnostic::error(...).with_code(...)` /
    //     `Diagnostic::warning(...).with_code(...)`, so the dispatcher-side
    //     assertion `(severity, code) == (expected, Some(variant))` is the
    //     load-bearing severity pin).
    //   • Per-variant serde wire form — consolidated into the single
    //     table-driven test below so adding a sixth variant under this PRD
    //     chain is a one-line extension to the table (and so a future
    //     reviewer-flagged rename catches all variants at once).

    /// Under `feature = "serde"`, every multi-kernel-phase-3 `DiagnosticCode`
    /// variant serializes to its PascalCase identifier (inherited from
    /// `rename_all = "PascalCase"` on the enum) and round-trips back via
    /// deserialization. Pins the LSP / MCP wire contract for all five new
    /// variants in one place — a future variant rename (or accidental
    /// `rename_all` removal) loudly fails this single test rather than
    /// silently passing five near-identical templates.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_multi_kernel_variants_serde_pascal_case() {
        let cases: &[(DiagnosticCode, &str)] = &[
            (DiagnosticCode::NoKernelChain, "\"NoKernelChain\""),
            (
                DiagnosticCode::KernelPragmaUnsatisfiable,
                "\"KernelPragmaUnsatisfiable\"",
            ),
            (
                DiagnosticCode::PinnedKernelMissing,
                "\"PinnedKernelMissing\"",
            ),
            (
                DiagnosticCode::UnpinnedKernelLoaded,
                "\"UnpinnedKernelLoaded\"",
            ),
            (
                DiagnosticCode::KernelVersionMismatch,
                "\"KernelVersionMismatch\"",
            ),
        ];
        for (variant, expected) in cases {
            let got = serde_json::to_string(variant).unwrap();
            assert_eq!(
                &got, expected,
                "serde wire form for {variant:?} must equal PascalCase identifier",
            );
            let back: DiagnosticCode = serde_json::from_str(&got).unwrap();
            assert_eq!(
                &back, variant,
                "deserialize must round-trip back to the original {variant:?}",
            );
        }
    }

    // --- UnresolvedType tests (task 3721 — E_UNRESOLVED_TYPE) ---
    // Pairs with every "unresolved type" emit site across the compiler crate:
    // functions.rs (param, return, field domain/codomain), guards.rs, entity.rs,
    // expr.rs (lambda param), traits.rs, conformance/checker.rs, type_resolution.rs.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::UnresolvedType` round-trips through
    /// `Diagnostic::error(...).with_code(...)`.
    /// Shape mirrors `diagnostic_code_geometry_unbounded_with_code_round_trips`
    /// (which targets a different variant); a future enum reorganisation that
    /// drops `UnresolvedType` is caught here.
    #[test]
    fn diagnostic_code_unresolved_type_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::UnresolvedType);
        assert_eq!(d.code, Some(DiagnosticCode::UnresolvedType));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::UnresolvedType` serializes as
    /// `"UnresolvedType"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_unresolved_type_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::UnresolvedType).unwrap();
        assert_eq!(s, "\"UnresolvedType\"");
    }

    // --- UnresolvedName tests (task 3721 — E_UNRESOLVED_NAME) ---
    // Pairs with "unresolved name" emit sites: expr.rs:679 (KEY — unbound identifier
    // in expression context) and annotations.rs:321 (solver-hint collection reference).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::UnresolvedName` round-trips through
    /// `Diagnostic::error(...).with_code(...)`.
    /// Shape mirrors `diagnostic_code_geometry_unbounded_with_code_round_trips`
    /// (which targets a different variant); a future enum reorganisation that
    /// drops `UnresolvedName` is caught here.
    #[test]
    fn diagnostic_code_unresolved_name_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::UnresolvedName);
        assert_eq!(d.code, Some(DiagnosticCode::UnresolvedName));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::UnresolvedName` serializes as
    /// `"UnresolvedName"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_unresolved_name_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::UnresolvedName).unwrap();
        assert_eq!(s, "\"UnresolvedName\"");
    }

    // --- UnresolvedFunction tests (task 5371 — W_UNRESOLVED_FUNCTION) ---
    // Pairs with the terminal first-arg fallback in
    // `crates/reify-compiler/src/expr.rs`'s `NoUserFunctions` ladder, which
    // previously typed an entirely unknown CALLEE from its first argument and
    // emitted nothing at all. Mirrors the `UnresolvedName` block directly
    // above; the variant-agnostic derives are covered by
    // `diagnostic_code_derives`.

    /// `DiagnosticCode::UnresolvedFunction` round-trips through
    /// `Diagnostic::warning(...).with_code(...)`.
    ///
    /// Constructed as a WARNING, not an error, because #5371 is warn-mode-first:
    /// the mnemonic is `W_UNRESOLVED_FUNCTION` and #5997 owns the flip to
    /// `E_UNRESOLVED_FUNCTION`.
    #[test]
    fn diagnostic_code_unresolved_function_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::UnresolvedFunction);
        assert_eq!(d.code, Some(DiagnosticCode::UnresolvedFunction));
        assert_eq!(d.severity, crate::Severity::Warning);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::UnresolvedFunction`
    /// serializes as `"UnresolvedFunction"` (PascalCase, from
    /// `rename_all = "PascalCase"`). The LSP ships this string on the wire, so
    /// a rename is a breaking change for editor consumers.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_unresolved_function_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::UnresolvedFunction).unwrap();
        assert_eq!(s, "\"UnresolvedFunction\"");
    }

    // The two codes' DISTINCTNESS is not tested here: `assert_ne!` between two
    // variants of one enum is true by construction and cannot fail. The claim
    // that matters — a mis-shaped known builtin yields
    // `BuiltinArgShapeUnrecognized` and an unknown callee yields
    // `UnresolvedFunction` — is an end-to-end mapping, pinned in
    // `reify-compiler/tests/harness_type_checking/unresolved_function_tests.rs`
    // (`mis_shaped_known_builtins_are_never_reported_unresolved` and
    // `every_reachable_arg_shape_arm_warns_once_with_its_parameter_list`).

    // --- BuiltinArgShapeUnrecognized tests (task 5371 — W_BUILTIN_ARG_SHAPE) ---
    // The sibling of `UnresolvedFunction` at the same terminal fallback: the
    // callee IS a known builtin, but an arg-aware ladder arm (list-helper /
    // affine-algebra / field-op) returned `None` because the ARGUMENT SHAPE was
    // not the family's, and the call then rode the fallback silently.

    /// `DiagnosticCode::BuiltinArgShapeUnrecognized` round-trips through
    /// `Diagnostic::warning(...).with_code(...)`.
    ///
    /// Constructed as a WARNING: #5371 changes no typing, so a mis-shaped call
    /// keeps compiling. #6002's sibling `E_BuiltinArgShape` is the code that
    /// POISONS to `Type::Error`; this one deliberately does not.
    #[test]
    fn diagnostic_code_builtin_arg_shape_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::BuiltinArgShapeUnrecognized);
        assert_eq!(d.code, Some(DiagnosticCode::BuiltinArgShapeUnrecognized));
        assert_eq!(d.severity, crate::Severity::Warning);
    }

    /// Under `feature = "serde"` the code serializes PascalCase; the LSP ships
    /// this string on the wire, so a rename breaks editor consumers.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_builtin_arg_shape_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::BuiltinArgShapeUnrecognized).unwrap();
        assert_eq!(s, "\"BuiltinArgShapeUnrecognized\"");
    }

    /// Pins per-variant severity + variant-existence at the reify-types layer
    /// for all five multi-kernel-phase-3 variants in one table. Although the
    /// dispatcher-side `<builder>_carries_<severity>_severity_and_code` tests
    /// already exercise these end-to-end through the builders, this
    /// reify-types-local assertion guards against severity / variant drift
    /// when the dispatcher crate is not in the test set (e.g. a cargo check
    /// run scoped to `-p reify-types`). Severity assignments match PRD
    /// `docs/prds/v0_3/multi-kernel-phase-3.md` §5: errors fail the build,
    /// warnings let realization proceed.
    #[test]
    fn diagnostic_code_multi_kernel_variants_with_code_round_trip() {
        use super::Severity;
        let error_variants = [
            DiagnosticCode::NoKernelChain,
            DiagnosticCode::PinnedKernelMissing,
            DiagnosticCode::KernelVersionMismatch,
        ];
        for code in error_variants {
            let d = Diagnostic::error("x").with_code(code);
            assert_eq!(
                d.severity,
                Severity::Error,
                "severity mismatch for {code:?}"
            );
            assert_eq!(d.code, Some(code), "code mismatch for {code:?}");
        }
        let warning_variants = [
            DiagnosticCode::KernelPragmaUnsatisfiable,
            DiagnosticCode::UnpinnedKernelLoaded,
        ];
        for code in warning_variants {
            let d = Diagnostic::warning("x").with_code(code);
            assert_eq!(
                d.severity,
                Severity::Warning,
                "severity mismatch for {code:?}",
            );
            assert_eq!(d.code, Some(code), "code mismatch for {code:?}");
        }
    }

    // --- Stackup DiagnosticCode tests (task 4007) ---

    /// All four §4.4 stackup codes round-trip through
    /// `Diagnostic::error(...).with_code(...)` with `Severity::Error`.
    /// Mirrors the `diagnostic_code_multi_kernel_variants_with_code_round_trip` style.
    #[test]
    fn diagnostic_code_stackup_variants_constructible() {
        use super::Severity;
        let codes = [
            DiagnosticCode::StackupEmptyChain,
            DiagnosticCode::StackupDimMismatch,
            DiagnosticCode::StackupBadSign,
            DiagnosticCode::StackupBadSamples,
        ];
        for code in codes {
            let d = Diagnostic::error("x").with_code(code);
            assert_eq!(d.severity, Severity::Error, "severity mismatch for {code:?}");
            assert_eq!(d.code, Some(code), "code mismatch for {code:?}");
        }
    }

    // --- FieldImportFailed tests (task 3576 step-8) ---

    /// `DiagnosticCode::FieldImportFailed` round-trips through
    /// `Diagnostic::error(...).with_code(...)` and Debug-prints as
    /// `"FieldImportFailed"`. Shape mirrors
    /// `diagnostic_code_geometry_unbounded_with_code_round_trips`.
    #[test]
    fn diagnostic_code_field_import_failed_with_code_round_trips() {
        let d = Diagnostic::error("field 'x': failed to import VDB file: not found")
            .with_code(DiagnosticCode::FieldImportFailed);
        assert_eq!(d.code, Some(DiagnosticCode::FieldImportFailed));
        assert_eq!(
            format!("{:?}", DiagnosticCode::FieldImportFailed),
            "FieldImportFailed"
        );
    }

    /// Under `feature = "serde"`, `DiagnosticCode::FieldImportFailed` serializes
    /// as `"FieldImportFailed"` (PascalCase).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_field_import_failed_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::FieldImportFailed).unwrap();
        assert_eq!(s, "\"FieldImportFailed\"");
    }

    /// Under `feature = "serde"`, each §4.4 stackup code serializes to its
    /// PascalCase wire string (from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_stackup_variants_serde_pascal_case() {
        let cases = [
            (DiagnosticCode::StackupEmptyChain,  "\"StackupEmptyChain\""),
            (DiagnosticCode::StackupDimMismatch, "\"StackupDimMismatch\""),
            (DiagnosticCode::StackupBadSign,     "\"StackupBadSign\""),
            (DiagnosticCode::StackupBadSamples,  "\"StackupBadSamples\""),
        ];
        for (code, expected) in cases {
            let s = serde_json::to_string(&code).unwrap();
            assert_eq!(s, expected, "serde mismatch for {code:?}");
        }
    }

    // --- ObjectiveConflict tests (task 4010 — E_OBJECTIVE_CONFLICT) ---
    // Pairs with the conflict detector in
    // `crates/reify-compiler/src/entity.rs::compile_entity` (objective-build site).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::ObjectiveConflict` round-trips through
    /// `Diagnostic::error(...).with_code(...)` and reports
    /// `Some(DiagnosticCode::ObjectiveConflict)`.
    /// Shape mirrors `diagnostic_code_unresolved_type_with_code_round_trips`;
    /// a future enum reorganisation that drops `ObjectiveConflict` is caught here.
    #[test]
    fn diagnostic_code_objective_conflict_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::ObjectiveConflict);
        assert_eq!(d.code, Some(DiagnosticCode::ObjectiveConflict));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::ObjectiveConflict` serializes as
    /// `"ObjectiveConflict"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_objective_conflict_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::ObjectiveConflict).unwrap();
        assert_eq!(s, "\"ObjectiveConflict\"");
    }

    // --- ObjectiveDimensionIncoherent tests (task α #5018 — E_OBJECTIVE_MIXED_DIMENSION) ---
    // Pairs with the units-coherence detector in
    // `crates/reify-compiler/src/entity.rs::check_objective_dimension_coherence`
    // (objective-build site), mirroring the ObjectiveConflict test pair above.

    /// `DiagnosticCode::ObjectiveDimensionIncoherent` round-trips through
    /// `Diagnostic::error(...).with_code(...)`, reports
    /// `Some(DiagnosticCode::ObjectiveDimensionIncoherent)`, carries
    /// `Severity::Error` (via `Diagnostic::error`), and Debug-prints the
    /// variant name.
    #[test]
    fn diagnostic_code_objective_dimension_incoherent_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("x").with_code(DiagnosticCode::ObjectiveDimensionIncoherent);
        assert_eq!(d.code, Some(DiagnosticCode::ObjectiveDimensionIncoherent));
        assert_eq!(d.severity, Severity::Error);
        assert!(format!("{:?}", d.code).contains("ObjectiveDimensionIncoherent"));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::ObjectiveDimensionIncoherent`
    /// serializes as `"ObjectiveDimensionIncoherent"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_objective_dimension_incoherent_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::ObjectiveDimensionIncoherent).unwrap();
        assert_eq!(s, "\"ObjectiveDimensionIncoherent\"");
    }

    // --- ObjectiveInert / ObjectiveUnconsumed tests
    // (task γ #5417 — E_OBJECTIVE_INERT / E_OBJECTIVE_UNCONSUMED) ---
    // Pair with the compile-time inert-objective post-pass
    // (`reify-compiler/src/compile_builder/post_passes.rs::phase_inert_objective_check`)
    // and the eval-time zero-component consumption diagnostic
    // (`reify-eval/src/engine_eval.rs`), mirroring the ObjectiveConflict and
    // ObjectiveDimensionIncoherent test pairs above.

    /// Each γ code survives `Diagnostic::error(...).with_code(...)` and is
    /// reported back as itself — the one variant-specific thing construction
    /// can get wrong, and what catches an enum reorganisation that drops or
    /// collapses a variant.
    ///
    /// Deliberately NOT asserted, following the leaner `#4791` block below
    /// rather than the older `ObjectiveConflict` pair above: that
    /// `Diagnostic::error` yields `Severity::Error` (true of every code, and
    /// covered by the severity tests), and that `{:?}` over a
    /// `#[derive(Debug)]` fieldless enum prints the variant name (true of every
    /// variant, and a property of the derive rather than of γ). Both held for
    /// ANY code, so neither could ever red for a γ-specific reason.
    #[test]
    fn diagnostic_code_objective_gamma_variants_round_trip() {
        for code in [
            DiagnosticCode::ObjectiveInert,
            DiagnosticCode::ObjectiveUnconsumed,
        ] {
            assert_eq!(Diagnostic::error("x").with_code(code).code, Some(code));
        }
    }

    /// Under `feature = "serde"`, each γ code serializes to its exact
    /// PascalCase wire string (from `rename_all = "PascalCase"`) — the form
    /// the LSP/MCP consumers match on.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_objective_gamma_variants_serde_pascal_case() {
        let cases = [
            (DiagnosticCode::ObjectiveInert, "\"ObjectiveInert\""),
            (DiagnosticCode::ObjectiveUnconsumed, "\"ObjectiveUnconsumed\""),
        ];
        for (code, expected) in cases {
            let s = serde_json::to_string(&code).unwrap();
            assert_eq!(s, expected, "serde mismatch for {code:?}");
        }
    }

    // --- CostTradeoffNonMoneyArg / CostTradeoffInvalidLambda tests
    // (task γ #4791 — E_COST_TRADEOFF_NON_MONEY / E_COST_TRADEOFF_INVALID_LAMBDA) ---
    // Pairs with the special-form typing in
    // `crates/reify-compiler/src/entity.rs` (cost_robustness_tradeoff recognition,
    // MemberDecl::Minimize arm). Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug
    // derives are already covered by `diagnostic_code_derives` above; only the
    // variant-specific round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::CostTradeoffNonMoneyArg` round-trips through
    /// `Diagnostic::error(...).with_code(...)` and reports
    /// `Some(DiagnosticCode::CostTradeoffNonMoneyArg)`.
    /// Shape mirrors `diagnostic_code_objective_conflict_with_code_round_trips`;
    /// a future enum reorganisation that drops the variant is caught here.
    #[test]
    fn diagnostic_code_cost_tradeoff_non_money_arg_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::CostTradeoffNonMoneyArg);
        assert_eq!(d.code, Some(DiagnosticCode::CostTradeoffNonMoneyArg));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::CostTradeoffNonMoneyArg` serializes
    /// as `"CostTradeoffNonMoneyArg"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_cost_tradeoff_non_money_arg_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::CostTradeoffNonMoneyArg).unwrap();
        assert_eq!(s, "\"CostTradeoffNonMoneyArg\"");
    }

    /// `DiagnosticCode::CostTradeoffInvalidLambda` round-trips through
    /// `Diagnostic::error(...).with_code(...)` and reports
    /// `Some(DiagnosticCode::CostTradeoffInvalidLambda)`.
    #[test]
    fn diagnostic_code_cost_tradeoff_invalid_lambda_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::CostTradeoffInvalidLambda);
        assert_eq!(d.code, Some(DiagnosticCode::CostTradeoffInvalidLambda));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::CostTradeoffInvalidLambda` serializes
    /// as `"CostTradeoffInvalidLambda"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_cost_tradeoff_invalid_lambda_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::CostTradeoffInvalidLambda).unwrap();
        assert_eq!(s, "\"CostTradeoffInvalidLambda\"");
    }

    // --- Flexure DiagnosticCode tests (task 3871) ---

    /// The five §5.3 / §1 / §4.2 flexure codes round-trip through
    /// `Diagnostic::<sev>(...).with_code(...)` at their PRD-assigned severities:
    /// `FlexureYielding` / `FlexurePrbOutOfRange` / `FlexureNonJointArg` → Warning,
    /// `FlexureGeometryInvalid` → Error, `FlexureFatigueCheckMissing` → Info.
    /// Pins per-variant severity +
    /// variant-existence so an enum reorganisation that drops or re-tiers one of
    /// the flexure codes is caught at the reify-core layer. Mirrors
    /// `diagnostic_code_multi_kernel_variants_with_code_round_trip`.
    #[test]
    fn diagnostic_code_flexure_variants_with_code_round_trip() {
        use super::Severity;
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::FlexureYielding);
        assert_eq!(d.severity, Severity::Warning, "FlexureYielding is a Warning");
        assert_eq!(d.code, Some(DiagnosticCode::FlexureYielding));

        let d = Diagnostic::warning("x").with_code(DiagnosticCode::FlexurePrbOutOfRange);
        assert_eq!(
            d.severity,
            Severity::Warning,
            "FlexurePrbOutOfRange is a Warning"
        );
        assert_eq!(d.code, Some(DiagnosticCode::FlexurePrbOutOfRange));

        let d = Diagnostic::error("x").with_code(DiagnosticCode::FlexureGeometryInvalid);
        assert_eq!(
            d.severity,
            Severity::Error,
            "FlexureGeometryInvalid is an Error"
        );
        assert_eq!(d.code, Some(DiagnosticCode::FlexureGeometryInvalid));

        let d = Diagnostic::info("x").with_code(DiagnosticCode::FlexureFatigueCheckMissing);
        assert_eq!(
            d.severity,
            Severity::Info,
            "FlexureFatigueCheckMissing is Info (advisory)"
        );
        assert_eq!(d.code, Some(DiagnosticCode::FlexureFatigueCheckMissing));

        let d = Diagnostic::warning("x").with_code(DiagnosticCode::FlexureNonJointArg);
        assert_eq!(d.severity, Severity::Warning, "FlexureNonJointArg is a Warning");
        assert_eq!(d.code, Some(DiagnosticCode::FlexureNonJointArg));
    }

    /// Under `feature = "serde"`, each flexure code serializes to its PascalCase
    /// wire string (from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_flexure_variants_serde_pascal_case() {
        let cases = [
            (DiagnosticCode::FlexureYielding, "\"FlexureYielding\""),
            (
                DiagnosticCode::FlexurePrbOutOfRange,
                "\"FlexurePrbOutOfRange\"",
            ),
            (
                DiagnosticCode::FlexureFatigueCheckMissing,
                "\"FlexureFatigueCheckMissing\"",
            ),
            (
                DiagnosticCode::FlexureGeometryInvalid,
                "\"FlexureGeometryInvalid\"",
            ),
            (
                DiagnosticCode::FlexureNonJointArg,
                "\"FlexureNonJointArg\"",
            ),
        ];
        for (code, expected) in cases {
            let s = serde_json::to_string(&code).unwrap();
            assert_eq!(s, expected, "serde mismatch for {code:?}");
        }
    }

    // --- ScopeCoupling tests (task 4020 — W_SCOPE_COUPLING, PRD §3.7/§10.6, B11) ---
    // Pairs with `detect_scope_coupling` in `crates/reify-eval/src/engine_eval.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; the tests below pin the
    // per-variant round-trip, Debug string, and serde wire format.

    /// `DiagnosticCode::ScopeCoupling` round-trips through
    /// `Diagnostic::warning(...).with_code(...)`.
    /// Shape mirrors `diagnostic_code_shadowing_with_code_round_trips`.
    /// A future enum reorganisation that drops `ScopeCoupling` is caught here.
    /// The serde wire-format is independently pinned by
    /// `diagnostic_code_scope_coupling_serde_pascal_case` below.
    #[test]
    fn diagnostic_code_scope_coupling_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::ScopeCoupling);
        assert_eq!(d.code, Some(DiagnosticCode::ScopeCoupling));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::ScopeCoupling` serializes as
    /// `"ScopeCoupling"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_scope_coupling_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::ScopeCoupling).unwrap();
        assert_eq!(s, "\"ScopeCoupling\"");
    }

    // --- ObjectiveInheritAmbiguous tests (task 4825 — W_OBJECTIVE_INHERIT_AMBIGUOUS) ---
    // Pairs with `detect_ambiguous_inherited_objectives` in
    // `crates/reify-eval/src/engine_eval.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; the tests below pin the
    // per-variant round-trip, Debug string, and serde wire format.

    /// `DiagnosticCode::ObjectiveInheritAmbiguous` round-trips through
    /// `Diagnostic::warning(...).with_code(...)`.
    /// Shape mirrors `diagnostic_code_scope_coupling_with_code_round_trips`.
    /// A future enum reorganisation that drops `ObjectiveInheritAmbiguous` is caught here.
    /// The serde wire-format is independently pinned by
    /// `diagnostic_code_objective_inherit_ambiguous_serde_pascal_case` below.
    #[test]
    fn diagnostic_code_objective_inherit_ambiguous_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::ObjectiveInheritAmbiguous);
        assert_eq!(d.code, Some(DiagnosticCode::ObjectiveInheritAmbiguous));
        assert_eq!(format!("{:?}", DiagnosticCode::ObjectiveInheritAmbiguous), "ObjectiveInheritAmbiguous");
    }

    /// Under `feature = "serde"`, `DiagnosticCode::ObjectiveInheritAmbiguous` serializes as
    /// `"ObjectiveInheritAmbiguous"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_objective_inherit_ambiguous_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::ObjectiveInheritAmbiguous).unwrap();
        assert_eq!(s, "\"ObjectiveInheritAmbiguous\"");
    }

    // --- BucklingOptionUnsupported tests (task 4149 — W_BucklingOptionUnsupported) ---
    // Pairs with `buckling_unsupported_option_diagnostics` in
    // `crates/reify-eval/src/compute_targets/buckling.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::BucklingOptionUnsupported` round-trips through
    /// `Diagnostic::warning(...).with_code(...)` (mirrors the variant-agnostic
    /// `diagnostic_code_derives` shape but targeted at the new variant so a
    /// future enum reorganisation that drops it is caught here).
    ///
    /// The `Debug` repr is intentionally not asserted here: it is auto-derived
    /// cosmetic output with no consumer contract — a dropped variant would already
    /// be a compile error since the variant is referenced throughout.  The
    /// `d.code` round-trip and the serde wire-format test below are the
    /// behavioural contracts worth pinning.
    #[test]
    fn diagnostic_code_buckling_option_unsupported_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::BucklingOptionUnsupported);
        assert_eq!(d.code, Some(DiagnosticCode::BucklingOptionUnsupported));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::BucklingOptionUnsupported` serializes as
    /// `"BucklingOptionUnsupported"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_buckling_option_unsupported_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::BucklingOptionUnsupported).unwrap();
        assert_eq!(s, "\"BucklingOptionUnsupported\"");
    }

    // --- ModalOptionUnsupported (task 6097 — W_ModalOptionUnsupported) ---
    // Pairs with `mechanism_shift_unsupported_diagnostic` in
    // `crates/reify-eval/src/modal_ops.rs`. Only the wire identifier is pinned,
    // for the reasons the BucklingOptionUnsupported block above records.

    /// Under `feature = "serde"`, `DiagnosticCode::ModalOptionUnsupported`
    /// serializes as `"ModalOptionUnsupported"` (PascalCase).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_modal_option_unsupported_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::ModalOptionUnsupported).unwrap();
        assert_eq!(s, "\"ModalOptionUnsupported\"");
    }

    // --- §5.3/§5.4 shift-invert DiagnosticCode tests (task α, #7258) ---
    // Three new shift-contract codes, minted here unemitted: γ (#7260) and δ
    // (#7261) emit them, β (#7259) raises `ShiftAtEigenvalue`.  Mirrors the
    // `diagnostic_code_shell_extract_variants_constructible` + `_serde_pascal_case`
    // pattern: construct via `Diagnostic::error(...).with_code(code)` (the code
    // round-trips) and assert PascalCase serde wire strings.  Severity is NOT
    // asserted here — see the first test's doc comment for why it could not be.

    /// A compile-time EXISTENCE fence for the three shift-contract variants,
    /// plus a `with_code` round-trip.  That is all it is, and all it claims.
    ///
    /// It deliberately does NOT assert the PRD §5.3/§5.4 severity split, because
    /// it cannot: `Diagnostic::warning` hardcodes `Severity::Warning` and
    /// `Diagnostic::error` hardcodes `Severity::Error`, while `with_code` only
    /// sets `code` — so any severity asserted here is a property of the
    /// constructor this test itself chose, entirely independent of which
    /// `DiagnosticCode` is attached.  Swapping the codes between the two
    /// constructors would leave such a test green.  The real severity binding
    /// lives at the emit sites, and is pinned by the tests landed with them:
    /// γ (#7260), δ (#7261) and ε (#7262).
    ///
    /// The `Debug` repr is intentionally not asserted — the neighbouring
    /// `BucklingOptionUnsupported` block documents that as deliberately unpinned
    /// cosmetic output with no consumer contract.
    ///
    /// RED: the three variants do not exist → compile fail.
    /// GREEN after step-2 adds them to `DiagnosticCode`.
    #[test]
    fn diagnostic_code_shift_variants_constructible() {
        let codes = [
            DiagnosticCode::ShiftSkippedModes,
            DiagnosticCode::ShiftAtEigenvalue,
            DiagnosticCode::FirstModeNotInShiftedResult,
        ];
        for code in codes {
            let d = Diagnostic::error("x").with_code(code);
            assert_eq!(d.code, Some(code), "code mismatch for {code:?}");
        }
    }

    /// Under `feature = "serde"`, each shift-contract code serializes to its
    /// PascalCase wire string (from `rename_all = "PascalCase"`).  These are the
    /// wire identifiers the capability manifest binds, so they are pinned here
    /// rather than left to follow a future rename of the Rust identifier.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_shift_variants_serde_pascal_case() {
        let cases = [
            (DiagnosticCode::ShiftSkippedModes, "\"ShiftSkippedModes\""),
            (DiagnosticCode::ShiftAtEigenvalue, "\"ShiftAtEigenvalue\""),
            (
                DiagnosticCode::FirstModeNotInShiftedResult,
                "\"FirstModeNotInShiftedResult\"",
            ),
        ];
        for (code, expected) in cases {
            let s = serde_json::to_string(&code).unwrap();
            assert_eq!(s, expected, "serde mismatch for {code:?}");
        }
    }

    // --- §7 shell-extract DiagnosticCode tests (task ε, #3837) ---
    // Six new PRD §7 extraction-failure codes.  Mirrors the
    // `diagnostic_code_stackup_variants_constructible` + `_serde_pascal_case`
    // pattern: construct via `Diagnostic::error("x").with_code(code)` (code and
    // severity round-trip) and assert PascalCase serde wire strings.

    /// All six new §7 shell-extract codes round-trip through
    /// `Diagnostic::error(...).with_code(...)` with `Severity::Error`.
    /// Mirrors the `diagnostic_code_stackup_variants_constructible` style.
    ///
    /// RED: the six variants do not exist → compile fail.
    /// GREEN after step-2 adds them to `DiagnosticCode`.
    #[test]
    fn diagnostic_code_shell_extract_variants_constructible() {
        use super::Severity;
        let codes = [
            DiagnosticCode::ShellNoVoxelGrid,
            DiagnosticCode::ShellMedialMaskOob,
            DiagnosticCode::ShellPruneFailed,
            DiagnosticCode::ShellMeshQuality,
            DiagnosticCode::ShellTooThick,
            DiagnosticCode::ShellNoMedial,
            DiagnosticCode::ShellNoBodySdf,
            DiagnosticCode::ShellMalformedVoxelGrid,
            DiagnosticCode::ShellPipelineInvariantViolated,
        ];
        for code in codes {
            let d = Diagnostic::error("x").with_code(code);
            assert_eq!(d.severity, Severity::Error, "severity mismatch for {code:?}");
            assert_eq!(d.code, Some(code), "code mismatch for {code:?}");
        }
    }

    /// Under `feature = "serde"`, each §7 shell-extract code serializes to its
    /// PascalCase wire string (from `rename_all = "PascalCase"`).
    /// Mirrors the `diagnostic_code_stackup_variants_serde_pascal_case` style.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_shell_extract_variants_serde_pascal_case() {
        let cases = [
            (DiagnosticCode::ShellNoVoxelGrid,   "\"ShellNoVoxelGrid\""),
            (DiagnosticCode::ShellMedialMaskOob, "\"ShellMedialMaskOob\""),
            (DiagnosticCode::ShellPruneFailed,   "\"ShellPruneFailed\""),
            (DiagnosticCode::ShellMeshQuality,   "\"ShellMeshQuality\""),
            (DiagnosticCode::ShellTooThick,      "\"ShellTooThick\""),
            (DiagnosticCode::ShellNoMedial,      "\"ShellNoMedial\""),
            (DiagnosticCode::ShellNoBodySdf,     "\"ShellNoBodySdf\""),
            (DiagnosticCode::ShellMalformedVoxelGrid, "\"ShellMalformedVoxelGrid\""),
            (DiagnosticCode::ShellPipelineInvariantViolated, "\"ShellPipelineInvariantViolated\""),
        ];
        for (code, expected) in cases {
            let s = serde_json::to_string(&code).unwrap();
            assert_eq!(s, expected, "serde mismatch for {code:?}");
        }
    }

    // --- MechanismNonDrivingJoint tests (task 4309 — E_MECHANISM_NONDRIVING_JOINT) ---
    // Pairs with the L1 eval guard in reify-stdlib snapshot.rs (bind arm) and
    // sweep.rs (dim/sweep/sweep_grid arms), and reserves the variant for the
    // L2 compile guard in reify-compiler (task γ). Per PRD D6: one code, two
    // emission sites. Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug
    // derives are already covered by `diagnostic_code_derives` above; only the
    // variant-specific round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::MechanismNonDrivingJoint` round-trips through
    /// `Diagnostic::error(...).with_code(...)`.
    /// Shape mirrors `diagnostic_code_unresolved_name_with_code_round_trips`
    /// (which targets a different variant); a future enum reorganisation that
    /// drops `MechanismNonDrivingJoint` is caught here.
    #[test]
    fn diagnostic_code_mechanism_nondriving_joint_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("x").with_code(DiagnosticCode::MechanismNonDrivingJoint);
        assert_eq!(d.code, Some(DiagnosticCode::MechanismNonDrivingJoint));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::MechanismNonDrivingJoint`
    /// serializes as `"MechanismNonDrivingJoint"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_mechanism_nondriving_joint_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::MechanismNonDrivingJoint).unwrap();
        assert_eq!(s, "\"MechanismNonDrivingJoint\"");
    }

    /// `DiagnosticInfo.has_location` round-trips through serde:
    /// (a) `has_location: false` serializes to JSON key `"has_location"` with value `false`
    /// — the field is never skipped, always present on the wire; (b) deserializing a JSON
    /// object that omits `has_location` yields `has_location == true` — pinning the
    /// backward-compat `#[serde(default = "default_has_location")]` contract so older
    /// payloads and un-updated consumers are treated as line-tied.
    ///
    /// RED until step-5 adds the field and `default_has_location` helper to `DiagnosticInfo`.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_info_has_location_serde_wire_and_default() {
        use super::DiagnosticInfo;

        // (a) Serialize: has_location: false must produce JSON key "has_location" = false.
        let info = DiagnosticInfo {
            file_path: "test.ri".to_owned(),
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            severity: "Error".to_owned(),
            message: "test".to_owned(),
            code: None,
            has_location: false,
        };
        let v = serde_json::to_value(&info).unwrap();
        assert_eq!(
            v["has_location"],
            serde_json::Value::Bool(false),
            "has_location: false must serialize to JSON false under key 'has_location'"
        );

        // (b) Deserialize: omitting has_location from JSON must yield has_location == true
        //     (backward-compat: older payloads without the field are treated as line-tied).
        let json = serde_json::json!({
            "file_path": "test.ri",
            "line": 1,
            "column": 1,
            "end_line": 1,
            "end_column": 1,
            "severity": "Error",
            "message": "test",
            "code": null
        });
        let deserialized: DiagnosticInfo = serde_json::from_value(json).unwrap();
        assert!(
            deserialized.has_location,
            "missing `has_location` in JSON must deserialize as true (backward-compat default)"
        );
    }

    // --- OpContractViolation tests (task 4323 — E_OP_CONTRACT) ---
    // Pairs with the undef-cause sink in `crates/reify-expr/src/lib.rs` (γ push
    // sites: FunctionCall arm after `eval_builtin`, `eval_binop` after the strict
    // undef-propagation check) and the `record_eval_time_undef_causes` post-eval
    // helper in `crates/reify-eval/src/engine_eval.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::OpContractViolation` round-trips through
    /// `Diagnostic::error(...).with_code(...)` with `Severity::Error`.
    /// Shape mirrors `diagnostic_code_unresolved_name_with_code_round_trips`
    /// (which targets a different variant); a future enum reorganisation that
    /// drops `OpContractViolation` is caught here.
    ///
    /// RED: the variant does not exist → compile fail.
    /// GREEN after step-2 adds it to `DiagnosticCode`.
    #[test]
    fn diagnostic_code_op_contract_violation_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("x").with_code(DiagnosticCode::OpContractViolation);
        assert_eq!(d.code, Some(DiagnosticCode::OpContractViolation));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::OpContractViolation` serializes
    /// as `"OpContractViolation"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_op_contract_violation_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::OpContractViolation).unwrap();
        assert_eq!(s, "\"OpContractViolation\"");
    }

    // --- CtorUnknownField / CtorArity tests (task 5303 — struct-ctor-conformance ε;
    //     E_CTOR_UNKNOWN_FIELD / E_CTOR_ARITY) ---
    // Pairs with the two structural emit sites in the `StructureInstanceCtor`
    // by-name binder in `crates/reify-compiler/src/expr.rs` (the sites that
    // previously appended an unknown named arg / an over-arity positional arg
    // leniently as `__arg{i}` with no diagnostic at all).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.
    //
    // NOTE on severity: the `with_code` round-trip tests below build via
    // `Diagnostic::error(..)` purely to mirror the `OpContractViolation`
    // precedent's shape — they pin that `with_code` preserves the code and does
    // not perturb the severity it was handed. They deliberately do NOT pin the
    // severity these codes are EMITTED at: that is read from
    // `CTOR_FIELD_CONFORMANCE_SEVERITY` (`crates/reify-compiler/src/conformance/mod.rs`,
    // Warning at ε, Error at δ) and is pinned by the ε probes in
    // `crates/reify-compiler/tests/struct_ctor_field_conformance_tests.rs`, so
    // δ's one-const flip does not have to touch this file.

    /// `DiagnosticCode::CtorUnknownField` round-trips through
    /// `Diagnostic::error(...).with_code(...)`, preserving both the code and the
    /// severity it was constructed with. Catches a future enum reorganisation
    /// that DROPS the variant; a RENAME is caught by the sibling
    /// `diagnostic_code_ctor_unknown_field_serde_pascal_case`, which pins the
    /// externally-visible LSP wire identifier.
    #[test]
    fn diagnostic_code_ctor_unknown_field_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("x").with_code(DiagnosticCode::CtorUnknownField);
        assert_eq!(d.code, Some(DiagnosticCode::CtorUnknownField));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::CtorUnknownField` serializes
    /// as `"CtorUnknownField"` (PascalCase, from `rename_all = "PascalCase"`).
    ///
    /// This pins the LSP wire identifier: `crates/reify-lsp/src/convert.rs`
    /// routes `DiagnosticCode` to its LSP form through serde precisely so new
    /// variants need no registration there, which makes this string the
    /// externally-visible contract for the code.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_ctor_unknown_field_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::CtorUnknownField).unwrap();
        assert_eq!(s, "\"CtorUnknownField\"");
    }

    /// `DiagnosticCode::CtorArity` round-trips through
    /// `Diagnostic::error(...).with_code(...)`, preserving both the code and the
    /// severity it was constructed with.
    #[test]
    fn diagnostic_code_ctor_arity_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("x").with_code(DiagnosticCode::CtorArity);
        assert_eq!(d.code, Some(DiagnosticCode::CtorArity));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::CtorArity` serializes as
    /// `"CtorArity"` (PascalCase, from `rename_all = "PascalCase"`). Same LSP
    /// wire-identifier rationale as
    /// [`diagnostic_code_ctor_unknown_field_serde_pascal_case`].
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_ctor_arity_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::CtorArity).unwrap();
        assert_eq!(s, "\"CtorArity\"");
    }

    // NOTE: no "these three codes are distinct" test lives here. With the derived
    // `PartialEq` on this fieldless enum, `assert_ne!` between named variants is a
    // compile-time tautology — it cannot fail for any change that still compiles,
    // so it carries no regression signal. The property it appeared to guard (the
    // three facts one bad ctor call can carry stay SEPARATELY COUNTABLE) is
    // guarded executably by `all_three_ctor_faults_on_one_call_emit_exactly_one_
    // diagnostic_each` in `crates/reify-compiler/tests/struct_ctor_field_conformance_tests.rs`,
    // and the externally-visible identifiers are pinned by the serde tests above.

    // --- ReservedTypeName tests (task 4591 — W_RESERVED_TYPE_NAME) ---
    // Pairs with the lint pass in
    // `crates/reify-compiler/src/compile_builder/reserved_name_lint.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip test is added here.

    /// Task 4591 (step-1): `DiagnosticCode::ReservedTypeName` must exist, be
    /// distinct from `DiagnosticCode::Shadowing`, and be attachable via
    /// `Diagnostic::warning(..).with_code(..)` with the code reading back.
    ///
    /// RED until step-2 adds the variant.
    #[test]
    fn reserved_type_name_code_exists_and_attaches() {
        // Exist + distinct from a neighbouring Warning code.
        assert_ne!(DiagnosticCode::ReservedTypeName, DiagnosticCode::Shadowing);

        // Attachable via the builder; code reads back correctly.
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::ReservedTypeName);
        assert_eq!(d.code, Some(DiagnosticCode::ReservedTypeName));
    }

    // --- BareScalarType tests (task 4375 — E_BARE_SCALAR) ---
    // Pairs with the bare-Scalar guard in
    // `crates/reify-compiler/src/type_resolution.rs` (resolve_type_expr_with_aliases_kinded).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::BareScalarType` round-trips through
    /// `Diagnostic::error(...).with_code(...)` and the severity is `Severity::Error`.
    /// Shape mirrors `diagnostic_code_geometry_unbounded_with_code_round_trips`;
    /// a future enum reorganisation that drops `BareScalarType` is caught here.
    ///
    /// RED until step-2 adds the variant.
    #[test]
    fn diagnostic_code_bare_scalar_type_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error(
            "bare `Scalar` is not a valid type: write `Scalar<Q>` or a named dimension like `Length`",
        )
        .with_code(DiagnosticCode::BareScalarType);
        assert_eq!(d.code, Some(DiagnosticCode::BareScalarType));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::BareScalarType` serializes as
    /// `"BareScalarType"` (PascalCase, from `rename_all = "PascalCase"`).
    ///
    /// RED until step-2 adds the variant.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_bare_scalar_type_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::BareScalarType).unwrap();
        assert_eq!(s, "\"BareScalarType\"");
    }

    // --- TypeArgArity / TypeArgBound tests (task 4603 γ — E_TYPE_ARG_ARITY / E_TYPE_ARG_BOUND) ---
    // Pairs with `check_applied_type_arg_bounds` in
    // `crates/reify-compiler/src/type_resolution.rs` (called from
    // `phase_pending_bound_checks` in entities_phase.rs).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::TypeArgArity` round-trips through
    /// `Diagnostic::error(...).with_code(...)`.
    ///
    /// RED until step-4 adds the variant.
    #[test]
    fn diagnostic_code_type_arg_arity_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("wrong number of type arguments").with_code(DiagnosticCode::TypeArgArity);
        assert_eq!(d.code, Some(DiagnosticCode::TypeArgArity));
        assert_eq!(d.severity, Severity::Error);
    }

    /// `DiagnosticCode::TypeArgBound` round-trips through
    /// `Diagnostic::error(...).with_code(...)`.
    ///
    /// RED until step-4 adds the variant.
    #[test]
    fn diagnostic_code_type_arg_bound_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("type argument does not satisfy bound").with_code(DiagnosticCode::TypeArgBound);
        assert_eq!(d.code, Some(DiagnosticCode::TypeArgBound));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::TypeArgArity` serializes as
    /// `"TypeArgArity"` (PascalCase, from `rename_all = "PascalCase"`).
    ///
    /// RED until step-4 adds the variant.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_type_arg_arity_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::TypeArgArity).unwrap();
        assert_eq!(s, "\"TypeArgArity\"");
    }

    /// Under `feature = "serde"`, `DiagnosticCode::TypeArgBound` serializes as
    /// `"TypeArgBound"` (PascalCase, from `rename_all = "PascalCase"`).
    ///
    /// RED until step-4 adds the variant.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_type_arg_bound_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::TypeArgBound).unwrap();
        assert_eq!(s, "\"TypeArgBound\"");
    }

    // --- NonPubAliasInPubAlias tests (task 10297) ---
    // Pairs with `validate_pub_parametric_alias_def_site` case (c) in
    // `crates/reify-compiler/src/type_resolution.rs`.

    /// `DiagnosticCode::NonPubAliasInPubAlias` round-trips through
    /// `Diagnostic::error(...).with_code(...)`.
    #[test]
    fn diagnostic_code_non_pub_alias_in_pub_alias_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("pub type alias names non-pub type alias")
            .with_code(DiagnosticCode::NonPubAliasInPubAlias);
        assert_eq!(d.code, Some(DiagnosticCode::NonPubAliasInPubAlias));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::NonPubAliasInPubAlias`
    /// serializes as `"NonPubAliasInPubAlias"` (PascalCase).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_non_pub_alias_in_pub_alias_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::NonPubAliasInPubAlias).unwrap();
        assert_eq!(s, "\"NonPubAliasInPubAlias\"");
    }

    // --- TypeArgOnTrait tests (task 5049 α — E_TYPE_ARG_ON_TRAIT) ---
    // Pairs with the trait-with-args intercept arm in
    // `crates/reify-compiler/src/type_resolution.rs`
    // (`resolve_type_expr_with_aliases_kinded`, placed immediately after the 4603
    // structure-with-args arm and before simple-name resolution).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::TypeArgOnTrait` round-trips through
    /// `Diagnostic::error(...).with_code(...)`.
    ///
    /// RED until step-2 adds the variant.
    #[test]
    fn diagnostic_code_type_arg_on_trait_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("trait does not accept type arguments")
            .with_code(DiagnosticCode::TypeArgOnTrait);
        assert_eq!(d.code, Some(DiagnosticCode::TypeArgOnTrait));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::TypeArgOnTrait` serializes as
    /// `"TypeArgOnTrait"` (PascalCase, from `rename_all = "PascalCase"`).
    ///
    /// RED until step-2 adds the variant.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_type_arg_on_trait_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::TypeArgOnTrait).unwrap();
        assert_eq!(s, "\"TypeArgOnTrait\"");
    }

    // --- TopologyCorrespondenceDropped tests (task 4545 — W_TOPOLOGY_CORRESPONDENCE_DROPPED) ---
    // Pairs with TopologyCorrespondenceDropTally in
    // `crates/reify-eval/src/engine_build.rs` (wired in execute_realization_ops).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::TopologyCorrespondenceDropped` round-trips through
    /// `Diagnostic::warning(...).with_code(...)`, carrying both the expected
    /// `Severity::Warning` and `Some(DiagnosticCode::TopologyCorrespondenceDropped)`.
    /// Pins builder mechanics and variant existence only — `.with_code()`
    /// never touches severity, so this is NOT a claim about the production
    /// emit site's severity. The production emitter
    /// (`TopologyCorrespondenceDropTally::flush`) uses `Diagnostic::info` as
    /// of task #5196 (was `Diagnostic::warning` under task #4545); see the
    /// sibling round-trip test below.
    #[test]
    fn diagnostic_code_topology_correspondence_dropped_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::warning("x")
            .with_code(DiagnosticCode::TopologyCorrespondenceDropped);
        assert_eq!(d.severity, Severity::Warning);
        assert_eq!(
            d.code,
            Some(DiagnosticCode::TopologyCorrespondenceDropped)
        );
    }

    /// Production emit-site contract (task #5196):
    /// `TopologyCorrespondenceDropTally::flush` constructs via
    /// `Diagnostic::info(...).with_code(...)`, so the code must round-trip
    /// under `Severity::Info` as well — `.with_code()` is independent of
    /// which severity constructor built the `Diagnostic`.
    #[test]
    fn diagnostic_code_topology_correspondence_dropped_with_code_round_trips_at_info() {
        use super::Severity;
        let d = Diagnostic::info("x")
            .with_code(DiagnosticCode::TopologyCorrespondenceDropped);
        assert_eq!(d.severity, Severity::Info);
        assert_eq!(
            d.code,
            Some(DiagnosticCode::TopologyCorrespondenceDropped)
        );
    }

    /// Under `feature = "serde"`, `DiagnosticCode::TopologyCorrespondenceDropped`
    /// serializes as `"TopologyCorrespondenceDropped"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_topology_correspondence_dropped_serde_pascal_case() {
        let s =
            serde_json::to_string(&DiagnosticCode::TopologyCorrespondenceDropped).unwrap();
        assert_eq!(s, "\"TopologyCorrespondenceDropped\"");
    }

    /// Task 3584 θ (step-1/step-2): `ProgressiveInvariantViolated` (W_PROGRESSIVE_INVARIANT_VIOLATED)
    /// must exist, be distinct from an existing W_* code (`ReservedTypeName`), and be attachable
    /// via `Diagnostic::warning(..).with_code(..)` — reads back `code == Some(...)` and
    /// `severity == Severity::Warning`.
    ///
    /// RED until step-2 adds the `ProgressiveInvariantViolated` variant to `DiagnosticCode`.
    #[test]
    fn progressive_invariant_violated_code_exists_and_attaches() {
        use super::Severity;

        // Exists + distinct from another W_* code.
        assert_ne!(
            DiagnosticCode::ProgressiveInvariantViolated,
            DiagnosticCode::ReservedTypeName,
        );

        // Attachable via the warning builder; code and severity read back.
        let diag = Diagnostic::warning(
            "node 'value cell Bracket.width' wrote Freshness::Intermediate without the PROGRESSIVE trait",
        )
        .with_code(DiagnosticCode::ProgressiveInvariantViolated);
        assert_eq!(diag.code, Some(DiagnosticCode::ProgressiveInvariantViolated));
        assert_eq!(diag.severity, Severity::Warning);
    }

    /// Task 2992 step-1 (RED): `hex_wedge_mesh_diagnostic` with `Promoted{hex_count:4,
    /// wedge_count:2}` and `require_hex_wedge=false` must emit `Severity::Info`,
    /// `code==Some(DiagnosticCode::HexWedgePromoted)`, and
    /// `message=="Body B1 meshed as 4 hex / 2 wedge"`.
    ///
    /// Additionally, the same outcome with `require_hex_wedge=true` must STILL be
    /// `Severity::Info` (success is never upgraded regardless of the require flag).
    ///
    /// RED until step-2 adds `DiagnosticCode::HexWedgePromoted`, `HexWedgeMeshOutcome`,
    /// and `hex_wedge_mesh_diagnostic`.
    #[test]
    fn hex_wedge_promoted_emits_info_with_code_and_count_message() {
        use super::{HexWedgeMeshOutcome, Severity, hex_wedge_mesh_diagnostic};

        let outcome = HexWedgeMeshOutcome::Promoted { hex_count: 4, wedge_count: 2 };

        // require_hex_wedge=false: Info + correct code + exact message
        let d = hex_wedge_mesh_diagnostic(&outcome, false, "B1");
        assert_eq!(d.severity, Severity::Info);
        assert_eq!(d.code, Some(DiagnosticCode::HexWedgePromoted));
        assert_eq!(d.message, "Body B1 meshed as 4 hex / 2 wedge");

        // require_hex_wedge=true: success is NEVER upgraded — still Info
        let d2 = hex_wedge_mesh_diagnostic(&outcome, true, "B1");
        assert_eq!(d2.severity, Severity::Info);
        assert_eq!(d2.code, Some(DiagnosticCode::HexWedgePromoted));

        // Degenerate case: zero hex and zero wedge counts — doc explicitly
        // allows this; confirm message formats sensibly and severity stays Info.
        let zero_outcome = HexWedgeMeshOutcome::Promoted { hex_count: 0, wedge_count: 0 };
        let d3 = hex_wedge_mesh_diagnostic(&zero_outcome, false, "B2");
        assert_eq!(d3.severity, Severity::Info);
        assert_eq!(d3.code, Some(DiagnosticCode::HexWedgePromoted));
        assert_eq!(d3.message, "Body B2 meshed as 0 hex / 0 wedge");
    }

    /// Task 2992 step-3 (RED→GREEN): the three genuine fall-back causes default
    /// to `Severity::Info` with distinct diagnostic codes, and each message
    /// contains the body label.
    ///
    /// Verifies that with `require_hex_wedge=false`:
    /// - `PhaseAFinishingOps` → `Info` + `HexWedgePhaseAFinishingOps` + message ∋ "B1"
    /// - `InvalidSweepGeometry` → `Info` + `HexWedgeInvalidSweepGeometry` + message ∋ "B1"
    /// - `Mesh2dFailure` → `Info` + `HexWedge2dMeshFailure` + message ∋ "B1"
    ///
    /// RED until step-4 adds these three variants to `HexWedgeMeshOutcome` and their
    /// arms to `hex_wedge_mesh_diagnostic`.
    #[test]
    fn hex_wedge_fallback_causes_default_to_info_with_distinct_codes() {
        use super::{HexWedgeMeshOutcome, Severity, hex_wedge_mesh_diagnostic};

        // The durable contract is the distinct DiagnosticCode per arm; the
        // body-label check ensures the message references the body being meshed.
        // Prose-substring pinning is intentionally omitted — the code assertions
        // already distinguish the arms, and wording changes should not break tests.
        let cases = [
            (HexWedgeMeshOutcome::PhaseAFinishingOps, DiagnosticCode::HexWedgePhaseAFinishingOps),
            (
                HexWedgeMeshOutcome::InvalidSweepGeometry,
                DiagnosticCode::HexWedgeInvalidSweepGeometry,
            ),
            (HexWedgeMeshOutcome::Mesh2dFailure, DiagnosticCode::HexWedge2dMeshFailure),
        ];

        for (outcome, expected_code) in &cases {
            let d = hex_wedge_mesh_diagnostic(outcome, false, "B1");
            assert_eq!(d.severity, Severity::Info, "expected Info for {expected_code:?}");
            assert_eq!(d.code, Some(*expected_code), "wrong code for {expected_code:?}");
            assert!(
                d.message.contains("B1"),
                "message should mention body label 'B1', got: {:?}",
                d.message
            );
        }

        // All three codes must be distinct.
        assert_ne!(
            DiagnosticCode::HexWedgePhaseAFinishingOps,
            DiagnosticCode::HexWedgeInvalidSweepGeometry
        );
        assert_ne!(
            DiagnosticCode::HexWedgeInvalidSweepGeometry,
            DiagnosticCode::HexWedge2dMeshFailure
        );
        assert_ne!(
            DiagnosticCode::HexWedgePhaseAFinishingOps,
            DiagnosticCode::HexWedge2dMeshFailure
        );
    }

    /// Task 2992 step-5 (RED→GREEN): `require_hex_wedge=true` upgrades all three
    /// genuine fall-back causes from `Info` to `Error`.
    ///
    /// Verifies that the `DiagnosticCode` is **unchanged** (same variant as the
    /// Info path) and that the message is also unchanged, so downstream tooling
    /// can match the cause independent of severity.
    ///
    /// RED until step-6 implements the severity-selection rule in
    /// `hex_wedge_mesh_diagnostic`.
    #[test]
    fn hex_wedge_require_hex_wedge_upgrades_fallbacks_to_error() {
        use super::{HexWedgeMeshOutcome, Severity, hex_wedge_mesh_diagnostic};

        let cases = [
            (
                HexWedgeMeshOutcome::PhaseAFinishingOps,
                DiagnosticCode::HexWedgePhaseAFinishingOps,
            ),
            (
                HexWedgeMeshOutcome::InvalidSweepGeometry,
                DiagnosticCode::HexWedgeInvalidSweepGeometry,
            ),
            (
                HexWedgeMeshOutcome::Mesh2dFailure,
                DiagnosticCode::HexWedge2dMeshFailure,
            ),
        ];

        for (outcome, expected_code) in &cases {
            // require_hex_wedge=false baseline
            let info_d = hex_wedge_mesh_diagnostic(outcome, false, "B1");
            // require_hex_wedge=true must upgrade to Error
            let err_d = hex_wedge_mesh_diagnostic(outcome, true, "B1");

            assert_eq!(
                err_d.severity,
                Severity::Error,
                "expected Error with require_hex_wedge=true for {expected_code:?}"
            );
            // Code is preserved across the severity upgrade.
            assert_eq!(
                err_d.code,
                Some(*expected_code),
                "code must be unchanged for {expected_code:?}"
            );
            // Message is unchanged.
            assert_eq!(
                err_d.message, info_d.message,
                "message must be unchanged across severity upgrade for {expected_code:?}"
            );
        }
    }

    /// Task 2992 step-7 (RED→GREEN): `ForceTet` emits `Severity::Info` with the
    /// `HexWedgeForceTet` code.
    ///
    /// The PRD "debug / debug (no upgrade)" rule means `ForceTet` is
    /// upgrade-exempt: `require_hex_wedge=true` may not legally co-occur with a
    /// `ForceTet` outcome (the stdlib enforces `!(force_tet && require_hex_wedge)`
    /// and `hex_wedge_mesh_diagnostic` has a `debug_assert!` to catch violations
    /// at the call boundary), so the upgrade path is guarded rather than tested.
    ///
    /// Also verifies the `HexWedgeForceTet` code is distinct from the
    /// fall-back codes and from `HexWedgePromoted`.
    ///
    /// RED until step-8 adds `HexWedgeForceTet`, the `ForceTet` variant, and
    /// its arm in `hex_wedge_mesh_diagnostic`.
    #[test]
    fn hex_wedge_force_tet_is_info_and_upgrade_exempt() {
        use super::{HexWedgeMeshOutcome, Severity, hex_wedge_mesh_diagnostic};

        let outcome = HexWedgeMeshOutcome::ForceTet;

        // The only valid call: force_tet and require_hex_wedge are mutually exclusive
        // by stdlib constraint, so require_hex_wedge must always be false here.
        // hex_wedge_mesh_diagnostic has a debug_assert! that catches violations.
        let d = hex_wedge_mesh_diagnostic(&outcome, false, "B1");
        assert_eq!(d.severity, Severity::Info);
        assert_eq!(d.code, Some(DiagnosticCode::HexWedgeForceTet));

        // Distinct from other HexWedge* codes.
        assert_ne!(DiagnosticCode::HexWedgeForceTet, DiagnosticCode::HexWedgePromoted);
        assert_ne!(
            DiagnosticCode::HexWedgeForceTet,
            DiagnosticCode::HexWedgePhaseAFinishingOps
        );
        assert_ne!(
            DiagnosticCode::HexWedgeForceTet,
            DiagnosticCode::HexWedgeInvalidSweepGeometry
        );
        assert_ne!(DiagnosticCode::HexWedgeForceTet, DiagnosticCode::HexWedge2dMeshFailure);
    }

    /// Task 2992 amendment: pin the `debug_assert!` invariant guard in
    /// `hex_wedge_mesh_diagnostic` that prevents a `ForceTet` outcome from being
    /// paired with `require_hex_wedge=true`.
    ///
    /// Runs only in debug builds (`cfg(debug_assertions)`), where `debug_assert!`
    /// fires.  This ensures a future refactor that weakens or removes the guard is
    /// caught by the test suite rather than silently regressing.
    ///
    /// The valid `require_hex_wedge=false` path (the only legal call when
    /// `force_tet=true`) is covered by `hex_wedge_force_tet_is_info_and_upgrade_exempt`.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "force_tet and require_hex_wedge are mutually exclusive")]
    fn hex_wedge_force_tet_with_require_hex_wedge_panics_in_debug() {
        use super::{HexWedgeMeshOutcome, hex_wedge_mesh_diagnostic};
        // ForceTet + require_hex_wedge=true violates the stdlib constraint
        // !(force_tet && require_hex_wedge); the debug_assert! must catch this.
        hex_wedge_mesh_diagnostic(&HexWedgeMeshOutcome::ForceTet, true, "B1");
    }

    /// Task 2992 step-9 (RED→GREEN): the `PhaseAFinishingOps` diagnostic message
    /// must contain the substring `"Phase B"`, pinning the PRD's requirement that
    /// the post-sweep-modifications fall-back notes that Phase B (PRD task #14,
    /// axial-finishing operations) will eventually handle this case.
    ///
    /// Only the `Info` path (`require_hex_wedge=false`) is asserted here, because
    /// `hex_wedge_require_hex_wedge_upgrades_fallbacks_to_error` already verifies
    /// that the `Error` path uses an identical message string.  Checking both paths
    /// against `"Phase B"` would pin the same prose twice, making innocuous wording
    /// changes break two tests instead of one without adding coverage.
    ///
    /// RED until step-10 finalizes the `PhaseAFinishingOps` message wording.
    #[test]
    fn hex_wedge_phase_a_message_mentions_phase_b() {
        use super::{HexWedgeMeshOutcome, hex_wedge_mesh_diagnostic};

        let outcome = HexWedgeMeshOutcome::PhaseAFinishingOps;

        // Verify on the Info path only — message equality across severity levels is
        // already covered by hex_wedge_require_hex_wedge_upgrades_fallbacks_to_error.
        let info_d = hex_wedge_mesh_diagnostic(&outcome, false, "B1");
        assert!(
            info_d.message.contains("Phase B"),
            "PhaseAFinishingOps message must mention 'Phase B', got: {:?}",
            info_d.message
        );
    }

    // --- TypeUndetermined tests (task #4703 δ) ---
    // Pairs with the FunctionCall arg-pushdown producer in
    // `crates/reify-compiler/src/expr.rs` (argument-position empty-collection-literal
    // whose parameter element is an unbound function type-parameter).

    /// `DiagnosticCode::TypeUndetermined` round-trips through
    /// `Diagnostic::error(...).with_code(...)` (mirrors the GeometryUnbounded shape
    /// so a future enum reorganisation that drops it is caught here).
    #[test]
    fn diagnostic_code_type_undetermined_with_code_round_trips() {
        let d = Diagnostic::error("x").with_code(DiagnosticCode::TypeUndetermined);
        assert_eq!(d.code, Some(DiagnosticCode::TypeUndetermined));
        // Debug repr is cosmetic and locked by derive; the serde test below covers
        // the externally-visible wire contract ("TypeUndetermined").
    }

    /// Under `feature = "serde"`, `DiagnosticCode::TypeUndetermined` serializes as
    /// `"TypeUndetermined"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_type_undetermined_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::TypeUndetermined).unwrap();
        assert_eq!(s, "\"TypeUndetermined\"");
    }

    // --- PrivMemberAccess tests (task #3978 δ — E_PRIV_MEMBER_ACCESS) ---
    // Pairs with the external StructureRef member-access enforcement in
    // `crates/reify-compiler/src/expr.rs` (priv-member visibility, Slice C).
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::PrivMemberAccess` round-trips through
    /// `Diagnostic::error(...).with_code(...)` carrying both the expected
    /// `Severity::Error` and `Some(DiagnosticCode::PrivMemberAccess)`.
    /// Pins the error-severity contract for E_PRIV_MEMBER_ACCESS.
    #[test]
    fn priv_member_access_diagnostic_code_is_constructible() {
        use super::Severity;
        let d = Diagnostic::error("E_PRIV_MEMBER_ACCESS: member 'p' of structure 'Motor' is private")
            .with_code(DiagnosticCode::PrivMemberAccess);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, Some(DiagnosticCode::PrivMemberAccess));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::PrivMemberAccess`
    /// serializes as `"PrivMemberAccess"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_priv_member_access_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::PrivMemberAccess).unwrap();
        assert_eq!(s, "\"PrivMemberAccess\"");
    }

    // --- PrivRedundant tests (task #3978 δ — E_PRIV_REDUNDANT) ---
    // Pairs with `crates/reify-compiler/src/compile_builder/priv_redundant_lint.rs`
    // (recursive lint pass flagging `priv let` / `priv constraint`).
    // Variant-agnostic derives covered by `diagnostic_code_derives` above.

    /// `DiagnosticCode::PrivRedundant` round-trips through
    /// `Diagnostic::error(...).with_code(...)` carrying both the expected
    /// `Severity::Error` and `Some(DiagnosticCode::PrivRedundant)`.
    /// Pins the error-severity contract for E_PRIV_REDUNDANT.
    #[test]
    fn priv_redundant_diagnostic_code_is_constructible() {
        use super::Severity;
        let d = Diagnostic::error("E_PRIV_REDUNDANT: 'priv' is not valid on let/constraint members")
            .with_code(DiagnosticCode::PrivRedundant);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, Some(DiagnosticCode::PrivRedundant));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::PrivRedundant`
    /// serializes as `"PrivRedundant"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_priv_redundant_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::PrivRedundant).unwrap();
        assert_eq!(s, "\"PrivRedundant\"");
    }

    // --- SubbodyObjectiveIgnored tests (task 4823 — W_SUBBODY_OBJECTIVE_IGNORED) ---
    // Pairs with the MemberDecl::Sub arm in `crates/reify-compiler/src/entity.rs`.
    // Emitted when a sub's specialization body (sub.body) contains a minimize/maximize
    // decl whose per-occurrence objective is currently ignored.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::SubbodyObjectiveIgnored` round-trips through
    /// `Diagnostic::warning(...).with_code(...)`.
    /// Shape mirrors `diagnostic_code_scope_coupling_with_code_round_trips`.
    /// A future enum reorganisation that drops `SubbodyObjectiveIgnored` is caught here.
    /// The serde wire-format is independently pinned by
    /// `diagnostic_code_subbody_objective_ignored_serde_pascal_case` below.
    #[test]
    fn diagnostic_code_subbody_objective_ignored_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::SubbodyObjectiveIgnored);
        assert_eq!(d.code, Some(DiagnosticCode::SubbodyObjectiveIgnored));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::SubbodyObjectiveIgnored` serializes as
    /// `"SubbodyObjectiveIgnored"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_subbody_objective_ignored_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::SubbodyObjectiveIgnored).unwrap();
        assert_eq!(s, "\"SubbodyObjectiveIgnored\"");
    }

    // --- SolverOptimalityUnproven tests (task #4804 — W_SOLVER_OPTIMALITY_UNPROVEN) ---
    // Origin: reify-eval engine objective-solve path (engine_eval.rs).
    // Emitted as Severity::Warning when an objective solve returns
    // OptimalityStatus::BestFound with an iteration-limit reason.

    /// `DiagnosticCode::SolverOptimalityUnproven` round-trips through
    /// `Diagnostic::warning(...).with_code(...)` and the severity is `Warning`.
    /// Shape mirrors `diagnostic_code_subbody_objective_ignored_with_code_round_trips`.
    /// A future enum reorganisation that drops `SolverOptimalityUnproven` is caught here.
    #[test]
    fn diagnostic_code_solver_optimality_unproven_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::SolverOptimalityUnproven);
        assert_eq!(d.code, Some(DiagnosticCode::SolverOptimalityUnproven));
        assert_eq!(d.severity, Severity::Warning);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::SolverOptimalityUnproven` serializes as
    /// `"SolverOptimalityUnproven"` (PascalCase, from `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_solver_optimality_unproven_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::SolverOptimalityUnproven).unwrap();
        assert_eq!(s, "\"SolverOptimalityUnproven\"");
    }

    // --- Underdetermined tests (task κ #4019 — W_UNDERDETERMINED, PRD §3.6/§10.2, B10) ---
    // Pairs with `detect_underdetermined` in `crates/reify-eval/src/engine_eval.rs`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::Underdetermined` round-trips through
    /// `Diagnostic::warning(...).with_code(...)`.
    /// Shape mirrors `diagnostic_code_scope_coupling_with_code_round_trips`.
    /// A future enum reorganisation that drops `Underdetermined` is caught here.
    /// The serde wire-format is independently pinned by
    /// `diagnostic_code_underdetermined_serde_pascal_case` below.
    ///
    /// RED until step-2 adds the variant.
    #[test]
    fn diagnostic_code_underdetermined_with_code_round_trips() {
        let d = Diagnostic::warning("x").with_code(DiagnosticCode::Underdetermined);
        assert_eq!(d.code, Some(DiagnosticCode::Underdetermined));
    }

    /// Under `feature = "serde"`, `DiagnosticCode::Underdetermined` serializes as
    /// `"Underdetermined"` (PascalCase, from `rename_all = "PascalCase"`).
    ///
    /// RED until step-2 adds the variant.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_underdetermined_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::Underdetermined).unwrap();
        assert_eq!(s, "\"Underdetermined\"");
    }

    // --- EnumTypeArgConflict tests (task γ #4031 — E_ENUM_TYPE_ARG_CONFLICT) ---
    // Pairs with the payload-driven type-argument inference conflict pass in
    // `crates/reify-compiler/src/variant_construct.rs::compile_variant_construct`.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here (mirrors the
    // `diagnostic_code_mechanism_nondriving_joint_*` pattern above).

    /// `DiagnosticCode::EnumTypeArgConflict` round-trips through
    /// `Diagnostic::error(...).with_code(...)` with `Severity::Error`.
    /// Shape mirrors `diagnostic_code_mechanism_nondriving_joint_with_code_round_trips`;
    /// a future enum reorganisation that drops `EnumTypeArgConflict` is caught here.
    #[test]
    fn diagnostic_code_enum_type_arg_conflict_with_code_round_trips() {
        use super::Severity;
        let d = Diagnostic::error("x").with_code(DiagnosticCode::EnumTypeArgConflict);
        assert_eq!(d.code, Some(DiagnosticCode::EnumTypeArgConflict));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::EnumTypeArgConflict`
    /// serializes as `"EnumTypeArgConflict"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_enum_type_arg_conflict_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::EnumTypeArgConflict).unwrap();
        assert_eq!(s, "\"EnumTypeArgConflict\"");
    }

    // --- RepresentationBoundUnenforcedOnExport tests (task eta #6170 —
    //     E_REPR_BOUND_UNENFORCED_ON_EXPORT) ---
    // Pairs with the export refusal built by
    // `crates/reify-eval/src/tolerance_combine.rs::unenforced_representation_bound_diagnostic`
    // and emitted from both `reify build -o <file>` and
    // `Engine::build_outputs_with_result`.
    //
    // Only the serde WIRE FORMAT is pinned here, because it is the only property
    // of this variant that lives in this crate: `rename_all = "PascalCase"` makes
    // the emitted string a compatibility surface for downstream consumers, and
    // nothing else in reify-core observes the variant.
    //
    // Deliberately NOT tested here: a `Diagnostic::error(..).with_code(..)`
    // round-trip. It would exercise the generic constructor and builder — whose
    // behaviour is variant-agnostic and already covered by
    // `diagnostic_code_derives` and the sibling code tests above — while
    // asserting nothing specific to this variant. The contract that actually
    // matters (the REFUSAL carries this code at `Severity::Error`, which is what
    // `cmd_build`'s existing `any(|d| d.severity == Severity::Error)` exit gate
    // keys on) is pinned where the refusal is BUILT and USED:
    // `tolerance_combine::tests::unenforced_representation_bound_diagnostic_returns_error_for_direct_bound`,
    // the `engine_build` Mode-B tests, and the CLI integration tests in
    // `cli_representation_within.rs`.

    /// Under `feature = "serde"`,
    /// `DiagnosticCode::RepresentationBoundUnenforcedOnExport` serializes as
    /// `"RepresentationBoundUnenforcedOnExport"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_representation_bound_unenforced_on_export_serde_pascal_case() {
        let s =
            serde_json::to_string(&DiagnosticCode::RepresentationBoundUnenforcedOnExport).unwrap();
        assert_eq!(s, "\"RepresentationBoundUnenforcedOnExport\"");
    }

    // --- NoMatchingOverload tests (task 5476 — E_NO_MATCHING_OVERLOAD) ---
    // Pairs with the `OverloadResolution::NoMatch` poison-literal arm in
    // `crates/reify-compiler/src/expr.rs`. PRD
    // `docs/prds/v0_6/placeholder-type-eradication-ratchet.md` §3.3 / INV-SF-6.
    // Variant-agnostic Copy/Clone/PartialEq/Eq/Hash/Debug derives are already
    // covered by `diagnostic_code_derives` above; only the variant-specific
    // round-trip and serde wire-format tests are added here.

    /// `DiagnosticCode::NoMatchingOverload` round-trips through
    /// `Diagnostic::error(...).with_code(...)` at `Severity::Error` — pinning the
    /// documented-only `E_*` → Error convention, which is otherwise unenforced.
    /// Also asserts the variant is distinct from `SelectorKindMismatch`, the code
    /// the NoMatch arm must never clobber (task 4581 / esc-4120-17 BT1↔BT6 code
    /// uniformity). Shape mirrors
    /// `diagnostic_code_mechanism_nondriving_joint_with_code_round_trips`; a future
    /// enum reorganisation that drops `NoMatchingOverload` is caught here.
    #[test]
    fn diagnostic_code_no_matching_overload_with_code_round_trips() {
        use super::Severity;
        assert_ne!(
            DiagnosticCode::NoMatchingOverload,
            DiagnosticCode::SelectorKindMismatch,
            "NoMatchingOverload must be a distinct variant from SelectorKindMismatch — \
             the NoMatch arm keeps SelectorKindMismatch on the selector-kind branch"
        );
        let d = Diagnostic::error("x").with_code(DiagnosticCode::NoMatchingOverload);
        assert_eq!(d.code, Some(DiagnosticCode::NoMatchingOverload));
        assert_eq!(d.severity, Severity::Error);
    }

    /// Under `feature = "serde"`, `DiagnosticCode::NoMatchingOverload`
    /// serializes as `"NoMatchingOverload"` (PascalCase, from
    /// `rename_all = "PascalCase"`).
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostic_code_no_matching_overload_serde_pascal_case() {
        let s = serde_json::to_string(&DiagnosticCode::NoMatchingOverload).unwrap();
        assert_eq!(s, "\"NoMatchingOverload\"");
    }
}

/// A diagnostic (error/warning) projected to human-readable line/column positions.
///
/// This is a presentation type — it holds 1-based `line`/`column` positions
/// derived from `SourceSpan` byte-offsets via `byte_offset_to_line_col`.
/// It lives in reify-types (not reify-mcp) so that the engine layer can produce
/// it without importing from the MCP adapter layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DiagnosticInfo {
    pub file_path: String,
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub severity: String,
    pub message: String,
    pub code: Option<String>,
    /// Whether this diagnostic carries a real, line-tied source span.
    ///
    /// `true` means the `line`/`column`/`end_line`/`end_column` fields reflect an
    /// actual span from the compiled source (a first `Diagnostic::labels` entry
    /// whose span is not [`SourceSpan::prelude`]).
    /// `false` means the positions are synthetic (hardcoded 1/1/1/1) and do NOT
    /// point at a meaningful source location — e.g. module-level hot-reload staleness
    /// errors where no span is available, or a diagnostic re-homed from an
    /// imported module, whose spans index that module, not this source.
    ///
    /// Consumers (β span-less render, γ span-less refusal) use this flag to avoid
    /// navigating the editor to a fake line 1 for span-less diagnostics.
    ///
    /// **Wire default:** a JSON payload that omits `has_location` deserializes as
    /// `true` (line-tied) to preserve backward compatibility with older serializers
    /// and un-updated consumers.
    #[cfg_attr(feature = "serde", serde(default = "default_has_location"))]
    pub has_location: bool,
}

/// Serde default for [`DiagnosticInfo::has_location`]: `true` (line-tied).
///
/// Returning `true` makes a JSON payload that omits `has_location` deserialize as
/// line-tied, preserving backward-compat for older serializers and un-updated consumers.
#[cfg(feature = "serde")]
fn default_has_location() -> bool {
    true
}
