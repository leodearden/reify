//! What one module's definitions and expressions resolve against: its own
//! compile and the modules that compile bound its names over, read through
//! the existing name binding (`reify_compiler::name_env`).

use std::collections::HashMap;
use std::sync::OnceLock;

use reify_ast::{Declaration, ParsedModule, TraitDecl};
use reify_compiler::name_env::{self, Origin, Tier};
use reify_compiler::{
    CompiledModule, CompiledTrait, EntityKind, PreludeContext, TopologyTemplate, TraitContracts,
    UnitEntry, UnitRegistry, WrittenTypes, module_trait_contracts, seed_prelude_units,
};
use reify_core::{DefinitionName, ModuleName, ModulePath, PathName};
use reify_ir::{CompiledFunction, EnumDef};

/// One module as the second output lowers it: its parse, its compile, and the
/// modules its compile bound names against.
pub(crate) struct ModuleContext<'m> {
    name: Option<ModuleName>,
    parsed: &'m ParsedModule,
    compiled: &'m CompiledModule,
    /// What a sub's written target can bind to, any kind: the module's own
    /// templates, each import's `pub` ones, then every stdlib one.
    sub_targets: HashMap<&'m str, (&'m TopologyTemplate, Origin<'m>)>,
    /// The trait each name binds to, and where it is declared.
    traits: HashMap<&'m str, (&'m CompiledTrait, Origin<'m>)>,
    /// The templates an expression's constructor call can name, each with
    /// where it is declared: the module's own, and every prelude structure
    /// that wins its name.
    templates: HashMap<String, (&'m TopologyTemplate, Origin<'m>)>,
    enums: Vec<EnumDef>,
    /// The functions an expression of the module can call, in binding
    /// precedence order, each with where it is declared.
    bound_functions: Vec<(&'m CompiledFunction, Origin<'m>)>,
    /// The same functions, as the existing expression compiler takes them.
    functions: Vec<CompiledFunction>,
    /// The units a quantity written in the module can name: each prelude
    /// unit that wins its name, then the module's own.
    units: UnitRegistry,
    /// What the trait contracts in the module's scope give its expressions,
    /// as the existing compile gives them to its entities.
    trait_contracts: TraitContracts,
    /// The prelude the existing compile compiled the module against.
    compiled_against: Vec<&'m CompiledModule>,
    /// How a type written in the module resolves, built when first asked.
    written_types: OnceLock<WrittenTypes>,
}

