//! A `let` that is not `pub` is read only by its own definition's text (PRD
//! D13 item 14): each read of one from another definition's text is one
//! error naming the reader, and a read of a `pub let` is none. Seen through
//! the second output's one entry, `compile_entry`.

use std::path::Path;

use reify_core::{DiagnosticCode, Severity};
use reify_eval_source::SourceOutput;

mod common;
use common::{accepted, entry_definition};

fn lowered(source: &str) -> SourceOutput {
    accepted(Path::new("private_let.ri"), source)
}

/// The message of every error in `output`, each a private-let read.
fn error_messages(output: &SourceOutput) -> Vec<String> {
    output
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| {
            assert_eq!(
                d.code,
                Some(DiagnosticCode::PrivateLetReadFromAnotherDefinition),
                "every error is a private-let read: {d:#?}"
            );
            d.message.clone()
        })
        .collect()
}

/// The names of `Asm`'s members that have a unit.
fn asm_members_with_units(output: &SourceOutput) -> Vec<String> {
    let asm = output
        .definitions
        .get(&entry_definition("Asm"))
        .unwrap_or_else(|| panic!("`Asm` is in the list"));
    asm.members
        .iter()
        .filter(|member| member.unit.is_some())
        .filter_map(|member| member.name.as_ref().map(|name| name.as_str().to_string()))
        .collect()
}

fn private_read(reader: &str) -> String {
    format!("`{reader}` reads `area`, a `let` of `Plate` that is not `pub`")
}

const PLATE: &str = "structure def Plate {\n    \
                         param t : Length = 3mm\n    \
                         let area = t * 40mm\n    \
                         pub let width = 40mm\n\
                     }\n";

#[test]
fn a_read_through_a_sub_or_a_value_is_one_error_each_and_a_pub_let_is_none() {
    let source = format!(
        "{PLATE}\
         structure def Asm {{\n    \
             sub p : Plate\n    \
             let a = self.p.area\n    \
             let c = Plate(t: 2mm)\n    \
             let b = c.area\n    \
             let w = self.p.width\n\
         }}\n"
    );
    let output = lowered(&source);
    assert_eq!(
        error_messages(&output),
        vec![private_read("a"), private_read("b")],
        "`a` reads it through the sub, `b` through a value; `w` reads a `pub let`"
    );
    assert_eq!(
        asm_members_with_units(&output),
        ["a", "c", "b", "w"],
        "a member whose unit reads a private `let` keeps its unit"
    );
}

#[test]
fn a_read_through_a_quantifier_binder_or_a_list_element_is_an_error() {
    let source = format!(
        "{PLATE}\
         structure def Asm {{\n    \
             let plates = [Plate(t: 1mm), Plate(t: 2mm)]\n    \
             let all = forall q in plates: q.area > 1mm * 1mm\n    \
             let first = plates[0].area\n    \
             let wide = forall q in plates: q.width > 1mm\n\
         }}\n"
    );
    assert_eq!(
        error_messages(&lowered(&source)),
        vec![private_read("all"), private_read("first")],
        "`all` reads it through a quantifier's binder, `first` through a list's \
         element; `wide` reads a `pub let`"
    );
}
