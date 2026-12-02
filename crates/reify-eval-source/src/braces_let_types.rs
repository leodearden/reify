//! The type of each `let` a sub's braces write (PRD 5.2, 5.4). A typed
//! `let` has its written type. An untyped one has its value's type, from one
//! compile that is also its unit. That compile runs once every untyped `let`
//! of the same braces its value names by a bare name has been typed, so
//! each name it reads resolves as it does against every `let` of the braces;
//! ties go in source order. Untyped `let`s reading each other in a ring have
//! no type to give: each on the ring is an `UnresolvedType` error, and is
//! typed `Error` with no unit. A `let` the braces reject, or one a rejected
//! member holds, is not compiled here: its rejection is its diagnostic.
//!
//! Each `let` has its own type. A bare name reads the `let`s by name, and of
//! two `let`s of one name it reads the later in source order.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use reify_ast::{Expr, ExprKind, LetDecl, MatchPattern};
use reify_compiler::{CompilationScope, CompiledSourceUnit, SourceUnitNames};
use reify_core::{Diagnostic, DiagnosticCode, DiagnosticLabel, Type};

use crate::braces::{self, WrittenLet};
use crate::local_scope::LocalScope;
use crate::module_context::ModuleContext;

/// The braces whose `let`s are typed, and what types them.
pub(crate) struct WrittenBraces<'a, 'm> {
    /// The sub whose braces they are.
    pub(crate) sub: &'a str,
    /// The module whose text the braces are, which resolves a written type.
    pub(crate) text: &'a ModuleContext<'m>,
    /// The writer's type parameters.
    pub(crate) type_params: &'a HashSet<String>,
    /// The scopes of the sub's definition and of the writer, which bind the
    /// braces' names; `None` where no scope binds them, and an untyped `let`
    /// then has no type.
    pub(crate) scopes: Option<(&'a CompilationScope<'a>, &'a CompilationScope<'a>)>,
}

/// How the braces type one `let` they write.
pub(crate) enum LetTyping {
    /// By its written type, resolved; [`Type::Error`] when it does not
    /// resolve.
    Written(Type),
    /// By the compile of its value, which is its unit.
    Compiled(Box<CompiledSourceUnit>),
    /// Not at all: it is on a ring of untyped `let`s, or rejected. It is
    /// typed [`Type::Error`] and has no unit.
    Unresolved,
}

impl LetTyping {
    fn ty(&self) -> Type {
        match self {
            Self::Written(ty) => ty.clone(),
            Self::Compiled(compiled) => compiled.expr.result_type.clone(),
            Self::Unresolved => Type::Error,
        }
    }
}

/// How each `let` of a sub's braces is typed, and the type a bare name of
/// each reads.
pub(crate) struct BracesLetTypes<'d> {
    /// Each `let`, in source order, and how it is typed; `None` for an
    /// untyped one where no scope binds the braces' names.
    lets: Vec<(&'d LetDecl, Option<LetTyping>)>,
    by_name: BTreeMap<String, Type>,
}

impl BracesLetTypes<'_> {
    /// The type a bare name of each `let` reads, by name: of two `let`s of
    /// one name, the later's.
    pub(crate) fn by_name(&self) -> &BTreeMap<String, Type> {
        &self.by_name
    }

    /// How the braces type their `let` `binding`; `None` for an untyped one
    /// where no scope binds the braces' names.
    pub(crate) fn typing(&self, binding: &LetDecl) -> Option<&LetTyping> {
        self.lets
            .iter()
            .find(|(written, _)| std::ptr::eq(*written, binding))
            .unwrap_or_else(|| panic!("`{}` is a `let` the braces write", binding.name))
            .1
            .as_ref()
    }
}

/// How each of `lets`, the `let`s the braces `braces` write, is typed. Each
/// compile's diagnostics, and each ring's, go to `diagnostics`.
pub(crate) fn of<'d>(
    lets: &[WrittenLet<'d>],
    braces: &WrittenBraces<'_, '_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> BracesLetTypes<'d> {
    let mut typings: Vec<Option<LetTyping>> = lets
        .iter()
        .map(|written| {
            let type_expr = written.binding.type_expr.as_ref()?;
            Some(LetTyping::Written(
                braces
                    .text
                    .written_types()
                    .resolve(type_expr, braces.type_params)
                    .unwrap_or(Type::Error),
            ))
        })
        .collect();
    if let Some((target, writer)) = braces.scopes {
        for (typing, written) in typings.iter_mut().zip(lets) {
            if written.rejected && typing.is_none() {
                *typing = Some(LetTyping::Unresolved);
            }
        }
        let reads = untyped_reads(lets, &typings);
        for ring in rings(&reads) {
            for &at in &ring {
                diagnostics.push(ring_error(lets, &ring, at, braces.sub));
                typings[at] = Some(LetTyping::Unresolved);
            }
        }
        while let Some(at) = (0..lets.len()).find(|&at| {
            typings[at].is_none() && reads[at].iter().all(|&read| typings[read].is_some())
        }) {
            let typed_so_far = by_name(lets, &typings);
            let scope = LocalScope {
                scope: target,
                names: SourceUnitNames::Braces {
                    lets: &typed_so_far,
                    writer,
                },
                element: None,
                text: braces.text,
            };
            let compiled = scope.compile(&lets[at].binding.value, None, diagnostics);
            typings[at] = Some(LetTyping::Compiled(Box::new(compiled)));
        }
    }
    BracesLetTypes {
        by_name: by_name(lets, &typings),
        lets: lets
            .iter()
            .map(|written| written.binding)
            .zip(typings)
            .collect(),
    }
}

/// For each `let` of `lets`, the untyped `let`s its value names by a bare
/// name, those `typings` already types aside; empty for a `let` `typings`
/// types.
fn untyped_reads(lets: &[WrittenLet<'_>], typings: &[Option<LetTyping>]) -> Vec<BTreeSet<usize>> {
    lets.iter()
        .zip(typings)
        .map(|(written, typing)| {
            if typing.is_some() {
                return BTreeSet::new();
            }
            let mut names = BTreeSet::new();
            bare_names(&written.binding.value, &mut Vec::new(), &mut names);
            (0..lets.len())
                .filter(|&read| {
                    typings[read].is_none() && names.contains(lets[read].binding.name.as_str())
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
fn ring_error(lets: &[WrittenLet<'_>], ring: &[usize], at: usize, sub: &str) -> Diagnostic {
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

/// The type of each `let` of `lets` that `typings` types, by name; of two
/// `let`s of one name, the later's in source order.
fn by_name(lets: &[WrittenLet<'_>], typings: &[Option<LetTyping>]) -> BTreeMap<String, Type> {
    lets.iter()
        .zip(typings)
        .filter_map(|(written, typing)| Some((written.binding.name.clone(), typing.as_ref()?.ty())))
        .collect()
}
