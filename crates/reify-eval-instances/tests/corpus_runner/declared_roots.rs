//! Step 2 of how an entry is checked (docs/prds/instances-on-the-core.md
//! section 5.8): which roots the host declares, and how a `roots` row is
//! checked. An entry that needs `roots` is loaded with the default roots of
//! its file, as written or as an edit left it; any other with the roots its
//! rows' paths name. A `roots` row is a set of names, compared with the
//! default roots of the file at the row's step.

use std::collections::BTreeSet;

use reify_core::{DefinitionName, InstancePath};
use reify_eval_source::{DefinitionList, default_roots};

use crate::corpus_tree::{LoadedEntry, Problem};
use crate::expectation::Form;
use crate::needs::Need;

/// The roots the host declares for `entry`, whose file at one step compiles
/// to `definitions` and whose rows name `paths`.
pub fn declared_roots(
    entry: &LoadedEntry,
    definitions: &DefinitionList,
    paths: &[&InstancePath],
) -> Vec<DefinitionName> {
    if entry.record.needs.contains(&Need::Roots) {
        default_roots(definitions)
    } else {
        named_roots(paths)
    }
}

/// The roots `paths` name, each once.
pub fn named_roots(paths: &[&InstancePath]) -> Vec<DefinitionName> {
    let mut roots = Vec::new();
    for path in paths {
        if !roots.contains(path.root()) {
            roots.push(path.root().clone());
        }
    }
    roots
}

/// Whether `entry` has a `roots` row.
pub fn has_roots_row(entry: &LoadedEntry) -> bool {
    entry
        .record
        .expect
        .iter()
        .any(|row| matches!(row.form, Form::Roots(_)))
}

/// A problem for each `roots` row after `after_edit` (of the source as
/// written, where it is none) that names other roots than the default roots
/// of `definitions`, which the file at that step compiles to.
pub fn roots_row_problems(
    entry: &LoadedEntry,
    definitions: &DefinitionList,
    after_edit: Option<u32>,
) -> Vec<Problem> {
    let roots = default_roots(definitions);
    let defaults: BTreeSet<&str> = roots.iter().map(|root| root.name().as_str()).collect();
    entry
        .record
        .expect
        .iter()
        .filter(|row| row.after_edit == after_edit)
        .filter_map(|row| match &row.form {
            Form::Roots(names) => Some(names.iter().map(String::as_str).collect()),
            _ => None,
        })
        .filter(|row: &BTreeSet<&str>| *row != defaults)
        .map(|row| {
            Problem::new(
                &entry.id,
                format!("the roots row is {row:?}, but the file's default roots are {defaults:?}"),
            )
        })
        .collect()
}
