use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use reify_core::{DimensionVector, Type, ValueCellId};
use reify_ir::Value;

use crate::source_unit::{ExprMode, SourceUnitRecorder};
use crate::source_unit_tables::LOCAL_REFERENCE_ENTITY;
use crate::types::{CompiledAssocFnSig, GuardedDeclGroup, TopologyTemplate};
use crate::units::UnitRegistry;

// --- Compilation context ---

/// Per-arm child-template member map for a match-arm cluster (task 2373).
///
/// `(structure_name, member_types)` where `member_types[m] = T` for that
/// arm's child template. Tracked as a tuple so each entry preserves both
/// the arm's structure name (for diagnostics) and its member typing.
pub type ArmMemberMap = (String, BTreeMap<String, Type>);

/// External-scope cluster entry (task 2373): the cluster definition plus
/// its per-arm member maps in arm-order. Used to typecheck
/// `<sub>.<cluster>.<inner>` access from outside a sub's structure.
pub type SubClusterEntry = (GuardedDeclGroup, Vec<ArmMemberMap>);

/// One `obj.(Trait::fn)(…)` dispatch candidate: a trait instance assoc fn's signature
/// plus whether it is generic.
#[derive(Debug, Clone)]
pub struct AssocFnDispatchCandidate {
    sig: CompiledAssocFnSig,
    /// The sig was resolved against a non-empty type-param scope (fn-level ∪
    /// trait-level), even if the sig itself mentions none of those params.
    is_generic: bool,
}

impl AssocFnDispatchCandidate {
    /// `resolution_type_params` is the type-param scope `sig`'s types were resolved against.
    pub fn new(sig: CompiledAssocFnSig, resolution_type_params: &HashSet<String>) -> Self {
        let is_generic = !resolution_type_params.is_empty();
        let carries_param = |t: &Type| {
            reify_core::overload::type_carries_type_param(t)
                || reify_core::overload::type_carries_dim_param(t)
        };
        debug_assert!(
            is_generic
                || !sig
                    .params
                    .iter()
                    .chain([&sig.return_type])
                    .any(carries_param),
            "AssocFnDispatchCandidate invariant: a sig resolved with no type params in scope \
             carries no type/dim-param leaf; got {sig:?}"
        );
        Self { sig, is_generic }
    }

    pub fn sig(&self) -> &CompiledAssocFnSig {
        &self.sig
    }

    pub fn is_generic(&self) -> bool {
        self.is_generic
    }
}

