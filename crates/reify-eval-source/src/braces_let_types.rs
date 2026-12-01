//! The type of each `let` a sub's braces write (PRD 5.2, 5.4). A typed
//! `let` has its written type. An untyped one has its value's type, from one
//! compile that is also its unit. That compile runs once every untyped `let`
//! of the same braces its value names by a bare name has been typed, so
//! each name it reads resolves as it does against every `let` of the braces;
//! ties go in source order. Untyped `let`s reading each other in a ring have
//! no type to give: each on the ring is an `UnresolvedType` error, and is
//! typed `Error`. A `let` the braces reject, or one a rejected member holds,
//! is not compiled here: its rejection is its diagnostic.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use reify_ast::{Expr, ExprKind, LetDecl, MatchPattern, MemberDecl};
use reify_compiler::{CompilationScope, CompiledSourceUnit, SourceUnitNames};
use reify_core::{Diagnostic, DiagnosticCode, DiagnosticLabel, Type};

use crate::braces;
use crate::group::held_branches;
use crate::local_scope::LocalScope;
use crate::module_context::ModuleContext;

/// The braces whose `let`s are typed, and what types them.
pub(crate) struct WrittenBraces<'a, 'm> {
    /// The sub whose braces they are.
    pub(crate) sub: &'a str,
    /// The definition that wrote the braces.
    pub(crate) writer: &'a str,
    /// The module whose text the braces are, which resolves a written type.
    pub(crate) text: &'a ModuleContext<'m>,
    /// The writer's type parameters.
    pub(crate) type_params: &'a HashSet<String>,
    /// The scopes of the sub's definition and of the writer, which bind the
    /// braces' names; `None` where no scope binds them, and an untyped `let`
    /// then has no type.
    pub(crate) scopes: Option<(&'a CompilationScope<'a>, &'a CompilationScope<'a>)>,
}

/// The type of each `let` of a sub's braces, and the compile that typed
/// each untyped one.
pub(crate) struct BracesLetTypes<'d> {
    types: BTreeMap<String, Type>,
    compiles: Vec<(&'d LetDecl, CompiledSourceUnit)>,
}

impl BracesLetTypes<'_> {
    /// The type of each `let` the braces write, by name.
    pub(crate) fn types(&self) -> &BTreeMap<String, Type> {
        &self.types
    }

    /// The compile that typed the untyped `let` `binding`, which is its
    /// unit; `None` for a `let` not typed by a compile.
    pub(crate) fn compiled(&self, binding: &LetDecl) -> Option<&CompiledSourceUnit> {
        self.compiles
            .iter()
            .find(|(typed, _)| std::ptr::eq(*typed, binding))
            .map(|(_, compiled)| compiled)
    }
}

/// The types of the `let`s `members`, the members of the braces `braces`,
/// write. Each compile's diagnostics, and each ring's, go to `diagnostics`.
pub(crate) fn of<'d>(
    members: &'d [MemberDecl],
    braces: &WrittenBraces<'_, '_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> BracesLetTypes<'d> {
    let mut lets = Vec::new();
    judged_lets(members, false, braces, &mut lets);
    let mut types: Vec<Option<Type>> = lets
        .iter()
        .map(|written| {
            let type_expr = written.binding.type_expr.as_ref()?;
            Some(
                braces
                    .text
                    .written_types()
                    .resolve(type_expr, braces.type_params)
                    .unwrap_or(Type::Error),
            )
        })
        .collect();
    let mut compiles = Vec::new();
    if let Some((target, writer)) = braces.scopes {
        for (at, written) in lets.iter().enumerate() {
            if written.rejected && types[at].is_none() {
                types[at] = Some(Type::Error);
            }
        }
        let reads = untyped_reads(&lets, &types);
        for ring in rings(&reads) {
            for &at in &ring {
                diagnostics.push(ring_error(&lets, &ring, at, braces.sub));
                types[at] = Some(Type::Error);
            }
        }
        while let Some(at) = (0..lets.len())
            .find(|&at| types[at].is_none() && reads[at].iter().all(|&read| types[read].is_some()))
        {
            let typed_so_far = by_name(&lets, &types);
            let scope = LocalScope {
                scope: target,
                names: SourceUnitNames::Braces {
                    lets: &typed_so_far,
                    writer,
                },
                text: braces.text,
            };
            let binding = lets[at].binding;
            let compiled = scope.compile(&binding.value, None, diagnostics);
            types[at] = Some(compiled.expr.result_type.clone());
            compiles.push((binding, compiled));
        }
    }
    BracesLetTypes {
        types: by_name(&lets, &types),
        compiles,
    }
}

/// A `let` the braces write, and whether they reject it or a member that
/// holds it.
struct JudgedLet<'d> {
    binding: &'d LetDecl,
    rejected: bool,
}

/// Each `let` of `members`, those its groups' branches hold included, in
/// source order; one is rejected when the braces reject it, a member holding
/// it, or `held_by_rejected` says one enclosing `members` is.
fn judged_lets<'d>(
    members: &'d [MemberDecl],
    held_by_rejected: bool,
    braces: &WrittenBraces<'_, '_>,
    into: &mut Vec<JudgedLet<'d>>,
) {
    for member in members {
        let rejected =
            held_by_rejected || braces::rejection(member, braces.sub, braces.writer).is_some();
        if let MemberDecl::Let(binding) = member {
            into.push(JudgedLet { binding, rejected });
        }
        for branch in held_branches(member) {
            judged_lets(branch, rejected, braces, into);
        }
    }
}

