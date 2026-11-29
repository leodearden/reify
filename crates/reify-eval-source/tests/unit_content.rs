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
