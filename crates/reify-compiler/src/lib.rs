// See `reify-types::value::SampledField` for the rationale behind this allow:
// `Value::SampledField` carries an `AtomicBool` (excluded from
// `PartialEq`/`Ord`/`Hash`/`content_hash`) that nonetheless triggers
// `mutable_key_type` on every `BTreeMap<Value, _>` site.
#![allow(clippy::mutable_key_type)]

mod ambient_defaults;
mod annotations;
mod arg_check;
pub mod auto_type_param;
pub mod cfg;
mod coerce;
mod compile_builder;
mod conformance;
mod connect;
mod constants;
mod ctor_members;
/// Forward sub-component adjacency shared by `scc.rs` and `scope_containment.rs`.
///
/// Kept `pub(crate)` (not a public module) to avoid widening the compiler's
/// public API surface.  The single intended external consumer — `reify-eval`'s
/// `scope_containment` module — accesses the helper through the re-export below.
pub(crate) mod containment_graph;
/// Re-export the shared forward-adjacency helper at the crate root so `reify-eval`
/// can call it without knowing the private module layout.
pub use containment_graph::sub_component_forward_adjacency;
mod builtin_registry;
mod builtin_signatures;
mod call_table;
mod datum_projection;
mod diagnostics;
mod direction_operators;
mod entity;
mod expr;
mod flexure_signatures;
mod fn_return_check;
mod forall_elaborate;
mod functions;
mod geometry;
mod geometry_boolean;
mod geometry_curve;
mod geometry_list;
mod geometry_modify;
pub mod geometry_traits;
pub mod geometry_traits_inference;
mod geometry_transform;
mod guards;
mod hoist_nested_selectors;
mod ice;
pub mod import_headers;
mod joint_self_check;
mod joint_signatures;
mod list_helpers;
mod math_signatures;
mod member_cell_decls;
mod member_path;
// `pub` so reify-lsp can reach `is_relation_typed_fn` / `relation_contract_for_call`
// to surface the relation ΔDOF contract on hover (geometric-relations γ, task 4383).
pub mod module_dag;
mod module_pragmas;
pub mod name_env;
mod orientation_signatures;
mod port_path;
pub mod prelude_context;
pub mod program;
pub mod program_scope;
mod re_exports;
pub(crate) mod recursion_guard;
mod rejected_param_defaults;
pub mod relation_signatures;
mod scc;
mod scope;
pub mod si_units;
mod source_unit;
mod source_unit_paths;
mod source_unit_tables;
pub mod stdlib_loader;
pub(crate) mod stdlib_topo;
mod termination;
mod trait_requirements;
mod traits;
mod trajectory_signatures;
mod type_acceptance;
mod type_compat;
mod type_resolution;
mod types;
mod units;
mod unresolved_function;
mod variant_construct;

pub use annotations::materialize::{
    MaterializationAnnotationArg, MaterializationArgType, compile_materialization_annotation_args,
};
pub use compile_builder::pre_pass::check_module_path_decl;
pub use compile_builder::units_phase::seed_prelude_units;
pub use entity::satisfies_trait_bound;
#[doc(hidden)]
pub use expr::compile_expr;
pub use port_path::{ElementIndex, PortPath, PortRoot};
pub use prelude_context::PreludeContext;
#[doc(hidden)]
pub use scope::{ArmMemberMap, AssocFnDispatchCandidate, CompilationScope, SubClusterEntry};
#[doc(hidden)]
pub use source_unit::{SourceUnitNames, SourceUnitSpec, compile_source_unit};
#[doc(hidden)]
pub use source_unit_tables::{
    CompiledSourceUnit, InstanceRequest, LOCAL_REFERENCE_ENTITY, LocalReference, ReferenceRead,
    ReferenceRoot, RequestArgument, SourceStep, StructuralQuery,
};
pub use type_compat::{implicitly_converts_to, type_compatible};
pub use types::*;