/// For each `let` of `lets`, the untyped `let`s its value names by a bare
/// name, those `types` already types aside; empty for a `let` `types` types.
fn untyped_reads(lets: &[JudgedLet<'_>], types: &[Option<Type>]) -> Vec<BTreeSet<usize>> {
    lets.iter()
        .zip(types)
        .map(|(written, ty)| {
            if ty.is_some() {
                return BTreeSet::new();
            }
            let mut names = BTreeSet::new();
            bare_names(&written.binding.value, &mut Vec::new(), &mut names);
            (0..lets.len())
                .filter(|&read| {
                    types[read].is_none() && names.contains(lets[read].binding.name.as_str())
                })
                .collect()
        })
        .collect()
}

/// The names `expr` reads by a bare name, which no lambda parameter,
/// quantifier variable or match-arm binder around them (`bound` holds those
/// outside `expr`) binds.
fn bare_names<'e>(expr: &'e Expr, bound: &mut Vec<&'e str>, into: &mut BTreeSet<&'e str>) {
    let mut under = |binders: Vec<&'e str>, inside: &'e Expr, into: &mut BTreeSet<&'e str>| {
        let outside = bound.len();
        bound.extend(binders);
        bare_names(inside, bound, into);
        bound.truncate(outside);
    };
    match &expr.kind {
        ExprKind::Ident(name) => {
            if !bound.contains(&name.as_str()) {
                into.insert(name.as_str());
            }
        }
        ExprKind::Lambda { params, body } => {
            under(
                params.iter().map(|param| param.name.as_str()).collect(),
                body,
                into,
            );
        }
        ExprKind::Quantifier {
            variable,
            collection,
            predicate,
            ..
        } => {
            under(Vec::new(), collection, into);
            under(vec![variable.as_str()], predicate, into);
        }
        ExprKind::Match { discriminant, arms } => {
            under(Vec::new(), discriminant, into);
            for arm in arms {
                let binders = arm
                    .patterns
                    .iter()
                    .flat_map(|pattern| match pattern {
                        MatchPattern::VariantBind { binders, .. } => binders.as_slice(),
                        MatchPattern::Wildcard | MatchPattern::Variant(_) => &[],
                    })
                    .map(|(_, local)| local.as_str())
                    .collect();
                under(binders, &arm.body, into);
            }
        }
        _ => {
            for inside in braces::children(expr) {
                under(Vec::new(), inside, into);
            }
        }
    }
}

/// Each ring of `reads`: the `let`s that read one another, one reading
/// itself included, each ring and its `let`s in source order.
fn rings(reads: &[BTreeSet<usize>]) -> Vec<Vec<usize>> {
    let reached: Vec<BTreeSet<usize>> = (0..reads.len()).map(|at| reachable(reads, at)).collect();
    let mut placed = BTreeSet::new();
    let mut rings = Vec::new();
    for at in 0..reads.len() {
        if placed.contains(&at) || !reached[at].contains(&at) {
            continue;
        }
        let ring: Vec<usize> = (0..reads.len())
            .filter(|&other| reached[at].contains(&other) && reached[other].contains(&at))
            .collect();
        placed.extend(ring.iter().copied());
        rings.push(ring);
    }
    rings
}

/// The `let`s reached from `from` by one read or more.
fn reachable(reads: &[BTreeSet<usize>], from: usize) -> BTreeSet<usize> {
    let mut reached = BTreeSet::new();
    let mut pending: Vec<usize> = reads[from].iter().copied().collect();
    while let Some(next) = pending.pop() {
        if reached.insert(next) {
            pending.extend(reads[next].iter().copied());
        }
    }
    reached
}

/// The error of the `let` `at`, on `ring`, in the braces of `sub`.
fn ring_error(lets: &[JudgedLet<'_>], ring: &[usize], at: usize, sub: &str) -> Diagnostic {
    let binding = lets[at].binding;
    let named = |at: &usize| format!("`{}`", lets[*at].binding.name);
    let why = match ring {
        [only] => format!(
            "{}, written with no type in the braces of `{sub}`, reads itself; write its type",
            named(only)
        ),
        [before @ .., last] => format!(
            "{} and {}, written with no type in the braces of `{sub}`, read each other; \
             write the type of one",
            before.iter().map(named).collect::<Vec<_>>().join(", "),
            named(last)
        ),
        [] => unreachable!("a ring holds a `let`"),
    };
    Diagnostic::error(format!(
        "the type of `{}` does not resolve: {why}",
        binding.name
    ))
    .with_code(DiagnosticCode::UnresolvedType)
    .with_label(DiagnosticLabel::new(binding.span, "this `let`"))
}

/// The type of each `let` of `lets` that `types` types, by name; of two
/// `let`s of one name, the later in source order.
fn by_name(lets: &[JudgedLet<'_>], types: &[Option<Type>]) -> BTreeMap<String, Type> {
    lets.iter()
        .zip(types)
        .filter_map(|(written, ty)| Some((written.binding.name.clone(), ty.clone()?)))
        .collect()
}
