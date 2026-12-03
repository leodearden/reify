//! Truth checks for the construction-boundary rule — a value fills a slot
//! declared with a dimension only when it has that dimension — as units.md's
//! `## The Construction Boundary` section, parameters.md and structures.md
//! state it. The best-practices exemplar `dimensioned_construction.ri` states it
//! in a commented anti-pattern module, which [`exemplar_anti_pattern_module`]
//! scrapes and which is held to the same bijection.
//!
//! Each chunk surface carries exactly one ```` ```reify-invalid ```` fence, and
//! the exemplar one commented block rather than a fence. Either is a complete
//! module whose offending lines end in a `// <CodeName>: <why>` annotation.
//! [`check_surface`] compiles that module and holds it to a
//! per-line BIJECTION with the real compiler: every Error lands on a line whose
//! annotation names that Error's [`DiagnosticCode`], every line naming one of
//! [`DOCUMENTED_CODES`] receives exactly one Error, and a line naming none must
//! be clean. So the code each documented position reports is read off the
//! compiler line by line rather than restated from memory, and an unannotated
//! line proves the accepted side (an `Int` at a `Real` slot).
//!
//! # What is NOT established
//!
//! - **No prose is pinned.** Only the fence info strings, the section heading
//!   and the code names inside `//` annotations are read, plus two structural
//!   reads of the exemplar: a `//` line carrying [`ANTI_PATTERN_MARKER`], and
//!   the [`BLOCK_LINE_PREFIX`] that opens every line of the scraped run.
//!   Rewording that marker line or re-indenting the block reds
//!   [`exemplar_anti_patterns_carry_the_codes_they_name`].
//! - **`reify check` exit codes are not observed.** This harness compiles
//!   in-process and never runs the binary.
//! - **Point / Vector / Matrix / Tensor / Field quantity slots are out of
//!   scope.** The rule documented here is about scalar slots.

use std::collections::HashSet;

use reify_core::diagnostics::{Diagnostic, DiagnosticCode, DiagnosticLabel, SourceSpan};
use reify_test_support::{compile_source_with_stdlib, errors_only};

use crate::chunk_io::{
    UNITS_CHUNK_PATH, chunk_label, read_chunk, read_chunk_file, repo_root, report,
};
use crate::chunk_markdown::{section_body, tagged_fence_bodies};
use crate::module_compile::{ModuleCompile, compile_module};

/// The code each construction position reports for a value of the wrong
/// dimension (PRD docs/prds/v0_6/dimensioned-construction-strictness.md D4-8):
/// a constructor field, a `param` default, an annotated `let`, and a
/// `constraint def` argument.
const DOCUMENTED_CODES: [DiagnosticCode; 4] = [
    DiagnosticCode::ArgTypeMismatch,
    DiagnosticCode::ParamDefaultTypeMismatch,
    DiagnosticCode::LetAnnotationTypeMismatch,
    DiagnosticCode::ConstraintArgTypeMismatch,
];

/// The heading line that opens units.md's statement of the rule.
const UNITS_SECTION: &str = "## The Construction Boundary";

/// [`UNITS_SECTION`]'s title, as failure messages name the section.
fn units_section_title() -> &'static str {
    UNITS_SECTION.trim_start_matches("## ")
}

/// The ```` ```reify ```` fences units.md's section carries: the four-position
/// "spelled right" module and the two-spelling compound-quantity module.
const SECTION_REIFY_FENCES: usize = 2;

/// The [`DOCUMENTED_CODES`] named, as whole identifier tokens, in the text
/// after `line`'s first `//`.
///
/// Whole tokens, because `ArgTypeMismatch` is a substring of
/// `ConstraintArgTypeMismatch`.
fn codes_named_on(line: &str) -> Vec<DiagnosticCode> {
    let Some((_, comment)) = line.split_once("//") else {
        return Vec::new();
    };
    let tokens: HashSet<&str> = comment
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .collect();
    DOCUMENTED_CODES
        .into_iter()
        .filter(|code| tokens.contains(format!("{code:?}").as_str()))
        .collect()
}