// Re-export submodule items for internal cross-module access via `use super::*;`
pub(crate) use annotations::*;
pub(crate) use arg_check::*;
pub(crate) use conformance::*;
pub(crate) use connect::*;
pub(crate) use entity::*;
pub(crate) use expr::*;
pub(crate) use flexure_signatures::*;
#[allow(unused_imports)]
pub(crate) use forall_elaborate::*;
#[allow(unused_imports)]
pub(crate) use functions::*;
pub(crate) use geometry::*;
pub(crate) use geometry_boolean::*;
pub(crate) use geometry_curve::*;
pub(crate) use geometry_list::*;
pub(crate) use geometry_modify::*;
pub(crate) use geometry_transform::*;
pub(crate) use guards::*;
pub(crate) use ice::*;
pub(crate) use joint_signatures::*;
pub(crate) use list_helpers::*;
pub(crate) use math_signatures::*;
pub(crate) use orientation_signatures::*;
#[allow(unused_imports)]
pub(crate) use termination::*;
pub(crate) use trait_requirements::*;
#[allow(unused_imports)]
pub(crate) use traits::*;
#[allow(unused_imports)]
pub(crate) use type_compat::*;
pub(crate) use type_resolution::*;
pub(crate) use units::*;
// The cross-crate re-exports below (8 name families + 2 result-type fns,
// widened from `pub(crate)`) exist so `reify-eval`'s
// `registry_drift_tests` module can compare the compiler-side builtin-name
// registries against the eval-side dispatch oracles directly, instead of
// hand-duplicating name lists (task 5055 γ; see
// `reify-eval/src/invariants.rs`'s `DYNAMICS_QUERY_NAMES`/
// `KINEMATIC_QUERY_NAMES` local literals for the drift this closes).
pub use units::{
    DYNAMICS_CONSTRUCTOR_NAMES, DYNAMICS_QUERY_NAMES, FEA_ENVELOPE_NAMES, FIELD_OP_NAMES,
    GEOMETRY_FUNCTION_NAMES, GEOMETRY_KINEMATIC_QUERY_NAMES, GEOMETRY_QUERY_HELPER_NAMES,
    GEOMETRY_QUERY_NAMES, GEOMETRY_TOPOLOGY_SELECTOR_NAMES, UnitEntry, UnitRegistry,
    UnitResolveError, WHOLE_HANDLE_GEOMETRY_QUERY_NAMES, geometry_query_result_type,
    resolve_unit_expr, topology_selector_result_type,
};
/// Closed-world builtin-name membership oracle (task #5371).
///
/// `pub` so reify-lsp can gate an "unknown function" hint on the same oracle
/// the compiler's `UnresolvedFunction` warning uses, instead of re-deriving
/// the union of every builtin-name family.
pub use unresolved_function::is_known_builtin;

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use reify_core::{
    ConstraintNodeId, ContentHash, Diagnostic, DiagnosticCode, DiagnosticLabel, DimensionVector,
    FIELD_ENTITY_PREFIX, RealizationNodeId, Severity, SourceSpan, Type, ValueCellId,
};
use reify_ir::{
    BinOp, CompiledExpr, CompiledExprKind, ConstraintChecker, DeterminacyPredicateKind,
    ObjectiveCombination, ObjectiveSense, ObjectiveSet, ObjectiveTerm, ResolvedFunction,
    SelectorKind, TAG_CONDITIONAL, TAG_FUNCTION_CALL, TAG_MATCH, TAG_USER_FUNCTION_CALL, UnOp,
    Value,
};

/// Expose `validate_annotations` to integration tests without plumbing a full
/// compilation context.
///
/// # Stability
///
/// This function is intentionally named with `__` prefix to signal that it is
/// an internal test shim and **not part of the public API**. It may be removed
/// or changed at any time. Gated behind `feature = "test-support"` (or
/// `cfg(test)` for in-crate tests); not part of the released public API.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
// G-allow: task #3530 (done) parity shim — test-support-gated (feature = "test-support"), consumed by the validate_annotations parity test (tests/annotation_schema_registry_parity.rs); schema-delegation migration landed (validate_annotations now delegates to schema::validate_via_schema), shim retained for its live test consumer
pub fn __validate_annotations_for_parity_test(
    annotations: &[reify_ir::Annotation],
    context: &str,
) -> Vec<reify_core::Diagnostic> {
    let mut diagnostics = Vec::new();
    annotations::validate_annotations(annotations, context, &mut diagnostics);
    diagnostics
}

/// Expose `infer_mul_div_result` to the static-vs-runtime Mul/Div parity
/// integration test without widening the compiler's public API.
///
/// `None` means no static result type, which a runtime `Undef` mirrors for
/// both refusals: unsupported operand kinds, and a combined dimension whose
/// exponent overflows `Rational`.
///
/// # Stability
///
/// This function is intentionally named with `__` prefix to signal that it is
/// an internal test shim and **not part of the public API**. It may be removed
/// or changed at any time. Gated behind `feature = "test-support"` (or
/// `cfg(test)` for in-crate tests); not part of the released public API.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
// G-allow: task #5063 (done) — test-support-gated parity shim, consumed by
// tests/mul_div_static_runtime_parity.rs (static-vs-runtime Mul/Div parity,
// INV-COMP-3 enforcement).
pub fn __infer_mul_div_result_for_parity_test(
    op: reify_ir::BinOp,
    left: &reify_core::Type,
    right: &reify_core::Type,
) -> Option<reify_core::Type> {
    type_compat::infer_mul_div_result(op, left, right).ok()
}

/// Test-visible mirror of the `pub(crate)` `OverloadResolution` discriminants.
///
/// Carries a positional INDEX into the caller's `functions` slice rather than
/// a `&CompiledFunction`, so the `pub(crate)` `OverloadResolution` type is not
/// re-exported and no lifetime plumbing crosses the crate boundary. The index
/// also gives the parity test its SELECTION-IDENTITY axis for free: eval-side
/// `find_matching_compiled_function` returns a `&CompiledFunction`, which maps
/// back to the same coordinate system by pointer-identity position lookup.
///
/// # Stability
///
/// This type is intentionally named for a single test consumer and is **not
/// part of the public API**. It may be removed or changed at any time. Gated
/// behind `feature = "test-support"` (or `cfg(test)` for in-crate tests).
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
// G-allow: test-support-gated parity shim (feature = "test-support"), consumed by
// tests/harness_langcore/overload_resolution_compile_eval_parity.rs
// (compile-vs-eval overload-resolution parity).
pub enum ParityOverloadVerdict {
    /// Exactly one candidate matched; `index` is its position in `functions`.
    Resolved { index: usize },
    /// No function with this name exists at all.
    NoUserFunctions,
    /// Same-name candidates exist but none matched the given arg types.
    NoMatch,
    /// Multiple candidates matched; `count` is how many.
    Ambiguous { count: usize },
}