/// Name scope: maps identifier names to (ValueCellId, Type, Option<guard_cell_id>)
/// within a structure. The guard cell ID tracks which guard (if any) protects this name.
#[doc(hidden)]
#[derive(Clone)]
pub struct CompilationScope<'u> {
    pub entity_name: String,
    pub names: HashMap<String, (ValueCellId, Type, Option<ValueCellId>)>,
    /// Names of ports declared in this structure, for member access disambiguation.
    pub port_names: HashSet<String>,
    /// Names of collection sub-components (sub name : List<T>), for count expression handling.
    pub collection_sub_names: HashSet<String>,
    /// Keyed sub-components (`sub name : Keyed<T> { "k" => {…} }`) → set of
    /// author-assigned keys (task 3931 γ).
    ///
    /// Keyed subs have `is_collection == false`, so they are ABSENT from
    /// `collection_sub_names`; this dedicated map is the gate for keyed
    /// `coll["key"]` access resolution (expr.rs) and supplies the compile-time
    /// key-membership check needed for the missing-key diagnostic. Populated in
    /// the entity.rs Sub pre-pass next to `collection_sub_names.insert`, gated on
    /// `!sub.keyed_members.is_empty()`. Mirrors the `collection_sub_names`
    /// precedent (a dedicated typed set rather than overloading `names`).
    pub keyed_sub_keys: HashMap<String, HashSet<String>>,
    /// Names of this structure's own geometry lets / Solid-params that lower to
    /// `RealizationDecl`s (and therefore have a `named_steps[name]` entry at eval
    /// time).
    ///
    /// Only top-level geometry lets and top-level Solid params are included —
    /// guarded-group lets and guarded Solid params are conservatively excluded.
    ///
    /// The exclusion is about `named_steps` REACHABILITY, not about emission.
    /// Guarded Solid params ARE emitted: `emit_guarded_geometry_realizations`
    /// (entity.rs) recurses into groups at any depth and pushes a
    /// `RealizationDecl` for each (measured — a two-level `where`/`else`
    /// fixture emits all four). What they do not get is a dependable
    /// `named_steps[name]` entry, because whether the realization runs depends
    /// on a guard that is only known at eval time; emitting `GeomRef::Sub(name)`
    /// for such a name would produce an unresolvable sub-ref whenever the arm is
    /// inactive. Guarded geometry LETS emit no realization at all — that is a
    /// separate, unimplemented feature.
    ///
    /// The arm-routing contract for those guarded realizations' synthesized
    /// constraints — and the two pre-existing properties of the guarded-
    /// constraint mechanism it matches — are documented on
    /// `emit_guarded_geometry_realizations` (entity.rs).
    ///
    /// Populated once in `compile_entity` before the geometry pass (while `scope`
    /// is still `let mut`); queried by the generic geometry-arg resolution loop in
    /// `geometry.rs` for the sibling-let pre-check. Mirrors the precedent set by
    /// `collection_sub_names` / `purpose_param_names` — a dedicated typed set for a
    /// category-specific lookup rather than overloading `names`.
    pub geometry_realization_names: HashSet<String>,
    /// Geometry-LIST let name → its statically-unrolled element expressions
    /// (task #5385), owned so no AST lifetime is threaded through the ~40
    /// `compile_geometry_call` call sites.
    ///
    /// A `let holes = generate(3, |i| cylinder(…))` lowers to N sibling
    /// `RealizationDecl`s rather than a value the ordinary expression compiler
    /// can see, so `holes.count` is constant-folded from `self[name].len()`
    /// instead of compiling to a `MethodCall` — see the fold in `expr.rs`'s
    /// `MemberAccess` name-directed pre-pass for why.
    ///
    /// Expanded exactly ONCE, in entity.rs pass 1, so the element-cap
    /// diagnostic fires once and all three consumers — the realization-emission
    /// loop, that `.count` fold, and the `union_all`/`intersection_all` list
    /// expansion — read the same elements. Exactly the names in
    /// `known_geometry_list_lets`.
    ///
    /// THE COUNT LIVES HERE AND NOWHERE ELSE (review esc-5385-7). A sibling
    /// name→count map was removed: it duplicated `self[name].len()` for the
    /// sole benefit of the `.count` fold, and entity.rs's own registration
    /// comment argues at length against exactly such a second count.
    ///
    /// `Rc` because `CompilationScope` is DEEP-CLONED per lambda body, per
    /// quantifier predicate and per match arm with payload binders (expr.rs),
    /// and a list may hold up to [`crate::geometry_list::GEOMETRY_LIST_MAX_ELEMENTS`]
    /// fully-owned geometry subtrees. Sharing makes every one of those clones —
    /// and both consumers' `.cloned()` — a refcount bump instead of a 256-subtree
    /// AST copy. The elements are never mutated after pass 1, so nothing needs
    /// `Rc::make_mut`.
    pub geometry_list_elements: HashMap<String, Rc<Vec<reify_ast::Expr>>>,
    /// Geometry-LIST let names that were REJECTED at classification time and
    /// already carry their own Error (task #5385).
    ///
    /// Two paths land here: an over-cap expansion, and
    /// `diagnose_unsupported_geometry_list` (a non-literal `generate` count, a
    /// mixed-kind list literal). Both leave a name that names no elements, so a
    /// later `union_all(<name>)` would otherwise emit a SECOND, unrelated Error
    /// pointing at the fold rather than at the real defect — the very cascade
    /// entity.rs's registration comment claims to avoid (review esc-5385-3).
    ///
    /// Disjoint from `geometry_list_elements` by construction: a let is either
    /// expanded into that map or rejected into this set, never both.
    pub geometry_list_rejected: HashSet<String>,
    /// THE canonical statement of the #5371 forward-reference rationale. Every
    /// other site that needs it points here rather than restating it.
    ///
    /// Names the enclosing MODULE declares that may appear as a call callee:
    /// its `fn` declarations (local + prelude) AND its structure names, whose
    /// constructors are called with the same syntax. Read by exactly one site —
    /// the terminal first-arg fallback in `expr.rs` — to tell "this name exists
    /// nowhere" from "this name is declared right here but is not resolvable
    /// from this body yet".
    ///
    /// # Why the fallback needs it
    ///
    /// The unified source-order pass in `phase_entities` compiles each `fn` body
    /// against the user fns so far plus the prelude (σ #8393), a table grown in
    /// source order, so a call to a
    /// later-declared sibling — or either half of a mutually-referential pair,
    /// which no reordering can fix — reaches the fallback with a name the module
    /// plainly declares. Entity bodies do not have that problem: their table
    /// holds every module fn from the start, as a signature stub until the
    /// unified pass reaches the fn (PRD stdlib-namespace D-8). Constructors are
    /// the mirror case — wherever no template registry is set (`phase_traits`'s static fn
    /// bodies, `compile_assoc_function`'s bodies), `Widget(w: 2mm)` is never
    /// claimed as a `StructureInstanceCtor` and falls through carrying a
    /// declared name (esc-5371-12).
    ///
    /// # What it does NOT do
    ///
    /// It binds NO values — an entry here does not put the name in `names` and
    /// cannot make a forward reference resolve. It only withholds a diagnostic.
    /// Forward references still do not resolve; that is the source-order pass's
    /// documented contract and #6014's business.
    ///
    /// # Shape
    ///
    /// ONE set rather than a fn set and a structure set, because the one reading
    /// site asks one question and never consults either half alone. The two
    /// INPUTS stay separate on `CompilationCtx`, where fn-ness and
    /// structure-ness genuinely differ; [`crate::functions::declared_callable_names`]
    /// merges them at that single consumer.
    ///
    /// `Option<&'u _>` rather than an owned set, mirroring `unit_registry` and
    /// `template_registry` below: the vocabulary is a module-level invariant
    /// built once per phase, and a scope only borrows it. `None` is the honest
    /// default for the entity and test scopes that need no such vocabulary, and
    /// keeps the per-function cost at zero.
    pub declared_callable_names: Option<&'u HashSet<String>>,
    /// Trait member index for qualified access validation: trait_name → set of member names.
    /// Populated from trait_registry in compile_entity.
    pub trait_members: HashMap<String, HashSet<String>>,
    /// Type-param → bound trait names for the entity being compiled.
    ///
    /// Populated in `compile_entity` from `structure.type_params`
    /// (`TypeParamDecl { name, bounds }`). Empty for entities that declare
    /// no type parameters.
    ///
    /// Used by the `Type::TypeParam` member-access branch in `expr.rs`
    /// (task 4596) to look up the bound trait(s) for a type-param receiver
    /// so the accessed member's static type can be resolved from the trait
    /// contract (not the candidate — the candidate is unknown at L2).
    pub type_param_bounds: HashMap<String, Vec<String>>,
    /// Trait → member name → declared type, for all traits in scope.
    ///
    /// Populated in `compile_entity` from the `trait_registry`, alongside the
    /// existing `trait_members` name-set. Carries only `RequirementKind::Param`
    /// and `RequirementKind::Let` entries (the value-bearing requirements);
    /// `Sub`, `Fn`, and `AssocType` requirements are excluded because they do
    /// not produce a scalar/dimensional value that constraint expressions can
    /// reference.
    ///
    /// Used by the `Type::TypeParam` member-access branch in `expr.rs`
    /// (task 4596) to resolve the member type from the bound trait's contract
    /// (the only statically-available type source when the receiver is still
    /// an un-resolved TypeParam).
    pub trait_member_types: HashMap<String, HashMap<String, Type>>,
    /// Trait → instance-assoc-fn name → its overloads' dispatch candidates
    /// (sig + genericity).
    ///
    /// Populated in `compile_entity` from the `trait_registry`, alongside
    /// `trait_members`. Carries only **instance** associated functions (those
    /// with a `self` receiver) — the dispatch targets of `obj.(Trait::fn)(…)`.
    /// Static (no-`self`) assoc fns are excluded (they dispatch via the
    /// `TraitStaticCall` path, whose fns are pre-registered in `phase_traits`).
    ///
    /// Used by the `ExprKind::TraitMethodCall` dispatch arm in `expr.rs` to
    /// resolve the correct overload and type the lowered `UserFunctionCall` from
    /// the RESOLVED candidate. The per-conformer `CompiledFunction` is not yet in
    /// `ctx.functions` at entity-body-compile time (it is injected by the
    /// post-entity registration pass), so the call site resolves via the trait
    /// contract threaded here. (Replaced `trait_assoc_fn_return_types:
    /// HashMap<String, HashMap<String, Type>>` in task ε #3943 to support
    /// intra-trait overloads and two-trait same-name disambiguation.)
    pub trait_assoc_fn_overloads:
        HashMap<String, HashMap<String, Vec<AssocFnDispatchCandidate>>>,
    /// Sub-component type map: sub_name → structure_name.
    /// Used to resolve instance qualified access (sub.(Trait::member)).
    pub sub_component_types: HashMap<String, String>,
    /// Trait bounds per structure name: structure_name → [trait_names].
    /// Used to verify a sub-component implements a given trait.
    pub sub_structure_traits: HashMap<String, Vec<String>>,
    /// Per-known-sub structure → the set of `(declaring_trait, fn_name)` instance
    /// associated functions the conformer actually provides — i.e. the exact keys
    /// of its compiled `TopologyTemplate.assoc_fns` table (task 3941 ζ).
    ///
    /// Populated in the entity.rs Sub pre-pass from the child template's
    /// `assoc_fns`, mirroring `sub_structure_traits` / `sub_member_types`. The
    /// `ExprKind::TraitMethodCall` dispatch arm consults it to verify the receiver's
    /// conformer genuinely provides `(trait, method)` BEFORE lowering to the
    /// per-conformer symbol `instance_assoc_fn_symbol(conformer, trait, method)`.
    /// Without this gate, `obj.(Trait::m)()` on a structure that does NOT conform to
    /// `Trait` (even though `Trait::m` exists globally) would lower to a symbol the
    /// post-entity registration never emits and silently evaluate to `Value::Undef`
    /// (reviewer amendment, robustness).
    ///
    /// Keyed by the **declaring trait** recorded in `CompiledAssocFn.trait_name`
    /// (which the conformance checker resolves across the refinement chain), so a
    /// refinement-inherited fn `obj.(Parent::m)()` validates correctly — unlike the
    /// direct-only `sub_structure_traits` bound list.
    pub sub_assoc_fn_keys: HashMap<String, std::collections::HashSet<(String, String)>>,
    /// Meta block entries for the current entity: key → value.
    pub meta_entries: HashMap<String, String>,
    /// Whether the entity declared a `meta { }` block (even if empty).
    pub has_meta_block: bool,
    /// Reference to the active unit registry.
    /// Set by compile_entity/compile_purpose. None for scopes that don't need it (functions, fields).
    pub unit_registry: Option<&'u UnitRegistry>,
    /// The name → `TopologyTemplate` view this scope's structure lookups read.
    ///
    /// It decides whether `Foo(..)` lowers as a structure constructor
    /// (`StructureInstanceCtor`, plus the ctor-vs-fn gate on `auto` args) and
    /// which members a `StructureRef` receiver has: the "has no member" check,
    /// member-type resolution, `member_path`, the `priv` port-member gate and
    /// connect-param lookup. Each writer passes its own view:
    ///
    /// * entity scopes (`compile_entity`) and free-fn bodies
    ///   (`SourceOrderFnEnv::compile_function_decl`) get the prelude ctor view
    ///   (`name_env::prelude_ctor_view`) overlaid by the module's templates
    ///   declared above them, of every kind, occurrences included
    ///   (`name_env::overlay_local_templates`);
    /// * the free-fn param-default probe (`phase_fn_param_defaults`) and the
    ///   ambient-default `<file>` scope (`collect_ambient_defaults`) get the
    ///   prelude ctor view alone;
    /// * purpose scopes (`compile_purpose`) get every template of the module
    ///   and no prelude template. This one is NOT the ctor view.
    ///
    /// `None` in every scope no writer configures, such as trait-static fn
    /// bodies (`register_trait_static_fns` passes `functions::compile_function`
    /// no registry), assoc-fn, joint and field scopes. Every lookup misses
    /// there: `Foo(..)` is not lowered as a constructor and member accesses on
    /// a `StructureRef` receiver go unchecked.
    pub template_registry: Option<&'u HashMap<String, &'u TopologyTemplate>>,
    /// Module-local ctor-view names whose template this scope cannot use
    /// (task #5494, PRD stdlib-namespace D-8).
    ///
    /// Using one — by constructor or by member access — draws
    /// `StructureDeclaredAfterFunction` through `expr.rs`'s
    /// `later_declared_structure_error` rather than silently degrading (a
    /// generic call, the permissive member fallback, or a same-named prelude
    /// template). Its two writers fill it differently:
    ///
    /// * the unified source-order pass
    ///   (`SourceOrderFnEnv::compile_function_decl`) sets the module's
    ///   `structure def`s declared BELOW the fn — occurrences deliberately
    ///   excluded. This is where the error reaches the user;
    /// * the early-default probe (`phase_fn_param_defaults`) sets EVERY local
    ///   ctor-view name ([`crate::compile_builder::ctx::CompilationCtx::local_entity_names`]),
    ///   because its ctor view holds no local template. It discards those
    ///   diagnostics and reads the code only as "these defaults need a local
    ///   template".
    ///
    /// Only free-fn scopes set this. Entity scopes leave it `None`
    /// (`compile_entity` reports forward entity references its own way), and so
    /// do trait-static and assoc-fn scopes (#5371's documented ruling).
    pub unavailable_local_template_names: Option<&'u HashSet<String>>,
    /// The same-module fn overloads whose param defaults are not yet compiled,
    /// because a default uses a same-module structure (task #5494, PRD
    /// stdlib-namespace D-8; `functions::FnParamDefaults::NeedLocalTemplates`),
    /// among the stubs of the table this scope resolves calls against.
    ///
    /// A call that omits such a default, resolved against a table holding the
    /// overload's signature stub, cannot pad. `expr.rs`'s `pending_default_error`
    /// reports it as `FnDefaultNotYetAvailable` rather than a bare
    /// `NoMatchingOverload`. `None` where the table never holds such a stub.
    pub(crate) fns_with_pending_defaults: Option<&'u crate::call_table::PendingDefaults>,
    /// Whether this scope is an entity (structure or occurrence) scope where `self` is valid.
    /// False for function and purpose scopes, where `self` must produce an "unresolved name" error.
    pub is_entity_scope: bool,
    /// Member types for all sub-components: sub_name → { member_name → Type }.
    /// Populated for both collection and non-collection subs to resolve self.sub.member
    /// chains and instance qualified access.
    /// Inner map is BTreeMap so iteration order is lexicographic — this makes bare
    /// collection-sub identifier resolution (expr.rs: members.iter().next()) deterministic.
    pub sub_member_types: HashMap<String, BTreeMap<String, Type>>,
    /// Named realizations (geometry-producing members lowered as `RealizationDecl`s)
    /// per sub-component: sub_name → set of realization names.
    ///
    /// Geometry-typed params (`param x : Solid = <geom>`) and geometry lets
    /// (`let x = box(...)`) are both lowered as `RealizationDecl`s and therefore
    /// never appear in `value_cells` — so `sub_member_types[sub][member]` returns
    /// `None` for them, triggering the "unknown member" fallback.
    ///
    /// This side-map lets `expr.rs` distinguish "the member genuinely does not
    /// exist" from "the member is a realization on the child template, but
    /// cross-sub geometry access is not yet supported in v0.1".  When the lookup
    /// in `sub_member_types` misses but `sub_realization_names[sub]` contains the
    /// member name, `expr.rs` emits the specific cross-sub geometry diagnostic via
    /// `make_poison_literal` rather than the generic "unknown member" fallback.
    ///
    /// `BTreeSet` (not `HashSet`) for deterministic iteration, mirroring the
    /// precedent of `sub_member_types`' inner `BTreeMap`.
    pub sub_realization_names: HashMap<String, BTreeSet<String>>,
    /// Declared port directions per sub-component: sub_name → { port_name →
    /// direction }.
    ///
    /// A fifth sibling of `sub_member_types` / `sub_realization_names`,
    /// populated at both Sub pre-pass sites (plain subs and match-arm subs)
    /// from the same resolved child template those maps use, so it inherits
    /// that resolution's module-first/prelude-fallback rule and its `Keyed<T>`
    /// element unwrapping for free.
    ///
    /// Read by `connect.rs` so that a DOTTED connect endpoint (`e1.p`) can be
    /// direction-checked against the child's declaration. Before this map
    /// existed, `compile_connection` could only see the own entity's ports, so
    /// every dotted endpoint was silently unchecked (task #7175).
    ///
    /// ABSENCE CONTRACT: a missing sub key, or a missing port key within a
    /// present sub, means "this port's declaration is not resolvable at this
    /// point in the compile". Three causes, all silent by design: the child
    /// structure is declared later in the module (task #7374); the named member
    /// is not a port at all (a name the child declares as nothing at all is
    /// diagnosed separately via `sub_declared_member_names`); or the sub is a
    /// match-arm cluster whose arms disagree about that port's direction, which
    /// `cluster_port_directions` (entity.rs) folds out rather than answering
    /// with one arbitrary arm. A miss does NOT mean the direction is `Bidi` —
    /// consumers must treat it as "unknown" and decline to check, never as a
    /// default direction.
    ///
    /// `BTreeMap` inner for deterministic iteration, matching the
    /// `sub_member_types` precedent.
    pub sub_port_directions: HashMap<String, BTreeMap<String, reify_core::PortDirection>>,
    /// Every member name a sub's resolved child template declares (see
    /// `declared_member_names_from_template`): sub_name → names. Populated
    /// beside `sub_port_directions` in the Sub pre-pass and read by
    /// `connect.rs` to tell a dotted endpoint naming NOTHING (#7880) from one
    /// naming a non-port member.
    ///
    /// ABSENCE CONTRACT: a missing key means the child is not resolvable here,
    /// so do not check — a child declared later (#7374), a sub typed by a
    /// trait or type param, or a match-arm cluster with an unresolvable or
    /// non-`sub` arm. A present key is the COMPLETE set; for a match-arm
    /// cluster, the union over its arms (`cluster_declared_member_names`).
    ///
    /// Complete over what the child template RECORDS, which can fall short of
    /// its source: a `port` inside the child's `where { }` block is dropped by
    /// `compile_guarded_members` without a diagnostic, so an endpoint naming it
    /// reads as undefined here.
    pub sub_declared_member_names: HashMap<String, BTreeSet<String>>,
    /// Whether the current structure has at least one geometry-producing let binding
    /// (e.g., `let shape = box(...)`). Used to gate @face/@edge selectors at compile time.
    pub has_geometry: bool,
    /// Names of purpose params registered in this scope (task-2181 β, contract C1).
    ///
    /// Isolated from `names` so that future let-bindings in purpose bodies (task δ)
    /// cannot masquerade as purpose params in the `purpose_param_root` lookup.
    /// Mirrors the precedent of `port_names`/`collection_sub_names` (dedicated typed
    /// sets for category-specific lookups rather than overloading `names`).
    ///
    /// Only populated by `compile_purpose` via `register_purpose_param`; queried
    /// by `purpose_param_root` from the purpose-subject member-ref arm in `expr.rs`.
    pub purpose_param_names: HashSet<String>,
    /// Match-arm clusters keyed by their shared logical name (task 2372).
    ///
    /// Deliberately separate from `names` so that outside-match collision
    /// diagnostics (task 2375) cannot misfire on cluster members registered
    /// here — collisions are detected at pre-pass time and suppress the cluster
    /// before it ever reaches this map.
    /// Populated by `register_match_arm_group`; queried by `resolve_match_arm_group`.
    ///
    /// `BTreeMap` (not `HashMap`) so that iteration over the collected
    /// `TopologyTemplate::match_arm_groups` is deterministic across compiles —
    /// snapshot tests, JSON serialization, and downstream union typing (task
    /// 2373) all depend on a stable order. Mirrors the precedent set by
    /// `meta_entries` hashing (entity.rs ~line 1656) which sorts keys for the
    /// same reason.
    pub match_arm_groups: BTreeMap<String, GuardedDeclGroup>,
    /// Per-arm member-type maps for match-arm clusters (task 2373).
    ///
    /// Keyed by group logical name; the inner Vec is in arm-order (matches
    /// `match_arm_groups[name].arms`). Each entry is `(structure_name,
    /// member_types)` where `member_types[m] = T` for the arm's child
    /// template.
    ///
    /// Used by `expr.rs` to type-check nested `self.<cluster>.<inner>`
    /// access on a per-arm basis: the merged `sub_member_types[group]` map
    /// only retains the last arm's members (last write wins), so per-arm
    /// differentiation requires this parallel map.
    ///
    /// Populated in `compile_match_arm_decl_group` (entity.rs) on the success
    /// path, atomically with `register_match_arm_group` — the producer-side
    /// invariant `match_arm_groups.keys() == match_arm_group_arm_member_types.keys()`
    /// is enforced by an unconditional `assert!` in `compile_entity` (task 2872).
    pub match_arm_group_arm_member_types: HashMap<String, Vec<ArmMemberMap>>,
    /// External-scope match-arm clusters declared on each sub's child
    /// structure (task 2373).
    ///
    /// Keyed by sub name (e.g. `bolt`); the value is a list of
    /// `(GuardedDeclGroup, per_arm_member_maps)` for each cluster on that
    /// sub's child template. The per-arm member maps are
    /// `(structure_name, member_types)` in arm-order, mirroring
    /// `match_arm_group_arm_member_types`.
    ///
    /// Used by `expr.rs` to type-check `<sub>.<cluster>` (synthetic Union)
    /// and `<sub>.<cluster>.<inner>` (common-field lookup, missing-arm
    /// diagnostics) from outside the sub's structure. Populated in the
    /// entity.rs Sub pre-pass.
    pub sub_match_arm_groups: HashMap<String, Vec<SubClusterEntry>>,
    /// Which compile expressions get in this scope. `Existing` from [`Self::new`];
    /// only `source_unit::compile_source_unit` sets the source-unit mode, and
    /// every scope derived from it by a clone inherits it.
    pub(crate) expr_mode: ExprMode<'u>,
}