/// What the per-line bijection described in the module doc found in one
/// surface's ```` ```reify-invalid ```` fence.
struct SurfaceCheck {
    /// Every way the fence breaks the bijection; empty when it holds.
    violations: Vec<String>,
    /// The code of every Error the bijection attributed to a fence line.
    emitted: HashSet<DiagnosticCode>,
}

/// Compiles the ```` ```reify-invalid ```` fence `body` of surface `label` and
/// holds its Errors to the per-line bijection ([`check_bijection`]).
///
/// Panics unless `body` parses and is rejected by the compile layer: a fence
/// that compiles clean or does not parse demonstrates no construction error.
fn check_surface(label: &str, body: &str) -> SurfaceCheck {
    match compile_module(body) {
        ModuleCompile::SemanticErrors(_) => {}
        ModuleCompile::ParseRejected(messages) => panic!(
            "{label}: the ```reify-invalid fence does not parse, so it demonstrates no \
             construction error:\n{}",
            ModuleCompile::rendered(&messages)
        ),
        ModuleCompile::Clean => panic!(
            "{label}: the ```reify-invalid fence compiles clean, so it demonstrates no \
             construction error"
        ),
    }
    check_bijection(label, body, &errors_only(&compile_source_with_stdlib(body)))
}

/// Holds `errors`, the Errors compiling `body` produced, to the per-line
/// bijection with `body`'s `//` annotations.
///
/// An Error with no code, or whose primary label does not start inside `body`,
/// is a violation of its own: no line can answer for it.
fn check_bijection(label: &str, body: &str, errors: &[&Diagnostic]) -> SurfaceCheck {
    let lines: Vec<&str> = body.lines().collect();
    let mut received: Vec<Vec<DiagnosticCode>> = vec![Vec::new(); lines.len()];
    let mut violations = Vec::new();
    for error in errors {
        let start = error
            .labels
            .first()
            .map(|label| label.span.start as usize)
            .filter(|&start| start < body.len());
        match (error.code, start) {
            (Some(code), Some(start)) => {
                received[body[..start].matches('\n').count()].push(code);
            }
            _ => violations.push(format!(
                "{label}: an Error carries no code or no primary label inside the fence, so \
                 no line can answer for it: code {:?}, labels {:?}, message `{}`",
                error.code, error.labels, error.message
            )),
        }
    }

    for (index, (line, seen)) in lines.iter().zip(&received).enumerate() {
        let named = codes_named_on(line);
        let bijective =
            (named.is_empty() && seen.is_empty()) || (named.len() == 1 && *seen == named);
        if !bijective {
            violations.push(format!(
                "{label}, fence line {}: `{}`\n    the compiler reported {seen:?}; the \
                 annotation names {named:?}. Each annotated line must receive exactly one \
                 Error carrying the one code it names, and an unannotated line none.",
                index + 1,
                line.trim()
            ));
        }
    }
    SurfaceCheck {
        violations,
        emitted: received.into_iter().flatten().collect(),
    }
}

/// The body of the one ```` ```reify-invalid ```` fence in `markdown`.
fn single_invalid_fence(markdown: &str, label: &str) -> String {
    let mut fences = tagged_fence_bodies(markdown, "reify-invalid", label);
    assert_eq!(
        fences.len(),
        1,
        "{label} must carry exactly one ```reify-invalid fence demonstrating the \
         construction-boundary rule; found {}",
        fences.len()
    );
    fences.remove(0)
}

/// Holds the ```` ```reify-invalid ```` fence of surface `label` to the
/// bijection, and requires it to emit every code in `required`, so the
/// surface keeps demonstrating the positions it is there to show.
fn assert_surface(label: &str, fence: &str, required: &[DiagnosticCode]) {
    let SurfaceCheck {
        violations,
        emitted,
    } = check_surface(label, fence);
    report(
        &format!("construction-boundary rejections in {label}"),
        &violations,
    );

    let missing: Vec<DiagnosticCode> = required
        .iter()
        .copied()
        .filter(|code| !emitted.contains(code))
        .collect();
    assert!(
        missing.is_empty(),
        "{label}: the ```reify-invalid fence must demonstrate {required:?}; no line emits \
         {missing:?}"
    );
}

