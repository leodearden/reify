use std::collections::{BTreeMap, HashMap, HashSet};

use reify_core::{
    ConstraintNodeId, ContentHash, DimensionVector, RealizationNodeId, SourceSpan, Type,
    ValueCellId,
};
use reify_ir::{CompiledExpr, ConstraintDomain, ObjectiveSet};

pub use reify_ir::{CompiledFnBody, CompiledFunction};

/// A compiled import declaration.
#[derive(Debug, Clone)]
pub struct CompiledImport {
    pub path: String,
    pub kind: reify_ast::ImportKind,
    pub is_pub: bool,
    pub span: SourceSpan,
}

/// A compiled trait definition.
#[derive(Debug, Clone)]
pub struct CompiledTrait {
    pub name: String,
    pub is_pub: bool,
    /// Doc comment extracted from the `///` lines preceding the declaration.
    pub doc: Option<String>,
    /// Type parameters declared on this trait (e.g., `<T: Rigid>`).
    pub type_params: Vec<reify_ir::TypeParam>,
    /// Names of traits this trait refines (parent traits).
    pub refinements: Vec<String>,
    /// Members that conforming structures must provide (no default).
    pub required_members: Vec<TraitRequirement>,
    /// Members with defaults that are injected if the structure doesn't override.
    pub defaults: Vec<TraitDefault>,
    pub content_hash: ContentHash,
    /// Compiled annotations carried over from the parsed declaration.
    pub annotations: Vec<reify_ir::Annotation>,
    /// Block-level pragmas from the parsed declaration (e.g., `#precision(bits=32)`).
    pub pragmas: Vec<reify_ast::Pragma>,
}

impl CompiledTrait {
    /// Return the (name, Type) pairs for all value-bearing required members.
    ///
    /// Only `RequirementKind::Param(ty)` and `RequirementKind::Let(ty)` entries
    /// are returned; `Sub`, `Fn`, and `AssocType` requirements are excluded
    /// because they do not produce a scalar/dimensional value that a constraint
    /// expression can reference.
    ///
    /// Used by `compile_entity` to populate `CompilationScope::trait_member_types`
    /// so the `Type::TypeParam` member-access branch in `expr.rs` (task 4596)
    /// can resolve the member's declared type from the bound trait's contract.
    pub(crate) fn value_bearing_members(&self) -> impl Iterator<Item = (&str, &Type)> {
        self.required_members
            .iter()
            .filter_map(|req| match &req.kind {
                RequirementKind::Param(ty) | RequirementKind::Let(ty) => {
                    Some((req.name.as_str(), ty))
                }
                RequirementKind::Sub(_)
                | RequirementKind::Fn(_)
                | RequirementKind::AssocType(_) => None,
            })
    }
}

/// A required member in a trait — conforming structures must provide this.
#[derive(Debug, Clone)]
pub struct TraitRequirement {
    pub name: String,
    pub kind: RequirementKind,
    pub span: SourceSpan,
}

/// The kind of requirement a trait imposes.
#[derive(Debug, Clone)]
pub enum RequirementKind {
    /// A param with a specific type: `param x : Length`
    Param(Type),
    /// A let with a specific type: `let x : Length`
    Let(Type),
    /// A sub-component: `sub hole = Hole`
    Sub(String),
    /// A bodyless required associated function: `fn area(self) -> Real`.
    ///
    /// The conforming structure must provide a `fn` member of the same name
    /// whose signature matches exactly (self-ness, parameter types, return
    /// type — no subtyping). Added by task 3939 δ (PRD
    /// `docs/prds/v0_6/trait-associated-functions.md` §4.3 / §5.4).
    Fn(CompiledAssocFnSig),
    /// A required associated type: `type Material` in a trait body.
    ///
    /// The conforming structure must bind the name with `type Material = Concrete`
    /// unless the trait provides a `DefaultKind::AssocType` default. Added by
    /// task 3972 ιβ (trait-assoc-type iota-β).
    ///
    /// The payload is an FORK-E forward-compat slot: always `None` under the
    /// shipped `=default` grammar (no `: Bound` production exists yet). When a
    /// future task adds `: Bound` syntax, `Some(AssocTypeBound)` will carry it.
    AssocType(Option<AssocTypeBound>),
}

/// Forward-compat slot for an associated-type bound (`type X : Trait`).
///
/// Always `None` under the shipped grammar (task 3971 has no `: Bound`
/// production). Present so the FORK-E bound form is additive: constructing
/// `Some(AssocTypeBound { trait_name })` will not require changes elsewhere.
/// `pub` so it triggers no `dead_code` lint despite never being constructed yet.
#[derive(Debug, Clone, PartialEq)]
pub struct AssocTypeBound {
    /// The name of the required trait bound (e.g. `"Rigid"`).
    pub trait_name: String,
}

/// A resolved associated type on a compiled conformer, keyed by
/// `(trait_name, type_name)`.
///
/// Populated during conformance checking by `check_phase_resolve_assoc_types`
/// and stored on [`TopologyTemplate::assoc_types`]. Added by task 3972 ιβ.
#[derive(Debug, Clone)]
pub struct CompiledAssocType {
    /// The trait that declares (or defaults) this associated type.
    pub trait_name: String,
    /// The associated type's name (e.g. `"Material"`).
    pub type_name: String,
    /// The resolved type — the structure's binding if `is_override`, else the
    /// trait's injected default.
    pub resolved: Type,
    /// `true` when the conforming structure provided its own `type X = …` binding
    /// (override); `false` when the trait's `DefaultKind::AssocType` was injected.
    pub is_override: bool,
}

/// The exact-match signature of a trait associated function.
///
/// Captures self-ness as a `has_self` flag and lists only the **non-self**
/// parameter types in `params`, with `return_type` separate. Excluding the
/// `self` receiver from `params` makes a requirement signature and a
/// structure-derived signature directly comparable via the derived
/// `PartialEq` (PRD §5.4 requires exact signature match — no subtyping), and
/// lets the type plug straight into the generic `try_dedup_or_conflict`
/// helper (`V: PartialEq + Clone`) for the refinement signature-lock.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledAssocFnSig {
    /// The associated function's name (e.g. `"area"`).
    pub name: String,
    /// Whether the function takes a `self` receiver as its first parameter.
    pub has_self: bool,
    /// Resolved types of the non-self parameters, in declaration order.
    pub params: Vec<Type>,
    /// Resolved return type (defaults to `Type::dimensionless_scalar()` when unannotated).
    pub return_type: Type,
}

/// A resolved associated function on a compiled conformer, keyed by
/// `(trait_name, fn_name)`.
///
/// Populated during conformance checking and stored on
/// [`TopologyTemplate::assoc_fns`]. `function` is the override-or-injected-default
/// [`CompiledFunction`]; `is_override` is `true` when the conforming structure
/// provided its own `fn` body (override) and `false` when the trait's
/// `DefaultKind::Fn` body was injected. This is the lookup target for task ζ's
/// `TraitMethodCall` lowering (PRD §4.3).
#[derive(Debug, Clone)]
pub struct CompiledAssocFn {
    /// The trait that declares (or defaults) this associated function.
    pub trait_name: String,
    /// The associated function's name.
    pub fn_name: String,
    /// The resolved function — the structure override if present, else the
    /// trait's injected default.
    pub function: CompiledFunction,
    /// `true` when the conforming structure overrode the default body.
    pub is_override: bool,
}

/// A default member provided by a trait — injected if not overridden.
#[derive(Debug, Clone)]
pub struct TraitDefault {
    pub name: Option<String>,
    pub kind: DefaultKind,
    pub span: SourceSpan,
}

/// The kind of default a trait provides.
///
/// Exhaustive by design: adding a variant here must fail compilation at every
/// match site (reify-compiler internals, reify-test-support builders, and the
/// silent-defaults integration tests) so the new variant cannot silently slip
/// through conformance, content-hash, or regression paths.
#[derive(Debug, Clone)]
pub enum DefaultKind {
    /// A param with a default expression: `param x : Length = 10mm`
    Param {
        cell_type: Type,
        default_decl: reify_ast::ParamDecl,
    },
    /// A let with a value expression: `let x = expr`
    Let {
        /// The resolved type from the annotation (e.g. `let x : Length = …` → `Some(Type::length())`).
        /// `None` when no annotation is present.
        cell_type: Option<reify_core::Type>,
        let_decl: reify_ast::LetDecl,
    },
    /// A constraint with an expression: `constraint label : expr`
    Constraint(reify_ast::ConstraintDecl),
    /// A default-providing associated function: `fn area(self) -> Real { … }`.
    ///
    /// Injected into the compiled conformer's assoc-fn table when the
    /// conforming structure does not override it. Added by task 3939 δ (PRD
    /// `docs/prds/v0_6/trait-associated-functions.md` §4.3 / §5.4).
    Fn(reify_ast::FnDef),
    /// A default-providing associated type: `type Material = Steel` in a trait body.
    ///
    /// Injected into the resolved assoc-type table when the conforming structure
    /// does not override it with its own `type Material = …` binding. Added by
    /// task 3972 ιβ (trait-assoc-type iota-β).
    AssocType(Type),
}

/// The compiled source of a field.
#[derive(Debug, Clone)]
pub enum CompiledFieldSource {
    /// Analytical field: defined by a lambda expression.
    Analytical { expr: CompiledExpr },
    /// Sampled field: defined by config key-value pairs.
    Sampled { config: Vec<(String, CompiledExpr)> },
    /// Composed field: defined by a composition lambda.
    Composed { expr: CompiledExpr },
    /// Imported field: externally-sourced field data (e.g. OpenVDB file).
    Imported {
        path: Option<String>,
        format: Option<String>,
        grid: Option<String>,
    },
}

/// A compiled field declaration.
#[derive(Debug, Clone)]
pub struct CompiledField {
    pub name: String,
    pub is_pub: bool,
    pub domain_type: Type,
    pub codomain_type: Type,
    pub source: CompiledFieldSource,
    pub content_hash: ContentHash,
    /// Compiled annotations carried over from the parsed declaration.
    pub annotations: Vec<reify_ir::Annotation>,
}

/// A compiled purpose parameter — binds an entity reference.
#[derive(Debug, Clone)]
pub struct CompiledPurposeParam {
    pub name: String,
    pub entity_kind: String,
}

/// A compiled let binding inside a purpose body — e.g., `let m = subject.a - subject.b`.
///
/// Stored in declaration order in `CompiledPurpose.lets`. At activation time each let
/// is evaluated and injected as a `ValueCellNode` with entity `purpose:{name}@{token}`
/// and member `__let_{name}` (task 4009 δ).
#[derive(Debug, Clone)]
pub struct CompiledPurposeLet {
    /// The let name, e.g. `"m"` for `let m = …`.
    pub name: String,
    /// Compile-time cell id: `{ entity: purpose_name, member: name }`.
    /// At activation this is remapped to the injected id via `remap_cell`.
    pub cell_id: ValueCellId,
    /// The compiled value expression.
    pub expr: CompiledExpr,
    /// Source span of the let declaration.
    pub span: SourceSpan,
}

/// A resolved reflective schema query — e.g., `subject.params` resolved to concrete ValueCellIds.
#[derive(Debug, Clone)]
pub struct ResolvedSchemaQuery {
    /// The purpose parameter name this query was on (e.g., "subject").
    pub param_name: String,
    /// The kind of schema query (e.g., "params", "geometric_params", "ports").
    pub query_kind: String,
    /// The resolved ValueCellIds from the bound entity's TopologyTemplate.
    pub resolved_ids: Vec<ValueCellId>,
}

/// A compiled purpose declaration.
#[derive(Debug, Clone)]
pub struct CompiledPurpose {
    pub name: String,
    pub is_pub: bool,
    pub params: Vec<CompiledPurposeParam>,
    /// Let bindings declared in the purpose body, in declaration order.
    /// At activation each let is evaluated and injected as a value-cell node
    /// whose value feeds any constraints that reference it (task 4009 δ).
    pub lets: Vec<CompiledPurposeLet>,
    pub constraints: Vec<CompiledConstraint>,
    pub objective: Option<ObjectiveSet>,
    /// Reflective schema queries resolved at compile time.
    pub resolved_queries: Vec<ResolvedSchemaQuery>,
    pub content_hash: ContentHash,
    /// Compiled annotations carried over from the parsed declaration.
    pub annotations: Vec<reify_ir::Annotation>,
    /// Block-level pragmas from the parsed declaration (e.g., `#solver(method="gradient")`).
    pub pragmas: Vec<reify_ast::Pragma>,
    /// Byte span of the `purpose` keyword / declaration in the *declaring* module's source.
    ///
    /// Set to `SourceSpan::prelude()` (sentinel: start == end == u32::MAX) for purposes that
    /// were merged from the prelude via `merge_prelude_purposes` (task-4016 ζ) — i.e., they
    /// were not declared in the current module's source.  Doc-model builders use this to
    /// distinguish user-declared purposes from globally-available stdlib purposes.
    pub declaration_span: reify_core::SourceSpan,
}

/// Resolved `auto:` type-parameter substitutions for a compiled module, in
/// `(param_name, concrete_template_name)` order (e.g. `("T", "ORingSeal")`).
///
/// **Invariant:** param names must be unique. `new` panics on duplicates in both
/// debug and release builds — duplicates are a producer bug that would make
/// `topology_fingerprint` order-sensitive.
///
/// **Panic message contains:** `"param names must be unique"`.
///
/// **Producer:** `MultiParamResolutionOutcome.substitution` from
/// `auto_type_param::resolve_auto_type_params`; the caller wraps the result via
/// `AutoTypeSubstitution::new(outcome.substitution)`.
///
/// **Consumer:** `Snapshot::from_compiled_module` calls `.clone().into_inner()`
/// to populate `EvaluationGraph::auto_type_substitution` (still a plain `Vec`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AutoTypeSubstitution(Vec<(String, String)>);

impl AutoTypeSubstitution {
    /// Constructs a new `AutoTypeSubstitution` from `pairs`.
    ///
    /// # Panics
    ///
    /// Panics — in **both** debug and release builds — if any param name appears
    /// more than once. Duplicate param names are a producer bug; this constructor
    /// is the single enforcement point.
    pub fn new(pairs: Vec<(String, String)>) -> Self {
        let mut seen = std::collections::HashSet::new();
        assert!(
            pairs.iter().all(|(p, _)| seen.insert(p.as_str())),
            "AutoTypeSubstitution: param names must be unique; duplicates are a producer bug \
             (see auto_type_param::resolve_auto_type_params)"
        );
        Self(pairs)
    }

