//! Statement-form `forall` per-element elaboration (task 2364, spec §5.4).
//!
//! Lifts the `MemberDecl::ForallConnect` / `MemberDecl::ForallConstraint`
//! stubs in `entity.rs` and emits one `CompiledConnection` /
//! `CompiledConstraint` per collection element. Each emitted decl carries a
//! span anchored at the source `forall` declaration plus a label encoding
//! the bound-variable name and element index (`forall@<var>[<idx>]`).
//!
//! The two entry points (`elaborate_forall_constraint` /
//! `elaborate_forall_connect`) are called from `compile_structure_inner`'s
//! deferred sub-pass, which runs after the main second-pass loop completes
//! so that `sub_components` and `value_cells` (count cells included) are
//! fully populated regardless of source order.
//!
//! Compile-time count resolution covers three shapes:
//!   * `ListLiteral` collections — count = `items.len()`, per-element
//!     replacement is the literal element AST.
//!   * `Ident(name)` referring to a `sub <name> : List<T>` with a known
//!     `__count_<name>` cell whose default resolves to a literal `Int` —
//!     count = literal value, per-element replacement is
//!     `IndexAccess { object: Ident(name), index: NumberLiteral(i) }`.
//!   * `Ident(name)` referring to a `sub <name> : Keyed<T>` with a non-empty
//!     `keyed_members` set — always `Resolved` at compile time (keyed member
//!     sets are author-assigned and static; no runtime count cell), per-element
//!     replacement is `IndexAccess { object: Ident(name), index: StringLiteral(key) }`
//!     for each key in `keyed_members` declaration order.
//!
//! Anything else (non-iterable, undef count, multi-hop indirection) emits
//! zero decls at compile time. A collection sub whose count is not yet known
//! is `Deferred`: its per-element body is captured as a
//! `CompiledForallTemplate` on `TopologyTemplate.forall_templates`, and
//! `Engine::edit_param`'s collection-count phase (reify-eval
//! `engine_edit.rs`) re-elaborates it whenever the count becomes known.
//!
//! Captured for runtime re-elaboration: `Constraint` bodies without a
//! where-clause, and `Connect` bodies whose endpoints parse as a `PortPath`
//! (which `compile_connection` behaviours a captured `Connect` keeps, and
//! which it drops, is listed on `CompiledForallBody::Connect`). Not captured,
//! each with one info diagnostic: where-clause constraint bodies,
//! constraint-instantiation bodies, chain bodies, and connect endpoints
//! outside the `PortPath` grammar.
//!
//! ## PRD criteria 6 and 7 contract
//!
//! **Criterion 6 — empty collection:** any collection that resolves to zero
//! elements (a `ListLiteral([])` or a count-cell with value `0`) produces
//! `Some(vec![])` from `resolve_forall_elements`. All callers iterate over
//! this empty Vec zero times, emitting no decls and no diagnostics. This
//! property is upheld by the per-element `for` loops in
//! `elaborate_forall_constraint` and `elaborate_forall_connect`; code that
//! must only run per-element MUST stay inside those loops.
//!
//! **Criterion 7 first-half — undef count, compile time:** a collection sub
//! whose count cell is missing or non-literal returns
//! `ResolveForallOutcome::Deferred` from `resolve_forall_elements`. The
//! callers emit zero decls, and capture a `CompiledForallTemplate`
//! describing the per-element body so the runtime can re-elaborate when the
//! count later becomes known — or, for a body that is not captured, emit its
//! one info diagnostic. A well-formed body raises no error; a captured
//! body's own errors (a connect endpoint check, a constraint body that does
//! not compile) are reported once, at capture.
//!
//! **Criterion 7 second-half — runtime re-elaboration:** performed by
//! `Engine::edit_param` for the captured body shapes listed above. The
//! uncaptured shapes keep compile-time silent-skip semantics.
//!
//! **Duplicate diagnostics:** every diagnostic raised inside the per-element
//! loop of `elaborate_forall_constraint` and of `elaborate_forall_connect` goes
//! through `ForallDiagnosticSink`, which reports each distinct diagnostic once
//! per declaration and only ever filters — so the zero-diagnostic guarantees
//! above are unaffected. The window covers those loops and nothing else: the
//! non-iterable-collection error and the deferred-path info diagnostics are
//! emitted before it opens, each already exactly once.

use std::collections::HashMap;

use reify_core::{ConstraintNodeId, Diagnostic, DiagnosticLabel, Type, ValueCellId};
use reify_ir::{CompiledExpr, CompiledExprKind, CompiledFunction, Value};

use crate::connect::{
    ConnectAccumulator, ConnectContext, ConnectInput, PendingConnectAutoParam, chain_hops,
    check_connect_endpoints, compile_connection,
};
use crate::entity::{expand_constraint_inst, substitute_expr};
use crate::expr::compile_expr;
use crate::guards::compile_per_decl_constraint_guard;
use crate::port_path::PortPath;
use crate::scope::CompilationScope;
use crate::types::{
    CompiledConnection, CompiledConstraint, CompiledConstraintDef, CompiledForallBody,
    CompiledForallTemplate, CompiledGuardedGroup, CompiledPort, CompiledTrait, SubComponentDecl,
    ValueCellDecl,
};

/// The info diagnostic for a deferred-count `forall` body that is not
/// captured for runtime re-elaboration.
fn not_re_elaborated_info(construct: &str, emits: &str) -> Diagnostic {
    Diagnostic::info(format!(
        "{construct} over a deferred-count collection is not re-elaborated at runtime: \
         no per-element {emits} are emitted when the count becomes known"
    ))
}

