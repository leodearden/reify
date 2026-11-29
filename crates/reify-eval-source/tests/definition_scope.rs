//! The scope a unit of source compiles in (docs/prds/instances-on-the-core.md
//! section 5.2): which definitions and traits its names bind to, seen through
//! the second output's one entry, `compile_entry`.
//!
//! Each program is one the existing compile accepts, which each test checks
//! first: a defect found here is the second output's.

use std::path::Path;

use reify_compiler::cfg::CfgSet;
use reify_compiler::{CompiledModule, program};
use reify_core::{DefinitionName, Diagnostic, DiagnosticCode, Severity, Type};
use reify_eval_source::{
    ArgumentScope, DeclaredType, Definition, Member, MemberKind, SourceOutput,
};
use reify_ir::{
    ConstraintChecker, ConstraintDiagnostics, ConstraintInput, ConstraintResult, Satisfaction,
};

mod common;
#[path = "common/modules.rs"]
mod modules;
use common::{accepted, entry_definition};
use modules::module_definition;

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

/// The existing program compile's entry module, for the program rooted at
/// `entry_path`, whose text is `source`; every import's Error is re-homed
/// onto it.
fn existing_compile(entry_path: &Path, source: &str) -> CompiledModule {
    program::compile_program(
        entry_path,
        source,
        &program::entry_dir_resolver(entry_path),
        &CfgSet::default(),
        &Indeterminate,
    )
    .into_entry()
}

fn error_diagnostics(diagnostics: &[Diagnostic]) -> Vec<&Diagnostic> {
    diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

/// The program's second output, once the existing compile has accepted it.
fn lowered(entry_path: &Path, source: &str) -> SourceOutput {
    let existing = existing_compile(entry_path, source);
    let existing = error_diagnostics(&existing.diagnostics);
    assert!(
        existing.is_empty(),
        "the existing compile accepts the program: {existing:#?}\n{source}"
    );
    accepted(entry_path, source)
}

fn errors(output: &SourceOutput) -> Vec<&Diagnostic> {
    error_diagnostics(&output.diagnostics)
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

const CYLINDRICAL: &str = "trait Cylindrical {\n    \
         param diameter : Length\n    \
         param length : Length\n    \
         fn lateral_area(self) -> Scalar<Area> { pi * diameter * length }\n\
     }\n\
     structure def Pin : Cylindrical {\n    \
         param diameter : Length = 8mm\n    \
         param length : Length = 40mm\n\
     }\n";

/// Each constraint of `definition`, in order.
fn constraints(definition: &Definition) -> Vec<&Member> {
    definition
        .members
        .iter()
        .filter(|m| m.kind == MemberKind::Constraint)
        .collect()
}

/// The type the existing compile gives the cell `cell` of `definition`.
fn existing_cell_type<'c>(compiled: &'c CompiledModule, definition: &str, cell: &str) -> &'c Type {
    let template = compiled
        .templates
        .iter()
        .find(|t| t.name == definition)
        .unwrap_or_else(|| panic!("the existing compile has a template of `{definition}`"));
    &template
        .value_cells
        .iter()
        .find(|c| c.id.member == cell)
        .unwrap_or_else(|| panic!("the template of `{definition}` has a cell `{cell}`"))
        .cell_type
}

#[test]
fn a_trait_qualified_call_compiles_in_every_unit() {
    let source = format!(
        "{CYLINDRICAL}\
         structure def HalfPin : Cylindrical {{\n    \
             param diameter : Length = 8mm\n    \
             param length : Length = 40mm\n    \
             fn lateral_area(self) -> Scalar<Area> {{ pi * diameter * length / 2 }}\n\
         }}\n\
         structure def Assembly {{\n    \
             sub pin : Pin\n    \
             sub hp : HalfPin\n    \
             let wetted = pin.(Cylindrical::lateral_area)()\n    \
             let typed : Scalar<Area> = hp.(Cylindrical::lateral_area)()\n    \
             constraint pin.(Cylindrical::lateral_area)() > hp.(Cylindrical::lateral_area)()\n\
         }}\n"
    );
    let path = Path::new("trait_call.ri");
    let output = lowered(path, &source);
    assert!(
        errors(&output).is_empty(),
        "the second output accepts what the existing compile does: {:#?}",
        errors(&output)
    );
    let assembly = definition(&output, &entry_definition("Assembly"));
    for cell in ["wetted", "typed"] {
        assert!(
            member(assembly, cell).unit.is_some(),
            "`{cell}`'s value is a unit"
        );
    }
    let constraints = constraints(assembly);
    assert_eq!(constraints.len(), 1, "Assembly has one constraint");
    assert!(
        constraints[0].unit.is_some(),
        "the constraint's verdict is a unit"
    );
    let existing = existing_compile(path, &source);
    assert_eq!(
        member(assembly, "wetted").declared_type,
        DeclaredType::Value(existing_cell_type(&existing, "Assembly", "wetted").clone()),
        "the untyped let has the type the existing compile gives it"
    );
}

