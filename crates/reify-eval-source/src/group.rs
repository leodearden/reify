//! A group's branches: the members a `where` block or a match holds, and
//! which of its branches is an alternative (PRD 5.2). A `where` block's
//! first branch, its then-branch, is written under the block's guard
//! alone; its else branch, and every arm of a match, is an alternative,
//! which θ₂ (#10648) builds.

use reify_ast::MemberDecl;

use crate::member_kind::MemberKind;

/// The branches the group `decl` holds, in table order, each its members: a
/// `where` block's then-members and else-members, or one per arm of a
/// match; none for a form that is no group.
pub(crate) fn held_branches(decl: &MemberDecl) -> Vec<&[MemberDecl]> {
    match decl {
        MemberDecl::GuardedGroup(group) => vec![&group.members, &group.else_members],
        MemberDecl::MatchArmDeclGroup(group) => group
            .arms
            .iter()
            .map(|arm| std::slice::from_ref(arm.member.as_ref()))
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether the branch `branch` of a group of kind `kind` is an alternative.
pub(crate) fn is_alternative(kind: MemberKind, branch: usize) -> bool {
    !(kind == MemberKind::GuardedGroup && branch == 0)
}
