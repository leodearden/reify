//! The default roots of the entry file: docs/instance-kinds-design.md
//! section 15.1, rule D. Definitions that use one another are judged as one
//! group, and a group nothing outside it uses holds default roots. A `@test`
//! definition is never a root and its uses do not count; a definition that
//! needs type arguments is never a root, though its uses count. If that
//! leaves no root, every entry definition that is neither is one.

use std::collections::HashMap;

use reify_core::DefinitionName;

use crate::definition_list::{Definition, DefinitionList};

/// The entry file's default roots, in source order.
// G-allow: the session layer (#10551) declares the default roots in production; the corpus runner calls this until then
pub fn default_roots(definitions: &DefinitionList) -> Vec<DefinitionName> {
    let nodes: Vec<&Definition> = definitions
        .iter()
        .filter(|definition| definition.name.module().is_none() && !definition.marks.test)
        .collect();
    let edges = edges(&nodes);
    let reach: Vec<Vec<bool>> = (0..nodes.len()).map(|node| reached(node, &edges)).collect();
    let rootable = |node: &usize| !nodes[*node].marks.needs_type_arguments;
    let mut roots: Vec<usize> = (0..nodes.len())
        .filter(rootable)
        .filter(|node| !group_used(*node, &edges, &reach))
        .collect();
    if roots.is_empty() {
        roots = (0..nodes.len()).filter(rootable).collect();
    }
    roots
        .into_iter()
        .map(|node| nodes[node].name.clone())
        .collect()
}

/// For each of `nodes`, the nodes it uses, by index; a use of any other
/// definition is no edge.
fn edges(nodes: &[&Definition]) -> Vec<Vec<usize>> {
    let index: HashMap<&DefinitionName, usize> = nodes
        .iter()
        .enumerate()
        .map(|(at, definition)| (&definition.name, at))
        .collect();
    nodes
        .iter()
        .map(|definition| {
            definition
                .uses
                .iter()
                .filter_map(|used| index.get(used).copied())
                .collect()
        })
        .collect()
}

/// Which nodes `from` reaches along `edges`, itself included.
fn reached(from: usize, edges: &[Vec<usize>]) -> Vec<bool> {
    let mut seen = vec![false; edges.len()];
    let mut pending = vec![from];
    while let Some(node) = pending.pop() {
        if !std::mem::replace(&mut seen[node], true) {
            pending.extend(&edges[node]);
        }
    }
    seen
}

/// Whether a node outside `node`'s group uses a node of it. The group is
/// the nodes `node` reaches that reach it back.
fn group_used(node: usize, edges: &[Vec<usize>], reach: &[Vec<bool>]) -> bool {
    let in_group = |other: usize| reach[node][other] && reach[other][node];
    edges
        .iter()
        .enumerate()
        .any(|(from, used)| !in_group(from) && used.iter().any(|&to| in_group(to)))
}