/// Outcome of resolving the collection expression of a statement-form `forall`.
///
/// Distinguishes the four shapes that downstream callers handle differently
/// (task 2629):
///   * `Resolved(elements)` — count is statically known; iterate the elements.
///   * `Deferred { count_cell, sub_name }` — count is not yet known (PRD
///     criterion 7 second-half); capture a runtime template and emit zero
///     compile-time decls.
///   * `Skip` — non-iterable / type error (diagnostic already emitted, or
///     anti-cascade): emit zero decls.
pub(crate) enum ResolveForallOutcome {
    Resolved(Vec<reify_ast::Expr>),
    Deferred {
        count_cell: ValueCellId,
        sub_name: String,
    },
    Skip,
}

/// Resolve the collection expression of a `forall` decl to a Vec of
/// per-element replacement ASTs.
///
/// Returns `Some(elements)` when:
///   * The collection is a `ListLiteral` (any length) — elements are the
///     literal items.
///   * The collection is an `Ident(name)` referring to a collection sub
///     whose `__count_<name>` cell resolves to a literal `Int` — elements
///     are `IndexAccess { Ident(name), NumberLiteral(i) }` for `i ∈ 0..count`.
///   * The collection is an `Ident(name)` referring to a `Keyed<T>` sub
///     (detected by `!keyed_members.is_empty()`) — elements are
///     `IndexAccess { Ident(name), StringLiteral(key) }` for each key in
///     `keyed_members` declaration order. Always `Resolved` at compile time
///     because keyed member sets are author-assigned and static.
///
/// Returns `None` (caller emits zero decls) when:
///   * The collection is an `Ident` for a collection sub whose count cell
///     is missing or non-literal (PRD criterion 7's silent-skip half — defers
///     re-elaboration to future SchemaNode work).
///   * The collection is some other expression that type-checks to
///     `Type::List(_)` or `Type::Set(_)` (a List/Set value whose count
///     isn't statically known — same defer case).
///   * The collection's compiled type is `Type::Error` (anti-cascade — the
///     upstream error has already been emitted by `compile_expr`).
///
/// Emits a diagnostic and returns `None` when:
///   * The collection's compiled type is anything else (Int, Bool, Scalar,
///     etc.) — a genuinely non-iterable collection expression.
///
/// Diagnostic wording mirrors the expression-form forall/exists at
/// `expr.rs:1791-1799` for symmetry: `cannot iterate over non-collection
/// type '<ty>' in forall: expected List<_> or Set<_>` with label
/// `not iterable` anchored at the collection expression's span.
fn resolve_forall_elements(
    collection: &reify_ast::Expr,
    sub_components: &[SubComponentDecl],
    value_cells: &[ValueCellDecl],
    scope: &CompilationScope,
    enum_defs: &[reify_ir::EnumDef],
    functions: &[CompiledFunction],
    diagnostics: &mut Vec<Diagnostic>,
) -> ResolveForallOutcome {
    use reify_ast::{Expr, ExprKind};

    match &collection.kind {
        ExprKind::ListLiteral(items) => ResolveForallOutcome::Resolved(items.clone()),
        ExprKind::Ident(name) => {
            // Try to resolve as a collection sub first.
            if let Some(sub) = sub_components
                .iter()
                .find(|s| s.name == *name && s.is_collection)
            {
                let count_opt = sub
                    .count_cell
                    .as_ref()
                    .and_then(|count_id| resolve_count_cell_literal(value_cells, count_id));
                if let Some(count) = count_opt {
                    let coll_span = collection.span;
                    // PRD criterion 6 — count-cell-zero path: when `count == 0`,
                    // `(0..0).map(...).collect()` produces an empty Vec — the
                    // caller iterates zero times and emits no decls.
                    return ResolveForallOutcome::Resolved(
                        (0..count)
                            .map(|i| Expr {
                                kind: ExprKind::IndexAccess {
                                    object: Box::new(Expr {
                                        kind: ExprKind::Ident(name.clone()),
                                        span: coll_span,
                                    }),
                                    index: Box::new(Expr {
                                        kind: ExprKind::NumberLiteral {
                                            value: i as f64,
                                            is_real: false,
                                        },
                                        span: coll_span,
                                    }),
                                },
                                span: coll_span,
                            })
                            .collect(),
                    );
                }
                // PRD criterion 7 second-half: count cell exists but is not
                // statically resolvable. Defer to runtime; capture a template
                // and emit zero compile-time decls.
                if let Some(count_cell) = sub.count_cell.as_ref() {
                    return ResolveForallOutcome::Deferred {
                        count_cell: count_cell.clone(),
                        sub_name: name.clone(),
                    };
                }
                // Collection sub without a count cell at all — silent skip.
                return ResolveForallOutcome::Skip;
            }
            // Keyed sub branch: detect by non-empty `keyed_members` (not
            // `is_collection`, which is false for Keyed<T> subs). Placed before
            // `diagnose_non_iterable_or_skip` so keyed subs never emit a
            // spurious "cannot iterate over non-collection type" diagnostic.
            //
            // Keyed member sets are author-assigned and static (PRD §6 — no
            // runtime re-keying), so this is always `Resolved` at compile
            // time; no Deferred/CompiledForallTemplate path is needed.
            //
            // Per-element AST mirrors the positional branch's
            // `IndexAccess { Ident(name), NumberLiteral(i) }` — swapping
            // `NumberLiteral(i)` for `StringLiteral(key.0)`. The bound-var
            // substitution `v → vents["intake"]` then passes through γ's
            // keyed-access lowering (expr.rs) transparently.
            //
            // Detection convention mirrors `entity.rs` ~lines 1679/1706 where
            // keyed subs are similarly identified by `!keyed_members.is_empty()`.
            //
            // Edge-case note — empty keyed subs: a `Keyed<T>` sub with zero
            // member declarations has `keyed_members.is_empty() == true`, so
            // this branch does NOT match, and control falls through to
            // `diagnose_non_iterable_or_skip` which emits a "cannot iterate"
            // diagnostic. This is asymmetric with the positional count==0 path
            // (which resolves to an empty Vec and emits zero decls). The parser
            // currently rejects empty keyed member blocks syntactically
            // (`Keyed<T> { }` with no `"key" => { ... }` entries is a parse
            // error), making this edge-case structurally unreachable. If that
            // invariant is ever relaxed, switch to type-based detection (e.g.
            // inspect the sub's declared type for a `Keyed<_>` shape) so that
            // `forall v in empty_keyed: ...` resolves to zero constraints
            // rather than a non-iterable diagnostic.
            if let Some(sub) = sub_components
                .iter()
                .find(|s| s.name == *name && !s.keyed_members.is_empty())
            {
                let coll_span = collection.span;
                return ResolveForallOutcome::Resolved(
                    sub.keyed_members
                        .iter()
                        .map(|key| Expr {
                            kind: ExprKind::IndexAccess {
                                object: Box::new(Expr {
                                    kind: ExprKind::Ident(name.clone()),
                                    span: coll_span,
                                }),
                                index: Box::new(Expr {
                                    kind: ExprKind::StringLiteral(key.0.clone()),
                                    span: coll_span,
                                }),
                            },
                            span: coll_span,
                        })
                        .collect(),
                );
            }
            // Ident doesn't refer to a collection sub — fall through to the
            // type-check path below so a List<T>-typed param defers silently
            // and a non-collection ident emits a non-iterable diagnostic.
            diagnose_non_iterable_or_skip(collection, scope, enum_defs, functions, diagnostics);
            ResolveForallOutcome::Skip
        }
        _ => {
            diagnose_non_iterable_or_skip(collection, scope, enum_defs, functions, diagnostics);
            ResolveForallOutcome::Skip
        }
    }
}