impl<'u> CompilationScope<'u> {
    pub fn new(entity_name: &str) -> Self {
        CompilationScope {
            entity_name: entity_name.to_string(),
            names: HashMap::new(),
            port_names: HashSet::new(),
            collection_sub_names: HashSet::new(),
            keyed_sub_keys: HashMap::new(),
            geometry_realization_names: HashSet::new(),
            geometry_list_elements: HashMap::new(),
            geometry_list_rejected: HashSet::new(),
            declared_callable_names: None,
            trait_members: HashMap::new(),
            type_param_bounds: HashMap::new(),
            trait_member_types: HashMap::new(),
            trait_assoc_fn_overloads: HashMap::new(),
            sub_component_types: HashMap::new(),
            sub_structure_traits: HashMap::new(),
            sub_assoc_fn_keys: HashMap::new(),
            meta_entries: HashMap::new(),
            has_meta_block: false,
            unit_registry: None,
            template_registry: None,
            unavailable_local_template_names: None,
            fns_with_pending_defaults: None,
            is_entity_scope: false,
            sub_member_types: HashMap::new(),
            sub_realization_names: HashMap::new(),
            sub_port_directions: HashMap::new(),
            sub_declared_member_names: HashMap::new(),
            has_geometry: false,
            match_arm_groups: BTreeMap::new(),
            match_arm_group_arm_member_types: HashMap::new(),
            sub_match_arm_groups: HashMap::new(),
            purpose_param_names: HashSet::new(),
            expr_mode: ExprMode::Existing,
        }
    }