    /// Returns the substitution pairs as a slice.
    pub fn as_slice(&self) -> &[(String, String)] {
        &self.0
    }

    /// Consumes the newtype and returns the underlying `Vec<(String, String)>`.
    ///
    /// Used by `Snapshot::from_compiled_module` to populate the still-`Vec`
    /// `EvaluationGraph::auto_type_substitution` field.
    pub fn into_inner(self) -> Vec<(String, String)> {
        self.0
    }
}

impl std::ops::Deref for AutoTypeSubstitution {
    type Target = [(String, String)];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// A compiled module — the output of the compiler.
#[derive(Debug, Clone)]
pub struct CompiledModule {
    pub path: reify_core::ModulePath,
    pub imports: Vec<CompiledImport>,
    pub enum_defs: Vec<reify_ir::EnumDef>,
    pub functions: Vec<CompiledFunction>,
    pub trait_defs: Vec<CompiledTrait>,
    pub fields: Vec<CompiledField>,
    pub compiled_purposes: Vec<CompiledPurpose>,
    pub templates: Vec<TopologyTemplate>,
    /// Compiled unit declarations from this module.
    pub units: Vec<CompiledUnit>,
    /// Compiled type alias declarations from this module.
    pub type_aliases: Vec<CompiledTypeAlias>,
    /// Constraint definitions declared in this module — both pub and non-pub.
    ///
    /// Only entries with `is_pub == true` are propagated into downstream modules
    /// via the prelude mechanism (see `compile_with_prelude_refs`); callers that
    /// want the exported subset must apply the `is_pub` filter themselves.
    pub constraint_defs: Vec<CompiledConstraintDef>,
    /// Module-level pragmas declared in this module (e.g., `#no_prelude`, `#precision`).
    /// All pragmas are stored here, including consumed ones like `#no_prelude`.
    pub pragmas: Vec<reify_ast::Pragma>,
    /// Module-level `#precision` value in metres, or None when absent / when the
    /// pragma was malformed.
    ///
    /// Populated by `module_pragmas::apply_module_pragmas` from the first
    /// well-formed `#precision(<Length-quantity>)` module-level pragma. Consumed
    /// downstream by `Engine::effective_tessellation_tolerance` to override the
    /// default OCCT tessellation tolerance.
    pub default_tolerance: Option<f64>,
    /// Module-level `#version` value as a (MAJOR, MINOR) pair, or None when
    /// absent / when the pragma was malformed / when there were duplicates.
    ///
    /// Populated by `module_pragmas::apply_module_pragmas` from the first
    /// well-formed `#version(...)` module-level pragma. Storage reflects what
    /// the user declared regardless of the validation outcome (too-new error,
    /// too-old warning, or in-range silent), so downstream tooling (e.g. doc
    /// generators) can render the user's intent verbatim.
    pub declared_version: Option<(u16, u16)>,
    /// Module-level `#solver` back-end name + options, or None when absent /
    /// when the pragma was malformed.
    ///
    /// Populated by `module_pragmas::apply_module_pragmas` from the first
    /// well-formed `#solver(<back-end-ident>, [key=value, ...])` module-level
    /// pragma. Storage reflects the user-declared name regardless of whether
    /// the back-end appears in the v0.1 known-name list, mirroring `#version`'s
    /// storage-reflects-declared policy: downstream consumers (doc generator,
    /// runtime registry lookup) need the verbatim name, and tying storage to
    /// validation outcome would force them to re-derive it from
    /// `module.pragmas`.
    pub solver_pragma: Option<SolverPragma>,
    /// Module-level `#kernel` value (the user-declared kernel ident), or None
    /// when absent / when the pragma was malformed.
    ///
    /// Populated by `module_pragmas::apply_module_pragmas` from the first
    /// well-formed `#kernel(<ident>)` module-level pragma. Storage reflects
    /// the user-declared name regardless of validation outcome (per PRD §4 —
    /// round-trip + doc-tool consumption), mirroring the policy used by
    /// `declared_version` and `solver_pragma`. v0.1 dispatch always uses OCCT
    /// regardless of the stored value: a non-`occt` ident produces an
    /// error-level diagnostic, but the user-declared name is still stored so
    /// downstream tooling (doc generator, future kernel-registry lookup) sees
    /// the verbatim intent. Only malformed shapes (zero args, key=value-first,
    /// non-Ident bare values) leave the field as None.
    pub kernel_pragma: Option<String>,
    /// Module-scope `#deterministic` flag (PRD task #18). `true` when a
    /// well-formed `#deterministic` module-level pragma is present, else `false`.
    ///
    /// Populated by `module_pragmas::apply_module_pragmas` (first-wins; duplicate
    /// pragmas emit a "subsequent #deterministic pragma ignored" warning). v0.3
    /// records the flag at module scope only; the runtime determinism channel
    /// that actually reaches the solver is the per-call `ElasticOptions.deterministic`
    /// struct field, not this flag (block-/call-site pragma scoping is deferred).
    pub deterministic: bool,
    /// Resolved `auto:` type-parameter substitutions for this module.
    ///
    /// See [`AutoTypeSubstitution`] for the uniqueness invariant, panic semantics,
    /// and the producer/consumer documentation.
    pub auto_type_substitution: AutoTypeSubstitution,
    pub diagnostics: Vec<reify_core::Diagnostic>,
    pub content_hash: ContentHash,
}

/// Module-level `#solver(<back-end-ident>, [key=value, ...])` value extracted
/// from the first well-formed `#solver` module pragma by
/// `module_pragmas::apply_module_pragmas`.
///
/// `name` is the back-end identifier (e.g. `"libslvs"`, `"argmin"`); `options`
/// holds the optional `key=value` arguments in alphabetical key order. The
/// `BTreeMap` choice (rather than `HashMap` or `Vec<(String, PragmaValue)>`)
/// matches the PRD specification at `docs/prds/pragmas.md` §3 and provides
/// deterministic iteration for downstream rendering / hashing consumers.
#[derive(Debug, Clone)]
pub struct SolverPragma {
    /// User-declared back-end identifier (verbatim).
    pub name: String,
    /// Optional `key = value` arguments, in alphabetical key order.
    pub options: BTreeMap<String, reify_ast::PragmaValue>,
}

impl CompiledModule {
    /// Returns all templates tagged with `@test`.
    ///
    /// This is the canonical filter for test entities — consumers should prefer
    /// this over scanning `template.annotations` manually. Per Task 267, test
    /// entities are excluded from the normal evaluation graph.
    pub fn test_templates(&self) -> impl Iterator<Item = &TopologyTemplate> {
        self.templates.iter().filter(|t| t.is_test())
    }

    /// Returns all templates NOT tagged with `@test`.
    ///
    /// These are the templates that participate in the normal evaluation graph.
    pub fn non_test_templates(&self) -> impl Iterator<Item = &TopologyTemplate> {
        self.templates.iter().filter(|t| !t.is_test())
    }

    /// Returns all constraint defs tagged with `@test`.
    ///
    /// Uses `CompiledConstraintDef::is_test()` as the canonical predicate, which
    /// delegates to `reify_types::annotation::has_test_annotation` on the already-lowered
    /// annotation vec.
    pub fn test_constraint_defs(&self) -> impl Iterator<Item = &CompiledConstraintDef> {
        self.constraint_defs.iter().filter(|d| d.is_test())
    }

    /// Returns all constraint defs NOT tagged with `@test`.
    pub fn non_test_constraint_defs(&self) -> impl Iterator<Item = &CompiledConstraintDef> {
        self.constraint_defs.iter().filter(|d| !d.is_test())
    }

    /// Returns all functions tagged with `@test`.
    ///
    /// Uses `CompiledFunction::is_test()` as the canonical predicate.
    pub fn test_functions(&self) -> impl Iterator<Item = &CompiledFunction> {
        self.functions.iter().filter(|f| f.is_test())
    }

    /// Returns all functions NOT tagged with `@test`.
    pub fn non_test_functions(&self) -> impl Iterator<Item = &CompiledFunction> {
        self.functions.iter().filter(|f| !f.is_test())
    }
}

/// Whether a TopologyTemplate was compiled from a structure or an occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    Structure,
    Occurrence,
}

impl EntityKind {
    /// Returns the canonical string label for this variant as a `&'static str`.
    ///
    /// This is the single source of truth for the `"structure"` / `"occurrence"`
    /// literals used across the compiler and GUI. The `Display` impl delegates
    /// here so `as_label()` and `to_string()` can never diverge.
    pub const fn as_label(&self) -> &'static str {
        match self {
            EntityKind::Structure => "structure",
            EntityKind::Occurrence => "occurrence",
        }
    }
}

impl std::fmt::Display for EntityKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_label())
    }
}

/// A captured per-element body template for a statement-form `forall` over
/// a deferred-count collection sub (task 2629; PRD criterion 7 second-half).
///
/// Stored on `TopologyTemplate.forall_templates` at compile time when
/// `resolve_forall_elements` cannot statically resolve the collection sub's
/// count (count cell missing or non-literal). The runtime
/// `Engine::edit_param` collection-count phase walks these templates whenever
/// a count cell becomes known and emits per-element constraints/connections
/// by rewriting `coll_sub[0]` placeholder cell IDs to `coll_sub[i]`.
///
/// **Hash stability:** `TopologyTemplate.content_hash` does NOT include
/// `forall_templates` — captures here are an internal runtime detail that
/// must not change the cache key for existing compile-time-resolvable
/// foralls. See `TopologyTemplateBuilder::build` for the comment.
#[derive(Debug, Clone)]
pub struct CompiledForallTemplate {
    /// The `forall v in ...:` bound variable name (e.g. "v").
    pub variable: String,
    /// The owning structure entity name (e.g. "S"). Used as the parent for
    /// scoped child cell IDs at runtime: `format!("{parent}.{sub}[{i}]")`.
    pub parent_entity: String,
    /// The collection sub-component name (e.g. "vents") on which this
    /// `forall` iterates.
    pub collection_sub_name: String,
    /// The count cell ValueCellId (e.g. `S.__count_vents`) whose value
    /// determines the number of per-element emissions.
    pub count_cell: ValueCellId,
    /// Source span anchored at the original `forall` declaration; used for
    /// per-element diagnostic provenance at runtime.
    pub span: SourceSpan,
    /// The per-element body shape — Constraint or Connect.
    pub body: CompiledForallBody,
}

/// The body shape of a captured forall template (task 2629 + task 2690).
///
/// Captured at compile time, consumed at runtime by `Engine::edit_param`'s
/// collection-count phase when a `__count_<sub>` cell becomes known. The
/// `Constraint` arm was wired by task 2629; the `Connect` arm by task 2690.
/// The `Instantiation` / `Chain` source-level shapes retain compile-time
/// silent-skip semantics — see `forall_elaborate.rs` info diagnostics.
#[derive(Debug, Clone)]
pub enum CompiledForallBody {
    /// Per-element constraint body: `forall v in coll: constraint <expr>`.
    ///
    /// `body_expr` is the body constraint expression with `v` substituted to
    /// `coll[0]` and run through `compile_expr` once at compile time. At
    /// runtime, `map_value_refs` rewrites every cell ID whose entity equals
    /// `format!("{parent}.{sub}[0]")` to `format!("{parent}.{sub}[{i}]")` and
    /// the resulting expression becomes the per-element constraint's `expr`.
    ///
    /// **Where-clause-bearing bodies are NOT captured here** (task 2629 step-24,
    /// reviewer-flagged): the runtime engine has no guarded-group plumbing
    /// for per-element where clauses, so deferred-count forall bodies with
    /// a `where` clause are treated as future scope alongside
    /// `Instantiation` / `Chain`. See `forall_elaborate.rs`'s
    /// `Deferred / ForallConstraintBody::Constraint` arm — it emits an info
    /// diagnostic and returns early without pushing a template. Re-adding
    /// where-clause support here MUST also wire guarded-group emission in
    /// `engine_edit.rs`.
    Constraint {
        /// Compiled body expression with placeholder cells (entity == `<parent>.<sub>[0]`).
        ///
        /// **Semantic divergence vs. the resolved (non-deferred) path**
        /// (reviewer flag, esc-2629-25 #2): in the resolved path, a body
        /// containing an explicit `coll[0]` reference stays as `coll[0]` for
        /// every iteration. Here, the runtime rewriter in `engine_edit.rs`
        /// matches every cell whose entity equals `<parent>.<sub>[0]`, so a
        /// user-written `coll[0]` ref inside the body is *also* rewritten to
        /// `coll[i]` for each `i`. This is vanishingly rare in practice (the
        /// bound variable `v` is the only natural way to reference an element
        /// inside a `forall v in coll` body), but a real divergence — pin a
        /// test if a use case appears, or migrate to a sentinel placeholder
        /// entity that never collides with user-written index expressions.
        body_expr: CompiledExpr,
    },
    /// Per-element connection body: `forall v in coll: connect <l> <op> <r> [: T(...)]`.
    ///
    /// Task 2690 — wired. The substituted `coll[0]` placeholder appears
    /// pre-baked in `left_port_template` and `right_port_template` (e.g.
    /// `"vents[0].inlet"`); at runtime the engine rewrites each occurrence
    /// of `format!("{coll_sub_name}[0]")` to `format!("{coll_sub_name}[{i}]")`
    /// to materialise per-element connections.
    ///
    /// **Semantic divergence vs. the resolved (non-deferred) path** (mirrors
    /// the Constraint variant's `body_expr` doc): a user-written explicit
    /// `coll[0]` reference inside the connect body — vanishingly rare in
    /// practice — is *also* rewritten to `coll[i]` for each `i`. Anchoring
    /// the substring on `coll_sub_name` (not just `[0]`) reduces the risk of
    /// accidentally rewriting an unrelated literal `[0]` in a port name.
    ///
    /// At runtime emission, the engine synthesises a fresh
    /// compatibility-constraint `ConstraintNodeId` per element and pushes a
    /// fresh `CompiledConnection` into `EvaluationGraph::connections`. The
    /// synthetic compatibility constraint is a `Bool::True` literal — the
    /// connect-time direction-check is NOT replicated at runtime; this
    /// mirrors the Constraint arm's "compile substitution; trust at runtime"
    /// policy. Auto-creation of `connector_sub` / `frame_constraint` is
    /// deferred to a future task.
    ///
    /// **Connector-spec drop at runtime** (task 2690 amendment): for the
    /// rich form (`forall v in coll: connect a -> b : T(p = e, ...)`) the
    /// captured `connector_type` and `params` fields are populated here at
    /// compile time, but `engine_edit.rs`'s re-emission drops them — only
    /// the port-to-port connection is materialised, with `connector_sub`
    /// set to `None` and `port_mappings` carried verbatim. The deferred
    /// compile-time path emits an info diagnostic surfacing this limitation;
    /// the captured fields are kept for a future task that wires
    /// connector-spec-aware runtime emission.
    Connect {
        /// Substituted left-side port name (e.g. `"vents[0].inlet"`).
        left_port_template: String,
        /// Direction operator from the source `connect` declaration.
        operator: reify_ast::ConnectOp,
        /// Substituted right-side port name (e.g. `"air_channel"`).
        right_port_template: String,
        /// Optional explicit connector type name (e.g. `BoltSet`).
        connector_type: Option<String>,
        /// Pre-substituted, pre-compiled connect parameters
        /// (e.g. `[("grade", CompiledExpr::Literal(Int(8)))]`).
        params: Vec<(String, CompiledExpr)>,
        /// Explicit port-mappings (left_member, right_member). Carried
        /// through verbatim from the source declaration.
        port_mappings: Vec<(String, String)>,
    },
}

