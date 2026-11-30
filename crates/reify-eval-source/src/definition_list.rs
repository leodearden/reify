//! The definition list: every structure and occurrence definition of the
//! program, each with its member table, its units of source and the
//! definitions it uses, keyed by its qualified name.

use reify_ast::{Declaration, MemberDecl, TraitBoundRef, TypeParamDecl};
use reify_core::{DefinitionName, Diagnostic};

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
    /// Whether it is marked `@test`.
    pub test: bool,
    /// Whether some type parameter has no default, so it has no instance
    /// without type arguments.
    pub needs_type_arguments: bool,
}

/// The program's definitions: the entry module's, then the user modules',
/// then the standard library's, each module's in source order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DefinitionList {
    definitions: Vec<Definition>,
}

impl DefinitionList {
    pub(crate) fn new(definitions: Vec<Definition>) -> Self {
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
    bounds: &'a [TraitBoundRef],
    members: &'a [MemberDecl],
    test: bool,
    needs_type_arguments: bool,
}

impl<'a> DefinitionSource<'a> {
    fn of(declaration: &'a Declaration) -> Option<Self> {
        match declaration {
            Declaration::Structure(def) => Some(Self {
                name: &def.name,
                bounds: &def.trait_bounds,
                members: &def.members,
                test: reify_ast::has_test_annotation(&def.annotations),
                needs_type_arguments: needs_type_arguments(&def.type_params),
            }),
            Declaration::Occurrence(def) => Some(Self {
                name: &def.name,
                bounds: &def.trait_bounds,
                members: &def.members,
                test: reify_ast::has_test_annotation(&def.annotations),
                needs_type_arguments: needs_type_arguments(&def.type_params),
            }),
            _ => None,
        }
    }
}

/// Whether some parameter of `type_params` has no default.
fn needs_type_arguments(type_params: &[TypeParamDecl]) -> bool {
    type_params.iter().any(|param| param.default.is_none())
}

/// A definition as its module's lowering leaves it: its table, with units
/// compiled whose references are not yet typed.
pub(crate) struct LoweredDefinition {
    pub(crate) name: DefinitionName,
    pub(crate) table: LoweredTable,
    pub(crate) test: bool,
    pub(crate) needs_type_arguments: bool,
}

/// The definitions `module` declares, in source order; the traits they
/// conform to may be declared in any of `modules`.
pub(crate) fn lower_module<'p, 'm>(
    module: &'p ModuleContext<'m>,
    modules: &ModuleSet<'p, 'm>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<LoweredDefinition>, SourceRefusal> {
    module
        .parsed()
        .declarations
        .iter()
        .filter_map(DefinitionSource::of)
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
                test: source.test,
                needs_type_arguments: source.needs_type_arguments,
            })
        })
        .collect()
}