/// Expose `resolve_function_overload` to the compile-vs-eval
/// overload-resolution parity integration test without widening the
/// compiler's public API.
///
/// Both `resolve_function_overload` and its `OverloadResolution` return type
/// are `pub(crate)`, so an integration test (a separate external crate)
/// cannot reach them. This shim calls the resolver and projects its verdict
/// onto the index-carrying [`ParityOverloadVerdict`].
///
/// # Stability
///
/// This function is intentionally named with `__` prefix to signal that it is
/// an internal test shim and **not part of the public API**. It may be removed
/// or changed at any time. Gated behind `feature = "test-support"` (or
/// `cfg(test)` for in-crate tests); not part of the released public API.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
// G-allow: test-support-gated parity shim (feature = "test-support"), consumed by
// tests/harness_langcore/overload_resolution_compile_eval_parity.rs
// (compile-vs-eval overload-resolution parity).
pub fn __resolve_function_overload_for_parity_test(
    name: &str,
    arg_types: &[reify_core::Type],
    functions: &[reify_ir::CompiledFunction],
) -> ParityOverloadVerdict {
    match type_compat::resolve_function_overload(name, arg_types, functions) {
        type_compat::OverloadResolution::Resolved(f) => ParityOverloadVerdict::Resolved {
            index: functions
                .iter()
                .position(|c| std::ptr::eq(c, f))
                .expect("resolved candidate must be an element of `functions`"),
        },
        type_compat::OverloadResolution::NoUserFunctions => ParityOverloadVerdict::NoUserFunctions,
        type_compat::OverloadResolution::NoMatch(_) => ParityOverloadVerdict::NoMatch,
        type_compat::OverloadResolution::Ambiguous(v) => {
            ParityOverloadVerdict::Ambiguous { count: v.len() }
        }
    }
}

/// Expose the compiler's single builtin-signature-registry entry point to the
/// registry seam test without widening the compiler's public API.
///
/// # Stability
///
/// This function is intentionally named with `__` prefix to signal that it is
/// an internal test shim and **not part of the public API**. It may be removed
/// or changed at any time. Gated behind `feature = "test-support"` (or
/// `cfg(test)` for in-crate tests); not part of the released public API.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
// G-allow: task #6001 (registry α, done) — test-support-gated registry-seam shim,
// consumed by tests/harness_builtin_registry/registry_seed_result_types.rs (the §7.3(2) family-arm swap's
// type-preservation pin).
pub fn __registry_result_type_for_test(
    name: &str,
    args: &[reify_core::Type],
) -> Option<reify_core::Type> {
    builtin_registry::registry_result_type(name, args)
}

/// Test shim over `builtin_registry::registry_owns` — the seam's cheap
/// name-only precheck, which `expr.rs`'s ladder arm uses to guard the
/// `Vec<Type>` argument projection.
///
/// Exists SEPARATELY from [`__registry_result_type_for_test`] because the
/// guard's safety is the implication `!registry_owns(n)` ⇒
/// `registry_result_type(n, _) == None`, and a test can only observe that
/// implication if it can call both halves. Same `__`-prefix stability caveat.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
// G-allow: task #6001 (registry α, done) — test-support-gated registry-seam shim,
// consumed by tests/harness_builtin_registry/registry_seed_result_types.rs (the ladder
// arm's cheap-miss guard pin).
pub fn __registry_owns_for_test(name: &str) -> bool {
    builtin_registry::registry_owns(name)
}

/// Compile a parsed module into a compiled module.
///
/// Performs name resolution, type checking, and expression compilation.
/// Equivalent to `compile_with_prelude(parsed, &[])`.
///
/// # Warning
///
/// This function compiles with **no prelude** — it will **not** resolve any
/// standard library definitions. In particular, the nine previously
/// hard-coded units (`mm`, `cm`, `m`, `in`, `deg`, `rad`, `kg`, `g`, `s`),
/// standard traits (`MaterialSpec`, `Physical`, etc.), and all stdlib enum
/// types are absent from the compilation environment. Source code that
/// references any of those names will produce unresolved-name diagnostics.
///
/// This entry point is intended only for **prelude-module bootstrapping**:
/// compiling a module whose output will itself be used as a prelude, at a
/// point where no compiled prelude exists yet.
///
/// For all other use cases prefer:
///
/// * [`program::compile_program`], [`program::compile_single_file`] or
///   [`program::compile_detached_entry`] — user code, compiled under strict
///   visibility (NS-V1): each module sees the language builtins plus the pub
///   surfaces of its declared imports, with NS-V2 fix-its for unimported std
///   names
/// * [`compile_with_stdlib`] — the ambient whole-stdlib compile, for tests and
///   bulk smoke runs only
/// * [`compile_with_prelude`] — caller-supplied prelude modules
pub fn compile(parsed: &reify_ast::ParsedModule) -> CompiledModule {
    compile_with_prelude(parsed, &[])
}

