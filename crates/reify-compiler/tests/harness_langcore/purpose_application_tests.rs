//! The existing compile refuses `purpose Name(args)` with one coded error per
//! line, wherever the line is written (instances-on-the-core γ₁, task #10637;
//! PRD `docs/prds/instances-on-the-core.md`, decision D5).
//!
//! The parser is shared, so the line parses for the existing compile too, and
//! that compile does not check an applied purpose. It must say so loudly, once
//! per line, and change nothing else it produces: scenario C4.

use reify_ast::{Declaration, MemberDecl, ParsedModule};
use reify_core::{Diagnostic, DiagnosticCode, ModulePath, Severity, SourceSpan};

use crate::common::{first_differing_line, render};

/// One application in each place the line can be written: a trait body, a
/// sub's braces, a `where` block, a definition's body, a purpose's body and a
/// `where` block in a purpose's body. Each application is the last member of
/// its body.
const FIXTURE: &str = r#"
purpose robust(subject : Structure) {
    constraint subject.t >= 3mm
}

structure def Bracket {
    param t : Length = 2mm
}

trait T {
    param t : Length
    purpose robust(self)
}

structure def Rig {
    param thick : Bool = true
    sub bracket : Bracket {
        purpose robust(self)
    }
    where thick {
        purpose robust(self.bracket)
    }
    purpose robust(self.bracket)
}

purpose outer(subject : Structure) {
    constraint subject.t >= 1mm
    where determined(subject.t) {
        purpose robust(subject)
    }
    purpose robust(subject)
}
"#;

/// The applications `FIXTURE` writes.
const FIXTURE_APPLICATIONS: usize = 6;

/// The span of each line of `source` that applies a purpose, in source order.
fn application_line_spans(source: &str) -> Vec<SourceSpan> {
    let mut spans = Vec::new();
    let mut line_start = 0;
    for line in source.split_inclusive('\n') {
        let text = line.trim_end();
        let indent = text.len() - text.trim_start().len();
        if text.trim_start().starts_with("purpose robust(") && text.ends_with(')') {
            let start = line_start + indent;
            spans.push(SourceSpan::new(
                start as u32,
                (line_start + text.len()) as u32,
            ));
        }
        line_start += line.len();
    }
    spans
}

fn parse_fixture() -> ParsedModule {
    let parsed = reify_syntax::parse(FIXTURE, ModulePath::single("purpose_application"));
    assert!(
        parsed.errors.is_empty(),
        "parse errors: {:?}",
        parsed.errors
    );
    parsed
}

fn is_purpose_application_error(diagnostic: &Diagnostic) -> bool {
    diagnostic.code == Some(DiagnosticCode::PurposeApplicationNeedsNewEngine)
}

/// Removes every purpose application from `members`, at any depth, and
/// returns how many it removed.
fn strip_applications(members: &mut Vec<MemberDecl>) -> usize {
    let before = members.len();
    members.retain(|member| !matches!(member, MemberDecl::PurposeApplication(_)));
    let mut stripped = before - members.len();
    for member in members.iter_mut() {
        stripped += match member {
            MemberDecl::GuardedGroup(group) => {
                strip_applications(&mut group.members) + strip_applications(&mut group.else_members)
            }
            MemberDecl::Sub(sub) => {
                sub.body.as_mut().map_or(0, strip_applications)
                    + sub
                        .keyed_members
                        .iter_mut()
                        .map(|entry| strip_applications(&mut entry.overrides))
                        .sum::<usize>()
            }
            MemberDecl::Port(port) => strip_applications(&mut port.members),
            MemberDecl::Sketch(sketch) => strip_applications(&mut sketch.members),
            _ => 0,
        };
    }
    stripped
}

/// Removes every purpose application from the module's declarations.
fn strip_module_applications(module: &mut ParsedModule) -> usize {
    module
        .declarations
        .iter_mut()
        .map(|declaration| match declaration {
            Declaration::Structure(structure) => strip_applications(&mut structure.members),
            Declaration::Occurrence(occurrence) => strip_applications(&mut occurrence.members),
            Declaration::Trait(trait_decl) => strip_applications(&mut trait_decl.members),
            Declaration::Purpose(purpose) => {
                strip_applications(&mut purpose.members)
                    + purpose
                        .structures
                        .iter_mut()
                        .map(|structure| strip_applications(&mut structure.members))
                        .sum::<usize>()
            }
            _ => 0,
        })
        .sum()
}

#[test]
fn purpose_application_is_one_coded_error_per_line() {
    let output = reify_compiler::compile_with_stdlib(&parse_fixture());
    let errors: Vec<&Diagnostic> = output
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();

    assert!(
        errors.iter().all(|d| is_purpose_application_error(d)),
        "every error must be the purpose-application refusal; errors: {errors:#?}"
    );
    for error in &errors {
        assert!(
            error.message.contains("`robust`"),
            "the refusal must name the applied purpose: {error:#?}"
        );
    }

    let expected_spans = application_line_spans(FIXTURE);
    assert_eq!(expected_spans.len(), FIXTURE_APPLICATIONS);
    let mut labelled_spans: Vec<SourceSpan> = errors
        .iter()
        .map(|d| {
            assert_eq!(d.labels.len(), 1, "one label, at the line: {d:#?}");
            d.labels[0].span
        })
        .collect();
    labelled_spans.sort_by_key(|span| span.start);
    assert_eq!(
        labelled_spans, expected_spans,
        "exactly one refusal per application, labelled at that line"
    );
}

/// PRD scenario C4: the line adds its refusal to the existing compile's
/// output and changes nothing else.
#[test]
fn scenario_c4_purpose_line() {
    let kept = parse_fixture();
    let mut stripped = kept.clone();
    assert_eq!(
        strip_module_applications(&mut stripped),
        FIXTURE_APPLICATIONS,
        "the parser must keep every application the fixture writes"
    );

    let mut kept_output = reify_compiler::compile_with_stdlib(&kept);
    let stripped_output = reify_compiler::compile_with_stdlib(&stripped);
    let stripped_errors: Vec<_> = stripped_output
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        stripped_errors.is_empty(),
        "the comparison must be over a clean compile; errors: {stripped_errors:#?}"
    );

    let before = kept_output.diagnostics.len();
    kept_output
        .diagnostics
        .retain(|d| !is_purpose_application_error(d));
    assert_eq!(
        before - kept_output.diagnostics.len(),
        FIXTURE_APPLICATIONS,
        "the existing compile must refuse each application once"
    );

    let kept_render = render(&kept_output);
    let stripped_render = render(&stripped_output);
    assert!(
        kept_render == stripped_render,
        "the line changed the existing compile's output beyond its refusal; first \
         differing line (number, kept, stripped): {:?}",
        first_differing_line(&kept_render, &stripped_render)
    );
}
