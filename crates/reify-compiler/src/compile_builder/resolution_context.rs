//! The resolution context a module's compile resolves written names in: its
//! effective prelude, its declarations, its units and type aliases, and the
//! structure and trait names its types resolve against. The full compile and
//! `module_trait_contracts` both build it here, so the two resolve alike.

use reify_ast::ParsedModule;

use crate::compile_builder::ctx::CompilationCtx;
use crate::compile_builder::pre_pass::DeclRefs;
use crate::prelude_context::PreludeContext;
use crate::type_resolution::LocalEnumShadowScope;
use crate::types::CompiledModule;

/// A module's resolution context, with the module-local enum shadow installed
/// for as long as the caller keeps `local_enum_shadow_scope`.
pub(crate) struct ResolutionContext<'a> {
    pub(crate) ctx: CompilationCtx,
    pub(crate) decl_refs: DeclRefs<'a>,
    /// The prelude, or none under `#no_prelude`.
    pub(crate) prelude_refs: &'a [&'a CompiledModule],
    /// The module-local enum shadow; it is uninstalled when this drops.
    pub(crate) local_enum_shadow_scope: LocalEnumShadowScope,
}

/// The resolution context of `parsed`, compiled against `prelude`, built on
/// `compile_ctx`.
pub(crate) fn resolution_context<'a>(
    mut compile_ctx: CompilationCtx,
    parsed: &'a ParsedModule,
    prelude: &'a PreludeContext<'_>,
) -> ResolutionContext<'a> {
    // Respect #no_prelude: if the pragma is present, treat as empty prelude.
    let prelude_refs: &[&CompiledModule] =
        crate::compile_builder::pre_pass::effective_prelude(parsed, prelude.modules());

    let decl_refs = crate::compile_builder::pre_pass::collect_decl_refs(&mut compile_ctx, parsed);

    // #5429 / PRD docs/prds/v0_6/uniform-member-access.md §4 M5, D8: a MODULE-LOCAL
    // `enum N` shadows a PRELUDE `structure def N` in declared-type positions, so
    // `enum Fit` + `param fit : Fit` lowers to Type::Enum("Fit") rather than being
    // conflated with std.tolerancing's `structure def Fit` (stdlib/tolerancing.ri:268).
    // The set-construction rules (local-only, minus local structure names) live in ONE
    // place — see `enums_phase::build_local_enum_shadow_set`. Oracles:
    // tests/harness_langcore/enum_ctor_param_binding_tests.rs.
    //
    // WHOLE-MODULE RAII binding, deliberately not per-phase. Every phase below that
    // lowers a declared type name must agree on what `Fit` means: `phase_fn_signatures`
    // and `phase_traits` run BEFORE `phase_entities`, so scoping this to
    // `phase_entities` alone made a trait requirement / fn signature param keep
    // `Type::StructureRef("Fit")` while the conforming structure's param became
    // `Type::Enum("Fit")` — conformance and overload resolution then rejected the
    // pair, turning a previously-WARNING module into a hard ERROR (esc-5429-1).
    //
    // Installed immediately after `collect_decl_refs`, the earliest point at which
    // both set inputs are final, so the scope also covers `resolve_enum_variant_payloads`:
    // outside it a payload field typed by a shadowed name lowers to
    // `Type::StructureRef(N)` (#6394; PRD docs/prds/v0_6/enum-shadow-coherence.md §2 R4,
    // §3 D1). Interim policy: stdlib-namespace α #5493 folds this install into its
    // shared policy point (same PRD §3 D8, §5 C4).
    //
    // Bound to a NAME, never `let _ = …` (which would drop the guard immediately
    // and make the scope a silent no-op), and returned in the context: it drops
    // with the caller's binding of it, leaving the ambient set empty for every
    // other caller. This is
    // orthogonal to the `EnumNameScope` guards that `functions.rs`/`entity.rs`
    // install: that set is a LAST-RESORT fallback consulted only after the
    // structure-name arm fails, whereas this one OVERRIDES that arm's result — they
    // are separate thread-locals and compose without interfering.
    let local_enum_shadow_scope = crate::type_resolution::LocalEnumShadowScope::new(
        crate::compile_builder::enums_phase::build_local_enum_shadow_set(&compile_ctx),
    );

    crate::compile_builder::units_phase::phase_units(
        &mut compile_ctx,
        prelude_refs,
        &decl_refs.unit_refs,
    );
    // Mirror the resolution_enums gate (lib.rs:270-277): when prelude_refs is
    // empty (#no_prelude pragma or empty prelude), pass &[] so prelude aliases
    // are not seeded — consistent with how units, enums, traits, and functions
    // suppress prelude contribution when the pragma is active.
    let prelude_aliases = if prelude_refs.is_empty() {
        &[][..]
    } else {
        // Prelude-vs-prelude pub alias collisions, as `name_env` bound them when
        // the PreludeContext was built (`prelude_context` § "Cross-prelude
        // collision policy").
        compile_ctx
            .diagnostics
            .extend_from_slice(prelude.pub_alias_collision_warnings());
        prelude.pub_aliases()
    };
    crate::compile_builder::aliases_phase::phase_aliases(
        &mut compile_ctx,
        prelude_aliases,
        &decl_refs.alias_refs,
    );

    // Pre-compute the structure/trait name sets BEFORE resolving enum-variant
    // payloads and before cloning enum_defs into resolution_enums: a variant
    // field type may name a structure or trait (not just an alias), and
    // `resolve_enum_variant_payloads` reads `ctx.resolution_structure_names` /
    // `ctx.resolution_trait_names`. `build_resolution_names` has no dependency
    // on `resolution_enums`, so running it ahead of the enum clone is
    // order-safe (its consumers — phase_fn_signatures/phase_traits — run later).
    crate::compile_builder::names_phase::build_resolution_names(
        &mut compile_ctx,
        prelude_refs,
        &decl_refs.trait_refs,
        &decl_refs.fn_refs,
    );

    ResolutionContext {
        ctx: compile_ctx,
        decl_refs,
        prelude_refs,
        local_enum_shadow_scope,
    }
}
