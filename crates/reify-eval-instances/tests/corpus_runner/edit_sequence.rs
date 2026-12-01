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

use std::fmt;
use std::iter;

use reify_core::{DefinitionName, InstancePath};
use reify_eval_instances::{Host, MemberKinds, Settings};
use reify_eval_source::{DefinitionList, compile_entry};

use crate::compile_step::{compile_problems_at, entry_file};
use crate::corpus_tree::{LoadedEntry, Problem, SourceFile};
use crate::declared_roots::{declared_roots, roots_row_problems};
use crate::entry::Edit;
use crate::evaluate_step::{
    Answers, answer_problems, ask, asked, demanded, rows_at, settings, summary_of,
};
use crate::ready::ready_entries;
use crate::seeded::seeded;
use crate::written_units::WrittenModule;

/// What an entry's edits were asked, and how each step answered.
pub struct EditSequence {
    /// The paths asked at every step, by each session and each fresh
    /// evaluation.
    paths: Vec<InstancePath>,
    /// One per edit, in order.
    steps: Vec<EditedStep>,
}

/// The text one edit left, and its answers.
struct EditedStep {
    edit: u32,
    program: Program,
    /// The edited sessions' answers, in each of `ORDERS`.
    session: [Answers; 2],
    /// A fresh evaluation's answers, in each of `ORDERS`.
    fresh: [Answers; 2],
}

/// The entry file at one step: its text, what it compiles to, and the roots
/// it is loaded with.
struct Program {
    text: String,
    written: DefinitionList,
    roots: Vec<DefinitionName>,
}

/// An order of asking the paths.
#[derive(Clone, Copy)]
enum Order {
    Rows,
    Reverse,
}

const ORDERS: [Order; 2] = [Order::Rows, Order::Reverse];

impl Order {
    fn arranged(self, paths: &[InstancePath]) -> Vec<&InstancePath> {
        match self {
            Order::Rows => paths.iter().collect(),
            Order::Reverse => paths.iter().rev().collect(),
        }
    }
}

impl fmt::Display for Order {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Order::Rows => "row order",
            Order::Reverse => "reverse order",
        })
    }
}

/// `entry`'s source as written and each text its edits leave, loaded and
/// asked by two sessions and by a fresh evaluation of each edited text; or
/// the problem that stops it: an edit that does not apply, or a text the
/// second output refuses.
pub fn edit_sequence(entry: &LoadedEntry) -> Result<EditSequence, Problem> {
    let file = entry_file(entry)
        .ok_or_else(|| Problem::new(&entry.id, "has no one entry file to compile"))?;
    let texts = edited_texts(entry, &file.text)?;
    let rows: Vec<_> = steps(entry)
        .flat_map(|after_edit| rows_at(entry, after_edit).0)
        .collect();
    let row_paths = demanded(&rows);
    let programs = iter::once(file.text.clone())
        .chain(texts)
        .zip(steps(entry))
        .map(|(text, after_edit)| program(entry, file, text, &row_paths, after_edit))
        .collect::<Result<Vec<_>, _>>()?;
    let paths = asked_paths(&row_paths, &programs);
    let settings = settings(entry);
    let [in_rows_order, in_reverse] =
        ORDERS.map(|order| session(&programs, &paths, &settings, order));
    let steps = programs
        .into_iter()
        .skip(1)
        .zip(in_rows_order.into_iter().zip(in_reverse))
        .zip(1..)
        .map(|((program, (rows_order, reverse)), edit)| EditedStep {
            edit,
            fresh: ORDERS.map(|order| fresh(&program, &paths, &settings, order)),
            program,
            session: [rows_order, reverse],
        })
        .collect();
    Ok(EditSequence { paths, steps })
}

/// The step of each of `entry`'s rows: none for the source as written, then
/// each edit.
fn steps(entry: &LoadedEntry) -> impl Iterator<Item = Option<u32>> {
    let edits = u32::try_from(entry.record.edits.len()).expect("an entry's edits are few");
    iter::once(None).chain((1..=edits).map(Some))
}

/// The entry file's text after each of `entry`'s edits, in order, from
/// `written`, its text as written.
fn edited_texts(entry: &LoadedEntry, written: &str) -> Result<Vec<String>, Problem> {
    let mut texts: Vec<String> = Vec::new();
    for (edit, number) in entry.record.edits.iter().zip(1..) {
        let previous = texts.last().map_or(written, String::as_str);
        let text = applied(previous, edit)
            .map_err(|what| Problem::new(&entry.id, format!("edit {number} {what}")))?;
        texts.push(text);
    }
    Ok(texts)
}

