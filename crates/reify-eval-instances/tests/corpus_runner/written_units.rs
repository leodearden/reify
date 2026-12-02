//! What a corpus entry file writes, read from its syntax tree: the oracle the
//! unit scenarios check the second output against. It names the expression
//! each unit of a definition stands for.

use std::collections::HashMap;

use reify_ast::{Declaration, Expr, ExprKind, FnDef, MemberDecl, StringPart};
use reify_core::{ModulePath, PathName, SourceSpan};
use reify_eval_source::{Definition, Member, MemberOrigin, UnitId};

/// A structure or occurrence definition, or a trait, as the entry file
/// writes it.
pub struct WrittenDefinition {
    pub name: String,
    pub members: Vec<MemberDecl>,
    pub span: SourceSpan,
}

/// The declarations of an entry file the scenarios read.
pub struct WrittenModule {
    /// Its structure and occurrence definitions, in order.
    pub definitions: Vec<WrittenDefinition>,
    pub traits: Vec<WrittenDefinition>,
    /// Its top-level functions that have a body, in order.
    pub functions: Vec<FnDef>,
}

impl WrittenModule {
    pub fn parse(text: &str) -> Self {
        let mut module = Self {
            definitions: Vec::new(),
            traits: Vec::new(),
            functions: Vec::new(),
        };
        let parsed = reify_syntax::parse(text, ModulePath::single("corpus_entry"));
        for declaration in parsed.declarations {
            match declaration {
                Declaration::Structure(def) => module.definitions.push(WrittenDefinition {
                    name: def.name,
                    members: def.members,
                    span: def.span,
                }),
                Declaration::Occurrence(def) => module.definitions.push(WrittenDefinition {
                    name: def.name,
                    members: def.members,
                    span: def.span,
                }),
                Declaration::Trait(def) => module.traits.push(WrittenDefinition {
                    name: def.name,
                    members: def.members,
                    span: def.span,
                }),
                Declaration::Function(function) if function.body.is_some() => {
                    module.functions.push(function);
                }
                _ => {}
            }
        }
        module
    }

    /// The expression each unit of `definition` stands for, where the entry
    /// file writes it: the units of its own members, which `written` writes
    /// one to one and in order (scenario C6), and of those it inherits from a
    /// trait the entry file declares.
    pub fn unit_expressions<'w>(
        &'w self,
        written: &'w WrittenDefinition,
        definition: &Definition,
    ) -> Result<Vec<(UnitId, &'w Expr)>, String> {
        let own: Vec<&Member> = definition
            .members
            .iter()
            .filter(|member| member.origin == MemberOrigin::Own)
            .collect();
        if own.len() != written.members.len() {
            return Err(format!(
                "writes {} members, its table lists {} of its own",
                written.members.len(),
                own.len()
            ));
        }
        let mut members: Vec<(&MemberDecl, &Member)> = written.members.iter().zip(own).collect();
        members.extend(self.inherited_members(definition)?);
        Ok(members
            .into_iter()
            .flat_map(|(decl, member)| member_units(decl, member))
            .collect())
    }

    /// Each member `definition` inherits from a trait of the entry file, with
    /// the trait's member it lowers: the next of that trait's written members
    /// of the same name, or for a member that names nothing, the next of its
    /// written members that name nothing.
    fn inherited_members<'w, 'd>(
        &'w self,
        definition: &'d Definition,
    ) -> Result<Vec<(&'w MemberDecl, &'d Member)>, String> {
        let mut remaining: HashMap<(&str, Option<&str>), std::vec::IntoIter<&'w MemberDecl>> =
            HashMap::new();
        let mut members = Vec::new();
        for member in &definition.members {
            let MemberOrigin::Inherited(from) = &member.origin else {
                continue;
            };
            if from.module().is_some() {
                continue;
            }
            let trait_name = from.name().as_str();
            let Some(trait_written) = self.traits.iter().find(|t| t.name == trait_name) else {
                return Err(format!(
                    "inherits from `{trait_name}`, which is not written"
                ));
            };
            let name = member.name.as_ref().map(PathName::as_str);
            let decls = remaining.entry((trait_name, name)).or_insert_with(|| {
                let alike = trait_written
                    .members
                    .iter()
                    .filter(|decl| written_name(decl) == name);
                alike.collect::<Vec<_>>().into_iter()
            });
            let Some(decl) = decls.next() else {
                return Err(format!(
                    "inherits more members from `{trait_name}` than it writes"
                ));
            };
            members.push((decl, member));
        }
        Ok(members)
    }
}