/// Type-check a non-statically-resolvable collection expression and either
/// emit a `cannot iterate over non-collection type` diagnostic or defer
/// silently.
///
/// Called from `resolve_forall_elements` for the Ident-but-not-collection-sub
/// and the catch-all branches. Anti-cascade: when `compile_expr` produces
/// `Type::Error`, suppress the new diagnostic (the upstream error already
/// surfaces the root cause). For valid `List<_>` / `Set<_>` types whose
/// count isn't statically known, defer silently — re-elaboration on count
/// change is future SchemaNode work (PRD criterion 7).
fn diagnose_non_iterable_or_skip(
    collection: &reify_ast::Expr,
    scope: &CompilationScope,
    enum_defs: &[reify_ir::EnumDef],
    functions: &[CompiledFunction],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let compiled = compile_expr(collection, scope, enum_defs, functions, diagnostics);
    let ty = &compiled.result_type;
    if ty.is_error() {
        // Upstream error already emitted; do not pile on.
        return;
    }
    if matches!(ty, Type::List(_) | Type::Set(_)) {
        // Valid collection type but count not statically known — defer
        // silently. Future SchemaNode-style re-elaboration will pick this up
        // once the count becomes known at graph-build time.
        return;
    }
    diagnostics.push(
        Diagnostic::error(format!(
            "cannot iterate over non-collection type '{}' in forall: expected List<_> or Set<_>",
            ty
        ))
        .with_label(DiagnosticLabel::new(collection.span, "not iterable")),
    );
}