/// Compile a parsed module ambiently, against the whole standard library.
///
/// Every stdlib module is in scope with no import declared, so this skips
/// strict visibility (NS-V1) and the NS-V2 fix-its, and a user declaration
/// shadowing a stdlib name stays a Warning rather than the D-2 Error. It is
/// kept for tests, the examples bulk smoke run and assistive surfaces. User
/// code compiles strictly through [`program::compile_program`],
/// [`program::compile_single_file`] or [`program::compile_detached_entry`].
///
/// Delegates to [`compile_with_stdlib_checked`] with the default
/// [`compile_builder::auto_type_param_phase::CompileTimeIndeterminateChecker`]
/// stub, which returns `Satisfaction::Indeterminate` for every constraint.
/// Use [`compile_with_stdlib_checked`] to inject a real `ConstraintChecker`.
pub fn compile_with_stdlib(parsed: &reify_ast::ParsedModule) -> CompiledModule {
    compile_with_stdlib_checked(
        parsed,
        &compile_builder::auto_type_param_phase::CompileTimeIndeterminateChecker,
    )
}

/// Like [`compile_with_stdlib`] but allows injecting a custom
/// [`ConstraintChecker`] for compile-time `auto:` candidate feasibility
/// filtering. The same ambient regime applies: no strict visibility, and
/// stdlib shadowing stays a Warning, so it is not an entry point for user
/// code.
///
/// The standard library prelude is loaded once (via
/// [`stdlib_loader::load_stdlib_context`]) and reused across calls.
pub fn compile_with_stdlib_checked(
    parsed: &reify_ast::ParsedModule,
    checker: &dyn ConstraintChecker,
) -> CompiledModule {
    compile_with_prelude_context_checked(parsed, stdlib_loader::load_stdlib_context(), checker)
}

/// Parse a source string with the stdlib's prelude enum names pre-seeded
/// into the parser's `EnumAccess` disambiguation set.
///
/// Companion to [`compile_with_stdlib`]: when the produced `ParsedModule`
/// will be fed to `compile_with_stdlib`, prefer this entry over the bare
/// [`reify_syntax::parse`] so that `Type.Variant` references to stdlib
/// enums (e.g. `CorrosionClass.C5`) lower to `ExprKind::EnumAccess` rather
/// than `ExprKind::MemberAccess`.
///
/// Reads the cached `&'static PreludeContext` from
/// [`stdlib_loader::load_stdlib_context`] (no fresh stdlib compile),
/// memoizes its flattened enum-name list in a process-global `OnceLock`,
/// and delegates to [`reify_syntax::parse_with_prelude_enums`].  This keeps
/// hot edit-loop callers (LSP recompiles per keystroke, GUI engine
/// reloads) from re-collecting the same `&'static str`s on every parse.
/// The parser accepts `&[&'static str]` and stores borrows rather than
/// allocating owned `String`s, so the memoised slice flows through with
/// zero per-call heap allocation.
pub fn parse_with_stdlib(
    source: &str,
    module_path: reify_core::ModulePath,
) -> reify_ast::ParsedModule {
    static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    let names: &Vec<&'static str> =
        NAMES.get_or_init(|| stdlib_loader::load_stdlib_context().enum_names().collect());
    reify_syntax::parse_with_prelude_enums(source, module_path, names)
}

/// Compile a parsed module with prelude definitions available for resolution.
///
/// Prelude modules provide trait definitions, enum definitions, and functions
/// that are visible to the user module during compilation. The output
/// `CompiledModule` contains only the user's own definitions — prelude
/// definitions are used as context but not duplicated in the output.
///
/// This is a thin wrapper around [`compile_with_prelude_checked`] that passes
/// the default [`compile_builder::auto_type_param_phase::CompileTimeIndeterminateChecker`]
/// stub. External callers that need to inject a real checker use
/// [`compile_with_prelude_checked`].
///
/// `prelude` counts as the module's declared imports, whatever it holds, the
/// whole [`stdlib_loader::load_stdlib`] included: a user module shadowing one
/// of its std modules' names gets the D-2 Error
/// ([`DiagnosticCode::StdlibNameShadowed`]). The ambient whole-stdlib compile,
/// where that is a Warning, is [`compile_with_stdlib`].
///
/// **Performance note:** this wrapper allocates a `Vec<&CompiledModule>` on
/// every call. For the typical call site with a small prelude this is
/// negligible, but crate-internal callers in a hot loop should use
/// `compile_with_prelude_refs` directly to avoid repeated allocation.
pub fn compile_with_prelude(
    parsed: &reify_ast::ParsedModule,
    prelude: &[CompiledModule],
) -> CompiledModule {
    compile_with_prelude_checked(
        parsed,
        prelude,
        &compile_builder::auto_type_param_phase::CompileTimeIndeterminateChecker,
    )
}

/// Like [`compile_with_prelude`] but allows injecting a custom
/// [`ConstraintChecker`] for compile-time `auto:` candidate feasibility
/// filtering.
pub fn compile_with_prelude_checked(
    parsed: &reify_ast::ParsedModule,
    prelude: &[CompiledModule],
    checker: &dyn ConstraintChecker,
) -> CompiledModule {
    let refs: Vec<&CompiledModule> = prelude.iter().collect();
    compile_with_prelude_refs_checked(parsed, &refs, checker)
}

