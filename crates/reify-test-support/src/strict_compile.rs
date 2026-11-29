//! The strict (NS-V1) program compile that `reify check` runs on a file: it
//! follows the entry's user and `std.*` imports under the host cfg, checks the
//! module header against the file's location, and re-homes import diagnostics
//! onto the entry. The one difference from `reify check` is the constraint
//! checker: every constraint is Indeterminate, as at compile time.

use std::path::Path;

use reify_compiler::cfg::CfgSet;
use reify_compiler::parse_with_stdlib;
use reify_compiler::program::{self, CompiledProgram};
use reify_core::ModulePath;
use reify_ir::Satisfaction;

use crate::mocks::MockConstraintChecker;

/// Compile `source` as if it were the file at `path`. A source that does not
/// parse is `Err` with its parse error messages.
pub fn compile_entry_source(path: &Path, source: &str) -> Result<CompiledProgram, Vec<String>> {
    let stem = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let parsed = parse_with_stdlib(source, ModulePath::single(&stem));
    if !parsed.errors.is_empty() {
        return Err(parsed.errors.iter().map(|e| e.message.clone()).collect());
    }
    Ok(program::compile_program_with_parsed_entry(
        path,
        source,
        &parsed,
        &program::entry_dir_resolver(path),
        &CfgSet::host_default(),
        &MockConstraintChecker::new().with_default(Satisfaction::Indeterminate),
    ))
}

/// [`compile_entry_source`] over the file's own contents.
pub fn compile_entry_file(path: &Path) -> Result<CompiledProgram, Vec<String>> {
    let source = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("strict_compile: cannot read '{}': {e}", path.display()));
    compile_entry_source(path, &source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::temp_dirs::prefixed_tempdir;
    use reify_core::{Diagnostic, DiagnosticCode, Severity};

    const PRODUCER: &str = "\
module producer

pub structure def Pulley {
    param width : Length = 10mm
}
";

    const CONSUMER: &str = "\
module consumer

import producer

structure def Rig {
    sub p = Pulley()
}
";

    /// `module plate`, whose GPa is a name of the generated std.si_units and no
    /// builtin unit, preceded by `header`.
    fn plate_source(header: &str) -> String {
        format!(
            "module plate\n\n{header}structure def Plate {{\n    param e : Pressure = 200GPa\n}}\n"
        )
    }

    fn errors(diagnostics: &[Diagnostic]) -> Vec<&Diagnostic> {
        diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect()
    }

    fn has_code(diagnostics: &[Diagnostic], code: DiagnosticCode) -> bool {
        diagnostics.iter().any(|d| d.code == Some(code))
    }

    #[test]
    fn a_user_import_resolves_to_the_sibling_file_of_the_entry() {
        let dir = prefixed_tempdir("strict-compile-sibling-");
        let consumer = dir.path().join("consumer.ri");
        std::fs::write(&consumer, CONSUMER).expect("write consumer.ri");

        let alone = compile_entry_file(&consumer).expect("consumer.ri parses");
        assert!(
            !errors(&alone.entry().diagnostics).is_empty(),
            "with no producer.ri beside it, `import producer` must not resolve"
        );

        std::fs::write(dir.path().join("producer.ri"), PRODUCER).expect("write producer.ri");
        let program = compile_entry_file(&consumer).expect("consumer.ri parses");
        let errors = errors(&program.entry().diagnostics);
        assert!(
            errors.is_empty(),
            "the sibling producer.ri must supply Pulley, got: {errors:?}"
        );
    }

    #[test]
    fn a_module_line_naming_another_location_draws_module_path_mismatch() {
        let dir = prefixed_tempdir("strict-compile-header-");
        let path = dir.path().join("actual.ri");
        let body = "structure def S {\n    param w : Length = 1mm\n}\n";

        let matching = compile_entry_source(&path, &format!("module actual\n\n{body}"))
            .expect("the matching source parses");
        assert!(
            !has_code(
                &matching.entry().diagnostics,
                DiagnosticCode::ModulePathMismatch
            ),
            "`module actual` in actual.ri matches its location, got: {:?}",
            matching.entry().diagnostics
        );

        let mismatched = compile_entry_source(&path, &format!("module wrong.path\n\n{body}"))
            .expect("the mismatched source parses");
        assert!(
            has_code(
                &mismatched.entry().diagnostics,
                DiagnosticCode::ModulePathMismatch
            ),
            "`module wrong.path` in actual.ri must draw E_MODULE_PATH_MISMATCH, got: {:?}",
            mismatched.entry().diagnostics
        );
    }

    #[test]
    fn a_source_that_does_not_parse_is_err_with_its_parse_messages() {
        let dir = prefixed_tempdir("strict-compile-parse-");
        let messages = compile_entry_source(&dir.path().join("broken.ri"), "structure def {")
            .expect_err("an unparsable source must be Err");
        assert!(
            messages.iter().any(|message| !message.is_empty()),
            "the Err must carry the parse error messages, got: {messages:?}"
        );
    }

    #[test]
    fn a_std_name_resolves_only_through_its_import() {
        let dir = prefixed_tempdir("strict-compile-std-");
        let path = dir.path().join("plate.ri");

        let bare = compile_entry_source(&path, &plate_source("")).expect("the bare plate parses");
        let fixits: Vec<&Diagnostic> = bare
            .entry()
            .diagnostics
            .iter()
            .filter(|d| d.code == Some(DiagnosticCode::StdNameNotImported))
            .collect();
        assert!(
            fixits
                .iter()
                .any(|d| d.candidates.iter().any(|c| c == "std.si_units")),
            "GPa with no import must draw E_STD_NAME_NOT_IMPORTED offering std.si_units, got: {:?}",
            bare.entry().diagnostics
        );

        let imported = compile_entry_source(&path, &plate_source("import std.si_units\n\n"))
            .expect("the importing plate parses");
        let errors = errors(&imported.entry().diagnostics);
        assert!(
            errors.is_empty(),
            "`import std.si_units` must make GPa visible, got: {errors:?}"
        );
    }

    #[test]
    fn an_imported_modules_errors_are_rehomed_onto_the_entry() {
        let dir = prefixed_tempdir("strict-compile-rehome-");
        let producer = PRODUCER.replace("10mm", "10mm\n    param e : Pressure = 200GPa");
        std::fs::write(dir.path().join("producer.ri"), producer).expect("write producer.ri");

        let program = compile_entry_source(&dir.path().join("consumer.ri"), CONSUMER)
            .expect("consumer.ri parses");
        let rehomed: Vec<&Diagnostic> = program.rehomed_from("producer").collect();
        assert!(
            rehomed.iter().any(|d| d.severity == Severity::Error
                && d.code == Some(DiagnosticCode::StdNameNotImported)),
            "producer.ri's unimported GPa must reach the entry as a re-homed Error, got: \
             {rehomed:?}"
        );
    }
}