/// A topology template — compiled from a StructureDef or OccurrenceDef.
/// Contains all the value cells, constraints, and realizations.
#[derive(Debug, Clone)]
pub struct TopologyTemplate {
    pub name: String,
    /// Documentation comment from the source `///` lines preceding the declaration.
    ///
    /// `None` when the entity has no doc comment.  Populated by `compile_entity`
    /// from `EntityDefRef::doc`, which is set from `StructureDef::doc` /
    /// `OccurrenceDef::doc` by the two `From` impls in `entity.rs`.
    pub doc: Option<String>,
    pub entity_kind: EntityKind,
    pub visibility: Visibility,
    /// Type parameters declared on this structure (e.g., `<T: Rigid>`).
    pub type_params: Vec<reify_ir::TypeParam>,
    /// Names of traits this structure declares conformance to (e.g., `["Rigid"]`).
    pub trait_bounds: Vec<String>,
    pub value_cells: Vec<ValueCellDecl>,
    pub constraints: Vec<CompiledConstraint>,
    pub realizations: Vec<RealizationDecl>,
    pub sub_components: Vec<SubComponentDecl>,
    /// The flat, source-ordered per-scope geometric **relation set** —
    /// geometric-relations ζ (task 4386). The member-level `relate { }` block ∪
    /// each inline `sub … where { }` relation, merged in source order (design §4:
    /// both desugar to one flat set; source order encodes "newest member" for
    /// conflict attribution). Each entry is the compiled relation expression — a
    /// `FunctionCall` over its datum operands, typed `Relation` (no
    /// `Value::Relation`; relations stay Undef-backed directives the relate-solve
    /// reads structurally). Empty for a scope with no relations.
    ///
    /// Mixed into `content_hash` (see `entity.rs`) so a relation edit invalidates
    /// the template's cache key.
    pub relations: Vec<CompiledExpr>,
    pub ports: Vec<CompiledPort>,
    pub connections: Vec<CompiledConnection>,
    pub guarded_groups: Vec<CompiledGuardedGroup>,
    /// ValueCellIds whose boolean value controls topology (guard cells).
    pub structure_controlling: HashSet<ValueCellId>,
    pub objective: Option<ObjectiveSet>,
    /// Key-value entries from the entity's `meta { ... }` block (if any).
    pub meta: HashMap<String, String>,
    pub content_hash: ContentHash,
    /// True if this template participates in a recursive sub-component cycle.
    ///
    /// **Producer** — set to `true` by `detect_recursive_structures` in `scc.rs` during
    /// the post-compilation Tarjan SCC pass. Every template that belongs to a non-trivial
    /// SCC (i.e., is reachable from itself via sub-component edges) is marked here.
    /// The flag is also mixed into `content_hash` (`compiler::lib.rs`) so that otherwise
    /// identical templates with different recursion topology produce distinct cache keys.
    ///
    /// **Consumers** (runtime) — the flag is used in the following places by code that
    /// runs *after* compilation:
    /// - `termination.rs`: gates the termination-condition check so non-recursive templates
    ///   are skipped early.
    /// - `reify-eval/src/unfold.rs` (`collect_recursive_subs`): gates child-sub collection
    ///   to prevent the evaluator from treating non-recursive subs as candidates for
    ///   `unfold_recursive_sub`.
    /// - `reify-eval/src/engine_eval.rs` (`elaborate_root_frame`): gates root-frame
    ///   elaboration and activates `unfold_recursive_sub` for the recursive path.
    /// - `gui/src-tauri/src/engine.rs` (`build_template_node`): gates Design Tree traversal
    ///   to prevent infinite descent into non-terminating sub-graphs.
    ///
    /// The field is intentionally named `is_recursive` (not `has_recursive_structure`) to
    /// avoid a cascading rename across ~15 call sites in compiler, eval, GUI, test-support
    /// builder, and test files. See task 205 review / task 424 for the rationale.
    pub is_recursive: bool,
    /// Compiled annotations carried over from the parsed declaration.
    pub annotations: Vec<reify_ir::Annotation>,
    /// Block-level pragmas from the parsed declaration (e.g., `#solver(backend="ipopt")`).
    pub pragmas: Vec<reify_ast::Pragma>,
    /// Match-arm decl clusters registered during compilation (task 2372, step-10).
    ///
    /// Populated by `compile_match_arm_decl_group` in `entity.rs`.  Empty for
    /// templates that contain no `MatchArmDeclGroup` members.
    ///
    /// Production consumers (union typing, eval) are wired in task 2373 when a
    /// downstream stage first needs the data.  The field is always present (not
    /// `#[cfg(test)]`) so integration tests in `crates/reify-compiler/tests/`
    /// can access it — integration tests compile the library *without* cfg(test).
    pub match_arm_groups: Vec<GuardedDeclGroup>,
    /// Captured per-element body templates for statement-form `forall` over
    /// deferred-count collection subs (task 2629; PRD criterion 7 second-half).
    ///
    /// Empty for templates with no `forall` statements over deferred-count
    /// collections. Populated by `forall_elaborate::elaborate_forall_constraint`
    /// / `elaborate_forall_connect` when the collection's count cannot be
    /// statically resolved at compile time.
    ///
    /// **Hash stability:** intentionally NOT mixed into `content_hash`; the
    /// `compile_structure_inner` hash and the `TopologyTemplateBuilder.build`
    /// hash both omit this field so cache keys are stable across the addition
    /// of this runtime-only metadata. Consumers that need a fingerprint that
    /// varies with these templates must hash them externally.
    pub forall_templates: Vec<CompiledForallTemplate>,
    /// Resolved associated functions for the traits this structure conforms to,
    /// keyed by `(trait_name, fn_name)` (task 3939 δ; PRD
    /// `docs/prds/v0_6/trait-associated-functions.md` §4.3).
    ///
    /// Each entry is the override-or-injected-default [`CompiledFunction`] with
    /// an `is_override` flag. This is the lookup target for task ζ's
    /// `TraitMethodCall` lowering. Empty for structures that conform to no trait
    /// with associated functions.
    ///
    /// **Hash stability:** intentionally NOT mixed into `content_hash` (mirrors
    /// the `forall_templates` precedent) so cache keys stay stable across the
    /// addition of this producer-only metadata; revisit when ζ wires dispatch /
    /// caching.
    pub assoc_fns: Vec<CompiledAssocFn>,
    /// Resolved associated types for the traits this structure conforms to,
    /// keyed by `(trait_name, type_name)` (task 3972 ιβ).
    ///
    /// Each entry is the override-or-injected-default resolved [`Type`] with an
    /// `is_override` flag. Empty for structures that conform to no trait with
    /// associated types.
    ///
    /// **Hash stability:** intentionally NOT mixed into `content_hash` (mirrors
    /// `assoc_fns` and `forall_templates`) so cache keys stay stable across the
    /// addition of this producer-only metadata.
    pub assoc_types: Vec<CompiledAssocType>,
}

impl TopologyTemplate {
    /// Returns `true` if this template is tagged with the `@test` annotation.
    ///
    /// Derived from `annotations` on each call (linear scan) — symmetric with
    /// `ConstraintDef::is_test()`. Annotation lists are typically 0–2 items,
    /// so the per-call cost is negligible; if profiling ever flags this,
    /// a cached `bool` field can be reintroduced.
    pub fn is_test(&self) -> bool {
        reify_ir::annotation::has_test_annotation(&self.annotations)
    }

    /// The declared structure version from a `@version(N)` annotation, or `1`
    /// when absent/malformed (task 3540, PRD §6 / Q-SIR-3).
    ///
    /// Derived from `annotations` on each call (linear scan, symmetric with
    /// `is_test`). Carried inline via the already-present `annotations` list
    /// rather than as a stored `version: u32` field: a mandatory field would
    /// force an edit to every `TopologyTemplate` struct-literal / builder
    /// construction site workspace-wide (`auto_type_param.rs`, `scc.rs`,
    /// `conformance/mod.rs`, `reify-test-support`'s `TopologyTemplateBuilder`,
    /// and ~12 integration tests) — all outside task 3540's file charter. The
    /// derived accessor delivers the same read-side contract (default 1, reads
    /// `@version(N)`) the structure registry consumes, with zero out-of-scope
    /// blast radius. See escalate_info esc-3540 (design_concern) for the
    /// deviation note.
    pub fn version(&self) -> u32 {
        crate::annotations::annotation_version(&self.annotations)
    }
}

/// Compute the monomorphized template name for a generic instantiation.
///
/// Joins the generic name with each resolved candidate in type-parameter
/// **position order**, separated by `$`. The `$` character is illegal in
/// `.ri` source identifiers (grammar.js:1490), so the resulting name is
/// guaranteed to be collision-free with any user-declared template.
///
/// # Examples
/// ```text
/// mangle_monomorph_name("Bearing", &["GasketSeal"])   → "Bearing$GasketSeal"
/// mangle_monomorph_name("Pair",    &["FooA", "BarB"]) → "Pair$FooA$BarB"
/// ```
///
/// Callers are responsible for supplying `candidates` in position order
/// (sorted ascending by the corresponding `type_params` index) so that the
/// name is a deterministic pure function of `(generic, ordered_candidates)`.
pub fn mangle_monomorph_name(generic: &str, candidates: &[String]) -> String {
    let mut name = String::from(generic);
    for c in candidates {
        name.push('$');
        name.push_str(c);
    }
    name
}

/// Look up a topology template by name in a slice of compiled templates.
///
/// Returns `Some(&template)` for the first match, or `None` if no template has
/// the given name.  All callers keep their own error-handling (diagnostic
/// emission, silent skip, or test panic) — this utility is policy-neutral.
pub fn find_template<'a>(
    templates: &'a [TopologyTemplate],
    name: &str,
) -> Option<&'a TopologyTemplate> {
    templates.iter().find(|t| t.name == name)
}

/// The prelude-derived lookup tables `compile_entity` threads through the
/// entity-compile recursion, bundled into one named-field value.
///
/// The two maps have the SAME type and different meanings, so as adjacent
/// positional parameters in an already 20+-argument signature a future call
/// site could transpose them and the compiler could not catch it — and the
/// resulting bug (the Structure-filtered map used for sub targets) is exactly
/// the one task #5867 fixed. Field names make that transposition unspellable.
///
/// `'r` is the borrow of the tables themselves; `'t` is the lifetime of the
/// prelude templates they point at. They are separate because the tables are
/// phase-locals in `phase_entities` while the templates outlive it.
pub(crate) struct PreludeRegistries<'r, 't> {
    /// Prelude templates for CONSTRUCTOR lowering — `EntityKind::Structure`-
    /// FILTERED, because only `structure def`s are constructible via `Foo()`
    /// (task 3540 / esc-3540-177 RULING 1).
    pub(crate) ctor: &'r HashMap<String, &'t TopologyTemplate>,
    /// Prelude templates for SUB-TARGET resolution — UNFILTERED by
    /// `EntityKind`, because a sub target may be an occurrence
    /// (`sub o = STLOutput(…)`). Read only via [`find_template_with_prelude`].
    pub(crate) sub_target: &'r HashMap<String, &'t TopologyTemplate>,
    /// Entity names THIS module declares itself (local only — never seeded
    /// from the prelude). Suppresses the prelude fallback for a name the
    /// module owns; see property 1 of [`find_template_with_prelude`].
    pub(crate) local_entity_names: &'r HashSet<String>,
}

/// Resolve a **sub-target** template by name: module-local first, stdlib
/// prelude second.
///
/// This is the compile-side single source of truth for the question "which
/// template does `sub x = Foo(…)` / `sub x : Foo` point at?", mirroring
/// `reify_eval::unfold::find_template_in_scope` on the eval side. Every
/// sub-target lookup in `entity.rs` routes through here so no resolver on the
/// path is left module-only — the asymmetry that caused esc-5360-9, where one
/// resolver gained the prelude fallback and its sibling did not.
///
/// Three properties the callers depend on:
///
/// 1. **Module-local definitions shadow the prelude — in BOTH declaration
///    orders.** `find_template` is consulted first, so a user module that
///    defines its own `DisplayStyle` wins over the stdlib one. That arm alone
///    is not enough, though: `templates` holds only the templates compiled
///    EARLIER in the module, so a local definition appearing AFTER its first
///    use would miss it and bind to the prelude instead. The
///    `local_entity_names` guard closes that hole by suppressing the prelude
///    arm for any name the module declares, restoring the pre-existing
///    forward-declared/optimistic path for that case. MEASURED without the
///    guard: `structure def User { sub c = Color(alpha: 0.5mm) … }` followed by
///    a local `structure def Color` bound to stdlib `Color`
///    (`materials_appearance.ri:17`) and hard-errored `unknown member 'alpha'
///    on sub 'c'` — a new build failure on source that compiled clean before.
///    Guard reach: `local_entity_names` comes from `ctx.seen_entity_names`,
///    which `pre_pass::collect_decl_refs` fills via
///    `CompilationCtx::record_or_report_duplicate` from EVERY entity
///    declaration in the module — top-level `Declaration::Structure` /
///    `Declaration::Occurrence` AND the structures nested inside a
///    `Declaration::Purpose` body (task 4639), all recorded under a
///    "structure"/"occurrence" kind. So a purpose-nested definition shadows a
///    prelude name exactly as a top-level one does. What the guard does NOT
///    see is a template that was never a source declaration — a synthesized
///    monomorph — whose name is mangled and so cannot collide with a prelude
///    entity name in the first place.
/// 2. **The prelude fallback is load-bearing, not belt-and-braces.** Stdlib
///    templates live in the prelude and are deliberately NOT merged into
///    `CompiledModule::templates` (io-export δ / esc-4287-15), so a bare
///    `find_template` never sees them. Task #5867: that miss left
///    `sub_member_types` / `sub_realization_names` unpopulated while
///    `sub_component_types` was populated — precisely the "forward-declared"
///    shape that makes a relaying `let` lower to a `RealizationDecl` instead of
///    a value cell, silently.
/// 3. **The registry consulted must be UNFILTERED by `EntityKind`.** This
///    reads [`PreludeRegistries::sub_target`], never `ctor`: the latter is
///    `EntityKind::Structure`-filtered on purpose, because it drives
///    constructor lowering where occurrences are correctly excluded. Sub
///    targets may be occurrences — `sub o = STLOutput(…)` is a shipped shape —
///    and a Structure-filtered registry leaves exactly that case broken
///    (MEASURED, task #5867).
pub(crate) fn find_template_with_prelude<'a>(
    templates: &'a [TopologyTemplate],
    prelude: &PreludeRegistries<'_, 'a>,
    name: &str,
) -> Option<&'a TopologyTemplate> {
    find_template(templates, name).or_else(|| {
        // Property 1, forward-reference half: a name the module declares is
        // the module's, whether or not it has been compiled yet.
        if prelude.local_entity_names.contains(name) {
            None
        } else {
            prelude.sub_target.get(name).copied()
        }
    })
}