/// Merge user functions with an already-ordered FLAT list of prelude functions:
/// all user functions first, then each prelude function whose key — a
/// [`name_env::FunctionSignature`], name plus param types — no user function and no
/// earlier prelude function claims. First-match-wins dispatch over the result
/// therefore reaches the same function the key binds.
///
/// No production path calls this. A flat list carries no module origins, so it
/// cannot apply NS-P1 tiering. The compiler builds its function table from the
/// prelude MODULES through [`name_env`], in
/// `compile_builder::functions_phase::build_resolution_functions`. Its one
/// remaining caller is a reify-expr test
/// (`find_matching_compiled_function_tests.rs`).
pub fn merge_prelude_functions(
    user: &[CompiledFunction],
    prelude: &[CompiledFunction],
) -> Vec<CompiledFunction> {
    let mut claimed: HashSet<name_env::FunctionSignature> =
        user.iter().map(name_env::Definition::key).collect();
    user.iter()
        .chain(
            prelude
                .iter()
                .filter(|f| claimed.insert(name_env::Definition::key(*f))),
        )
        .cloned()
        .collect()
}

/// Merge is_pub prelude purposes into the user module's compiled_purposes.
///
/// Appends each prelude pub purpose that wins its name under NS-P1
/// ([`name_env`]); a user-defined purpose shadows any prelude purpose of the
/// same name.
///
/// This propagates standard purposes (e.g. `simulation_ready`, `design_review`
/// from `std.determinacy.purposes`) into every user module compiled against the
/// stdlib, without requiring an explicit import — matching the global-prelude
/// model used for functions, units, and type aliases.
///
/// Only `is_pub` purposes are merged; private prelude purposes remain scoped to
/// their declaring module.
///
/// A stdlib module inherits pub purposes only from the modules it imports, so
/// of the stdlib modules only importers of `std.determinacy.purposes` (the only
/// stdlib module with pub purposes) gain the standard purposes. The
/// `std.prelude` facade imports it to re-export it; its merged copies carry
/// the prelude sentinel and are never exported (`name_env::own_purposes`).
/// (task-4016 ζ, task #5502)
///
/// **Hash contract:** the merged purposes are included in `compute_module_hash`,
/// so a user module's `content_hash` incorporates the full set of available
/// standard purposes. This is intentional: any downstream cache keyed on
/// `content_hash` should invalidate when `std.determinacy.purposes` changes,
/// since the available purpose-checks are part of the module's semantic contract.
/// (If `content_hash` were intended to be source-identity-only, purposes should be
/// merged *after* hashing — but that is not the current design.)
// G-allow: same-file caller only; audit counts cross-file refs
pub fn merge_prelude_purposes(
    user_purposes: Vec<CompiledPurpose>,
    prelude_refs: &[&CompiledModule],
) -> Vec<CompiledPurpose> {
    let prelude_winners: Vec<CompiledPurpose> =
        name_env::bind(&user_purposes, prelude_refs.iter().copied())
            .winning_candidates()
            .iter()
            .filter(|candidate| candidate.origin != name_env::Origin::Local)
            .map(|candidate| {
                // Mark merged purposes with the prelude sentinel so downstream
                // consumers (e.g. doc-model builders) can distinguish them from
                // user-declared purposes in the same compiled_purposes list.
                let mut merged = candidate.definition.clone();
                merged.declaration_span = SourceSpan::prelude();
                merged
            })
            .collect();
    let mut result = user_purposes;
    result.extend(prelude_winners);
    result
}

/// Compile a parsed module using a pre-built [`PreludeContext`].
///
/// Like [`compile_with_prelude`] but skips re-flattening prelude enum
/// definitions on every call: the flattening is done once at
/// [`PreludeContext`] construction time, so callers that compile many
/// user modules against the same prelude (e.g. `compile_with_stdlib`) pay
/// the allocation cost only once.
///
/// Delegates to [`compile_with_prelude_context_checked`] with the default
/// [`compile_builder::auto_type_param_phase::CompileTimeIndeterminateChecker`]
/// stub. External callers that need to inject a real checker use
/// [`compile_with_prelude_context_checked`] directly.
///
/// This is also the single phase-orchestration body shared with
/// [`compile_with_prelude_refs`] (which builds an ad-hoc [`PreludeContext`]
/// and delegates here). Keeping a single orchestrator guarantees the two
/// paths stay in sync across future phase additions.
///
/// For the stdlib hot-path, prefer [`compile_with_stdlib`] which already
/// delegates to a `&'static PreludeContext` after the refactor in step-9.
///
/// # Parity
///
/// Produces output identical to `compile_with_prelude(parsed, prelude)` for
/// any prelude whose [`PreludeContext::from_slice`] was built from that
/// same `prelude` slice.
pub fn compile_with_prelude_context(
    parsed: &reify_ast::ParsedModule,
    ctx: &PreludeContext,
) -> CompiledModule {
    compile_with_prelude_context_checked(
        parsed,
        ctx,
        &compile_builder::auto_type_param_phase::CompileTimeIndeterminateChecker,
    )
}

/// Like [`compile_with_prelude_context`] but allows injecting a custom
/// [`ConstraintChecker`] for compile-time `auto:` candidate feasibility
/// filtering.
///
/// Delegates to [`compile_with_prelude_context_checked_with_config`] with the
/// default [`reify_config::AutoTypeParamsConfig`] (max_depth=6,
/// max_cross_product_size=16). All current callers keep the same behaviour.
pub fn compile_with_prelude_context_checked(
    parsed: &reify_ast::ParsedModule,
    ctx: &PreludeContext,
    checker: &dyn ConstraintChecker,
) -> CompiledModule {
    compile_with_prelude_context_checked_with_config(
        parsed,
        ctx,
        checker,
        &reify_config::AutoTypeParamsConfig::default(),
    )
}

