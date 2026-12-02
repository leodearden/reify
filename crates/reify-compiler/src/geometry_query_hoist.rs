//! Inline geometry-query-argument hoist (task 5345).
//!
//! A whole-handle geometry query (`volume`/`area`/`centroid`/`bounding_box`)
//! whose arg[0] is an INLINE geometry call — `let v = volume(torus(20mm,5mm))`,
//! with no intermediate geometry let, or the same query in a `constraint`
//! predicate (task 10033) — evaluates to `Value::Undef`: eval's
//! `resolve_geometry_handle_arg` only maps a `ValueRef` (a named geometry
//! let/param) to a `named_steps` kernel handle, never an inline `FunctionCall`
//! arg. This desugar rewrites the entity member list ONCE, upstream of every
//! `structure.members` walk (pass-1 registration, realization emission,
//! value-cell compilation), lifting each such inline arg into a synthetic
//! geometry let `__geoq_<N>` so the query routes through the identical
//! let-bound path (the workaround users are told to write by hand). Eval is
//! untouched. Mirrors the nested-target hoist precedents (task 5009
//! `linear_pattern_2d(box(..))`, task 4168 `arbitrary_pattern`).
//!
//! The desugar reaches three expression slots ([`hoist_scan_expr`]): the `Let`
//! values, `Param` defaults and `Constraint` predicates of a structure's own
//! body and of its guarded groups, plus the predicates of its top-level
//! constraint-def instantiations (task 10037). Every other position is never
//! reached, so an inline query there could only ever evaluate Indeterminate:
//! under a lambda, quantifier or match arm; in a `forall`, purpose or fn body;
//! and in any other expression of the body, such as a `minimize`/`maximize`
//! objective, a `sub` argument, a group guard or a `where` condition. Nor is a
//! query whose argument reads a conditionally declared name
//! ([`conditionally_declared_names`]) lifted, wherever it sits: the lifted let
//! is unconditional, so it could not resolve that name whenever its guard is
//! false. In the existing compile mode, `compile_expr` refuses every such query
//! with the coded Error [`unhoisted_query_error`] builds
//! (`InlineGeometryQueryNotHoisted`).

use std::cell::OnceCell;
use std::collections::HashSet;

use reify_core::{ContentHash, Diagnostic, DiagnosticCode, DiagnosticLabel, SourceSpan};
use reify_ir::CompiledFunction;

use crate::geometry::is_geometry_let;

/// Reserved prefix for synthetic geometry-let members minted by the inline
/// geometry-query-argument hoist. Mirrors the `__count_` / `__auto_` /
/// `__guard_` / `__connector_` synthetic-member naming conventions.
const GEOMETRY_QUERY_HOIST_PREFIX: &str = "__geoq_";

/// `true` iff a call `name(args…)` is a whole-handle geometry query whose
/// arg[0] is an inline geometry-producing call and therefore should be hoisted:
///   - `name` ∈ {volume, area, centroid, bounding_box}
///     ([`crate::units::is_whole_handle_geometry_query`]),
///   - exactly one argument (mirrors eval's `is_geometry_query_call`
///     `args.len() == 1` gate), and
///   - arg[0] is a geometry-producing `FunctionCall` — a primitive / boolean /
///     transform ctor accepted by [`is_geometry_let`]. Empty known-let sets are
///     passed: an arg[0] `FunctionCall`'s geometry-ness is decided by its own
///     function name, never a sibling let. A bare `Ident` /
///     `self.<sub>.<member>` / index-access arg is deliberately excluded — it
///     already resolves to a handle via `named_steps`, so hoisting it would
///     double-realize a named geometry.
fn is_hoistable_query_call(
    name: &str,
    args: &[reify_ast::Expr],
    functions: &[CompiledFunction],
) -> bool {
    crate::units::is_whole_handle_geometry_query(name)
        && args.len() == 1
        && matches!(args[0].kind, reify_ast::ExprKind::FunctionCall { .. })
        && is_geometry_let(&args[0], functions, &HashSet::new(), &HashSet::new())
}