/// Return `true` iff synthesizing a monomorph named `mono` would collide with a
/// pre-existing template that was **not** created by α's current monomorphization
/// pass.
///
/// The predicate is `true` when both conditions hold:
/// 1. A template named `mono` already exists in `templates`.
/// 2. `mono` is **not** in `created_monomorphs` (the phase-local set of names α
///    has already synthesized in this pass).
///
/// # Why this is impossible from source
///
/// `$` is illegal in `.ri` source identifiers (grammar.js:1490), so a
/// user-declared template can never have a name like `Bearing$GasketSeal`.  The
/// guard exists solely as a defensive regression fence: if a future compiler
/// change inadvertently introduces a template with such a name (e.g., via a
/// separate code-generation pass), this guard converts the silent overwrite into
/// a build-error diagnostic.
///
/// # Usage in the monomorphization pass
///
/// In `phase_auto_type_param_resolution` (pass-1), call this **before**
/// inserting the new monomorph name into `created_monomorphs` and before pushing
/// the cloned template.  If it returns `true`, push an Error diagnostic and skip
/// the use-site; do not proceed with the clone or the `structure_name` rewrite.
pub fn monomorph_name_would_collide(
    templates: &[TopologyTemplate],
    created_monomorphs: &std::collections::HashSet<String>,
    mono: &str,
) -> bool {
    find_template(templates, mono).is_some() && !created_monomorphs.contains(mono)
}

/// A compiled connection between ports — compiled from a ConnectDecl or desugared from a ChainDecl.
#[derive(Debug, Clone)]
pub struct CompiledConnection {
    pub left_port: String,
    pub operator: reify_ast::ConnectOp,
    pub right_port: String,
    pub connector_sub: Option<String>,
    pub compatibility_constraint: ConstraintNodeId,
    pub port_mappings: Vec<(String, String)>,
    pub frame_constraint: Option<ConstraintNodeId>,
    pub span: SourceSpan,
}

/// A compiled port declaration — compiled from a PortDecl.
#[derive(Debug, Clone)]
pub struct CompiledPort {
    pub name: String,
    pub direction: reify_core::PortDirection,
    pub type_name: String,
    pub members: Vec<ValueCellDecl>,
    pub constraints: Vec<CompiledConstraint>,
    pub frame_expr: Option<CompiledExpr>,
    /// `true` when declared `priv port` — hidden from external dot-access
    /// (task #3978 δ). Default-visible ports have `is_priv == false`.
    pub is_priv: bool,
}

/// Guard state for a sub-component's optional `where` clause.
///
/// Encodes the three valid states of a sub's termination guard, making the previously-
/// impossible state `(Some(_), guard_compile_failed=true)` unrepresentable.
#[derive(Debug, Clone)]
pub enum GuardState {
    /// The user wrote no `where` clause on this sub.
    None,
    /// The user wrote a `where` clause but it failed to compile (Severity::Error
    /// diagnostics were emitted during guard compilation). Used by the termination
    /// check to suppress the misleading "add a where clause" cascade error when the
    /// user already wrote one — it just did not compile.
    Broken,
    /// The user wrote a `where` clause that compiled successfully.
    ///
    /// `CompiledExpr` is boxed so the enum's largest variant doesn't dominate
    /// `Option<CompiledExpr>`-sized callers (Clippy's `large_enum_variant` lint
    /// flags otherwise; `CompiledExprKind::Literal(Value)` keeps `CompiledExpr`
    /// at hundreds of bytes thanks to `Value::SampledField`).
    Compiled(Box<CompiledExpr>),
}

impl GuardState {
    /// Returns the compiled guard expression if the user wrote a `where` clause
    /// that compiled successfully; `None` if there was no clause or it failed to compile.
    pub fn compiled(&self) -> Option<&CompiledExpr> {
        match self {
            GuardState::Compiled(g) => Some(g.as_ref()),
            _ => None,
        }
    }

    /// Returns `true` if the user wrote a `where` clause that compiled successfully.
    /// Equivalent to `self.compiled().is_some()`, but names the intent explicitly.
    pub fn is_compiled(&self) -> bool {
        matches!(self, GuardState::Compiled(_))
    }
}

/// A preserved `at auto` placement spec — geometric-relations ζ (task 4386).
///
/// `compile_expr` lowers `ExprKind::Auto` to a `Value::Undef` pose literal, which
/// drops the `free`/seed information the relate-solve needs. For an `at auto` sub
/// this spec is captured instead (on [`SubComponentDecl::auto_pose`]), carrying:
///
/// - `free`: `false` for bare `at auto` (strict — a residual non-gauge DOF
///   surfaces the solver's `unique:false` under-determined signal, which ζ
///   COMPUTES and carries as data; its `W_UNDERDETERMINED` ledger is rendered by
///   θ #4388 — ζ does NOT fail the build on it, the gauge DOF is seeded concrete),
///   `true` for `at auto(free)` (a residual DOF is gauge-seeded, uniqueness waived);
/// - `params`: the ordered `name = value` arguments of a parameterized
///   `auto(seed = …)` / component-fix `auto(x = …, orientation = …)` form,
///   compiled in declaration order. Empty for bare `auto` / `auto(free)`.
///
/// ζ's relate-solve consumes these (seed/root selection, partial-fix); δ only
/// preserved them faithfully in the AST `ExprKind::Auto`.
#[derive(Debug, Clone)]
pub struct AutoPoseSpec {
    /// `false` = bare `auto` (strict), `true` = `auto(free)`.
    pub free: bool,
    /// Ordered `name = value` seed / component-fix params (empty for bare forms).
    pub params: Vec<(String, CompiledExpr)>,
}

/// A sub-component declaration — compiled from a SubDecl.
#[derive(Debug, Clone)]
pub struct SubComponentDecl {
    pub name: String,
    pub structure_name: String,
    pub visibility: Visibility,
    pub args: Vec<(String, CompiledExpr)>,
    /// Resolved type arguments for parameterized structures
    /// (e.g., `Box<Bolt>()` → `[StructureRef("Bolt")]`; `Box<U>()` → `[TypeParam("U")]`).
    pub type_args: Vec<Type>,
    /// True if this sub uses collection form: `sub name : List<T>`
    pub is_collection: bool,
    /// For collection subs, the synthetic count ValueCell (e.g. `__count_bolts`)
    pub count_cell: Option<ValueCellId>,
    /// Guard state for the sub's optional `where` clause.
    pub guard_state: GuardState,
    /// Compiled `at <pose>` expression, if present (PRD §2.1).
    ///
    /// The pose is lowered by `compile_expr` into the IR but is NOT evaluated
    /// or type-checked as Transform/Frame in T2; pose evaluation is T4's job
    /// (PRD §9 task split). A non-None pose on a collection sub (`is_collection
    /// && pose.is_some()`) is rejected with an Error diagnostic at the lowering
    /// site — see step-6 / PRD §10.
    pub pose: Option<CompiledExpr>,
    /// Preserved `at auto` placement spec (geometric-relations ζ, task 4386).
    ///
    /// `Some(spec)` iff the sub was declared `at auto` / `at auto(…)` /
    /// `at auto where { }` — carrying the `free` flag + ordered seed params the
    /// relate-solve consumes. `None` for a sub with no `at` clause or with a
    /// concrete `at <pose>`. When `auto_pose.is_some()`, `pose` is `None` (the
    /// placement is solver-determined, not a compiled pose expression); ζ writes
    /// the solved `Frame` back and `eval_sub_pose`'s auto arm places it.
    pub auto_pose: Option<AutoPoseSpec>,
    /// True when the sub was declared with the `aux` modifier (PRD §2.2).
    ///
    /// `aux` and `visibility` (the `pub` axis) are **orthogonal**: both may
    /// co-occur (`pub aux sub`). `aux` means "no external geometric effect"
    /// (not surfaced/exported/FEA/mass-props), while `pub` controls export
    /// visibility. They are kept as separate fields so both states are
    /// independently representable.
    pub is_aux: bool,
    /// Author-assigned keys for a `Keyed<T>` sub-collection (task 3930 β);
    /// empty = not keyed.
    ///
    /// Distinct from `is_collection` (the positional `List<T>` form): a
    /// non-empty `keyed_members` marks a `Keyed<T>` sub whose members are
    /// addressed by these String keys rather than by position. Populated from
    /// the AST `SubDecl.keyed_members` at the lowering site; γ/δ consume it to
    /// resolve `coll["key"]` access.
    pub keyed_members: Vec<reify_ir::MemberKey>,
    /// Per-key parameter overrides for a `Keyed<T>` sub (task 3931 γ).
    ///
    /// Parallel to `keyed_members`: each entry is `(key, compiled overrides)`
    /// where the overrides are the entry's `{ param = value }` assignments,
    /// compiled in the PARENT scope. Populated at the SINGLE entity.rs lowering
    /// site with the SAME keep-first dedupe as `keyed_members` (the sync
    /// invariant), so `keyed_member_overrides` keys mirror `keyed_members` in
    /// declaration order. γ's eval pass passes each key's overrides to
    /// `elaborate_child_instance` as `args`, applying e.g. `area = 5mm` to the
    /// per-key child entity. Empty for non-keyed subs.
    pub keyed_member_overrides: Vec<(reify_ir::MemberKey, Vec<(String, CompiledExpr)>)>,
    pub span: SourceSpan,
    pub content_hash: ContentHash,
}

/// A compiled guarded group — a set of members/constraints active only when a guard condition is true.
#[derive(Debug, Clone)]
pub struct CompiledGuardedGroup {
    /// The compiled guard condition expression.
    pub guard_expr: CompiledExpr,
    /// Synthetic ValueCellId for the guard (Bool, Let kind).
    pub guard_value_cell: ValueCellId,
    /// Members active when guard is true.
    pub members: Vec<ValueCellDecl>,
    /// Constraints active when guard is true.
    pub constraints: Vec<CompiledConstraint>,
    /// Members active when guard is false (else branch).
    pub else_members: Vec<ValueCellDecl>,
    /// Constraints active when guard is false (else branch).
    pub else_constraints: Vec<CompiledConstraint>,
    /// Parent guard ValueCellId for nested guards (None for top-level guards).
    /// Used to suppress false-positive cross-guard diagnostics when
    /// inner guard members reference outer guard members.
    pub parent_guard: Option<ValueCellId>,
}

/// A single arm of a match-block decl group (task 2372).
///
/// Produced by desugaring `match head_type { Hex => sub head : HexHead }` at decl
/// level — see PRD `docs/prds/match-block-decls.md` task 1 and spec §6.4.
///
/// The arm stores just the guard metadata needed for type narrowing (task 2373)
/// and union-type construction — the actual per-arm decl bodies are emitted into
/// the existing `value_cells` / `sub_components` collections under disambiguated
/// `ValueCellId`s and are not duplicated here.
#[derive(Debug, Clone)]
pub struct GuardedDeclArm {
    /// The compiled per-arm guard condition (e.g. `head_type == HeadType.Hex`).
    pub guard_expr: CompiledExpr,
    /// Synthetic `__guard_N` `ValueCellId` allocated by `compile_block_guard`.
    pub guard_value_cell: ValueCellId,
    /// The declared type of the arm's decl (e.g. `Type::StructureRef("HexHead")`).
    pub arm_type: Type,
}

/// A logical cluster of same-name declarations produced by a `match` block at
/// decl level (task 2372).
///
/// See PRD `docs/prds/match-block-decls.md` task 1 and spec §6.4.
/// Stored in `CompilationScope::match_arm_groups` — separate from the regular
/// `names` map so that outside-match collision diagnostics (task 2375) cannot
/// misfire on cluster members; collisions are detected at pre-pass time and
/// suppress the cluster before it reaches this map.
///
/// **Exhaustiveness:** enforced by `compile_match_arm_decl_group` (entity.rs,
/// task 2375). A non-exhaustive `match` block emits a diagnostic and does NOT
/// produce a `GuardedDeclGroup` — no partial cluster is ever registered.
#[derive(Debug, Clone)]
pub struct GuardedDeclGroup {
    /// The shared logical name of all arms (e.g. `"head"`).
    pub name: String,
    /// Per-arm metadata, one entry per `match` arm (or per `|`-pipe-collapsed arm).
    pub arms: Vec<GuardedDeclArm>,
}

/// A value cell declaration (param or let).
#[derive(Debug, Clone)]
pub struct ValueCellDecl {
    pub id: ValueCellId,
    pub kind: ValueCellKind,
    pub visibility: Visibility,
    /// True when declared with the `aux` modifier (PRD §2.2).
    ///
    /// `aux` and `visibility` (the `pub` axis) are **orthogonal**: both may
    /// co-occur (`pub aux let`). `aux` means "no external geometric effect"
    /// (not surfaced/FEA/mass-props); `pub` controls export visibility. They
    /// are kept as separate fields so all four `(visibility, is_aux)` states
    /// are independently representable.
    pub is_aux: bool,
    pub cell_type: Type,
    pub default_expr: Option<CompiledExpr>,
    pub solver_hints: Vec<SolverHint>,
    pub span: SourceSpan,
}