#[test]
fn the_trait_instance_fn_example_compiles() {
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/trait_assoc_fn_cylinder.ri"
    ));
    let output = lowered(Path::new("trait_assoc_fn_cylinder.ri"), source);
    assert!(
        errors(&output).is_empty(),
        "the second output accepts what the existing compile does: {:#?}",
        errors(&output)
    );
}

#[test]
fn a_trait_qualified_call_on_a_sub_that_does_not_conform_is_rejected() {
    let source = format!(
        "{CYLINDRICAL}\
         structure def Plain {{\n    \
             param diameter : Length = 1mm\n    \
             param length : Length = 1mm\n\
         }}\n\
         structure def Bad {{\n    \
             sub p : Plain\n    \
             let w = p.(Cylindrical::lateral_area)()\n\
         }}\n"
    );
    let path = Path::new("not_conforming.ri");
    let existing = existing_compile(path, &source);
    let existing_codes: Vec<Option<DiagnosticCode>> = error_diagnostics(&existing.diagnostics)
        .iter()
        .map(|d| d.code)
        .collect();
    assert_eq!(
        existing_codes,
        vec![Some(DiagnosticCode::TraitNotImplemented)],
        "the existing compile rejects the call on a sub that does not conform: {:#?}",
        existing.diagnostics
    );
    let output = accepted(path, &source);
    assert!(
        errors(&output)
            .iter()
            .any(|d| d.code == Some(DiagnosticCode::TraitNotImplemented)),
        "the second output rejects it too: {:#?}",
        output.diagnostics
    );
}

#[test]
fn a_type_parameters_bound_trait_types_its_member_reads() {
    let source = "trait Seal { param thickness : Length }\n\
                  structure def Bearing<T: Seal> {\n    \
                      param bore_radius : Length = 3mm\n    \
                      param seal : T\n    \
                      constraint seal.thickness < bore_radius\n\
                  }\n";
    let output = lowered(Path::new("bounded.ri"), source);
    assert!(
        errors(&output).is_empty(),
        "the second output accepts what the existing compile does: {:#?}",
        errors(&output)
    );
    let bearing = definition(&output, &entry_definition("Bearing"));
    let constraints = constraints(bearing);
    assert_eq!(constraints.len(), 1, "Bearing has one constraint");
    assert!(
        constraints[0].unit.is_some(),
        "the constraint's verdict is a unit"
    );
}

#[test]
fn an_inherited_members_value_type_binds_in_its_traits_module() {
    let main = "module main\n\
                import lib\n\
                structure def Foo { param x : Length = 1mm }\n\
                structure def Asm : Holder { }\n";
    let lib = "module lib\n\
               pub trait Holder { param fs : List<Foo> = [] }\n\
               structure def Foo { param y : Length = 5mm }\n";
    let (_dir, entry) = two_files(main, lib);
    let output = lowered(&entry, main);
    let asm = definition(&output, &entry_definition("Asm"));
    assert!(
        asm.uses.contains(&module_definition("lib", "Foo")),
        "the inherited `fs`'s type is written in `lib`, where `Foo` is lib's: {:?}",
        asm.uses
    );
    assert!(
        !asm.uses.contains(&entry_definition("Foo")),
        "the entry's `Foo` is not what the trait's text names: {:?}",
        asm.uses
    );
}

#[test]
fn a_read_through_an_inherited_member_walks_the_definition_its_trait_names() {
    let main = "module main\n\
                import lib\n\
                structure def Foo { let area = 1mm * 1mm }\n\
                structure def Asm : Holder { let a = self.fs[0].area }\n";
    let lib = "module lib\n\
               pub trait Holder { param fs : List<Foo> = [] }\n\
               structure def Foo { pub let area = 2mm * 2mm }\n";
    let (_dir, entry) = two_files(main, lib);
    let output = lowered(&entry, main);
    assert!(
        errors(&output).is_empty(),
        "`fs` holds lib's `Foo`, whose `area` is `pub`: {:#?}",
        errors(&output)
    );
}