/// The names of an entity's conditionally declared members: every top-level
/// `Param`/`Let`/`Sub` carrying its own `where` clause, and every
/// `Param`/`Let`/`Sub` inside a guarded group, in either arm and at any depth,
/// whatever its own clause.
///
/// These are the members the compiler guards: `compile_per_decl_guard` in
/// `compile_entity`'s `Param`/`Let` arms, the `where`-clause `GuardState` of
/// its `Sub` arm, and `register_guarded_names`/`compile_block_guard`
/// (guards.rs) for groups. The set is entity-wide, not per group, because a
/// query in one group may read a name another group declares.
fn conditionally_declared_names(members: &[reify_ast::MemberDecl]) -> HashSet<String> {
    let mut names = HashSet::new();
    collect_conditionally_declared_names(members, false, &mut names);
    names
}

/// Insert into `names` each name `members` declares conditionally: under its
/// own `where` clause, or anywhere when `in_guarded_arm`. Every `MemberDecl`
/// kind is classified explicitly, so a new kind fails to compile here until
/// someone decides whether a guard can withhold the name it declares.
fn collect_conditionally_declared_names(
    members: &[reify_ast::MemberDecl],
    in_guarded_arm: bool,
    names: &mut HashSet<String>,
) {
    use reify_ast::MemberDecl;
    for member in members {
        let (name, where_clause) = match member {
            MemberDecl::Param(p) => (&p.name, &p.where_clause),
            MemberDecl::Let(l) => (&l.name, &l.where_clause),
            MemberDecl::Sub(s) => (&s.name, &s.where_clause),
            MemberDecl::GuardedGroup(group) => {
                collect_conditionally_declared_names(&group.members, true, names);
                collect_conditionally_declared_names(&group.else_members, true, names);
                continue;
            }
            // No guard withholds a name these declare: most declare none, this
            // compile ignores a `port`'s `where` clause, an exhaustive `match`
            // binds its name in every arm, and a `sketch` is refused outright.
            MemberDecl::Constraint(_)
            | MemberDecl::ConstraintInst(_)
            | MemberDecl::Minimize(_)
            | MemberDecl::Maximize(_)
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
            | MemberDecl::PurposeApplication(_) => continue,
        };
        if in_guarded_arm || where_clause.is_some() {
            names.insert(name.clone());
        }
    }
}

/// `true` iff any sub-expression of `expr` reads a name in `names`, as a bare
/// `Ident` or as a `self.<name>` access. Every child is walked, binder bodies
/// included, so a binder-bound name shadowing one in `names` only causes a
/// loud refusal, never a wrong lift.
fn reads_any_name(expr: &reify_ast::Expr, names: &HashSet<String>) -> bool {
    use reify_ast::ExprKind;
    let read_here = match &expr.kind {
        ExprKind::Ident(name) => names.contains(name),
        ExprKind::MemberAccess { object, member } => {
            matches!(&object.kind, ExprKind::Ident(object) if object == "self")
                && names.contains(member)
        }
        _ => false,
    };
    let mut found = read_here;
    for_each_child(expr, &mut |child| {
        found = found || reads_any_name(child, names);
    });
    found
}

/// What decides whether one entity's inline query is lifted: the compiled
/// functions that classify a geometry ctor, and the entity's `members`, whose
/// [`conditionally_declared_names`] `conditional_names` holds once the first
/// shape-hoistable call needs them. An entity with no such call never builds
/// the set.
#[derive(Clone, Copy)]
struct LiftScope<'a> {
    functions: &'a [CompiledFunction],
    members: &'a [reify_ast::MemberDecl],
    conditional_names: &'a OnceCell<HashSet<String>>,
}

impl LiftScope<'_> {
    /// `true` iff the call `name(args…)` is lifted into an unconditional
    /// `__geoq_<N>` let: it is shape-hoistable ([`is_hoistable_query_call`])
    /// and its argument reads no conditionally declared name, which an
    /// unconditional let could not resolve whenever that name's guard is
    /// false. The one predicate both the pre-scan and the rewrite use.
    fn lifts(&self, name: &str, args: &[reify_ast::Expr]) -> bool {
        is_hoistable_query_call(name, args, self.functions)
            && !reads_any_name(
                &args[0],
                self.conditional_names
                    .get_or_init(|| conditionally_declared_names(self.members)),
            )
    }
}

