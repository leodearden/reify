//! The scope a unit of source compiles in (docs/prds/instances-on-the-core.md
//! section 5.2): which definitions and traits its names bind to, seen through
//! the second output's one entry, `compile_entry`.
//!
//! Each program is one the existing compile accepts, which each test checks
//! first: a defect found here is the second output's.

use std::path::Path;

use reify_compiler::cfg::CfgSet;
use reify_compiler::program;
use reify_core::{DefinitionName, Diagnostic, Severity};
use reify_eval_source::{ArgumentScope, Definition, Member, SourceOutput};
use reify_ir::{
    ConstraintChecker, ConstraintDiagnostics, ConstraintInput, ConstraintResult, Satisfaction,
};

mod common;
use common::{accepted, entry_definition, module_definition};

/// Every constraint indeterminate, as the second output's own program compile
/// is handed.
struct Indeterminate;

impl ConstraintChecker for Indeterminate {
    fn check(&self, input: &ConstraintInput) -> Vec<ConstraintResult> {
        input
            .constraints
            .iter()
            .map(|(id, _)| ConstraintResult {
                id: id.clone(),
                satisfaction: Satisfaction::Indeterminate,
                diagnostics: ConstraintDiagnostics::default(),
                indeterminate_reason: None,
            })
            .collect()
    }

    fn is_compile_time_stub(&self) -> bool {
        true
    }
}

/// The Error diagnostics the existing program compile reports for the
/// program rooted at `entry_path`, whose text is `source`.
fn existing_compile_errors(entry_path: &Path, source: &str) -> Vec<Diagnostic> {
    let compiled = program::compile_program(
        entry_path,
        source,
        &program::entry_dir_resolver(entry_path),
        &CfgSet::default(),
        &Indeterminate,
    );
    compiled
        .entry()
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .cloned()
        .collect()
}

/// The program's second output, once the existing compile has accepted it.
fn lowered(entry_path: &Path, source: &str) -> SourceOutput {
    let existing = existing_compile_errors(entry_path, source);
    assert!(
        existing.is_empty(),
        "the existing compile accepts the program: {existing:#?}\n{source}"
    );
    accepted(entry_path, source)
}

fn errors(output: &SourceOutput) -> Vec<&Diagnostic> {
    output
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

fn definition<'o>(output: &'o SourceOutput, name: &DefinitionName) -> &'o Definition {
    output
        .definitions
        .get(name)
        .unwrap_or_else(|| panic!("{name:?} is in the list"))
}

fn member<'d>(definition: &'d Definition, name: &str) -> &'d Member {
    definition
        .members
        .iter()
        .find(|m| m.name.as_ref().is_some_and(|n| n.as_str() == name))
        .unwrap_or_else(|| panic!("no member `{name}` in {:#?}", definition.members))
}

/// Each braces argument of the sub `sub` of `definition`, with whether it has
/// a unit.
fn braces_units<'d>(definition: &'d Definition, sub: &str) -> Vec<(&'d str, bool)> {
    member(definition, sub)
        .arguments
        .iter()
        .filter(|argument| argument.written == ArgumentScope::Braces)
        .map(|argument| (argument.parameter.as_str(), argument.unit.is_some()))
        .collect()
}

/// A program of two files in a fresh directory, `lib.ri` and the entry
/// `main.ri`: the entry's path, and the directory that holds both.
fn two_files(main_source: &str, lib_source: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    std::fs::write(dir.path().join("main.ri"), main_source).expect("main.ri written");
    std::fs::write(dir.path().join("lib.ri"), lib_source).expect("lib.ri written");
    let entry = dir.path().join("main.ri");
    (dir, entry)
}

#[test]
fn a_constructor_call_in_a_subs_braces_binds_in_the_writers_module() {
    let source = "import std.tolerancing\n\
                  unit hand : Length = 0.1016\n\
                  structure def Foo { param x : Length = 1mm }\n\
                  structure def Asm {\n    \
                      sub t : DimensionalTolerance {\n        \
                          nominal = Foo(x: 2mm).x\n        \
                          upper_deviation = 1hand\n        \
                          lower_deviation = 0mm\n    \
                      }\n\
                  }\n";
    let output = lowered(Path::new("braces_writer.ri"), source);
    assert!(
        errors(&output).is_empty(),
        "the second output accepts what the existing compile does: {:#?}",
        errors(&output)
    );
    let asm = definition(&output, &entry_definition("Asm"));
    assert_eq!(
        braces_units(asm, "t"),
        vec![
            ("nominal", true),
            ("upper_deviation", true),
            ("lower_deviation", true),
        ],
        "each braces assignment is a unit, its names bound in the writer's module"
    );
    assert!(
        asm.uses.contains(&entry_definition("Foo")),
        "the braces' constructor call makes an instance of the entry's `Foo`: {:?}",
        asm.uses
    );
}

const MAIN_WRITES_ITS_FOO_IN_LIBS_BRACES: &str = "module main\n\
     import lib\n\
     structure def Foo { param x : Length = 1mm }\n\
     structure def Asm { sub t : Tol { nominal = Foo(x: 2mm).x } }\n";

#[test]
fn a_braces_constructor_call_binds_the_writers_definition_not_the_targets_namesake() {
    let lib = "module lib\n\
               pub structure def Tol { param nominal : Length = 0mm }\n\
               structure def Foo { param y : Length = 5mm }\n";
    let (_dir, entry) = two_files(MAIN_WRITES_ITS_FOO_IN_LIBS_BRACES, lib);
    let output = lowered(&entry, MAIN_WRITES_ITS_FOO_IN_LIBS_BRACES);
    assert!(
        errors(&output).is_empty(),
        "the second output accepts what the existing compile does: {:#?}",
        errors(&output)
    );
    let asm = definition(&output, &entry_definition("Asm"));
    assert!(
        asm.uses.contains(&entry_definition("Foo")),
        "the braces' `Foo` is the writer's: {:?}",
        asm.uses
    );
    assert!(
        !asm.uses.contains(&module_definition("lib", "Foo")),
        "the target's module's `Foo`, which the writer cannot see, is not used: {:?}",
        asm.uses
    );
}

#[test]
fn a_braces_name_the_target_binds_otherwise_gets_no_unit() {
    let lib = "module lib\n\
               pub structure def Tol {\n    \
                   param nominal : Length = 0mm\n    \
                   sub f : Foo\n\
               }\n\
               structure def Foo { param y : Length = 5mm }\n";
    let (_dir, entry) = two_files(MAIN_WRITES_ITS_FOO_IN_LIBS_BRACES, lib);
    let output = lowered(&entry, MAIN_WRITES_ITS_FOO_IN_LIBS_BRACES);
    assert!(
        output.diagnostics.is_empty(),
        "a braces scope that cannot be built is no defect of the program: {:#?}",
        output.diagnostics
    );
    let asm = definition(&output, &entry_definition("Asm"));
    assert_eq!(
        braces_units(asm, "t"),
        vec![("nominal", false)],
        "one bare name the braces bind to two definitions: the assignment gets no unit"
    );
    assert!(
        !asm.uses.contains(&module_definition("lib", "Foo")),
        "no unit binds the target's `Foo`: {:?}",
        asm.uses
    );
}