/// A solver hint extracted from a `@solver_hint` annotation on a value cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverHint {
    pub kind: SolverHintKind,
    pub collection: String,
    pub span: SourceSpan,
}

/// The kind of solver hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SolverHintKind {
    /// Restrict the value to a discrete set of values from the named collection.
    DiscreteSet,
    /// Prefer values from the named stock/standard collection.
    PreferStock,
    /// Advise the solver to use a named strategy when resolving this cell.
    ///
    /// The strategy name is an opaque ident stored in `SolverHint::collection`.
    /// ANY ident is accepted at compile time; the back-end emits a runtime warning
    /// if the strategy name is unrecognised, preserving the spec §12.2 advisory
    /// invariant (pragmas/hints are never compile errors).
    PreferredStrategy,
}

/// Whether a value cell is a parameter (externally settable), a let (computed),
/// or an auto parameter (solver-determined).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValueCellKind {
    Param,
    Let,
    /// Solver-determined parameter: starts as Undef, value provided by constraint solver.
    /// `free`: when true this is an `auto(free)` parameter that skips uniqueness verification.
    Auto {
        free: bool,
    },
}

impl ValueCellKind {
    /// Returns `true` for any `Auto` variant (strict or free).
    pub fn is_auto(&self) -> bool {
        matches!(self, ValueCellKind::Auto { .. })
    }

    /// Returns `true` only for `Auto { free: true }`.
    pub fn is_auto_free(&self) -> bool {
        matches!(self, ValueCellKind::Auto { free: true })
    }
}

/// Visibility of a declaration: `Public` if accessible from outside, `Private` if internal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Visibility {
    Public,
    Private,
}

/// A compiled constraint.
#[derive(Debug, Clone)]
pub struct CompiledConstraint {
    pub id: ConstraintNodeId,
    pub label: Option<String>,
    pub expr: CompiledExpr,
    pub span: SourceSpan,
    /// Optional pre-classified constraint domain. When `None`, the
    /// classifier determines the domain at solve time.
    pub domain: Option<ConstraintDomain>,
    /// Optional optimization target extracted from the originating
    /// `@optimized("target")` annotation on the source `constraint def`.
    ///
    /// When `Some`, the Engine's `dispatch_constraints` helper looks up the
    /// target in its optimization registry and, if a matching `OptimizedImpl`
    /// is registered, routes this constraint to that implementation instead
    /// of the language-level `ConstraintChecker`. When `None` (the default),
    /// the language-level checker handles the constraint as before.
    ///
    /// **Scope (Task 273):** this field is consumed only by the Engine's
    /// *checker* path (`dispatch_constraints`). The *solver* path
    /// (`ConstraintSolver::solve`, driven by `Engine::resolve`) currently
    /// feeds every constraint through the ordinary language-level solver,
    /// including `@optimized`-annotated ones — it does not yet branch on
    /// this field. A follow-up will extend the solver seam to route through
    /// an `OptimizedImpl` as well.
    pub optimized_target: Option<String>,
    /// Explicit call-site argument bindings captured at constraint
    /// instantiation (η/4480). Each entry is `(param_name,
    /// compiled_arg_expr)` for an argument that was EXPLICITLY passed at the
    /// `constraint Foo(a: x, ...)` call site. Params that fell back to their
    /// declared default are NOT recorded.
    ///
    /// This is the seam the GD&T conformance pass
    /// (`Engine::measure_gdt_conformance`) uses to detect a *geometric*
    /// `Conforms` instance: `Conforms`'s predicate body never references its
    /// `actual` param, so an explicit `actual` binding cannot be recovered by
    /// walking the compiled predicate — unlike `RepresentationWithin`, whose
    /// args ARE its predicate. The presence of `"actual"` here is the signal,
    /// and the bound `CompiledExpr` is how the pass resolves the geometry to
    /// measure.
    ///
    /// Populated only by `expand_constraint_inst` (the `constraint Foo(...)`
    /// instantiation path); every other construction site defaults this to an
    /// empty `Vec`. It is purely additive — the compiled predicate `expr` is
    /// unchanged whether or not an unused param is explicitly bound (B4).
    pub arg_bindings: Vec<(String, CompiledExpr)>,
}

/// Marks a `RealizationDecl` as one element of a *geometry-list let* —
/// a `let` whose initializer statically unrolls to a fixed-length sequence of
/// geometry expressions (`[<geom>, ...]` or `generate(<int literal>, |i|
/// <geom>)`).
///
/// Realizations are compile-time-declared IR nodes that eval hydrates *by
/// name*, so a list of geometry is represented as N sibling realizations
/// rather than one realization holding N shapes. This binding is what lets
/// eval regroup those siblings back into a single `Value::List` cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeometryListBinding {
    /// The user-facing name of the geometry-list `let` this element belongs to.
    pub list_name: String,
    /// This element's 0-based position within the list.
    pub index: usize,
    /// The list's COMPILE-TIME element count — i.e. `index < len` for every
    /// sibling, and every sibling of one list carries the same `len`.
    ///
    /// Deliberately not derivable from the emitted siblings. Eval's
    /// all-or-nothing regrouping must compare what resolved against what the
    /// compiler *intended*, not against what it managed to emit: the emission
    /// loop drops an element whenever `compile_geometry_call` returns `None`,
    /// and two of those returns are diagnostic-free. Counting emitted
    /// realizations would make a dropped element look like a complete shorter
    /// list, which would then disagree with the `<list>.count` already
    /// constant-folded from `scope.geometry_list_elements[name].len()` —
    /// silently, and in exactly
    /// the silent-wrong-value class task #5385 exists to eliminate (review
    /// esc-5385-3).
    pub len: usize,
}

/// A realization declaration — specifies geometry to produce.
#[derive(Debug, Clone)]
pub struct RealizationDecl {
    pub id: RealizationNodeId,
    /// The user-facing name for this realization.
    ///
    /// The compiler always emits `Some(name)` for every `RealizationDecl` it
    /// produces.  `name` is either the let-binding name (`let body =
    /// cylinder(r, h)` → `"body"`) or the Solid-typed param name (`param body:
    /// Solid = ...` → `"body"`), including guarded-group Solid params handled
    /// by `emit_guarded_geometry_realizations`.
    ///
    /// `None` only arises from the
    /// `TopologyTemplateBuilder::realization(...)` test-support helper in
    /// `crates/reify-test-support/src/builders/topology.rs`.  Tests that need
    /// a user-visible name use `realization_named(...)` instead.
    pub name: Option<String>,
    /// Whether the backing `let` binding was declared `aux` (PRD §2.2:
    /// auxiliary geometry with "no external geometric effect"). Threaded from
    /// `LetDecl.is_aux` at lowering. Geometry params and the guarded-group path
    /// have no source `aux` modifier, so they construct with `false`; the
    /// `TopologyTemplateBuilder` test helpers likewise default to `false`.
    /// Downstream (reify-eval) reads this to set `MeshSurface.default_visible`.
    pub is_aux: bool,
    /// Whether this realization exists ONLY to give a geometry *query* an
    /// evaluable handle, and is therefore not product geometry at all
    /// (task 5345).
    ///
    /// Set exclusively for the synthetic `__geoq_<N>` lets that
    /// `desugar_inline_geometry_query_args` (entity.rs) mints when hoisting an
    /// inline geometry call out of a whole-handle query argument — e.g.
    /// `let v = volume(torus(20mm, 5mm))` desugars to
    /// `let __geoq_0 = torus(20mm, 5mm); let v = volume(__geoq_0)`. Every
    /// user-authored `let`/`param` constructs with `false`.
    ///
    /// This is deliberately NOT the same axis as [`Self::is_aux`]. `aux` means
    /// "real geometry the user declared, but with no external geometric
    /// effect": it is still a body, it still participates in the
    /// final-realization selection, and a structure whose bodies are ALL aux is
    /// an error ("all realized bodies are aux; no product geometry to export").
    /// A query-only realization is not a body at all — it is measurement
    /// scaffolding synthesized by the desugarer, and the pre-hoist behaviour it
    /// must preserve is "no realization existed here". Consequently reify-eval
    /// must exclude it from:
    ///   * the `had_realization_ops` predicate (so a structure whose only
    ///     geometry lives inside a query arg exports nothing *without* an
    ///     error, exactly as it did before the hoist);
    ///   * final-realization selection AND the export skip set
    ///     (`non_final_realization_indices`) — otherwise a later-indexed
    ///     `__geoq_N` would displace the user's real product body from
    ///     STEP/STL/3MF;
    ///   * the tessellation body list (otherwise the viewer shows a phantom
    ///     body the user never declared).
    ///
    /// It must NOT be excluded from realization *execution* or from
    /// `named_steps`/`terminal_handles` recording — the query reads its handle
    /// from exactly there.
    pub is_query_only: bool,
    /// `Some(..)` iff this realization is element `index` of the geometry-list
    /// let named `list_name`; its `name` is then the synthetic
    /// `"{list_name}#{index}"`, which cannot collide with a user identifier
    /// because `#` is not an identifier character.
    ///
    /// `None` for every ordinary (single-geometry) realization.
    pub list_binding: Option<GeometryListBinding>,
    pub operations: Vec<CompiledGeometryOp>,
    pub span: SourceSpan,
}

/// A compiled geometry operation.
#[derive(Debug, Clone)]
pub enum CompiledGeometryOp {
    /// Create a primitive shape.
    Primitive {
        kind: PrimitiveKind,
        args: Vec<(String, CompiledExpr)>,
    },
    /// Boolean operation on two geometry refs.
    Boolean {
        op: BooleanOp,
        left: GeomRef,
        right: GeomRef,
    },
    /// Modify a shape (fillet, chamfer).
    Modify {
        kind: ModifyKind,
        target: GeomRef,
        args: Vec<(String, CompiledExpr)>,
    },
    /// Transform a shape (translate, rotate).
    Transform {
        kind: TransformKind,
        target: GeomRef,
        args: Vec<(String, CompiledExpr)>,
    },
    /// Pattern a shape (linear, circular, mirror).
    Pattern {
        kind: PatternKind,
        target: GeomRef,
        args: Vec<(String, CompiledExpr)>,
    },
    /// Sweep operation (loft).
    Sweep {
        kind: SweepKind,
        profiles: Vec<GeomRef>,
        args: Vec<(String, CompiledExpr)>,
    },
    /// Curve construction (line_segment, arc, helix, interp, bezier, nurbs).
    Curve {
        kind: CurveKind,
        args: Vec<(String, CompiledExpr)>,
    },
    /// 2-D profile face construction (rectangle, circle).
    ///
    /// Produces a planar face in the XY plane at z=0 (Surface-dimension).
    /// Consumable by extrude/revolve/loft/sweep as a profile operand.
    Profile {
        kind: ProfileKind,
        args: Vec<(String, CompiledExpr)>,
    },
    /// Free-form surface construction (nurbs_surface).
    ///
    /// Produces a non-planar, non-closed Surface-dimension geometry (BRep Face).
    /// NOT consumable as an extrude/revolve/loft profile (closed=false, planar=false).
    Surface {
        kind: SurfaceKind,
        args: Vec<(String, CompiledExpr)>,
    },
    /// Marching-cubes isosurface extraction from a voxel grid operand.
    ///
    /// Consumes a Voxel-repr `grid` operand and lowers to the runtime-IR
    /// `GeometryOp::Surface` (coarse key `Operation::Surface`). `args` may
    /// carry optional `iso`/`adaptive` named arguments; absence defers to
    /// eval-lowering defaults (iso_level=0.0, adaptive=false).
    Isosurface {
        grid: GeomRef,
        args: Vec<(String, CompiledExpr)>,
    },
}

/// Primitive geometry kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrimitiveKind {
    Box,
    Cylinder,
    Sphere,
    /// Hollow cylinder: `tube(outer_r, inner_r, height)`. Composed at the
    /// kernel layer as `boolean_cut` between two cylinders.
    Tube,
    /// Cone or frustum: `cone(bottom_radius, top_radius, height)`.
    /// Setting `top_radius == 0` yields a pointed apex natively via
    /// `BRepPrimAPI_MakeCone`. Both radii zero is invalid (degenerate line).
    Cone,
    /// Wedge (trapezoidal prism): `wedge(width, depth, height, top_width)`.
    /// Bbox corner at origin; top_width=0 degenerates to a triangular prism.
    /// Implemented via `BRepPrimAPI_MakeWedge(dx=width, dy=depth, dz=height, ltx=top_width)`.
    Wedge,
    /// Torus (ring): `torus(major_radius, minor_radius)`. Built at the kernel
    /// layer via `BRepPrimAPI_MakeTorus`. The first non-convex primitive.
    Torus,
    /// Half-space (infinite solid on one side of a boundary plane):
    /// `half_space(px, py, pz, nx, ny, nz)` where `(px, py, pz)` is a
    /// point on the boundary plane and `(nx, ny, nz)` is the outward normal
    /// pointing toward the retained material side. Built at the kernel layer
    /// via `BRepPrimAPI_MakeHalfSpace`. The first `Bounded=false` primitive.
    HalfSpace,
}

impl PrimitiveKind {
    /// Every variant of this enum, as a fixed-size const array.
    ///
    /// This is the **single source of truth** for the set of `PrimitiveKind` variants.
    /// `VARIANT_COUNT` is derived from `ALL.len()`, so it cannot independently drift
    /// from this list.
    ///
    /// **Maintenance contract**: to add a new variant, extend this array and bump its
    /// explicit size annotation from `[Self; N]` to `[Self; N+1]`.  Rust rejects any
    /// length mismatch at compile time, so the size annotation is itself an additional
    /// tripwire.  Once you bump the size, `VARIANT_COUNT` auto-updates and the consumer
    /// lock named on it fires at `cargo check`, forcing the matching registry row.
    const ALL: [Self; 8] = [
        Self::Box,
        Self::Cylinder,
        Self::Sphere,
        Self::Tube,
        Self::Cone,
        Self::Wedge,
        Self::Torus,
        Self::HalfSpace,
    ];

    /// Count of variants — derived from `ALL.len()`, not hand-maintained.
    ///
    /// Consumer: `reify_eval::geometry_ops`'s `compile_geometry_op_registry_completeness`
    /// locks `ALL_PRIMITIVE.len() == PrimitiveKind::VARIANT_COUNT` at compile time.
    pub const VARIANT_COUNT: usize = Self::ALL.len();
}

