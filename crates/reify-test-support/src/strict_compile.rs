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
