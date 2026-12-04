//! The second output of the new evaluation core: a program's definition list
//! and member tables, lowered from source. docs/prds/instances-on-the-core.md
//! section 5.2.
//!
//! The member forms are lowered from the syntax tree. Names and declared types
//! are read from the existing compile's output, which runs unchanged as the
//! resolver; its diagnostics are not forwarded, since the two lowerings
//! disagree by design on what compiles.

mod braces;
mod braces_let_types;
mod collection_counts;
mod count_constraint;
mod default_roots;
mod definition_list;
mod definition_scope;
mod definition_units;
mod forall_range;
mod group;
mod guard;
mod inherited_members;
mod local_scope;
mod member_kind;
mod member_table;
mod module_context;
mod program_modules;
mod recursion;
mod reference_table;
mod refusal;
mod stdlib_modules;
mod table_collections;
mod unit;
mod unit_content;
mod unit_id;
mod uses;

use std::path::Path;

use reify_core::Diagnostic;

pub use default_roots::default_roots;
pub use definition_list::{Definition, DefinitionList, Marks};
pub use forall_range::{CollectionRoot, ForallOver};
pub use guard::Guard;
pub use member_kind::MemberKind;
pub use member_table::{
    CollectionMember, DeclaredType, KeyedEntry, Member, MemberOrigin, MemberTable, Visibility,
};
pub use reference_table::{InstanceQuery, Reference, ReferenceRead, ReferenceRoot, ReferenceTable};
pub use refusal::SourceRefusal;
pub use unit::{Argument, ArgumentScope, Unit, Units};
pub use unit_content::UnitContent;
pub use unit_id::UnitId;

/// What the second output makes of a program.
#[derive(Debug, Clone)]
pub struct SourceOutput {
    pub definitions: DefinitionList,
    /// Every defect found, each coded. A defect in a member leaves the
    /// member in its table; a constraint not typed `Bool` stays there with
    /// no unit. A definition that repeats an earlier name in its module is
    /// reported and not listed.
    pub diagnostics: Vec<Diagnostic>,
}

/// Lower the program rooted at `entry_path`, whose text is `entry_source`
/// (`entry_path` need not exist; imports resolve from its directory).
// G-allow: the session layer (#10551) calls this in production; reify-eval-instances' unit tests and the corpus runner call it until then
pub fn compile_entry(entry_path: &Path, entry_source: &str) -> Result<SourceOutput, SourceRefusal> {
    let program = program_modules::ProgramModules::compile(entry_path, entry_source)?;
    let stdlib = if program.binds_against_stdlib() {
        Some(stdlib_modules::lowered().as_ref().map_err(Clone::clone)?)
    } else {
        None
    };
    let mut diagnostics = Vec::new();
    let mut definitions = program.lower(
        stdlib_modules::compiled(),
        stdlib_modules::contexts()?,
        stdlib.map_or(&[], |stdlib| stdlib.definitions.as_slice()),
        &mut diagnostics,
    )?;
    if let Some(stdlib) = stdlib {
        definitions.extend(stdlib.definitions.iter().cloned());
        diagnostics.extend(stdlib.errors.iter().cloned());
    }
    Ok(SourceOutput {
        definitions: DefinitionList::new(definitions),
        diagnostics,
    })
}
