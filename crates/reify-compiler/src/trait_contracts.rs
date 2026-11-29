//! What the trait contracts in a module's scope give an entity's expressions:
//! the members each trait declares, for qualified access; the instance
//! associated fns an `obj.(Trait::fn)(…)` call can dispatch to; and the member
//! types of the traits a type parameter is bound by.

use std::collections::{HashMap, HashSet};

use reify_core::Type;

use crate::scope::{AssocFnDispatchCandidate, CompilationScope};
use crate::type_resolution::{TypeAliasRegistry, resolve_type_expr_with_aliases_kinded};
use crate::types::{
    CompiledAssocFn, CompiledAssocFnSig, CompiledTrait, DefaultKind, RequirementKind,
    TopologyTemplate,
};

/// The names a trait fn's written types resolve against: the module's type
/// aliases, and its structure and trait names.
pub(crate) struct ResolutionNames<'a> {
    pub(crate) aliases: &'a TypeAliasRegistry,
    pub(crate) structures: &'a HashSet<String>,
    pub(crate) traits: &'a HashSet<String>,
}

/// The trait contracts of one module's scope, as its entities' expressions
/// read them.
#[derive(Debug, Clone)]
pub struct TraitContracts {
    /// Each trait's member names, required or default-providing.
    members: HashMap<String, HashSet<String>>,
    /// Each trait's instance assoc fns, every overload of each method.
    assoc_fn_overloads: HashMap<String, HashMap<String, Vec<AssocFnDispatchCandidate>>>,
    /// The value-bearing member types of each trait [`Self::build`] was asked
    /// for.
    member_types: HashMap<String, HashMap<String, Type>>,
}

impl TraitContracts {
    /// The contracts of the traits `trait_registry` binds, a trait fn's
    /// written types resolved against `names`. Only a trait
    /// `member_types_of` accepts gets its member types, since only a
    /// type-parameter bound reads them.
    pub(crate) fn build(
        trait_registry: &HashMap<String, &CompiledTrait>,
        names: ResolutionNames<'_>,
        member_types_of: impl Fn(&str) -> bool,
    ) -> Self {
        let mut contracts = Self {
            members: HashMap::new(),
            assoc_fn_overloads: HashMap::new(),
            member_types: HashMap::new(),
        };
        for (trait_name, compiled_trait) in trait_registry {
            contracts
                .members
                .insert(trait_name.clone(), member_names(compiled_trait));
            let overloads = assoc_fn_overloads(compiled_trait, &names);
            if !overloads.is_empty() {
                contracts
                    .assoc_fn_overloads
                    .insert(trait_name.clone(), overloads);
            }
            if member_types_of(trait_name) {
                let member_types: HashMap<String, Type> = compiled_trait
                    .value_bearing_members()
                    .map(|(name, ty)| (name.to_owned(), ty.clone()))
                    .collect();
                contracts
                    .member_types
                    .insert(trait_name.clone(), member_types);
            }
        }
        contracts
    }

    /// Fill `scope` as [`Self::apply_calls`] and [`Self::apply_bounds`] do,
    /// moving the contracts into it rather than copying them, for a scope
    /// built with its own contracts.
    pub(crate) fn apply(
        mut self,
        scope: &mut CompilationScope<'_>,
        type_params: impl IntoIterator<Item = (String, Vec<String>)>,
    ) {
        fill_bounds(scope, type_params, |bound| self.member_types.remove(bound));
        scope.trait_members.extend(self.members);
        scope
            .trait_assoc_fn_overloads
            .extend(self.assoc_fn_overloads);
    }

    /// Fill `scope`'s trait member index, for qualified access, and its
    /// instance assoc-fn dispatch candidates.
    pub fn apply_calls(&self, scope: &mut CompilationScope<'_>) {
        for (trait_name, members) in &self.members {
            scope
                .trait_members
                .insert(trait_name.clone(), members.clone());
        }
        for (trait_name, overloads) in &self.assoc_fn_overloads {
            scope
                .trait_assoc_fn_overloads
                .insert(trait_name.clone(), overloads.clone());
        }
    }