    /// The unit being compiled, in the source-unit mode.
    pub(crate) fn source_unit(&self) -> Option<&'u SourceUnitRecorder<'u>> {
        match self.expr_mode {
            ExprMode::Existing => None,
            ExprMode::SourceUnit(recorder) => Some(recorder),
        }
    }

    /// The entity a lambda's, quantifier's or match arm's binder is minted
    /// under: the definition's name in the existing compile, and in the
    /// source-unit mode a stamp that names no definition, so equal text gives
    /// equal binders. Either way it differs from `entity_name` once prefixed,
    /// which is how a binder is told from a member.
    pub(crate) fn binder_stamp(&self) -> &str {
        match self.expr_mode {
            ExprMode::Existing => &self.entity_name,
            ExprMode::SourceUnit(_) => LOCAL_REFERENCE_ENTITY,
        }
    }

    /// Set the unit registry reference for this scope.
    pub fn set_unit_registry(&mut self, registry: &'u UnitRegistry) {
        self.unit_registry = Some(registry);
    }

    /// Set [`Self::template_registry`].
    pub fn set_template_registry(
        &mut self,
        registry: &'u HashMap<String, &'u TopologyTemplate>,
    ) {
        self.template_registry = Some(registry);
    }

    /// Set [`Self::unavailable_local_template_names`] (task #5494). Mirrors
    /// `set_template_registry`; called from `functions::FnCompileEnv::scope`
    /// for the param-default and body scopes of a free fn.
    pub(crate) fn set_unavailable_local_template_names(&mut self, names: &'u HashSet<String>) {
        self.unavailable_local_template_names = Some(names);
    }

