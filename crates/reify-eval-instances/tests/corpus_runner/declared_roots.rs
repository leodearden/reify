//! Step 2 of how an entry is checked (docs/prds/instances-on-the-core.md
//! section 5.8): which roots the host declares, and how a `roots` row is
//! checked. An entry that needs `roots` is loaded with the default roots of
//! its file as written; any other with the roots its rows' paths name. A
//! `roots` row is a set of names, compared with the file's default roots.

use std::collections::BTreeSet;

use reify_core::{DefinitionName, InstancePath};
use reify_eval_source::{DefinitionList, default_roots};

use crate::corpus_tree::{LoadedEntry, Problem};
use crate::expectation::Form;
use crate::needs::Need;

/// The roots the host declares for `entry`, whose file as written compiles
/// to `written` and whose rows name `paths`.
pub fn declared_roots(
    entry: &LoadedEntry,
    written: &DefinitionList,
    paths: &[&InstancePath],
) -> Vec<DefinitionName> {
    if entry.record.needs.contains(&Need::Roots) {
        default_roots(written)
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

/// A problem for each `roots` row of the source as written that names other
/// roots than the default roots of `written`, its file as written.
pub fn roots_row_problems(entry: &LoadedEntry, written: &DefinitionList) -> Vec<Problem> {
    let roots = default_roots(written);
    let defaults: BTreeSet<&str> = roots.iter().map(|root| root.name().as_str()).collect();
    entry
        .record
        .expect
        .iter()
        .filter_map(|row| match (&row.form, row.after_edit) {
            (Form::Roots(names), None) => Some(names.iter().map(String::as_str).collect()),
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