    /// Fill `scope`'s type-parameter bounds from `type_params`, each a type
    /// parameter's name and the names of the traits bounding it, and the
    /// member types of each bound trait, for a member read through a type
    /// parameter.
    pub fn apply_bounds(
        &self,
        scope: &mut CompilationScope<'_>,
        type_params: impl IntoIterator<Item = (String, Vec<String>)>,
    ) {
        fill_bounds(scope, type_params, |bound| {
            self.member_types.get(bound).cloned()
        });
    }
}

/// Fill `scope`'s type-parameter bounds from `type_params`, and the member
/// types `member_types` gives each bound trait, asked once per bound written.
fn fill_bounds(
    scope: &mut CompilationScope<'_>,
    type_params: impl IntoIterator<Item = (String, Vec<String>)>,
    mut member_types: impl FnMut(&str) -> Option<HashMap<String, Type>>,
) {
    for (name, bounds) in type_params {
        for bound in &bounds {
            if let Some(types) = member_types(bound) {
                scope.trait_member_types.insert(bound.clone(), types);
            }
        }
        scope.type_param_bounds.insert(name, bounds);
    }
}

/// Collect the `(declaring_trait, fn_name)` keys of a conformer template's
/// instance associated functions — the exact set the post-entity registration
/// pass emits a per-conformer symbol for (task 3941 ζ).
///
/// Mirrors `member_type_map_from_template` / `realization_name_set_from_template`:
/// a category-specific projection of the child template, copied into the parent's
/// `CompilationScope` during the Sub pre-pass so the `TraitMethodCall` dispatch arm
/// can verify the receiver's conformer genuinely provides the called assoc fn
/// before lowering to its symbol (otherwise a non-conformance lowers to an
/// unregistered symbol → silent `Value::Undef`). Keyed by `CompiledAssocFn.trait_name`
/// (the declaring trait, resolved across refinement chains by the conformance
/// checker), so refinement-inherited calls validate correctly.
// G-allow: reify-eval-source's definition_scope::scope_over calls this, reached in production from the session layer (#10551); the corpus runner exercises it until then
pub fn assoc_fn_keys(template: &TopologyTemplate) -> HashSet<(String, String)> {
    template
        .assoc_fns
        .iter()
        .map(|af| (af.trait_name.clone(), af.fn_name.clone()))
        .collect()
}

/// The symbol a call of `assoc_fn`, an instance associated function of the
/// conformer `conformer`, lowers to: the one the post-entity registration
/// pass names its per-conformer function by.
// G-allow: reify-eval-source's unit_content::dispatched_by_meaning calls this, reached in production from the session layer (#10551); the corpus runner exercises it until then
pub fn assoc_fn_symbol(conformer: &str, assoc_fn: &CompiledAssocFn) -> String {
    crate::expr::instance_assoc_fn_symbol(conformer, &assoc_fn.trait_name, &assoc_fn.fn_name)
}

/// The names of `compiled_trait`'s members: each it requires, and each
/// default it provides.
fn member_names(compiled_trait: &CompiledTrait) -> HashSet<String> {
    let mut members: HashSet<String> = compiled_trait
        .required_members
        .iter()
        .map(|m| m.name.clone())
        .collect();
    for default in &compiled_trait.defaults {
        if let Some(n) = &default.name {
            members.insert(n.clone());
        }
    }
    members
}

