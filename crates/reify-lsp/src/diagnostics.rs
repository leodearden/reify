use std::collections::HashMap;

use reify_compiler::cfg::CfgSet;
use reify_constraints::SimpleConstraintChecker;
use reify_core::{ConstraintNodeId, ContentHash, Diagnostic, DiagnosticCode, ModulePath, VersionId};
use reify_ir::{Freshness, Satisfaction};
use tower_lsp::lsp_types::{self, Url};

use crate::decl_oracle::module_name_from_uri;
use crate::convert;

mod document_compile;

/// The `fea-not-evaluated` constraint hint the pipeline appends to its diagnostics.
mod fea_hint;

use document_compile::CompiledDocument;

/// The eval/check-pass containment guard shared by both LSP production
/// entry points — see [`eval_guard`] for the hazard it contains and why it is
/// its own module.
pub(crate) mod eval_guard;

/// Persistent evaluation state maintained across edits.
///
/// Holds the Engine and last compiled module so the server can incrementally
/// update diagnostics when the source changes.
pub struct EvalState {
    engine: reify_eval::Engine,
    version_counter: u64,
    /// The last evaluated document's eval-cache key.
    last_eval_cache_key: Option<ContentHash>,
}

impl EvalState {
    /// Create a new evaluation state with SimpleConstraintChecker and no
    /// geometry kernel.
    ///
    /// This is the **EVAL-time** checker fed to `reify_eval::Engine::new` —
    /// a separate instance from the **COMPILE-time** checker that
    /// [`compute_diagnostics_with_state`] now injects into its document
    /// compile (task #6798, PRD leaf pi). The two are
    /// deliberately independent values of the same zero-sized
    /// `SimpleConstraintChecker` type: one feeds constraint-satisfaction
    /// evaluation after eval, the other feeds `auto:` candidate feasibility
    /// during compile. Collapsing them into a single shared instance would
    /// obscure that the compile-time injection is the thing task #6798
    /// changes.
    pub fn new() -> Self {
        let checker = SimpleConstraintChecker;
        Self {
            engine: reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(checker), None),
            version_counter: 0,
            last_eval_cache_key: None,
        }
    }

    /// The last evaluated document's eval-cache key, if any: its module's
    /// content hash, combined with every imported module's source for a
    /// document compiled as a program.
    pub fn last_content_hash(&self) -> Option<ContentHash> {
        self.last_eval_cache_key
    }

    /// Returns true if the engine has been initialized by a prior `eval()` or `eval_cached()` call.
    pub fn is_engine_initialized(&self) -> bool {
        self.engine.is_initialized()
    }
}

impl Default for EvalState {
    fn default() -> Self {
        Self::new()
    }
}

/// One server log line, addressed to the client rather than to a stream.
///
/// A struct rather than a `(MessageType, String)` pair or a pre-formatted
/// string so the severity stays a typed field the transport can map onto
/// `window/logMessage`'s `type`, and so a reader at a call site sees which
/// is which without counting tuple positions.
///
/// Owned, not borrowed: `crate::server::NotificationSink` is object-safe and
/// its `ClientSink` implementation moves the line into a spawned task, so
/// there is no caller frame for a borrow to outlive.
///
/// Lives with its producer rather than with its transport, and is
/// re-exported by `crate::server` for the latter: a value whose two fields
/// are a severity and a string is transport-neutral, and defining it there
/// made this module — which claims on [`DiagnosticsResult::log_messages`]
/// to know nothing about the transport — name that module anyway.
pub struct LogLine {
    pub typ: lsp_types::MessageType,
    pub message: String,
}

/// Result from the stateful diagnostics pipeline.
pub struct DiagnosticsResult {
    /// LSP diagnostics to publish.
    pub diagnostics: Vec<lsp_types::Diagnostic>,
    /// Exported geometry data (if geometry kernel is configured).
    pub geometry_output: Option<Vec<u8>>,
    /// Server log lines the pipeline produced, for the caller to route.
    ///
    /// RETURNED rather than written, so this stage stays a pure function of
    /// its inputs and knows nothing about the transport: threading a
    /// `NotificationSink` down here would make the pipeline depend on it and
    /// force every one of its in-crate test call sites to supply one, and
    /// stashing lines on [`EvalState`] would be a hidden side-channel
    /// through mutable shared state with an implicit drain point. Sitting
    /// beside `diagnostics` puts them where a reader already looks.
    ///
    /// Decisively: this leaves ONE module — `server.rs` — owning both the
    /// channel and the write-lock ordering invariant that governs when it
    /// may be used, so every log site in the server is forwarded from the
    /// same place, spelled the same way, for the same reason (task #6329).
    pub log_messages: Vec<LogLine>,
    /// None when parse errors or the eval-readiness predicate (`eval_guard::skip_reason`) stopped the pipeline.
    pub check_result: Option<reify_eval::CheckResult>,
}

impl DiagnosticsResult {
    /// The result of a pipeline that stopped before evaluating: no geometry,
    /// no log lines and no `CheckResult`, only the diagnostics collected so far.
    fn stopped(diagnostics: Vec<lsp_types::Diagnostic>) -> Self {
        Self {
            diagnostics,
            geometry_output: None,
            log_messages: Vec::new(),
            check_result: None,
        }
    }
}

/// Run the stateful parse → compile → eval → check pipeline.
///
/// Maintains a persistent Engine in EvalState across calls. On each call:
/// re-parse, re-compile, then either incremental `eval_cached` (when the
/// content hash is unchanged) or a fresh cold-start `eval` (when the content
/// changed), then `check_snapshot` for constraint results, and convert to
/// LSP diagnostics. Each of those steps is a private stage function —
/// `parse_stage`, `compile_stage`, `guard_stage`, `eval_stage`, `check_stage`,
/// then the stages that each return the diagnostics they own — and this
/// function is their sequence.
///
/// ## Compile-time checker: real `SimpleConstraintChecker`, not a stub (task #6798)
///
/// `compile_stage` compiles via `document_compile::compile_document`
/// under strict stdlib visibility: a program compile
/// (`program::compile_program_with_parsed_entry`) for a file-backed entry that
/// follows an import, `program::compile_single_file` for a file-backed one
/// that follows none, and `program::compile_detached_entry` for a document
/// with no file, with the same real `SimpleConstraintChecker` every way. That
/// matches `reify check`'s compile path (`parse_and_compile` /
/// `program::compile_program_with_parsed_entry` in
/// `crates/reify-cli/src/main.rs`) and the GUI (`compile_buffer` in
/// `gui/src-tauri/src/engine.rs`) instead of the compile-time
/// `CompileTimeIndeterminateChecker` stub. So
/// `auto:` candidate feasibility now sees the same constraint verdicts the
/// CLI does: the LSP no longer reports `E_AUTO_TYPE_PARAM_AMBIGUOUS` on a
/// constant constraint that the CLI resolves to
/// `E_AUTO_TYPE_PARAM_NO_CANDIDATE` (PRD
/// `docs/prds/v0_6/driver-contract-implementation.md` leaf pi / §5 BT8 / §12
/// premise correction 3). Cited by symbol rather than file:line, so the
/// pointers survive refactors.
///
/// This is a **compile-time change only**. The eval-time Engine built by
/// [`EvalState::new`] is untouched: still a bare
/// `Engine::new(SimpleConstraintChecker, None)`, with no
/// `register_compute_fns` / `register_compute_trampolines` call, so no
/// keystroke-time FEA/buckling/form-find solve ever runs — the Leo-ratified
/// subtraction described in the next section stands unchanged. Locked by one
/// executable contract, below in `mod tests`:
/// `fea_bearing_constraint_produces_no_false_violation_or_false_pass`, which
/// also serves as the BT8-reverse lock for this compile-time change.
///
/// The checker swap is PAIRED with an eval-skip guard. Failing `auto:`
/// candidate feasibility at compile time is exactly what leaves an
/// unsubstituted `Type::TypeParam` value cell in the graph, which panics eval
/// in debug builds (root cause owned by task **#6851**; mechanism in
/// `eval_guard::first_unrepresentable_cell`'s doc — private, so cited by name
/// rather than as an intra-doc link from this public item). Both LSP
/// production entry points — this function and
/// `AnalysisContext::from_parsed` — therefore ask `eval_guard::skip_reason`
/// after collecting the compile-stage diagnostics, skip the eval/check pass
/// when it answers `Some`, and report which cell forced the skip — to the
/// server log at both, and additionally as an editor-visible Warning at the
/// one that owns a diagnostics list, this function. The user still gets the `E_AUTO_TYPE_PARAM_*`
/// error this section is about where there is one, and the server stays
/// alive. The guard tests the graph for an unrepresentable cell,
/// NOT the diagnostics for an error: a compile error that leaves the graph
/// representable does not suppress eval, because the LSP evaluates through
/// non-fatal ones on purpose.
///
/// ## Engine posture: deliberately NO compute trampolines
///
/// `EvalState::new` builds a bare `Engine::new(SimpleConstraintChecker,
/// None)`, and this function never calls `register_compute_fns` /
/// `register_compute_trampolines` on it — no FEA/buckling/modal compute
/// trampoline is ever registered on the LSP's engine, so no keystroke-time
/// FEA/buckling/modal solve ever runs. This is the Leo-ratified posture for
/// the LSP (PRD `compute-fea-hardening.md`, INV-FEA-1 §2): keystroke-time
/// compute solves are rejected outright here, under any guard scheme — not
/// merely deferred.
///
/// Consequence: `@optimized("solver::elastic_static")` FEA-result
/// constraints (e.g. `constraint peak_stress < limit` over
/// `result.max_von_mises`) body-inline to `undef` and evaluate as
/// `Satisfaction::Indeterminate`. Because the two constraint-diagnostic
/// emitters, `check_diagnostics` and `violation_diagnostics` (both gated on
/// `entry.satisfaction == Satisfaction::Violated` — the `violated_messages`
/// skip-set construction and the span-aware ERROR emission) skip
/// `Indeterminate`, such a constraint surfaces **no violation diagnostic**
/// today — and, pending task C2's hint diagnostic, no diagnostic at all,
/// silently indistinguishable from "no constraint".
///
/// **Severity of the missing-trampoline diagnostic (task 5311):** the engine
/// surfaces its own "no registered compute trampoline (falling back to
/// body-inlining)" diagnostic for `@optimized` FEA solves at
/// `Severity::Warning`, carrying
/// `DiagnosticCode::NoRegisteredComputeTrampoline`.  The engine conditions that
/// severity on its compute registry being entirely EMPTY, and the LSP builds
/// `Engine::new(checker, None)` and never registers a trampoline, so it is
/// always on the Warning arm.  (`reify check` / `reify eval` / `reify build`
/// register the production bundle and so receive `Severity::Error`.)
///
/// That is ONLY about this fallback diagnostic.  It leaves the LSP's SEPARATE
/// `fea-not-evaluated` INFORMATION constraint hint (emitted by `fea_hint`)
/// entirely untouched, and INV-FEA-1 ratified — the two must not be conflated:
/// one reports that no trampoline was registered, the other that a constraint
/// was consequently not evaluated.
///
/// This trampoline-free posture is an executable contract locked by one
/// test (below, in `mod tests`):
/// `fea_bearing_constraint_produces_no_false_violation_or_false_pass` — also
/// the lock that task #6798's compile-time checker injection (see the section
/// above) does not disturb this posture, by observing that every
/// missing-trampoline diagnostic the engine reports is a Warning, which the
/// engine picks only when its compute registry is empty — changing this
/// posture requires updating that test intentionally.
pub fn compute_diagnostics_with_state(
    state: &mut EvalState,
    source: &str,
    uri: &Url,
) -> DiagnosticsResult {
    // Early-return on parse errors: the partial AST fed to compile/eval produces
    // misleading secondary diagnostics. Match the behaviour of
    // Engine::load_from_source's early-return on parse errors.
    let parsed = match parse_stage(source, uri) {
        Ok(parsed) => parsed,
        Err(parse_diagnostics) => return DiagnosticsResult::stopped(parse_diagnostics),
    };
    let (document, mut diagnostics) = compile_stage(&parsed, source, uri);

    // Containment (task #6851): a FAILED `auto:` resolution leaves an
    // unsubstituted `Type::TypeParam` value cell that panics eval in debug
    // builds — see `eval_guard::first_unrepresentable_cell`'s doc comment for the
    // mechanism. The compile-stage diagnostics, which are the user-visible
    // signal task #6798 is about, are already collected by `compile_stage`
    // above, so the editor still reports NoCandidate/Ambiguous; we simply never
    // feed such a graph to the engine. Same containment idiom and same reasoning
    // as the parse-error early return above: a graph we know is malformed
    // produces misleading (here: fatal) secondary results.
    //
    // Placement before `eval_stage`, the first state mutation, is LOAD-BEARING.
    // `state.version_counter` and `state.last_eval_cache_key` both stay
    // unadvanced, leaving `EvalState` exactly as it was, so the next keystroke
    // evaluates `content_unchanged` to false and takes the cold-start branch.
    // Advancing `last_eval_cache_key` here would create precisely the
    // stale-cache bug the `content_unchanged` comment in `eval_stage` warns
    // about: `eval_cached` returns empty diagnostics by construction, so a
    // module that was never evaluated would silently report none.
    if let Some(skip_warning) = guard_stage(document.module()) {
        diagnostics.push(skip_warning);
        return DiagnosticsResult::stopped(diagnostics);
    }

    let Evaluated {
        document,
        eval_diagnostics,
        mut log_messages,
    } = eval_stage(state, document);
    let Checked {
        check_result,
        eval_diagnostics,
        log_messages: check_log_messages,
    } = check_stage(&mut state.engine, document.module(), eval_diagnostics);
    log_messages.extend(check_log_messages);

    diagnostics.extend(check_diagnostics(&check_result, source, uri));
    diagnostics.extend(eval_time_diagnostics(&eval_diagnostics, source, uri));
    diagnostics.extend(violation_diagnostics(&check_result, &document, source));
    diagnostics.extend(fea_hint::fea_not_evaluated_hints(
        &state.engine,
        &document,
        &check_result,
        source,
    ));
    diagnostics.extend(freshness_diagnostics(&state.engine, &document, source));

    // Record the eval-cache key so the next call can choose incremental vs cold-start.
    state.last_eval_cache_key = Some(document.eval_cache_key());

    DiagnosticsResult {
        diagnostics,
        geometry_output: None,
        log_messages,
        check_result: Some(check_result),
    }
}

/// Parse `source`, prelude-aware so stdlib enum references like
/// `CorrosionClass.C5` disambiguate to `EnumAccess` rather than `MemberAccess`;
/// pairs with [`compile_stage`]. See task 2525.
///
/// `Err` carries the converted parse errors when there are any.
fn parse_stage(
    source: &str,
    uri: &Url,
) -> Result<reify_ast::ParsedModule, Vec<lsp_types::Diagnostic>> {
    let module_name = module_name_from_uri(uri);
    let parsed = reify_compiler::parse_with_stdlib(source, ModulePath::single(module_name));
    if parsed.errors.is_empty() {
        Ok(parsed)
    } else {
        Err(parsed
            .errors
            .iter()
            .map(|err| convert::convert_parse_error(err, source, uri))
            .collect())
    }
}

/// Compile `parsed` with the real checker (task #6798, PRD leaf pi) — see
/// [`compute_diagnostics_with_state`]'s "## Compile-time checker" doc section
/// for the full rationale — and convert the compile diagnostics.
fn compile_stage(
    parsed: &reify_ast::ParsedModule,
    source: &str,
    uri: &Url,
) -> (CompiledDocument, Vec<lsp_types::Diagnostic>) {
    let document = document_compile::compile_document(parsed, source, uri, &CfgSet::host_default());
    let diagnostics = document
        .module()
        .diagnostics
        .iter()
        .map(|diag| convert::convert_diagnostic(diag, source, uri))
        .collect();
    (document, diagnostics)
}

/// The editor-visible Warning for a document the eval guard skips, if any.
///
/// Observability: skipping eval silently costs the whole document its
/// eval-time diagnostics and constraint results, so say so in the
/// editor as well as the server log. `skip_reason` has already written
/// the log line (throttled); the Warning is what a user sees on
/// the shapes that carry NO compile diagnostic of their own — see
/// `SkippedEval::diagnostic`.
fn guard_stage(compiled: &reify_compiler::CompiledModule) -> Option<lsp_types::Diagnostic> {
    eval_guard::skip_reason(compiled).map(|skipped| skipped.diagnostic())
}

/// A compiled document after the engine evaluated it.
struct Evaluated {
    /// The document, loaded into the engine that evaluated it.
    document: CompiledDocument,
    /// Eval-time diagnostics captured from `eval()` / `eval_cached()`.
    eval_diagnostics: Vec<Diagnostic>,
    log_messages: Vec<LogLine>,
}