/// [`assert_surface`] over the one ```` ```reify-invalid ```` fence of the
/// chunk named `stem`, read whole.
fn assert_whole_chunk_surface(stem: &str, required: &[DiagnosticCode]) {
    let label = chunk_label(stem);
    let fence = single_invalid_fence(&read_chunk_file(stem), &label);
    assert_surface(&label, &fence, required);
}

fn units_section() -> String {
    section_body(
        &read_chunk(UNITS_CHUNK_PATH),
        UNITS_SECTION,
        UNITS_CHUNK_PATH,
        units_section_title(),
    )
}

fn units_section_label() -> String {
    format!("{UNITS_CHUNK_PATH} § {}", units_section_title())
}

// ---------------------------------------------------------------------------
// Real-chunk tests.
// ---------------------------------------------------------------------------

#[test]
fn units_construction_boundary_rejections_carry_the_codes_they_name() {
    let label = units_section_label();
    let fence = single_invalid_fence(&units_section(), &label);
    assert_surface(&label, &fence, &DOCUMENTED_CODES);
}

#[test]
fn units_construction_boundary_spelled_right_compiles_clean() {
    let label = units_section_label();
    let fences = tagged_fence_bodies(&units_section(), "reify", &label);
    assert_eq!(
        fences.len(),
        SECTION_REIFY_FENCES,
        "{label} must carry {SECTION_REIFY_FENCES} ```reify fences (the four positions \
         spelled right, and the two compound-quantity spellings); found {}",
        fences.len()
    );
    for (index, fence) in fences.iter().enumerate() {
        if let Some(messages) = compile_module(fence).rejection() {
            panic!(
                "{label}, ```reify fence #{}: documented as spelled right but rejected:\n{}",
                index + 1,
                ModuleCompile::rendered(&messages)
            );
        }
    }
}

/// What parameters.md's fence must keep showing: a `param` default, and a value
/// set in a `sub` block — the chunk's "Setting Parameters" form.
const PARAMETERS_REQUIRED_CODES: &[DiagnosticCode] = &[
    DiagnosticCode::ParamDefaultTypeMismatch,
    DiagnosticCode::ArgTypeMismatch,
];

#[test]
fn parameters_chunk_rejections_carry_the_codes_they_name() {
    assert_whole_chunk_surface("parameters", PARAMETERS_REQUIRED_CODES);
}

/// What structures.md's fence must keep showing: a `param` default, and a
/// `sub` block field or constructor argument — the chunk's "Instantiation"
/// form.
const STRUCTURES_REQUIRED_CODES: &[DiagnosticCode] = &[
    DiagnosticCode::ParamDefaultTypeMismatch,
    DiagnosticCode::ArgTypeMismatch,
];

#[test]
fn structures_chunk_rejections_carry_the_codes_they_name() {
    assert_whole_chunk_surface("structures", STRUCTURES_REQUIRED_CODES);
}

/// The best-practices exemplar whose commented anti-pattern module is the
/// fourth surface.
const EXEMPLAR_PATH: &str = "examples/best_practices/dimensioned_construction.ri";

/// The text a `//` comment line carries to open the exemplar's anti-pattern
/// block.
const ANTI_PATTERN_MARKER: &str = "ANTI-PATTERN";

/// What opens every line of the commented module: `//`, one space, then the
/// 4-space code indent the corpus uses for code inside a comment.
const BLOCK_LINE_PREFIX: &str = "//     ";

