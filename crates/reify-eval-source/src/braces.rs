//! What a sub's braces may hold (PRD 5.7, the table "What a sub's braces may
//! hold"). Every member form parses there; on this output each is compiled
//! or is a coded error, and none is dropped: a rejected member stays in the
//! braces' table, with no units.
//!
//! A `param`, `port` or `sub` is `SpecializationForbiddenDecl`, as the
//! existing compile reports it. A `fn`, a `meta` block, a `match` with
//! declarations, a `sketch` and an associated type are
//! `MemberFormForbiddenInBraces`: each belongs to a definition, and the
//! braces are none. An `auto` written anywhere in a member's own expressions
//! is `AutoInSubBraces`: the `auto` is in the writer's text and the member
//! would be the sub's, so it has no single owner. A `where` block's members
//! are members of their own, each judged as it is lowered, unless the braces
//! reject the block: what a rejected member holds is rejected with it, and
//! judged no further.

use reify_ast::{
    ConnectDecl, ConstraintDecl, ConstraintInstDecl, Expr, ExprKind, ForallConnectBody,
    ForallConstraintBody, LetDecl, MemberDecl, StringPart, WhereClause,
};
use reify_core::{Diagnostic, DiagnosticCode, DiagnosticLabel, SourceSpan};

use crate::definition_scope::declares;
use crate::group::held_branches;
use crate::module_context::SubTarget;

/// Why a sub's braces cannot hold a member.
enum Rejected<'d> {
    /// It declares what only a definition declares: the `param`, `port` or
    /// `sub` (`kind`) `name`.
    Declaration {
        kind: &'static str,
        name: &'d str,
        span: SourceSpan,
    },
    /// Its form belongs to a definition, and the braces are none.
    Form(SourceSpan),
    /// It writes an `auto`, there, in its own expressions.
    Auto(SourceSpan),
}

/// Whether the braces of a sub cannot hold the member `decl`.
pub(crate) fn rejects(decl: &MemberDecl) -> bool {
    rejected(decl).is_some()
}

/// The coded error that the braces of the sub `sub`, written by the
/// definition `writer`, cannot hold the member `decl`; `None` for a member
/// they hold.
pub(crate) fn rejection(decl: &MemberDecl, sub: &str, writer: &str) -> Option<Diagnostic> {
    let (code, message, span) = match rejected(decl)? {
        Rejected::Declaration { kind, name, span } => (
            DiagnosticCode::SpecializationForbiddenDecl,
            format!(
                "'{kind}' declaration '{name}' is not permitted in a specialization scope (spec §8.7)"
            ),
            span,
        ),
        Rejected::Form(span) => (
            DiagnosticCode::MemberFormForbiddenInBraces,
            format!(
                "a {} cannot be written in the braces of `{sub}`",
                form_name(decl)
            ),
            span,
        ),
        Rejected::Auto(span) => {
            let moved = match decl {
                MemberDecl::Let(_) => "the `let`",
                _ => "it",
            };
            (
                DiagnosticCode::AutoInSubBraces,
                format!(
                    "`auto` in a {} in the braces of `{sub}`; write {moved} in `{writer}` and pass it",
                    form_name(decl)
                ),
                span,
            )
        }
    };
    Some(
        Diagnostic::error(message)
            .with_code(code)
            .with_label(DiagnosticLabel::new(span, "in a sub's braces")),
    )
}

/// A `let` written in a sub's braces, and whether the braces reject it or a
/// member that holds it.
pub(crate) struct WrittenLet<'d> {
    pub(crate) binding: &'d LetDecl,
    pub(crate) rejected: bool,
}

/// Each `let` of `members`, the members of a sub's braces, those their
/// groups' branches hold included, in source order.
pub(crate) fn written_lets(members: &[MemberDecl]) -> Vec<WrittenLet<'_>> {
    let mut lets = Vec::new();
    collect_lets(members, false, &mut lets);
    lets
}