/// Evaluate `document` on `state`'s engine: incremental `eval_cached` when
/// structure is unchanged, else cold-start `eval`.
///
/// The one stage that advances `state.version_counter` and may replace
/// `state.engine`; [`check_stage`]'s full-check fallback also mutates that
/// engine. It leaves `state.last_eval_cache_key` for the caller to advance once
/// the later stages have run — see the final statement of
/// [`compute_diagnostics_with_state`].
fn eval_stage(state: &mut EvalState, document: CompiledDocument) -> Evaluated {
    state.version_counter += 1;

    // Use the incremental eval_cached path only when content is unchanged AND
    // the engine has already been initialized by a prior eval(). An uninitialized
    // engine must always take the cold-start branch regardless of last_eval_cache_key:
    // eval_cached returns empty diagnostics by construction, so routing an
    // uninitialized engine through it would silently drop eval-time errors.
    let content_unchanged = state
        .last_eval_cache_key
        .map(|key| key == document.eval_cache_key())
        .unwrap_or(false)
        && state.is_engine_initialized();

    // Observability: if the key *did* match but the engine was uninitialized,
    // that is the specific invariant violation the engine-init guard (above) was
    // added to catch — last_eval_cache_key was set without a preceding eval().
    // Log a warning in debug builds so the decoupling is not silent. Not a
    // debug_assert!: the state is reachable, if only through a panic inside
    // eval after the engine replacement below followed by the server's Mutex
    // poison recovery, and the right response is to handle it correctly
    // (which we do below) and warn.
    let log_messages: Vec<LogLine> = Vec::new();
    #[cfg(debug_assertions)]
    let log_messages: Vec<LogLine> = if state.last_eval_cache_key == Some(document.eval_cache_key())
        && !state.is_engine_initialized()
    {
        vec![LogLine {
            typ: lsp_types::MessageType::WARNING,
            message: "[reify-lsp] WARNING: eval-cache key matched but engine was uninitialized \
                      — last_eval_cache_key was set without a preceding eval(); \
                      cold-start forced to prevent silent diagnostic loss (engine-init guard)"
                .to_string(),
        }]
    } else {
        log_messages
    };

    if !content_unchanged {
        let checker = SimpleConstraintChecker;
        state.engine = reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(checker), None);
    }
    let document = document.loaded_into(&mut state.engine);
    let compiled = document.module();

    // Capture eval-time diagnostics from eval() / eval_cached().
    //
    // Both eval() and eval_cached() now emit the same diagnostic kinds:
    // circular let-binding dependencies, sub-component lookup failures,
    // param_override type/dimension mismatches, solver Infeasible / NoProgress.
    // These are NOT reflected in check_snapshot()'s CheckResult and would be
    // silently dropped without this capture. `check_stage` drops the captured
    // copy on its full-check fallback, where keeping it would double-emit them.
    let eval_diagnostics: Vec<Diagnostic> = if content_unchanged {
        state
            .engine
            .eval_cached(compiled, VersionId(state.version_counter))
            .eval_result
            .diagnostics
    } else {
        state.engine.eval(compiled).diagnostics
    };

    Evaluated {
        document,
        eval_diagnostics,
        log_messages,
    }
}

/// The constraint results of an evaluated document, with the eval-time
/// diagnostics that remain standing beside them.
struct Checked {
    check_result: reify_eval::CheckResult,
    /// The captured eval-time diagnostics, or none when the full-check
    /// fallback already carries them in `check_result`.
    eval_diagnostics: Vec<Diagnostic>,
    log_messages: Vec<LogLine>,
}

/// Check constraints from the engine's snapshot, falling back to full `check()`
/// if the snapshot is absent.
///
/// `check()` re-runs eval() internally and includes its diagnostics in
/// `CheckResult.diagnostics`, so on the fallback the independently captured
/// `eval_diagnostics` are dropped to avoid double-emission.
fn check_stage(
    engine: &mut reify_eval::Engine,
    compiled: &reify_compiler::CompiledModule,
    eval_diagnostics: Vec<Diagnostic>,
) -> Checked {
    match engine.check_snapshot(compiled) {
        Some(check_result) => Checked {
            check_result,
            eval_diagnostics,
            log_messages: Vec::new(),
        },
        None => {
            let log_line = LogLine {
                typ: lsp_types::MessageType::WARNING,
                message:
                    "[reify-lsp] check_snapshot returned None after eval, falling back to full check"
                        .to_string(),
            };
            Checked {
                check_result: engine.check(compiled),
                eval_diagnostics: Vec::new(),
                log_messages: vec![log_line],
            }
        }
    }
}

/// The check result's own diagnostics, minus the checker's constraint-violation
/// lines.
///
/// Skips constraint checker messages (formats: "constraint {id} violated" and, when
/// a label is present, "constraint {label} violated") since [`violation_diagnostics`]
/// generates span-aware versions.
///
/// When a constraint has a label (e.g. `forall@v[0]` from forall_elaborate.rs),
/// `engine_constraints::labeled_diagnostics` rewrites the message to replace the raw
/// ConstraintNodeId with the label — producing `"constraint forall@v[0] violated"`.
/// We must therefore include both the id-format AND the label-format in the filter set
/// to correctly skip those messages and avoid double-emission.
fn check_diagnostics(
    check_result: &reify_eval::CheckResult,
    source: &str,
    uri: &Url,
) -> Vec<lsp_types::Diagnostic> {
    let violated_messages: std::collections::HashSet<String> = check_result
        .constraint_results
        .iter()
        .filter(|e| e.satisfaction == Satisfaction::Violated)
        .flat_map(|e| {
            let id_msg = format!("constraint {} violated", e.id);
            let label_msg = e
                .label
                .as_deref()
                .map(|l| format!("constraint {} violated", l));
            std::iter::once(id_msg).chain(label_msg)
        })
        .collect();
    let mut diagnostics = Vec::new();
    for diag in &check_result.diagnostics {
        if !violated_messages.contains(&diag.message) {
            diagnostics.push(convert::convert_diagnostic(diag, source, uri));
        }
    }
    diagnostics
}

/// The eval-time diagnostics captured from `eval()` / `eval_cached()`, converted
/// for the editor — the merge stage.
///
/// The `eval_diagnostics_never_use_constraint_violation_format` and
/// `eval_diag_format_*` tests enforce the invariant that eval() never emits the
/// `constraint <entity>#constraint[<index>] violated` format, covering every known
/// eval-time emitter:
///
/// - circular let-binding (unfold.rs / engine_eval.rs)
/// - param_override type-kind / dimension mismatch (engine_eval.rs)
/// - sub-component lookup failure (engine_eval.rs)
/// - solver Infeasible / NoProgress (engine_eval.rs)
///
/// No *format*-based filter is applied here: if the invariant ever breaks, the
/// cluster fails loudly in CI and a maintainer must add a filter or update this
/// merge. Keeping a silent defensive filter would hide the very regression
/// the cluster is designed to detect.
///
/// Exactly one code-based exclusion applies (task 5240):
/// `DiagnosticCode::EvalCachedGuardedGroupsFallback`. Every diagnostic in the
/// list above reports a genuine USER fault. That one does not — it is an
/// internal engine note saying `eval_cached` delegated to the cold `eval()`
/// because the module carries `where`-guarded groups. The values returned are
/// the correct cold-eval ones, so nothing user-facing is wrong and nothing
/// belongs in the editor. Without this drop, every valid `.ri` file using
/// `where` — including the shipped stdlib
/// `crates/reify-compiler/stdlib/determinacy_purposes.ri` and
/// `examples/m5_guarded_enum.ri` — would show a spurious warning that
/// flickers in and out as the user types, appearing only on the keystrokes
/// that take the `content_unchanged` warm path of [`eval_stage`].
///
/// Matched by CODE, not by message substring, per this crate's
/// `fea_hint::FEA_NOT_EVALUATED_CODE` precedent: a copy-edit to the engine's
/// wording must never silently re-open the leak. Its presence on the engine
/// side is locked by
/// `crates/reify-eval/tests/harness_engine/eval_cached_guarded_groups.rs`.
fn eval_time_diagnostics(
    eval_diagnostics: &[Diagnostic],
    source: &str,
    uri: &Url,
) -> Vec<lsp_types::Diagnostic> {
    let mut diagnostics = Vec::new();
    for diag in eval_diagnostics {
        if diag.code == Some(DiagnosticCode::EvalCachedGuardedGroupsFallback) {
            continue;
        }
        diagnostics.push(convert::convert_diagnostic(diag, source, uri));
    }
    diagnostics
}

/// Explicit diagnostics for constraint violations with source spans.
///
/// Per-element forall provenance (PRD criterion 10,
/// docs/prds/forall-statement-form.md): when a constraint originates from a
/// `forall` statement, `forall_elaborate.rs` emits one `CompiledConstraint`
/// per element with `label = Some("forall@<var>[<idx>]")` (e.g. `forall@v[0]`).
/// That label propagates unchanged through
/// `ConstraintCheckEntry.label` and surfaces verbatim in the LSP diagnostic
/// message via [`constraint_violated_message`]'s `Some(label)` branch — the
/// resulting message is `"constraint violated: forall@v[<idx>]"`.  No parsing or
/// reformatting of the label is required; the index is the per-element provenance carrier.
/// Regression-lock: `forall_per_element_constraint_violation_surfaces_element_index`
/// (this file) pins this contract end-to-end.
fn violation_diagnostics(
    check_result: &reify_eval::CheckResult,
    document: &CompiledDocument,
    source: &str,
) -> Vec<lsp_types::Diagnostic> {
    let constraint_ranges: HashMap<ConstraintNodeId, lsp_types::Range> = document
        .module()
        .templates
        .iter()
        .enumerate()
        .flat_map(|(index, t)| t.constraints.iter().map(move |c| (index, c)))
        .map(|(index, c)| {
            (
                c.id.clone(),
                document.template_span_range(source, index, c.span),
            )
        })
        .collect();

    let mut diagnostics = Vec::new();
    for entry in &check_result.constraint_results {
        if entry.satisfaction == Satisfaction::Violated {
            let msg = constraint_violated_message(entry);
            let range = constraint_ranges
                .get(&entry.id)
                .copied()
                .unwrap_or_default();
            diagnostics.push(lsp_types::Diagnostic {
                range,
                severity: Some(lsp_types::DiagnosticSeverity::ERROR),
                source: Some("reify".to_string()),
                message: msg,
                ..Default::default()
            });
        }
    }
    diagnostics
}

/// Freshness diagnostics for Pending and Failed cells (arch §7.1, §9.2).
///
/// Final → no emission (success state, no diagnostic by definition).
/// Intermediate → no emission (transient progress; arch §7.2 "naturally quiets";
///   not actionable in an editor — LSP diagnostics are for states users can act on).
/// Pending → WARNING with code "computation-pending" (upstream dependency failed).
///   The message includes the chain-root cell name when known, e.g.
///   "computation pending: upstream dependency failed (because Bracket.volume failed)".
///   Falls back to the static string when pending_cause is None (bulk mark_pending
///   paths that intentionally omit a cause; see cache.rs:482-513).
/// Failed → ERROR with code "computation-failed" (this cell's computation broke).
///
/// Constraint violations are intentionally NOT emitted here — they route through
/// `Satisfaction::Violated` (arch §9.3), not `Freshness::Failed`. The separation
/// regression test `constraint_violation_does_not_produce_computation_failed` pins this.
fn freshness_diagnostics(
    engine: &reify_eval::Engine,
    document: &CompiledDocument,
    source: &str,
) -> Vec<lsp_types::Diagnostic> {
    // Iterate the compiled templates Vec directly (not a HashMap) so diagnostic
    // ordering is deterministic — same compile-defined cell order on every call.
    // Using a HashMap would yield entries in unstable order, causing flapping in
    // snapshot tests and non-deterministic output for the user.
    let mut diagnostics = Vec::new();
    for (template_index, template) in document.module().templates.iter().enumerate() {
        for vc in &template.value_cells {
            match engine.freshness(&reify_eval::cache::NodeId::Value(vc.id.clone())) {
                Freshness::Failed { error } => {
                    let range = document.template_span_range(source, template_index, vc.span);
                    diagnostics.push(lsp_types::Diagnostic {
                        range,
                        severity: Some(lsp_types::DiagnosticSeverity::ERROR),
                        code: Some(lsp_types::NumberOrString::String(
                            "computation-failed".to_string(),
                        )),
                        source: Some("reify".to_string()),
                        message: format!("computation failed: {}", error.message()),
                        ..Default::default()
                    });
                }
                Freshness::Pending { .. } => {
                    let range = document.template_span_range(source, template_index, vc.span);
                    // O(1) HashMap lookup on NodeCache::pending_cause. When the
                    // cause is present we embed it in the message so the user sees
                    // which upstream cell failed. Falls back to the historic static
                    // string when None (bulk mark_pending path, cache.rs:482-513).
                    let cause =
                        engine.pending_cause(&reify_eval::cache::NodeId::Value(vc.id.clone()));
                    let message = match cause {
                        Some(node) => format!(
                            "computation pending: upstream dependency failed (because {} failed)",
                            node
                        ),
                        None => "computation pending: upstream dependency failed".to_string(),
                    };
                    diagnostics.push(lsp_types::Diagnostic {
                        range,
                        severity: Some(lsp_types::DiagnosticSeverity::WARNING),
                        code: Some(lsp_types::NumberOrString::String(
                            "computation-pending".to_string(),
                        )),
                        source: Some("reify".to_string()),
                        message,
                        ..Default::default()
                    });
                }
                Freshness::Final | Freshness::Intermediate { .. } => {
                    // No diagnostic — Final is success, Intermediate is transient (arch §7.2).
                }
            }
        }
    }
    diagnostics
}

/// Format the span-aware "constraint violated" diagnostic message emitted
/// by [`violation_diagnostics`] for a `Satisfaction::Violated` entry.
///
/// Extracted to a shared helper (rather than inlined at the call site) so
/// that the posture-lock test
/// `fea_bearing_constraint_produces_no_false_violation_or_false_pass` (in
/// `mod tests`, below) can assert the *exact* text a false violation would
/// produce — driven from this same function — instead of a substring that
/// could silently drift out of sync with the wording here.
fn constraint_violated_message(entry: &reify_eval::ConstraintCheckEntry) -> String {
    match &entry.label {
        Some(label) => format!("constraint violated: {}", label),
        None => format!("constraint {} violated", entry.id),
    }
}

/// Shared `auto:` test fixtures and anti-vacuity guards — see
/// [`auto_type_param_fixtures`] for why they live outside this module.
#[cfg(test)]
pub(crate) mod auto_type_param_fixtures;

#[cfg(test)]
mod multi_file_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use super::fea_hint::{FEA_NOT_EVALUATED_CODE, FEA_NOT_EVALUATED_HINT};
    use crate::decl_oracle::test_fixtures::{FEA_BEARING_SRC, FEA_WITH_AUTO_PARAM_SRC, test_uri};
    use tower_lsp::lsp_types::DiagnosticSeverity;

    // Shared `auto:` fixtures + anti-vacuity guards, also imported by
    // `crate::analysis::tests` so the two entry-point test families cannot
    // drift apart.
    use super::auto_type_param_fixtures::{
        AUTO_FAIL_UNSUBSTITUTED_TYPEPARAM_SRC, BT8_CONSTANT_CONSTRAINT_SRC,
        DECLARED_ONLY_GENERIC_TYPEPARAM_SRC, EXPLICIT_GENERIC_INSTANTIATION_TYPEPARAM_SRC,
        GUARDED_GROUP_AUTO_FAIL_TYPEPARAM_SRC, NON_AUTO_COMPILE_ERROR_WITH_EVAL_DIAG_SRC,
        UNUSED_TYPEPARAM_AUTO_FAIL_WITH_EVAL_DIAGS_SRC,
        assert_auto_fail_fixture_is_newly_reachable, assert_bt8_fixture_still_diverges,
        assert_compile_clean_typeparam_fixtures_carry_no_error,
        assert_guarded_group_fixture_is_newly_reachable,
    };

    // Additional imports for the eval-diagnostics regression-lock cluster.
    use reify_test_support::MockConstraintSolver;
    use reify_core::{DiagnosticCode, DimensionVector, Severity, ValueCellId};
    use reify_ir::Value;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    /// Compile `parsed` exactly the way the LSP's SINGLE-FILE route compiles
    /// it — `program::compile_single_file(parsed, &CfgSet::host_default(),
    /// &SimpleConstraintChecker)`, strict stdlib visibility with the real
    /// checker (task #6798, PRD leaf pi) — rather than the compile-time
    /// `CompileTimeIndeterminateChecker` stub: the route of every file-backed
    /// document that follows no import.
    ///
    /// The canonical production compile is `document_compile::compile_document`,
    /// the call `compute_diagnostics_with_state` itself makes; this helper is
    /// that function's single-file arm, for a test that wants an owned
    /// `CompiledModule` or has no source text to pass it. A test that
    /// independently reproduces what `compute_diagnostics_with_state` computes
    /// internally (e.g. a `CompiledModule` for a hand-built engine or a span
    /// lookup) MUST compile through one of the two rather than calling
    /// `compile_with_stdlib` directly — a stub-compiled mirror agrees with
    /// production only by coincidence today (no fixture below carries an
    /// `auto:` clause), and would silently drift the moment one does.
    ///
    /// Do NOT use this helper in the BT8 anti-vacuity guards
    /// ([`assert_bt8_fixture_still_diverges`]), which intentionally compile
    /// both ways to prove the stub and the real checker still diverge.
    fn compile_like_production(parsed: &reify_ast::ParsedModule) -> reify_compiler::CompiledModule {
        reify_compiler::program::compile_single_file(
            parsed,
            &reify_compiler::cfg::CfgSet::host_default(),
            &SimpleConstraintChecker,
        )
    }

    /// Minimal source that references two stdlib symbols (Rigid trait, Material struct).
    /// Shared across all task-2176 stdlib-resolution tests to avoid tripling the literal.
    // Post-GHR-α (task 3603): Physical is spec-shape (geometry : Solid +
    // material : Material struct slot); the legacy flat-scalar
    // density/volume/centroid_x/y/z params were retired. Rigid refines Physical;
    // moment_of_inertia is now auto-derived (task 4229 Option A — no longer a
    // required param). Dimensioned density (7850kg/m^3) required so body_density
    // let resolves to a clean Density (avoids resolve_density_arg Warning).
    const STDLIB_PROBE_SRC: &str = r#"import std.materials.mechanical
import std.si_units
import std.structural.physical

