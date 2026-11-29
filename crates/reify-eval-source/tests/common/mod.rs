//! What every test file of the second output names an entry definition with,
//! and how it compiles a program through its one entry, `compile_entry`.
//! A module's definitions are named in `modules.rs`, which only the files
//! that name one include (by `#[path]`), so no test binary compiles a helper
//! it never calls.

use std::path::Path;

use reify_core::{DefinitionName, PathName};
use reify_eval_source::{SourceOutput, compile_entry};

pub fn name(text: &str) -> PathName {
    PathName::new(text).unwrap_or_else(|e| panic!("`{text}` is not a name: {e:?}"))
}

pub fn entry_definition(text: &str) -> DefinitionName {
    DefinitionName::new(None, name(text))
}

pub fn accepted(path: &Path, source: &str) -> SourceOutput {
    compile_entry(path, source)
        .unwrap_or_else(|refusal| panic!("the source was refused: {refusal:?}\n{source}"))
}
