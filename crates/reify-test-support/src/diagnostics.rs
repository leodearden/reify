//! Filters and assertions over compiler and evaluator diagnostics.

use reify_core::{Diagnostic, DiagnosticCode, Severity};

/// Filter a diagnostic slice to only `Severity::Error` entries.
///
/// This is the primitive; [`errors_only`] is the convenience wrapper
/// that takes a `&CompiledModule`.
pub fn collect_errors(diagnostics: &[Diagnostic]) -> Vec<&Diagnostic> {
    diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

/// Every diagnostic in the slice carrying `code`, in input order.
///
/// Matches on the structured CODE, never on message text: a coded
/// diagnostic's message is explicitly not a stable contract, so a text match
/// would break on rewording rather than on behaviour.
///
/// Severity-blind, unlike [`collect_errors`].
pub fn diags_with_code(diagnostics: &[Diagnostic], code: DiagnosticCode) -> Vec<&Diagnostic> {
    diagnostics
        .iter()
        .filter(|d| d.code == Some(code))
        .collect()
}

/// [`diags_with_code`] specialised to `Underdetermined`.
///
/// `W_UNDERDETERMINED` is a warning today, so a severity filter added here
/// would silently change what the call sites detect without going red at the
/// ones that merely count. Pinned by `underdetermined_diags_is_severity_blind`.
///
/// Call sites read the result positionally (task #6524).
pub fn underdetermined_diags(diagnostics: &[Diagnostic]) -> Vec<&Diagnostic> {
    diags_with_code(diagnostics, DiagnosticCode::Underdetermined)
}

/// Return only the `Severity::Error` diagnostics from a compiled module.
///
/// Convenience wrapper around [`collect_errors`].
pub fn errors_only(module: &reify_compiler::CompiledModule) -> Vec<&Diagnostic> {
    collect_errors(&module.diagnostics)
}

/// The codes of the module's `Severity::Error` diagnostics, in order.
pub fn error_codes(module: &reify_compiler::CompiledModule) -> Vec<Option<DiagnosticCode>> {
    errors_only(module).iter().map(|d| d.code).collect()
}

/// Return only the `Severity::Warning` diagnostics from a compiled module.
pub fn warnings_only(module: &reify_compiler::CompiledModule) -> Vec<&Diagnostic> {
    module
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .collect()
}

/// Assert that `diagnostics` contains at least one entry whose severity equals
/// `severity` and whose message contains `contains`.
///
/// Use this to verify that a specific diagnostic was emitted — for example, to
/// confirm that a particular error or warning appears after a compile step.
///
/// # Panics
/// Panics if no diagnostic matches both `severity` and `contains`. The panic
/// message includes the full `diagnostics` list for debugging.
#[track_caller]
pub fn assert_has_diagnostic(diagnostics: &[Diagnostic], severity: Severity, contains: &str) {
    assert!(
        diagnostics
            .iter()
            .any(|d| d.severity == severity && d.message.contains(contains)),
        "expected diagnostic with severity={:?} containing {:?}, got: {:?}",
        severity,
        contains,
        diagnostics
    );
}

/// Assert that `diagnostics` contains no entry whose severity equals `severity`
/// and whose message contains `contains`.
///
/// Use this as a negative assertion — for example, to confirm that a specific
/// warning was suppressed, or that a particular error was not emitted.
///
/// # Panics
/// Panics if any diagnostic matches both `severity` and `contains`. The panic
/// message includes the matching diagnostics so it's clear which ones violated
/// the assertion.
#[track_caller]
pub fn assert_no_diagnostic(diagnostics: &[Diagnostic], severity: Severity, contains: &str) {
    let matched: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.severity == severity && d.message.contains(contains))
        .collect();
    assert!(
        matched.is_empty(),
        "expected no diagnostic with severity={:?} containing {:?}, got: {:?}",
        severity,
        contains,
        matched
    );
}

