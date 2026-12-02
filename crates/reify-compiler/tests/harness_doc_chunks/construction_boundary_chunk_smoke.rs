//! Truth checks for the construction-boundary rule — a value fills a slot
//! declared with a dimension only when it has that dimension — as units.md's
//! `## The Construction Boundary` section, parameters.md and structures.md
//! state it.
//!
//! Each surface carries exactly one ```` ```reify-invalid ```` fence: a
//! complete module whose offending lines end in a `// <CodeName>: <why>`
//! annotation. [`surface_violations`] compiles that fence and holds it to a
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
//!   and the code names inside `//` annotations are read.
//! - **`reify check` exit codes are not observed.** This harness compiles
//!   in-process and never runs the binary.
//! - **Point / Vector / Matrix / Tensor / Field quantity slots are out of
//!   scope.** The rule documented here is about scalar slots.

use std::collections::HashSet;

use reify_core::diagnostics::DiagnosticCode;
use reify_test_support::{compile_source_with_stdlib, error_codes, errors_only};

use crate::chunk_io::{UNITS_CHUNK_PATH, chunk_label, read_chunk, read_chunk_file, report};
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

/// Every way the ```` ```reify-invalid ```` fence `body` of surface `label`
/// breaks the per-line bijection described in the module doc; empty when it
/// holds.
///
/// Panics unless `body` parses and is rejected by the compile layer: a fence
/// that compiles clean or does not parse demonstrates no construction error.
fn surface_violations(label: &str, body: &str) -> Vec<String> {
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

    let lines: Vec<&str> = body.lines().collect();
    let mut received: Vec<Vec<DiagnosticCode>> = vec![Vec::new(); lines.len()];
    let mut violations = Vec::new();
    let compiled = compile_source_with_stdlib(body);
    for error in errors_only(&compiled) {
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
    violations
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
    report(
        &format!("construction-boundary rejections in {label}"),
        &surface_violations(label, fence),
    );

    let emitted: HashSet<DiagnosticCode> = error_codes(&compile_source_with_stdlib(fence))
        .into_iter()
        .flatten()
        .collect();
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
        "The Construction Boundary",
    )
}

fn units_section_label() -> String {
    format!("{UNITS_CHUNK_PATH} § The Construction Boundary")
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
fn surface_violations_accepts_a_correctly_annotated_module() {
    let violations = surface_violations(
        "control",
        "structure def Plate {\n    param width : Length = 50 // ParamDefaultTypeMismatch\n}\n",
    );
    assert!(violations.is_empty(), "{violations:#?}");
}

#[test]
fn surface_violations_reports_a_line_annotated_with_the_wrong_code() {
    let violations = surface_violations(
        "control",
        "structure def Plate {\n    param width : Length = 50 // ArgTypeMismatch\n}\n",
    );
    assert!(
        violations.iter().any(|v| v.contains("fence line 2")),
        "a line naming the wrong code must be reported: {violations:#?}"
    );
}

#[test]
fn surface_violations_reports_an_annotated_line_that_compiles_clean() {
    let violations = surface_violations(
        "control",
        "structure def Plate {\n    param width : Length = 50mm // ParamDefaultTypeMismatch\n    \
         param depth : Length = 50 // ParamDefaultTypeMismatch\n}\n",
    );
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert!(
        violations[0].contains("fence line 2"),
        "the clean annotated line must be the one reported: {violations:#?}"
    );
}

#[test]
fn surface_violations_reports_an_error_on_an_unannotated_line() {
    let violations = surface_violations(
        "control",
        "structure def Plate {\n    param width : Length = 50 // ParamDefaultTypeMismatch\n    \
         param depth : Length = 60\n}\n",
    );
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert!(
        violations[0].contains("fence line 3"),
        "the unannotated line that errs must be the one reported: {violations:#?}"
    );
}