/// The coded Error for a call `name(args…)` that reached compilation with an
/// inline argument [`is_hoistable_query_call`] would have hoisted, or `None`
/// for any other call (task 10037).
///
/// Only the existing compile mode may ask: there, the entity's desugar has
/// already lifted every such call it can reach, so one still in place sits
/// where no hoist reaches, or reads a conditionally declared name
/// ([`LiftScope::lifts`]), and is never realized. The message names no
/// position-specific remedy: in a purpose body, a `let` of the purpose would
/// not realize either, so it points at a `let` of the structure.
pub(crate) fn unhoisted_query_error(
    name: &str,
    args: &[reify_ast::Expr],
    functions: &[CompiledFunction],
) -> Option<Diagnostic> {
    if !is_hoistable_query_call(name, args, functions) {
        return None;
    }
    Some(
        Diagnostic::error(format!(
            "the inline geometry argument of `{name}` is never realized in this position, so \
             `{name}` can never be evaluated here. Inline geometry arguments are lifted only \
             from the `let` values, `param` defaults and `constraint` predicates of a \
             structure's body and of its guarded groups, and from its top-level constraint-def \
             instantiations, never from a `forall` body or from inside a lambda, quantifier or \
             match arm, and only when they read no conditionally declared name (one declared in \
             a guarded group or under a `where` clause); declare the geometry as a `let` of the \
             structure, outside any guarded group or `where` clause and reading only \
             unconditionally declared names, and query that name"
        ))
        .with_code(DiagnosticCode::InlineGeometryQueryNotHoisted)
        .with_label(DiagnosticLabel::new(
            args[0].span,
            "this geometry is never realized here",
        )),
    )
}

/// Add a label at `instantiation` to every [`unhoisted_query_error`] among
/// `fresh`, the diagnostics compiling one instantiated constraint-def predicate
/// produced. The query's own label sits in the def body, which every
/// instantiation shares, so only this one names the call whose arguments were
/// refused.
pub(crate) fn label_unhoisted_queries_at_instantiation(
    fresh: &mut [Diagnostic],
    instantiation: SourceSpan,
) {
    for diagnostic in fresh
        .iter_mut()
        .filter(|d| d.code == Some(DiagnosticCode::InlineGeometryQueryNotHoisted))
    {
        diagnostic
            .labels
            .push(DiagnosticLabel::new(instantiation, "instantiated here"));
    }
}

/// Apply `f` to each DIRECT child expression of `expr` (read-only). Structural
/// enumeration; the mutable mirror is [`for_each_child_mut`] — keep the two arms
/// in lockstep. Modelled on `compile_builder::dot_chain_lint::walk_expr_depth`
/// (the authoritative current AST-child enumeration).
fn for_each_child<'e>(expr: &'e reify_ast::Expr, f: &mut dyn FnMut(&'e reify_ast::Expr)) {
    use reify_ast::{ExprKind, StringPart};
    match &expr.kind {
        ExprKind::MemberAccess { object, .. } => f(object),
        ExprKind::BinOp { left, right, .. } => {
            f(left);
            f(right);
        }
        ExprKind::UnOp { operand, .. } => f(operand),
        ExprKind::FunctionCall { args, .. } => {
            for a in args {
                f(a);
            }
        }
        ExprKind::Conditional {
            condition,
            then_branch,
            else_branch,
        } => {
            f(condition);
            f(then_branch);
            f(else_branch);
        }
        ExprKind::ListLiteral(elems) | ExprKind::SetLiteral(elems) => {
            for e in elems {
                f(e);
            }
        }
        ExprKind::MapLiteral(entries) => {
            for (k, v) in entries {
                f(k);
                f(v);
            }
        }
        ExprKind::IndexAccess { object, index } => {
            f(object);
            f(index);
        }
        ExprKind::Match { discriminant, arms } => {
            f(discriminant);
            for arm in arms {
                f(&arm.body);
            }
        }
        ExprKind::Lambda { body, .. } => f(body),
        ExprKind::Quantifier {
            collection,
            predicate,
            ..
        } => {
            f(collection);
            f(predicate);
        }
        ExprKind::AdHocSelector { base, args, .. } => {
            f(base);
            for a in args {
                f(a);
            }
        }
        ExprKind::QualifiedAccess { qualifier, .. } => f(qualifier),
        ExprKind::InstanceQualifiedAccess { object, qualified } => {
            f(object);
            f(qualified);
        }
        ExprKind::Range { lower, upper, .. } => {
            if let Some(l) = lower {
                f(l);
            }
            if let Some(u) = upper {
                f(u);
            }
        }
        ExprKind::TraitMethodCall { object, args, .. } => {
            f(object);
            for a in args {
                f(a);
            }
        }
        ExprKind::TraitStaticCall { args, .. } => {
            for a in args {
                f(a);
            }
        }
        ExprKind::VariantConstruct { fields, .. } => {
            for (_, v) in fields {
                f(v);
            }
        }
        ExprKind::InterpolatedString(parts) => {
            for part in parts {
                if let StringPart::Hole(e) = part {
                    f(e);
                }
            }
        }
        ExprKind::Auto { params, .. } => {
            for (_, v) in params {
                f(v);
            }
        }
        ExprKind::NumberLiteral { .. }
        | ExprKind::QuantityLiteral { .. }
        | ExprKind::StringLiteral(_)
        | ExprKind::BoolLiteral(_)
        | ExprKind::Undef
        | ExprKind::EnumAccess { .. }
        | ExprKind::Ident(_) => {}
    }
}