/// Assert that `diagnostics` contains no `Severity::Error` entries.
///
/// `context` is a short label that appears in the panic message to identify
/// which compilation or evaluation phase failed — e.g. `"compile"`, `"eval"`,
/// or `"post-link"`. This is useful when a single test exercises multiple
/// pipeline stages and you need to identify which one produced errors.
///
/// Warnings, Info, and other non-Error severities are allowed and do not
/// cause a panic. Use [`assert_no_diagnostics`] instead when all severities
/// must be absent.
///
/// # Vacuity hazard
///
/// An assertion of absence is vacuous wherever the compiler defers checking —
/// notably a `trait` body with no conforming structure, which emits nothing
/// however broken it is. The rule and its executable pins live with
/// `trait_body_without_conformer_is_not_dimension_checked` in reify-compiler's
/// trait harness.
///
/// # Panics
/// Panics if any `Severity::Error` diagnostic is present. The panic message
/// includes `context` and the list of error messages.
#[track_caller]
pub fn assert_no_error_diagnostics(diagnostics: &[Diagnostic], context: &str) {
    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "{context}: expected no error diagnostics, got: {:?}",
        errors.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

/// Assert that `diagnostics` is completely empty — no diagnostics of any severity.
///
/// This is stricter than [`assert_no_error_diagnostics`]: it fails on Warnings,
/// Info, and any other severity in addition to Errors. Use this for
/// characterization tests where the intent is "absolutely nothing is emitted".
///
/// `context` is a short label that appears in the panic message to identify
/// which compilation or evaluation phase failed — e.g. `"compile"`, `"guard block"`.
///
/// # Panics
/// Panics if `diagnostics` is non-empty. The panic message includes `context`
/// and the full list of diagnostic messages.
#[track_caller]
pub fn assert_no_diagnostics(diagnostics: &[Diagnostic], context: &str) {
    assert!(
        diagnostics.is_empty(),
        "{context}: expected no diagnostics at all, got: {:?}",
        diagnostics.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

/// The phrase a compile-layer LENGTH-slot rejection carries right after the
/// name of the slot it blames, as in `reify_compiler::builtin_signatures`'
/// documented template `"box: size_x argument expects Length, got Int; …"`.
///
/// The compile layer exports no constant for this phrase (the module that
/// emits it is private to `reify-compiler`), so this is the one place tests
/// spell it. A rewording of the diagnostic surfaces as tests that read
/// LENGTH-slot names suddenly finding none; update this constant, not the
/// tests that read it.
pub const LENGTH_SLOT_DIAGNOSTIC_MARKER: &str = " argument expects Length";

/// The slot name a LENGTH-slot rejection blames, or `None` if `message` is not
/// one: the token immediately before [`LENGTH_SLOT_DIAGNOSTIC_MARKER`], so
/// `"box: size_x argument expects Length, got Int"` yields `size_x`.
pub fn named_length_argument(message: &str) -> Option<&str> {
    let (before, _) = message.split_once(LENGTH_SLOT_DIAGNOSTIC_MARKER)?;
    before.split_whitespace().next_back()
}

/// Assert that some `Severity::Error` diagnostic carries `code`.
///
/// `context` is a short label that appears in the panic message to identify
/// which fixture or phase was being checked.
///
/// # Why assert on a code rather than on a count
///
/// Prefer this over a bare "at least one error" check, and prefer
/// [`assert_error_code_absent`] over a bare [`assert_no_error_diagnostics`],
/// whenever a *specific* diagnostic is the thing under test. A bare non-empty
/// check is satisfied by *any* error, so an unrelated future diagnostic on an
/// unrelated line keeps the test green while the guard it was written to
/// protect rots away silently.
///
/// This is not only the stronger pin, it is sometimes the only expressible
/// one: a fixture that must supply a struct-typed param via a struct-literal
/// default emits an unavoidable unrelated `unknown variant` error, so no
/// count-based assertion can be written against it at all.
///
/// Only Error severity counts: a Warning carrying `code` does not satisfy this.
///
/// # Panics
/// Panics if no Error-severity diagnostic carries `code`. The panic message
/// includes `context` and the errors that *were* observed.
#[track_caller]
pub fn assert_error_code_present(diagnostics: &[Diagnostic], code: DiagnosticCode, context: &str) {
    assert!(
        diags_with_code(diagnostics, code)
            .iter()
            .any(|d| d.severity == Severity::Error),
        "{context}: expected an Error-severity diagnostic with \
         DiagnosticCode::{code:?}, but none was present; observed errors: {errors:?}",
        errors = collect_errors(diagnostics),
    );
}

/// Assert that no `Severity::Error` diagnostic carries `code`.
///
/// The absence-of-*code* counterpart to [`assert_no_error_diagnostics`]'s
/// absence-of-*errors*. Use this when the fixture legitimately emits unrelated
/// errors that a blanket "no errors" assertion would trip over, but the
/// specific diagnostic under test must still be absent. See
/// [`assert_error_code_present`] for why code-keyed assertions are preferred.
///
/// Unrelated error codes — and codeless (`code: None`) errors — do not
/// falsify this.
///
/// # Panics
/// Panics if any Error-severity diagnostic carries `code`. The panic message
/// includes `context` and the offending diagnostics.
#[track_caller]
pub fn assert_error_code_absent(diagnostics: &[Diagnostic], code: DiagnosticCode, context: &str) {
    let matching: Vec<_> = diags_with_code(diagnostics, code)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        matching.is_empty(),
        "{context}: expected no Error-severity diagnostic with \
         DiagnosticCode::{code:?}, but found: {matching:?}"
    );
}

/// Assert the anti-cascade contract: exactly the expected root-cause error(s) are present
/// and no unexpected additional errors appear.
///
/// # Parameters
/// - `diagnostics`: All diagnostics from the compiled module.
/// - `expected_root_fragments`: One or more substrings.  At least one
///   `Severity::Error` diagnostic must contain at least one of the fragments
///   (the root-cause error).  EVERY error must match at least one fragment;
///   any error that matches none is treated as an unexpected cascade error and
///   causes the assertion to fail.
///
/// ## Multi-fragment use case
/// When a single compilation triggers more than one legitimate root-cause error
/// (e.g. "duplicate function signature" and "ambiguous function call"), pass all
/// expected fragments as a slice: `&["ambiguous", "duplicate"]`.  This avoids
/// an inline cascade check and keeps all cascade assertions in one place.
///
/// ## Rationale
/// The previous approach (`!message.contains("mismatch") || !message.contains("incompatible")`)
/// is fragile: it misses cascade diagnostics with different wording.  The positive-whitelist
/// approach here fails on ANY unexpected error, making it both stricter and easier to maintain
/// from a single definition.
///
/// ## Fragment selection
/// Each fragment is matched using [`str::contains`], so a short or common word like
/// `"ambiguous"` would also match an unrelated diagnostic that happens to contain it,
/// silently treating that unrelated error as an expected root-cause and weakening the
/// whitelist.  Callers should therefore prefer specific, distinctive phrases
/// (e.g. `"unknown member"`, `"duplicate function signature"`, `"ambiguous function call"`)
/// over standalone common English words.  If a fragment collision ever surfaces and causes
/// a spurious assertion pass, the heavier alternative — accepting a predicate
/// (`impl Fn(&str) -> bool`) instead of `&[&str]` — can be revisited at that point.
///
/// # Panics
/// - `"expected root-cause error matching one of ..."` if no error matches any fragment.
/// - `"unexpected cascade errors ..."` if any error matches no fragment.
#[track_caller]
pub fn assert_no_type_cascade(diagnostics: &[Diagnostic], expected_root_fragments: &[&str]) {
    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();

    let matches_any = |msg: &str| expected_root_fragments.iter().any(|f| msg.contains(f));

    assert!(
        errors.iter().any(|d| matches_any(&d.message)),
        "expected root-cause error matching one of {expected_root_fragments:?}; got: {errors:?}",
    );

    let unexpected: Vec<_> = errors.iter().filter(|d| !matches_any(&d.message)).collect();

    assert!(
        unexpected.is_empty(),
        "unexpected cascade errors (must all match one of {expected_root_fragments:?}): {unexpected:?}",
    );
}

#[cfg(test)]
mod tests {
    use crate::builders::CompiledModuleBuilder;
    use crate::panic_capture::panic_message_of;
    use reify_core::{Diagnostic, DiagnosticCode, ModulePath, Severity};

    #[test]
    fn test_collect_errors_filters_correctly() {
        let diags = vec![
            Diagnostic::error("first error"),
            Diagnostic::warning("a warning"),
            Diagnostic::error("second error"),
        ];
        let errors = super::collect_errors(&diags);
        assert!(
            !errors.is_empty(),
            "collect_errors should return the Error diagnostics of a mixed slice"
        );
        // All returned diagnostics must be Error severity.
        for d in &errors {
            assert_eq!(
                d.severity,
                Severity::Error,
                "collect_errors returned non-Error: {:?}",
                d
            );
        }
    }

    #[test]
    fn test_errors_only_convenience() {
        let module = CompiledModuleBuilder::new(ModulePath::single("test"))
            .diagnostic(Diagnostic::error("an error"))
            .diagnostic(Diagnostic::warning("a warning"))
            .build();
        let errors = super::errors_only(&module);
        assert!(
            !errors.is_empty(),
            "errors_only should return the module's Error diagnostics"
        );
    }

    #[test]
    fn error_codes_returns_only_error_codes() {
        let module = CompiledModuleBuilder::new(ModulePath::single("test"))
            .diagnostic(
                Diagnostic::error("unresolved name").with_code(DiagnosticCode::UnresolvedName),
            )
            .diagnostic(
                Diagnostic::warning("unresolved function")
                    .with_code(DiagnosticCode::UnresolvedFunction),
            )
            .build();
        assert!(
            module
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Warning
                    && d.code == Some(DiagnosticCode::UnresolvedFunction)),
            "precondition: the fixture must carry an UnresolvedFunction warning so the \
             severity filter is exercised; got {:?}",
            module.diagnostics
        );
        assert_eq!(
            super::error_codes(&module),
            vec![Some(DiagnosticCode::UnresolvedName)]
        );
    }

    /// collect_errors should return only the `Severity::Error` entries from a
    /// mixed-severity slice, preserving referential identity.
    #[test]
    fn collect_errors_filters_errors_from_mixed_severities() {
        let diags = vec![
            Diagnostic::error("first error"),
            Diagnostic::warning("a warning"),
            Diagnostic::info("an info note"),
        ];
        let errors = super::collect_errors(&diags);
        assert_eq!(
            errors.len(),
            1,
            "collect_errors should return exactly one entry for this fixture"
        );
        assert_eq!(
            errors[0].severity,
            Severity::Error,
            "the single returned diagnostic must have Severity::Error"
        );
        assert_eq!(
            errors[0].message, "first error",
            "returned diagnostic message should match the original Error entry"
        );
    }

    /// collect_errors should return an empty Vec for an empty input slice.
    #[test]
    fn collect_errors_empty_slice_returns_empty() {
        let diags: Vec<Diagnostic> = vec![];
        assert!(super::collect_errors(&diags).is_empty());
    }

    /// collect_errors should return an empty Vec when the input contains only
    /// non-Error diagnostics (warning-only input).
    #[test]
    fn collect_errors_warning_only_returns_empty() {
        let diags = vec![Diagnostic::warning("just a warning")];
        assert!(super::collect_errors(&diags).is_empty());
    }

    #[test]
    fn test_warnings_only_filters_correctly() {
        let module = CompiledModuleBuilder::new(ModulePath::single("test"))
            .diagnostic(Diagnostic::warning("a warning"))
            .diagnostic(Diagnostic::error("an error"))
            .build();
        let warnings = super::warnings_only(&module);
        assert!(
            !warnings.is_empty(),
            "warnings_only should return the module's Warning diagnostics"
        );
        for d in &warnings {
            assert_eq!(
                d.severity,
                Severity::Warning,
                "warnings_only returned non-Warning: {:?}",
                d
            );
        }
    }

    // ── assert_has_diagnostic ──────────────────────────────────────────────

    /// assert_has_diagnostic should not panic when the diagnostics slice contains
    /// an entry matching the requested severity and message substring.
    #[test]
    fn test_assert_has_diagnostic_passes_on_match() {
        let diags = vec![
            Diagnostic::warning("unused port x"),
            Diagnostic::error("type mismatch for y"),
        ];
        // Should not panic — there is an Error-severity entry containing "type mismatch".
        super::assert_has_diagnostic(&diags, Severity::Error, "type mismatch");
    }

    /// assert_has_diagnostic should panic when no diagnostic in the slice matches
    /// the requested severity + message substring.
    #[test]
    #[should_panic(expected = "expected diagnostic")]
    fn test_assert_has_diagnostic_panics_when_no_match() {
        let diags = vec![Diagnostic::warning("unused port x")];
        // Should panic — no Error-severity diagnostic exists.
        super::assert_has_diagnostic(&diags, Severity::Error, "type mismatch");
    }

    /// assert_has_diagnostic should panic when the message substring matches but
    /// the severity is wrong — confirming the severity filter applies in the
    /// positive-assertion path.
    #[test]
    #[should_panic(expected = "expected diagnostic")]
    fn test_assert_has_diagnostic_panics_when_wrong_severity() {
        let diags = vec![Diagnostic::warning("type mismatch")];
        // Should panic — the message matches but severity is Warning, not Error.
        super::assert_has_diagnostic(&diags, Severity::Error, "type mismatch");
    }

    // ── assert_no_diagnostic ──────────────────────────────────────────────

    /// assert_no_diagnostic should not panic when the slice is empty.
    #[test]
    fn test_assert_no_diagnostic_passes_on_empty() {
        let diags: Vec<Diagnostic> = vec![];
        super::assert_no_diagnostic(&diags, Severity::Error, "anything");
    }

    /// assert_no_diagnostic should not panic when diagnostics exist but none match
    /// the requested severity + message substring.
    #[test]
    fn test_assert_no_diagnostic_passes_when_wrong_severity_or_message() {
        let diags = vec![
            Diagnostic::warning("type mismatch for x"),
            Diagnostic::error("unrelated error"),
        ];
        // Warning has the phrase but is wrong severity; Error has wrong message — no match.
        super::assert_no_diagnostic(&diags, Severity::Error, "type mismatch");
    }

    /// assert_no_diagnostic should panic when a diagnostic matches both severity
    /// and message substring.
    #[test]
    #[should_panic(expected = "expected no diagnostic")]
    fn test_assert_no_diagnostic_panics_on_match() {
        let diags = vec![Diagnostic::error("type mismatch for x")];
        // Should panic — an Error-severity diagnostic containing "type mismatch" exists.
        super::assert_no_diagnostic(&diags, Severity::Error, "type mismatch");
    }

    // ── assert_no_error_diagnostics ───────────────────────────────────────

    /// assert_no_error_diagnostics should not panic when the slice contains only
    /// Warning diagnostics (no Error-severity entries).
    #[test]
    fn test_assert_no_error_diagnostics_passes_with_only_warnings() {
        let diags = vec![
            Diagnostic::warning("unused port x"),
            Diagnostic::warning("deprecated syntax"),
        ];
        super::assert_no_error_diagnostics(&diags, "compile phase");
    }

    /// assert_no_error_diagnostics should not panic on an empty slice.
    #[test]
    fn test_assert_no_error_diagnostics_passes_on_empty() {
        let diags: Vec<Diagnostic> = vec![];
        super::assert_no_error_diagnostics(&diags, "eval phase");
    }

    /// assert_no_error_diagnostics should panic when an Error-severity diagnostic
    /// is present; the panic message must include the context label.
    #[test]
    #[should_panic(expected = "compile phase")]
    fn test_assert_no_error_diagnostics_panics_on_error() {
        let diags = vec![Diagnostic::error("undefined identifier")];
        super::assert_no_error_diagnostics(&diags, "compile phase");
    }

    // ── assert_no_diagnostics ─────────────────────────────────────────────

    /// assert_no_diagnostics should not panic when the slice is empty.
    #[test]
    fn test_assert_no_diagnostics_passes_on_empty() {
        let diags: Vec<Diagnostic> = vec![];
        super::assert_no_diagnostics(&diags, "guard compile");
    }

    /// assert_no_diagnostics should panic even on an Info-severity diagnostic;
    /// it is stricter than assert_no_error_diagnostics. The panic message must
    /// include the context label.
    #[test]
    #[should_panic(expected = "guard compile")]
    fn test_assert_no_diagnostics_panics_on_any_diagnostic() {
        let diags = vec![Diagnostic::info("informational note")];
        super::assert_no_diagnostics(&diags, "guard compile");
    }

    // ── assert_error_code_present / assert_error_code_absent ──────────────
    //
    // Task 6143. These two are the code-keyed counterpart to the
    // absence-of-diagnostic helpers above. The cases below pin the property
    // that motivates them: an *unrelated* error code must not influence
    // either verdict, which no count-based assertion can express.

    /// `assert_error_code_present` passes when an Error-severity diagnostic
    /// carries the requested code, even alongside unrelated errors.
    #[test]
    fn test_assert_error_code_present_passes_when_code_present() {
        let diags = vec![
            Diagnostic::error("unrelated noise").with_code(DiagnosticCode::UnresolvedName),
            // Message text is parenthesized, not colon-introduced. The
            // `corpus_no_bare_scalar` corpus guard scans every string literal
            // in `crates/**/*.rs` for bare `: Scalar` inline-DSL annotations
            // and cannot distinguish one from a quoted diagnostic message.
            // Only the CODE is asserted on here, so the wording is free.
            Diagnostic::error("dimension mismatch in comparison (Scalar[kg] vs Scalar[m])")
                .with_code(DiagnosticCode::DimensionMismatch),
        ];
        super::assert_error_code_present(
            &diags,
            DiagnosticCode::DimensionMismatch,
            "conformed trait body",
        );
    }

    /// `assert_error_code_present` panics on an empty slice — the vacuity
    /// case. Panic message must carry the `context` label.
    #[test]
    #[should_panic(expected = "conformed trait body")]
    fn test_assert_error_code_present_panics_on_empty() {
        let diags: Vec<Diagnostic> = vec![];
        super::assert_error_code_present(
            &diags,
            DiagnosticCode::DimensionMismatch,
            "conformed trait body",
        );
    }

    /// Only `Severity::Error` counts for `assert_error_code_present`: a
    /// Warning carrying the code does not satisfy it.
    #[test]
    #[should_panic(expected = "DimensionMismatch")]
    fn test_assert_error_code_present_panics_when_only_match_is_a_warning() {
        let diags = vec![
            Diagnostic::warning("dimension mismatch").with_code(DiagnosticCode::DimensionMismatch),
        ];
        super::assert_error_code_present(&diags, DiagnosticCode::DimensionMismatch, "warn-only");
    }

    /// `assert_error_code_absent` passes when no Error carries the code —
    /// INCLUDING when unrelated error codes, and codeless (`code: None`)
    /// errors, are present. This is the case that makes the helper immune to
    /// the `unknown variant 'Bearer'` fixture noise measured for task 6143.
    #[test]
    fn test_assert_error_code_absent_passes_despite_unrelated_errors() {
        let diags = vec![
            Diagnostic::error("unknown variant 'Bearer': no enum in scope declares it"),
            Diagnostic::error("unresolved name").with_code(DiagnosticCode::UnresolvedName),
            Diagnostic::warning("cosmetic").with_code(DiagnosticCode::StructureMemberNotFound),
        ];
        super::assert_error_code_absent(
            &diags,
            DiagnosticCode::StructureMemberNotFound,
            "existing member",
        );
    }

    /// `assert_error_code_absent` panics when a matching Error IS present, and
    /// the message carries BOTH the `context` label and the offending
    /// diagnostic, so a failure is diagnosable without a rerun.
    #[test]
    fn test_assert_error_code_absent_panic_names_context_and_offender() {
        let message = panic_message_of(|| {
            let diags = vec![
                Diagnostic::error("structure 'Bearer' has no member 'no_such_field'")
                    .with_code(DiagnosticCode::StructureMemberNotFound),
            ];
            super::assert_error_code_absent(
                &diags,
                DiagnosticCode::StructureMemberNotFound,
                "existing member",
            );
        });
        assert!(message.contains("existing member"), "{message}");
        assert!(message.contains("no_such_field"), "{message}");
    }

    /// `assert_error_code_present` panics when only an UNRELATED code fired,
    /// and names the errors it DID observe alongside the `context` label, so an
    /// author can see what happened instead of the expected code.
    #[test]
    fn test_assert_error_code_present_panic_lists_observed_errors() {
        let message = panic_message_of(|| {
            let diags = vec![
                Diagnostic::error("unrelated noise").with_code(DiagnosticCode::UnresolvedName),
            ];
            super::assert_error_code_present(
                &diags,
                DiagnosticCode::DimensionMismatch,
                "conformed trait body",
            );
        });
        assert!(message.contains("conformed trait body"), "{message}");
        assert!(message.contains("unrelated noise"), "{message}");
    }

    // ── diags_with_code ───────────────────────────────────────────────────
    //
    // The generic code-keyed filter `underdetermined_diags` specialises.
    // These cases use `UnresolvedFunction` so they prove the helper is generic
    // over `code` rather than restating the `Underdetermined` cases below.

    /// Only diagnostics carrying the requested code come back, in input order.
    /// Another code is excluded, and so is a CODELESS (`code: None`)
    /// diagnostic.
    #[test]
    fn diags_with_code_selects_only_the_requested_code_in_input_order() {
        let diags = vec![
            Diagnostic::warning("first").with_code(DiagnosticCode::UnresolvedFunction),
            Diagnostic::error("unresolved name").with_code(DiagnosticCode::UnresolvedName),
            Diagnostic::warning("codeless noise"),
            Diagnostic::warning("second").with_code(DiagnosticCode::UnresolvedFunction),
        ];
        let messages: Vec<&str> =
            super::diags_with_code(&diags, DiagnosticCode::UnresolvedFunction)
                .iter()
                .map(|d| d.message.as_str())
                .collect();
        assert_eq!(messages, vec!["first", "second"]);
    }

    /// The filter is severity-BLIND: an Error carrying the code is returned
    /// just as a Warning is.
    #[test]
    fn diags_with_code_is_severity_blind() {
        let diags = vec![
            Diagnostic::error("escalated").with_code(DiagnosticCode::UnresolvedFunction),
            Diagnostic::warning("plain").with_code(DiagnosticCode::UnresolvedFunction),
        ];
        let selected = super::diags_with_code(&diags, DiagnosticCode::UnresolvedFunction);
        assert_eq!(
            selected.len(),
            2,
            "both severities must be returned — this filter is code-keyed \
             only; got {selected:#?}",
        );
    }

    // ── underdetermined_diags ─────────────────────────────────────────────
    //
    // Task #6524. The cases below pin the `Underdetermined` specialisation of
    // `diags_with_code`, whose call sites depend on its severity-blindness.

    /// Only `Underdetermined`-coded diagnostics come back. An unrelated code
    /// is excluded, and so is a CODELESS (`code: None`) diagnostic — the
    /// filter is `== Some(..)`.
    #[test]
    fn underdetermined_diags_selects_only_underdetermined_code() {
        let diags = vec![
            Diagnostic::warning("auto `bore` is not pinned")
                .with_code(DiagnosticCode::Underdetermined),
            Diagnostic::error("unresolved name").with_code(DiagnosticCode::UnresolvedName),
            Diagnostic::warning("codeless noise"),
        ];
        let under = super::underdetermined_diags(&diags);
        assert_eq!(under.len(), 1, "got {under:#?}");
        assert_eq!(under[0].message, "auto `bore` is not pinned");
    }

    /// An Error carrying the code is returned just as a Warning is.
    #[test]
    fn underdetermined_diags_is_severity_blind() {
        let diags = vec![
            Diagnostic::error("escalated underdetermined")
                .with_code(DiagnosticCode::Underdetermined),
            Diagnostic::warning("plain underdetermined").with_code(DiagnosticCode::Underdetermined),
        ];
        let under = super::underdetermined_diags(&diags);
        assert_eq!(
            under.len(),
            2,
            "both severities must be returned — this filter is code-keyed \
             only, unlike its collect_errors neighbour; got {under:#?}",
        );
    }

    /// Input order is preserved. Call sites read the result positionally, so
    /// ordering is a relied-upon contract rather than an accident of
    /// `.filter().collect()`.
    #[test]
    fn underdetermined_diags_preserves_input_order() {
        let diags = vec![
            Diagnostic::warning("first").with_code(DiagnosticCode::Underdetermined),
            Diagnostic::warning("second").with_code(DiagnosticCode::Underdetermined),
            Diagnostic::warning("third").with_code(DiagnosticCode::Underdetermined),
        ];
        let messages: Vec<&str> = super::underdetermined_diags(&diags)
            .iter()
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(messages, vec!["first", "second", "third"]);
    }

    // ── assert_no_type_cascade ────────────────────────────────────────────

    /// assert_no_type_cascade should not panic when the diagnostics slice
    /// contains at least one error matching a provided fragment, and ALL
    /// errors match at least one fragment.
    #[test]
    fn test_assert_no_type_cascade_passes_when_only_expected_errors() {
        let diags = vec![Diagnostic::error("unknown member 'x' on self")];
        super::assert_no_type_cascade(&diags, &["unknown member"]);
    }

    /// Warnings must be ignored by assert_no_type_cascade (it only filters
    /// to Severity::Error entries).
    #[test]
    fn test_assert_no_type_cascade_passes_with_mixed_severities() {
        let diags = vec![
            Diagnostic::error("unknown member 'x' on self"),
            Diagnostic::warning("unused port p"),
        ];
        super::assert_no_type_cascade(&diags, &["unknown member"]);
    }

    /// assert_no_type_cascade should panic with "expected root-cause error"
    /// when no error in the slice matches any of the expected fragments.
    #[test]
    #[should_panic(expected = "expected root-cause error")]
    fn test_assert_no_type_cascade_panics_when_no_root_cause() {
        let diags = vec![Diagnostic::error("parse error")];
        // "parse error" does not contain "unknown member", so assertion (a) fails.
        super::assert_no_type_cascade(&diags, &["unknown member"]);
    }

    /// assert_no_type_cascade should panic with "unexpected cascade errors"
    /// when at least one error does NOT match any expected fragment.
    #[test]
    #[should_panic(expected = "unexpected cascade errors")]
    fn test_assert_no_type_cascade_panics_on_unexpected_cascade() {
        let diags = vec![
            Diagnostic::error("unknown member 'x'"),
            Diagnostic::error("type mismatch for y"),
        ];
        // First matches, second doesn't → assertion (b) fails.
        super::assert_no_type_cascade(&diags, &["unknown member"]);
    }

    /// Multi-fragment whitelist: each error must match at least one fragment;
    /// assertion should not panic when all errors are covered.
    #[test]
    fn test_assert_no_type_cascade_multi_fragment_whitelist() {
        let diags = vec![
            Diagnostic::error("duplicate function signature"),
            Diagnostic::error("ambiguous function call"),
        ];
        // Both fragments are present; each error matches at least one.
        super::assert_no_type_cascade(&diags, &["ambiguous", "duplicate"]);
    }

    /// assert_no_type_cascade with an empty diagnostics slice should panic
    /// with "expected root-cause error" because no error matches any fragment.
    #[test]
    #[should_panic(expected = "expected root-cause error")]
    fn test_assert_no_type_cascade_panics_on_empty_diagnostics() {
        let diags: Vec<Diagnostic> = vec![];
        super::assert_no_type_cascade(&diags, &["anything"]);
    }

    /// Pinned on SYNTHETIC messages in the documented template, independently
    /// of what the compiler emits today: if the live diagnostic diverges, the
    /// consumers that read real messages go red while these stay green, which
    /// says the wording moved rather than the gate breaking.
    #[test]
    fn named_length_argument_reads_the_argument_out_of_a_message() {
        assert_eq!(
            super::named_length_argument(
                "box: size_x argument expects Length, got Int; pass a dimensioned length such as `5mm`"
            ),
            Some("size_x")
        );
        // A multi-word prefix must still yield the LAST token, not the first.
        assert_eq!(
            super::named_length_argument(
                "linear_pattern: spacing argument expects Length, got Int"
            ),
            Some("spacing")
        );
    }

    /// A message that is not a LENGTH-slot rejection yields `None` rather than
    /// a bogus name, so a consumer never "recovers" a slot from a message it
    /// did not actually parse — e.g. the eval layer's differently-worded
    /// `missing or non-Length argument '<arg>' for <op>`.
    #[test]
    fn named_length_argument_rejects_a_message_without_the_marker() {
        assert_eq!(
            super::named_length_argument("missing or non-Length argument 'ox' for mirror"),
            None
        );
        assert_eq!(super::named_length_argument(""), None);
    }
}