/// Like [`compile_with_prelude_context_checked`] but also accepts an
/// [`reify_config::AutoTypeParamsConfig`] that overrides the `auto:` type-param
/// resolver's `max_depth` and `max_cross_product_size` caps.
///
/// This is the real phase-orchestration body. Every other compiler entry
/// point ultimately delegates here (via the wrapper chain). The `checker`
/// is threaded into [`compile_builder::auto_type_param_phase::phase_auto_type_param_resolution`]
/// and nowhere else — all other phases are unaffected.
///
/// Callers that need project-config–driven resolver limits use this directly
/// (e.g. `compile_with_stdlib_with_config`). Callers that just need a custom
/// checker with default limits use [`compile_with_prelude_context_checked`].
pub fn compile_with_prelude_context_checked_with_config(
    parsed: &reify_ast::ParsedModule,
    ctx: &PreludeContext,
    checker: &dyn ConstraintChecker,
    auto_cfg: &reify_config::AutoTypeParamsConfig,
) -> CompiledModule {
    let mut compile_ctx = compile_builder::ctx::CompilationCtx::new();
    compile_ctx.auto_type_params = auto_cfg.clone();

    compile_builder::pre_pass::forward_parse_errors(&mut compile_ctx, parsed);
    compile_builder::pre_pass::validate_module_pragmas(&mut compile_ctx, parsed);
    compile_builder::dot_chain_lint::lint_module(parsed, &mut compile_ctx.diagnostics);
    compile_builder::shadow_lint::lint_module(parsed, &mut compile_ctx.diagnostics);
    compile_builder::reserved_name_lint::lint_module(parsed, &mut compile_ctx.diagnostics);
    compile_builder::priv_redundant_lint::lint_module(parsed, &mut compile_ctx.diagnostics);
    compile_builder::specialization_scope_check::validate_module(
        parsed,
        &mut compile_ctx.diagnostics,
    );
    compile_builder::sketch_unsupported::validate_module(parsed, &mut compile_ctx.diagnostics);
    compile_builder::purpose_application::validate_module(parsed, &mut compile_ctx.diagnostics);

    // Respect #no_prelude: if the pragma is present, treat as empty prelude.
    let prelude_refs: &[&CompiledModule] =
        compile_builder::pre_pass::effective_prelude(parsed, ctx.modules());

    let decl_refs = compile_builder::pre_pass::collect_decl_refs(&mut compile_ctx, parsed);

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
    // Bound to a leading-underscore NAME, never `let _ = …` (which would drop the
    // guard immediately and make the scope a silent no-op). It drops at the end of
    // this function, leaving the ambient set empty for every other caller. This is
    // orthogonal to the `EnumNameScope` guards that `functions.rs`/`entity.rs`
    // install: that set is a LAST-RESORT fallback consulted only after the
    // structure-name arm fails, whereas this one OVERRIDES that arm's result — they
    // are separate thread-locals and compose without interfering.
    let _local_enum_shadow_scope = crate::type_resolution::LocalEnumShadowScope::new(
        compile_builder::enums_phase::build_local_enum_shadow_set(&compile_ctx),
    );

    compile_builder::units_phase::phase_units(&mut compile_ctx, prelude_refs, &decl_refs.unit_refs);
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
            .extend_from_slice(ctx.pub_alias_collision_warnings());
        ctx.pub_aliases()
    };
    compile_builder::aliases_phase::phase_aliases(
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
    compile_builder::names_phase::build_resolution_names(
        &mut compile_ctx,
        prelude_refs,
        &decl_refs.trait_refs,
        &decl_refs.fn_refs,
    );

    // Resolve each enum variant's named-field payload TypeExprs into the IR
    // `VariantPayload::Named` (task δ #3942). An enum-typed payload field
    // (e.g. `NotConverged { reason: BudgetReason }`) resolves against the
    // enums in scope — local plus prelude, bound by `name_env` (task 2998).
    // `prelude_refs` is already empty under `#no_prelude`. MUST run before
    // `bind_resolution_enums` so the resolved payloads land in
    // `ctx.resolution_enums` (the set threaded into `compile_expr`, where
    // brace-form variant construction is field-set/type checked).
    compile_builder::enums_phase::resolve_enum_variant_payloads(
        &mut compile_ctx,
        parsed,
        prelude_refs,
    );

    compile_builder::enums_phase::bind_resolution_enums(&mut compile_ctx, prelude_refs);

    // Resolve fn SIGNATURES first, then every param default that needs no
    // same-module template (task 5494 / PRD stdlib-namespace.md D-8). Neither
    // needs a structure template; together they seed `ctx.resolution_functions`
    // with signature stubs carrying those defaults for the phases that follow.
    //
    // Phase order from here: signatures → template-free param defaults →
    // traits → fields → constraint_defs → **entities + fn bodies (one unified
    // pass, source order)** → post-passes. Fn bodies, and defaults that need a
    // same-module template, are compiled by `phase_entities`, interleaved with
    // entity templates in declaration order, so a fn body constructing a
    // same-module structure gets that structure's AUTHORITATIVE template.
    compile_builder::functions_phase::phase_fn_signatures(&mut compile_ctx, &decl_refs.fn_refs);
    compile_builder::functions_phase::phase_fn_param_defaults(
        &mut compile_ctx,
        prelude_refs,
        &decl_refs.fn_refs,
    );

    let trait_names = compile_builder::traits_phase::phase_traits(
        &mut compile_ctx,
        prelude_refs,
        &decl_refs.trait_refs,
    );

    compile_builder::fields_phase::phase_fields(
        &mut compile_ctx,
        &trait_names,
        &decl_refs.field_refs,
    );

    compile_builder::defs_phase::phase_constraint_defs(
        &mut compile_ctx,
        parsed,
        prelude_refs,
        &trait_names,
    );

    let rejected_param_defaults = compile_builder::entities_phase::phase_entities(
        &mut compile_ctx,
        parsed,
        &trait_names,
        prelude_refs,
    );

    // Resolve `auto:` / `auto(free):` type-args raised by `phase_entities`
    // BEFORE the bound-check pass: the resolver rewrites placeholder slots to
    // concrete `Type::StructureRef`, so `phase_pending_bound_checks` sees the
    // resolved candidate rather than the synthetic `__auto_<bound>` placeholder.
    // The `checker` is threaded in from the caller; default entry points pass
    // `&CompileTimeIndeterminateChecker` (via the non-`_checked` wrappers).
    compile_builder::auto_type_param_phase::phase_auto_type_param_resolution(
        &mut compile_ctx,
        prelude_refs,
        checker,
    );

    // Resolve deferred sub-instance-override `auto` / `auto(free)` cells raised
    // for forward-declared child structures (task 3806, step 10).  Runs after
    // `phase_auto_type_param_resolution` (all `type_args` placeholders are
    // concrete) and before `phase_pending_bound_checks` (same template-registry
    // composition; consistent ordering with other post-passes).
    compile_builder::entities_phase::phase_sub_override_autos(&mut compile_ctx, prelude_refs);

    // Resolve deferred connect-param `auto` / `auto(free)` cells raised for
    // forward-declared connector types (task 4903). Runs immediately after
    // `phase_sub_override_autos` — same complete-registry need — and before
    // `phase_pending_bound_checks`.
    compile_builder::entities_phase::phase_connect_auto_params(&mut compile_ctx, prelude_refs);

    compile_builder::entities_phase::phase_pending_bound_checks(&mut compile_ctx, prelude_refs);

    // Definition-site validation guard for pub parametric type aliases (task #4796).
    // Runs immediately after phase_pending_bound_checks so that alias_registry,
    // resolution_structure_names, templates, and trait_defs are all fully populated.
    // Note: resolution_trait_names is empty here (phase_traits moves it out); the
    // hook rebuilds the trait-name set from the trait_registry keys instead.
    compile_builder::aliases_phase::phase_validate_pub_parametric_alias_defs(
        &mut compile_ctx,
        prelude_refs,
    );

    // Function-call-argument trait conformance post-pass (task-4081).
    // Runs immediately after phase_pending_bound_checks using the same
    // template+trait registry composition. Walks ALL CompiledExpr-bearing fields of
    // every entity template (value cells, constraints, objective, realizations,
    // ports, guarded groups, match-arm guards, sub-components, forall bodies) plus
    // all function bodies for UserFunctionCall nodes, validating each trait-carrying
    // param against its arg via check_fn_arg_conformance. See the
    // phase_fn_arg_conformance / for_each_template_root_expr doc-comments for the
    // exact root set and the documented residual (connections, compiled_purposes).
    compile_builder::entities_phase::phase_fn_arg_conformance(
        &mut compile_ctx,
        prelude_refs,
        &rejected_param_defaults,
    );

    // Compile-time existence check: every sub's structure must resolve among
    // the templates this module can see (local, user imports' pub, stdlib).
    // Runs after all entity/auto/bound phases so templates are fully
    // populated. Mirrors eval's DefEnv template lookup set; see
    // conformance/sub_component_validation.rs. task 4528.
    conformance::check_sub_structure_existence(
        &compile_ctx.templates,
        prelude_refs,
        &mut compile_ctx.diagnostics,
    );

    // Register each local conformer's instance associated functions into the
    // module function table so the evaluator can resolve `obj.(Trait::method)()`
    // dispatch (task 3941 ζ). Runs AFTER phase_fn_arg_conformance (avoids
    // double-walking assoc-fn bodies) and before compute_module_hash (so the
    // registered fns are hashed). See the pass doc-comment for the full rationale.
    compile_builder::post_passes::phase_register_instance_assoc_fns(&mut compile_ctx);

    compile_builder::post_passes::phase_recursion_detection(&mut compile_ctx);
    compile_builder::post_passes::phase_dup_sig_check(&mut compile_ctx);
    compile_builder::post_passes::phase_field_composition(&mut compile_ctx);
    compile_builder::post_passes::phase_augment_composed_captures(&mut compile_ctx);

    let compiled_purposes = compile_builder::post_passes::phase_purposes(&mut compile_ctx, parsed);
    // D-2: report every local definition that shadows a same-kind stdlib one.
    // Runs once, after every kind is compiled and before the prelude's
    // purposes are merged in; diagnostics only, so the hash is unaffected.
    let stdlib_shadowings = compile_builder::stdlib_shadow_lint::lint(
        parsed,
        &compile_ctx,
        &compiled_purposes,
        prelude_refs,
        ctx.stdlib_scope(),
    );
    compile_ctx.diagnostics.extend(stdlib_shadowings);
    // Merge is_pub prelude purposes (e.g. simulation_ready/design_review from
    // std.determinacy.purposes) into the user module's compiled_purposes.
    // Empty-safe: when #no_prelude is active, prelude_refs is &[] and the
    // helper no-ops (the inner for loop does not execute).
    let compiled_purposes = merge_prelude_purposes(compiled_purposes, prelude_refs);

    // task 4370 (AXIS-1 step-6): hoist nested selector-ctor field values into
    // synthetic top-level `__sel_N` Let cells (+ ValueRef rewrites), so the
    // kernel-free symbolic selector mint (which visits only top-level
    // value_cells) resolves them and the R3d in-walk mint orders each before its
    // consumer. Runs after phase_augment_composed_captures / phase_purposes (so
    // purposes reflect user-declared members, not the synthetic cells) and before
    // compute_module_hash (so the minted cells + refreshed template content_hashes
    // fold into the module hash — design decision 5).
    hoist_nested_selectors::phase_hoist_nested_selector_ctors(&mut compile_ctx);

    // Report declared objectives that provably govern nothing (DIC γ, task
    // #5417). Runs LAST among the template post-passes, which is what makes the
    // rule safe: `phase_sub_override_autos` / `phase_connect_auto_params` have
    // already minted the parent-scoped `Parent.sub`/`member` cells that prove a
    // child objective is governing after all, and
    // `phase_hoist_nested_selector_ctors` has already finished rewriting
    // ValueRefs. Runs before `compute_module_hash` for consistency with the
    // other post-passes; it mutates only `diagnostics`, so the hash is
    // unaffected either way. Purposes are excluded structurally — the pass
    // walks `ctx.templates` and never touches `CompiledPurpose.objective`.
    //
    // `prelude_refs` is passed for ONE reason: to name the imported templates
    // the pass must refuse to judge, including the monomorph clones
    // `phase_auto_type_param_resolution` pushed into `ctx.templates` above. It
    // does NOT widen the override search — see `inert_objective_finding`'s
    // obligation 0′.
    compile_builder::post_passes::phase_inert_objective_check(&mut compile_ctx, prelude_refs);

    // Refuse strict autos the module provably bounds on one side only (#6692).
    // Runs here for the same reasons as the pass above: the sub-override autos
    // it judges are minted, and `compiled_purposes` already holds the merged
    // prelude purposes, any of which could add a bound or an objective.
    compile_builder::post_passes::phase_one_sided_auto_check(
        &mut compile_ctx,
        &compiled_purposes,
        prelude_refs,
    );

    let content_hash =
        compile_builder::hash::compute_module_hash(&compile_ctx, parsed, &compiled_purposes);

    let mut module = compile_ctx.into_compiled_module(parsed, compiled_purposes, content_hash);
    module_pragmas::apply_module_pragmas(parsed, &mut module);
    module
}