    /// Tell this scope which stubs of `calls`' table cannot pad yet
    /// ([`Self::fns_with_pending_defaults`]).
    pub(crate) fn mark_pending_stubs(&mut self, calls: crate::call_table::CallTable<'u>) {
        self.fns_with_pending_defaults = calls.fns_with_pending_defaults;
    }

    /// Register an identifier as a purpose param in this scope (task-2181 β, contract C1).
    ///
    /// Call once per param from `compile_purpose`'s param loop, right after
    /// `scope.register(&param.name, Type::StructureRef(...))`. This populates
    /// `purpose_param_names` so `purpose_param_root` can distinguish purpose params
    /// from future let-bindings (task δ) without changing the general `names` map.
    pub fn register_purpose_param(&mut self, name: &str) {
        self.purpose_param_names.insert(name.to_string());
    }

    /// Return the param name if `ident` is a registered purpose param, else `None` (task-2181 β).
    ///
    /// Used by `expr.rs`'s purpose-subject member-ref arm to obtain the `param_root` for the
    /// per-param entity stamp `format!("{}::{}", purpose_name, param_root)`. Returns `None`
    /// for any identifier that was not explicitly registered via `register_purpose_param`, which
    /// forward-guards against future let-bindings in purpose bodies (task δ) accidentally
    /// triggering the per-param stamp arm.
    pub fn purpose_param_root(&self, ident: &str) -> Option<&str> {
        self.purpose_param_names.get(ident).map(|s| s.as_str())
    }