/// The units the written member `decl` stands for, as its lowering `member`
/// names them: its guard's condition, its own expression, its arguments and
/// their guards' conditions, then the units of the members its branches hold,
/// then those of the members a sub's braces hold.
fn member_units<'w>(decl: &'w MemberDecl, member: &Member) -> Vec<(UnitId, &'w Expr)> {
    let guard = guard_condition(decl).zip(member.guard.and_then(|guard| guard.unit));
    let own = own_expression(decl).zip(member.unit);
    let arguments = argument_expressions(decl)
        .into_iter()
        .zip(&member.arguments)
        .flat_map(|((value, guard), argument)| {
            let value = argument.unit.map(|id| (value, id));
            let guard = guard.zip(argument.guard.and_then(|guard| guard.unit));
            value.into_iter().chain(guard)
        });
    let branches = branch_members(decl)
        .into_iter()
        .zip(&member.branches)
        .flat_map(|(decls, table)| {
            decls
                .into_iter()
                .zip(table)
                .flat_map(|(decl, member)| member_units(decl, member))
        });
    let braces = braces_members(decl)
        .into_iter()
        .zip(&member.braces)
        .flat_map(|(decls, table)| {
            decls
                .iter()
                .zip(table)
                .flat_map(|(decl, member)| member_units(decl, member))
        });
    guard
        .into_iter()
        .chain(own)
        .chain(arguments)
        .map(|(expr, id)| (id, expr))
        .chain(branches)
        .chain(braces)
        .collect()
}

/// The members a sub's braces hold besides its assignments; `None` for a
/// sub with no braces and every other form.
pub fn braces_members(decl: &MemberDecl) -> Option<&[MemberDecl]> {
    match decl {
        MemberDecl::Sub(sub) => sub.body.as_deref(),
        _ => None,
    }
}

/// The condition of the guard the member `decl` writes: its trailing
/// `where`'s, or its `where` block's.
fn guard_condition(decl: &MemberDecl) -> Option<&Expr> {
    let trailing = match decl {
        MemberDecl::Param(param) => param.where_clause.as_ref(),
        MemberDecl::Let(binding) => binding.where_clause.as_ref(),
        MemberDecl::Constraint(constraint) => constraint.where_clause.as_ref(),
        MemberDecl::ConstraintInst(applied) => applied.where_clause.as_ref(),
        MemberDecl::PurposeApplication(applied) => applied.where_clause.as_ref(),
        MemberDecl::Sub(sub) => sub.where_clause.as_ref(),
        MemberDecl::Minimize(objective) => objective.where_clause.as_ref(),
        MemberDecl::Maximize(objective) => objective.where_clause.as_ref(),
        MemberDecl::Port(port) => port.where_clause.as_ref(),
        MemberDecl::GuardedGroup(group) => return Some(&group.condition),
        _ => None,
    };
    trailing.map(|clause| &clause.condition)
}

/// The members each branch of the group `decl` holds: a `where` block's
/// then- and else-members, or a match's arms, one member each.
fn branch_members(decl: &MemberDecl) -> Vec<Vec<&MemberDecl>> {
    match decl {
        MemberDecl::GuardedGroup(group) => vec![
            group.members.iter().collect(),
            group.else_members.iter().collect(),
        ],
        MemberDecl::MatchArmDeclGroup(group) => group
            .arms
            .iter()
            .map(|arm| vec![arm.member.as_ref()])
            .collect(),
        _ => Vec::new(),
    }
}