/// `text` with `edit` applied within the declaration it names, which must
/// write its old text exactly once.
fn applied(text: &str, edit: &Edit) -> Result<String, String> {
    let module = WrittenModule::parse(text);
    let named: Vec<_> = module
        .definitions
        .iter()
        .chain(&module.traits)
        .filter(|declaration| declaration.name == edit.definition)
        .collect();
    let [declaration] = named.as_slice() else {
        return Err(format!(
            "names `{}`, which the text it applies to does not define once",
            edit.definition
        ));
    };
    let (start, end) = (
        declaration.span.start as usize,
        declaration.span.end as usize,
    );
    let within = &text[start..end];
    let found = occurrences(within, &edit.replace);
    if found != 1 {
        return Err(format!(
            "replaces {:?} in `{}`, which writes it {found} times, not once",
            edit.replace, edit.definition
        ));
    }
    Ok(format!(
        "{}{}{}",
        &text[..start],
        within.replacen(edit.replace.as_str(), &edit.by, 1),
        &text[end..]
    ))
}

/// How many places in `text` `old` starts at, overlapping ones included.
fn occurrences(text: &str, old: &str) -> usize {
    text.char_indices()
        .filter(|(at, _)| text[*at..].starts_with(old))
        .count()
}

/// `text`, `entry`'s entry `file` after `after_edit` (as written, where it
/// is none), compiled and with its declared roots.
fn program(
    entry: &LoadedEntry,
    file: &SourceFile,
    text: String,
    row_paths: &[&InstancePath],
    after_edit: Option<u32>,
) -> Result<Program, Problem> {
    let written = match compile_entry(&entry.sources.import_root.join(&file.name), &text) {
        Ok(output) => output.definitions,
        Err(refusal) => {
            let problem = Problem::new(
                &entry.id,
                format!("the second output refused {}: {refusal:?}", file.name),
            );
            return Err(match after_edit {
                None => problem,
                Some(edit) => problem.after_edit(edit),
            });
        }
    };
    let roots = declared_roots(entry, &written, row_paths);
    Ok(Program {
        text,
        written,
        roots,
    })
}

/// Every path a row of any step names, then the summary of each root of
/// any step that no row names.
fn asked_paths(row_paths: &[&InstancePath], programs: &[Program]) -> Vec<InstancePath> {
    let mut paths: Vec<InstancePath> = row_paths.iter().map(|path| (*path).clone()).collect();
    for root in programs.iter().flat_map(|program| &program.roots) {
        let summary = summary_of(root);
        if !paths.contains(&summary) {
            paths.push(summary);
        }
    }
    paths
}

/// What one session asked in `order` answered after each edit. It loads the
/// first program and asks every path, then loads each next program as an
/// edit of the snapshot before it and asks every path again.
fn session(
    programs: &[Program],
    paths: &[InstancePath],
    settings: &Settings,
    order: Order,
) -> Vec<Answers> {
    let (written, edited) = programs
        .split_first()
        .expect("a sequence starts from the source as written");
    let kinds = MemberKinds::built();
    let mut host = Host::new();
    let mut loaded = host.load(&written.written, &kinds, &written.roots, settings);
    ask(&mut host, &loaded, order.arranged(paths).into_iter());
    edited
        .iter()
        .map(|program| {
            loaded = loaded.edit(&program.written, &kinds, &program.roots, settings);
            ask(&mut host, &loaded, order.arranged(paths).into_iter())
        })
        .collect()
}

/// What a fresh evaluation of `program` asked in `order` answers.
fn fresh(program: &Program, paths: &[InstancePath], settings: &Settings, order: Order) -> Answers {
    asked(
        &program.written,
        &program.roots,
        settings,
        order.arranged(paths).into_iter(),
    )
}

/// Every way `entry`'s answers after each edit miss what its rows after
/// that edit expect, or differ between the two orders of asking, each
/// naming the entry and the edit.
pub fn row_problems(entry: &LoadedEntry, sequence: &EditSequence) -> Vec<Problem> {
    let paths: Vec<&InstancePath> = sequence.paths.iter().collect();
    sequence
        .steps
        .iter()
        .flat_map(|step| {
            step_problems(entry, &paths, step)
                .into_iter()
                .map(|problem| problem.after_edit(step.edit))
        })
        .collect()
}

