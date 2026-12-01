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
//! are members of their own, each judged as it is lowered.

use reify_ast::{Expr, ExprKind, LetDecl, MemberDecl, StringPart};
use reify_core::{Diagnostic, DiagnosticCode, DiagnosticLabel, SourceSpan};

use crate::definition_scope::declares;
use crate::group::held_branches;
use crate::module_context::SubTarget;

/// The coded error that the braces of the sub `sub`, written by the
/// definition `writer`, cannot hold the member `decl`; `None` for a member
/// they hold.
pub(crate) fn rejection(decl: &MemberDecl, sub: &str, writer: &str) -> Option<Diagnostic> {
    let (code, message, span) = forbidden(decl, sub).or_else(|| {
        let span = written_auto(decl)?;
        let moved = match decl {
            MemberDecl::Let(_) => "the `let`",
            _ => "it",
        };
        let message = format!(
            "`auto` in a {} in the braces of `{sub}`; write {moved} in `{writer}` and pass it",
            form_name(decl)
        );
        Some((DiagnosticCode::AutoInSubBraces, message, span))
    })?;
    Some(
        Diagnostic::error(message)
            .with_code(code)
            .with_label(DiagnosticLabel::new(span, "in a sub's braces")),
    )
}

/// The coded error of each of `lets`, written in the braces of the sub `sub`,
/// whose name a member of the sub's definition `target` declares: a bare
/// name there would bind to both.
pub(crate) fn repeated_lets(
    lets: &[&LetDecl],
    sub: &str,
    target: &SubTarget<'_>,
) -> Vec<Diagnostic> {
    let definition = target.name.name().as_str();
    lets.iter()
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

/// Each `let` of `members`, those its groups' branches hold included, in
/// source order.
pub(crate) fn written_lets<'d>(
    members: impl IntoIterator<Item = &'d MemberDecl>,
    into: &mut Vec<&'d LetDecl>,
) {
    for member in members {
        if let MemberDecl::Let(binding) = member {
            into.push(binding);
        }
        for branch in held_branches(member) {
            written_lets(branch, into);
        }
    }
}

/// The code, message and span of a form the braces of `sub` cannot hold.
fn forbidden(decl: &MemberDecl, sub: &str) -> Option<(DiagnosticCode, String, SourceSpan)> {
    let declaration = |kind: &str, name: &str, span: SourceSpan| {
        let message = format!(
            "'{kind}' declaration '{name}' is not permitted in a specialization scope (spec §8.7)"
        );
        Some((DiagnosticCode::SpecializationForbiddenDecl, message, span))
    };
    let form = |span: SourceSpan| {
        let message = format!(
            "a {} cannot be written in the braces of `{sub}`",
            form_name(decl)
        );
        Some((DiagnosticCode::MemberFormForbiddenInBraces, message, span))
    };
    match decl {
        MemberDecl::Param(param) => declaration("param", &param.name, param.span),
        MemberDecl::Port(port) => declaration("port", &port.name, port.span),
        MemberDecl::Sub(declared) => declaration("sub", &declared.name, declared.span),
        MemberDecl::Fn(function) => form(function.span),
        MemberDecl::MetaBlock(meta) => form(meta.span),
        MemberDecl::MatchArmDeclGroup(group) => form(group.span),
        MemberDecl::Sketch(sketch) => form(sketch.span),
        MemberDecl::AssociatedType(associated) => form(associated.span),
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
/// is: a `let`'s value, a constraint's verdict, an applied constraint
/// definition's arguments, an objective, or its guard's condition.
fn written_auto(decl: &MemberDecl) -> Option<SourceSpan> {
    own_expressions(decl)
        .into_iter()
        .flat_map(subexpressions)
        .find(|expr| matches!(expr.kind, ExprKind::Auto { .. }))
        .map(|expr| expr.span)
}

/// The expressions the member `decl` writes of its own, in source order.
fn own_expressions(decl: &MemberDecl) -> Vec<&Expr> {
    let (written, guard): (Vec<&Expr>, _) = match decl {
        MemberDecl::Let(binding) => (vec![&binding.value], binding.where_clause.as_ref()),
        MemberDecl::Constraint(constraint) => {
            (vec![&constraint.expr], constraint.where_clause.as_ref())
        }
        MemberDecl::ConstraintInst(applied) => (
            applied.args.iter().map(|(_, value)| value).collect(),
            applied.where_clause.as_ref(),
        ),
        MemberDecl::Minimize(objective) => (vec![&objective.expr], objective.where_clause.as_ref()),
        MemberDecl::Maximize(objective) => (vec![&objective.expr], objective.where_clause.as_ref()),
        MemberDecl::GuardedGroup(group) => (vec![&group.condition], None),
        MemberDecl::Param(_)
        | MemberDecl::Port(_)
        | MemberDecl::Sub(_)
        | MemberDecl::Fn(_)
        | MemberDecl::MetaBlock(_)
        | MemberDecl::MatchArmDeclGroup(_)
        | MemberDecl::Sketch(_)
        | MemberDecl::AssociatedType(_)
        | MemberDecl::PurposeApplication(_)
        | MemberDecl::Connect(_)
        | MemberDecl::Chain(_)
        | MemberDecl::Relate(_)
        | MemberDecl::ForallConnect(_)
        | MemberDecl::ForallConstraint(_) => (Vec::new(), None),
    };
    written
        .into_iter()
        .chain(guard.map(|clause| &clause.condition))
        .collect()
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