    /// Look up a unit by name, applying factor and offset.
    /// Returns None if the unit is not in the registry.
    pub fn lookup_unit_in_registry(
        &self,
        value: f64,
        unit: &str,
    ) -> Option<(Value, DimensionVector)> {
        self.unit_registry?.lookup(unit).map(|entry| {
            let si_value = value * entry.factor + entry.offset.unwrap_or(0.0);
            (
                Value::Scalar {
                    si_value,
                    dimension: entry.dimension,
                },
                entry.dimension,
            )
        })
    }

    pub fn register(&mut self, name: &str, ty: Type) {
        let id = ValueCellId::new(&self.entity_name, name);
        self.names.insert(name.to_string(), (id, ty, None));
    }

    pub fn register_guarded(&mut self, name: &str, ty: Type, guard: ValueCellId) {
        let id = ValueCellId::new(&self.entity_name, name);
        self.names.insert(name.to_string(), (id, ty, Some(guard)));
    }

    /// Insert `name → (id, ty, None)` only if `name` is not already registered.
    ///
    /// Returns `None` if the entry was inserted (vacant), or `Some(ty)` handing
    /// back the rejected type if the name was already registered (occupied) —
    /// callers can log the ignored type on conflict without paying for a clone on
    /// the hot insertion path. Unlike `register`, this method is guaranteed never
    /// to overwrite an existing registration.
    pub fn register_if_absent(&mut self, name: &str, ty: Type) -> Option<Type> {
        use std::collections::hash_map::Entry;
        match self.names.entry(name.to_string()) {
            Entry::Vacant(e) => {
                let id = ValueCellId::new(&self.entity_name, name);
                e.insert((id, ty, None));
                None
            }
            Entry::Occupied(_) => Some(ty),
        }
    }

    pub fn resolve(&self, name: &str) -> Option<(&ValueCellId, &Type)> {
        self.names.get(name).map(|(id, ty, _)| (id, ty))
    }

    /// The guard cell a name was registered under, if it is a guarded member.
    ///
    /// Reads the THIRD slot of the `names` entry, which `resolve` above reads
    /// the first two of and discards. No new state: `register_guarded` records
    /// the guard cell there already, from `compile_block_guard`'s sweep over a
    /// group's `members` / `else_members` (guards.rs). For a NESTED group's
    /// member this yields that group's OWN inner guard cell, because each
    /// group registers only its own two member vecs.
    ///
    /// `None` for an unguarded name (registered via `register` /
    /// `register_if_absent`) and for a name that is not in scope at all.
    pub fn resolve_guard(&self, name: &str) -> Option<&ValueCellId> {
        self.names
            .get(name)
            .and_then(|(_, _, guard)| guard.as_ref())
    }

    /// True iff `name` still names THIS entity's geometry-LIST let — i.e. it has
    /// not been shadowed by a binder introduced in a derived scope (task #5385).
    ///
    /// `geometry_list_elements` is populated exactly once,
    /// in entity.rs pass 1, and is then inherited VERBATIM by every derived
    /// scope: `expr.rs` clones `scope` for a lambda body, for a quantifier
    /// predicate, and for a `match` arm carrying `VariantBind` payload binders.
    /// Each of those registers its binder in `names` ONLY, leaving the inherited
    /// geometry-list map intact — so a bare-name lookup in that map resolves a
    /// SHADOWING binder to the outer let's data, yielding a silently-wrong
    /// compile-time constant (`holes.count` folded to the outer length, or
    /// `union_all(holes)` expanded over the outer let's elements). Every
    /// geometry-list-keyed lookup must therefore be gated on this predicate.
    ///
    /// The entity comparison is the discriminator. The let itself is registered
    /// through [`Self::register`], which mints `ValueCellId::new(&self.entity_name,
    /// name)`; each derived binder is minted against a freshly generated entity
    /// (`$lambdaN.<entity>`, `$quantN.<entity>`, `$matcharmN.<entity>`), and
    /// `entity_name` is deliberately NOT rewritten when the scope is cloned. So
    /// `id.entity == self.entity_name` holds for the declaring let and fails for
    /// every shadowing binder.
    ///
    /// The `List<Geometry>` type check is a second, independent belt: entity.rs
    /// pass 1 registers a geometry-list let at exactly that type, so a name that
    /// resolves to anything else was never the let this map is keyed on.
    pub(crate) fn geometry_list_binding_is_live(&self, name: &str) -> bool {
        match self.resolve(name) {
            Some((id, Type::List(elem))) => {
                **elem == Type::Geometry && id.entity == self.entity_name
            }
            _ => false,
        }
    }