/// Each `let` of `members` into `into`; `held_by_rejected` says the braces
/// reject a member holding them.
fn collect_lets<'d>(
    members: &'d [MemberDecl],
    held_by_rejected: bool,
    into: &mut Vec<WrittenLet<'d>>,
) {
    for member in members {
        let rejected = held_by_rejected || rejects(member);
        if let MemberDecl::Let(binding) = member {
            into.push(WrittenLet { binding, rejected });
        }
        for branch in held_branches(member) {
            collect_lets(branch, rejected, into);
        }
    }
}

/// The coded error of each of `lets`, written in the braces of the sub `sub`,
/// whose name a member of the sub's definition `target` declares: a bare
/// name there would bind to both.
pub(crate) fn repeated_lets(
    lets: &[WrittenLet<'_>],
    sub: &str,
    target: &SubTarget<'_>,
) -> Vec<Diagnostic> {
    let definition = target.name.name().as_str();
    lets.iter()
        .map(|written| written.binding)
        .filter(|binding| declares(target.template, &binding.name))
        .map(|binding| {
            Diagnostic::error(format!(
                "`{}` is declared twice for `{sub}`, by `{definition}` and in the braces of `{sub}`",
                binding.name
            ))
            .with_code(DiagnosticCode::BracesLetRepeatsDefinitionMember)
            .with_label(DiagnosticLabel::new(binding.span, "in a sub's braces"))
        })
        .collect()
}

/// Why the braces cannot hold `decl`: its form, else an `auto` it writes.
fn rejected(decl: &MemberDecl) -> Option<Rejected<'_>> {
    forbidden(decl).or_else(|| written_auto(decl).map(Rejected::Auto))
}

/// Why the braces cannot hold a member of `decl`'s form; `None` for a form
/// they hold.
fn forbidden(decl: &MemberDecl) -> Option<Rejected<'_>> {
    match decl {
        MemberDecl::Param(param) => Some(Rejected::Declaration {
            kind: "param",
            name: &param.name,
            span: param.span,
        }),
        MemberDecl::Port(port) => Some(Rejected::Declaration {
            kind: "port",
            name: &port.name,
            span: port.span,
        }),
        MemberDecl::Sub(declared) => Some(Rejected::Declaration {
            kind: "sub",
            name: &declared.name,
            span: declared.span,
        }),
        MemberDecl::Fn(function) => Some(Rejected::Form(function.span)),
        MemberDecl::MetaBlock(meta) => Some(Rejected::Form(meta.span)),
        MemberDecl::MatchArmDeclGroup(group) => Some(Rejected::Form(group.span)),
        MemberDecl::Sketch(sketch) => Some(Rejected::Form(sketch.span)),
        MemberDecl::AssociatedType(associated) => Some(Rejected::Form(associated.span)),
        MemberDecl::Let(_)
        | MemberDecl::Constraint(_)
        | MemberDecl::ConstraintInst(_)
        | MemberDecl::PurposeApplication(_)
        | MemberDecl::Minimize(_)
        | MemberDecl::Maximize(_)
        | MemberDecl::GuardedGroup(_)
        | MemberDecl::Connect(_)
        | MemberDecl::Chain(_)
        | MemberDecl::Relate(_)
        | MemberDecl::ForallConnect(_)
        | MemberDecl::ForallConstraint(_) => None,
    }
}