/// Apply `f` to each DIRECT child expression of `expr` (mutable). Structural
/// enumeration mirror of [`for_each_child`] — keep the two arms in lockstep.
fn for_each_child_mut(expr: &mut reify_ast::Expr, f: &mut dyn FnMut(&mut reify_ast::Expr)) {
    use reify_ast::{ExprKind, StringPart};
    match &mut expr.kind {
        ExprKind::MemberAccess { object, .. } => f(object),
        ExprKind::BinOp { left, right, .. } => {
            f(left);
            f(right);
        }
        ExprKind::UnOp { operand, .. } => f(operand),
        ExprKind::FunctionCall { args, .. } => {
            for a in args {
                f(a);
            }
        }
        ExprKind::Conditional {
            condition,
            then_branch,
            else_branch,
        } => {
            f(condition);
            f(then_branch);
            f(else_branch);
        }
        ExprKind::ListLiteral(elems) | ExprKind::SetLiteral(elems) => {
            for e in elems {
                f(e);
            }
        }
        ExprKind::MapLiteral(entries) => {
            for (k, v) in entries {
                f(k);
                f(v);
            }
        }
        ExprKind::IndexAccess { object, index } => {
            f(object);
            f(index);
        }
        ExprKind::Match { discriminant, arms } => {
            f(discriminant);
            for arm in arms {
                f(&mut arm.body);
            }
        }
        ExprKind::Lambda { body, .. } => f(body),
        ExprKind::Quantifier {
            collection,
            predicate,
            ..
        } => {
            f(collection);
            f(predicate);
        }
        ExprKind::AdHocSelector { base, args, .. } => {
            f(base);
            for a in args {
                f(a);
            }
        }
        ExprKind::QualifiedAccess { qualifier, .. } => f(qualifier),
        ExprKind::InstanceQualifiedAccess { object, qualified } => {
            f(object);
            f(qualified);
        }
        ExprKind::Range { lower, upper, .. } => {
            if let Some(l) = lower {
                f(l);
            }
            if let Some(u) = upper {
                f(u);
            }
        }
        ExprKind::TraitMethodCall { object, args, .. } => {
            f(object);
            for a in args {
                f(a);
            }
        }
        ExprKind::TraitStaticCall { args, .. } => {
            for a in args {
                f(a);
            }
        }
        ExprKind::VariantConstruct { fields, .. } => {
            for (_, v) in fields {
                f(v);
            }
        }
        ExprKind::InterpolatedString(parts) => {
            for part in parts {
                if let StringPart::Hole(e) = part {
                    f(e);
                }
            }
        }
        ExprKind::Auto { params, .. } => {
            for (_, v) in params {
                f(v);
            }
        }
        ExprKind::NumberLiteral { .. }
        | ExprKind::QuantityLiteral { .. }
        | ExprKind::StringLiteral(_)
        | ExprKind::BoolLiteral(_)
        | ExprKind::Undef
        | ExprKind::EnumAccess { .. }
        | ExprKind::Ident(_) => {}
    }
}