/// The module commented out after the first `//` line carrying
/// [`ANTI_PATTERN_MARKER`]: the maximal run of consecutive
/// [`BLOCK_LINE_PREFIX`] lines that starts at the first such line after the
/// marker, each with the prefix stripped.
///
/// Panics, naming [`EXEMPLAR_PATH`], when `source` has no marker or no run
/// follows it.
fn exemplar_anti_pattern_module(source: &str) -> String {
    let mut lines = source.lines();
    lines
        .by_ref()
        .find(|line| line.trim_start().starts_with("//") && line.contains(ANTI_PATTERN_MARKER))
        .unwrap_or_else(|| {
            panic!(
                "{EXEMPLAR_PATH}: no `//` line carries the {ANTI_PATTERN_MARKER:?} marker \
                 that opens the commented anti-pattern module"
            )
        });
    let module: String = lines
        .skip_while(|line| !line.starts_with(BLOCK_LINE_PREFIX))
        .take_while(|line| line.starts_with(BLOCK_LINE_PREFIX))
        .map(|line| format!("{}\n", &line[BLOCK_LINE_PREFIX.len()..]))
        .collect();
    assert!(
        !module.is_empty(),
        "{EXEMPLAR_PATH}: no {BLOCK_LINE_PREFIX:?} line follows the {ANTI_PATTERN_MARKER:?} \
         marker, so there is no commented anti-pattern module to compile"
    );
    module
}

/// The exemplar's text, read at runtime so that a missing exemplar fails this
/// one test rather than the build of the whole binary.
fn read_exemplar() -> String {
    std::fs::read_to_string(repo_root().join(EXEMPLAR_PATH))
        .unwrap_or_else(|e| panic!("{EXEMPLAR_PATH} must be readable ({e})"))
}

/// What the exemplar's anti-pattern module must keep showing: a constructor
/// argument, a `param` default and an annotated `let`.
const EXEMPLAR_REQUIRED_CODES: &[DiagnosticCode] = &[
    DiagnosticCode::ArgTypeMismatch,
    DiagnosticCode::ParamDefaultTypeMismatch,
    DiagnosticCode::LetAnnotationTypeMismatch,
];

#[test]
fn exemplar_anti_patterns_carry_the_codes_they_name() {
    let module = exemplar_anti_pattern_module(&read_exemplar());
    assert_surface(EXEMPLAR_PATH, &module, EXEMPLAR_REQUIRED_CODES);
}

// ---------------------------------------------------------------------------
// Hermetic controls — synthetic sources only.
// ---------------------------------------------------------------------------

#[test]
fn codes_named_on_matches_whole_tokens_only() {
    assert_eq!(
        codes_named_on("constraint MinWall(w: 3) // ConstraintArgTypeMismatch"),
        vec![DiagnosticCode::ConstraintArgTypeMismatch],
        "`ArgTypeMismatch` inside `ConstraintArgTypeMismatch` is not a name of its own"
    );
    assert!(
        codes_named_on("let ArgTypeMismatch = 1 // fine").is_empty(),
        "text before the first `//` is code, not annotation"
    );
    assert_eq!(
        codes_named_on("let s = S(a: 1) // ArgTypeMismatch: a bare number"),
        vec![DiagnosticCode::ArgTypeMismatch]
    );
}

#[test]
fn check_surface_accepts_a_correctly_annotated_module() {
    let check = check_surface(
        "control",
        "structure def Plate {\n    param width : Length = 50 // ParamDefaultTypeMismatch\n}\n",
    );
    assert!(check.violations.is_empty(), "{:#?}", check.violations);
    assert_eq!(
        check.emitted,
        HashSet::from([DiagnosticCode::ParamDefaultTypeMismatch]),
        "the one Error's code must be reported as emitted"
    );
}

#[test]
fn check_surface_reports_a_line_annotated_with_the_wrong_code() {
    let violations = check_surface(
        "control",
        "structure def Plate {\n    param width : Length = 50 // ArgTypeMismatch\n}\n",
    )
    .violations;
    assert!(
        violations.iter().any(|v| v.contains("fence line 2")),
        "a line naming the wrong code must be reported: {violations:#?}"
    );
}

