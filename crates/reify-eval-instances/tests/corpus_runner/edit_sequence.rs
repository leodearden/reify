//! An entry's edits (docs/prds/instances-on-the-core.md section 5.8): each
//! edit applies within the declaration its `definition` names, in the text
//! the edit before it left, and its old text must occur there exactly once.
//! Each edited text is compiled, its compile rows are checked as step 1
//! checks the source as written, and its roots are declared as step 2
//! declares them, from the edited text.
//!
//! Two sessions, one asking in row order and one in reverse, load the source
//! as written and then each edit as a new snapshot made from the previous
//! one. At every step each asks the same paths: every path any row names,
//! and each declared root's summary no row names. A row after edit k is
//! compared with the row-order session after edit k, and the two orders
//! with each other. Scenario H5 compares each session, after each edit,
//! with a fresh evaluation of the same text asked in the same order.

use crate::corpus_tree::{LoadedEntry, Problem};
use crate::seeded::seeded;

/// Two definitions that write the same default, so an old text can occur
/// in the file more often than in the definition an edit names.
const TWINS: &str = "structure def A { param t : Length = 1mm }\n\
                     structure def B { param t : Length = 1mm }\n";

/// Edit 2 replaces a text only edit 1 writes.
const EXPECTS_EDITS_IN_ORDER: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance", "edits"]
answer_basis = "seeded"

[[edits]]
definition = "B"
replace = "= 1mm"
by = "= 2mm"

[[edits]]
definition = "B"
replace = "= 2mm"
by = "= 3mm"

[[expect]]
path = "B.t"
after_edit = 2
value = "3 mm"

[[expect]]
path = "A.t"
after_edit = 2
value = "1 mm"
"#;

/// The edits of `EXPECTS_EDITS_IN_ORDER`, with a row after edit 1 that
/// keeps B's value as written.
const EXPECTS_UNEDITED_VALUE: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance", "edits"]
answer_basis = "seeded"

[[edits]]
definition = "B"
replace = "= 1mm"
by = "= 2mm"

[[edits]]
definition = "B"
replace = "= 2mm"
by = "= 3mm"

[[expect]]
path = "B.t"
after_edit = 1
value = "1 mm"
"#;

/// One edit in `definition`, replacing `replace` by `by`, and one row after
/// it.
fn one_edit(definition: &str, replace: &str, by: &str) -> String {
    format!(
        r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance", "edits"]
answer_basis = "seeded"

[[edits]]
definition = "{definition}"
replace = "{replace}"
by = "{by}"

[[expect]]
path = "A.t"
after_edit = 1
value = "1 mm"
"#
    )
}

/// An entry needing `roots` whose one edit makes A use B, and a roots row
/// after it.
fn roots_after_an_edit(roots: &str) -> String {
    format!(
        r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["roots", "instance", "edits"]
answer_basis = "seeded"

[[edits]]
definition = "A"
replace = "param t : Length = 1mm"
by = "sub b : B"

[[expect]]
after_edit = 1
roots = {roots}
"#
    )
}

/// The problems `entry` gives after its edits, as text.
fn listed(entry: &LoadedEntry) -> Vec<String> {
    rows_after_edits(entry)
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// The one problem `entry` gives after its edits, as text.
fn sole_problem(entry: &LoadedEntry) -> String {
    let listed = listed(entry);
    assert_eq!(
        listed.len(),
        1,
        "`{}` gives exactly one problem, got {listed:#?}",
        entry.id
    );
    listed.into_iter().next().unwrap_or_default()
}

#[test]
fn edits_apply_in_order_each_within_its_definition() {
    let entry = seeded("seeded-edits-in-order", EXPECTS_EDITS_IN_ORDER, TWINS);
    let problems = listed(&entry);
    assert!(
        problems.is_empty(),
        "each edit applies within B, to the text the edit before it left: {problems:#?}"
    );
}

#[test]
fn an_edits_old_text_not_found_exactly_once_fails_the_entry_by_name() {
    let twice = seeded(
        "seeded-old-text-twice-in-its-definition",
        &one_edit("B", "1mm", "2mm"),
        "structure def A { param t : Length = 1mm }\n\
         structure def B { param t : Length = 1mm  let u = t + 1mm }\n",
    );
    let problem = sole_problem(&twice);
    assert!(
        problem.contains(&twice.id.to_string())
            && problem.contains("edit 1")
            && problem.contains("1mm")
            && problem.contains('2'),
        "the problem names the entry, the edit, the old text and its count: {problem}"
    );

    let missing = seeded(
        "seeded-old-text-not-in-its-definition",
        &one_edit("B", "9mm", "2mm"),
        TWINS,
    );
    let problem = sole_problem(&missing);
    assert!(
        problem.contains(&missing.id.to_string())
            && problem.contains("edit 1")
            && problem.contains('0'),
        "the problem names the entry, the edit and the count: {problem}"
    );

    let undefined = seeded(
        "seeded-edit-names-no-definition",
        &one_edit("C", "= 1mm", "= 2mm"),
        TWINS,
    );
    let problem = sole_problem(&undefined);
    assert!(
        problem.contains(&undefined.id.to_string())
            && problem.contains("edit 1")
            && problem.contains("`C`"),
        "the problem names the entry, the edit and the definition: {problem}"
    );
}

#[test]
fn a_row_after_an_edit_answered_otherwise_names_the_edit_and_the_path() {
    let entry = seeded(
        "seeded-row-after-an-edit-answered-otherwise",
        EXPECTS_UNEDITED_VALUE,
        TWINS,
    );
    let problem = sole_problem(&entry);
    assert!(
        problem.contains(&entry.id.to_string())
            && problem.contains("edit 1")
            && problem.contains("`B.t`")
            && problem.contains("1 mm"),
        "the problem names the entry, the edit, the path and the value expected: {problem}"
    );
}

#[test]
fn an_edited_source_that_reports_an_error_fails_the_entry() {
    let entry = seeded(
        "seeded-edited-source-reports-an-error",
        &one_edit("B", "param t : Length = 1mm", "sub p : Nope"),
        TWINS,
    );
    let problems = listed(&entry);
    assert!(
        problems.iter().any(|problem| {
            problem.contains(&entry.id.to_string())
                && problem.contains("edit 1")
                && problem.contains("UnknownSubStructure")
        }),
        "a problem names the entry, the edit and the code reported: {problems:#?}"
    );
}

#[test]
fn a_roots_row_after_an_edit_is_compared_with_the_edited_files_default_roots() {
    let stale = seeded(
        "seeded-roots-row-after-an-edit-names-a-used-definition",
        &roots_after_an_edit(r#"["A", "B"]"#),
        TWINS,
    );
    let problem = sole_problem(&stale);
    assert!(
        problem.contains(&stale.id.to_string())
            && problem.contains("edit 1")
            && problem.contains("\"A\"")
            && problem.contains("\"B\""),
        "the problem names the entry, the edit and the roots: {problem}"
    );

    let edited = seeded(
        "seeded-roots-row-after-an-edit-as-edited",
        &roots_after_an_edit(r#"["A"]"#),
        TWINS,
    );
    let problems = listed(&edited);
    assert!(
        problems.is_empty(),
        "a roots row after an edit naming the edited file's default roots is no problem: \
         {problems:#?}"
    );
}