/// Does `expr` introduce a name binding over its own sub-expressions?
///
/// Exactly three `ExprKind` variants do: `Lambda` (its `LambdaParam` names bind
/// over the body), `Quantifier` (its `variable` binds over the collection's
/// element in the predicate), and `Match` (an arm's
/// `MatchPattern::VariantBind { binders }` names bind over that arm's body).
/// `Auto { params }` is named-argument syntax, not a binder.
///
/// This is the binder-level scope guard for the inline geometry-query hoist
/// (task 5345). [`hoist_queries_in_expr`] lifts a matched query's arg[0]
/// **verbatim** out to the STRUCTURE member list, where any identifier bound by
/// an enclosing lambda param / quantifier variable / match-pattern binder would
/// be UNBOUND — turning a cell that merely evaluated to `Value::Undef` into hard
/// `unresolved name` Error diagnostics plus a bogus product realization injected
/// into the template's export set.
///
/// Deliberately a per-VARIANT structural classification, not a free-identifier
/// analysis: binder-FREE sub-positions of these nodes (a `Quantifier`'s
/// `collection`, a `Match` discriminant, a binder-less arm body) are left
/// un-hoisted too, even though they would be safe. That is conservative and
/// loud — in the existing compile mode such a query is the coded compile Error
/// [`unhoisted_query_error`] builds (task 10037), whose remedy is a `let` of
/// the structure, so nothing is forgone silently. A free-identifier check would
/// add a whole scope-tracking surface for an exotic payoff.
///
/// The `false` arm is written out EXHAUSTIVELY with no `_ =>` catch-all (the
/// style [`for_each_child`] already uses): a future binder-introducing
/// `ExprKind` must then fail to compile until someone classifies it here, rather
/// than silently reopening this hole.
fn expr_introduces_binder(expr: &reify_ast::Expr) -> bool {
    use reify_ast::ExprKind;
    match &expr.kind {
        ExprKind::Lambda { .. } | ExprKind::Quantifier { .. } | ExprKind::Match { .. } => true,
        ExprKind::NumberLiteral { .. }
        | ExprKind::QuantityLiteral { .. }
        | ExprKind::StringLiteral(_)
        | ExprKind::BoolLiteral(_)
        | ExprKind::Ident(_)
        | ExprKind::BinOp { .. }
        | ExprKind::UnOp { .. }
        | ExprKind::FunctionCall { .. }
        | ExprKind::MemberAccess { .. }
        | ExprKind::EnumAccess { .. }
        | ExprKind::Conditional { .. }
        | ExprKind::ListLiteral(_)
        | ExprKind::SetLiteral(_)
        | ExprKind::MapLiteral(_)
        | ExprKind::IndexAccess { .. }
        | ExprKind::Auto { .. }
        | ExprKind::Undef
        | ExprKind::AdHocSelector { .. }
        | ExprKind::QualifiedAccess { .. }
        | ExprKind::InstanceQualifiedAccess { .. }
        | ExprKind::Range { .. }
        | ExprKind::TraitMethodCall { .. }
        | ExprKind::TraitStaticCall { .. }
        | ExprKind::VariantConstruct { .. }
        | ExprKind::InterpolatedString(_) => false,
    }
}

/// Read-only: does any sub-expression of `expr` contain an inline
/// geometry-query call `scope` lifts ([`LiftScope::lifts`])? Drives the cheap
/// pre-scan so the common path (no inline query) clones nothing.
///
/// Scoped identically to [`hoist_queries_in_expr`] — the two MUST stay in
/// lockstep, since this pre-scan drives the member-clone decision while the
/// rewrite drives the actual hoist, and a guard on only one would leave them
/// disagreeing about which members carry hoistable work. In particular a
/// binder-introducing node ([`expr_introduces_binder`]) is opaque here too.
fn expr_has_hoistable_query(expr: &reify_ast::Expr, scope: LiftScope<'_>) -> bool {
    if expr_introduces_binder(expr) {
        return false;
    }
    if let reify_ast::ExprKind::FunctionCall { name, args, .. } = &expr.kind
        && scope.lifts(name, args)
    {
        return true;
    }
    let mut found = false;
    for_each_child(expr, &mut |child| {
        found = found || expr_has_hoistable_query(child, scope);
    });
    found
}