#[test]
fn check_surface_reports_an_annotated_line_that_compiles_clean() {
    let violations = check_surface(
        "control",
        "structure def Plate {\n    param width : Length = 50mm // ParamDefaultTypeMismatch\n    \
         param depth : Length = 50 // ParamDefaultTypeMismatch\n}\n",
    )
    .violations;
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert!(
        violations[0].contains("fence line 2"),
        "the clean annotated line must be the one reported: {violations:#?}"
    );
}

#[test]
fn check_surface_reports_an_error_on_an_unannotated_line() {
    let violations = check_surface(
        "control",
        "structure def Plate {\n    param width : Length = 50 // ParamDefaultTypeMismatch\n    \
         param depth : Length = 60\n}\n",
    )
    .violations;
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert!(
        violations[0].contains("fence line 3"),
        "the unannotated line that errs must be the one reported: {violations:#?}"
    );
}

#[test]
fn exemplar_anti_pattern_module_uncomments_the_run_after_the_marker() {
    let source = "module control\n\
                  //     let before_the_marker = 1\n\
                  // ANTI-PATTERN this replaces:\n\
                  //\n\
                  //     structure def Plate {\n\
                  //         param width : Length = 50 // ParamDefaultTypeMismatch\n\
                  //     }\n\
                  // a plain comment line ends the run\n\
                  //     let after_the_run = 2\n";
    assert_eq!(
        exemplar_anti_pattern_module(source),
        "structure def Plate {\n    param width : Length = 50 // ParamDefaultTypeMismatch\n}\n",
        "only the prefixed run after the marker is the module, its prefix stripped"
    );
}

#[test]
#[should_panic(expected = "marker that opens")]
fn exemplar_anti_pattern_module_refuses_a_source_with_no_marker() {
    exemplar_anti_pattern_module("module control\n//     let x : Length = 5mm\n");
}

#[test]
#[should_panic(expected = "no commented anti-pattern module")]
fn exemplar_anti_pattern_module_refuses_a_marker_with_no_run_after_it() {
    exemplar_anti_pattern_module(
        "//     let before_the_marker = 1\n// ANTI-PATTERN\n// plain comment\n",
    );
}

#[test]
#[should_panic(expected = "compiles clean")]
fn check_surface_refuses_a_fence_that_compiles_clean() {
    check_surface(
        "control",
        "structure def Plate {\n    param width : Length = 50mm\n}\n",
    );
}

#[test]
#[should_panic(expected = "does not parse")]
fn check_surface_refuses_a_fence_that_does_not_parse() {
    check_surface(
        "control",
        "structure def Plate {\n    param width : Length = 50 // ParamDefaultTypeMismatch\n",
    );
}

/// The compiler gives no synthetic source an uncoded construction Error or one
/// labelled outside its own text, so these Errors are built by hand.
#[test]
fn check_bijection_reports_an_error_no_line_can_answer_for() {
    let body = "structure def Plate {\n    param width : Length = 50mm\n}\n";
    let past_end = u32::try_from(body.len()).expect("a short control body");
    let uncoded = Diagnostic::error("an Error with no code")
        .with_label(DiagnosticLabel::new(SourceSpan::new(0, 9), "here"));
    let unlabelled = Diagnostic::error("an Error with no label")
        .with_code(DiagnosticCode::ParamDefaultTypeMismatch);
    let outside = Diagnostic::error("an Error labelled past the fence")
        .with_code(DiagnosticCode::ParamDefaultTypeMismatch)
        .with_label(DiagnosticLabel::new(
            SourceSpan::new(past_end, past_end + 2),
            "elsewhere",
        ));
    for error in [uncoded, unlabelled, outside] {
        let check = check_bijection("control", body, &[&error]);
        assert_eq!(
            check.violations.len(),
            1,
            "`{}` must be the one violation: {:#?}",
            error.message,
            check.violations
        );
        assert!(
            check.violations[0].contains("no line can answer for it"),
            "`{}` must be reported as unattributable: {:#?}",
            error.message,
            check.violations
        );
        assert!(
            check.emitted.is_empty(),
            "`{}` was attributed to no line, so its code is not emitted",
            error.message
        );
    }
}
