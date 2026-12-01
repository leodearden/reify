//! The scope a unit of source compiles in, built from the existing compile's
//! template of the definition whose instance it reads and the templates the
//! modules its names bind in see.

use std::collections::{BTreeMap, HashMap};

use reify_compiler::{
    CompilationScope, CompiledGuardedGroup, CompiledPort, GuardedDeclGroup, SubComponentDecl,
    TopologyTemplate, TraitContracts, UnitRegistry, ValueCellDecl, assoc_fn_keys,
};
use reify_core::{DefinitionName, Type};

use crate::module_context::{ModuleContext, SubTarget};

/// What one unit's expressions resolve names against: the existing compile's
/// template of the definition whose instance its own names read, the
/// definition each bare name binds to, the units its quantities name and the
/// trait contracts its calls and type parameters read, held together so that
/// a scope is never built over another registry.
pub(crate) struct DefinitionNames<'t, 'm> {
    own: &'t TopologyTemplate,
    units: &'t UnitRegistry,
    /// The contracts of the module whose text the unit is: a trait-qualified
    /// call names a trait there. For a member inherited from a trait, the
    /// conformer's module's instead (see [`Self::own`]).
    calls: &'t TraitContracts,
    /// The contracts of the module that declares `own`, where its type
    /// parameters' bounds are written.
    bounds: &'t TraitContracts,
    /// The definition each bare name binds to: as a constructor call's
    /// definition, or as the target a read through a sub walks into.
    bound: HashMap<String, SubTarget<'m>>,
    /// The templates of `bound`, as the compile scope takes them. A read
    /// through a sub walks this registry, so it holds the sub's own target, of
    /// any kind; a call is lowered as a constructor only for a structure
    /// entry.
    registry: HashMap<String, &'m TopologyTemplate>,
}

impl<'t, 'm> DefinitionNames<'t, 'm> {
    /// The names of a unit written in the text of the definition `own`,
    /// declared in `module`: the module's constructor view, with the target
    /// each of `own`'s subs and match arms binds to in `module` in place of
    /// its name's entry. Its quantities name `module`'s units, and its calls
    /// and type parameters read `module`'s trait contracts.
    ///
    /// A member `own` inherits from a trait compiles on these names too, so
    /// its unit binds its constructor names and quantities, and reads its
    /// trait calls, in `module`, the conformer's module. The functions and
    /// enums it names bind in its text's module, the trait's.
    pub(crate) fn own(own: &'t TopologyTemplate, module: &'t ModuleContext<'m>) -> Self {
        Self::over(own, module, module, own_bindings(own, module))
    }

    /// The names of a unit written in a sub's braces: in the text of
    /// `writer`, in the module `text`, about an instance of the sub's
    /// `target`, declared in `target_module`. Its own names are the target's
    /// members. A bare name binds as the writer's own text binds it: `text`'s
    /// constructor view, with the target each of `writer`'s subs and match
    /// arms binds to in `text`, which a read through `self` reaches. Over
    /// that, a name the target's subs and match arms write binds as
    /// `target_module` binds it, which a read through the target's own
    /// members reaches. Its quantities name `text`'s units, its calls read
    /// `text`'s trait contracts, and the target's type parameters read
    /// `target_module`'s.
    ///
    /// `None` when the target's module binds a name to another definition
    /// than the writer's text does: the compile scope holds one registry for
    /// both.
    pub(crate) fn braces(
        target: &SubTarget<'m>,
        target_module: &'t ModuleContext<'m>,
        writer: &TopologyTemplate,
        text: &'t ModuleContext<'m>,
    ) -> Option<Self> {
        let mut bound = own_bindings(writer, text);
        for (written, definition) in sub_bindings(target.template, target_module) {
            if bound
                .get(written)
                .is_some_and(|writers| writers.name != definition.name)
            {
                return None;
            }
            bound.insert(written.to_string(), definition);
        }
        Some(Self::over(target.template, text, target_module, bound))
    }