impl<'m> ModuleContext<'m> {
    /// `tier` is the modules the module's compile binds against when it does
    /// not opt out with `#no_prelude`; `compiled_against` is the prelude the
    /// existing compile compiled it against, in that order; `name` is `None`
    /// for the entry file.
    pub(crate) fn new(
        name: Option<ModuleName>,
        parsed: &'m ParsedModule,
        compiled: &'m CompiledModule,
        tier: Vec<&'m CompiledModule>,
        compiled_against: &[&'m CompiledModule],
    ) -> Self {
        let trait_contracts =
            module_trait_contracts(parsed, &PreludeContext::new(compiled_against), compiled);
        let prelude = if has_no_prelude(parsed) {
            Vec::new()
        } else {
            tier
        };
        let (imports, stdlib): (Vec<&CompiledModule>, Vec<&CompiledModule>) = prelude
            .iter()
            .copied()
            .partition(|module| Origin::Module(&module.path).tier() == Tier::Import);
        let sub_targets = name_env::bind_scopes::<TopologyTemplate, _, _, _>(
            &compiled.templates,
            imports.iter().copied(),
            stdlib.iter().copied(),
        )
        .winning_candidates()
        .iter()
        .map(|candidate| {
            let target = candidate.definition;
            (target.name.as_str(), (target, candidate.origin))
        })
        .collect();
        let bound =
            name_env::bind::<TopologyTemplate, _>(&compiled.templates, prelude.iter().copied());
        let templates = bound
            .winning_candidates()
            .iter()
            .filter(|candidate| {
                candidate.origin == Origin::Local
                    || candidate.definition.entity_kind == EntityKind::Structure
            })
            .map(|candidate| {
                let template = candidate.definition;
                (template.name.clone(), (template, candidate.origin))
            })
            .collect();
        let traits =
            name_env::bind::<CompiledTrait, _>(&compiled.trait_defs, prelude.iter().copied())
                .winning_candidates()
                .iter()
                .map(|candidate| {
                    let declared = candidate.definition;
                    (declared.name.as_str(), (declared, candidate.origin))
                })
                .collect();
        let enums = name_env::bind::<EnumDef, _>(&compiled.enum_defs, prelude.iter().copied())
            .winners()
            .cloned()
            .collect();
        let bound_functions: Vec<(&CompiledFunction, Origin<'_>)> =
            name_env::bind::<CompiledFunction, _>(&compiled.functions, prelude.iter().copied())
                .winning_candidates()
                .iter()
                .map(|candidate| (candidate.definition, candidate.origin))
                .collect();
        let functions = bound_functions
            .iter()
            .map(|(function, _)| (*function).clone())
            .collect();
        let units = unit_registry(compiled, &prelude);
        Self {
            name,
            parsed,
            compiled,
            sub_targets,
            traits,
            templates,
            enums,
            bound_functions,
            functions,
            units,
            trait_contracts,
            compiled_against: compiled_against.to_vec(),
            written_types: OnceLock::new(),
        }
    }

    /// Each name the module's constructor calls can name, with the
    /// definition it binds to, for a definition's compile scope.
    pub(crate) fn constructors(&self) -> impl Iterator<Item = (&str, SubTarget<'m>)> {
        self.templates.iter().map(|(written, (template, origin))| {
            let definition = SubTarget {
                name: self.qualified(*origin, written),
                template,
            };
            (written.as_str(), definition)
        })
    }

    pub(crate) fn enums(&self) -> &[EnumDef] {
        &self.enums
    }

    pub(crate) fn functions(&self) -> &[CompiledFunction] {
        &self.functions
    }

    /// The units the module's quantities can name.
    pub(crate) fn unit_registry(&self) -> &UnitRegistry {
        &self.units
    }

    /// The trait contracts in the module's scope.
    pub(crate) fn trait_contracts(&self) -> &TraitContracts {
        &self.trait_contracts
    }

    /// How a type written in the module resolves, as the existing compile
    /// resolves a `let`'s annotation there.
    pub(crate) fn written_types(&self) -> &WrittenTypes {
        self.written_types.get_or_init(|| {
            WrittenTypes::of_module(self.parsed, &PreludeContext::new(&self.compiled_against))
        })
    }

    /// The module's name; `None` for the entry file.
    pub(crate) fn name(&self) -> Option<&ModuleName> {
        self.name.as_ref()
    }

    pub(crate) fn parsed(&self) -> &'m ParsedModule {
        self.parsed
    }

    pub(crate) fn path(&self) -> &'m ModulePath {
        &self.parsed.path
    }

    /// The qualified name of a definition this module declares.
    pub(crate) fn own_definition(&self, name: &str) -> DefinitionName {
        DefinitionName::new(self.name.clone(), identifier(name))
    }

    /// The existing compile's template of a definition this module declares.
    pub(crate) fn own_template(&self, name: &str) -> Option<&'m TopologyTemplate> {
        self.compiled.templates.iter().find(|t| t.name == name)
    }

    /// The definition a sub's written target binds to, as the existing
    /// compile checks it: this module's own, then each import's `pub` ones,
    /// then the standard library's.
    pub(crate) fn sub_target(&self, written: &str) -> Option<SubTarget<'m>> {
        let (template, origin) = *self.sub_targets.get(written)?;
        Some(SubTarget {
            name: self.qualified(origin, written),
            template,
        })
    }

    /// The qualified name of the definition `name` declared at `origin`, as
    /// this module's bindings report it.
    fn qualified(&self, origin: Origin<'_>, name: &str) -> DefinitionName {
        let module = match origin.module() {
            None => self.name.clone(),
            Some(path) => Some(module_name(path)),
        };
        DefinitionName::new(module, identifier(name))
    }

    /// The declaration of the trait `name` this module declares.
    fn own_trait_decl(&self, name: &str) -> Option<&'m TraitDecl> {
        self.parsed.declarations.iter().find_map(|decl| match decl {
            Declaration::Trait(declared) if declared.name == name => Some(declared),
            _ => None,
        })
    }
}

/// The definition a written name binds to, as a sub's target or a
/// constructor call's definition, and its existing-compile template.
pub(crate) struct SubTarget<'m> {
    pub(crate) name: DefinitionName,
    pub(crate) template: &'m TopologyTemplate,
}

/// Every module a program's names can bind into: its user modules and the
/// standard library.
pub(crate) struct ModuleSet<'p, 'm> {
    modules: Vec<&'p ModuleContext<'m>>,
}

