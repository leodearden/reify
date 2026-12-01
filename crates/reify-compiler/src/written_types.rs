//! A module's resolver of the type a `let` is written with, resolved as
//! `compile_entity` resolves a let annotation: over the module's resolution
//! context, with its enums the ambient fallback and its local enums
//! shadowing prelude structures. The existing compile does not call it; the
//! second output types the lets written in a sub's braces with it, which no
//! template carries.

use std::collections::HashSet;

use reify_ast::{ParsedModule, TypeExpr};
use reify_core::Type;
use reify_ir::EnumDef;

use crate::compile_builder::ctx::CompilationCtx;
use crate::compile_builder::enums_phase;
use crate::compile_builder::resolution_context::{ResolutionContext, resolution_context};
use crate::prelude_context::PreludeContext;
use crate::type_resolution::{
    EnumNameScope, LocalEnumShadowScope, TypeAliasRegistry, resolve_type_expr_with_aliases,
};

/// What one module's written types resolve against.
#[doc(hidden)]
pub struct WrittenTypes {
    aliases: TypeAliasRegistry,
    structures: HashSet<String>,
    traits: HashSet<String>,
    /// The enums the module's scope binds, the ambient fallback.
    enums: Vec<EnumDef>,
    /// The module's own enums that shadow a prelude structure of their name.
    local_enum_shadow: HashSet<String>,
}

impl WrittenTypes {
    /// The resolver of `parsed`, a module compiled against `prelude`.
    pub fn of_module(parsed: &ParsedModule, prelude: &PreludeContext) -> Self {
        let mut resolution = resolution_context(CompilationCtx::new(), parsed, prelude);
        enums_phase::resolve_enum_variant_payloads(
            &mut resolution.ctx,
            parsed,
            resolution.prelude_refs,
        );
        enums_phase::bind_resolution_enums(&mut resolution.ctx, resolution.prelude_refs);
        let structures = structure_names(&resolution);
        let local_enum_shadow = enums_phase::build_local_enum_shadow_set(&resolution.ctx);
        let ctx = resolution.ctx;
        Self {
            aliases: ctx.alias_registry,
            structures,
            traits: ctx.resolution_trait_names,
            enums: ctx.resolution_enums,
            local_enum_shadow,
        }
    }

    /// The type `written` names, in a definition whose type parameters are
    /// `type_params`; `None` when it does not resolve.
    pub fn resolve(&self, written: &TypeExpr, type_params: &HashSet<String>) -> Option<Type> {
        let _shadow = LocalEnumShadowScope::new(self.local_enum_shadow.clone());
        let _enums = EnumNameScope::new(&self.enums);
        resolve_type_expr_with_aliases(
            written,
            type_params,
            &self.aliases,
            &mut Vec::new(),
            &self.structures,
            &self.traits,
        )
    }
}

/// The structure names the entities of a module resolve their types
/// against: the module's own entities, then every prelude template.
pub(crate) fn structure_names(resolution: &ResolutionContext<'_>) -> HashSet<String> {
    resolution
        .ctx
        .local_entity_names()
        .into_iter()
        .chain(
            resolution
                .prelude_refs
                .iter()
                .flat_map(|m| m.templates.iter().map(|t| t.name.clone())),
        )
        .collect()
}