impl std::fmt::Display for PrimitiveKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PrimitiveKind::Box => f.write_str("box"),
            PrimitiveKind::Cylinder => f.write_str("cylinder"),
            PrimitiveKind::Sphere => f.write_str("sphere"),
            PrimitiveKind::Tube => f.write_str("tube"),
            PrimitiveKind::Cone => f.write_str("cone"),
            PrimitiveKind::Wedge => f.write_str("wedge"),
            PrimitiveKind::Torus => f.write_str("torus"),
            PrimitiveKind::HalfSpace => f.write_str("half_space"),
        }
    }
}

/// Boolean geometry operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BooleanOp {
    Union,
    Difference,
    Intersection,
}

impl BooleanOp {
    /// Every variant of this enum, as a fixed-size const array.
    ///
    /// This is the **single source of truth** for the set of `BooleanOp` variants.
    /// `VARIANT_COUNT` is derived from `ALL.len()`, so it cannot independently drift
    /// from this list.
    ///
    /// **Maintenance contract**: to add a new variant, extend this array and bump its
    /// explicit size annotation from `[Self; N]` to `[Self; N+1]`.  Rust rejects any
    /// length mismatch at compile time, so the size annotation is itself an additional
    /// tripwire.  Once you bump the size, `VARIANT_COUNT` auto-updates and the consumer
    /// lock named on it fires at `cargo check`, forcing the matching registry row.
    const ALL: [Self; 3] = [Self::Union, Self::Difference, Self::Intersection];

    /// Count of variants — derived from `ALL.len()`, not hand-maintained.
    ///
    /// Consumer: `reify-eval/tests/compile_geometry_op_characterization.rs` locks
    /// `ALL_BOOLEAN.len() == BooleanOp::VARIANT_COUNT` at compile time.  Booleans have
    /// no `*_COMPILERS` fn-table (they dispatch by inline match), so that characterization
    /// table is the whole registry surface for this family.
    pub const VARIANT_COUNT: usize = Self::ALL.len();
}

impl std::fmt::Display for BooleanOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BooleanOp::Union => f.write_str("union"),
            BooleanOp::Difference => f.write_str("difference"),
            BooleanOp::Intersection => f.write_str("intersection"),
        }
    }
}

/// Modification operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModifyKind {
    Fillet,
    Chamfer,
    /// Per-edge two-distance chamfer `chamfer_asymmetric(solid, edges, d1, d2)`
    /// (β, task 4185). Distinct from `Chamfer` because it carries two setbacks
    /// (`d1`/`d2`) and a per-edge reference-face requirement at the kernel.
    /// Collapses to `Operation::ModifyChamfer` (same BRep kernel capability).
    ChamferAsymmetric,
    Shell,
    Draft,
    Thicken,
    ZoneSlab,
    OffsetSolid,
    /// Offset a surface along its normal by a scalar distance
    /// `offset_surface(surface, distance)` (θ, task 4192). Uses the Skin
    /// (surface) mode of `BRepOffsetAPI_MakeOffsetShape`, distinct from
    /// `OffsetSolid`, which takes a solid, not a face. Produces a fresh Surface.
    /// Collapses to `Operation::ModifyOffsetSurface` (BRep kernel capability).
    OffsetSurface,
    /// Planar/spatial curve offset `offset_curve(curve, distance[, reference|direction])`
    /// (ι, task 4193). Produces a fresh Wire offset from the target curve by
    /// `distance`. The optional 3rd arg — a reference Surface or a direction
    /// Vector3 — is disambiguated at eval time on its `Value` variant. Collapses
    /// to `Operation::ModifyOffsetCurve` (BRep kernel capability).
    OffsetCurve,
}

impl ModifyKind {
    /// Every variant of this enum, as a fixed-size const array.
    ///
    /// This is the **single source of truth** for the set of `ModifyKind` variants.
    /// `VARIANT_COUNT` is derived from `ALL.len()`, so it cannot independently drift
    /// from this list.
    ///
    /// **Maintenance contract**: to add a new variant, extend this array (add the new
    /// element) and bump its explicit size annotation from `[Self; N]` to `[Self; N+1]`.
    /// Rust rejects any length mismatch at compile time, so the size annotation is itself
    /// an additional tripwire.  Once you bump the size, `VARIANT_COUNT` auto-updates, and
    /// `const _: () = assert!(CASES.len() == ModifyKind::VARIANT_COUNT, ...)` in
    /// `geometry_modify::single_geom_target_kinds()` fires at `cargo check`, forcing the
    /// matching `CASES` row to be added.
    const ALL: [Self; 10] = [
        Self::Fillet,
        Self::Chamfer,
        Self::ChamferAsymmetric,
        Self::Shell,
        Self::Draft,
        Self::Thicken,
        Self::ZoneSlab,
        Self::OffsetSolid,
        Self::OffsetSurface,
        Self::OffsetCurve,
    ];

    /// Count of variants — derived from `ALL.len()`, not hand-maintained.
    ///
    /// Cannot independently drift from `ALL` because it is `Self::ALL.len()`.  Consumer:
    /// `geometry_modify::single_geom_target_kinds()` uses `const _: () = assert!(CASES.len()
    /// == ModifyKind::VARIANT_COUNT, ...)` to lock `CASES` coverage at compile time.
    pub const VARIANT_COUNT: usize = Self::ALL.len();
}

impl std::fmt::Display for ModifyKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModifyKind::Fillet => f.write_str("fillet"),
            ModifyKind::Chamfer => f.write_str("chamfer"),
            ModifyKind::ChamferAsymmetric => f.write_str("chamfer_asymmetric"),
            ModifyKind::Shell => f.write_str("shell"),
            ModifyKind::Draft => f.write_str("draft"),
            ModifyKind::Thicken => f.write_str("thicken"),
            ModifyKind::ZoneSlab => f.write_str("zone_slab"),
            ModifyKind::OffsetSolid => f.write_str("offset_solid"),
            ModifyKind::OffsetSurface => f.write_str("offset_surface"),
            ModifyKind::OffsetCurve => f.write_str("offset_curve"),
        }
    }
}

/// Transform operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransformKind {
    Translate,
    Rotate,
    Scale,
    RotateAround,
    ApplyTransform,
    AffineApply,
    /// Per-axis (non-rigid) scale: `scale(geometry, factors: Vector3<Real>)`.
    /// Renders as "scale" (same surface name as uniform `Scale`) since the
    /// two are distinguished by arg shape, not by name, at the compiler's
    /// dispatch site.
    ScaleNonUniform,
}

impl TransformKind {
    /// Every variant of this enum, as a fixed-size const array.
    ///
    /// This is the **single source of truth** for the set of `TransformKind` variants.
    /// `VARIANT_COUNT` is derived from `ALL.len()`, so it cannot independently drift
    /// from this list.
    ///
    /// **Maintenance contract**: to add a new variant, extend this array and bump its
    /// explicit size annotation from `[Self; N]` to `[Self; N+1]`.  Rust rejects any
    /// length mismatch at compile time, so the size annotation is itself an additional
    /// tripwire.  Once you bump the size, `VARIANT_COUNT` auto-updates and the consumer
    /// lock named on it fires at `cargo check`, forcing the matching registry row.
    const ALL: [Self; 7] = [
        Self::Translate,
        Self::Rotate,
        Self::Scale,
        Self::RotateAround,
        Self::ApplyTransform,
        Self::AffineApply,
        Self::ScaleNonUniform,
    ];

    /// Count of variants — derived from `ALL.len()`, not hand-maintained.
    ///
    /// Consumer: `reify_eval::geometry_ops`'s `compile_geometry_op_registry_completeness`
    /// locks `ALL_TRANSFORM.len() == TransformKind::VARIANT_COUNT` at compile time.
    pub const VARIANT_COUNT: usize = Self::ALL.len();
}

impl std::fmt::Display for TransformKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransformKind::Translate => f.write_str("translate"),
            TransformKind::Rotate => f.write_str("rotate"),
            TransformKind::Scale => f.write_str("scale"),
            TransformKind::RotateAround => f.write_str("rotate_around"),
            TransformKind::ApplyTransform => f.write_str("apply_transform"),
            TransformKind::AffineApply => f.write_str("affine_apply"),
            TransformKind::ScaleNonUniform => f.write_str("scale"),
        }
    }
}

/// Pattern operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PatternKind {
    Linear,
    Circular,
    Mirror,
    Linear2D,
    Arbitrary,
}

impl PatternKind {
    /// Every variant of this enum, as a fixed-size const array.
    ///
    /// This is the **single source of truth** for the set of `PatternKind` variants.
    /// `VARIANT_COUNT` is derived from `ALL.len()`, so it cannot independently drift
    /// from this list.
    ///
    /// **Maintenance contract**: to add a new variant, extend this array and bump its
    /// explicit size annotation from `[Self; N]` to `[Self; N+1]`.  Rust rejects any
    /// length mismatch at compile time, so the size annotation is itself an additional
    /// tripwire.  Once you bump the size, `VARIANT_COUNT` auto-updates and the consumer
    /// lock named on it fires at `cargo check`, forcing the matching registry row.
    const ALL: [Self; 5] = [
        Self::Linear,
        Self::Circular,
        Self::Mirror,
        Self::Linear2D,
        Self::Arbitrary,
    ];

    /// Count of variants — derived from `ALL.len()`, not hand-maintained.
    ///
    /// Consumer: `reify_eval::geometry_ops`'s `compile_geometry_op_registry_completeness`
    /// locks `ALL_PATTERN.len() == PatternKind::VARIANT_COUNT` at compile time.
    pub const VARIANT_COUNT: usize = Self::ALL.len();
}

/// CONTRACT: these labels are USER-FACING, not variant nicknames.
///
/// `reify_eval::geometry_ops` interpolates this `Display` as the `kind_label`
/// of its Contract C diagnostics (`{kind_label}: 'spacing' argument expects
/// Length, got Int`), so each label MUST be the builtin name the `.ri` author
/// actually TYPED — the only token they can grep for. Rendering the internal
/// nickname instead (`linear` for `linear_pattern`) names a symbol that appears
/// nowhere in their source.
///
/// Non-compliant today, and user-reachable on this same surface: `Circular`,
/// `Arbitrary` — see #6874, which owns the flip, its call-site migration, and
/// deleting this sentence.
///
/// Pinned by `pattern_kind_display` below — change a label there and here
/// together, and migrate the call sites the change newly rejects (C6).
impl std::fmt::Display for PatternKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PatternKind::Linear => f.write_str("linear_pattern"),
            PatternKind::Circular => f.write_str("circular"),
            PatternKind::Mirror => f.write_str("mirror"),
            PatternKind::Linear2D => f.write_str("linear_pattern_2d"),
            PatternKind::Arbitrary => f.write_str("arbitrary"),
        }
    }
}

/// Sweep operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SweepKind {
    Loft,
    Extrude,
    Revolve,
    Sweep,
    /// Symmetric extrude: distance/2 each way from the profile.
    ExtrudeSymmetric,
    /// Infinite extrude: extrude to (semi-)infinity along an axis direction,
    /// yielding an UNBOUNDED solid.  direction ∈ {"positive","negative","both"}.
    ExtrudeInfinite,
    /// Sweep with an auxiliary guide wire for orientation control.
    SweepGuided,
    /// Loft through multiple sections with one or more guide wires.
    LoftGuided,
    /// Circular cross-section sweep along a path: `pipe(path, radius)`.
    /// Composed at the kernel layer as `make_pipe(make_circle_face(radius,
    /// 0.0), path)`.
    Pipe,
}

impl SweepKind {
    /// Every variant of this enum, as a fixed-size const array.
    ///
    /// This is the **single source of truth** for the set of `SweepKind` variants.
    /// `VARIANT_COUNT` is derived from `ALL.len()`, so it cannot independently drift
    /// from this list.
    ///
    /// **Maintenance contract**: to add a new variant, extend this array and bump its
    /// explicit size annotation from `[Self; N]` to `[Self; N+1]`.  Rust rejects any
    /// length mismatch at compile time, so the size annotation is itself an additional
    /// tripwire.  Once you bump the size, `VARIANT_COUNT` auto-updates and the consumer
    /// lock named on it fires at `cargo check`, forcing the matching registry row.
    const ALL: [Self; 9] = [
        Self::Loft,
        Self::Extrude,
        Self::Revolve,
        Self::Sweep,
        Self::ExtrudeSymmetric,
        Self::ExtrudeInfinite,
        Self::SweepGuided,
        Self::LoftGuided,
        Self::Pipe,
    ];

    /// Count of variants — derived from `ALL.len()`, not hand-maintained.
    ///
    /// Consumer: `reify_eval::geometry_ops`'s `compile_geometry_op_registry_completeness`
    /// locks `ALL_SWEEP.len() == SweepKind::VARIANT_COUNT` at compile time.  That lock
    /// caught a real hole on its first application: `ALL_SWEEP` omitted `ExtrudeInfinite`
    /// while `SWEEP_COMPILERS` registered it, so the loop below it never checked that row.
    pub const VARIANT_COUNT: usize = Self::ALL.len();
}

impl std::fmt::Display for SweepKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SweepKind::Loft => f.write_str("loft"),
            SweepKind::Extrude => f.write_str("extrude"),
            SweepKind::Revolve => f.write_str("revolve"),
            SweepKind::Sweep => f.write_str("sweep"),
            SweepKind::ExtrudeSymmetric => f.write_str("extrude_symmetric"),
            SweepKind::ExtrudeInfinite => f.write_str("extrude_infinite"),
            SweepKind::SweepGuided => f.write_str("sweep_guided"),
            SweepKind::LoftGuided => f.write_str("loft_guided"),
            SweepKind::Pipe => f.write_str("pipe"),
        }
    }
}

/// Curve construction operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CurveKind {
    LineSegment,
    Arc,
    Helix,
    InterpCurve,
    BezierCurve,
    NurbsCurve,
}

impl CurveKind {
    /// Every variant of this enum, as a fixed-size const array.
    ///
    /// This is the **single source of truth** for the set of `CurveKind` variants.
    /// `VARIANT_COUNT` is derived from `ALL.len()`, so it cannot independently drift
    /// from this list.
    ///
    /// **Maintenance contract**: to add a new variant, extend this array and bump its
    /// explicit size annotation from `[Self; N]` to `[Self; N+1]`.  Rust rejects any
    /// length mismatch at compile time, so the size annotation is itself an additional
    /// tripwire.  Once you bump the size, `VARIANT_COUNT` auto-updates and the consumer
    /// lock named on it fires at `cargo check`, forcing the matching registry row.
    const ALL: [Self; 6] = [
        Self::LineSegment,
        Self::Arc,
        Self::Helix,
        Self::InterpCurve,
        Self::BezierCurve,
        Self::NurbsCurve,
    ];