    /// True iff `name` is a geometry-LIST let this entity already rejected with
    /// its own Error, and has not since been shadowed (task #5385).
    ///
    /// Callers use this to stay SILENT rather than pile a second diagnostic on
    /// a let the user has already been told about.
    ///
    /// BOTH rejection paths register the name as `List<Geometry>`, so a rejected
    /// name always resolves. `compile_entity`'s pass 1 registers at that type
    /// FIRST and only then attempts `expand_geometry_list_elements`, so the
    /// over-cap path inherits that registration; the
    /// `diagnose_unsupported_geometry_list` path registers explicitly, for the
    /// stated reason that downstream reads should type-check rather than
    /// cascade a second, unrelated diagnostic. "Routes the let out" therefore
    /// means out of LOWERING — no value cell, no realizations — never out of
    /// scope.
    ///
    /// Rejection alone is consequently not sufficient: a rejected name must
    /// ALSO still be live, i.e. pass the same entity-stamp check
    /// [`Self::geometry_list_binding_is_live`] applies, so a lambda param that
    /// happens to reuse a rejected name gets ordinary treatment.
    pub(crate) fn geometry_list_was_rejected(&self, name: &str) -> bool {
        self.geometry_list_rejected.contains(name) && self.geometry_list_binding_is_live(name)
    }

    /// Register a match-arm `GuardedDeclGroup` under its logical name.
    ///
    /// Stored in `match_arm_groups` — deliberately separate from `names` so that
    /// outside-match collision diagnostics (task 2375) cannot misfire on cluster
    /// members; the cluster-isolation invariant prevents collisions with
    /// outside-of-match decls from surfacing as cluster-internal duplicates.
    ///
    /// Callers must never register the same `name` twice. In practice,
    /// `compile_match_arm_decl_group` (entity.rs) emits a
    /// "duplicate match-arm cluster name" diagnostic and returns early before
    /// reaching this call for a second cluster with the same name. The
    /// `debug_assert!` below is a defensive backstop: it will fire loudly in
    /// debug builds if a future refactor bypasses that early return.
    pub fn register_match_arm_group(&mut self, name: &str, group: GuardedDeclGroup) {
        debug_assert!(
            !self.match_arm_groups.contains_key(name),
            "duplicate cluster registration for '{}'",
            name
        );
        self.match_arm_groups.insert(name.to_string(), group);
    }

    /// Look up a match-arm cluster by its logical name.
    ///
    /// Returns `None` if no cluster has been registered under `name`. This never
    /// consults `self.names`, preserving the separation-from-`names` invariant.
    pub fn resolve_match_arm_group(&self, name: &str) -> Option<&GuardedDeclGroup> {
        self.match_arm_groups.get(name)
    }