/// The form `decl` writes, as a message names it.
fn form_name(decl: &MemberDecl) -> &'static str {
    match decl {
        MemberDecl::Param(_) => "`param`",
        MemberDecl::Let(_) => "`let`",
        MemberDecl::Constraint(_) | MemberDecl::ForallConstraint(_) => "constraint",
        MemberDecl::ConstraintInst(_) => "applied constraint definition",
        MemberDecl::PurposeApplication(_) => "applied purpose",
        MemberDecl::Sub(_) => "`sub`",
        MemberDecl::Minimize(_) => "`minimize`",
        MemberDecl::Maximize(_) => "`maximize`",
        MemberDecl::GuardedGroup(_) => "`where` block",
        MemberDecl::MatchArmDeclGroup(_) => "`match` with declarations",
        MemberDecl::AssociatedType(_) => "`type`",
        MemberDecl::Fn(_) => "`fn`",
        MemberDecl::Sketch(_) => "`sketch`",
        MemberDecl::Port(_) => "`port`",
        MemberDecl::Connect(_) => "`connect`",
        MemberDecl::Chain(_) => "`chain`",
        MemberDecl::MetaBlock(_) => "`meta` block",
        MemberDecl::ForallConnect(_) => "`forall` connection",
        MemberDecl::Relate(_) => "`relate` block",
    }
}

/// Where the first `auto` the member `decl` writes in its own expressions
/// is.
fn written_auto(decl: &MemberDecl) -> Option<SourceSpan> {
    own_expressions(decl)
        .into_iter()
        .flat_map(subexpressions)
        .find(|expr| matches!(expr.kind, ExprKind::Auto { .. }))
        .map(|expr| expr.span)
}

/// The expressions the member `decl` writes of its own, in source order: a
/// `let`'s value, a constraint's verdict, an applied constraint
/// definition's or purpose's arguments, an objective, a connection's ports
/// and parameters, a chain's links, a `relate` block's relations, a
/// `forall`'s collection and the expressions of its body, and the condition
/// of its guard. A form that only a definition holds writes none here.
fn own_expressions(decl: &MemberDecl) -> Vec<&Expr> {
    let mut written = Vec::new();
    match decl {
        MemberDecl::Let(binding) => {
            written.push(&binding.value);
            written.extend(condition_of(binding.where_clause.as_ref()));
        }
        MemberDecl::Constraint(constraint) => constraint_expressions(constraint, &mut written),
        MemberDecl::ConstraintInst(applied) => applied_expressions(applied, &mut written),
        MemberDecl::PurposeApplication(applied) => {
            written.extend(&applied.args);
            written.extend(condition_of(applied.where_clause.as_ref()));
        }
        MemberDecl::Minimize(objective) => {
            written.push(&objective.expr);
            written.extend(condition_of(objective.where_clause.as_ref()));
        }
        MemberDecl::Maximize(objective) => {
            written.push(&objective.expr);
            written.extend(condition_of(objective.where_clause.as_ref()));
        }
        MemberDecl::GuardedGroup(group) => written.push(&group.condition),
        MemberDecl::Connect(connect) => connect_expressions(connect, &mut written),
        MemberDecl::Chain(chain) => written.extend(&chain.elements),
        MemberDecl::Relate(relate) => written.extend(&relate.relations),
        MemberDecl::ForallConnect(forall) => {
            written.push(&forall.collection);
            match &forall.body {
                ForallConnectBody::Connect(connect) => connect_expressions(connect, &mut written),
                ForallConnectBody::Chain(chain) => written.extend(&chain.elements),
            }
        }
        MemberDecl::ForallConstraint(forall) => {
            written.push(&forall.collection);
            match &forall.body {
                ForallConstraintBody::Constraint(constraint) => {
                    constraint_expressions(constraint, &mut written);
                }
                ForallConstraintBody::Instantiation(applied) => {
                    applied_expressions(applied, &mut written);
                }
            }
        }
        MemberDecl::Param(_)
        | MemberDecl::Port(_)
        | MemberDecl::Sub(_)
        | MemberDecl::Fn(_)
        | MemberDecl::MetaBlock(_)
        | MemberDecl::MatchArmDeclGroup(_)
        | MemberDecl::Sketch(_)
        | MemberDecl::AssociatedType(_) => {}
    }
    written
}

/// A constraint's verdict, then its guard's condition, into `into`.
fn constraint_expressions<'d>(constraint: &'d ConstraintDecl, into: &mut Vec<&'d Expr>) {
    into.push(&constraint.expr);
    into.extend(condition_of(constraint.where_clause.as_ref()));
}