structure S : Rigid {
    param geometry: Solid = box(10mm, 20mm, 30mm)
    param material: Material = Material(name: "steel", density: 7850kg/m^3, youngs_modulus: 200GPa)
}"#;

    #[test]
    fn valid_bracket_source_no_errors() {
        let source = reify_test_support::bracket_source();
        let diags =
            compute_diagnostics_with_state(&mut EvalState::new(), source, &test_uri()).diagnostics;
        let errors: Vec<_> = diags
            .iter()
            .filter(|d| d.severity == Some(DiagnosticSeverity::ERROR))
            .collect();
        assert!(
            errors.is_empty(),
            "valid source should produce no errors, got: {errors:?}"
        );
    }

    /// BT8 forward (task #6798, PRD `driver-contract-implementation.md` leaf
    /// pi): the LSP's diagnostics pipeline must agree with
    /// `reify check`'s real-checker verdict on a CONSTANT `auto:`
    /// constraint, not the compile-time stub's.
    ///
    /// Anti-vacuity guard first, via [`assert_bt8_fixture_still_diverges`]
    /// (shared with `analysis::tests::analysis_context_uses_real_constraint_checker`
    /// so the two forward tests' guards cannot drift apart): assert the stub
    /// and the real checker still genuinely diverge on
    /// [`BT8_CONSTANT_CONSTRAINT_SRC`] before asserting the LSP matches the
    /// real one — if a future compiler change collapses
    /// AMBIGUOUS/NO_CANDIDATE into the same verdict, this guard fails loudly
    /// instead of the LSP assertions below passing vacuously.
    #[test]
    fn lsp_constant_constraint_agrees_with_reify_check_real_checker() {
        // --- Anti-vacuity guard: the fixture must still genuinely diverge ---
        assert_bt8_fixture_still_diverges();

        let no_candidate_code = Some(lsp_types::NumberOrString::String(
            "AutoTypeParamNoCandidate".to_string(),
        ));
        let ambiguous_code = Some(lsp_types::NumberOrString::String(
            "AutoTypeParamAmbiguous".to_string(),
        ));
        let mut state = EvalState::new();
        let result =
            compute_diagnostics_with_state(&mut state, BT8_CONSTANT_CONSTRAINT_SRC, &test_uri());
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| d.code == no_candidate_code)
                && !result.diagnostics.iter().any(|d| d.code == ambiguous_code),
            "BT8 forward (compute_diagnostics_with_state): must agree with \
             `reify check`'s real-checker AutoTypeParamNoCandidate verdict \
             on a constant constraint, not the compile-time stub's \
             AutoTypeParamAmbiguous; got diagnostics: {:#?}",
            result.diagnostics
        );
    }

    /// The checker swap's OTHER user-visible consequence (task #6798, Gap-C
    /// honesty warning), uncovered by every other BT8 test in this file:
    /// injecting the real
    /// `SimpleConstraintChecker` un-gates
    /// `W_AUTO_TYPE_PARAM_CONSTRAINT_UNEVALUATED`
    /// (`crates/reify-compiler/src/auto_type_param.rs`,
    /// `emit_unevaluated_constraint_warnings`, gated on
    /// `!constraint_checker.is_compile_time_stub()`), which fires whenever
    /// an `auto:` candidate's constraint reads a cell whose default is a
    /// computed (non-literal) expression — the literal-only compile-time
    /// seeder skips such cells, so the constraint is honestly
    /// `Indeterminate` rather than silently treated as satisfied. This is
    /// already the CLI's behaviour (`SimpleConstraintChecker` is not the
    /// stub there either); the LSP simply never surfaced it before this
    /// leaf.
    ///
    /// Single candidate, deliberately NOT the BT8 AMBIGUOUS/NO_CANDIDATE
    /// shape: `derived_bound`'s default (`bore * 2.0`) is non-literal, so
    /// `derived_bound > 0.0` evaluates to `Undef` → `Indeterminate` under
    /// BOTH checkers alike (the literal-only seeder skips the cell
    /// regardless of which checker runs) — the sole candidate resolves the
    /// same way either way, so the new diagnostic under test is additive,
    /// not a stand-in for AMBIGUOUS/NO_CANDIDATE. `T` stays unused in
    /// `Bearing`'s body, matching [`BT8_CONSTANT_CONSTRAINT_SRC`]'s
    /// documented reason for avoiding the `assert_value_cell_types_representable`
    /// panic hazard.
    ///
    /// Anti-vacuity guard: assert the stub does NOT emit
    /// `AutoTypeParamConstraintUnevaluated` on this fixture (gated off by
    /// `CompileTimeIndeterminateChecker::is_compile_time_stub() == true`)
    /// before asserting that the real checker — and the LSP's diagnostics
    /// pipeline —
    /// do.
    #[test]
    fn lsp_surfaces_auto_type_param_constraint_unevaluated_warning() {
        const GAP_C_SRC: &str = r#"trait Seal {}
structure def GasketSeal : Seal { param d : Real = 2.0 }
structure def Bearing<T: Seal> {
    param bore : Real = 1.0
    let derived_bound = bore * 2.0
    constraint derived_bound > 0.0
}
structure def Assembly { sub b = Bearing<auto: Seal>() }
"#;
        let unevaluated_code = Some(lsp_types::NumberOrString::String(
            "AutoTypeParamConstraintUnevaluated".to_string(),
        ));

        // --- Anti-vacuity guard: stub must NOT emit the honesty warning ---
        let parsed = reify_compiler::parse_with_stdlib(GAP_C_SRC, ModulePath::single("test"));
        let stub = reify_compiler::compile_with_stdlib(&parsed);
        assert!(
            !stub
                .diagnostics
                .iter()
                .any(|d| d.code == Some(DiagnosticCode::AutoTypeParamConstraintUnevaluated)),
            "anti-vacuity guard: the compile-time stub must not emit \
             AutoTypeParamConstraintUnevaluated (gated on \
             !is_compile_time_stub(), which the stub fails) — if it now \
             does, this fixture no longer isolates the real-checker-only \
             behaviour and this test would pass vacuously; stub \
             diagnostics: {:#?}",
            stub.diagnostics
        );
        let real = reify_compiler::compile_with_stdlib_checked(&parsed, &SimpleConstraintChecker);
        assert!(
            real.diagnostics
                .iter()
                .any(|d| d.code == Some(DiagnosticCode::AutoTypeParamConstraintUnevaluated)),
            "anti-vacuity guard: the real checker must emit \
             AutoTypeParamConstraintUnevaluated on GAP_C_SRC — if it no \
             longer does, this fixture has stopped exercising Gap-C and \
             this test would pass vacuously; real-checker diagnostics: \
             {:#?}",
            real.diagnostics
        );

        let mut state = EvalState::new();
        let result = compute_diagnostics_with_state(&mut state, GAP_C_SRC, &test_uri());
        assert!(
            result.diagnostics.iter().any(|d| d.code == unevaluated_code),
            "BT8 amendment (compute_diagnostics_with_state): must surface \
             AutoTypeParamConstraintUnevaluated now that the real checker \
             is injected, matching `reify check`; got diagnostics: {:#?}",
            result.diagnostics
        );
    }

    /// The containment guard's NARROWNESS, pinned at the diagnostics
    /// pipeline rather than only on the predicate.
    ///
    /// The predicate-level test above proves
    /// `eval_guard::compiled_graph_has_unrepresentable_cell` answers `false` for a
    /// non-`auto:` compile error. It cannot prove the CALL SITE asks it: a
    /// future edit widening that site to `reify check`'s blanket
    /// `compiled.diagnostics.iter().any(|d| d.severity == Severity::Error)`
    /// gate would leave that test green and silently stop every eval-time
    /// diagnostic on any document carrying a compile error. This test is the
    /// wiring-level half — it goes RED on exactly that edit.
    ///
    /// Asserts BOTH halves reach the LSP output: the compile-stage
    /// `UnresolvedName` error (the LSP does not swallow it) and the eval-stage
    /// circular let-binding (the LSP evaluated THROUGH it, on purpose).
    #[test]
    fn non_auto_compile_error_still_yields_eval_diagnostics() {
        let unresolved_code = Some(lsp_types::NumberOrString::String(
            "UnresolvedName".to_string(),
        ));
        let has_compile_error =
            |diags: &[lsp_types::Diagnostic]| diags.iter().any(|d| d.code == unresolved_code);

        let mut state = EvalState::new();
        let result = compute_diagnostics_with_state(
            &mut state,
            NON_AUTO_COMPILE_ERROR_WITH_EVAL_DIAG_SRC,
            &test_uri(),
        );
        assert!(
            has_compile_error(&result.diagnostics) && !circular_let_errors(&result).is_empty(),
            "narrowness (compute_diagnostics_with_state): the live server's \
             keystroke path must keep surfacing eval-time diagnostics on a \
             document that also carries a non-`auto:` compile error. got: {:#?}",
            result.diagnostics
        );
    }

    /// The guard must not fire on a failed `auto:` resolution that is provably
    /// SAFE to evaluate — the measured OVER-FIRE of the `AutoTypeParam*`
    /// diagnostic-code proxy this guard replaced, pinned end-to-end.
    ///
    /// [`UNUSED_TYPEPARAM_AUTO_FAIL_WITH_EVAL_DIAGS_SRC`] leaves `T` UNUSED in
    /// `Bearing`'s body, so the failed resolution creates no `TypeParam`-typed
    /// value cell and there is nothing for
    /// `assert_value_cell_types_representable` to panic on. Under the code
    /// proxy the single `auto:` clause nonetheless blanked the whole
    /// document's eval pass; all three findings below were lost.
    ///
    /// Anti-vacuity: the fixture must still actually FAIL `auto:` resolution
    /// (asserted via the compile-stage `AutoTypeParamNoCandidate`), otherwise
    /// "the eval diagnostics survived" would be trivially true and this test
    /// would stop being about the guard at all.
    #[test]
    fn failed_auto_resolution_with_unused_type_param_still_yields_eval_diagnostics() {
        let no_candidate_code = Some(lsp_types::NumberOrString::String(
            "AutoTypeParamNoCandidate".to_string(),
        ));
        let diags = compute_diagnostics_with_state(
            &mut EvalState::new(),
            UNUSED_TYPEPARAM_AUTO_FAIL_WITH_EVAL_DIAGS_SRC,
            &test_uri(),
        )
        .diagnostics;
        assert!(
            diags.iter().any(|d| d.code == no_candidate_code),
            "anti-vacuity: the fixture must still FAIL `auto:` resolution, or \
             this test no longer exercises the guard at all. got: {diags:#?}"
        );
        for needle in [
            "circular let-binding dependency in template Other",
            "constraint Other#constraint[0] violated",
            "constraint Bearing#constraint[0] violated",
        ] {
            assert!(
                diags.iter().any(|d| d.message.contains(needle)),
                "over-fire: a failed `auto:` resolution with an UNUSED type \
                 parameter is safe to evaluate, so `{needle}` must still reach \
                 the editor. Its absence means the containment guard has \
                 regressed to a diagnostic-code proxy and one `auto:` clause is \
                 blanking eval for the whole document. got: {diags:#?}"
            );
        }
    }

    /// Containment regression lock for the diagnostics pipeline (root cause
    /// owned by task **#6851**).
    ///
    /// A failed `auto:` type-parameter resolution leaves a `param seal : T`
    /// member carrying `cell_type = Type::TypeParam("T")` into the evaluation
    /// graph, where `reify-eval`'s `#[cfg(debug_assertions)]`
    /// `assert_value_cell_types_representable` PANICS
    /// ("unrepresentable cell_type: value cell `Assembly.b.seal` has
    /// cell_type TypeParam(\"T\")", `crates/reify-eval/src/engine_eval.rs`).
    /// The root-cause fix is owned by task **#6851**; this test locks the
    /// LSP-side containment
    /// ([`super::eval_guard::compiled_graph_has_unrepresentable_cell`]),
    /// which skips the eval/check pass so the language server survives and
    /// still reports the compile-stage error.
    ///
    /// **Reaching the assertions AT ALL is half the contract.** Without the
    /// guard the pipeline call PANICS before it can return, so "the test ran to
    /// completion" IS the no-panic assertion. Wrapping the call in
    /// `#[should_panic]` or `catch_unwind` would invert the contract this test
    /// exists to state — do not.
    ///
    /// **Two fixtures, one body.** The `param seal : T` member is exercised
    /// both plain and inside a GUARDED group, because the containment
    /// predicate reaches them through different collections: a guarded member
    /// lives in `CompiledGuardedGroup::members`, never in
    /// `TopologyTemplate::value_cells`, and was measured to slip past the
    /// predicate's stage-1 absence proof and panic here in
    /// `assert_value_cell_types_representable` (crates/reify-eval/src/engine_eval.rs) —
    /// "unrepresentable cell_type: value cell `Bearing.seal` has cell_type
    /// TypeParam(\"T\")". Parameterised over a table rather than copied, so the
    /// two shapes' contracts cannot drift apart; every assertion below is
    /// load-bearing for both.
    #[test]
    fn auto_resolution_failure_does_not_panic_diagnostics_entry_points() {
        // Each fixture carries its OWN anti-vacuity guard: both claim "stub
        // clean, real checker fails resolution", but each names its own
        // fixture when that stops being true.
        let fixtures: [(&str, &str, fn()); 2] = [
            (
                "plain member",
                AUTO_FAIL_UNSUBSTITUTED_TYPEPARAM_SRC,
                assert_auto_fail_fixture_is_newly_reachable,
            ),
            (
                "guarded-group member",
                GUARDED_GROUP_AUTO_FAIL_TYPEPARAM_SRC,
                assert_guarded_group_fixture_is_newly_reachable,
            ),
        ];

        for (shape, src, assert_fixture_is_newly_reachable) in fixtures {
            // --- Anti-vacuity guard: stub clean, real checker fails resolution ---
            assert_fixture_is_newly_reachable();

            let no_candidate_code = Some(lsp_types::NumberOrString::String(
                "AutoTypeParamNoCandidate".to_string(),
            ));

            // Panics at engine_eval.rs without the containment guard (measured).
            let result = compute_diagnostics_with_state(&mut EvalState::new(), src, &test_uri());
            assert!(
                result.check_result.is_none(),
                "containment ({shape}): a guard-suppressed request evaluated nothing, \
                 so it must carry no CheckResult"
            );

            assert!(
                result
                    .diagnostics
                    .iter()
                    .any(|d| d.code == no_candidate_code),
                "containment ({shape}): a failed `auto:` resolution must still \
                 surface the compile-stage AutoTypeParamNoCandidate error without \
                 feeding the unsubstituted TypeParam graph to the engine (task \
                 #6851). A panic here means the containment guard has regressed; \
                 an empty/miscoded result means the guard fires too early and \
                 swallows the compile diagnostics. got: {:#?}",
                result.diagnostics
            );
        }
    }

    /// Containment on the two COMPILE-CLEAN shapes — the ones on which the
    /// guard has no compile diagnostic to ride on, and must therefore say
    /// something in the editor itself.
    ///
    /// Every other containment test in this file drives a fixture that also
    /// carries an `AutoTypeParamNoCandidate` Error, so each of their
    /// assertions reads "the compile-stage error still surfaces". That leaves
    /// the guard's own "## Blast radius" claim — that it contains two shapes
    /// with NO compile diagnostic at all — asserted nowhere, and it is the
    /// claim under which the guard is at its most consequential: on these
    /// inputs the file is valid `.ri` that the compiler accepted, and the user
    /// silently loses every eval-time diagnostic, every constraint result and
    /// (via the same guard in `AnalysisContext::from_parsed`) every
    /// hover/completion computed value for the whole document.
    ///
    /// So this test pins three things: no panic (reaching the
    /// assertions IS that half of the contract — do not add `#[should_panic]`
    /// or `catch_unwind`), no Error-severity diagnostic to explain the loss,
    /// and consequently the file-level `EvalSkippedUnrepresentableCell`
    /// Warning naming the offending cell. Drop the Warning and the third
    /// assertion goes red.
    #[test]
    fn compile_clean_unrepresentable_graph_is_contained_and_reported() {
        // Anti-vacuity: both fixtures must still compile CLEAN under both
        // checkers, or "the editor is told nothing else" is not the situation
        // under test.
        assert_compile_clean_typeparam_fixtures_carry_no_error();

        let skip_code = Some(lsp_types::NumberOrString::String(
            "EvalSkippedUnrepresentableCell".to_string(),
        ));

        for (shape, src) in [
            ("declared-only generic", DECLARED_ONLY_GENERIC_TYPEPARAM_SRC),
            (
                "explicit generic instantiation",
                EXPLICIT_GENERIC_INSTANTIATION_TYPEPARAM_SRC,
            ),
        ] {
            let result = compute_diagnostics_with_state(&mut EvalState::new(), src, &test_uri());
            assert!(
                result.check_result.is_none(),
                "({shape}): a guard-suppressed document evaluated nothing, so it \
                 must carry no CheckResult"
            );
            let diags = &result.diagnostics;
            let errors: Vec<_> = diags
                .iter()
                .filter(|d| d.severity == Some(DiagnosticSeverity::ERROR))
                .collect();
            assert!(
                errors.is_empty(),
                "({shape}): this fixture is valid `.ri` the \
                 compiler accepts, which is the whole point — an Error here \
                 means the fixture drifted and the report assertion below \
                 could pass by riding on someone else's diagnostic. \
                 errors: {errors:#?}"
            );

            let reported: Vec<_> = diags.iter().filter(|d| d.code == skip_code).collect();
            assert_eq!(
                reported.len(),
                1,
                "({shape}): a guard-suppressed compile-clean \
                 document must carry exactly ONE editor-visible \
                 EvalSkippedUnrepresentableCell Warning. Zero means the \
                 document silently lost its whole eval pass — every \
                 constraint result and every computed value — with nothing \
                 but a line on the server's stderr to show for it. \
                 Reaching this assertion at all also means the eval pass \
                 was skipped rather than panicking on the unrepresentable \
                 cell (task #6851). got: {diags:#?}"
            );
            let reported = reported[0];
            assert_eq!(
                reported.severity,
                Some(DiagnosticSeverity::WARNING),
                "({shape}): the skip report is the LSP \
                 describing its own reduced service over a file the \
                 compiler accepted, not a defect in that file — Warning, \
                 not Error."
            );
            assert!(
                reported.message.contains("seal"),
                "({shape}): the skip report must NAME the \
                 offending cell, or it tells the user only that something \
                 was lost. got: {}",
                reported.message
            );
        }
    }

    /// Regression guard for task 2525: the diagnostics pipeline must accept sources
    /// that reference stdlib enums (e.g. `CorrosionClass.C5`) WITHOUT inline
    /// redeclarations.
    ///
    /// Pre-task, the parser disambiguated `Type.Variant` against the current
    /// source's enum decls only, so the lowered AST carried `MemberAccess`
    /// instead of `EnumAccess` and the downstream `compile_with_stdlib` emitted
    /// an unresolved-name error diagnostic for `CorrosionClass`.
    #[test]
    fn stateful_diagnostics_resolve_stdlib_enum_access_without_inline_redecl() {
        let source = "import std.materials.chemical\n\n\
                      structure Sample {\n  let chosen_class = CorrosionClass.C5\n}\n";
        let diags =
            compute_diagnostics_with_state(&mut EvalState::new(), source, &test_uri()).diagnostics;
        let errors: Vec<_> = diags
            .iter()
            .filter(|d| d.severity == Some(DiagnosticSeverity::ERROR))
            .collect();
        assert!(
            errors.is_empty(),
            "stdlib enum reference without inline redecl should produce no error diagnostics, got: {errors:?}"
        );
    }

    #[test]
    fn syntax_error_produces_diagnostic() {
        let source = "structure {";
        let diags =
            compute_diagnostics_with_state(&mut EvalState::new(), source, &test_uri()).diagnostics;
        assert!(!diags.is_empty(), "syntax error should produce diagnostics");
        assert!(
            diags
                .iter()
                .any(|d| d.severity == Some(DiagnosticSeverity::ERROR)),
            "should have at least one error diagnostic"
        );
    }

    #[test]
    fn unknown_identifier_produces_diagnostic() {
        // Reference a non-existent type/name
        let source = "structure Foo {\n  param x: Length = unknown_name;\n}";
        let diags =
            compute_diagnostics_with_state(&mut EvalState::new(), source, &test_uri()).diagnostics;
        assert!(
            !diags.is_empty(),
            "unknown identifier should produce diagnostics"
        );
    }

    /// End-to-end regression lock: a deep dot-chain in a `let` value flows
    /// through the diagnostics pipeline as an LSP Warning whose source is `reify`,
    /// whose message contains the rendered chain text, and whose range is
    /// non-zero (anchored to the chain's source span via the diagnostic label).
    ///
    /// This pins the LSP-side surface for spec §5.7's `DeepDotChain` lint.
    /// Conversion of the typed `DiagnosticCode::DeepDotChain` to the LSP
    /// `code` field is intentionally out-of-scope here — see plan.json
    /// design decision "Do NOT modify convert_diagnostic to populate
    /// lsp_types::Diagnostic.code" — so we assert on severity, source,
    /// message text, and a non-zero range only.
    #[test]
    fn lsp_diagnostics_surface_deep_dot_chain_warning() {
        // 6-segment chain `a.b.c.d.e.f` (length 6 > 4) inside a `let` value
        // forces exactly one DeepDotChain warning from the compiler pre-pass.
        let source = r#"
structure S {
    param a: Real = 0
    let x = a.b.c.d.e.f
}
"#;
        let diags =
            compute_diagnostics_with_state(&mut EvalState::new(), source, &test_uri()).diagnostics;

        let deep_dot_chain_diags: Vec<_> = diags
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::WARNING) && d.message.contains("a.b.c.d.e.f")
            })
            .collect();

        assert_eq!(
            deep_dot_chain_diags.len(),
            1,
            "expected exactly 1 LSP Warning with chain text `a.b.c.d.e.f`, got {}: {:#?}",
            deep_dot_chain_diags.len(),
            diags.iter().map(|d| &d.message).collect::<Vec<_>>()
        );

        let diag = deep_dot_chain_diags[0];
        assert_eq!(
            diag.severity,
            Some(DiagnosticSeverity::WARNING),
            "expected WARNING severity, got {:?}",
            diag.severity
        );
        assert_eq!(
            diag.source.as_deref(),
            Some("reify"),
            "expected source `reify`, got {:?}",
            diag.source
        );
        // Range must be non-zero — the diagnostic carries a label whose span
        // covers the entire `a.b.c.d.e.f` chain. A zero range would mean the
        // label was dropped and convert_diagnostic fell back to (0,0)-(0,0).
        let range_is_zero = diag.range.start == diag.range.end;
        assert!(
            !range_is_zero,
            "expected non-zero diagnostic range (label span should anchor to \
             chain), got start={:?} end={:?}",
            diag.range.start, diag.range.end
        );
    }

    // --- compute_diagnostics_with_state unit tests (step-25) ---

    /// The constraint-violation ERRORs of one result, as sorted
    /// `(start, end, message)` triples, so two results can be compared
    /// independently of emission order.
    fn violation_errors(
        result: &DiagnosticsResult,
    ) -> Vec<(lsp_types::Position, lsp_types::Position, String)> {
        let mut errors: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::ERROR)
                    && d.message.to_lowercase().contains("constraint")
                    && d.message.to_lowercase().contains("violated")
            })
            .map(|d| (d.range.start, d.range.end, d.message.clone()))
            .collect();
        errors.sort();
        errors
    }

    /// The constraint outcomes of one evaluated result, as
    /// `(constraint id, satisfaction)` pairs sorted by id.
    fn constraint_outcomes(result: &DiagnosticsResult) -> Vec<(String, Satisfaction)> {
        let mut outcomes: Vec<_> = result
            .check_result
            .as_ref()
            .expect("an evaluated document must carry its CheckResult")
            .constraint_results
            .iter()
            .map(|e| (e.id.to_string(), e.satisfaction))
            .collect();
        outcomes.sort_by(|a, b| a.0.cmp(&b.0));
        outcomes
    }

    /// One `EvalState` serves a sequence of edits, and each call reports the
    /// results of the content it was given: the first call on a fresh state,
    /// an unchanged repeat (the warm leg), and a changed edit after a warm
    /// call all agree with what that content reports on its own.
    ///
    /// Replaces the bookkeeping pins on `EvalState`'s private counters (the
    /// version counter starting at zero and counting calls, the content hash
    /// changing on an edit, the cache entry's basis version on a repeat) with
    /// the behaviour they stood in for, observed on `DiagnosticsResult` only.
    #[test]
    fn one_state_serves_each_edit_its_own_results() {
        let uri = test_uri();
        let violating = reify_test_support::bracket_source_violating();
        let valid = reify_test_support::bracket_source();

        let mut state = EvalState::new();
        let results: Vec<DiagnosticsResult> = [
            valid,
            violating.as_str(),
            violating.as_str(),
            valid,
            valid,
            violating.as_str(),
        ]
        .into_iter()
        .map(|source| compute_diagnostics_with_state(&mut state, source, &uri))
        .collect();
        let violations: Vec<_> = results.iter().map(violation_errors).collect();
        let outcomes: Vec<_> = results.iter().map(constraint_outcomes).collect();
        let violated_count = |i: usize| {
            outcomes[i]
                .iter()
                .filter(|(_, s)| *s == Satisfaction::Violated)
                .count()
        };
        let assert_valid_is_clean = |i: usize, call: &str| {
            let errors: Vec<_> = results[i]
                .diagnostics
                .iter()
                .filter(|d| d.severity == Some(DiagnosticSeverity::ERROR))
                .collect();
            assert!(
                errors.is_empty() && violated_count(i) == 0,
                "{call} must report no ERROR and no Violated outcome; got errors: \
                 {errors:#?}, outcomes: {:#?}",
                outcomes[i]
            );
        };

        assert_valid_is_clean(0, "call 1 (valid, fresh state)");
        assert!(
            !violations[1].is_empty() && violated_count(1) >= 1,
            "call 2 (violating, changed) must report a violation; got \
             diagnostics: {:#?}",
            results[1].diagnostics
        );
        assert_eq!(
            (&violations[2], &outcomes[2]),
            (&violations[1], &outcomes[1]),
            "call 3 (violating, unchanged) must report what call 2 reported"
        );
        assert_valid_is_clean(3, "call 4 (valid, changed after a warm call)");
        assert_eq!(
            (&violations[3], &outcomes[3]),
            (&violations[0], &outcomes[0]),
            "call 4 (valid, changed after a warm call) must report what call 1 \
             reported on a fresh state"
        );
        assert_eq!(
            (&violations[4], &outcomes[4]),
            (&violations[3], &outcomes[3]),
            "call 5 (valid, unchanged) must report what call 4 reported"
        );
        assert_eq!(
            (&violations[5], &outcomes[5]),
            (&violations[1], &outcomes[1]),
            "call 6 (violating, changed after a warm call) must report the \
             violating content's own results, not the previous version's"
        );
    }

    // --- check_snapshot fallback robustness tests (step-27) ---

    #[test]
    fn fresh_engine_check_snapshot_returns_none() {
        // A fresh Engine (without prior eval) should have no snapshot
        let checker = SimpleConstraintChecker;
        let engine = reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(checker), None);
        let source = reify_test_support::bracket_source();
        let parsed = reify_syntax::parse(source, ModulePath::single("bracket"));
        let compiled = reify_compiler::compile(&parsed);
        let result = engine.check_snapshot(&compiled);
        assert!(
            result.is_none(),
            "fresh Engine without eval should return None from check_snapshot"
        );
    }

    #[test]
    fn stateful_violating_source_always_produces_constraint_violation() {
        // Regression guard: constraint violations must never be silently skipped
        let mut state = EvalState::new();
        let uri = test_uri();
        let source_violating = reify_test_support::bracket_source_violating();
        let result = compute_diagnostics_with_state(&mut state, &source_violating, &uri);
        let constraint_errors: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::ERROR)
                    && d.message.to_lowercase().contains("constraint")
                    && d.message.to_lowercase().contains("violated")
            })
            .collect();
        assert!(
            !constraint_errors.is_empty(),
            "violating source must always produce at least one constraint violation ERROR, got diagnostics: {:?}",
            result.diagnostics
        );
    }

    #[test]
    fn stateful_empty_source_does_not_panic() {
        let mut state = EvalState::new();
        let uri = test_uri();
        let result = compute_diagnostics_with_state(&mut state, "", &uri);
        // Should not panic; result may contain parse errors but should be valid
        let _ = result;
    }

    // --- parse error early return tests (step-6 / Task 497) ---

    /// When there are parse errors, compile/eval may produce misleading secondary
    /// diagnostics on a broken AST. The result contains exactly the parse error
    /// diagnostics, each reported once: compiling the partial AST would report
    /// every one a second time, re-emitted by the compiler's pre-pass as
    /// `parse error: …`.
    #[test]
    fn parse_error_skips_compile_and_eval() {
        let source = "structure {";
        let uri = test_uri();

        let parse_error_count =
            reify_compiler::parse_with_stdlib(source, ModulePath::single("test"))
                .errors
                .len();
        assert!(
            parse_error_count > 0,
            "test source must produce at least one parse error"
        );

        let mut state = EvalState::new();
        let result = compute_diagnostics_with_state(&mut state, source, &uri);
        assert_eq!(
            result.diagnostics.len(),
            parse_error_count,
            "on parse error, each parse error must be reported exactly once and \
             secondary compile/eval diagnostics must not be included; got: {:#?}",
            result.diagnostics
        );
        assert!(
            result.geometry_output.is_none(),
            "geometry_output should be None when parse errors exist (eval must be skipped)"
        );
        for diag in &result.diagnostics {
            assert_eq!(
                diag.severity,
                Some(DiagnosticSeverity::ERROR),
                "all parse-error diagnostics must have severity ERROR, got: {:?}",
                diag.severity
            );
        }
    }

    #[test]
    fn check_result_carries_constraint_outcomes_after_eval() {
        let uri = test_uri();

        let violating = reify_test_support::bracket_source_violating();
        let result = compute_diagnostics_with_state(&mut EvalState::new(), &violating, &uri);
        let check_result = result
            .check_result
            .expect("an evaluated document must carry its CheckResult");
        assert!(
            check_result
                .constraint_results
                .iter()
                .any(|e| e.satisfaction == Satisfaction::Violated),
            "the violating fixture must report a Violated constraint; got: {:#?}",
            check_result.constraint_results
        );

        let valid = reify_test_support::bracket_source();
        let result = compute_diagnostics_with_state(&mut EvalState::new(), valid, &uri);
        let check_result = result
            .check_result
            .expect("an evaluated document must carry its CheckResult");
        assert!(
            !check_result.constraint_results.is_empty(),
            "the valid fixture declares constraints, so its outcomes must be present"
        );
        assert!(
            !check_result
                .constraint_results
                .iter()
                .any(|e| e.satisfaction == Satisfaction::Violated),
            "the valid fixture must report no Violated constraint; got: {:#?}",
            check_result.constraint_results
        );
    }

    #[test]
    fn check_result_is_none_when_parse_errors_stop_the_pipeline() {
        let result =
            compute_diagnostics_with_state(&mut EvalState::new(), "structure {", &test_uri());
        assert!(
            !result.diagnostics.is_empty(),
            "anti-vacuity: the source must still fail to parse"
        );
        assert!(
            result.check_result.is_none(),
            "a document that never reached eval must carry no CheckResult"
        );
    }

    #[test]
    fn check_result_is_none_when_the_eval_guard_skips() {
        assert_compile_clean_typeparam_fixtures_carry_no_error();

        let result = compute_diagnostics_with_state(
            &mut EvalState::new(),
            DECLARED_ONLY_GENERIC_TYPEPARAM_SRC,
            &test_uri(),
        );
        let skip_code = Some(lsp_types::NumberOrString::String(
            "EvalSkippedUnrepresentableCell".to_string(),
        ));
        assert!(
            result.diagnostics.iter().any(|d| d.code == skip_code),
            "anti-vacuity: the eval guard must still skip this fixture; got: {:#?}",
            result.diagnostics
        );
        assert!(
            result.check_result.is_none(),
            "a document the eval guard skipped must carry no CheckResult"
        );
    }

    // --- task-2176 step-5: stateful diagnostics resolve stdlib types ---

    #[test]
    fn stateful_diagnostics_resolve_stdlib_material_and_rigid() {
        // Drives the stateful compute_diagnostics_with_state() path.
        // A known-good stdlib source must produce zero UNEXPECTED error-severity diagnostics.
        //
        // The `Rigid` trait (via `Physical`) injects `let centroid = centroid(geometry)` and
        // similar geometry-consumer builtins into conforming structures.  Since task #4651
        // (R1a), those cells correctly emit EvalUnresolved at Error severity on the kernel-less
        // eval() / eval_cached() surface — they require a realized geometry kernel that is not
        // present here.  Filter those out; any remaining Error-severity diagnostic is unexpected.
        let mut state = EvalState::new();
        let result = compute_diagnostics_with_state(&mut state, STDLIB_PROBE_SRC, &test_uri());
        let errors: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::ERROR)
                    && d.code
                        != Some(lsp_types::NumberOrString::String(
                            "EvalUnresolved".to_string(),
                        ))
            })
            .collect();
        assert!(
            errors.is_empty(),
            "stateful pipeline: stdlib source should compile without unexpected errors; got: {errors:?}"
        );
    }

    /// Cyclic let-bindings: `a` depends on `b` and `b` depends on `a`, which
    /// only the engine detects (the compiler catches geometry-let cycles
    /// only), so every report of it is an eval diagnostic.
    const CIRCULAR_LET_SRC: &str = "structure S {\n    let a = b + 1\n    let b = a + 1\n}";

    /// The sorted messages of one result's circular let-binding ERRORs.
    fn circular_let_errors(result: &DiagnosticsResult) -> Vec<String> {
        let mut errors: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::ERROR)
                    && d.message.contains("circular let-binding dependency")
                    && d.message.contains("in template S")
            })
            .map(|d| d.message.clone())
            .collect();
        errors.sort();
        errors
    }

    #[test]
    fn eval_diagnostics_surfaced_in_stateful_pipeline() {
        let result =
            compute_diagnostics_with_state(&mut EvalState::new(), CIRCULAR_LET_SRC, &test_uri());
        assert!(
            !circular_let_errors(&result).is_empty(),
            "eval-time circular let-binding diagnostic must be surfaced as an LSP ERROR; \
             got diagnostics: {:#?}",
            result.diagnostics
        );
    }

    /// A version the eval guard skips leaves the versions around it alone:
    /// an evaluated document after a skip, before a skip, or after a skip of a
    /// previously evaluated state still reports its own eval diagnostics and
    /// constraint outcomes, and a repeated skip is still a skip.
    ///
    /// Replaces the pin that snapshotted `EvalState`'s private hash, version
    /// counter and initialized flag around one skipped call, with the
    /// behaviour that snapshot stood in for, observed on `DiagnosticsResult`
    /// only. Each skip fixture runs behind its own anti-vacuity guard.
    #[test]
    fn skipped_version_does_not_disturb_neighbouring_versions() {
        let uri = test_uri();
        let no_candidate_code = Some(lsp_types::NumberOrString::String(
            "AutoTypeParamNoCandidate".to_string(),
        ));
        let fixtures: [(&str, &str, fn()); 2] = [
            (
                "plain member",
                AUTO_FAIL_UNSUBSTITUTED_TYPEPARAM_SRC,
                assert_auto_fail_fixture_is_newly_reachable,
            ),
            (
                "guarded-group member",
                GUARDED_GROUP_AUTO_FAIL_TYPEPARAM_SRC,
                assert_guarded_group_fixture_is_newly_reachable,
            ),
        ];

        for (shape, skip_src, assert_fixture_is_newly_reachable) in fixtures {
            assert_fixture_is_newly_reachable();

            let assert_skipped = |step: &str, result: &DiagnosticsResult| {
                assert!(
                    result.check_result.is_none(),
                    "({shape}, {step}): a skipped version must carry no CheckResult"
                );
                assert!(
                    result
                        .diagnostics
                        .iter()
                        .any(|d| d.code == no_candidate_code),
                    "({shape}, {step}): a skipped version must still report its \
                     compile-stage AutoTypeParamNoCandidate error; got: {:#?}",
                    result.diagnostics
                );
            };
            let assert_evaluated = |step: &str, result: &DiagnosticsResult| {
                let errors = circular_let_errors(result);
                assert!(
                    !errors.is_empty(),
                    "({shape}, {step}): the evaluated version must report its \
                     circular let-binding ERROR; got: {:#?}",
                    result.diagnostics
                );
                assert!(
                    result.check_result.is_some(),
                    "({shape}, {step}): the evaluated version must carry its CheckResult"
                );
                errors
            };

            let mut state = EvalState::new();
            assert_skipped(
                "skip on a fresh state",
                &compute_diagnostics_with_state(&mut state, skip_src, &uri),
            );
            assert_evaluated(
                "eval after a skip",
                &compute_diagnostics_with_state(&mut state, CIRCULAR_LET_SRC, &uri),
            );

            let mut state = EvalState::new();
            let before = assert_evaluated(
                "eval before a skip",
                &compute_diagnostics_with_state(&mut state, CIRCULAR_LET_SRC, &uri),
            );
            assert_skipped(
                "skip after an eval",
                &compute_diagnostics_with_state(&mut state, skip_src, &uri),
            );
            let after = assert_evaluated(
                "the same eval after the skip",
                &compute_diagnostics_with_state(&mut state, CIRCULAR_LET_SRC, &uri),
            );
            assert_eq!(
                after, before,
                "({shape}): the same content must report the same eval diagnostics \
                 on either side of a skipped version"
            );

            let mut state = EvalState::new();
            assert_skipped(
                "skip on a fresh state",
                &compute_diagnostics_with_state(&mut state, skip_src, &uri),
            );
            assert_skipped(
                "the same skip again",
                &compute_diagnostics_with_state(&mut state, skip_src, &uri),
            );
        }
    }

    /// Eval-time diagnostics are reported on the first call on a fresh state
    /// and again on an unchanged repeat: both calls report the circular
    /// let-binding ERROR and a CheckResult, report the same set of those
    /// ERRORs, and return no log line.
    ///
    /// Replaces two pins that wrote a matching eval-cache key into a
    /// fresh `EvalState` to force the engine-init guard's precondition (key
    /// matches, engine uninitialized), then asserted that the cold-start
    /// branch ran and that the guard's warning came back in `log_messages`.
    /// Recorded limitation: that precondition is not constructible through
    /// the public API. It arises only from a panic inside eval after the
    /// cold-start engine replacement, followed by the server's Mutex poison
    /// recovery. So the guard's `&& is_engine_initialized()` conjunct and its
    /// log line are pinned here on their reachable arms only: on every
    /// publicly reachable call sequence the guard stays quiet.
    #[test]
    fn eval_diagnostics_reported_on_first_and_repeat_calls() {
        let uri = test_uri();
        let mut state = EvalState::new();
        let first = compute_diagnostics_with_state(&mut state, CIRCULAR_LET_SRC, &uri);
        let repeat = compute_diagnostics_with_state(&mut state, CIRCULAR_LET_SRC, &uri);

        for (call, result) in [("first", &first), ("repeat", &repeat)] {
            assert!(
                !circular_let_errors(result).is_empty(),
                "{call} call must report the circular let-binding ERROR; got: {:#?}",
                result.diagnostics
            );
            assert!(
                result.check_result.is_some(),
                "{call} call evaluated the document, so it must carry its CheckResult"
            );
            assert!(
                result.log_messages.is_empty(),
                "{call} call must return no log line; got: {:?}",
                result
                    .log_messages
                    .iter()
                    .map(|line| (line.typ, line.message.as_str()))
                    .collect::<Vec<_>>()
            );
        }
        assert_eq!(
            circular_let_errors(&repeat),
            circular_let_errors(&first),
            "an unchanged repeat must report the same eval diagnostics as the first call"
        );
    }

    /// A `where`-guarded group, the shape `examples/m5_guarded_enum.ri` uses:
    /// `eval_cached` delegates such a module to the cold `eval()` and says so
    /// in an internal engine note.
    const GUARDED_GROUP_SRC: &str = "structure G {\n    param bore : Real = 1.0\n    where bore > 0.5 {\n        param depth : Length = 10mm\n    }\n}";

    /// An unchanged repeat of a `where`-guarded document publishes exactly what
    /// its first call published: the engine's internal "eval_cached fell back
    /// to cold eval" note, which only the warm path emits, never reaches the
    /// editor (task 5240).
    ///
    /// Characterization guard for the eval stage's warm path and the merge
    /// stage's code exclusion. The exclusion is otherwise pinned engine-side
    /// only, in `reify-eval`'s `harness_engine/eval_cached_guarded_groups.rs`.
    /// The anti-vacuity half drives the engine directly: if it stopped
    /// emitting the note, the exclusion assertion below would pass vacuously.
    #[test]
    fn unchanged_repeat_of_a_guarded_document_publishes_its_first_diagnostics() {
        let parsed =
            reify_compiler::parse_with_stdlib(GUARDED_GROUP_SRC, ModulePath::single("test"));
        let compiled = compile_like_production(&parsed);
        let mut engine = reify_eval::Engine::new(
            reify_eval::SolverPosture::SolverFree,
            Box::new(SimpleConstraintChecker),
            None,
        );
        engine.eval(&compiled);
        let warm = engine.eval_cached(&compiled, VersionId(2));
        assert!(
            warm.eval_result
                .diagnostics
                .iter()
                .any(|d| d.code == Some(DiagnosticCode::EvalCachedGuardedGroupsFallback)),
            "anti-vacuity: the warm engine path must emit the guarded-groups fallback \
             note for this fixture; got: {:#?}",
            warm.eval_result.diagnostics
        );

        let uri = test_uri();
        let mut state = EvalState::new();
        let first = compute_diagnostics_with_state(&mut state, GUARDED_GROUP_SRC, &uri);
        assert!(
            state.is_engine_initialized() && state.last_content_hash().is_some(),
            "anti-vacuity: the first call must leave the warm-path preconditions behind \
             (initialized engine, recorded cache key), or the repeat cold-starts and the \
             exclusion assertions below pass vacuously"
        );
        let repeat = compute_diagnostics_with_state(&mut state, GUARDED_GROUP_SRC, &uri);

        assert!(
            first.check_result.is_some() && repeat.check_result.is_some(),
            "fixture must be evaluated, not skipped, on both calls; got: {:#?}",
            first.diagnostics
        );
        let fallback_note_code = convert::convert_diagnostic(
            &Diagnostic::warning("eval_cached fell back to cold eval")
                .with_code(DiagnosticCode::EvalCachedGuardedGroupsFallback),
            GUARDED_GROUP_SRC,
            &uri,
        )
        .code;
        assert!(
            fallback_note_code.is_some(),
            "a coded engine diagnostic must convert to a coded LSP diagnostic"
        );
        let leaked: Vec<_> = repeat
            .diagnostics
            .iter()
            .filter(|d| d.code == fallback_note_code)
            .collect();
        assert!(
            leaked.is_empty(),
            "the warm path must not publish the engine's internal fallback note; got: {leaked:#?}"
        );
        assert_eq!(
            repeat.diagnostics, first.diagnostics,
            "an unchanged repeat must publish the diagnostics its first call published"
        );
    }

    // --- constraint violation diagnostic range tests (step-31) ---

    #[test]
    fn constraint_violation_diagnostic_has_correct_range() {
        let mut state = EvalState::new();
        let uri = test_uri();
        let source_violating = reify_test_support::bracket_source_violating();
        let result = compute_diagnostics_with_state(&mut state, &source_violating, &uri);

        // Find the constraint violation ERROR diagnostic
        let violation_diags: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::ERROR)
                    && d.message.to_lowercase().contains("constraint")
                    && d.message.to_lowercase().contains("violated")
            })
            .collect();

        assert!(
            !violation_diags.is_empty(),
            "should have at least one constraint violation diagnostic"
        );

        for diag in &violation_diags {
            // Constraints are on lines 7-9 of bracket source (0-indexed), not line 0
            assert!(
                diag.range.start.line > 0,
                "constraint violation range should not be on line 0, got range: {:?}",
                diag.range
            );
            assert_ne!(
                diag.range,
                lsp_types::Range::default(),
                "constraint violation range should not be Range::default() (0,0)→(0,0)"
            );
        }
    }

    // --- forall per-element constraint violation regression lock ---

    /// Regression-lock test: a `forall` constraint that fails for every element of its
    /// iteration set must surface exactly one ERROR diagnostic per element, with the
    /// element index encoded in the diagnostic message as `forall@<var>[<idx>]`.
    ///
    /// This pins the end-to-end contract for PRD criterion 10
    /// (docs/prds/forall-statement-form.md): the compiler emits one
    /// `CompiledConstraint` per element with label `forall@v[<idx>]`
    /// (see `forall_elaborate.rs`, the `forall@<var>[<idx>]` label format), and the LSP
    /// surfaces that label verbatim via `format!("constraint violated: {}", label)`
    /// in `violation_diagnostics`.
    ///
    /// The compiler-layer counterpart is `forall_constraint_label_encodes_element_index`
    /// (crates/reify-compiler/tests/harness_statement_semantics/forall_statement_lower_tests.rs).
    /// Together the two tests pin the contract end-to-end.
    #[test]
    fn forall_per_element_constraint_violation_surfaces_element_index() {
        let source = "structure S {\n    forall v in [1, 2, 3]: constraint v > 100\n}";
        let mut state = EvalState::new();
        let uri = test_uri();

        let result = compute_diagnostics_with_state(&mut state, source, &uri);

        // Collect ERROR diagnostics whose message encodes the forall element index.
        let forall_violation_diags: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::ERROR)
                    && d.message.starts_with("constraint violated: forall@v[")
            })
            .collect();

        // Guard: if any ERROR diagnostic is NOT a constraint-violation, the source
        // likely failed to parse or compile.  Fail fast with the full dump so the real
        // root cause is visible rather than a misleading count-mismatch on an empty list.
        let parse_or_compile_errors: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::ERROR)
                    && !d.message.starts_with("constraint violated:")
            })
            .collect();
        assert!(
            parse_or_compile_errors.is_empty(),
            "unexpected non-constraint ERROR diagnostics (parse/compile failure?): {:#?}",
            parse_or_compile_errors
        );

        // All three elements (indices 0, 1, 2) must appear — one diagnostic each.
        assert_eq!(
            forall_violation_diags.len(),
            3,
            "expected exactly 3 forall per-element violation diagnostics (one per index 0..=2); \
             got {}: {:#?}",
            forall_violation_diags.len(),
            forall_violation_diags
        );

        // Each index must be present exactly once.
        for idx in 0..3usize {
            let substr = format!("forall@v[{}]", idx);
            let count = forall_violation_diags
                .iter()
                .filter(|d| d.message.contains(&substr))
                .count();
            assert_eq!(
                count, 1,
                "expected exactly one diagnostic containing \"{}\"; got {}; diagnostics: {:#?}",
                substr, count, forall_violation_diags
            );
        }

        // Each per-element diagnostic must carry source == "reify".
        for diag in &forall_violation_diags {
            assert_eq!(
                diag.source,
                Some("reify".to_string()),
                "per-element forall violation diagnostic must have source == \"reify\"; got: {:#?}",
                diag
            );
        }

        // Sanity: constraint violations must NOT route through the freshness channel
        // (arch §9.3); no `computation-failed` diagnostic may be present.
        let computation_failed_diags: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.code
                    == Some(lsp_types::NumberOrString::String(
                        "computation-failed".to_string(),
                    ))
            })
            .collect();
        assert!(
            computation_failed_diags.is_empty(),
            "forall constraint violations must NEVER produce 'computation-failed' diagnostics \
             (arch §9.3 separation); got: {:#?}",
            computation_failed_diags
        );
    }

    /// One structure holding a plain constraint that evaluates false (the
    /// unlabelled arm of the checker-message skip set) and a `forall` failing
    /// for every element (its labelled arm). No non-boolean constraint: the
    /// checker's line for one is outside the skip set by design.
    const VIOLATED_PLAIN_AND_FORALL_SRC: &str = "structure S {\n    param w : Length = 10mm\n    constraint w > 20mm\n    forall v in [1, 2]: constraint v > 100\n}";

    /// The zero-based line of the fixture source's first line containing
    /// `needle`: where the span-aware emission for that constraint must sit.
    fn violated_fixture_line_containing(needle: &str) -> u32 {
        let line = VIOLATED_PLAIN_AND_FORALL_SRC
            .lines()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("fixture must contain `{needle}`"));
        u32::try_from(line).expect("fixture line index fits in u32")
    }

    /// Every Violated constraint is published exactly once, uncoded, at its
    /// span: the span-aware emission stands in for the checker's own
    /// ConstraintViolated-coded line, which the skip set drops for both the
    /// id-named and the label-named message shape.
    ///
    /// Characterization guard for the check and placement stages: a split
    /// that loses the skip set double-publishes `constraint {id} violated`,
    /// and one that loses the placement drops the diagnostic or leaves it at
    /// `Range::default()`. Only the labelled arm is count-pinned elsewhere
    /// (`forall_per_element_constraint_violation_surfaces_element_index`).
    #[test]
    fn each_violated_constraint_is_published_once_at_its_span() {
        let result = compute_diagnostics_with_state(
            &mut EvalState::new(),
            VIOLATED_PLAIN_AND_FORALL_SRC,
            &test_uri(),
        );
        let violated: Vec<_> = result
            .check_result
            .as_ref()
            .expect("an evaluated document must carry its CheckResult")
            .constraint_results
            .iter()
            .filter(|entry| entry.satisfaction == Satisfaction::Violated)
            .collect();

        assert!(
            violated.iter().any(|entry| entry.label.is_none()),
            "fixture must violate an unlabelled constraint; got: {violated:#?}"
        );
        assert!(
            violated.iter().any(|entry| entry
                .label
                .as_deref()
                .is_some_and(|label| label.starts_with("forall@"))),
            "fixture must violate a labelled forall constraint; got: {violated:#?}"
        );

        for entry in violated {
            let subject = entry.label.clone().unwrap_or_else(|| entry.id.to_string());
            let naming_subject: Vec<_> = result
                .diagnostics
                .iter()
                .filter(|d| {
                    d.severity == Some(DiagnosticSeverity::ERROR) && d.message.contains(&subject)
                })
                .collect();
            assert_eq!(
                naming_subject.len(),
                1,
                "exactly one ERROR must name violated constraint `{subject}`; got: {:#?}",
                result.diagnostics
            );
            let published = naming_subject[0];
            assert_eq!(
                published.message,
                constraint_violated_message(entry),
                "the one ERROR for `{subject}` must be the span-aware message"
            );
            assert_eq!(
                published.code, None,
                "the one ERROR for `{subject}` must be the uncoded span-aware emission, \
                 not the checker's coded line"
            );
            assert_ne!(
                published.range,
                lsp_types::Range::default(),
                "the ERROR for `{subject}` must sit at its constraint's span"
            );
            let expected_line = if entry.label.is_none() {
                violated_fixture_line_containing("constraint w > 20mm")
            } else {
                violated_fixture_line_containing("forall v in")
            };
            assert_eq!(
                published.range.start.line, expected_line,
                "the ERROR for `{subject}` must start on its own constraint's line; got: {:#?}",
                published.range
            );
        }
    }

    // --- step-5 regression lock: eval diagnostics never use constraint-violation format ---

    /// Regression lock — circular let-binding emitter: `eval()` must never emit diagnostics
    /// in the `"constraint ... violated"` format checked by the inline `strip_prefix /
    /// strip_suffix / !contains(' ')` filter used throughout this cluster.
    ///
    /// This is the first of a six-test cluster (one per known eval-time emitter) that
    /// locks the invariant enabling the unfiltered merge of `eval_diagnostics` in
    /// `eval_time_diagnostics`.
    ///
    /// If this test fails, `eval()` has started emitting the constraint-violation format
    /// from the circular-let-binding path (`unfold.rs` / `engine_eval.rs`) — add a
    /// filter on the eval merge in `eval_time_diagnostics` or update that merge.
    #[test]
    fn eval_diagnostics_never_use_constraint_violation_format() {
        // Use circular-let-binding source: a known eval-time diagnostic emitter
        // (the unfold.rs / engine_eval.rs circular let-binding paths).
        let parsed = reify_syntax::parse(CIRCULAR_LET_SRC, ModulePath::single("test"));
        let compiled = compile_like_production(&parsed);

        let checker = SimpleConstraintChecker;
        let mut engine = reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(checker), None);
        let result = engine.eval(&compiled);

        // Sanity: eval must emit at least one diagnostic for the circular let-binding
        // so the negative assertion below cannot pass vacuously.
        assert!(
            !result.diagnostics.is_empty(),
            "eval() must emit at least one diagnostic for circular-let-binding source; \
             got none — check that the source is still erroneous"
        );

        for diag in &result.diagnostics {
            let is_violation_format = diag
                .message
                .strip_prefix("constraint ")
                .and_then(|s| s.strip_suffix(" violated"))
                .is_some_and(|id| !id.is_empty() && !id.contains(' '));
            assert!(
                !is_violation_format,
                "eval() emitted a 'constraint ... violated' format message: {:?}. \
                 The eval_time_diagnostics merge relies on eval diagnostics \
                 never using this format — add a filter on the eval merge or update it.",
                diag.message
            );
        }
    }

    /// Negative-assertion helper: asserts that none of `diags` match the inline
    /// `strip_prefix("constraint ") / strip_suffix(" violated") / !contains(' ')` format
    /// that `compute_diagnostics_with_state` relies on never appearing in eval output.
    /// `label` is embedded in the panic message to identify which emitter path failed.
    fn assert_no_violation_format(diags: &[Diagnostic], label: &str) {
        for diag in diags {
            let is_violation_format = diag
                .message
                .strip_prefix("constraint ")
                .and_then(|s| s.strip_suffix(" violated"))
                .is_some_and(|id| !id.is_empty() && !id.contains(' '));
            assert!(
                !is_violation_format,
                "[{label}] eval() emitted a 'constraint ... violated' format message: {:?}. \
                 The eval_time_diagnostics merge relies on eval diagnostics \
                 never using this format — add a filter on the eval merge or update it.",
                diag.message
            );
        }
    }

    /// Shared setup for the two param-override emitter tests.
    ///
    /// Parses and compiles `"structure S { param width: Length = 100mm }"`, does an initial
    /// eval to warm the engine state, then overrides `width` with `override_value` and returns
    /// the diagnostics from the second eval.
    fn build_param_override_diags(override_value: Value) -> Vec<Diagnostic> {
        let source = "structure S { param width: Length = 100mm }";
        let parsed = reify_syntax::parse(source, ModulePath::single("test"));
        let compiled = compile_like_production(&parsed);
        let mut engine = reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(SimpleConstraintChecker), None);
        let _ = engine.eval(&compiled);
        engine.set_param_and_invalidate(&ValueCellId::new("S", "width"), override_value);
        engine.eval(&compiled).diagnostics
    }

    /// Shared setup for the two solver pass-through emitter tests.
    ///
    /// Parses and compiles the `"auto" + constraint-on-x` source and installs `solver`.
    /// Returns `(counter, diagnostics)` where `counter` is the live `Arc<AtomicUsize>` from
    /// `solver.counter_handle()`, allowing callers to assert the solver was dispatched.
    fn run_solver_on_constrained_auto_param(
        solver: MockConstraintSolver,
    ) -> (Arc<AtomicUsize>, Vec<Diagnostic>) {
        let source = "structure S {\n    param x: Length = auto\n    constraint x > 1mm\n}";
        let parsed = reify_syntax::parse(source, ModulePath::single("test"));
        let compiled = compile_like_production(&parsed);
        let counter = solver.counter_handle();
        let mut engine = reify_eval::Engine::new(reify_eval::SolverPosture::Solve(reify_ir::ResolutionProfile::FRESH), Box::new(SimpleConstraintChecker), None)
            .with_solver(Box::new(solver));
        let diagnostics = engine.eval(&compiled).diagnostics;
        (counter, diagnostics)
    }

    /// Locks the `ConstraintNodeId` Display invariant independently of any emitter.
    ///
    /// The production format `format!("constraint {} violated", ConstraintNodeId::new("S", 0))`
    /// must satisfy the inline `strip_prefix / strip_suffix / !contains(' ')` check so that
    /// drift in `ConstraintNodeId::Display` trips this test before the negative checks in the
    /// per-emitter cluster.
    #[test]
    fn eval_diag_format_anchor() {
        let real_id = ConstraintNodeId::new("S", 0u32);
        let anchor = format!("constraint {} violated", real_id);
        assert!(
            anchor
                .strip_prefix("constraint ")
                .and_then(|s| s.strip_suffix(" violated"))
                .is_some_and(|id| !id.is_empty() && !id.contains(' ')),
            "anchor: ConstraintNodeId::new(\"S\", 0) formats as {real_id:?} which does not \
             match the inline constraint-violation check; if ConstraintNodeId Display changed, \
             update the inline check in this cluster and in \
             eval_diagnostics_never_use_constraint_violation_format."
        );
    }

    /// Per-emitter regression lock — param_override type-kind mismatch path
    /// (engine_eval.rs param_override type-kind path).
    ///
    /// Locks the invariant that `eval()` never emits the `"constraint ... violated"` format
    /// from the param_override type-kind mismatch emitter.
    /// Counter contract for this emitter lives in `crates/reify-eval/tests/eval_instrumentation_counters.rs`.
    #[test]
    fn eval_diag_format_param_override_type_kind() {
        let diags = build_param_override_diags(Value::Bool(true));

        assert!(
            !diags.is_empty(),
            "param_override_type_kind: engine emitted no diagnostics"
        );
        assert!(
            diags.iter().any(|d| d.severity == Severity::Warning),
            "param_override_type_kind: expected at least one Warning-severity diagnostic; \
             got: {:#?}",
            diags
        );
        // Substring discriminator: ensures the right emitter fired (the counter contract is
        // anchored at `crates/reify-eval/tests/eval_instrumentation_counters.rs`).
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("type-kind mismatch")),
            "param_override_type_kind: expected a diagnostic containing 'type-kind mismatch'; \
             got: {:#?}",
            diags
        );
        assert_no_violation_format(&diags, "param_override_type_kind");
    }

    /// Per-emitter regression lock — param_override dimension mismatch path
    /// (engine_eval.rs param_override dimension path).
    ///
    /// Locks the invariant that `eval()` never emits the `"constraint ... violated"` format
    /// from the param_override dimension mismatch emitter.
    /// Counter contract for this emitter lives in `crates/reify-eval/tests/eval_instrumentation_counters.rs`.
    #[test]
    fn eval_diag_format_param_override_dimension() {
        let diags = build_param_override_diags(Value::Scalar {
            si_value: 1.0,
            dimension: DimensionVector::MASS,
        });

        assert!(
            !diags.is_empty(),
            "param_override_dimension: engine emitted no diagnostics"
        );
        assert!(
            diags.iter().any(|d| d.severity == Severity::Warning),
            "param_override_dimension: expected at least one Warning-severity diagnostic; \
             got: {:#?}",
            diags
        );
        // Substring discriminator: ensures the right emitter fired (the counter contract is
        // anchored at `crates/reify-eval/tests/eval_instrumentation_counters.rs`).
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("dimension mismatch")),
            "param_override_dimension: expected a diagnostic containing 'dimension mismatch'; \
             got: {:#?}",
            diags
        );
        assert_no_violation_format(&diags, "param_override_dimension");
    }

    /// Per-emitter regression lock — sub-component lookup failure path
    /// (engine_eval.rs sub-component lookup).
    ///
    /// Locks the invariant that `eval()` never emits the `"constraint ... violated"` format
    /// from the sub-component unknown-structure emitter.
    /// Counter contract for this emitter lives in `crates/reify-eval/tests/eval_instrumentation_counters.rs`.
    #[test]
    fn eval_diag_format_sub_component_unknown() {
        let source = "structure S { sub x = Unknown() }";
        let parsed = reify_syntax::parse(source, ModulePath::single("test"));
        let compiled = compile_like_production(&parsed);
        let mut engine = reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(SimpleConstraintChecker), None);
        let diags = engine.eval(&compiled).diagnostics;

        assert!(
            !diags.is_empty(),
            "sub_component_unknown: engine emitted no diagnostics"
        );
        assert!(
            diags.iter().any(|d| d.severity == Severity::Error),
            "sub_component_unknown: expected at least one Error-severity diagnostic; \
             got: {:#?}",
            diags
        );
        // Substring discriminator: ensures the right emitter fired (the counter contract is
        // anchored at `crates/reify-eval/tests/eval_instrumentation_counters.rs`).
        assert!(
            diags.iter().any(|d| d.message.contains("sub-component")
                && d.message.contains("references unknown structure")),
            "sub_component_unknown: expected a diagnostic containing both 'sub-component' and \
             'references unknown structure'; got: {:#?}",
            diags
        );
        assert_no_violation_format(&diags, "sub_component_unknown");
    }

    /// Per-emitter regression lock — solver Infeasible pass-through path
    /// (engine_eval.rs solver Infeasible pass-through).
    ///
    /// Locks the invariant that `eval()` never emits the `"constraint ... violated"` format
    /// from the solver Infeasible emitter. Also verifies via `MockConstraintSolver::counter_handle()`
    /// that the injected solver was actually dispatched.
    #[test]
    fn eval_diag_format_solver_infeasible() {
        let solver = MockConstraintSolver::new_infeasible(vec![Diagnostic::error(
            "infeasible: x has no satisfying assignment",
        )]);
        let (counter, diags) = run_solver_on_constrained_auto_param(solver);

        assert!(
            counter.load(Ordering::Relaxed) > 0,
            "solver_infeasible: MockConstraintSolver.solve() was never called; \
             the 'auto' param + constraint source may not trigger solver dispatch"
        );
        assert!(
            !diags.is_empty(),
            "solver_infeasible: engine emitted no diagnostics"
        );
        assert!(
            diags.iter().any(|d| d.severity == Severity::Error),
            "solver_infeasible: expected at least one Error-severity diagnostic; got: {:#?}",
            diags
        );
        assert_no_violation_format(&diags, "solver_infeasible");
    }

    /// Per-emitter regression lock — solver NoProgress pass-through path
    /// (engine_eval.rs solver NoProgress pass-through).
    ///
    /// Locks the invariant that `eval()` never emits the `"constraint ... violated"` format
    /// from the solver NoProgress emitter. Also verifies via `MockConstraintSolver::counter_handle()`
    /// that the injected solver was actually dispatched.
    #[test]
    fn eval_diag_format_solver_no_progress() {
        let solver = MockConstraintSolver::new_no_progress("iteration limit reached");
        let (counter, diags) = run_solver_on_constrained_auto_param(solver);

        assert!(
            counter.load(Ordering::Relaxed) > 0,
            "solver_no_progress: MockConstraintSolver.solve() was never called; \
             the 'auto' param + constraint source may not trigger solver dispatch"
        );
        assert!(
            !diags.is_empty(),
            "solver_no_progress: engine emitted no diagnostics"
        );
        assert!(
            diags.iter().any(|d| d.severity == Severity::Warning),
            "solver_no_progress: expected at least one Warning-severity diagnostic; got: {:#?}",
            diags
        );
        assert_no_violation_format(&diags, "solver_no_progress");
    }

    // --- task #2337 step-17: freshness diagnostic tests ---

    /// Helper: compile `source` the way production does and evaluate it on a
    /// trampoline-free engine twice:
    ///   1. Cold eval (all cells → Final).
    ///   2. Eval with a forced panic on `cell_id` (cell → Failed; cells that
    ///      depend on it → Pending via §9.2 propagation).
    ///
    /// A Failed or Pending cell is unreachable through the public pipeline
    /// (`EvalState::new` registers no trampoline that could fail), so the
    /// freshness tests drive [`freshness_diagnostics`] on this engine
    /// directly.
    ///
    /// `test-instrumentation` feature is enabled in dev-deps (Cargo.toml line 29).
    #[cfg(any(test, feature = "test-support"))]
    fn build_engine_with_failed_cell(
        source: &str,
        cell_id: ValueCellId,
    ) -> (reify_eval::Engine, CompiledDocument) {
        let parsed = reify_compiler::parse_with_stdlib(source, ModulePath::single("test"));
        let document = CompiledDocument::single_file(compile_like_production(&parsed));

        let checker = SimpleConstraintChecker;
        let mut engine = reify_eval::Engine::new(reify_eval::SolverPosture::SolverFree, Box::new(checker), None);

        // Pass 1: cold eval — initialises the cache (all cells → Final).
        let _ = engine.eval(document.module());

        // Inject forced panic and run a second full eval.
        engine.set_panic_on_eval(cell_id);
        let _ = engine.eval(document.module());
        // After pass 2: `cell_id` is Failed; its dependents are Pending.

        (engine, document)
    }

    /// (a) [`freshness_diagnostics`] must emit an ERROR diagnostic with
    /// `code == "computation-failed"` for a cell whose freshness is Failed
    /// (forced-panic via test-instrumentation).
    #[cfg(any(test, feature = "test-support"))]
    #[test]
    fn freshness_diagnostics_emits_failed_diagnostic_for_failed_cell() {
        // Force `Bracket.volume` (the only `let` in bracket_source) to fail.
        let volume_id = ValueCellId::new("Bracket", "volume");
        let source = reify_test_support::bracket_source();
        let (engine, document) = build_engine_with_failed_cell(source, volume_id.clone());

        let diagnostics = freshness_diagnostics(&engine, &document, source);

        let failed_diags: Vec<_> = diagnostics
            .iter()
            .filter(|d| {
                d.code
                    == Some(lsp_types::NumberOrString::String(
                        "computation-failed".to_string(),
                    ))
            })
            .collect();

        assert!(
            !failed_diags.is_empty(),
            "expected at least one 'computation-failed' ERROR diagnostic (got 0); \
             all diagnostics: {:#?}",
            diagnostics
        );

        // Pin that Bracket.volume's source span is among the failed diagnostics,
        // read off the compiled module rather than hardcoded (a line number
        // would drift if bracket_source changes, and stdlib templates may add
        // extra let cells in the future).
        let volume_span = document
            .module()
            .templates
            .iter()
            .flat_map(|t| t.value_cells.iter())
            .find(|vc| vc.id == volume_id)
            .map(|vc| vc.span)
            .expect("Bracket.volume cell must be present in compiled bracket_source");
        let volume_range = convert::span_to_range(source, volume_span);

        let covers_volume = failed_diags.iter().any(|d| d.range == volume_range);
        assert!(
            covers_volume,
            "expected a 'computation-failed' diagnostic anchored at Bracket.volume's range \
             ({:?}); failed diagnostics: {:#?}",
            volume_range, failed_diags
        );
        assert_eq!(
            failed_diags
                .iter()
                .find(|d| d.range == volume_range)
                .unwrap()
                .severity,
            Some(DiagnosticSeverity::ERROR),
            "computation-failed diagnostic for Bracket.volume must have ERROR severity"
        );
    }

    /// (b) [`freshness_diagnostics`] must emit at least one WARNING diagnostic
    /// with `code == "computation-pending"` for a cell that is Pending because its
    /// upstream dependency failed (Failed leaf → Pending consumer, arch §9.2).
    ///
    /// Setup: use a custom let-chain source (`S.base` → `S.derived`) so that
    /// `set_panic_on_eval(S.base)` (a let cell) causes `S.base` to fail and
    /// `S.derived` to become Pending.
    ///
    /// Note: `set_panic_on_eval` only affects `let` cells (evaluated in the
    /// let-binding evaluation loop) — not `param` cells.  Hence we use a
    /// dedicated let-chain source rather than bracket_source (where `width` is
    /// a param and would not be affected by `set_panic_on_eval`).
    #[cfg(any(test, feature = "test-support"))]
    #[test]
    fn freshness_diagnostics_emits_pending_diagnostic_for_pending_cell() {
        // Source with a let-chain: S.derived depends on S.base.
        // Forcing S.base (a let) to fail makes S.derived Pending (arch §9.2).
        let source = "structure S {\n    let base = 1.0\n    let derived = base + 1.0\n}";
        let base_id = ValueCellId::new("S", "base");
        let (engine, document) = build_engine_with_failed_cell(source, base_id);

        let diagnostics = freshness_diagnostics(&engine, &document, source);

        let pending_diags: Vec<_> = diagnostics
            .iter()
            .filter(|d| {
                d.code
                    == Some(lsp_types::NumberOrString::String(
                        "computation-pending".to_string(),
                    ))
            })
            .collect();

        assert!(
            !pending_diags.is_empty(),
            "expected at least one 'computation-pending' WARNING diagnostic \
             (S.derived is Pending because S.base failed), \
             got zero; all diagnostics: {:#?}",
            diagnostics
        );
        for d in &pending_diags {
            assert_eq!(
                d.severity,
                Some(DiagnosticSeverity::WARNING),
                "computation-pending diagnostic must have WARNING severity, got {:?}",
                d.severity
            );
        }
    }

    /// (b2) The `computation-pending` diagnostic message must embed the upstream
    /// cell name (e.g. `"S.base"`) so the user sees which dependency failed.
    ///
    /// Setup is identical to the sibling test above: `S.base` → `S.derived`
    /// let-chain; force `S.base` Failed; `S.derived` becomes Pending.
    ///
    /// Asserts:
    ///   (i)   at least one `computation-pending` diagnostic exists.
    ///   (ii)  its `message` starts with the static prefix
    ///         `"computation pending: upstream dependency failed"` (backward-
    ///         compatible prefix that editor integrations may match on).
    ///   (iii) its `message` contains the parenthesized suffix
    ///         `"(because S.base failed)"` — pinning the exact user-visible
    ///         wording the enrichment introduces.
    #[cfg(any(test, feature = "test-support"))]
    #[test]
    fn pending_diagnostic_message_includes_upstream_cell_name() {
        // Same let-chain source and setup as the sibling pending-diagnostic test.
        let source = "structure S {\n    let base = 1.0\n    let derived = base + 1.0\n}";
        let base_id = ValueCellId::new("S", "base");
        let (engine, document) = build_engine_with_failed_cell(source, base_id);

        let diagnostics = freshness_diagnostics(&engine, &document, source);

        let pending_diags: Vec<_> = diagnostics
            .iter()
            .filter(|d| {
                d.code
                    == Some(lsp_types::NumberOrString::String(
                        "computation-pending".to_string(),
                    ))
            })
            .collect();

        // (i) At least one pending diagnostic must exist.
        assert!(
            !pending_diags.is_empty(),
            "expected at least one 'computation-pending' diagnostic \
             (S.derived is Pending because S.base failed); \
             got zero; all diagnostics: {:#?}",
            diagnostics
        );

        for d in &pending_diags {
            // (ii) Prefix must be preserved for backward compatibility.
            assert!(
                d.message
                    .starts_with("computation pending: upstream dependency failed"),
                "computation-pending message must start with the static prefix; \
                 got: {:?}",
                d.message
            );

            // (iii) The parenthesized "(because S.base failed)" suffix must appear
            //       in the message — pins the exact wording the enrichment introduces.
            assert!(
                d.message.contains("(because S.base failed)"),
                "computation-pending message must contain \"(because S.base failed)\" \
                 (parenthesized upstream cell name); got: {:?}",
                d.message
            );
        }
    }

    /// (c) A normal evaluation (all cells Final) must produce zero freshness-code
    /// diagnostics.  This covers both Final (success) and the Intermediate case
    /// (Intermediate → no emission, arch §7.2): since a completed eval leaves all
    /// cells Final, no computation-* diagnostics should appear.
    ///
    /// This test passes both before and after step-18 (it is a negative assertion
    /// that guards against spurious fresh-start emission).
    #[test]
    fn normal_eval_emits_no_freshness_diagnostics() {
        let mut state = EvalState::new();
        let uri = test_uri();
        let source = reify_test_support::bracket_source();

        let result = compute_diagnostics_with_state(&mut state, source, &uri);

        let freshness_diags: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                matches!(&d.code,
                    Some(lsp_types::NumberOrString::String(s))
                        if s == "computation-failed" || s == "computation-pending"
                )
            })
            .collect();

        assert!(
            freshness_diags.is_empty(),
            "normal (all-Final) eval must produce zero freshness-code diagnostics; \
             got: {:#?}",
            freshness_diags
        );
    }

    // ── specialization-scope LSP regression locks (task 2371) ──────────────
    //
    // Each test builds a ParsedModule with a specialization scope
    // (`MemberDecl::Sub { body: Some(_) }`), drives it through
    // `reify_compiler::compile_with_stdlib`, converts every compiler diagnostic
    // through `convert::convert_diagnostic` (mirroring the compile stage of
    // `compute_diagnostics_with_state`), then filters to
    // `code == "SpecializationForbiddenDecl"` before asserting.
    //
    // AST-builder helpers are imported from
    // `reify_test_support::specialization_fixtures` — the canonical shared
    // module that eliminates the prior duplication across compiler and LSP
    // test files.

    #[test]
    fn find_unique_unconsumed_match_excludes_consumed_indices_and_panics_when_pool_is_exhausted() {
        use std::panic::AssertUnwindSafe;

        // D0: message embeds three quoted tokens ('param', 'foo', 'baz') so that
        // a naive substring scan without a consumed-set would match D0 for both
        // ("param", "foo") and ("param", "baz") queries — simulating the
        // bijection-violation scenario.
        let d0 = lsp_types::Diagnostic {
            message: "'param' decl 'foo' seen alongside 'baz' in scope".to_string(),
            ..Default::default()
        };
        // D1: message embeds 'sub' and 'bar'.
        let d1 = lsp_types::Diagnostic {
            message: "'sub' decl 'bar' is not permitted".to_string(),
            ..Default::default()
        };
        let forbidden = vec![d0, d1];

        // (a) Happy path — empty consumed set: each query returns the unique index.
        let consumed: std::collections::HashSet<usize> = std::collections::HashSet::new();
        let idx0 = find_unique_unconsumed_match(&forbidden, &consumed, "param", "foo");
        assert_eq!(idx0, 0);

        let mut consumed_after = std::collections::HashSet::<usize>::new();
        consumed_after.insert(0);
        let idx1 = find_unique_unconsumed_match(&forbidden, &consumed_after, "sub", "bar");
        assert_eq!(idx1, 1);

        // (b) Bijection-violation path — with index 0 consumed, a second query for
        // ("param", "foo") must panic: no unconsumed diagnostic contains both tokens.
        let forbidden_ref = &forbidden;
        let consumed_ref = consumed_after.clone();
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            find_unique_unconsumed_match(forbidden_ref, &consumed_ref, "param", "foo")
        }));
        assert!(
            result.is_err(),
            "expected panic when the only matching diagnostic is already consumed"
        );
    }

    /// Find the unique index in `forbidden` of an unconsumed diagnostic whose message
    /// contains both `'{kind}'` and `'{name}'`. Panics if zero or more than one such
    /// diagnostic exists in the unconsumed pool.
    ///
    /// Used by `assert_specialization_forbidden` to enforce a bijection between
    /// expected `(kind, name, position)` entries and `SpecializationForbiddenDecl`
    /// diagnostics — each expected entry consumes a distinct diagnostic.
    fn find_unique_unconsumed_match(
        forbidden: &[lsp_types::Diagnostic],
        consumed: &std::collections::HashSet<usize>,
        kind: &str,
        name: &str,
    ) -> usize {
        let matches: Vec<usize> = forbidden
            .iter()
            .enumerate()
            .filter(|(idx, d)| {
                !consumed.contains(idx)
                    && d.message.contains(&format!("'{kind}'"))
                    && d.message.contains(&format!("'{name}'"))
            })
            .map(|(idx, _)| idx)
            .collect();

        assert_eq!(
            matches.len(),
            1,
            "expected exactly one unconsumed SpecializationForbiddenDecl diagnostic \
             containing kind='{kind}' and name='{name}'; found {}; \
             matched indices: {matches:#?}; consumed: {consumed:?}; \
             all diagnostics: {forbidden:#?}",
            matches.len()
        );

        matches[0]
    }

    /// Drive the specialization-scope pipeline for `body` (the contents of a
    /// `sub scope : Foo { body }` node inside structure S) and assert that the
    /// resulting LSP diagnostics with code `"SpecializationForbiddenDecl"` match
    /// `expected` exactly.
    ///
    /// For each `(kind, name)` pair the helper asserts that the compiler
    /// message contains both `"'{kind}'"` and `"'{name}'"` as substrings
    /// (mirrors compiler-side substring style established by these tests in
    /// specialization_scope_check.rs:
    /// - `validate_module_emits_forbidden_decl_diagnostic_for_param_inside_specialization_scope`
    /// - `validate_module_emits_forbidden_decl_diagnostic_for_port_inside_specialization_scope`
    /// - `validate_module_emits_forbidden_decl_diagnostic_for_bare_sub_inside_specialization_scope`
    /// - `validate_module_emits_diagnostic_for_each_forbidden_decl_in_nested_specialization_scope`).
    ///
    /// The canonical message
    /// format is pinned solely by compiler-side tests; the LSP layer checks
    /// presence-only, eliminating the dual-edit ratchet that arises from
    /// re-asserting spec-section wording at multiple layers.
    ///
    /// Pairing is by content: for each `(kind, name, expected_pos)` in
    /// `expected` the helper finds the unique diagnostic in `forbidden` whose
    /// message contains both `"'{kind}'"` and `"'{name}'"`.  If no diagnostic
    /// or more than one diagnostic matches, the assertion fails immediately with
    /// a clear message — making any compiler message-format reshuffle that
    /// still embeds both tokens self-evident rather than hiding behind a
    /// sort-key drift.
    ///
    /// Furthermore, each expected entry consumes a distinct diagnostic: once a
    /// diagnostic has been paired to an expected entry, it is excluded from
    /// subsequent iterations' match pool.  Combined with the early
    /// `forbidden.len() == expected.len()` check above, this guarantees a
    /// bijection between `expected` and `forbidden` — no two expected entries
    /// can silently pair to the same diagnostic, and no diagnostic in `forbidden`
    /// can go unmatched.
    ///
    /// Additionally asserts for every matched diagnostic:
    /// - severity `ERROR`, source `"reify"`
    /// - `range.start` equals the expected `Position` for that violation
    ///   (explicit witness that the fixture span was carried through
    ///   `convert_diagnostic` + `offset_to_position` correctly; also
    ///   guarantees distinctness of starts for sibling violations since the
    ///   expected Positions are all distinct)
    /// - non-degenerate range: `range.start != range.end`
    ///
    /// Pass `expected = &[]` to assert that no such diagnostic is emitted.
    fn assert_specialization_forbidden(
        body: Vec<reify_ast::MemberDecl>,
        expected: &[(&str, &str, lsp_types::Position)],
    ) {
        use lsp_types::{DiagnosticSeverity, NumberOrString};
        use reify_test_support::specialization_fixtures::*;

        let parsed = parsed_module_with_structure_members(vec![make_sub_with_body(
            "scope",
            dummy_span(),
            body,
        )]);
        let compiled = compile_like_production(&parsed);
        let source = source_stub();
        let uri = test_uri();

        let forbidden: Vec<lsp_types::Diagnostic> = compiled
            .diagnostics
            .iter()
            .map(|d| convert::convert_diagnostic(d, &source, &uri))
            .filter(|d| {
                d.code
                    == Some(NumberOrString::String(
                        "SpecializationForbiddenDecl".to_string(),
                    ))
            })
            .collect();

        assert_eq!(
            forbidden.len(),
            expected.len(),
            "expected {} SpecializationForbiddenDecl diagnostic(s), got {}: {:#?}",
            expected.len(),
            forbidden.len(),
            forbidden
        );

        // Pair by content: for each expected (kind, name, pos) find the unique
        // unconsumed diagnostic whose message contains both quoted tokens.
        // `consumed` tracks which indices have already been paired, enforcing
        // the bijection — a sort-key drift can never silently mispair violations.
        let mut consumed = std::collections::HashSet::<usize>::new();
        for (kind, name, expected_pos) in expected {
            let idx = find_unique_unconsumed_match(&forbidden, &consumed, kind, name);
            consumed.insert(idx);

            let d = &forbidden[idx];

            assert_eq!(
                d.severity,
                Some(DiagnosticSeverity::ERROR),
                "expected ERROR severity; diagnostic: {d:#?}"
            );
            assert_eq!(
                d.source.as_deref(),
                Some("reify"),
                "expected source 'reify'; diagnostic: {d:#?}"
            );
            assert_eq!(
                d.range.start, *expected_pos,
                "range.start must equal expected Position; \
                 got {:?}, want {:?}; diagnostic: {d:#?}",
                d.range.start, expected_pos
            );
            assert_ne!(
                d.range.start, d.range.end,
                "range must be non-degenerate; got start={:?} end={:?}",
                d.range.start, d.range.end
            );
        }
    }

    /// LSP regression lock (task 2371, step-7): a specialization scope containing
    /// only permitted declarations (`let` and `constraint`) must produce ZERO LSP
    /// diagnostics with code `"SpecializationForbiddenDecl"`.
    ///
    /// Pins the converse contract at the LSP layer: permitted decls must never
    /// surface this code, regardless of what unrelated diagnostics the compile
    /// pipeline emits (those are ignored by the code filter).
    #[test]
    fn lsp_compute_diagnostics_emits_no_specialization_forbidden_decl_for_permitted_only_spec_scope()
     {
        use reify_test_support::specialization_fixtures::*;
        assert_specialization_forbidden(vec![make_let("m"), make_constraint()], &[]);
    }

    /// LSP regression lock (task 2371, step-9): a specialization scope with three
    /// sibling forbidden declarations (param, port, bare sub) surfaces exactly THREE
    /// distinct LSP ERROR diagnostics with code `"SpecializationForbiddenDecl"` —
    /// one per violation — each with a distinguishable non-zero range.
    ///
    /// Mirrors the compiler-side test
    /// `validate_module_emits_one_diagnostic_per_sibling_forbidden_decl_in_same_body`
    /// and locks the per-violation 1-LSP-diagnostic contract end-to-end: the LSP
    /// wire form must NOT collapse sibling violations.
    #[test]
    fn lsp_compute_diagnostics_surfaces_one_specialization_forbidden_decl_per_sibling_violation() {
        use reify_test_support::specialization_fixtures::*;
        use tower_lsp::lsp_types::Position;
        // source_stub() = " ".repeat(120) — single-line ASCII, so byte offset N
        // maps to Position::new(0, N) via offset_to_position (UTF-8 + UTF-16
        // collapse for pure ASCII).
        assert_specialization_forbidden(
            vec![
                make_param("x", param_span()),
                make_port("p", port_span()),
                make_sub_bare("child", sub_span()),
            ],
            &[
                ("param", "x", Position::new(0, 30)), // param_span = SourceSpan::new(30, 50)
                ("port", "p", Position::new(0, 60)),  // port_span  = SourceSpan::new(60, 80)
                ("sub", "child", Position::new(0, 90)), // sub_span   = SourceSpan::new(90, 110)
            ],
        );
    }

    /// (d) **Separation regression** — constraint-violation source must NOT produce
    /// any `computation-failed` diagnostics; the existing `constraint <id> violated`
    /// diagnostics must still appear.
    ///
    /// Guards arch §9.3: constraint violations route through `Satisfaction::Violated`,
    /// NOT through `Freshness::Failed`.  This test passes both before and after
    /// step-18, ensuring the implementation never routes violations through the
    /// freshness channel.
    #[test]
    fn constraint_violation_does_not_produce_computation_failed() {
        let mut state = EvalState::new();
        let uri = test_uri();
        let source_violating = reify_test_support::bracket_source_violating();

        let result = compute_diagnostics_with_state(&mut state, &source_violating, &uri);

        // (i) The existing constraint-violated diagnostic must be present.
        let constraint_errors: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::ERROR)
                    && d.message.to_lowercase().contains("constraint")
                    && d.message.to_lowercase().contains("violated")
            })
            .collect();
        assert!(
            !constraint_errors.is_empty(),
            "violating source must produce at least one constraint-violated ERROR; \
             got: {:#?}",
            result.diagnostics
        );

        // (ii) Zero `computation-failed` diagnostics — constraint violations
        //      must NEVER route through the freshness channel.
        let computation_failed_diags: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.code
                    == Some(lsp_types::NumberOrString::String(
                        "computation-failed".to_string(),
                    ))
            })
            .collect();
        assert!(
            computation_failed_diags.is_empty(),
            "constraint-violation source must produce ZERO 'computation-failed' diagnostics \
             (arch §9.3 separation); got: {:#?}",
            computation_failed_diags
        );
    }

    /// Posture lock (PRD `compute-fea-hardening.md` task C1, INV-FEA-1) for
    /// the trampoline-free posture — see [`compute_diagnostics_with_state`]'s
    /// doc comment for the authoritative posture writeup; this test is its
    /// executable contract. Over the FEA-bearing [`FEA_BEARING_SRC`] fixture,
    /// locks that the resulting `Indeterminate` FEA constraint produces
    /// neither a false violation nor a false pass (see
    /// [`assert_no_false_violation_or_pass`]). GREEN before and after: this
    /// locks pre-existing gate behaviour, not new runtime behaviour.
    ///
    /// The posture itself is read off the pipeline's own result. The engine
    /// reports a missing compute trampoline
    /// (`DiagnosticCode::NoRegisteredComputeTrampoline`) at Warning if and
    /// only if its compute registry is entirely empty, and at Error otherwise
    /// (`reify_eval::Engine::soft_no_trampoline_diagnostic`; the rule is
    /// pinned upstream by the Warning/Error pair in
    /// `crates/reify-eval/tests/compute_dispatch_registry.rs`). So at least
    /// one such diagnostic, every one at Warning, proves that the engine the
    /// pipeline actually used can dispatch no compute target at all: every
    /// target the production bundle registers today, and any it adds later.
    ///
    /// **Also the BT8 REVERSE lock** (task #6798, PRD
    /// `driver-contract-implementation.md` leaf pi / §5 BT8 / §12 matrix
    /// ruling 2): because that registry-empty observation covers every
    /// target, it doubles as the lock that injecting the real
    /// `SimpleConstraintChecker` at compile time (that leaf's change) does
    /// not disturb the Leo-ratified trampoline-free posture. Matrix ruling 2
    /// retires the CLI-side FEA lock but explicitly KEEPS this LSP-side
    /// subtraction. `FEA_BEARING_SRC` has no `auto:` type parameter, so the
    /// injected compile-time checker is never even consulted on it — the
    /// checker swap is a no-op here by construction (see
    /// [`compute_diagnostics_with_state`]'s "## Compile-time checker" doc
    /// section), which is exactly why this stays a posture lock rather than
    /// a BT8-forward-style divergence test: the compile-time checker change
    /// never touches the eval-time Engine built by [`EvalState::new`].
    #[test]
    fn fea_bearing_constraint_produces_no_false_violation_or_false_pass() {
        let parsed = reify_compiler::parse_with_stdlib(FEA_BEARING_SRC, ModulePath::single("test"));
        let compiled = compile_like_production(&parsed);

        // Guard: the fixture must compile with zero errors, so the
        // Indeterminate result asserted below is attributable to
        // trampoline-free body-inlining (the documented posture), not an
        // upstream stdlib-resolution failure that happens to also produce
        // `undef` for the wrong reason.
        let compile_errors: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            compile_errors.is_empty(),
            "FEA_BEARING_SRC must compile without errors; got: {compile_errors:#?}"
        );

        let result =
            compute_diagnostics_with_state(&mut EvalState::new(), FEA_BEARING_SRC, &test_uri());

        let no_trampoline_code = Some(lsp_types::NumberOrString::String(
            "NoRegisteredComputeTrampoline".to_string(),
        ));
        let no_trampoline: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| d.code == no_trampoline_code)
            .collect();
        assert!(
            !no_trampoline.is_empty(),
            "the FEA-bearing fixture calls an @optimized solver, so the engine \
             must report that no compute trampoline is registered for it; got \
             diagnostics: {:#?}",
            result.diagnostics
        );
        assert!(
            no_trampoline
                .iter()
                .all(|d| d.severity == Some(DiagnosticSeverity::WARNING)),
            "every missing-trampoline diagnostic must be a WARNING: the engine \
             picks Warning only when its compute registry is empty, so an \
             ERROR means the engine the pipeline used has a compute \
             trampoline registered, breaking the trampoline-free posture (and, \
             since task #6798, the compile-time checker injection must not \
             disturb it); got: {no_trampoline:#?}"
        );

        let check_result = result
            .check_result
            .as_ref()
            .expect("the pipeline evaluated FEA_BEARING_SRC, so it must carry its CheckResult");
        assert_no_false_violation_or_pass(&result.diagnostics, check_result);
    }

    /// Shared assertion for
    /// [`fea_bearing_constraint_produces_no_false_violation_or_false_pass`]
    /// (see that test's doc for the full rationale). Given the pipeline's
    /// diagnostics and its `CheckResult` for the same content, assert: (a)
    /// no diagnostic message equals the exact text
    /// [`constraint_violated_message`] would produce for any constraint (no
    /// false violation, matched via the same formatter production uses, not
    /// a drift-prone substring); (b) zero `Violated` and zero `Satisfied`
    /// constraints, with at least one `Indeterminate` (no false pass on any
    /// individual constraint, and not silently missing or all-satisfied).
    /// The three counts are tallied via an exhaustive `match` (no wildcard
    /// arm) on `Satisfaction`, so this fn fails to *compile* — rather than
    /// silently passing — the moment `Satisfaction` grows a fourth variant.
    fn assert_no_false_violation_or_pass(
        diagnostics: &[lsp_types::Diagnostic],
        check_result: &reify_eval::CheckResult,
    ) {
        let would_be_violated_msgs: Vec<String> = check_result
            .constraint_results
            .iter()
            .map(constraint_violated_message)
            .collect();
        let false_violations: Vec<_> = diagnostics
            .iter()
            .filter(|d| would_be_violated_msgs.contains(&d.message))
            .collect();
        assert!(
            false_violations.is_empty(),
            "the pipeline must not report a false violation for an \
             Indeterminate FEA constraint; got: {false_violations:#?}"
        );

        // Exhaustive `match` (no wildcard arm) — see this fn's doc comment
        // for why that alone suffices as the variant-drift guard.
        let (violated_count, satisfied_count, indeterminate_count) =
            check_result.constraint_results.iter().fold(
                (0usize, 0usize, 0usize),
                |(violated, satisfied, indeterminate), e| match e.satisfaction {
                    Satisfaction::Violated => (violated + 1, satisfied, indeterminate),
                    Satisfaction::Satisfied => (violated, satisfied + 1, indeterminate),
                    Satisfaction::Indeterminate => (violated, satisfied, indeterminate + 1),
                },
            );

        assert_eq!(
            violated_count, 0,
            "FEA-only fixture must have zero Violated constraints; got \
             constraint_results: {:#?}",
            check_result.constraint_results
        );
        assert_eq!(
            satisfied_count, 0,
            "every FEA-result constraint must be Indeterminate under the \
             trampoline-free posture, never Satisfied — otherwise a \
             per-constraint false pass on a subset of the fixture's \
             constraints would slip through; got constraint_results: {:#?}",
            check_result.constraint_results
        );
        assert!(
            indeterminate_count >= 1,
            "expected >= 1 Indeterminate constraint (FEA-result constraint \
             under the trampoline-free posture); got 0 — the constraint may be \
             silently Satisfied (false pass) or missing entirely. \
             constraint_results: {:#?}",
            check_result.constraint_results
        );
    }

    /// RED→GREEN driver for task 5078 (PRD `compute-fea-hardening.md` task
    /// C2). Under the trampoline-free posture (see
    /// [`compute_diagnostics_with_state`]'s doc comment), an FEA-result
    /// constraint checks as `Satisfaction::Indeterminate` and — absent this
    /// hint — produces no diagnostic at all, silently indistinguishable
    /// from "no constraint" (neither the `violated_messages` skip-set nor
    /// the span-aware `Satisfaction::Violated` ERROR loop emit anything for
    /// `Indeterminate`). This locks that `compute_diagnostics_with_state`
    /// emits at least one `Severity::Info` hint, and never more than the
    /// fixture's `Indeterminate` count, over the FEA-only
    /// [`FEA_BEARING_SRC`] fixture, anchored to a constraint span, with the
    /// exact wording and source specified by the task.
    ///
    /// Deliberately does NOT assert `hints.len() == indeterminate_count`:
    /// that equivalence only holds because this fixture happens to contain
    /// exclusively FEA-derived constraints, and would spuriously fail if a
    /// future edit added a non-FEA `Indeterminate` control (e.g. an `auto`
    /// param) to it, even though the discriminator would still be behaving
    /// correctly. The exact per-constraint count for THIS fixture (2) is
    /// separately pinned by `fea_hint_two_fea_constraints_each_get_distinct_span_hint`,
    /// and FEA-vs-non-FEA discrimination itself is pinned by
    /// `fea_hint_excludes_auto_param_indeterminate_and_dedups_per_constraint`.
    #[test]
    fn fea_indeterminate_constraint_emits_info_hint() {
        let result =
            compute_diagnostics_with_state(&mut EvalState::new(), FEA_BEARING_SRC, &test_uri());

        let hints: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::INFORMATION)
                    && d.code
                        == Some(lsp_types::NumberOrString::String(
                            FEA_NOT_EVALUATED_CODE.to_string(),
                        ))
            })
            .collect();
        for hint in &hints {
            assert_eq!(
                hint.source,
                Some("reify".to_string()),
                "FEA hint must carry source \"reify\"; got: {hint:#?}"
            );
            // The `hints` filter above identifies by `code` (a
            // wording-independent handle — see `FEA_NOT_EVALUATED_CODE`'s
            // doc comment), so it no longer pins the exact message text.
            // Assert it here instead, once each diagnostic is already known
            // to be the FEA hint, so the task's exact-wording requirement
            // stays locked by a real test.
            assert_eq!(
                hint.message, FEA_NOT_EVALUATED_HINT,
                "FEA hint must carry the exact task-specified wording; got: {hint:#?}"
            );
        }

        // Compute the expected count dynamically (not a hardcoded magic
        // number): count the Indeterminate constraints in the CheckResult the
        // pipeline returned for this content.
        let check_result = result
            .check_result
            .as_ref()
            .expect("the pipeline evaluated FEA_BEARING_SRC, so it must carry its CheckResult");
        let indeterminate_count = check_result
            .constraint_results
            .iter()
            .filter(|e| e.satisfaction == Satisfaction::Indeterminate)
            .count();
        assert!(
            indeterminate_count >= 1,
            "fixture sanity: expected >= 1 Indeterminate constraint; got \
             constraint_results: {:#?}",
            check_result.constraint_results
        );

        // Not `assert_eq!(hints.len(), indeterminate_count)`: that equates
        // "hint count" with "raw Indeterminate count", which only holds
        // because this fixture is FEA-only. Assert existence (not vacuous)
        // and an upper bound (never more hints than Indeterminate entries,
        // since every hint comes from one) instead — see this test's doc
        // comment for why the exact per-fixture count lives elsewhere.
        assert!(
            !hints.is_empty(),
            "expected at least one FEA-not-evaluated hint over the FEA-only \
             fixture; got 0 (constraint_results: {:#?})",
            check_result.constraint_results
        );
        assert!(
            hints.len() <= indeterminate_count,
            "got more FEA-not-evaluated hints ({}) than Indeterminate \
             constraints ({indeterminate_count}) in the fixture — a hint \
             must never fire for a non-Indeterminate constraint; got hints: \
             {:#?}",
            hints.len(),
            hints
        );

        for hint in &hints {
            assert!(
                hint.range.start != hint.range.end,
                "hint range must be anchored to the constraint's span, not a \
                 default/empty range; got: {hint:#?}"
            );
        }
    }

    /// RED→GREEN driver for task 5078 step-3/step-4 (PRD
    /// `compute-fea-hardening.md` task C2): pins that the FEA "not
    /// evaluated in editor" hint (i) collapses to exactly ONE hint per
    /// constraint even when that constraint's expression references the
    /// FEA-derived value more than once (per-constraint, not per-value-ref,
    /// dedup), and (ii) does NOT fire on an `Indeterminate` constraint whose
    /// value is not FEA-derived. A genuinely-unresolved `auto` param has no
    /// solver attached in the LSP's engine (`EvalState::new` never calls
    /// `with_solver`), so it is *also* `Indeterminate` — but for a
    /// different reason than the trampoline-free posture documented on
    /// [`compute_diagnostics_with_state`], and the hint must not confuse the
    /// two causes.
    ///
    /// RED against step-2's naive impl: with no FEA-dependence
    /// discrimination, step-2 emits one hint per `Indeterminate`
    /// `constraint_results` entry, i.e. TWO hints here (one for the
    /// compound FEA constraint, one for the unrelated `gap` auto-param
    /// constraint) — this test requires exactly one.
    #[test]
    fn fea_hint_excludes_auto_param_indeterminate_and_dedups_per_constraint() {
        let uri = test_uri();

        let parsed =
            reify_compiler::parse_with_stdlib(FEA_WITH_AUTO_PARAM_SRC, ModulePath::single("test"));
        let compiled = compile_like_production(&parsed);

        // Guard fixture validity like C1's lock: a fixture typo must fail
        // loudly here rather than making the assertions below vacuous.
        let compile_errors: Vec<_> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            compile_errors.is_empty(),
            "fixture sanity: FEA_WITH_AUTO_PARAM_SRC must compile without errors; \
             got: {compile_errors:#?}"
        );

        let result =
            compute_diagnostics_with_state(&mut EvalState::new(), FEA_WITH_AUTO_PARAM_SRC, &uri);

        let hints: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::INFORMATION)
                    && d.code
                        == Some(lsp_types::NumberOrString::String(
                            FEA_NOT_EVALUATED_CODE.to_string(),
                        ))
            })
            .collect();

        // Fixture sanity: both constraints must actually be Indeterminate
        // under the LSP's no-solver engine (2 total), so the assertion
        // below on `hints.len() == 1` is a genuine discrimination check,
        // not a vacuous pass because only one constraint was Indeterminate
        // to begin with.
        let check_result = result
            .check_result
            .as_ref()
            .expect("the pipeline evaluated the fixture, so it must carry its CheckResult");
        let indeterminate_count = check_result
            .constraint_results
            .iter()
            .filter(|e| e.satisfaction == Satisfaction::Indeterminate)
            .count();
        assert_eq!(
            indeterminate_count, 2,
            "fixture sanity: expected 2 Indeterminate constraints (the \
             compound FEA constraint + the gap auto-param constraint); got \
             constraint_results: {:#?}",
            check_result.constraint_results
        );

        assert_eq!(
            hints.len(),
            1,
            "expected exactly one FEA hint: the compound FEA constraint's \
             two `peak_stress` refs must dedup to one hint, and the \
             unrelated `gap` auto-param constraint (Indeterminate for a \
             non-FEA reason) must be excluded entirely; got {} hints: {:#?}",
            hints.len(),
            hints
        );

        // Belt-and-suspenders: directly confirm the surviving hint is not
        // anchored to the `gap > 1mm` constraint's span (identify that
        // constraint's span by slicing its source text out of the fixture,
        // rather than assuming declaration order).
        let gap_constraint_span = compiled
            .templates
            .iter()
            .flat_map(|t| t.constraints.iter())
            .find(|c| {
                FEA_WITH_AUTO_PARAM_SRC[c.span.start as usize..c.span.end as usize].contains("gap")
            })
            .map(|c| c.span)
            .expect("fixture sanity: expected a constraint referencing `gap`");
        let gap_range = convert::span_to_range(FEA_WITH_AUTO_PARAM_SRC, gap_constraint_span);
        assert!(
            !hints.iter().any(|h| h.range == gap_range),
            "no FEA hint should be anchored to the auto-param `gap` \
             constraint's span ({gap_range:?}); got hints: {hints:#?}"
        );
    }

    /// Amendment regression lock (task 5078, PRD `compute-fea-hardening.md`
    /// C2): the FEA "not evaluated in editor" Info hint must not double up
    /// with a freshness diagnostic (`computation-pending` /
    /// `computation-failed`, arch §7.1/§9.2, emitted by
    /// [`freshness_diagnostics`]) for the same underlying unevaluated FEA
    /// value cell over the [`FEA_BEARING_SRC`] fixture.
    ///
    /// Under the trampoline-free posture, an unregistered `@optimized`
    /// target's handling in `engine_eval.rs` (the "no registered compute
    /// trampoline (falling back to body-inlining)" branch) emits its own
    /// `Severity::Error` diagnostic and falls through to ordinary
    /// expression evaluation — it does NOT call `mark_failed` /
    /// `mark_pending` the way a *registered*-but-failed trampoline dispatch
    /// does. So the FEA-derived value cells (`result`, `peak_stress`)
    /// resolve to `Freshness::Final`, not `Pending`/`Failed`, and the
    /// freshness loop has nothing to say about them. This test locks that
    /// observation so a future change to the unregistered-target fallback
    /// path cannot silently reintroduce duplicated/noisy editor
    /// diagnostics without failing a test.
    #[test]
    fn fea_hint_does_not_duplicate_as_freshness_diagnostic() {
        let uri = test_uri();
        let mut state = EvalState::new();
        let result = compute_diagnostics_with_state(&mut state, FEA_BEARING_SRC, &uri);

        let hints: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::INFORMATION)
                    && d.code
                        == Some(lsp_types::NumberOrString::String(
                            FEA_NOT_EVALUATED_CODE.to_string(),
                        ))
            })
            .collect();
        assert!(
            !hints.is_empty(),
            "fixture sanity: expected at least one FEA Info hint; got: {:#?}",
            result.diagnostics
        );

        let freshness_codes = [
            lsp_types::NumberOrString::String("computation-pending".to_string()),
            lsp_types::NumberOrString::String("computation-failed".to_string()),
        ];
        let freshness_diags: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| d.code.as_ref().is_some_and(|c| freshness_codes.contains(c)))
            .collect();
        assert!(
            freshness_diags.is_empty(),
            "FEA-bearing fixture must not ALSO produce freshness diagnostics \
             (computation-pending/computation-failed) alongside the Info \
             hint — got: {freshness_diags:#?}"
        );
    }

    /// Amendment (reviewer finding, task 5078): pins that TWO separate
    /// FEA-dependent `Indeterminate` constraints each get their OWN hint,
    /// anchored to their OWN distinct constraint span — not collapsed into
    /// one, and not both anchored to the same span. [`FEA_BEARING_SRC`]
    /// declares exactly two constraints over the same FEA-derived
    /// `peak_stress` cell (`peak_stress < 1MPa` and `peak_stress <
    /// 100MPa`), so this is the natural fixture for it.
    ///
    /// This is the scenario most sensitive to a regression in the upstream
    /// "at most one `constraint_results` entry per constraint id" invariant
    /// that the emission loop's dedup-elision rationale (in
    /// `fea_hint::fea_not_evaluated_hints`) relies on instead of an
    /// explicit `(id, label)` guard: a regression there could plausibly
    /// collapse two constraints' entries into one, or misattribute one
    /// hint's span — `fea_indeterminate_constraint_emits_info_hint`'s
    /// count-only assertion would not by itself catch a same-span collapse.
    #[test]
    fn fea_hint_two_fea_constraints_each_get_distinct_span_hint() {
        let uri = test_uri();
        let parsed =
            reify_compiler::parse_with_stdlib(FEA_BEARING_SRC, ModulePath::single("test"));
        let compiled = compile_like_production(&parsed);

        let mut state = EvalState::new();
        let result = compute_diagnostics_with_state(&mut state, FEA_BEARING_SRC, &uri);

        // Locate each of FEA_BEARING_SRC's two known constraints by slicing
        // its own source span (not by assuming declaration order). "< 1MPa"
        // is not a substring of "< 100MPa" (the digits between `<` and `M`
        // differ), so these needles are unambiguous.
        let find_span = |needle: &str| {
            compiled
                .templates
                .iter()
                .flat_map(|t| t.constraints.iter())
                .find(|c| {
                    FEA_BEARING_SRC[c.span.start as usize..c.span.end as usize].contains(needle)
                })
                .map(|c| c.span)
                .unwrap_or_else(|| {
                    panic!("fixture sanity: expected a constraint containing {needle:?}")
                })
        };
        let range_1mpa = convert::span_to_range(FEA_BEARING_SRC, find_span("< 1MPa"));
        let range_100mpa = convert::span_to_range(FEA_BEARING_SRC, find_span("< 100MPa"));
        assert_ne!(
            range_1mpa, range_100mpa,
            "fixture sanity: FEA_BEARING_SRC's two constraints must have \
             distinct spans"
        );

        let hints: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| {
                d.severity == Some(DiagnosticSeverity::INFORMATION)
                    && d.code
                        == Some(lsp_types::NumberOrString::String(
                            FEA_NOT_EVALUATED_CODE.to_string(),
                        ))
            })
            .collect();

        assert_eq!(
            hints.len(),
            2,
            "expected exactly two FEA hints, one per FEA-dependent \
             constraint; got {} hints: {:#?}",
            hints.len(),
            hints
        );
        assert!(
            hints.iter().any(|h| h.range == range_1mpa),
            "expected a hint anchored to the `peak_stress < 1MPa` \
             constraint's own span ({range_1mpa:?}); got hints: {hints:#?}"
        );
        assert!(
            hints.iter().any(|h| h.range == range_100mpa),
            "expected a hint anchored to the `peak_stress < 100MPa` \
             constraint's own span ({range_100mpa:?}); got hints: {hints:#?}"
        );
        assert_ne!(
            hints[0].range, hints[1].range,
            "the two hints must be anchored to two distinct spans, not both \
             collapsed onto the same one; got hints: {hints:#?}"
        );
    }
}
