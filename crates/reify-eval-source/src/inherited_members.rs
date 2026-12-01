//! The members a definition inherits from the traits it conforms to, in the
//! order they come before its own: each listed trait in turn, a trait's
//! refinements before the trait, each trait once. A cell several traits
//! declare alike is inherited once (spec 8.8), at its first declaration's
//! place, from the declaration that supplies its value.

use reify_ast::{MemberDecl, TraitBoundRef};
use reify_compiler::{CompiledTrait, DefaultKind, RequirementKind};
use reify_core::{DefinitionName, Diagnostic, DiagnosticCode, DiagnosticLabel, SourceSpan, Type};

use crate::module_context::{ModuleContext, ModuleSet};

/// A member declared in a trait's body, with the trait.
pub(crate) struct InheritedMember<'p, 'm> {
    pub(crate) decl: &'m MemberDecl,
    pub(crate) from: DefinitionName,
    pub(crate) declared_by: &'m CompiledTrait,
    /// The module that declares the trait, where the member's written names
    /// bind.
    pub(crate) declared_in: &'p ModuleContext<'m>,
}

/// The members `definition`, declared in `module` with `bounds`, inherits.
/// A bound naming no trait is reported and skipped. An unguarded `param` or
/// `let` that different traits declare with one name and one type is one
/// member, at its first declaration's place, lowered from the first
/// declaration that supplies a value, else the first.
pub(crate) fn inherited_members<'p, 'm>(
    definition: &DefinitionName,
    bounds: &[TraitBoundRef],
    module: &'p ModuleContext<'m>,
    modules: &ModuleSet<'p, 'm>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<InheritedMember<'p, 'm>> {
    let mut walk = Walk {
        definition,
        modules,
        visited: Vec::new(),
        members: Vec::new(),
        diagnostics,
    };
    for bound in bounds {
        walk.visit(module, &bound.name, bound.span);
    }
    merged(walk.members)
}

/// `members` with each cell a different trait already declared alike folded
/// into that declaration: the one that supplies a value stands for both,
/// at the earlier one's place.
fn merged<'p, 'm>(members: Vec<InheritedMember<'p, 'm>>) -> Vec<InheritedMember<'p, 'm>> {
    let mut listed: Vec<InheritedMember<'p, 'm>> = Vec::with_capacity(members.len());
    for member in members {
        let alike = member.cell_signature().and_then(|signature| {
            listed.iter().position(|other| {
                other.from != member.from && other.cell_signature() == Some(signature)
            })
        });
        match alike {
            Some(place) => {
                if member.supplies_value() && !listed[place].supplies_value() {
                    listed[place] = member;
                }
            }
            None => listed.push(member),
        }
    }
    listed
}

/// What two traits' declarations must share to be one member: their form,
/// their name and the type each trait resolves.
#[derive(Clone, Copy, PartialEq)]
struct CellSignature<'m> {
    form: CellForm,
    name: &'m str,
    cell_type: &'m Type,
}

#[derive(Clone, Copy, PartialEq)]
enum CellForm {
    Param,
    Let,
}

impl<'m> InheritedMember<'_, 'm> {
    /// The signature of a `param` or `let` written with no guard of its own
    /// whose trait resolves its type; `None` for every other member, which
    /// no other trait's declaration merges with.
    fn cell_signature(&self) -> Option<CellSignature<'m>> {
        let (form, name, guard) = match self.decl {
            MemberDecl::Param(param) => (CellForm::Param, param.name.as_str(), &param.where_clause),
            MemberDecl::Let(binding) => {
                (CellForm::Let, binding.name.as_str(), &binding.where_clause)
            }
            MemberDecl::Constraint(_)
            | MemberDecl::ConstraintInst(_)
            | MemberDecl::Sub(_)
            | MemberDecl::Minimize(_)
            | MemberDecl::Maximize(_)
            | MemberDecl::GuardedGroup(_)
            | MemberDecl::AssociatedType(_)
            | MemberDecl::Fn(_)
            | MemberDecl::Port(_)
            | MemberDecl::Connect(_)
            | MemberDecl::Chain(_)
            | MemberDecl::MetaBlock(_)
            | MemberDecl::ForallConnect(_)
            | MemberDecl::ForallConstraint(_)
            | MemberDecl::MatchArmDeclGroup(_)
            | MemberDecl::Relate(_)
            | MemberDecl::Sketch(_)
            | MemberDecl::PurposeApplication(_) => return None,
        };
        if guard.is_some() {
            return None;
        }
        let cell_type = trait_cell_type(self.declared_by, name).filter(|ty| **ty != Type::Error)?;
        Some(CellSignature {
            form,
            name,
            cell_type,
        })
    }

    /// Whether the member gives its cell a value: a `param` with a default,
    /// or a `let`.
    fn supplies_value(&self) -> bool {
        match self.decl {
            MemberDecl::Param(param) => param.default.is_some(),
            MemberDecl::Let(_) => true,
            _ => false,
        }
    }
}

struct Walk<'w, 'p, 'm> {
    definition: &'w DefinitionName,
    modules: &'w ModuleSet<'p, 'm>,
    visited: Vec<DefinitionName>,
    members: Vec<InheritedMember<'p, 'm>>,
    diagnostics: &'w mut Vec<Diagnostic>,
}

impl<'p, 'm> Walk<'_, 'p, 'm> {
    /// Collect the members of the trait `written` names in `module`.
    fn visit(&mut self, module: &'p ModuleContext<'m>, written: &str, span: SourceSpan) {
        let Some(found) = self.modules.trait_named(module, written) else {
            self.diagnostics.push(
                Diagnostic::error(format!(
                    "in `{}`: `{written}` is not a trait",
                    self.definition.name().as_str()
                ))
                .with_code(DiagnosticCode::UnresolvedTrait)
                .with_label(DiagnosticLabel::new(span, "this trait")),
            );
            return;
        };
        if self.visited.contains(&found.name) {
            return;
        }
        self.visited.push(found.name.clone());
        for refined in &found.decl.refinements {
            self.visit(found.module, &refined.name, refined.span);
        }
        self.members
            .extend(found.decl.members.iter().map(|decl| InheritedMember {
                decl,
                from: found.name.clone(),
                declared_by: found.compiled,
                declared_in: found.module,
            }));
    }
}

/// The type the trait `declared` gives its `param` or typed `let` `name`,
/// whether it requires the member or provides a default.
pub(crate) fn trait_cell_type<'t>(declared: &'t CompiledTrait, name: &str) -> Option<&'t Type> {
    let required = declared
        .required_members
        .iter()
        .filter(|requirement| requirement.name == name)
        .find_map(|requirement| match &requirement.kind {
            RequirementKind::Param(ty) | RequirementKind::Let(ty) => Some(ty),
            RequirementKind::Sub(_) | RequirementKind::Fn(_) | RequirementKind::AssocType(_) => {
                None
            }
        });
    required.or_else(|| {
        declared
            .defaults
            .iter()
            .filter(|default| default.name.as_deref() == Some(name))
            .find_map(|default| match &default.kind {
                DefaultKind::Param { cell_type, .. } => Some(cell_type),
                DefaultKind::Let { cell_type, .. } => cell_type.as_ref(),
                DefaultKind::Constraint(_) | DefaultKind::Fn(_) | DefaultKind::AssocType(_) => None,
            })
    })
}