    /// Count of variants — derived from `ALL.len()`, not hand-maintained.
    ///
    /// Consumer: `reify_eval::geometry_ops`'s `compile_geometry_op_registry_completeness`
    /// locks `ALL_CURVE.len() == CurveKind::VARIANT_COUNT` at compile time.
    pub const VARIANT_COUNT: usize = Self::ALL.len();
}

impl std::fmt::Display for CurveKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CurveKind::LineSegment => f.write_str("line_segment"),
            CurveKind::Arc => f.write_str("arc"),
            CurveKind::Helix => f.write_str("helix"),
            CurveKind::InterpCurve => f.write_str("interp_curve"),
            CurveKind::BezierCurve => f.write_str("bezier_curve"),
            CurveKind::NurbsCurve => f.write_str("nurbs_curve"),
        }
    }
}

/// 2-D profile face kinds.
///
/// Each variant produces a planar closed face in the XY plane at z=0.
/// Used by [`CompiledGeometryOp::Profile`] and mapped to
/// [`reify_ir::GeometryOp::RectangleProfile`] / [`reify_ir::GeometryOp::CircleProfile`]
/// at eval time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileKind {
    /// Axis-aligned centred rectangle: `rectangle(width, height)`.
    Rectangle,
    /// Circle in the XY plane: `circle(radius)`.
    Circle,
    /// Closed planar polygon from flat coordinate pairs: `polygon(x1,y1, x2,y2, ...)`.
    Polygon,
    /// Ellipse in the XY plane: `ellipse(semi_major, semi_minor)`.
    Ellipse,
}

impl ProfileKind {
    /// Every variant of this enum, as a fixed-size const array.
    ///
    /// This is the **single source of truth** for the set of `ProfileKind` variants.
    /// `VARIANT_COUNT` is derived from `ALL.len()`, so it cannot independently drift
    /// from this list.
    ///
    /// **Maintenance contract**: to add a new variant, extend this array and bump its
    /// explicit size annotation from `[Self; N]` to `[Self; N+1]`.  Rust rejects any
    /// length mismatch at compile time, so the size annotation is itself an additional
    /// tripwire.  Once you bump the size, `VARIANT_COUNT` auto-updates and the consumer
    /// lock named on it fires at `cargo check`, forcing the matching registry row.
    const ALL: [Self; 4] = [Self::Rectangle, Self::Circle, Self::Polygon, Self::Ellipse];

    /// Count of variants — derived from `ALL.len()`, not hand-maintained.
    ///
    /// Consumer: `reify_eval::geometry_ops`'s `compile_geometry_op_registry_completeness`
    /// locks `ALL_PROFILE.len() == ProfileKind::VARIANT_COUNT` at compile time.
    pub const VARIANT_COUNT: usize = Self::ALL.len();
}

impl std::fmt::Display for ProfileKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileKind::Rectangle => f.write_str("rectangle"),
            ProfileKind::Circle => f.write_str("circle"),
            ProfileKind::Polygon => f.write_str("polygon"),
            ProfileKind::Ellipse => f.write_str("ellipse"),
        }
    }
}

/// Free-form surface kinds.
///
/// Each variant produces a non-planar, non-closed Surface-dimension BRep face.
/// Used by [`CompiledGeometryOp::Surface`] and mapped to the corresponding
/// `reify_ir::GeometryOp` variant at eval time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SurfaceKind {
    /// NURBS surface: `nurbs_surface(control_points, weights, u_knots, v_knots, u_degree, v_degree)`.
    Nurbs,
}

impl SurfaceKind {
    /// Every variant of this enum, as a fixed-size const array.
    ///
    /// This is the **single source of truth** for the set of `SurfaceKind` variants.
    /// `VARIANT_COUNT` is derived from `ALL.len()`, so it cannot independently drift
    /// from this list.
    ///
    /// **Maintenance contract**: to add a new variant, extend this array and bump its
    /// explicit size annotation from `[Self; N]` to `[Self; N+1]`.  Rust rejects any
    /// length mismatch at compile time, so the size annotation is itself an additional
    /// tripwire.  Once you bump the size, `VARIANT_COUNT` auto-updates and the consumer
    /// lock named on it fires at `cargo check`, forcing the matching registry row.
    const ALL: [Self; 1] = [Self::Nurbs];

    /// Count of variants — derived from `ALL.len()`, not hand-maintained.
    ///
    /// Consumer: `reify-eval/tests/compile_geometry_op_characterization.rs` locks
    /// `ALL_SURFACE.len() == SurfaceKind::VARIANT_COUNT` at compile time.  Surfaces have
    /// no `*_COMPILERS` fn-table (they dispatch by inline match), so that characterization
    /// table is the whole registry surface for this family.
    pub const VARIANT_COUNT: usize = Self::ALL.len();
}

impl std::fmt::Display for SurfaceKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SurfaceKind::Nurbs => f.write_str("nurbs_surface"),
        }
    }
}

/// Reference to a geometry result within a realization.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GeomRef {
    /// Result of a previous operation (by index in the operations list).
    Step(usize),
    /// A sub-component's geometry output.
    Sub(String),
    /// A geometry member of a `let`-constructed structure instance.
    InstanceMember(InstanceMemberRef),
}

/// A geometry member read from a `let`-constructed structure instance
/// (`c.body` for `let c = Cutter()`).
///
/// Produced by `geometry_operand` from `member_path::resolve_member_path`'s
/// value receiver; realized per instance by PRD uniform-member-access M3.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InstanceMemberRef {
    /// Binding path from the consuming entity to the instance: `["c"]` for
    /// `c.body`, `["k", "cutter"]` for `k.cutter.body`.
    pub instance_path: Vec<String>,
    /// The concrete structure that declares `member`.
    pub structure: String,
    pub member: String,
}

/// A compiled unit — the public output representation in `CompiledModule`.
#[derive(Debug, Clone)]
pub struct CompiledUnit {
    pub name: String,
    pub is_pub: bool,
    pub dimension: DimensionVector,
    pub factor: f64,
    pub offset: Option<f64>,
    pub content_hash: ContentHash,
}

/// A compiled type alias — the public output representation in `CompiledModule`.
///
/// Carries the raw `reify_ast::TypeExpr` body across the module boundary so that
/// parametric PRELUDE aliases (e.g. `Rate<Q: Dimension> = Q / Time`) can be
/// instantiated in downstream user modules at use-site substitution time.
/// This mirrors the `constraint_defs[].predicates: Vec<reify_ast::Expr>` precedent
/// (reify_ast types already cross the boundary) and introduces no new crate
/// dependency. `CompiledModule` has no serde, so this is in-memory struct-field
/// passing, not serialization.
#[derive(Debug, Clone)]
pub struct CompiledTypeAlias {
    pub name: String,
    /// The resolved type for non-parameterized aliases; `None` for parameterized aliases.
    pub resolved_type: Option<Type>,
    /// Type parameters for parameterized aliases (empty for simple aliases).
    pub type_params: Vec<reify_ir::TypeParam>,
    /// The original type expression body, carried across the module boundary for
    /// parameterized alias instantiation at use sites.  `None` for aliases that
    /// were constructed without a body (e.g. synthetic test fixtures).
    pub type_expr: Option<reify_ast::TypeExpr>,
    pub is_pub: bool,
    pub span: SourceSpan,
    pub content_hash: ContentHash,
}

/// A compiled parameter in a constraint definition.
///
/// Produced by `compile_constraint_def`; replaces the raw `reify_syntax::ParamDecl`
/// in the registry so entity scopes only see resolved data.
#[derive(Debug, Clone)]
pub struct CompiledConstraintParam {
    pub name: String,
    /// Original default expression, kept as AST so it can be substituted into the
    /// calling entity's scope at instantiation time.
    pub default: Option<reify_ast::Expr>,
    pub span: SourceSpan,
    /// Resolved declared parameter type, populated by `compile_constraint_def`
    /// via `resolve_type_expr_with_aliases`. `None` when the parameter has no
    /// type annotation or when type resolution fails (typo already diagnosed).
    /// `Type::Error` is NEVER stored here — use `None` instead, so
    /// `constraint_arg_type_conforms`'s anti-cascade guard (which checks for
    /// `is_error()`) is not triggered unnecessarily, and
    /// `type_compatible`'s `debug_assert!(!param_ty.is_error())` cannot fire.
    pub ty: Option<Type>,
}

/// A compiled constraint definition — produced once per `constraint def` declaration.
///
/// Removes the raw `reify_syntax::ConstraintDef` from `CompiledModule`, replacing it
/// with a struct whose fields are either fully resolved (annotations, params) or kept
/// as AST only where call-site context is required (predicates, param defaults).
#[derive(Debug, Clone)]
pub struct CompiledConstraintDef {
    pub name: String,
    /// `true` if declared with the `pub` modifier (exported to importing modules).
    pub is_pub: bool,
    /// Type parameters declared on this constraint def (e.g., `<T: Rigid>`).
    pub type_params: Vec<reify_ir::TypeParam>,
    /// Parameters of the constraint def, compiled from `ParamDecl`s.
    pub params: Vec<CompiledConstraintParam>,
    /// Predicates kept as AST: param substitution is call-site-local, and compilation
    /// requires the calling entity's scope. This keeps the public type boundary clean
    /// (no `reify_syntax::ConstraintDef` in `CompiledModule`) while deferring full lowering.
    pub predicates: Vec<reify_ast::Expr>,
    pub span: SourceSpan,
    pub content_hash: reify_core::ContentHash,
    /// Block-level pragmas from the parsed declaration.
    pub pragmas: Vec<reify_ast::Pragma>,
    /// Lowered annotations (validated at def-compile time).
    pub annotations: Vec<reify_ir::Annotation>,
    /// Cached `@optimized("target")` value extracted from `annotations` once at
    /// def-compile time so every instantiation can read it without re-scanning.
    pub annotations_optimized_target: Option<String>,
}

impl CompiledConstraintDef {
    /// Returns `true` if this constraint def is tagged with the `@test` annotation.
    pub fn is_test(&self) -> bool {
        reify_ir::annotation::has_test_annotation(&self.annotations)
    }
}

// ── Reflective-query type predicates (task-4137) ─────────────────────────────
//
// Single source of truth for geometric/material classification used by both
// compile_purpose (traits.rs) and expand_purpose_reflective_placeholders
// (engine_purposes.rs). Centralising here prevents the compiler/eval drift
// that caused 3× phantom-done (1638/1904/2199).

/// Returns `true` if `ty` is a *geometric* parameter type — a scalar whose
/// dimension vector is a **pure** power of Length (slot 0) and/or Angle
/// (slot 7).
///
/// "Pure" means *only* those two slots may be nonzero; compound physical
/// quantities that also carry a Mass or Time exponent are therefore excluded,
/// even though they have a nonzero Length or Angle factor:
///
/// | Type             | Slots           | Result  |
/// |------------------|-----------------|---------|
/// | Length (L¹)      | 0=1             | `true`  |
/// | Angle (A¹)       | 7=1             | `true`  |
/// | Area (L²)        | 0=2             | `true`  |
/// | Volume (L³)      | 0=3             | `true`  |
/// | Force (L·M·T⁻²)  | 0=1, 1=1, 2=-2 | `false` |
/// | Pressure         | 0=-1, 1=1, 2=-2 | `false` |
/// | Velocity (L·T⁻¹) | 0=1, 2=-1       | `false` |
/// | Angle·T⁻¹        | 2=-1, 7=1       | `false` |
/// | Dimensionless    | all zero         | `false` |
/// | `Type::dimensionless_scalar()`     | not a Scalar     | `false` |
pub fn is_geometric_param_type(ty: &Type) -> bool {
    if let Type::Scalar { dimension } = ty {
        // At least one of Length (slot 0) or Angle (slot 7) must be nonzero.
        let has_length_or_angle = !dimension.0[0].is_zero() || !dimension.0[7].is_zero();
        // All other slots must be zero: Mass=1, Time=2, Current=3,
        // Temperature=4, AmountOfSubstance=5, LuminousIntensity=6,
        // SolidAngle=8, Money=9. This exclusion rule rejects compound
        // quantities like Force, Pressure, Velocity, and Angular Velocity.
        let only_length_or_angle = [1usize, 2, 3, 4, 5, 6, 8, 9]
            .iter()
            .all(|&i| dimension.0[i].is_zero());
        has_length_or_angle && only_length_or_angle
    } else {
        false
    }
}

/// Canonical type name matched by [`is_material_param_type`].
///
/// **Limitation:** the predicate matches by exact name — module-qualified names,
/// renamed imports, and type aliases for Material are silently missed (no
/// diagnostic; `forall p in subject.material_params` vacuously yields an empty
/// collection). Centralised as a named constant so a future rename requires a
/// single-line update. See task-4137 design-decision for rationale.
pub const MATERIAL_TYPE_NAME: &str = "Material";

/// Returns `true` if `ty` is a *material* parameter type — i.e. a
/// `StructureRef(MATERIAL_TYPE_NAME)` (when the Material struct is in scope) or
/// `TraitObject(MATERIAL_TYPE_NAME)` (when Material is only a trait name).
///
/// Both forms are matched because `param m : Material` resolves to
/// `StructureRef("Material")` when a first-class Material struct is in scope
/// (type_resolution.rs:629) and to `TraitObject("Material")` when Material
/// exists only as a trait name.
pub fn is_material_param_type(ty: &Type) -> bool {
    matches!(ty, Type::StructureRef(n) | Type::TraitObject(n) if n == MATERIAL_TYPE_NAME)
}

#[cfg(test)]
mod kind_display_tests {
    //! Display-impl round-trip tests for op-kind enums.
    //!
    //! These strings are a user-facing contract — they appear in compiler
    //! diagnostics and are asserted on by `geometry_ops` /
    //! `geometry_error_handling` tests (`diagnostics[0].message.contains("box")`
    //! etc.). The exhaustive `match self` inside each `impl Display` is already
    //! compiler-enforced to cover every variant (Rust E0004), so these tests
    //! only need to pin the per-variant *string values*; a table-driven form
    //! keeps adding a new variant to a one-line row addition.
    use super::*;

    fn check<T: std::fmt::Display>(cases: &[(T, &str)]) {
        for (variant, expected) in cases {
            assert_eq!(format!("{}", variant), *expected);
        }
    }