/// Post-order in-place rewrite: hoist every whole-handle geometry query in
/// `expr` that `scope` lifts ([`LiftScope::lifts`]) into a synthetic geometry let appended to `out` (a
/// `__geoq_<*counter>` let carrying arg[0] verbatim), replacing arg[0] with an
/// `Ident` to it. Children are visited first so both leaves of e.g.
/// `volume(a) + area(b)` are hoisted. In-place mutation: an `ExprKind` not
/// enumerated by [`for_each_child_mut`] is left untouched — a missed nested
/// query reaches compilation un-hoisted and is refused there
/// ([`unhoisted_query_error`]), never silent corruption.
///
/// A binder-introducing node ([`expr_introduces_binder`]) is OPAQUE: neither
/// descended nor rewritten, because arg[0] is lifted verbatim to the STRUCTURE
/// member list where a lambda param / quantifier variable / match-pattern binder
/// would be unbound. [`expr_has_hoistable_query`] carries the same guard — keep
/// the two in lockstep. Note this is scoped at BOTH levels: only member-level
/// `Let` values, `Param` defaults and `Constraint` predicates are descended (see
/// [`desugar_inline_geometry_query_args`]), and within those, only binder-free
/// sub-expressions.
fn hoist_queries_in_expr(
    expr: &mut reify_ast::Expr,
    counter: &mut usize,
    scope: LiftScope<'_>,
    out: &mut Vec<reify_ast::MemberDecl>,
    minted: &mut HashSet<String>,
) {
    if expr_introduces_binder(expr) {
        return;
    }
    for_each_child_mut(expr, &mut |child| {
        hoist_queries_in_expr(child, counter, scope, out, minted);
    });
    if let reify_ast::ExprKind::FunctionCall { name, args, .. } = &mut expr.kind
        && scope.lifts(name, args)
    {
        let syn_name = format!("{GEOMETRY_QUERY_HOIST_PREFIX}{}", *counter);
        *counter += 1;
        let arg0_span = args[0].span;
        let hoisted = std::mem::replace(
            &mut args[0],
            reify_ast::Expr {
                kind: reify_ast::ExprKind::Ident(syn_name.clone()),
                span: arg0_span,
            },
        );
        minted.insert(syn_name.clone());
        out.push(make_synthetic_geometry_let(syn_name, hoisted, arg0_span));
    }
}

/// Mint a synthetic geometry `let __geoq_N = <value>`.
///
/// The AST `LetDecl` deliberately carries NO distinguishing modifier: `is_aux`
/// stays `false` because `aux` is the wrong axis (see
/// [`crate::RealizationDecl::is_query_only`]). The synthetic realization is
/// instead tagged `is_query_only: true` at lowering, keyed off the exact set of
/// names minted here — never off a name-prefix guess — so a user-authored
/// `let __geoq_0 = box(...)` is unaffected.
///
/// The AST `content_hash` is not load-bearing (the template hash is rebuilt
/// from compiled exprs), but a name-derived hash keeps it deterministic.
fn make_synthetic_geometry_let(
    name: String,
    value: reify_ast::Expr,
    span: SourceSpan,
) -> reify_ast::MemberDecl {
    reify_ast::MemberDecl::Let(reify_ast::LetDecl {
        content_hash: ContentHash::of_str(&name),
        name,
        doc: None,
        is_pub: false,
        is_priv: false,
        is_aux: false,
        type_expr: None,
        value,
        where_clause: None,
        annotations: Vec::new(),
        span,
    })
}

/// The expression of `member` the inline geometry-query hoist descends (`Let`
/// value / `Param` default / `Constraint` predicate), or `None` for any other
/// member. [`hoist_scan_expr_mut`] is its mutable twin: the two name the same
/// members.
fn hoist_scan_expr(member: &reify_ast::MemberDecl) -> Option<&reify_ast::Expr> {
    match member {
        reify_ast::MemberDecl::Let(l) => Some(&l.value),
        reify_ast::MemberDecl::Param(p) => p.default.as_ref(),
        reify_ast::MemberDecl::Constraint(c) => Some(&c.expr),
        _ => None,
    }
}

/// Mutable twin of [`hoist_scan_expr`].
fn hoist_scan_expr_mut(member: &mut reify_ast::MemberDecl) -> Option<&mut reify_ast::Expr> {
    match member {
        reify_ast::MemberDecl::Let(l) => Some(&mut l.value),
        reify_ast::MemberDecl::Param(p) => p.default.as_mut(),
        reify_ast::MemberDecl::Constraint(c) => Some(&mut c.expr),
        _ => None,
    }
}