/// The expression of the member `decl`'s own: a param's default, a let's
/// value or a constraint's verdict.
pub fn own_expression(decl: &MemberDecl) -> Option<&Expr> {
    match decl {
        MemberDecl::Param(param) => param.default.as_ref(),
        MemberDecl::Let(binding) => Some(&binding.value),
        MemberDecl::Constraint(constraint) => Some(&constraint.expr),
        _ => None,
    }
}

/// The arguments the member `decl` writes, in source order, each its value
/// and its guard's condition: a sub's call-form arguments then its braces
/// assignments, or an applied constraint definition's arguments.
fn argument_expressions(decl: &MemberDecl) -> Vec<(&Expr, Option<&Expr>)> {
    match decl {
        MemberDecl::Sub(sub) => sub
            .args
            .iter()
            .map(|(_, value)| (value, None))
            .chain(
                sub.guarded_spec_param_overrides()
                    .map(|(_, value, guard)| (value, guard.map(|clause| &clause.condition))),
            )
            .collect(),
        MemberDecl::ConstraintInst(applied) => applied
            .args
            .iter()
            .map(|(_, value)| (value, None))
            .collect(),
        _ => Vec::new(),
    }
}

/// The name the member `decl` declares, which hides an inherited member of
/// that name.
fn written_name(decl: &MemberDecl) -> Option<&str> {
    match decl {
        MemberDecl::Param(param) => Some(&param.name),
        MemberDecl::Let(binding) => Some(&binding.name),
        MemberDecl::Sub(sub) => Some(&sub.name),
        MemberDecl::AssociatedType(associated) => Some(&associated.name),
        MemberDecl::Fn(function) => Some(&function.name),
        MemberDecl::Port(port) => Some(&port.name),
        MemberDecl::Sketch(sketch) => Some(&sketch.name),
        MemberDecl::Constraint(_)
        | MemberDecl::ConstraintInst(_)
        | MemberDecl::Minimize(_)
        | MemberDecl::Maximize(_)
        | MemberDecl::GuardedGroup(_)
        | MemberDecl::MatchArmDeclGroup(_)
        | MemberDecl::Connect(_)
        | MemberDecl::Chain(_)
        | MemberDecl::MetaBlock(_)
        | MemberDecl::ForallConnect(_)
        | MemberDecl::ForallConstraint(_)
        | MemberDecl::Relate(_)
        | MemberDecl::PurposeApplication(_) => None,
    }
}

/// The expressions a function's text writes: its parameters' defaults, its
/// let bindings' values and its result.
pub fn function_expressions(function: &FnDef) -> Vec<&Expr> {
    let defaults = function
        .params
        .iter()
        .filter_map(|param| param.default.as_ref());
    let body = function.body.iter().flat_map(|body| {
        body.let_bindings
            .iter()
            .map(|binding| &binding.value)
            .chain([&body.result_expr])
    });
    defaults.chain(body).collect()
}

/// Whether `expr` calls one of `functions` by name.
pub fn calls(expr: &Expr, functions: &[&str]) -> bool {
    subexpressions(expr).into_iter().any(|inner| {
        matches!(&inner.kind, ExprKind::FunctionCall { name, .. } if functions.contains(&name.as_str()))
    })
}

/// Whether `expr` is a number, with or without a unit.
pub fn is_number(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::NumberLiteral { .. } | ExprKind::QuantityLiteral { .. }
    )
}

/// `expr` and every expression inside it, each before those inside it and
/// in source order.
pub fn subexpressions(expr: &Expr) -> Vec<&Expr> {
    let mut found = Vec::new();
    let mut pending = vec![expr];
    while let Some(next) = pending.pop() {
        found.push(next);
        pending.extend(children(next).into_iter().rev());
    }
    found
}

/// The expressions directly inside `expr`, in source order.
fn children(expr: &Expr) -> Vec<&Expr> {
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

/// Whether the span `outer` holds the span `inner`.
pub fn holds(outer: SourceSpan, inner: SourceSpan) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// `text` as a name, which the scenarios write only as identifiers.
pub fn identifier(text: &str) -> PathName {
    PathName::new(text).unwrap_or_else(|e| panic!("`{text}` is an identifier: {e:?}"))
}
