//! A definition's guards: each `where` written in its body or in a sub's
//! braces, with the number that keys its cell, `/guard[k]` or
//! `/braces/guard[k]` (PRD 5.4).
//!
//! Every written `where` is one guard: a trailing one on a member, and the
//! condition of a `where` block. A definition's guards are numbered in table
//! order, pre-order, so a block's guard comes before the guards inside it. A
//! sub's braces number theirs in one sequence of their own, in source order:
//! each assignment's guard, and each guard written among the braces' members,
//! nested ones included.

use reify_ast::{Expr, MemberDecl, SubDecl};
use reify_compiler::{CompiledSourceUnit, ReferenceRoot, SourceStep};

use crate::unit_id::UnitId;

/// One guard of a member or of a braces assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Guard {
    /// Its `k`: the guard's place in its definition's sequence, or in its
    /// sub's braces' sequence.
    pub index: u64,
    /// Its condition; `None` where this output builds no unit for it.
    pub unit: Option<UnitId>,
}

/// The condition the form `decl` writes as its own guard: a trailing
/// `where`'s, or a `where` block's.
pub(crate) fn condition(decl: &MemberDecl) -> Option<&Expr> {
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
        MemberDecl::MatchArmDeclGroup(_)
        | MemberDecl::AssociatedType(_)
        | MemberDecl::Fn(_)
        | MemberDecl::Sketch(_)
        | MemberDecl::Connect(_)
        | MemberDecl::Chain(_)
        | MemberDecl::MetaBlock(_)
        | MemberDecl::ForallConnect(_)
        | MemberDecl::ForallConstraint(_)
        | MemberDecl::Relate(_) => None,
    };
    trailing.map(|clause| &clause.condition)
}

/// The first of `guarded` that the guard `condition` reads directly: a
/// reference of its unit rooted at its own instance whose first step names
/// it. A structural query reads no member by name; reading through one is a
/// cycle the core reports.
pub(crate) fn guarded_read<'g>(
    condition: &CompiledSourceUnit,
    guarded: &[&'g str],
) -> Option<&'g str> {
    condition.references.iter().find_map(|reference| {
        let (ReferenceRoot::Own, Some(SourceStep::Member(first))) =
            (&reference.root, reference.steps.first())
        else {
            return None;
        };
        guarded.iter().copied().find(|name| *name == first)
    })
}

/// The `k` of each guard `sub`'s braces write, by where its condition starts.
pub(crate) struct BracesGuards {
    starts: Vec<u32>,
}

impl BracesGuards {
    pub(crate) fn of(sub: &SubDecl) -> Self {
        let mut starts: Vec<u32> = sub
            .spec_param_override_guards
            .iter()
            .flatten()
            .map(|clause| clause.condition.span.start)
            .collect();
        for member in sub.body.iter().flatten() {
            written_conditions(member, &mut starts);
        }
        starts.sort_unstable();
        Self { starts }
    }

    /// The `k` of the braces guard whose condition is `condition`.
    pub(crate) fn index(&self, condition: &Expr) -> u64 {
        let at = self
            .starts
            .binary_search(&condition.span.start)
            .unwrap_or_else(|_| {
                panic!(
                    "a braces guard's condition is one the braces write: at {}",
                    condition.span.start
                )
            });
        u64::try_from(at).unwrap_or_else(|_| panic!("a sub has fewer than 2^64 guards: {at}"))
    }
}

/// The start of each guard's condition `decl` writes: its own, then those of
/// the members it holds.
fn written_conditions(decl: &MemberDecl, into: &mut Vec<u32>) {
    into.extend(condition(decl).map(|condition| condition.span.start));
    let held: Vec<&MemberDecl> = match decl {
        MemberDecl::GuardedGroup(group) => {
            group.members.iter().chain(&group.else_members).collect()
        }
        MemberDecl::MatchArmDeclGroup(group) => {
            group.arms.iter().map(|arm| arm.member.as_ref()).collect()
        }
        _ => Vec::new(),
    };
    for member in held {
        written_conditions(member, into);
    }
}