/// Read-only: does `member` carry hoistable work? A guarded group carries it
/// when any member of either arm does, recursively; any other member when its
/// [`hoist_scan_expr`] has a hoistable query. [`hoist_member`] is the rewrite
/// over the same members — keep the two in lockstep.
fn member_has_hoistable_query(member: &reify_ast::MemberDecl, scope: LiftScope<'_>) -> bool {
    match member {
        reify_ast::MemberDecl::GuardedGroup(group) => group
            .members
            .iter()
            .chain(&group.else_members)
            .any(|m| member_has_hoistable_query(m, scope)),
        _ => hoist_scan_expr(member).is_some_and(|e| expr_has_hoistable_query(e, scope)),
    }
}

/// Rewrite `member` in place, appending each `__geoq_<N>` let it mints to `out`.
/// A guarded group is descended through both arms, nested groups included, so
/// its lets land in `out` before the group itself is pushed. Visits exactly the
/// members [`member_has_hoistable_query`] scans.
fn hoist_member(
    member: &mut reify_ast::MemberDecl,
    counter: &mut usize,
    scope: LiftScope<'_>,
    out: &mut Vec<reify_ast::MemberDecl>,
    minted: &mut HashSet<String>,
) {
    if let reify_ast::MemberDecl::GuardedGroup(group) = member {
        for arm_member in group.members.iter_mut().chain(&mut group.else_members) {
            hoist_member(arm_member, counter, scope, out, minted);
        }
    } else if let Some(expr) = hoist_scan_expr_mut(member)
        && expr_has_hoistable_query(expr, scope)
    {
        hoist_queries_in_expr(expr, counter, scope, out, minted);
    }
}

/// Instantiated constraint-def predicates paired with their hoisted rewrites
/// (task 10037).
///
/// A constraint def's inline geometry ctor lives in the def body, while the
/// member-level `ConstraintInstDecl` carries only the def name and its
/// arguments, so the rewrite cannot be stored on the member.
/// [`desugar_inline_geometry_query_args`] records each top-level
/// instantiation's predicates (as instantiated by its `instantiate` callback)
/// with their rewrite, and the instantiation's expansion looks its own
/// instantiated predicates up again. A key is the instantiated predicates
/// themselves, compared exactly: the same expressions compiled in the same
/// entity scope mean the same geometry, so a hit is always the right rewrite.
#[derive(Debug, Default)]
pub(crate) struct InstantiationHoists {
    entries: Vec<(Vec<reify_ast::Expr>, Vec<reify_ast::Expr>)>,
}

impl InstantiationHoists {
    /// The hoisted rewrite of `instantiated`, or `None` when no inline query
    /// was hoisted out of those predicates.
    pub(crate) fn rewritten(&self, instantiated: &[reify_ast::Expr]) -> Option<&[reify_ast::Expr]> {
        self.entries
            .iter()
            .find(|(key, _)| key.as_slice() == instantiated)
            .map(|(_, rewritten)| rewritten.as_slice())
    }
}

/// What [`desugar_inline_geometry_query_args`] produced for one entity.
pub(crate) struct DesugaredMembers {
    /// The rewritten member list, minted `__geoq_<N>` lets included.
    pub(crate) members: Vec<reify_ast::MemberDecl>,
    /// The EXACT set of synthetic `__geoq_<N>` names minted. Realization
    /// lowering keys [`crate::RealizationDecl::is_query_only`] off this set
    /// rather than off a `__geoq_` name-prefix test, so a user-authored
    /// `let __geoq_0 = box(...)` keeps ordinary product-geometry semantics.
    pub(crate) query_only_names: HashSet<String>,
    /// The rewritten predicates of every top-level constraint-def
    /// instantiation that hoisted anything.
    pub(crate) instantiation_hoists: InstantiationHoists,
}

/// The predicates `instantiate` yields for a `ConstraintInst` `member` when
/// any of them carries a query `scope` lifts; `None` for any other member.
fn hoistable_instantiation(
    member: &reify_ast::MemberDecl,
    scope: LiftScope<'_>,
    instantiate: &dyn Fn(&reify_ast::ConstraintInstDecl) -> Option<Vec<reify_ast::Expr>>,
) -> Option<Vec<reify_ast::Expr>> {
    let reify_ast::MemberDecl::ConstraintInst(inst) = member else {
        return None;
    };
    instantiate(inst).filter(|predicates| {
        predicates
            .iter()
            .any(|predicate| expr_has_hoistable_query(predicate, scope))
    })
}