/// Every way one edited step misses its rows: its compile outcome, its
/// roots rows, a row that names no path, and its answers.
fn step_problems(entry: &LoadedEntry, paths: &[&InstancePath], step: &EditedStep) -> Vec<Problem> {
    let after_edit = Some(step.edit);
    let (rows, mut problems) = rows_at(entry, after_edit);
    problems.extend(compile_problems_at(entry, &step.program.text, after_edit));
    problems.extend(roots_row_problems(entry, &step.program.written, after_edit));
    let [rows_order, reverse] = &step.session;
    problems.extend(
        answer_problems(paths, &rows, [rows_order, reverse])
            .into_iter()
            .map(|what| Problem::new(&entry.id, what)),
    );
    problems
}

/// Scenario H5's problems: each answer after an edit that differs from a
/// fresh evaluation's of the same text asked in the same order.
pub fn fresh_problems(entry: &LoadedEntry, sequence: &EditSequence) -> Vec<Problem> {
    let mut problems = Vec::new();
    for step in &sequence.steps {
        for (order, (session, fresh)) in ORDERS.iter().zip(step.session.iter().zip(&step.fresh)) {
            for path in &sequence.paths {
                let (edited, evaluated) = (&session[path], &fresh[path]);
                if edited != evaluated {
                    problems.push(Problem::new(
                        &entry.id,
                        format!(
                            "after edit {}, `{path}` is answered {edited:?} by the edited session \
                             asked in {order}, but {evaluated:?} by a fresh evaluation asked in \
                             {order}",
                            step.edit
                        ),
                    ));
                }
            }
        }
    }
    problems
}

/// The rows' problems after `entry`'s edits, or the one problem that stops
/// its edit sequence.
fn rows_after_edits(entry: &LoadedEntry) -> Vec<Problem> {
    edit_sequence(entry).map_or_else(
        |problem| vec![problem],
        |sequence| row_problems(entry, &sequence),
    )
}

/// Scenario H5's problems after `entry`'s edits, or the one problem that
/// stops its edit sequence.
fn fresh_after_edits(entry: &LoadedEntry) -> Vec<Problem> {
    edit_sequence(entry).map_or_else(
        |problem| vec![problem],
        |sequence| fresh_problems(entry, &sequence),
    )
}

/// The problems `problems_of` finds in each ready entry with edits, and
/// those `ready_entries` finds, as text; fails unless at least one entry
/// with edits is checked.
fn every_entry_with_edits(problems_of: fn(&LoadedEntry) -> Vec<Problem>) -> Vec<String> {
    let (ready, mut problems) = ready_entries();
    let edited: Vec<&LoadedEntry> = ready
        .iter()
        .filter(|entry| !entry.record.edits.is_empty())
        .collect();
    for entry in &edited {
        problems.extend(problems_of(entry));
    }
    println!("checked {} ready entries with edits", edited.len());
    assert!(
        !edited.is_empty(),
        "at least one entry with edits is checked"
    );
    problems.iter().map(ToString::to_string).collect()
}

#[test]
fn every_entry_with_edits_answers_its_rows_after_each_edit() {
    let problems = every_entry_with_edits(rows_after_edits);
    assert!(
        problems.is_empty(),
        "{} problems after edits in the corpus:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

/// Scenario H5 (PRD section 10): an edited session equals a fresh one.
/// After each edit of each entry with edits, every answer equals a fresh
/// evaluation's of the same text, in both orders of request.
#[test]
fn scenario_h5() {
    let problems = every_entry_with_edits(fresh_after_edits);
    assert!(
        problems.is_empty(),
        "{} edited answers differ from a fresh evaluation's in the corpus:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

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
            && problem.contains(" 2 "),
        "the problem names the entry, the edit, the old text and its count: {problem}"
    );

    let overlapping = seeded(
        "seeded-old-text-overlapping-itself-in-its-definition",
        &one_edit("B", "11", "2"),
        "structure def A { param t : Length = 1mm }\n\
         structure def B { param t : Length = 111mm }\n",
    );
    let problem = sole_problem(&overlapping);
    assert!(
        problem.contains(&overlapping.id.to_string())
            && problem.contains("edit 1")
            && problem.contains(" 2 "),
        "an old text written at two overlapping places is written twice: {problem}"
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
            && problem.contains(" 0 "),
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
