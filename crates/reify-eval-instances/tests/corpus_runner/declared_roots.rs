//! Step 2 of how an entry is checked (docs/prds/instances-on-the-core.md
//! section 5.8): which roots the host declares, and how a `roots` row is
//! checked. An entry that needs `roots` is loaded with the default roots of
//! its file as written; any other with the roots its rows' paths name. A
//! `roots` row is a set of names, compared with the file's default roots.

use std::collections::BTreeSet;

use reify_core::{DefinitionName, InstancePath};
use reify_eval_source::{DefinitionList, default_roots};

use crate::corpus_tree::{LoadedEntry, Problem};
use crate::evaluate_step::{listed, sole_problem};
use crate::expectation::Form;
use crate::needs::Need;
use crate::seeded::seeded;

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

const BRACKET: &str = "structure def Bolt { param d : Length = 6mm }\n\
                       structure def Bracket { sub b : Bolt { d = 8mm } }\n\
                       structure def Nut { param m : Length = 5mm }\n";

/// `BRACKET`'s default roots, out of source order since the row is a set,
/// and two paths that hold only under them: a path under Bolt, which
/// Bracket uses, is absent.
const EXPECTS_DEFAULT_ROOTS: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["roots", "instance"]
answer_basis = "seeded"

[[expect]]
roots = ["Nut", "Bracket"]

[[expect]]
path = "Bolt.d"
presence = "absent"

[[expect]]
path = "Bracket.b.d"
value = "8 mm"
"#;

const EXPECTS_BOLT_A_ROOT: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["roots"]
answer_basis = "seeded"

[[expect]]
roots = ["Bolt"]
"#;

#[test]
fn an_entry_needing_roots_declares_the_default_roots() {
    let entry = seeded(
        "seeded-default-roots-declared",
        EXPECTS_DEFAULT_ROOTS,
        BRACKET,
    );
    let problems = listed(&entry);
    assert!(
        problems.is_empty(),
        "an entry needing `roots` is loaded with the file's default roots: {problems:#?}"
    );
}

#[test]
fn a_roots_row_naming_other_roots_is_a_problem() {
    let entry = seeded(
        "seeded-roots-row-names-a-used-definition",
        EXPECTS_BOLT_A_ROOT,
        BRACKET,
    );
    let problem = sole_problem(&entry);
    assert!(
        problem.contains(&entry.id.to_string())
            && problem.contains("Bolt")
            && problem.contains("Bracket"),
        "the problem names the entry, the row's roots and the default roots: {problem}"
    );
}
