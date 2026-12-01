//! Recursion with no guard (PRD decision D13 item 13): a single sub that no
//! guard holds, whose definition reaches its declarer through sub edges,
//! would make instances without end, so it is a compile error.
//!
//! Only that case is built. The existing compile's further checks of a
//! guarded recursion (termination.rs: that its guard reads an `Int` or `Bool`
//! parameter, and that the sub's arguments decrement it) are not, and
//! collections are not edges here (ι, #10649).

use std::collections::{HashMap, HashSet};

use reify_core::{DefinitionName, Diagnostic, DiagnosticCode, DiagnosticLabel, SourceSpan};

/// One single sub, as an edge from the definition that declares it to the
/// definition it instantiates.
#[derive(Debug, Clone)]
pub(crate) struct SubEdge {
    pub(crate) declarer: DefinitionName,
    pub(crate) target: DefinitionName,
    /// Whether a guard holds the sub: its own, or that of a group it is
    /// written in. An else branch and a match arm hold it too.
    pub(crate) guarded: bool,
    pub(crate) name: String,
    pub(crate) span: SourceSpan,
}

/// Report `RecursiveSubWithoutGuard` for each edge of `edges` that no guard
/// holds and whose target reaches its declarer through `edges`, a sub of its
/// declarer's own definition included.
pub(crate) fn report_unguarded<'e>(
    edges: impl IntoIterator<Item = &'e SubEdge>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let edges: Vec<&SubEdge> = edges.into_iter().collect();
    let mut targets: HashMap<&DefinitionName, Vec<&DefinitionName>> = HashMap::new();
    for edge in &edges {
        targets
            .entry(&edge.declarer)
            .or_default()
            .push(&edge.target);
    }
    for edge in edges.iter().filter(|edge| !edge.guarded) {
        if reaches(&targets, &edge.target, &edge.declarer) {
            diagnostics.push(
                Diagnostic::error(format!(
                    "recursive sub `{}` has no termination condition: add a where clause \
                     (e.g., `where n > 0`)",
                    edge.name
                ))
                .with_code(DiagnosticCode::RecursiveSubWithoutGuard)
                .with_label(DiagnosticLabel::new(
                    edge.span,
                    "recursive sub without guard",
                )),
            );
        }
    }
}

/// Whether `to` is `from`, or is reached from it through `targets`.
fn reaches(
    targets: &HashMap<&DefinitionName, Vec<&DefinitionName>>,
    from: &DefinitionName,
    to: &DefinitionName,
) -> bool {
    let mut seen = HashSet::new();
    let mut frontier = vec![from];
    while let Some(at) = frontier.pop() {
        if at == to {
            return true;
        }
        if seen.insert(at) {
            frontier.extend(targets.get(at).into_iter().flatten().copied());
        }
    }
    false
}