/// Desugar inline geometry-query arguments into synthetic geometry lets
/// (task 5345). For each member whose [`hoist_scan_expr`] (`Let` value /
/// `Param` default / `Constraint` predicate) contains a hoistable whole-handle
/// query, mint the `__geoq_<N>` geometry let(s) immediately BEFORE the
/// consuming member and rewrite the query arg[0] to reference them. Synthetic
/// names are minted from a single structure-scoped counter in source+post-order.
///
/// Returns `None` when no member carries an inline geometry-query arg (the
/// common path); it then allocates nothing beyond what `instantiate` builds
/// for the entity's `ConstraintInst` members.
///
/// The rewritten member list becomes the single source consumed by all
/// downstream `structure.members` walks in `compile_entity` (entity.rs).
/// Member-level reach:
/// - top-level `Let`/`Param`/`Constraint` members;
/// - the same members inside a guarded group (`where <guard> { … } else { … }`),
///   through both arms and nested groups (task 10037). Their lets are minted at
///   the TOP LEVEL, immediately before the outermost group, because a geometry
///   let inside a guarded arm emits no realization;
/// - top-level constraint-def instantiations (task 10037). `instantiate`
///   yields an instantiation's def predicates with its arguments substituted,
///   or `None` when it will not expand. The lets their queries hoist are
///   minted immediately before the `ConstraintInst` member, which is kept
///   unchanged; the rewritten predicates go to
///   [`DesugaredMembers::instantiation_hoists`] for its expansion to read.
///
/// Not descended: a `ConstraintInst` inside a guarded group (the guarded
/// member compiler drops it, so a let minted for it would realize for
/// nothing) and match-cluster members.
///
/// Every lifted let is unconditional, so at every one of these lift points a
/// query whose argument reads a conditionally declared name
/// ([`conditionally_declared_names`]) is left in place, to be refused by
/// [`unhoisted_query_error`]. Lifting it under its guard would need guard-gated
/// realization, which #8450 owns.
///
/// The consuming member's guard is never consulted, neither its own `where`
/// clause nor its group's guard. The synthetic realization is therefore
/// unguarded: a known gap, not a
/// contract, owned by #8450 and pinned by
/// `known_gap_constraint_where_guard_does_not_gate_its_hoisted_realization`,
/// `known_gap_guarded_group_does_not_gate_its_hoisted_realization` and
/// `known_gap_where_guarded_constraint_def_instantiation_does_not_gate_its_hoisted_realization`
/// (`tests/harness_geometry_solver/geometry_query_inline_arg_tests.rs`).
///
/// The scope is bounded at TWO levels, both because a hoisted arg[0] is lifted
/// verbatim to the STRUCTURE member list: at the member level as above, and
/// within a member's expression at every binder-introducing node — a lambda,
/// quantifier, or match arm ([`expr_introduces_binder`]), whose bound names would
/// be unbound at member scope.
pub(crate) fn desugar_inline_geometry_query_args(
    members: &[reify_ast::MemberDecl],
    functions: &[CompiledFunction],
    instantiate: &dyn Fn(&reify_ast::ConstraintInstDecl) -> Option<Vec<reify_ast::Expr>>,
) -> Option<DesugaredMembers> {
    let conditional_names = OnceCell::new();
    let scope = LiftScope {
        functions,
        members,
        conditional_names: &conditional_names,
    };
    let has_any = members.iter().any(|m| {
        member_has_hoistable_query(m, scope)
            || hoistable_instantiation(m, scope, instantiate).is_some()
    });
    if !has_any {
        return None;
    }

    let mut out: Vec<reify_ast::MemberDecl> = Vec::with_capacity(members.len());
    let mut minted: HashSet<String> = HashSet::new();
    let mut instantiation_hoists = InstantiationHoists::default();
    let mut counter: usize = 0;
    for member in members {
        if let Some(instantiated) = hoistable_instantiation(member, scope, instantiate) {
            if instantiation_hoists.rewritten(&instantiated).is_none() {
                let mut rewritten = instantiated.clone();
                for predicate in &mut rewritten {
                    hoist_queries_in_expr(predicate, &mut counter, scope, &mut out, &mut minted);
                }
                instantiation_hoists.entries.push((instantiated, rewritten));
            }
            out.push(member.clone());
            continue;
        }
        let mut member = member.clone();
        hoist_member(&mut member, &mut counter, scope, &mut out, &mut minted);
        out.push(member);
    }
    Some(DesugaredMembers {
        members: out,
        query_only_names: minted,
        instantiation_hoists,
    })
}
