//! The definition list: every structure and occurrence definition of the
//! program, each with its member table, its units of source and the
//! definitions it uses, keyed by its qualified name.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use reify_ast::{Annotation, Declaration, MemberDecl, TraitBoundRef, TypeParamDecl};
use reify_core::{
    DefinitionName, Diagnostic, DiagnosticCode, DiagnosticLabel, InstancePath, SourceSpan,
};

use crate::member_table::{self, DefinitionBody, LoweredTable, MemberTable};
use crate::module_context::{ModuleContext, ModuleSet};
use crate::refusal::SourceRefusal;
use crate::unit::Units;

/// One structure or occurrence definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub name: DefinitionName,
    pub members: MemberTable,
    /// The units its member table names by id.
    pub units: Units,
    /// The definitions it uses, each once, in the order first used. A
    /// constructor call counts only where it is written in a unit, so one in
    /// a member or an argument that has none is absent.
    pub uses: Vec<DefinitionName>,
    pub marks: Marks,
}

/// What a definition's declaration says of it beside its members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marks {
    /// Whether it is marked `@test`.
    pub test: bool,
    /// Whether some type parameter has no default, so it has no instance
    /// without type arguments.
    pub needs_type_arguments: bool,
}

impl Marks {
    fn of(annotations: &[Annotation], type_params: &[TypeParamDecl]) -> Self {
        Self {
            test: reify_ast::has_test_annotation(annotations),
            needs_type_arguments: type_params.iter().any(|param| param.default.is_none()),
        }
    }
}

/// The program's definitions, each once, by its qualified name: the entry
/// module's, then the user modules', then the standard library's, each
/// module's in source order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DefinitionList {
    definitions: Vec<Definition>,
}

impl DefinitionList {
    /// Panics if `definitions` names a definition twice: `lower_module`
    /// reports a repeated name instead of listing it.
    pub(crate) fn new(definitions: Vec<Definition>) -> Self {
        if let Some(repeat) = first_repeat(&definitions) {
            panic!(
                "`{}` is listed twice: a definition list names each definition once, by its \
                 qualified name, and lower_module reports a repeat instead of listing it",
                InstancePath::new(repeat.clone())
            );
        }
        Self { definitions }
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Definition> {
        self.definitions.iter()
    }

    pub fn get(&self, name: &DefinitionName) -> Option<&Definition> {
        self.definitions.iter().find(|d| &d.name == name)
    }

    pub fn len(&self) -> usize {
        self.definitions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.definitions.is_empty()
    }
}

fn first_repeat(definitions: &[Definition]) -> Option<&DefinitionName> {
    let mut listed = HashSet::new();
    definitions
        .iter()
        .map(|definition| &definition.name)
        .find(|name| !listed.insert(*name))
}

impl<'l> IntoIterator for &'l DefinitionList {
    type Item = &'l Definition;
    type IntoIter = std::slice::Iter<'l, Definition>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// What the lowering reads of a structure or occurrence definition: the two
/// are written alike and lowered alike.
struct DefinitionSource<'a> {
    name: &'a str,
    span: SourceSpan,
    bounds: &'a [TraitBoundRef],
    members: &'a [MemberDecl],
    marks: Marks,
}

impl<'a> DefinitionSource<'a> {
    fn of(declaration: &'a Declaration) -> Option<Self> {
        match declaration {
            Declaration::Structure(def) => Some(Self {
                name: &def.name,
                span: def.span,
                bounds: &def.trait_bounds,
                members: &def.members,
                marks: Marks::of(&def.annotations, &def.type_params),
            }),
            Declaration::Occurrence(def) => Some(Self {
                name: &def.name,
                span: def.span,
                bounds: &def.trait_bounds,
                members: &def.members,
                marks: Marks::of(&def.annotations, &def.type_params),
            }),
            _ => None,
        }
    }
}

/// A definition as its module's lowering leaves it: its table, with units
/// compiled whose references are not yet typed.
pub(crate) struct LoweredDefinition {
    pub(crate) name: DefinitionName,
    pub(crate) table: LoweredTable,
    pub(crate) marks: Marks,
}

/// The definitions `module` declares, in source order, the first of each
/// name only; the traits they conform to may be declared in any of `modules`.
pub(crate) fn lower_module<'p, 'm>(
    module: &'p ModuleContext<'m>,
    modules: &ModuleSet<'p, 'm>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<LoweredDefinition>, SourceRefusal> {
    first_declarations(module, diagnostics)
        .into_iter()
        .map(|source| {
            let name = module.own_definition(source.name);
            let Some(template) = module.own_template(source.name) else {
                return Err(SourceRefusal::TemplateMissing { definition: name });
            };
            let body = DefinitionBody {
                name: &name,
                bounds: source.bounds,
                members: source.members,
            };
            let table =
                member_table::lower_definition(&body, template, module, modules, diagnostics);
            Ok(LoweredDefinition {
                name,
                table,
                marks: source.marks,
            })
        })
        .collect()
}

/// The structure and occurrence definitions `module` declares, in source
/// order, keeping the first of each name. Each later one is reported and left
/// out, so it is never lowered against the first's template, the only one the
/// existing compile keeps for the name.
fn first_declarations<'m>(
    module: &ModuleContext<'m>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<DefinitionSource<'m>> {
    let mut first_spans: HashMap<&str, SourceSpan> = HashMap::new();
    let mut first = Vec::new();
    for source in module
        .parsed()
        .declarations
        .iter()
        .filter_map(DefinitionSource::of)
    {
        match first_spans.entry(source.name) {
            Entry::Occupied(earlier) => {
                diagnostics.push(defined_again(source.name, source.span, *earlier.get()));
            }
            Entry::Vacant(slot) => {
                slot.insert(source.span);
                first.push(source);
            }
        }
    }
    first
}

fn defined_again(name: &str, repeat: SourceSpan, first: SourceSpan) -> Diagnostic {
    Diagnostic::error(format!("`{name}` is defined more than once in this module"))
        .with_code(DiagnosticCode::DuplicateDefinition)
        .with_label(DiagnosticLabel::new(repeat, "defined again here"))
        .with_label(DiagnosticLabel::new(first, "first defined here"))
}

#[cfg(test)]
mod tests {
    use reify_core::PathName;

    use super::*;

    fn definition(name: &str) -> Definition {
        Definition {
            name: DefinitionName::new(None, PathName::new(name).expect("an identifier")),
            members: MemberTable::default(),
            units: Units::default(),
            uses: Vec::new(),
            marks: Marks {
                test: false,
                needs_type_arguments: false,
            },
        }
    }

    #[test]
    #[should_panic(expected = "`A`")]
    fn a_list_naming_a_definition_twice_is_never_built() {
        DefinitionList::new(vec![definition("A"), definition("A")]);
    }

    #[test]
    fn a_list_naming_each_definition_once_is_built() {
        let list = DefinitionList::new(vec![definition("A"), definition("B")]);
        assert_eq!(list.len(), 2);
    }
}