/// A trait a written name binds to: its qualified name, its declaration and
/// compile, and the module that declares it, against which its own
/// refinements resolve.
pub(crate) struct ResolvedTrait<'p, 'm> {
    pub(crate) name: DefinitionName,
    pub(crate) decl: &'m TraitDecl,
    pub(crate) compiled: &'m CompiledTrait,
    pub(crate) module: &'p ModuleContext<'m>,
}

impl<'p, 'm> ModuleSet<'p, 'm> {
    pub(crate) fn new(modules: Vec<&'p ModuleContext<'m>>) -> Self {
        Self { modules }
    }

    /// The module named `name`; `None` names the entry file.
    pub(crate) fn module(&self, name: Option<&ModuleName>) -> Option<&'p ModuleContext<'m>> {
        self.modules
            .iter()
            .copied()
            .find(|module| module.name.as_ref() == name)
    }

    /// The trait `written` names in `module`, bound as the existing compile
    /// binds it, with the declaration it was compiled from; `None` when the
    /// name binds to no trait.
    pub(crate) fn trait_named(
        &self,
        module: &'p ModuleContext<'m>,
        written: &str,
    ) -> Option<ResolvedTrait<'p, 'm>> {
        let (compiled, origin) = *module.traits.get(written)?;
        let declaring = self.declaring(module, origin, "trait", written);
        let decl = declaring.own_trait_decl(written).unwrap_or_else(|| {
            panic!(
                "the compiled trait `{written}` of `{}` has a declaration there",
                declaring.path()
            )
        });
        Some(ResolvedTrait {
            name: module.qualified(origin, written),
            decl,
            compiled,
            module: declaring,
        })
    }

    /// The functions a call of `name` written in `module`'s text can run,
    /// in binding precedence order, each with the module that declares it,
    /// where its own calls bind.
    pub(crate) fn functions_called(
        &self,
        module: &'p ModuleContext<'m>,
        name: &str,
    ) -> Vec<(&'m CompiledFunction, &'p ModuleContext<'m>)> {
        module
            .bound_functions
            .iter()
            .filter(|(function, _)| function.name == name)
            .map(|&(function, origin)| (function, self.declaring(module, origin, "function", name)))
            .collect()
    }

    /// The module that declares the `kind` `name`, which `module` binds at
    /// `origin`.
    fn declaring(
        &self,
        module: &'p ModuleContext<'m>,
        origin: Origin<'_>,
        kind: &str,
        name: &str,
    ) -> &'p ModuleContext<'m> {
        let Some(path) = origin.module() else {
            return module;
        };
        self.modules
            .iter()
            .copied()
            .find(|m| m.path() == path)
            .unwrap_or_else(|| {
                panic!("the {kind} `{name}` binds into `{path}`, a module of the program")
            })
    }
}

/// The units `compiled` can name over `prelude`, registered as the existing
/// compile registers them (`compile_builder::units_phase::phase_units`): the
/// prelude's first, then the module's own. A collision warning or a duplicate
/// is the existing compile's to report, so neither is kept here.
fn unit_registry(compiled: &CompiledModule, prelude: &[&CompiledModule]) -> UnitRegistry {
    let mut registry = UnitRegistry::new();
    let _collision_warnings = seed_prelude_units(&mut registry, prelude);
    for unit in &compiled.units {
        let _duplicate = registry.register(UnitEntry::from_compiled_for_prelude(
            unit,
            compiled.path.to_string(),
        ));
    }
    registry
}

/// Whether a module opts out of every prelude, the test the existing compile
/// applies (`compile_builder::pre_pass::effective_prelude`).
pub(crate) fn has_no_prelude(parsed: &ParsedModule) -> bool {
    parsed.pragmas.iter().any(|p| p.name == "no_prelude")
}

/// A module's name as a definition name's module.
pub(crate) fn module_name(path: &ModulePath) -> ModuleName {
    ModuleName::new(path.0.iter().map(|s| identifier(s)).collect())
        .unwrap_or_else(|e| panic!("a compiled module's path `{path}` is a module name: {e:?}"))
}

/// A name the parser accepted as an identifier: a member's, a definition's,
/// or a module path's segment.
pub(crate) fn identifier(text: &str) -> PathName {
    PathName::new(text)
        .unwrap_or_else(|e| panic!("the parser accepts `{text}` only as an identifier: {e:?}"))
}
