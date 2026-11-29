//! What a definition uses, from which the default roots are chosen (rule D,
//! PRD D13 item 9): the definitions its member table names, those its
//! members' values are typed by, those its subs' type arguments name, and
//! those its units construct. A function's body and a purpose's body are not
//! walked, so a use written only there does not count.

use reify_core::{DefinitionName, Type};

use crate::definition_scope;
use crate::member_table::{DeclaredType, MemberTable};
use crate::module_context::{ModuleContext, ModuleSet};
use crate::unit::PendingUnit;

/// The definitions `definition` uses, each once, in the order first met: the
/// table's members in order, each member's own uses before its branches'; then
/// `type_arguments`, the definitions its subs' type arguments name, already
/// resolved; then the constructor calls of its units, in id order. A
/// definition's use of itself is recorded like any other.
///
/// A value type's structure name resolves as the definition's declaring
/// module binds a sub's target; one that names no definition there is no use.
/// A constructor call resolves as the scope its unit compiled in bound it, so
/// one that does not resolve is a defect of this crate and panics.
pub(crate) fn uses(
    definition: &DefinitionName,
    members: &MemberTable,
    type_arguments: &[DefinitionName],
    pending: &[PendingUnit],
    modules: &ModuleSet<'_, '_>,
) -> Vec<DefinitionName> {
    let declaring = declaring_module(modules, definition);
    let mut uses = Uses::default();
    uses.of_members(members, declaring);
    for name in type_arguments {
        uses.add(name.clone());
    }
    for unit in pending {
        uses.of_constructor_calls(unit, definition, modules);
    }
    uses.names
}

#[derive(Default)]
struct Uses {
    names: Vec<DefinitionName>,
}

impl Uses {
    fn add(&mut self, name: DefinitionName) {
        if !self.names.contains(&name) {
            self.names.push(name);
        }
    }

    /// The uses of each member of `members`, at any depth.
    fn of_members(&mut self, members: &MemberTable, declaring: &ModuleContext<'_>) {
        for member in members {
            match &member.declared_type {
                DeclaredType::Definition(name) => self.add(name.clone()),
                DeclaredType::Value(ty) => {
                    let mut written = Vec::new();
                    structures_named(ty, &mut written);
                    for name in written {
                        if let Some(target) = declaring.sub_target(name) {
                            self.add(target.name);
                        }
                    }
                }
                DeclaredType::None | DeclaredType::Written(_) => {}
            }
            for branch in &member.branches {
                self.of_members(branch, declaring);
            }
        }
    }

    /// The definitions the constructor calls of `unit`, a unit of
    /// `definition`, make instances of. The unit compiled in the scope of
    /// the definition its frame's instance is.
    fn of_constructor_calls(
        &mut self,
        unit: &PendingUnit,
        definition: &DefinitionName,
        modules: &ModuleSet<'_, '_>,
    ) {
        let instance = &unit.frame.instance;
        let module = declaring_module(modules, instance);
        let template = module
            .own_template(instance.name().as_str())
            .unwrap_or_else(|| {
                panic!(
                    "the definition `{}` has a template in its module",
                    instance.name().as_str()
                )
            });
        for request in &unit.compiled.instance_requests {
            let made = definition_scope::constructed(template, module, &request.definition)
                .unwrap_or_else(|| {
                    panic!(
                        "the constructor call of `{}` in a unit of `{}` names a definition \
                         its scope binds",
                        request.definition,
                        definition.name().as_str()
                    )
                });
            self.add(made);
        }
    }
}

/// The module of the program that declares `definition`.
fn declaring_module<'p, 'm>(
    modules: &ModuleSet<'p, 'm>,
    definition: &DefinitionName,
) -> &'p ModuleContext<'m> {
    modules.module(definition.module()).unwrap_or_else(|| {
        panic!(
            "the definition `{}` is declared in a module of the program",
            definition.name().as_str()
        )
    })
}

/// Each structure name written in `ty`: the type itself, or a type it holds
/// or is built from.
fn structures_named<'t>(ty: &'t Type, into: &mut Vec<&'t str>) {
    match ty {
        Type::StructureRef(name) => into.push(name),
        Type::Applied { name, args } => {
            into.push(name);
            for arg in args {
                structures_named(arg, into);
            }
        }
        Type::List(inner)
        | Type::Set(inner)
        | Type::Keyed(inner)
        | Type::Option(inner)
        | Type::Complex(inner)
        | Type::Range(inner) => structures_named(inner, into),
        Type::Map(key, value) => {
            structures_named(key, into);
            structures_named(value, into);
        }
        Type::Union(variants) => {
            for variant in variants {
                structures_named(variant, into);
            }
        }
        Type::Function {
            params,
            return_type,
        } => {
            for param in params {
                structures_named(param, into);
            }
            structures_named(return_type, into);
        }
        Type::Field { domain, codomain } => {
            structures_named(domain, into);
            structures_named(codomain, into);
        }
        Type::Point { quantity, .. }
        | Type::Vector { quantity, .. }
        | Type::Tensor { quantity, .. }
        | Type::Matrix { quantity, .. } => structures_named(quantity, into),
        Type::Projection { base, .. } => structures_named(base, into),
        Type::Bool
        | Type::Int
        | Type::String
        | Type::Scalar { .. }
        | Type::Enum(_)
        | Type::TypeParam(_)
        | Type::TraitObject(_)
        | Type::Geometry
        | Type::Feature
        | Type::Orientation(_)
        | Type::Frame(_)
        | Type::Transform(_)
        | Type::AffineMap(_)
        | Type::Plane
        | Type::Axis
        | Type::Direction
        | Type::BoundingBox
        | Type::ScalarParam(_)
        | Type::Selector(_)
        | Type::AnySelector
        | Type::Relation
        | Type::Error => {}
    }
}