    /// The names of a unit about an instance of `own`, declared in
    /// `declaring`, written in the text of `text`, with `bound` its bindings.
    fn over(
        own: &'t TopologyTemplate,
        text: &'t ModuleContext<'m>,
        declaring: &'t ModuleContext<'m>,
        bound: HashMap<String, SubTarget<'m>>,
    ) -> Self {
        let registry = bound
            .iter()
            .map(|(written, definition)| (written.clone(), definition.template))
            .collect();
        Self {
            own,
            units: text.unit_registry(),
            calls: text.trait_contracts(),
            bounds: declaring.trait_contracts(),
            bound,
            registry,
        }
    }

    /// The scope the unit's expressions compile in.
    pub(crate) fn scope(&self) -> CompilationScope<'_> {
        let mut scope = scope_over(self.own, &self.registry, self.units);
        self.calls.apply_calls(&mut scope);
        self.bounds
            .apply_bounds(&mut scope, type_param_bounds(self.own));
        scope
    }

    /// The definition a constructor call of `written`, compiled in
    /// [`Self::scope`], makes an instance of.
    pub(crate) fn constructed(&self, written: &str) -> Option<DefinitionName> {
        self.bound
            .get(written)
            .map(|definition| definition.name.clone())
    }
}

/// The names of `own`'s text in `module`: the module's constructor view,
/// with the target each of `own`'s subs and match arms binds to in place of
/// its name's entry.
fn own_bindings<'m>(
    own: &TopologyTemplate,
    module: &ModuleContext<'m>,
) -> HashMap<String, SubTarget<'m>> {
    let mut bound: HashMap<String, SubTarget<'m>> = module
        .constructors()
        .map(|(written, definition)| (written.to_string(), definition))
        .collect();
    bound.extend(
        sub_bindings(own, module).map(|(written, definition)| (written.to_string(), definition)),
    );
    bound
}

/// Each name `own`'s subs and match arms write that binds to a definition in
/// `module`, with that definition.
fn sub_bindings<'a, 'm>(
    own: &'a TopologyTemplate,
    module: &'a ModuleContext<'m>,
) -> impl Iterator<Item = (&'a str, SubTarget<'m>)> {
    sub_bound_names(own).filter_map(|written| Some((written, module.sub_target(written)?)))
}

/// The names `own`'s subs and match arms write.
fn sub_bound_names(own: &TopologyTemplate) -> impl Iterator<Item = &str> {
    let arms = own
        .match_arm_groups
        .iter()
        .flat_map(|group| &group.arms)
        .filter_map(|arm| match &arm.arm_type {
            Type::StructureRef(arm_def) => Some(arm_def.as_str()),
            _ => None,
        });
    own.sub_components
        .iter()
        .map(|sub| sub.element_structure_name())
        .chain(arms)
}

/// Each of `own`'s type parameters, with the names of the traits bounding it.
fn type_param_bounds(own: &TopologyTemplate) -> impl Iterator<Item = (String, Vec<String>)> {
    own.type_params.iter().map(|param| {
        let bounds = param
            .bounds
            .iter()
            .map(|bound| bound.trait_ref.name.clone())
            .collect();
        (param.name.clone(), bounds)
    })
}

/// Whether `own` declares a member `name` that a bare name compiled in its
/// scope binds to, present or not: one [`scope_over`] registers, so a check
/// against it agrees with how such a name resolves.
pub(crate) fn declares(own: &TopologyTemplate, name: &str) -> bool {
    registered(own).any(|member| member.name() == name)
}