/// Resolve a collection sub's count cell to a literal `i64` count.
///
/// Mirrors the Literal-or-ValueRef-to-Literal chain at
/// `crates/reify-eval/src/graph.rs:171-209`. Returns `Some(n)` only when:
///   * The count cell exists in `value_cells`,
///   * Its `default_expr` is `Some(Literal(Int(n)))` directly, OR
///   * Its `default_expr` is `Some(ValueRef(other))` whose target cell's
///     `default_expr` is `Some(Literal(Int(n)))` (one indirection hop).
///
/// Returns `None` for missing cells, missing defaults, non-literal expressions,
/// non-Int literals, multi-hop indirection, or any other shape. Callers treat
/// `None` as "skip — emit zero decls, no diagnostic" per PRD criterion 7.
fn resolve_count_cell_literal(
    value_cells: &[ValueCellDecl],
    count_id: &ValueCellId,
) -> Option<i64> {
    let cell = value_cells.iter().find(|vc| vc.id == *count_id)?;
    let expr = cell.default_expr.as_ref()?;
    match &expr.kind {
        CompiledExprKind::Literal(Value::Int(n)) => Some(*n),
        CompiledExprKind::ValueRef(ref_id) => {
            let referenced = value_cells.iter().find(|vc| vc.id == *ref_id)?;
            let referenced_expr = referenced.default_expr.as_ref()?;
            if let CompiledExprKind::Literal(Value::Int(n)) = &referenced_expr.kind {
                Some(*n)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Per-`forall`-declaration duplicate-diagnostic sink (task 7195).
///
/// Invariant: **one `forall` declaration reports each distinct diagnostic at
/// most once**, where two diagnostics are the same when every field compares
/// equal — see [`fields_equal`]. First occurrence wins, so the retained order is
/// emission order minus the repeats.
///
/// Nothing an author or a downstream consumer can distinguish is lost: the
/// collapsed copies come from running one check once per collection element, and
/// each element keeps its own compiled artifacts — a connect arm's
/// `connect_compat_*` constraint, a constraint arm's per-element `forall@<var>[i]`
/// constraint or guarded group — so the per-element failure set stays
/// recoverable from the compiled template.
///
/// Construct one immediately before a declaration's per-element loop and *after*
/// collection resolution, so diagnostics raised by `resolve_forall_elements` and
/// by the `ResolveForallOutcome::Deferred` arm — each already emitted exactly
/// once — stay outside the window. The sink keeps the caller's vector mutably
/// borrowed until its last use, so an emission inside the loop that bypasses it
/// does not compile.
struct ForallDiagnosticSink<'a> {
    /// The caller's diagnostics vector; retained entries are appended here.
    out: &'a mut Vec<Diagnostic>,
    /// Index in `out` at which this declaration's window opens. Only entries at
    /// or after it participate in the duplicate comparison, so a repeat raised
    /// by an unrelated earlier declaration is never suppressed.
    window_start: usize,
    /// Reusable buffer lent to the closure in [`Self::collecting`].
    scratch: Vec<Diagnostic>,
}

impl<'a> ForallDiagnosticSink<'a> {
    fn new(out: &'a mut Vec<Diagnostic>) -> Self {
        let window_start = out.len();
        Self {
            out,
            window_start,
            scratch: Vec::new(),
        }
    }

    /// Run `emit` against a scratch diagnostics vector, then merge whatever it
    /// pushed into `out`, dropping every entry equal to one already retained for
    /// this declaration.
    ///
    /// The closure form makes the merge un-skippable: the buffer cannot be
    /// obtained without the merge running on return, so a call site added later
    /// inside the loop cannot half-use the protocol and silently lose
    /// diagnostics. The window holds one entry per DISTINCT rendering — one for
    /// an element-independent message (direction mismatch, invalid port
    /// reference, `unresolved name: <ident>` from a constraint body), N for a
    /// name-bearing one (`undefined port 'vents[i].inlet'`) — so the linear scan
    /// is O(elements × distinct), worst case quadratic in the collection size on
    /// a compile that is already failing.
    fn collecting<R>(&mut self, emit: impl FnOnce(&mut Vec<Diagnostic>) -> R) -> R {
        self.scratch.clear();
        let result = emit(&mut self.scratch);
        for diag in self.scratch.drain(..) {
            let already_reported = self.out[self.window_start..]
                .iter()
                .any(|kept| fields_equal(kept, &diag));
            if !already_reported {
                self.out.push(diag);
            }
        }
        result
    }
}

/// Whether two diagnostics are equal in every field, and are therefore
/// indistinguishable to an author and to any downstream consumer.
///
/// `Diagnostic` is `#[non_exhaustive]`, so a downstream crate cannot destructure
/// it exhaustively and the compiler will not flag this function when a field is
/// added in `reify-core`: a new field must be added to the comparison by hand.
/// Fields are compared directly rather than through a formatted key —
/// `Severity`, `DiagnosticCode` and `SourceSpan` already derive `PartialEq`, and
/// `DiagnosticLabel`, which derives only `Debug, Clone`, is compared pairwise on
/// its two fields.
fn fields_equal(a: &Diagnostic, b: &Diagnostic) -> bool {
    a.severity == b.severity
        && a.message == b.message
        && a.code == b.code
        && a.candidates == b.candidates
        && a.labels.len() == b.labels.len()
        && a.labels
            .iter()
            .zip(b.labels.iter())
            .all(|(x, y)| x.span == y.span && x.message == y.message)
}

/// Drive per-element constraint emission for a `forall ... : constraint ...`
/// or `forall ... : constraint Inst(...)` declaration.
///
/// Currently supports:
///   * `ListLiteral` collection × `ConstraintBody::Constraint` body —
///     emits one `CompiledConstraint` per literal element with label
///     `forall@<var>[<idx>]` and `span = decl.span`.
///
/// Other shapes (collection-sub idents, instantiation bodies, where
/// clauses) are stubbed and will be filled in by subsequent steps
/// (see plan steps 6, 8, 12, 14, 20).
#[allow(clippy::too_many_arguments)]
pub(crate) fn elaborate_forall_constraint(
    decl: &reify_ast::ForallConstraintDecl,
    entity_name: &str,
    scope: &mut CompilationScope,
    enum_defs: &[reify_ir::EnumDef],
    functions: &[CompiledFunction],
    constraint_def_registry: &HashMap<String, &CompiledConstraintDef>,
    value_cells: &[ValueCellDecl],
    sub_components: &[SubComponentDecl],
    constraints: &mut Vec<CompiledConstraint>,
    constraint_index: &mut u32,
    constraint_inst_counts: &mut HashMap<String, usize>,
    guarded_groups: &mut Vec<CompiledGuardedGroup>,
    structure_controlling: &mut std::collections::HashSet<ValueCellId>,
    guard_index: &mut u32,
    forall_templates_out: &mut Vec<CompiledForallTemplate>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    use reify_ast::ForallConstraintBody;

    // Resolve the collection expression. The shared helper now distinguishes
    // four shapes: Resolved (iterate elements), Deferred (capture runtime
    // template), and Skip (non-iterable / silent skip).
    let outcome = resolve_forall_elements(
        &decl.collection,
        sub_components,
        value_cells,
        scope,
        enum_defs,
        functions,
        diagnostics,
    );
    let elements = match outcome {
        ResolveForallOutcome::Resolved(elements) => elements,
        ResolveForallOutcome::Deferred {
            count_cell,
            sub_name,
        } => {
            // task 2629: capture a runtime template for `Constraint` body
            // shapes; `Instantiation` body retains compile-time silent skip
            // and emits an info diagnostic.
            match &decl.body {
                ForallConstraintBody::Constraint(body_constraint) => {
                    // task 2629 step-24 (reviewer-flagged): a deferred-count
                    // forall whose body has a `where` clause cannot be safely
                    // captured for runtime re-emission — the runtime engine
                    // has no guarded-group plumbing for per-element where
                    // clauses, so capturing here would silently drop the
                    // guard at re-emission time. Treat where-clause-bearing
                    // bodies like Instantiation/Chain: not re-elaborated at
                    // runtime — emit an info diagnostic and skip capture.
                    if body_constraint.where_clause.is_some() {
                        diagnostics.push(
                            not_re_elaborated_info(
                                "forall constraint with a where-clause",
                                "constraints",
                            )
                            .with_label(DiagnosticLabel::new(
                                decl.span,
                                "deferred-count forall with where-clause",
                            )),
                        );
                        return;
                    }
                    // Substitute v -> sub_name[0] inside the body, then
                    // compile to CompiledExpr once at compile time. The
                    // runtime engine rewrites cell IDs [0] -> [i] per
                    // emission via map_value_refs.
                    let coll_span = decl.collection.span;
                    let placeholder = reify_ast::Expr {
                        kind: reify_ast::ExprKind::IndexAccess {
                            object: Box::new(reify_ast::Expr {
                                kind: reify_ast::ExprKind::Ident(sub_name.clone()),
                                span: coll_span,
                            }),
                            index: Box::new(reify_ast::Expr {
                                kind: reify_ast::ExprKind::NumberLiteral {
                                    value: 0.0,
                                    is_real: false,
                                },
                                span: coll_span,
                            }),
                        },
                        span: coll_span,
                    };
                    let mut bindings: HashMap<String, reify_ast::Expr> = HashMap::new();
                    bindings.insert(decl.variable.clone(), placeholder);

                    let substituted_body = substitute_expr(&body_constraint.expr, &bindings);
                    let body_expr =
                        compile_expr(&substituted_body, scope, enum_defs, functions, diagnostics);
                    forall_templates_out.push(CompiledForallTemplate {
                        variable: decl.variable.clone(),
                        parent_entity: entity_name.to_string(),
                        collection_sub_name: sub_name,
                        count_cell,
                        span: decl.span,
                        body: CompiledForallBody::Constraint { body_expr },
                    });
                }
                ForallConstraintBody::Instantiation(_) => {
                    diagnostics.push(
                        not_re_elaborated_info("forall constraint-instantiation", "constraints")
                            .with_label(DiagnosticLabel::new(decl.span, "deferred-count forall")),
                    );
                }
            }
            return;
        }
        ResolveForallOutcome::Skip => return,
    };

    // The window opens after collection resolution; see `ForallDiagnosticSink`.
    let mut sink = ForallDiagnosticSink::new(diagnostics);

    for (i, element) in elements.iter().enumerate() {
        let mut bindings: HashMap<String, reify_ast::Expr> = HashMap::new();
        bindings.insert(decl.variable.clone(), element.clone());

        match &decl.body {
            ForallConstraintBody::Constraint(body_constraint) => {
                let substituted_expr = substitute_expr(&body_constraint.expr, &bindings);
                let compiled_expr = sink.collecting(|element_diagnostics| {
                    compile_expr(
                        &substituted_expr,
                        scope,
                        enum_defs,
                        functions,
                        element_diagnostics,
                    )
                });

                let id = ConstraintNodeId::new(entity_name, *constraint_index);
                let cc = CompiledConstraint {
                    id,
                    label: Some(format!("forall@{}[{}]", decl.variable, i)),
                    expr: compiled_expr,
                    span: decl.span,
                    domain: None,
                    optimized_target: None,
                    arg_bindings: Vec::new(),
                };
                *constraint_index += 1;

                // PRD criterion 9: when the body has a `where` clause, route the
                // per-element constraint through `compile_per_decl_constraint_guard`
                // so it lives inside its own single-constraint guarded group with
                // the (per-element substituted) condition as the guard. Mirrors the
                // shape used for plain `MemberDecl::Constraint(c)` with a where
                // clause at entity.rs:951-963.
                if let Some(wc) = &body_constraint.where_clause {
                    // Substitute the bound variable inside the where condition. The
                    // condition often does not reference the bound var (e.g. a
                    // structure-level Bool flag), in which case substitution is a
                    // no-op — but in general the spec allows the condition to
                    // reference the per-element value, so we always substitute.
                    let substituted_wc = reify_ast::WhereClause {
                        condition: substitute_expr(&wc.condition, &bindings),
                        span: wc.span,
                    };
                    sink.collecting(|element_diagnostics| {
                        compile_per_decl_constraint_guard(
                            entity_name,
                            &substituted_wc,
                            cc,
                            scope,
                            enum_defs,
                            functions,
                            element_diagnostics,
                            guarded_groups,
                            structure_controlling,
                            guard_index,
                        );
                    });
                } else {
                    constraints.push(cc);
                }
            }
            ForallConstraintBody::Instantiation(ci) => {
                // Per-element substituted clone of the inst decl: each named
                // arg expr (and the where-clause condition if present) is
                // run through `substitute_expr` with `decl.variable → element`.
                // The shared `expand_constraint_inst` helper then handles def
                // lookup, arg validation, inst_idx allocation, per-predicate
                // emission, and where-clause routing exactly as for plain
                // `MemberDecl::ConstraintInst` arms — with the optional
                // `forall@<var>[<i>]` label suffix appended so per-element
                // diagnostics retain both the inst-idx provenance and the
                // forall element index.
                //
                // INTENTIONAL PLACEMENT (PRD criterion 6) — `expand_constraint_inst`
                // and the `constraint_inst_counts` mutation are both INSIDE this
                // per-element loop. For `forall v in []: constraint Inst(...)`,
                // the outer loop iterates zero times so `expand_constraint_inst`
                // is never called and no `inst_idx` is allocated. A future
                // refactor that pre-allocates `inst_idx` outside the loop would
                // break tests pinning PRD criterion 6; see tests for this module.
                let substituted_args: Vec<(String, reify_ast::Expr)> = ci
                    .args
                    .iter()
                    .map(|(n, e)| (n.clone(), substitute_expr(e, &bindings)))
                    .collect();
                let substituted_wc = ci.where_clause.as_ref().map(|wc| reify_ast::WhereClause {
                    condition: substitute_expr(&wc.condition, &bindings),
                    span: wc.span,
                });
                let substituted_ci = reify_ast::ConstraintInstDecl {
                    name: ci.name.clone(),
                    args: substituted_args,
                    where_clause: substituted_wc,
                    span: ci.span,
                    content_hash: ci.content_hash,
                };
                let suffix = format!("forall@{}[{}]", decl.variable, i);
                sink.collecting(|element_diagnostics| {
                    expand_constraint_inst(
                        &substituted_ci,
                        entity_name,
                        constraint_def_registry,
                        &crate::geometry_query_hoist::InstantiationHoists::default(),
                        scope,
                        enum_defs,
                        functions,
                        constraints,
                        constraint_index,
                        constraint_inst_counts,
                        guarded_groups,
                        structure_controlling,
                        guard_index,
                        element_diagnostics,
                        Some(&suffix),
                    );
                });
            }
        }
    }
}

/// Drive per-element connection emission for a `forall ... : connect ...`
/// or `forall ... : chain ...` declaration.
///
/// Currently supports:
///   * `ListLiteral` collection × any body — substitution replaces the bound
///     var with the literal element AST.
///   * `Ident(name)` collection-sub × any body — substitution replaces the
///     bound var with `IndexAccess { object: Ident(name), index: NumberLiteral(i) }`.
///   * `ConnectBody::Connect(cd)` — emits one `CompiledConnection` per element
///     via `compile_connection`, with `span = decl.span`.
///
/// `ConnectBody::Chain(cd)` is left for step-18.
///
/// Note on borrowing: `sub_components` is passed mutably because the
/// per-element `compile_connection` calls may push connector sub-components.
/// The helper takes an immutable read of collection sub-component info
/// (count_cell, etc.) up front to compute the element list, then drops that
/// borrow before entering the per-element emission loop where
/// `sub_components` is borrowed mutably via the `ConnectAccumulator`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn elaborate_forall_connect(
    decl: &reify_ast::ForallConnectDecl,
    entity_name: &str,
    ports: &[CompiledPort],
    scope: &CompilationScope,
    enum_defs: &[reify_ir::EnumDef],
    functions: &[CompiledFunction],
    trait_registry: &HashMap<String, &CompiledTrait>,
    value_cells: &mut Vec<ValueCellDecl>,
    pending_connect_auto_params: &mut Vec<PendingConnectAutoParam>,
    constraints: &mut Vec<CompiledConstraint>,
    constraint_index: &mut u32,
    connections: &mut Vec<CompiledConnection>,
    sub_components: &mut Vec<SubComponentDecl>,
    connector_index: &mut u32,
    forall_templates_out: &mut Vec<CompiledForallTemplate>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    use reify_ast::ForallConnectBody;

    // The read-only `ConnectContext` borrows none of the accumulators, so it is
    // built once, up front, for both the deferred capture and the per-element
    // loop. The accumulator is rebuilt per element so we avoid retaining a
    // long-lived mutable borrow on `constraints` / `connections` /
    // `sub_components` across loop iterations.
    let ctx = ConnectContext {
        entity_name,
        ports,
        scope,
        enum_defs,
        functions,
        trait_registry,
    };

    // Resolve the collection expression via the shared helper. See
    // `resolve_forall_elements` for the three-case semantics: Resolved,
    // Deferred (task 2629 — capture runtime template), and Skip.
    let outcome = resolve_forall_elements(
        &decl.collection,
        sub_components,
        value_cells.as_slice(),
        scope,
        enum_defs,
        functions,
        diagnostics,
    );
    let elements = match outcome {
        ResolveForallOutcome::Resolved(elements) => elements,
        ResolveForallOutcome::Deferred {
            count_cell,
            sub_name,
        } => {
            // A `Connect` body is captured as a runtime `CompiledForallTemplate`
            // so `Engine::edit_param`'s collection-count phase can re-emit
            // per-element connections once the count is known. A `Chain` body
            // is not captured.
            match &decl.body {
                ForallConnectBody::Connect(cd) => {
                    forall_templates_out.extend(capture_deferred_connect(
                        &ctx,
                        decl,
                        cd,
                        sub_name,
                        count_cell,
                        diagnostics,
                    ));
                }
                ForallConnectBody::Chain(_) => {
                    diagnostics.push(
                        not_re_elaborated_info("forall chain", "connections").with_label(
                            DiagnosticLabel::new(decl.span, "deferred-count forall chain"),
                        ),
                    );
                }
            }
            return;
        }
        ResolveForallOutcome::Skip => return,
    };

    // The window opens after collection resolution; see `ForallDiagnosticSink`.
    let mut sink = ForallDiagnosticSink::new(diagnostics);

    // PRD criterion 6 — empty-collection path: when `elements` is empty (either
    // a `ListLiteral([])` or a count-cell-zero collection sub), this loop
    // iterates zero times and emits no connections and no diagnostics. The
    // criterion-7-first-half deferred case (count not yet determined) is
    // handled by the `let Some(elements) = … else { return; }` early-return
    // above — it never reaches this loop.
    for (i, element) in elements.iter().enumerate() {
        let mut bindings: HashMap<String, reify_ast::Expr> = HashMap::new();
        bindings.insert(decl.variable.clone(), element.clone());

        match &decl.body {
            ForallConnectBody::Connect(cd) => {
                // Substitute every expression-bearing position in the body.
                let left_substituted = substitute_expr(&cd.left.expr, &bindings);
                let right_substituted = substitute_expr(&cd.right.expr, &bindings);
                let params_substituted: Vec<(String, reify_ast::Expr)> = cd
                    .params
                    .iter()
                    .map(|(n, e)| (n.clone(), substitute_expr(e, &bindings)))
                    .collect();

                let mut acc = ConnectAccumulator {
                    constraints,
                    constraint_index,
                    connections,
                    sub_components,
                    connector_index,
                    value_cells,
                    pending_connect_auto_params,
                };
                sink.collecting(|element_diagnostics| {
                    compile_connection(
                        &ctx,
                        &ConnectInput {
                            left_expr: &left_substituted,
                            operator: cd.operator,
                            right_expr: &right_substituted,
                            connector_type: cd.connector_type.as_deref(),
                            params: &params_substituted,
                            port_mappings: &cd.port_mappings,
                            // Anchor the emitted connection at the source forall
                            // declaration so per-element diagnostics cite the
                            // forall site and the element index travels in the
                            // synthetic compatibility constraint label.
                            span: decl.span,
                        },
                        element_diagnostics,
                        &mut acc,
                    );
                });
                let _ = i; // element index currently encoded only via the
                // synthetic `connect_compat_<l>_<r>` label produced
                // by `compile_connection` (the substituted port
                // names already include `[i]`); a dedicated
                // forall-element label is added in step-21 if
                // needed for diagnostic provenance.
            }
            // Per-element chain desugaring: substitute every chain element,
            // then hand the result to `chain_hops` (connect.rs), which owns
            // the spec §6.2 element resolution this arm shares with the
            // entity-member site. Every emitted connection is anchored at
            // `decl.span` rather than at the chain body's own span, so
            // `compile_connection`'s diagnostics cite the forall the designer
            // wrote. `chain_hops`' own §6.2 diagnostics are labelled at the
            // element instead — for the substituted bound variable, that is
            // the span its binding carries: the collection expression's when
            // the forall iterates a sub collection, a list item's own when it
            // iterates a literal list.
            ForallConnectBody::Chain(cd) => {
                // Edge case: fewer than two elements is a malformed chain. The
                // guard is CHECKED per element; the diagnostic it raises is
                // element-independent, so the sink reports it once per
                // declaration. Anchored at the forall span — the plain-Chain arm
                // uses `chain_decl.span`, but here the forall span subsumes the
                // chain body's span and is the user-visible site. Unreachable
                // from `.ri` source today: `ts_parser.rs::lower_chain` rejects a
                // `<2`-element chain with a parse error and is the only
                // constructor of `ForallConnectBody::Chain`.
                //
                // INTENTIONAL PLACEMENT — this guard is INSIDE the outer
                // per-element loop. For `forall v in []: chain ...` (PRD
                // criterion 6), the outer loop iterates zero times so this
                // guard is never reached and no diagnostic is emitted; the sink
                // only ever filters, never adds, so that stays true. Do NOT
                // hoist this guard outside the loop for "efficiency" — doing so
                // would fire the diagnostic for the empty-list case (breaking
                // criterion 6) and for the undef-count deferred case.
                if cd.elements.len() < 2 {
                    sink.collecting(|element_diagnostics| {
                        element_diagnostics.push(
                            Diagnostic::error("chain statement requires at least two elements")
                                .with_label(DiagnosticLabel::new(decl.span, "too few elements")),
                        );
                    });
                    // Skip emission for this element; without at least two
                    // elements there is no pairwise window to desugar.
                    let _ = i;
                    continue;
                }

                let substituted_elements: Vec<reify_ast::Expr> = cd
                    .elements
                    .iter()
                    .map(|e| substitute_expr(e, &bindings))
                    .collect();

                let hops = sink.collecting(|element_diagnostics| {
                    chain_hops(&ctx, &substituted_elements, element_diagnostics)
                });
                for (source, dest) in hops {
                    let mut acc = ConnectAccumulator {
                        constraints,
                        constraint_index,
                        connections,
                        sub_components,
                        connector_index,
                        value_cells,
                        pending_connect_auto_params,
                    };
                    sink.collecting(|element_diagnostics| {
                        compile_connection(
                            &ctx,
                            &ConnectInput {
                                left_expr: &source,
                                operator: reify_ast::ConnectOp::Forward,
                                right_expr: &dest,
                                connector_type: None,
                                params: &[],
                                port_mappings: &[],
                                span: decl.span,
                            },
                            element_diagnostics,
                            &mut acc,
                        );
                    });
                }
            }
        }
    }
}

/// Capture a deferred-count `forall ... : connect ...` body as a runtime
/// `CompiledForallTemplate`, or `None` (after one info diagnostic) when an
/// endpoint falls outside the `PortPath` grammar. What the capture keeps from
/// `compile_connection`, and what it drops, is listed on
/// `CompiledForallBody::Connect`.
fn capture_deferred_connect(
    ctx: &ConnectContext,
    decl: &reify_ast::ForallConnectDecl,
    cd: &reify_ast::ConnectDecl,
    sub_name: String,
    count_cell: ValueCellId,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<CompiledForallTemplate> {
    // Parse each endpoint as written, before any substitution, so the bound
    // variable stays distinct from a source-written `<sub>[0]`. The deferred
    // path never reaches `compile_connection`, so an endpoint outside the
    // grammar gets this info diagnostic rather than a resolved-path error.
    let left = PortPath::parse(&cd.left.expr, Some(&decl.variable));
    let right = PortPath::parse(&cd.right.expr, Some(&decl.variable));
    let (left, right) = match (left, right) {
        (Some(l), Some(r)) => (l, r),
        (left, right) => {
            let mut diag = not_re_elaborated_info(
                "forall connect with an unsupported port shape",
                "connections",
            )
            .with_label(DiagnosticLabel::new(decl.span, "forall connect"));
            if left.is_none() {
                diag = diag.with_label(DiagnosticLabel::new(
                    cd.left.expr.span,
                    "left port shape not supported",
                ));
            }
            if right.is_none() {
                diag = diag.with_label(DiagnosticLabel::new(
                    cd.right.expr.span,
                    "right port shape not supported",
                ));
            }
            diagnostics.push(diag);
            return None;
        }
    };

    let directions_compatible = check_connect_endpoints(
        ctx,
        &left.at_bound_variable(&sub_name, &decl.variable),
        cd.operator,
        &right.at_bound_variable(&sub_name, &decl.variable),
        decl.span,
        diagnostics,
    );

    // The runtime re-emission in `engine_edit.rs` does not replicate
    // `compile_connection`'s connector-spec handling: no `connector_sub`, no
    // connector-param validation, no `frame_constraint`. For the rich form the
    // captured `connector_type` and `params` are dropped at runtime, so say so
    // rather than diverge silently from the resolved (non-deferred) path.
    if cd.connector_type.is_some() || !cd.params.is_empty() {
        diagnostics.push(
            Diagnostic::info(
                "forall connect with `via T(args)` over a deferred-count \
                 collection: connector type and params are not \
                 propagated by runtime re-elaboration; only the \
                 port-to-port connection is materialised",
            )
            .with_label(DiagnosticLabel::new(
                decl.span,
                "connector spec dropped at runtime",
            )),
        );
    }

    // Compile each param with `v` bound to the `<sub>[0]` placeholder, once at
    // capture time — the Constraint arm's `compile_expr(&substituted_body, ...)`
    // policy. The placeholder serves these params only; the endpoints above
    // were parsed unsubstituted. The runtime re-emission drops the params (see
    // the diagnostic above).
    let coll_span = decl.collection.span;
    let placeholder = reify_ast::Expr {
        kind: reify_ast::ExprKind::IndexAccess {
            object: Box::new(reify_ast::Expr {
                kind: reify_ast::ExprKind::Ident(sub_name.clone()),
                span: coll_span,
            }),
            index: Box::new(reify_ast::Expr {
                kind: reify_ast::ExprKind::NumberLiteral {
                    value: 0.0,
                    is_real: false,
                },
                span: coll_span,
            }),
        },
        span: coll_span,
    };
    let mut bindings: HashMap<String, reify_ast::Expr> = HashMap::new();
    bindings.insert(decl.variable.clone(), placeholder);
    let params_substituted: Vec<(String, CompiledExpr)> = cd
        .params
        .iter()
        .map(|(n, e)| {
            let substituted = substitute_expr(e, &bindings);
            let compiled = compile_expr(
                &substituted,
                ctx.scope,
                ctx.enum_defs,
                ctx.functions,
                diagnostics,
            );
            (n.clone(), compiled)
        })
        .collect();

    Some(CompiledForallTemplate {
        variable: decl.variable.clone(),
        parent_entity: ctx.entity_name.to_string(),
        collection_sub_name: sub_name,
        count_cell,
        span: decl.span,
        body: CompiledForallBody::Connect {
            left,
            operator: cd.operator,
            right,
            connector_type: cd.connector_type.clone(),
            params: params_substituted,
            port_mappings: cd.port_mappings.clone(),
            directions_compatible,
        },
    })
}

#[cfg(test)]
mod forall_diagnostic_sink_tests {
    use super::*;
    use reify_core::SourceSpan;

    fn direction_error(span: SourceSpan) -> Diagnostic {
        Diagnostic::error("incompatible port directions for connect: In -> In")
            .with_label(DiagnosticLabel::new(span, "incompatible directions"))
    }

    /// A declaration collapses its own repeats, and only its own: a diagnostic
    /// identical to one an EARLIER declaration already reported is still
    /// reported, because each sink's window opens at the declaration it serves.
    ///
    /// Pinned here rather than by an `.ri` fixture because no fixture can reach
    /// it: every diagnostic raised inside the per-element loop is labelled at a
    /// span belonging to its own declaration (`decl.span`, or a substituted body
    /// expression's span), so two declarations cannot emit field-equal
    /// diagnostics today. Widening the window to all of `out` would therefore
    /// pass every fixture in the suite while being wrong for the first
    /// declaration-independent diagnostic added to the loop.
    #[test]
    fn window_spans_one_declaration_not_the_whole_compilation() {
        let span = SourceSpan::new(0, 10);
        let mut out = Vec::new();

        for _ in 0..2 {
            let mut sink = ForallDiagnosticSink::new(&mut out);
            for _ in 0..3 {
                sink.collecting(|element_diagnostics| {
                    element_diagnostics.push(direction_error(span))
                });
            }
        }

        assert_eq!(
            out.len(),
            2,
            "expected one survivor per declaration (3 identical copies each), got {:?}",
            out
        );
    }
}
