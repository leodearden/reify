//! What the second output's test files name its definitions with, and how
//! they compile a program through its one entry, `compile_entry`.

use std::path::Path;

use reify_core::{DefinitionName, ModuleName, PathName};
use reify_eval_source::{SourceOutput, compile_entry};

pub fn name(text: &str) -> PathName {
    PathName::new(text).unwrap_or_else(|e| panic!("`{text}` is not a name: {e:?}"))
}

pub fn module(dotted: &str) -> ModuleName {
    ModuleName::new(dotted.split('.').map(name).collect())
        .unwrap_or_else(|e| panic!("`{dotted}` is not a module: {e:?}"))
}

pub fn entry_definition(text: &str) -> DefinitionName {
    DefinitionName::new(None, name(text))
}

pub fn module_definition(dotted: &str, text: &str) -> DefinitionName {
    DefinitionName::new(Some(module(dotted)), name(text))
}

pub fn accepted(path: &Path, source: &str) -> SourceOutput {
    compile_entry(path, source)
        .unwrap_or_else(|refusal| panic!("the source was refused: {refusal:?}\n{source}"))
}