/// Compile a parsed module with the full standard library prelude and a custom
/// [`reify_config::AutoTypeParamsConfig`].
///
/// Convenience entry point for callers that want to override the `auto:` type-param
/// resolver limits (`max_depth`, `max_cross_product_size`) from a project manifest
/// without injecting a custom [`ConstraintChecker`].
///
/// Uses the default [`compile_builder::auto_type_param_phase::CompileTimeIndeterminateChecker`]
/// stub and the cached stdlib [`PreludeContext`] (same as [`compile_with_stdlib`]).
pub fn compile_with_stdlib_with_config(
    parsed: &reify_ast::ParsedModule,
    auto_cfg: &reify_config::AutoTypeParamsConfig,
) -> CompiledModule {
    compile_with_prelude_context_checked_with_config(
        parsed,
        stdlib_loader::load_stdlib_context(),
        &compile_builder::auto_type_param_phase::CompileTimeIndeterminateChecker,
        auto_cfg,
    )
}

/// Compile a parsed module with prelude definitions provided as references.
///
/// This is the inner implementation used by the module DAG to avoid cloning
/// already-compiled modules. The `prelude` slice contains references to
/// compiled modules whose exported definitions (units, traits, enums,
/// constraint defs) are visible during compilation.
///
/// Delegates to [`compile_with_prelude_refs_checked`] with the default stub.
/// Internal callers that need to inject a real checker use
/// [`compile_with_prelude_refs_checked`] directly.
///
/// External callers should use [`compile_with_prelude`] instead.
pub(crate) fn compile_with_prelude_refs(
    parsed: &reify_ast::ParsedModule,
    prelude: &[&CompiledModule],
) -> CompiledModule {
    compile_with_prelude_refs_checked(
        parsed,
        prelude,
        &compile_builder::auto_type_param_phase::CompileTimeIndeterminateChecker,
    )
}

/// Like [`compile_with_prelude_refs`] but allows injecting a custom
/// [`ConstraintChecker`] for compile-time `auto:` candidate feasibility
/// filtering.
pub(crate) fn compile_with_prelude_refs_checked(
    parsed: &reify_ast::ParsedModule,
    prelude: &[&CompiledModule],
    checker: &dyn ConstraintChecker,
) -> CompiledModule {
    let ctx = PreludeContext::new(prelude);
    compile_with_prelude_context_checked(parsed, &ctx, checker)
}