/// `(method) → Vec<AssocFnDispatchCandidate>` for `compiled_trait`, so the
/// `obj.(Trait::fn)(…)` dispatch arm (expr.rs, ε #3943) can resolve the
/// correct overload by arg types and type the lowered call from the RESOLVED
/// candidate — registration-order independent (the per-conformer
/// CompiledFunction is injected into ctx.functions only by the post-entity
/// pass).
///
/// Required (bodyless) fns carry an already-resolved `CompiledAssocFnSig`
/// (non-self params + return_type), resolved with no type params in scope.
/// Default-providing fns carry a raw `FnDef` whose params and return type are
/// re-resolved here against a throwaway diagnostics sink (the trait fn was
/// already compiled in `phase_traits`; re-reporting errors would
/// double-diagnose); their candidate is generic iff that resolution's
/// type-param scope is non-empty.
///
/// Accumulates ALL overloads into per-method Vecs (replaces the old
/// name-keyed `assoc_fn_returns: HashMap<String, Type>` which was
/// last-write-wins). Required fns and defaults with the same name push
/// independently; the dispatch arm resolves by arity + param types.
fn assoc_fn_overloads(
    compiled_trait: &CompiledTrait,
    names: &ResolutionNames<'_>,
) -> HashMap<String, Vec<AssocFnDispatchCandidate>> {
    let mut assoc_fn_overloads: HashMap<String, Vec<AssocFnDispatchCandidate>> = HashMap::new();
    for req in &compiled_trait.required_members {
        if let RequirementKind::Fn(sig) = &req.kind
            && sig.has_self
        {
            assoc_fn_overloads
                .entry(sig.name.clone())
                .or_default()
                .push(AssocFnDispatchCandidate::new(sig.clone(), &HashSet::new()));
        }
    }
    for default in &compiled_trait.defaults {
        if let DefaultKind::Fn(fn_def) = &default.kind
            && fn_def.params.iter().any(|p| p.is_self)
        {
            // Thread BOTH the fn's own type-params AND the trait's own
            // type-params into the kinded resolution. A default fn whose
            // declared return type references a TRAIT-level type-parameter
            // (rather than a fn-level one) would otherwise resolve via
            // `unwrap_or(Type::Error)` to `Type::Error` — silently mistyping
            // the `obj.(Trait::fn)()` call site. Including the trait's params
            // keeps such a return type a resolvable `Type::TypeParam`, matching
            // how phase_traits resolved the fn's body. Required (bodyless) fns
            // avoid this by reusing the already-resolved `sig.return_type`
            // above; the default branch is the only one that re-resolves from
            // the raw FnDef, so the trait params must be re-supplied here
            // (reviewer amendment, correctness).
            let sig_type_params: HashSet<String> = fn_def
                .type_params
                .iter()
                .map(|tp| tp.name.clone())
                .chain(compiled_trait.type_params.iter().map(|tp| tp.name.clone()))
                .collect();
            let sig_dim_params: HashSet<String> = fn_def
                .type_params
                .iter()
                .filter(|tp| tp.bounds.iter().any(|b| b == "Dimension"))
                .map(|tp| tp.name.clone())
                .chain(
                    compiled_trait
                        .type_params
                        .iter()
                        .filter(|tp| tp.bounds.iter().any(|b| b.trait_ref.name == "Dimension"))
                        .map(|tp| tp.name.clone()),
                )
                .collect();
            let resolve = |written: &reify_ast::TypeExpr| {
                resolve_type_expr_with_aliases_kinded(
                    written,
                    &sig_type_params,
                    &sig_dim_params,
                    names.aliases,
                    &mut Vec::new(),
                    names.structures,
                    names.traits,
                )
                .unwrap_or(Type::Error)
            };
            let return_type = match &fn_def.return_type {
                Some(te) => resolve(te),
                None => Type::dimensionless_scalar(),
            };
            // Resolve non-self param types for overload matching.
            let params: Vec<Type> = fn_def
                .params
                .iter()
                .filter(|p| !p.is_self)
                .map(|p| resolve(&p.type_expr))
                .collect();
            assoc_fn_overloads
                .entry(fn_def.name.clone())
                .or_default()
                .push(AssocFnDispatchCandidate::new(
                    CompiledAssocFnSig {
                        name: fn_def.name.clone(),
                        has_self: true,
                        params,
                        return_type,
                    },
                    &sig_type_params,
                ));
        }
    }
    assoc_fn_overloads
}
