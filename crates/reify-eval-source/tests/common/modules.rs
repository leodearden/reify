//! What a test file of the second output names a module's definition with.

use reify_core::{DefinitionName, ModuleName};

use crate::common::name;

pub fn module(dotted: &str) -> ModuleName {
    ModuleName::new(dotted.split('.').map(name).collect())
        .unwrap_or_else(|e| panic!("`{dotted}` is not a module: {e:?}"))
}

pub fn module_definition(dotted: &str, text: &str) -> DefinitionName {
    DefinitionName::new(Some(module(dotted)), name(text))
}