/// An applied constraint definition's arguments, then its guard's
/// condition, into `into`.
fn applied_expressions<'d>(applied: &'d ConstraintInstDecl, into: &mut Vec<&'d Expr>) {
    into.extend(applied.args.iter().map(|(_, value)| value));
    into.extend(condition_of(applied.where_clause.as_ref()));
}

/// A connection's two ports, then its parameters, into `into`.
fn connect_expressions<'d>(connect: &'d ConnectDecl, into: &mut Vec<&'d Expr>) {
    into.push(&connect.left.expr);
    into.push(&connect.right.expr);
    into.extend(connect.params.iter().map(|(_, value)| value));
}

/// The condition of the guard `clause`, when one is written.
fn condition_of(clause: Option<&WhereClause>) -> Option<&Expr> {
    clause.map(|clause| &clause.condition)
}

/// `expr` and every expression inside it, each before those inside it.
fn subexpressions(expr: &Expr) -> Vec<&Expr> {
    let mut found = Vec::new();
    let mut pending = vec![expr];
    while let Some(next) = pending.pop() {
        found.push(next);
        pending.extend(children(next).into_iter().rev());
    }
    found
}

/// The expressions directly inside `expr`, in source order.
pub(crate) fn children(expr: &Expr) -> Vec<&Expr> {
    match &expr.kind {
        ExprKind::NumberLiteral { .. }
        | ExprKind::QuantityLiteral { .. }
        | ExprKind::StringLiteral(_)
        | ExprKind::BoolLiteral(_)
        | ExprKind::Ident(_)
        | ExprKind::EnumAccess { .. }
        | ExprKind::Undef => Vec::new(),
        ExprKind::BinOp { left, right, .. } => vec![&**left, &**right],
        ExprKind::UnOp { operand, .. } => vec![&**operand],
        ExprKind::FunctionCall { args, .. }
        | ExprKind::TraitStaticCall { args, .. }
        | ExprKind::ListLiteral(args)
        | ExprKind::SetLiteral(args) => args.iter().collect(),
        ExprKind::MemberAccess { object, .. } => vec![&**object],
        ExprKind::Conditional {
            condition,
            then_branch,
            else_branch,
        } => vec![&**condition, &**then_branch, &**else_branch],
        ExprKind::MapLiteral(entries) => entries.iter().flat_map(|(k, v)| [k, v]).collect(),
        ExprKind::IndexAccess { object, index } => vec![&**object, &**index],
        ExprKind::Match { discriminant, arms } => std::iter::once(&**discriminant)
            .chain(arms.iter().map(|arm| &arm.body))
            .collect(),
        ExprKind::Auto { params, .. } => params.iter().map(|(_, value)| value).collect(),
        ExprKind::Lambda { body, .. } => vec![&**body],
        ExprKind::Quantifier {
            collection,
            predicate,
            ..
        } => vec![&**collection, &**predicate],
        ExprKind::AdHocSelector { base, args, .. }
        | ExprKind::TraitMethodCall {
            object: base, args, ..
        } => std::iter::once(&**base).chain(args).collect(),
        ExprKind::QualifiedAccess { qualifier, .. } => vec![&**qualifier],
        ExprKind::InstanceQualifiedAccess { object, qualified } => vec![&**object, &**qualified],
        ExprKind::Range { lower, upper, .. } => {
            lower.iter().chain(upper).map(|bound| &**bound).collect()
        }
        ExprKind::VariantConstruct { fields, .. } => {
            fields.iter().map(|(_, value)| value).collect()
        }
        ExprKind::InterpolatedString(parts) => parts
            .iter()
            .filter_map(|part| match part {
                StringPart::Literal(_) => None,
                StringPart::Hole(hole) => Some(&**hole),
            })
            .collect(),
    }
}