    /// Returns `true` when `self.<sub_name>.<member>` should lower to a
    /// cross-sub geometry handle on the compile side.
    ///
    /// The predicate is `has_realization || forward_declared` where:
    /// * `has_realization` — `sub_realization_names[sub_name]` contains `member`.
    /// * `forward_declared` — the sub is registered in `sub_component_types`
    ///   but its `sub_member_types` entry has not yet been populated (parent
    ///   template compiled before child template; see the forward-declared
    ///   optimism rationale in `try_resolve_cross_sub_geometry_value_ref` and
    ///   `try_resolve_cross_sub_geom_ref`).
    ///
    /// Centralizes the predicate so the two compile-side call sites cannot
    /// drift apart:
    /// * `expr.rs::try_resolve_cross_sub_geometry_value_ref` — value-ref
    ///   `CompiledExpr` for `self.<sub>.<member>` in expression position.
    /// * `geometry.rs::try_resolve_cross_sub_geom_ref` — `GeomRef::Sub` for
    ///   the same access in geometry-arg position.
    ///
    /// The eval-side handshake (`engine_build.rs` populating
    /// `named_steps["<sub>.<member>"]`) and the unresolvable-handle diagnostic
    /// (`geometry_ops.rs::resolve_geom_ref`) are unchanged; only the source
    /// of the compile-side decision is consolidated.
    pub(crate) fn sub_member_is_cross_sub_geometry_or_forward_declared(
        &self,
        sub_name: &str,
        member: &str,
    ) -> bool {
        let has_realization = self
            .sub_realization_names
            .get(sub_name)
            .is_some_and(|s| s.contains(member));
        let forward_declared = self.sub_component_types.contains_key(sub_name)
            && !self.sub_member_types.contains_key(sub_name);
        has_realization || forward_declared
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use reify_ir::CompiledExpr;

    use crate::types::GuardedDeclArm;

    // ── match-arm-group registration (task 2372, step-3) ─────────────────────

    fn make_test_group(name: &str) -> GuardedDeclGroup {
        use reify_ir::Value;
        GuardedDeclGroup {
            name: name.to_string(),
            arms: vec![GuardedDeclArm {
                guard_expr: CompiledExpr::literal(Value::Bool(true), Type::Bool),
                guard_value_cell: ValueCellId::new("TestEntity", "__guard_0"),
                arm_type: Type::StructureRef("SomeHead".to_string()),
            }],
        }
    }

    #[test]
    fn register_match_arm_group_stores_in_dedicated_map() {
        let mut scope = CompilationScope::new("TestEntity");
        let group = make_test_group("head");
        scope.register_match_arm_group("head", group.clone());
        let retrieved = scope.resolve_match_arm_group("head");
        assert!(
            retrieved.is_some(),
            "group should be retrievable after registration"
        );
        assert_eq!(retrieved.unwrap().name, "head");
        assert_eq!(retrieved.unwrap().arms.len(), 1);
    }

    #[test]
    fn register_match_arm_group_does_not_pollute_names_map() {
        let mut scope = CompilationScope::new("TestEntity");
        let group = make_test_group("head");
        scope.register_match_arm_group("head", group);
        assert!(
            scope.resolve("head").is_none(),
            "cluster registration must NOT insert into the regular names map"
        );
        assert!(
            !scope.names.contains_key("head"),
            "names map must remain empty after cluster registration"
        );
    }

    #[test]
    fn resolve_match_arm_group_returns_none_for_unknown_name() {
        let scope = CompilationScope::new("TestEntity");
        assert!(
            scope.resolve_match_arm_group("nonexistent").is_none(),
            "resolve_match_arm_group must return None for an unknown name"
        );
    }

    #[test]
    fn register_if_absent_does_not_overwrite() {
        let mut scope = CompilationScope::new("TestEntity");

        // Vacant case: register_if_absent should insert and return None.
        let inserted = scope.register_if_absent("y", Type::Bool);
        assert!(
            inserted.is_none(),
            "register_if_absent should return None for a fresh name"
        );
        let (_, ty, _) = scope.names["y"].clone();
        assert_eq!(ty, Type::Bool, "fresh insert should store the given type");

        // Occupied case: register_if_absent must NOT overwrite and must return Some(rejected_ty).
        scope.register("x", Type::dimensionless_scalar());
        let rejected = scope.register_if_absent("x", Type::length());
        assert_eq!(
            rejected,
            Some(Type::length()),
            "register_if_absent should hand back the rejected type on conflict"
        );
        let (_, ty, _) = scope.names["x"].clone();
        assert_eq!(ty, Type::dimensionless_scalar(), "existing type must not be overwritten");
    }

    /// Task 2612 step-4: registering the same cluster name twice must panic in
    /// debug builds via `debug_assert!`.
    ///
    /// The production-path early-return diagnostic in `compile_match_arm_decl_group`
    /// (entity.rs) already prevents reaching `register_match_arm_group` a second
    /// time for the same name during normal compilation. This unit test exercises
    /// the API contract directly — it documents that `register_match_arm_group` is
    /// the defensive backstop if that early-return is ever refactored away.
    ///
    /// RED before the `debug_assert!` exists; GREEN after.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "duplicate cluster registration for")]
    fn register_match_arm_group_panics_on_duplicate_in_debug_builds() {
        let mut scope = CompilationScope::new("TestEntity");
        scope.register_match_arm_group("head", make_test_group("head"));
        // Second call with same name must panic via debug_assert!.
        scope.register_match_arm_group("head", make_test_group("head"));
    }

    // ── sub_member_is_cross_sub_geometry_or_forward_declared (task 3455) ─────

    /// Returns true when the member is a named realization on the sub (e.g. a
    /// geometry-producing let binding or geometry param on the child template).
    #[test]
    fn sub_member_is_cross_sub_geometry_or_forward_declared_returns_true_when_member_is_realization() {
        let mut scope = CompilationScope::new("TestEntity");
        scope
            .sub_component_types
            .insert("bolt".to_string(), "Bolt".to_string());
        scope
            .sub_member_types
            .insert("bolt".to_string(), BTreeMap::new());
        scope.sub_realization_names.insert(
            "bolt".to_string(),
            BTreeSet::from(["body".to_string()]),
        );
        assert!(
            scope.sub_member_is_cross_sub_geometry_or_forward_declared("bolt", "body"),
            "should return true when member is a realization"
        );
    }

    /// Returns true for a forward-declared sub: `sub_component_types` has the
    /// sub but `sub_member_types` does not (parent compiled before child).
    #[test]
    fn sub_member_is_cross_sub_geometry_or_forward_declared_returns_true_for_forward_declared_sub() {
        let mut scope = CompilationScope::new("TestEntity");
        scope
            .sub_component_types
            .insert("bolt".to_string(), "Bolt".to_string());
        // Intentionally leave sub_member_types and sub_realization_names empty for "bolt".
        assert!(
            scope.sub_member_is_cross_sub_geometry_or_forward_declared("bolt", "body"),
            "should return true for forward-declared sub regardless of member name"
        );
    }

    /// Returns true for the realization member and false for a scalar member when
    /// both coexist on a fully-resolved sub.  This is the common production state:
    /// a child template with mixed scalar params (`length`) and a geometry param
    /// (`body`).  Ensures `has_realization` correctly wins for `body` and that
    /// scalar members are NOT mistaken for geometry handles.
    #[test]
    fn sub_member_is_cross_sub_geometry_or_forward_declared_mixed_sub_realization_wins_scalars_do_not() {
        let mut scope = CompilationScope::new("TestEntity");
        scope
            .sub_component_types
            .insert("bolt".to_string(), "Bolt".to_string());
        scope.sub_member_types.insert(
            "bolt".to_string(),
            BTreeMap::from([("length".to_string(), Type::length())]),
        );
        scope.sub_realization_names.insert(
            "bolt".to_string(),
            BTreeSet::from(["body".to_string()]),
        );

        // has_realization wins: "body" is in sub_realization_names.
        assert!(
            scope.sub_member_is_cross_sub_geometry_or_forward_declared("bolt", "body"),
            "should return true for the geometry realization member"
        );
        // Scalar member — present in sub_member_types but NOT in sub_realization_names.
        assert!(
            !scope.sub_member_is_cross_sub_geometry_or_forward_declared("bolt", "length"),
            "should return false for a scalar member (not a geometry realization)"
        );
        // Completely unknown member — absent from both maps.
        assert!(
            !scope.sub_member_is_cross_sub_geometry_or_forward_declared("bolt", "missing"),
            "should return false for an unknown member on a fully-populated sub"
        );
    }

    /// Returns false when the member is neither a realization nor the sub is
    /// forward-declared (sub_member_types is populated, so it's fully resolved,
    /// but the queried member is not in sub_realization_names).
    #[test]
    fn sub_member_is_cross_sub_geometry_or_forward_declared_returns_false_when_member_is_unknown_on_populated_sub(
    ) {
        let mut scope = CompilationScope::new("TestEntity");
        scope
            .sub_component_types
            .insert("bolt".to_string(), "Bolt".to_string());
        scope.sub_member_types.insert(
            "bolt".to_string(),
            BTreeMap::from([("length".to_string(), Type::length())]),
        );
        scope.sub_realization_names.insert(
            "bolt".to_string(),
            BTreeSet::from(["body".to_string()]),
        );
        // "head" is neither a realization nor the sub is forward-declared.
        assert!(
            !scope.sub_member_is_cross_sub_geometry_or_forward_declared("bolt", "head"),
            "should return false when member is unknown on a fully-populated sub"
        );
    }

    /// Returns false when the sub is not registered at all (unknown sub name).
    #[test]
    fn sub_member_is_cross_sub_geometry_or_forward_declared_returns_false_for_unknown_sub() {
        let scope = CompilationScope::new("TestEntity");
        // All three maps are empty.
        assert!(
            !scope.sub_member_is_cross_sub_geometry_or_forward_declared("missing", "anything"),
            "should return false for a completely unknown sub"
        );
    }
}