    #[test]
    fn primitive_kind_display() {
        check(&[
            (PrimitiveKind::Box, "box"),
            (PrimitiveKind::Cylinder, "cylinder"),
            (PrimitiveKind::Sphere, "sphere"),
            (PrimitiveKind::Tube, "tube"),
            (PrimitiveKind::Cone, "cone"),
            (PrimitiveKind::Wedge, "wedge"),
            (PrimitiveKind::Torus, "torus"),
            (PrimitiveKind::HalfSpace, "half_space"),
        ]);
    }

    #[test]
    fn boolean_op_display() {
        check(&[
            (BooleanOp::Union, "union"),
            (BooleanOp::Difference, "difference"),
            (BooleanOp::Intersection, "intersection"),
        ]);
    }

    #[test]
    fn modify_kind_display() {
        check(&[
            (ModifyKind::Fillet, "fillet"),
            (ModifyKind::Chamfer, "chamfer"),
            (ModifyKind::ChamferAsymmetric, "chamfer_asymmetric"),
            (ModifyKind::Shell, "shell"),
            (ModifyKind::Draft, "draft"),
            (ModifyKind::Thicken, "thicken"),
            (ModifyKind::ZoneSlab, "zone_slab"),
            (ModifyKind::OffsetSolid, "offset_solid"),
            (ModifyKind::OffsetSurface, "offset_surface"),
            (ModifyKind::OffsetCurve, "offset_curve"),
        ]);
    }

    #[test]
    fn transform_kind_display() {
        check(&[
            (TransformKind::Translate, "translate"),
            (TransformKind::Rotate, "rotate"),
            (TransformKind::Scale, "scale"),
            (TransformKind::RotateAround, "rotate_around"),
            (TransformKind::ApplyTransform, "apply_transform"),
            (TransformKind::AffineApply, "affine_apply"),
            (TransformKind::ScaleNonUniform, "scale"),
        ]);
    }

    #[test]
    fn transform_kind_scale_non_uniform_display() {
        // The per-axis (non-rigid) scale overload's TransformKind renders as
        // "scale" — same surface name as uniform Scale (task 4167).
        assert_eq!(TransformKind::ScaleNonUniform.to_string(), "scale");
    }

    #[test]
    fn pattern_kind_display() {
        check(&[
            (PatternKind::Linear, "linear_pattern"),
            (PatternKind::Circular, "circular"),
            (PatternKind::Mirror, "mirror"),
            (PatternKind::Linear2D, "linear_pattern_2d"),
            (PatternKind::Arbitrary, "arbitrary"),
        ]);
    }

    #[test]
    fn sweep_kind_display() {
        check(&[
            (SweepKind::Loft, "loft"),
            (SweepKind::Extrude, "extrude"),
            (SweepKind::Revolve, "revolve"),
            (SweepKind::Sweep, "sweep"),
            (SweepKind::ExtrudeSymmetric, "extrude_symmetric"),
            (SweepKind::ExtrudeInfinite, "extrude_infinite"),
            (SweepKind::SweepGuided, "sweep_guided"),
            (SweepKind::LoftGuided, "loft_guided"),
            (SweepKind::Pipe, "pipe"),
        ]);
    }

    #[test]
    fn curve_kind_display() {
        check(&[
            (CurveKind::LineSegment, "line_segment"),
            (CurveKind::Arc, "arc"),
            (CurveKind::Helix, "helix"),
            (CurveKind::InterpCurve, "interp_curve"),
            (CurveKind::BezierCurve, "bezier_curve"),
            (CurveKind::NurbsCurve, "nurbs_curve"),
        ]);
    }
}

#[cfg(test)]
mod reflective_param_type_predicate_tests {
    //! Unit tests for `is_geometric_param_type` and `is_material_param_type`
    //! (task-4137 amendment).
    //!
    //! These tests pin the classification contract directly at the predicate
    //! boundary, independent of the parse/compile pipeline. They are the
    //! ground-truth complement to the integration tests in
    //! `purpose_compile_tests.rs` and `purpose_activation.rs`.
    use super::{MATERIAL_TYPE_NAME, is_geometric_param_type, is_material_param_type};
    use reify_core::{DimensionVector, Type};

    // ── is_geometric_param_type ───────────────────────────────────────────────

    /// Length (L¹), Angle (A¹), Area (L²), and Volume (L³) are all pure
    /// powers of Length and/or Angle — they must be included.
    #[test]
    fn geometric_includes_pure_length_angle_area_volume() {
        assert!(
            is_geometric_param_type(&Type::length()),
            "Length must be included"
        );
        assert!(
            is_geometric_param_type(&Type::angle()),
            "Angle must be included"
        );
        assert!(
            is_geometric_param_type(&Type::Scalar {
                dimension: DimensionVector::AREA
            }),
            "Area (L²) must be included"
        );
        assert!(
            is_geometric_param_type(&Type::Scalar {
                dimension: DimensionVector::VOLUME
            }),
            "Volume (L³) must be included"
        );
    }

    /// Force (L·M·T⁻²), Pressure (L⁻¹·M·T⁻²), and Angular Velocity (A·T⁻¹)
    /// all carry a Length or Angle factor but also have nonzero Mass or Time
    /// slots — they must be excluded.
    #[test]
    fn geometric_excludes_compound_dimensional_types() {
        assert!(
            !is_geometric_param_type(&Type::Scalar {
                dimension: DimensionVector::FORCE
            }),
            "Force (L·M·T⁻²) must be excluded (nonzero Mass and Time slots)"
        );
        assert!(
            !is_geometric_param_type(&Type::Scalar {
                dimension: DimensionVector::PRESSURE
            }),
            "Pressure (L⁻¹·M·T⁻²) must be excluded (nonzero Mass and Time slots)"
        );
        assert!(
            !is_geometric_param_type(&Type::Scalar {
                dimension: DimensionVector::ANGULAR_VELOCITY
            }),
            "Angular Velocity (A·T⁻¹) must be excluded (nonzero Time slot)"
        );
    }

    /// `Type::dimensionless_scalar()` and a dimensionless `Type::Scalar` must be excluded.
    #[test]
    fn geometric_excludes_dimensionless_and_real() {
        assert!(
            !is_geometric_param_type(&Type::dimensionless_scalar()),
            "Type::dimensionless_scalar() must be excluded"
        );
        assert!(
            !is_geometric_param_type(&Type::Scalar {
                dimension: DimensionVector::DIMENSIONLESS
            }),
            "Dimensionless Scalar must be excluded"
        );
    }

    /// Non-scalar types must be excluded.
    #[test]
    fn geometric_excludes_non_scalar_types() {
        assert!(
            !is_geometric_param_type(&Type::StructureRef("Widget".to_string())),
            "StructureRef must be excluded"
        );
        assert!(
            !is_geometric_param_type(&Type::Bool),
            "Type::Bool must be excluded"
        );
    }

    // ── is_material_param_type ────────────────────────────────────────────────

    /// Both `StructureRef("Material")` and `TraitObject("Material")` must match.
    /// The TraitObject arm fires when Material exists only as a trait name; this
    /// test is the primary regression lock for that arm.
    #[test]
    fn material_matches_struct_ref_and_trait_object() {
        assert!(
            is_material_param_type(&Type::StructureRef(MATERIAL_TYPE_NAME.to_string())),
            "StructureRef(\"Material\") must be included"
        );
        assert!(
            is_material_param_type(&Type::TraitObject(MATERIAL_TYPE_NAME.to_string())),
            "TraitObject(\"Material\") must be included — protects the second match arm"
        );
    }

    /// Non-Material types must be excluded.
    #[test]
    fn material_excludes_other_types() {
        assert!(
            !is_material_param_type(&Type::StructureRef("Steel".to_string())),
            "StructureRef(\"Steel\") must be excluded"
        );
        assert!(
            !is_material_param_type(&Type::TraitObject("Rigid".to_string())),
            "TraitObject(\"Rigid\") must be excluded"
        );
        assert!(
            !is_material_param_type(&Type::dimensionless_scalar()),
            "Type::dimensionless_scalar() must be excluded"
        );
        assert!(
            !is_material_param_type(&Type::length()),
            "Length must be excluded"
        );
    }
}

#[cfg(test)]
mod find_template_tests {
    use super::find_template;

    /// The None branch: passing an empty slice (or a slice where no name matches)
    /// must return None, not panic. This pins the contract that `find_template` is
    /// safe to call on any slice regardless of contents.
    #[test]
    fn missing_name_returns_none() {
        assert!(find_template(&[], "absent").is_none());
    }
}

#[cfg(test)]
mod guarded_decl_group_tests {
    //! Tests for `GuardedDeclArm` and `GuardedDeclGroup` structs (task 2372, step-1).
    //! RED until the structs are added in step-2.
    use super::*;
    use reify_ir::Value;

    #[test]
    fn guarded_decl_group_struct_carries_name_and_arms() {
        let arm0 = GuardedDeclArm {
            guard_expr: CompiledExpr::literal(Value::Bool(true), Type::Bool),
            guard_value_cell: ValueCellId::new("Bolt", "__guard_0"),
            arm_type: Type::StructureRef("HexHead".to_string()),
        };
        let arm1 = GuardedDeclArm {
            guard_expr: CompiledExpr::literal(Value::Bool(true), Type::Bool),
            guard_value_cell: ValueCellId::new("Bolt", "__guard_1"),
            arm_type: Type::StructureRef("SocketHead".to_string()),
        };
        let g = GuardedDeclGroup {
            name: "head".to_string(),
            arms: vec![arm0, arm1],
        };
        assert_eq!(g.name, "head");
        assert_eq!(g.arms.len(), 2);
        assert_eq!(
            g.arms[0].guard_value_cell,
            ValueCellId::new("Bolt", "__guard_0")
        );
        assert_eq!(
            g.arms[1].arm_type,
            Type::StructureRef("SocketHead".to_string())
        );
    }
}

#[cfg(test)]
mod auto_type_substitution_tests {
    //! Unit tests for `AutoTypeSubstitution` newtype (task 2898, step-1 RED).
    //! These tests will fail to compile until the newtype is defined in step-2.
    use super::AutoTypeSubstitution;

    /// `new` with unique param names constructs successfully; `as_slice` returns
    /// the pairs in the original insertion order (no reordering or deduplication).
    #[test]
    fn new_with_unique_pairs_succeeds_and_preserves_order() {
        let pairs = vec![
            ("T".to_string(), "ORingSeal".to_string()),
            ("U".to_string(), "BoltGrade".to_string()),
        ];
        let sub = AutoTypeSubstitution::new(pairs.clone());
        assert_eq!(sub.as_slice(), pairs.as_slice());
    }

    /// Duplicate param names must cause a panic — in BOTH debug and release builds.
    /// The test must NOT be gated with `#[cfg(debug_assertions)]` to pin that the
    /// constructor panics unconditionally.
    #[test]
    #[should_panic(expected = "param names must be unique")]
    fn new_with_duplicate_param_names_panics() {
        AutoTypeSubstitution::new(vec![
            ("T".to_string(), "A".to_string()),
            ("T".to_string(), "B".to_string()),
        ]);
    }

    /// `Default` produces an empty substitution (no pairs).
    #[test]
    fn default_is_empty() {
        let sub = AutoTypeSubstitution::default();
        assert!(sub.is_empty());
    }

    /// `into_inner` consumes the newtype and returns the underlying
    /// `Vec<(String, String)>` verbatim.
    #[test]
    fn into_inner_returns_underlying_vec() {
        let pairs = vec![("T".to_string(), "ORingSeal".to_string())];
        let sub = AutoTypeSubstitution::new(pairs.clone());
        let inner = sub.into_inner();
        assert_eq!(inner, pairs);
    }
}

#[cfg(test)]
mod monomorph_collision_tests {
    //! Unit tests for `monomorph_name_would_collide` (M-013 α, task 4431 step-9).
    //!
    //! The predicate is defined in step-10; these tests will fail to compile
    //! (RED) until the function is added.
    use super::{EntityKind, TopologyTemplate, Visibility, monomorph_name_would_collide};
    use reify_core::ContentHash;
    use std::collections::{HashMap, HashSet};

    /// Construct a minimal `TopologyTemplate` with the given name and all
    /// other fields empty / default.  The test only exercises name-based
    /// predicates, so a full-fidelity template is not required.
    fn minimal_template(name: &str) -> TopologyTemplate {
        TopologyTemplate {
            name: name.to_string(),
            doc: None,
            entity_kind: EntityKind::Structure,
            visibility: Visibility::Private,
            type_params: vec![],
            trait_bounds: vec![],
            value_cells: vec![],
            constraints: vec![],
            realizations: vec![],
            sub_components: vec![],
            relations: vec![],
            ports: vec![],
            connections: vec![],
            guarded_groups: vec![],
            structure_controlling: HashSet::new(),
            objective: None,
            meta: HashMap::new(),
            content_hash: ContentHash(0),
            is_recursive: false,
            annotations: vec![],
            pragmas: vec![],
            match_arm_groups: vec![],
            forall_templates: vec![],
            assoc_fns: vec![],
            assoc_types: vec![],
        }
    }

    /// Pins the defensive collision-guard predicate added in step-10:
    ///
    /// Case 1 — a template named `Bearing$GasketSeal` exists in the slice but
    /// is NOT in the `created` set → guard returns `true` (collision detected:
    /// a pre-existing non-α template would be overwritten).
    ///
    /// Case 2 — same name IS in the `created` set → returns `false` (it is one
    /// of α's own monomorphs, so no collision).
    ///
    /// Case 3 — the name does not exist in the slice at all → returns `false`
    /// (nothing to collide with).
    #[test]
    fn monomorph_name_collision_is_detected() {
        let templates = vec![minimal_template("Bearing$GasketSeal")];
        let empty: HashSet<String> = HashSet::new();

        // Case 1: template exists, NOT created by α → collision.
        assert!(
            monomorph_name_would_collide(&templates, &empty, "Bearing$GasketSeal"),
            "should detect collision when template exists and was not created by α"
        );

        // Case 2: template exists AND was created by α → no collision.
        let mut created = HashSet::new();
        created.insert("Bearing$GasketSeal".to_string());
        assert!(
            !monomorph_name_would_collide(&templates, &created, "Bearing$GasketSeal"),
            "should not report collision when template was created by α"
        );

        // Case 3: name does not appear in templates at all → no collision.
        assert!(
            !monomorph_name_would_collide(&templates, &empty, "Bearing$ORingSeal"),
            "should not report collision for a name absent from the template list"
        );
    }
}