/// A member of a definition's template that [`scope_over`] registers: one a
/// bare name compiled in its scope binds to, present or not.
enum Registered<'t> {
    /// A value cell, other than one the existing compile makes for itself.
    Cell(&'t ValueCellDecl),
    /// A cell of a guarded group, present as the group's guard says.
    GuardedCell(&'t CompiledGuardedGroup, &'t ValueCellDecl),
    Sub(&'t SubComponentDecl),
    /// A realization, by its name.
    Realization(&'t str),
    Port(&'t CompiledPort),
    MatchGroup(&'t GuardedDeclGroup),
}

impl Registered<'_> {
    fn name(&self) -> &str {
        match self {
            Self::Cell(cell) | Self::GuardedCell(_, cell) => &cell.id.member,
            Self::Sub(sub) => &sub.name,
            Self::Realization(name) => name,
            Self::Port(port) => &port.name,
            Self::MatchGroup(group) => &group.name,
        }
    }
}

/// Each member of `own` that [`scope_over`] registers, in the order it
/// registers them.
fn registered(own: &TopologyTemplate) -> impl Iterator<Item = Registered<'_>> {
    let cells = own
        .value_cells
        .iter()
        .filter(|cell| !cell.id.member.starts_with("__"))
        .map(Registered::Cell);
    let guarded = own.guarded_groups.iter().flat_map(|group| {
        group
            .member_decls()
            .map(move |cell| Registered::GuardedCell(group, cell))
    });
    let subs = own.sub_components.iter().map(Registered::Sub);
    let realizations = own
        .realizations
        .iter()
        .filter_map(|realization| realization.name.as_deref())
        .map(Registered::Realization);
    let ports = own.ports.iter().map(Registered::Port);
    let groups = own.match_arm_groups.iter().map(Registered::MatchGroup);
    cells
        .chain(guarded)
        .chain(subs)
        .chain(realizations)
        .chain(ports)
        .chain(groups)
}

/// The scope the expressions of `own` compile in, over `registry` and
/// `units`, before its trait contracts are applied.
fn scope_over<'u>(
    own: &'u TopologyTemplate,
    registry: &'u HashMap<String, &'u TopologyTemplate>,
    units: &'u UnitRegistry,
) -> CompilationScope<'u> {
    let mut scope = CompilationScope::new(&own.name);
    scope.is_entity_scope = true;
    scope.set_template_registry(registry);
    scope.set_unit_registry(units);
    for member in registered(own) {
        match member {
            Registered::Cell(cell) => scope.register(&cell.id.member, cell.cell_type.clone()),
            Registered::GuardedCell(group, cell) => scope.register_guarded(
                &cell.id.member,
                cell.cell_type.clone(),
                group.guard_value_cell.clone(),
            ),
            Registered::Sub(sub) => register_sub(&mut scope, sub, registry),
            Registered::Realization(name) => {
                scope.geometry_realization_names.insert(name.to_string());
            }
            Registered::Port(port) => {
                scope.port_names.insert(port.name.clone());
            }
            Registered::MatchGroup(group) => {
                let arms = group
                    .arms
                    .iter()
                    .filter_map(|arm| match &arm.arm_type {
                        Type::StructureRef(arm_def) => registry
                            .get(arm_def)
                            .map(|child| (arm_def.clone(), member_types(child))),
                        _ => None,
                    })
                    .collect();
                scope.register_match_arm_group(&group.name, group.clone());
                scope
                    .match_arm_group_arm_member_types
                    .insert(group.name.clone(), arms);
            }
        }
    }
    scope
}

/// Register the sub `sub` in `scope`: its element's name, whether it is a
/// collection or keyed, and, for an element `registry` holds, its members,
/// associated functions and traits.
fn register_sub<'u>(
    scope: &mut CompilationScope<'u>,
    sub: &SubComponentDecl,
    registry: &'u HashMap<String, &'u TopologyTemplate>,
) {
    let element = sub.element_structure_name().to_string();
    scope
        .sub_component_types
        .insert(sub.name.clone(), element.clone());
    if sub.is_collection {
        scope.collection_sub_names.insert(sub.name.clone());
    }
    if !sub.keyed_members.is_empty() {
        scope.keyed_sub_keys.insert(
            sub.name.clone(),
            sub.keyed_members.iter().map(|k| k.0.clone()).collect(),
        );
    }
    if let Some(child) = registry.get(&element) {
        scope
            .sub_member_types
            .insert(sub.name.clone(), member_types(child));
        scope
            .sub_assoc_fn_keys
            .insert(element.clone(), assoc_fn_keys(child));
        scope
            .sub_structure_traits
            .insert(element, child.trait_bounds.clone());
    }
}

/// A child template's member types, as the compiler records a sub's members.
fn member_types(child: &TopologyTemplate) -> BTreeMap<String, Type> {
    child
        .value_cells
        .iter()
        .filter(|c| !c.id.member.starts_with("__"))
        .map(|c| (c.id.member.clone(), c.cell_type.clone()))
        .collect()
}
