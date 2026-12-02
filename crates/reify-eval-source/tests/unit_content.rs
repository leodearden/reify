//! The content of a unit of source (docs/prds/instances-on-the-core.md
//! section 5.2): what a unit means, which holds no definition name, seen
//! through the second output's one entry, `compile_entry`.

use std::path::Path;

use reify_compiler::parse_with_stdlib;
use reify_core::{ModulePath, Severity};
use reify_eval_source::{SourceOutput, UnitContent};

mod common;
use common::{accepted, entry_definition};

const CYLINDRICAL_BODY: &str = "    param diameter : Length = 8mm\n    \
     param length : Length = 40mm\n    \
     let wetted = self.(Cylindrical::lateral_area)()\n";

const OVERRIDE: &str = "    fn lateral_area(self) -> Scalar<Area> { pi * diameter * length / 2 }\n";

/// Three conformers of one trait: `A` and `B` with the same body, which
/// dispatches the trait's instance fn on the instance itself, and `C` with
/// that body and an override of the fn.
fn self_dispatching_conformers() -> String {
    format!(
        "trait Cylindrical {{\n    \
             param diameter : Length\n    \
             param length : Length\n    \
             fn lateral_area(self) -> Scalar<Area> {{ pi * diameter * length }}\n\
         }}\n\
         structure def A : Cylindrical {{\n{CYLINDRICAL_BODY}}}\n\
         structure def B : Cylindrical {{\n{CYLINDRICAL_BODY}}}\n\
         structure def C : Cylindrical {{\n{CYLINDRICAL_BODY}{OVERRIDE}}}\n"
    )
}

/// The program's second output, once the existing compile has accepted it.
fn lowered(source: &str) -> SourceOutput {
    let parsed = parse_with_stdlib(source, ModulePath::single("contents".to_string()));
    assert!(
        parsed.errors.is_empty(),
        "the program parses: {:#?}",
        parsed.errors
    );
    let existing = reify_compiler::compile_with_stdlib(&parsed);
    let errors: Vec<_> = existing
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "the existing compile accepts the program: {errors:#?}\n{source}"
    );
    let output = accepted(Path::new("contents.ri"), source);
    let errors: Vec<_> = output
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "the second output accepts it: {errors:#?}"
    );
    output
}

/// The content of the unit of `definition`'s member `member`.
fn member_content(output: &SourceOutput, definition: &str, member: &str) -> UnitContent {
    let listed = output
        .definitions
        .get(&entry_definition(definition))
        .unwrap_or_else(|| panic!("`{definition}` is in the list"));
    let unit = listed
        .members
        .iter()
        .find(|m| m.name.as_ref().is_some_and(|n| n.as_str() == member))
        .and_then(|m| m.unit)
        .unwrap_or_else(|| panic!("`{definition}.{member}` has a unit"));
    listed.units.get(unit).content
}

#[test]
fn a_self_dispatched_trait_call_holds_no_definition_name() {
    let output = lowered(&self_dispatching_conformers());
    assert_eq!(
        member_content(&output, "A", "wetted"),
        member_content(&output, "B", "wetted"),
        "two conformers whose bodies are the same dispatch the same fn body on themselves"
    );
}

#[test]
fn a_self_dispatched_trait_call_holds_the_body_it_runs() {
    let output = lowered(&self_dispatching_conformers());
    assert_ne!(
        member_content(&output, "A", "wetted"),
        member_content(&output, "C", "wetted"),
        "a conformer that overrides the fn runs another body"
    );
}

/// Two conformers of one trait with the same body, which dispatches on the
/// instance itself a trait fn that takes a parameter besides `self` and whose
/// body is `fn_body`.
fn conformers_dispatching_with_a_parameter(fn_body: &str) -> String {
    let body = "    param d : Length = 1mm\n    let w = self.(Sc::scaled)(2mm)\n";
    format!(
        "trait Sc {{\n    \
             param d : Length\n    \
             fn scaled(self, k : Length) -> Length {fn_body}\n\
         }}\n\
         structure def A : Sc {{\n{body}}}\n\
         structure def B : Sc {{\n{body}}}\n"
    )
}

#[test]
fn a_self_dispatched_trait_call_with_a_parameter_holds_no_definition_name() {
    let output = lowered(&conformers_dispatching_with_a_parameter("{ k * 2 }"));
    assert_eq!(
        member_content(&output, "A", "w"),
        member_content(&output, "B", "w"),
        "the fn's own parameter is read by meaning, not in the conformer's symbol"
    );
}

#[test]
fn a_self_dispatched_trait_call_whose_body_has_a_let_holds_no_definition_name() {
    let output = lowered(&conformers_dispatching_with_a_parameter(
        "{ let twice = k * 2; twice }",
    ));
    assert_eq!(
        member_content(&output, "A", "w"),
        member_content(&output, "B", "w"),
        "the fn body's own let is read by meaning, not in the conformer's symbol"
    );
}

#[test]
fn a_functions_content_does_not_depend_on_which_unit_reached_it_first() {
    let conformer = "structure def A : Sc {\n    \
                         param d : Length = 1mm\n    \
                         let w = self.(Sc::scaled)(2mm)\n\
                     }\n";
    let caller = "structure def Asm {\n    \
                      sub a : A\n    \
                      let v = a.(Sc::scaled)(2mm)\n\
                  }\n";
    let program = |first: &str, second: &str| {
        format!(
            "trait Sc {{\n    \
                 param d : Length\n    \
                 fn scaled(self, k : Length) -> Length {{ k * 2 }}\n\
             }}\n\
             {first}{second}"
        )
    };
    let conformer_first = lowered(&program(conformer, caller));
    let caller_first = lowered(&program(caller, conformer));
    for (definition, member) in [("A", "w"), ("Asm", "v")] {
        assert_eq!(
            member_content(&conformer_first, definition, member),
            member_content(&caller_first, definition, member),
            "`{definition}.{member}` calls one per-conformer fn, dispatched on the \
             instance itself in `A.w` and on a sub in `Asm.v`: its content is the \
             same whichever of them the lowering reaches first"
        );
    }
}
