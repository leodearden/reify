//! Steps 2-4 of how an entry is checked (docs/prds/instances-on-the-core.md
//! section 5.8): the source as written is compiled and loaded with its
//! declared roots (declared_roots.rs); every path the rows name is asked;
//! each answer is compared with its row; and the paths asked again in
//! reverse order on a fresh host must answer alike. An entry's
//! `[settings]` bound the snapshot it is loaded into.
//!
//! Each path is a request of its own, so the order of asking is real. A
//! row after an edit is checked by edit_sequence.rs; a `roots` row is
//! compared with the file's default roots; an `open` row is asked and not
//! compared. Each declared root's summary is
//! asked too, after the rows' paths, where no row names it: it is compared
//! between the two orders alone (step 3).

use std::collections::HashMap;

use reify_core::{DefinitionName, InstancePath, PathStep};
use reify_eval_instances::{DemandError, Host, HostAnswer, Loaded, MemberKinds, Settings};
use reify_eval_source::{DefinitionList, compile_entry};

use crate::answer_check;
use crate::compile_step::entry_file;
use crate::corpus_tree::{LoadedEntry, Problem};
use crate::declared_roots::{declared_roots, has_roots_row, roots_row_problems};
use crate::expectation::Form;
use crate::ready::ready_entries;
use crate::seeded::seeded;

/// What asking one path gave.
pub type Asked = Result<HostAnswer, DemandError>;

/// What asking each of some paths gave, by path.
pub type Answers = HashMap<InstancePath, Asked>;

/// Every way `entry`'s answers differ from what its path rows expect, or
/// differ between two orders of asking, each naming the entry.
pub fn evaluate_problems(entry: &LoadedEntry) -> Vec<Problem> {
    let problem = |what: String| Problem::new(&entry.id, what);
    let (rows, mut problems) = path_rows(entry);
    if rows.is_empty() && !has_roots_row(entry) {
        return problems;
    }
    let Some(file) = entry_file(entry) else {
        problems.push(problem("has no one entry file to compile".to_string()));
        return problems;
    };
    let definitions = match compile_entry(&entry.sources.import_root.join(&file.name), &file.text) {
        Ok(output) => output.definitions,
        Err(refusal) => {
            problems.push(problem(format!(
                "the second output refused {}: {refusal:?}",
                file.name
            )));
            return problems;
        }
    };
    problems.extend(roots_row_problems(entry, &definitions, None));
    if rows.is_empty() {
        return problems;
    }
    let rows_paths = demanded(&rows);
    let roots = declared_roots(entry, &definitions, &rows_paths);
    let summaries: Vec<InstancePath> = roots
        .iter()
        .map(summary_of)
        .filter(|summary| !rows_paths.contains(&summary))
        .collect();
    let paths: Vec<&InstancePath> = rows_paths.into_iter().chain(&summaries).collect();
    let settings = settings(entry);
    let forward = asked(&definitions, &roots, &settings, paths.iter().copied());
    let reverse = asked(&definitions, &roots, &settings, paths.iter().rev().copied());
    problems.extend(
        answer_problems(&paths, &rows, [&forward, &reverse])
            .into_iter()
            .map(problem),
    );
    problems
}

/// Each way the answers to `paths`, asked in row order and in reverse,
/// miss `rows` or differ between the two orders: a path that cannot be
/// asked, a row the row-order answers miss, and a path the two orders
/// answer differently.
pub fn answer_problems(
    paths: &[&InstancePath],
    rows: &[(&InstancePath, &Form)],
    [forward, reverse]: [&Answers; 2],
) -> Vec<String> {
    let mut problems = Vec::new();
    for path in paths {
        if let Err(error) = &forward[*path] {
            problems.push(format!("`{path}` cannot be asked: {error}"));
        }
    }
    for (path, form) in rows {
        problems.extend(row_mismatch(path, form, forward));
    }
    for path in paths {
        let (first, again) = (&forward[*path], &reverse[*path]);
        if first != again {
            problems.push(format!(
                "`{path}` is answered {first:?} asked in row order, but {again:?} asked in \
                 reverse order"
            ));
        }
    }
    problems
}

/// The rows about a path of the source as written, and a problem for each
/// row this step cannot check.
pub fn path_rows(entry: &LoadedEntry) -> (Vec<(&InstancePath, &Form)>, Vec<Problem>) {
    rows_at(entry, None)
}

/// The rows about a path after `after_edit` (of the source as written,
/// where it is none), and a problem for each of them that names no path.
/// Compile rows are the compile step's, and roots rows are checked apart
/// (declared_roots.rs).
pub fn rows_at(
    entry: &LoadedEntry,
    after_edit: Option<u32>,
) -> (Vec<(&InstancePath, &Form)>, Vec<Problem>) {
    let mut rows = Vec::new();
    let mut problems = Vec::new();
    let at_step = entry
        .record
        .expect
        .iter()
        .filter(|row| row.after_edit == after_edit);
    for row in at_step {
        match (&row.form, &row.path) {
            (Form::Roots(_) | Form::Compile | Form::CompileError { .. }, _) => {}
            (form, Some(path)) => rows.push((path, form)),
            (form, None) => {
                problems.push(Problem::new(
                    &entry.id,
                    format!("a {form:?} row names no path"),
                ));
            }
        }
    }
    (rows, problems)
}

/// Each row's path, then its `same_as` path, each once, in row order.
pub fn demanded<'e>(rows: &[(&'e InstancePath, &'e Form)]) -> Vec<&'e InstancePath> {
    let mut paths = Vec::new();
    for (path, form) in rows {
        let same_as = match form {
            Form::SameAs(other) => Some(other),
            _ => None,
        };
        for path in [Some(*path), same_as].into_iter().flatten() {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

/// The summary of the instance at `root`.
pub fn summary_of(root: &DefinitionName) -> InstancePath {
    InstancePath::from_steps(root.clone(), vec![PathStep::Summary])
        .unwrap_or_else(|error| panic!("a root's summary is a path: {error}"))
}

/// The limits `entry`'s `[settings]` set, none where it has none.
pub fn settings(entry: &LoadedEntry) -> Settings {
    Settings {
        path_depth: entry
            .record
            .settings
            .as_ref()
            .map(|settings| settings.path_depth),
    }
}

/// Each of `paths` asked in the order given, on a fresh host loaded under
/// `settings`.
pub fn asked<'p>(
    definitions: &DefinitionList,
    roots: &[DefinitionName],
    settings: &Settings,
    paths: impl Iterator<Item = &'p InstancePath>,
) -> Answers {
    let mut host = Host::new();
    let loaded = host.load(definitions, &MemberKinds::built(), roots, settings);
    ask(&mut host, &loaded, paths)
}

/// Each of `paths` asked in the order given, of `loaded` on `host`.
pub fn ask<'p>(
    host: &mut Host,
    loaded: &Loaded,
    paths: impl Iterator<Item = &'p InstancePath>,
) -> Answers {
    paths
        .map(|path| (path.clone(), host.answer(loaded, path)))
        .collect()
}

/// How the answers miss the row at `path`; none where they meet it, or
/// where a path could not be asked, which is its own problem.
fn row_mismatch(path: &InstancePath, form: &Form, answers: &Answers) -> Option<String> {
    let Ok(answer) = &answers[path] else {
        return None;
    };
    match form {
        Form::SameAs(other) => {
            let Ok(other_answer) = &answers[other] else {
                return None;
            };
            (answer != other_answer).then(|| {
                format!(
                    "`{path}` is answered {answer:?}, but `{other}`, which it is expected to be \
                     the same as, is answered {other_answer:?}"
                )
            })
        }
        form => answer_check::mismatch(form, answer).map(|what| format!("`{path}`: {what}")),
    }
}

#[test]
fn every_ready_entry_answers_as_it_expects() {
    let (ready, mut problems) = ready_entries();
    let evaluated: Vec<&LoadedEntry> = ready
        .iter()
        .filter(|entry| {
            entry.record.expect.iter().any(|row| row.path.is_some()) || has_roots_row(entry)
        })
        .collect();
    for entry in &evaluated {
        problems.extend(evaluate_problems(entry));
    }
    println!(
        "evaluated {} ready entries with a path row or a roots row",
        evaluated.len()
    );

    let listed: Vec<String> = problems.iter().map(ToString::to_string).collect();
    assert!(
        problems.is_empty(),
        "{} evaluation problems in the corpus:\n{}",
        problems.len(),
        listed.join("\n")
    );
}

const SOURCE: &str = "structure def A { param t : Length = 1mm }\n";

/// Rows whose answers no later leaf changes: the root is present, and a
/// name A does not declare is absent and the same as another such name.
const EXPECTS_AS_ANSWERED: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance"]
answer_basis = "seeded"

[[expect]]
path = "A"
presence = "present"

[[expect]]
path = "A.nothing"
presence = "absent"

[[expect]]
path = "A.nothing"
same_as = "A.other"
"#;

const VERDICTS: &str = "structure def A { param t : Length = 1mm  constraint t > 2mm  \
                        constraint t > 0mm }\n\
                        structure def B { param d : Length  constraint d >= 3mm }\n";

/// Each verdict of `VERDICTS` as it is answered: violated, satisfied, and
/// undetermined because a root's parameter has no value, which is partial.
const EXPECTS_VERDICTS_AS_ANSWERED: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance", "constraint"]
answer_basis = "seeded"

[[expect]]
path = "A/constraint[0]"
verdict = "violated"

[[expect]]
path = "A/constraint[1]"
verdict = "satisfied"

[[expect]]
path = "B/constraint[0]"
verdict = "undetermined"

[[expect]]
path = "B/constraint[0]"
undetermined_because = "partial"
"#;

const EXPECTS_VIOLATED_SATISFIED: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance", "constraint"]
answer_basis = "seeded"

[[expect]]
path = "A/constraint[0]"
verdict = "satisfied"
"#;

const SUMMARISED: &str = "structure def P { param t : Length = 1mm  constraint t > 2mm }\n\
                          structure def S { let x = y * 2.0  let y = x * 2.0  \
                          sub p : P { t = 1mm }  let z = 0.0  sub q = P(t: 1mm / z)  \
                          constraint 1mm > 2mm }\n";

/// `SUMMARISED` as it is answered: a root has no arguments and `p`'s one
/// argument is defined, so those verdicts on arguments are satisfied; `q`'s
/// argument divides by zero, an undefined value that is not the literal
/// `undef`, so its verdict on arguments is undetermined of class other (D13
/// item 3), as is its constraint, which reads it. S's constraint and p's
/// are violated, and the ring `x`, `y` failed, which counts though no
/// verdict reads it (D13 item 1).
const EXPECTS_SUMMARY_AS_ANSWERED: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance", "constraint", "summary"]
answer_basis = "seeded"

[[expect]]
path = "S/arguments"
verdict = "satisfied"

[[expect]]
path = "S.p/arguments"
verdict = "satisfied"

[[expect]]
path = "S.q/arguments"
undetermined_because = "other"

[[expect]]
path = "S/summary"
summary = { violated = 2, undetermined = 2, failed = 2 }
"#;

const EXPECTS_SUMMARY_OF_NOTHING: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance", "constraint", "summary"]
answer_basis = "seeded"

[[expect]]
path = "S/summary"
summary = { violated = 0, undetermined = 0, failed = 0 }
"#;

const EXPECTS_UNDECLARED_PRESENT: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance"]
answer_basis = "seeded"

[[expect]]
path = "A.nothing"
presence = "present"
"#;

const EXPECTS_ROOT_SAME_AS_UNDECLARED: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance"]
answer_basis = "seeded"

[[expect]]
path = "A"
same_as = "A.nothing"
"#;

/// A member three steps below its root, under a path depth of two: the
/// sub two steps down is answered, the member fails `limit`. (Every
/// definition's member table is two steps below the root, so a depth of
/// one blocks every sub.)
const EXPECTS_LIMIT_UNDER_A_SETTING: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance"]
answer_basis = "seeded"

[settings]
path_depth = 2

[[expect]]
path = "H.b.c"
presence = "present"

[[expect]]
path = "H.b.c.u"
failure = "limit"
"#;

const HOLDING: &str = "structure def C { param u : Length = 2mm }\n\
                       structure def B { sub c : C }\n\
                       structure def H { sub b : B }\n";

/// The problems `entry` gives, as text.
fn listed(entry: &LoadedEntry) -> Vec<String> {
    evaluate_problems(entry)
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// The one problem `entry` gives, as text.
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
fn an_entry_answered_as_it_expects_gives_no_problem() {
    let entry = seeded("seeded-answered-as-expected", EXPECTS_AS_ANSWERED, SOURCE);
    let problems = listed(&entry);
    assert!(
        problems.is_empty(),
        "every row answered as expected is no problem: {problems:#?}"
    );
}

#[test]
fn a_row_answered_otherwise_is_a_problem_naming_the_path_and_both_sides() {
    let entry = seeded(
        "seeded-present-expected-absent-answered",
        EXPECTS_UNDECLARED_PRESENT,
        SOURCE,
    );
    let problem = sole_problem(&entry);
    let lowered = problem.to_lowercase();
    assert!(
        problem.contains(&entry.id.to_string())
            && problem.contains("`A.nothing`")
            && lowered.contains("present")
            && lowered.contains("absent"),
        "the problem names the entry, the path, the expectation and the answer: {problem}"
    );
}

#[test]
fn a_same_as_row_answered_unequal_is_a_problem_naming_both_paths() {
    let entry = seeded(
        "seeded-same-as-expected-unequal-answered",
        EXPECTS_ROOT_SAME_AS_UNDECLARED,
        SOURCE,
    );
    let problem = sole_problem(&entry);
    assert!(
        problem.contains(&entry.id.to_string())
            && problem.contains("`A`")
            && problem.contains("`A.nothing`"),
        "the problem names the entry and both paths: {problem}"
    );
}

#[test]
fn an_entrys_path_depth_setting_reaches_the_snapshot() {
    let entry = seeded(
        "seeded-limit-under-a-path-depth",
        EXPECTS_LIMIT_UNDER_A_SETTING,
        HOLDING,
    );
    let problems = listed(&entry);
    assert!(
        problems.is_empty(),
        "a path below the entry's path depth answers `limit`: {problems:#?}"
    );
}

#[test]
fn an_entry_whose_verdicts_are_answered_as_expected_gives_no_problem() {
    let entry = seeded(
        "seeded-verdicts-answered-as-expected",
        EXPECTS_VERDICTS_AS_ANSWERED,
        VERDICTS,
    );
    let problems = listed(&entry);
    assert!(
        problems.is_empty(),
        "every verdict answered as expected is no problem: {problems:#?}"
    );
}

#[test]
fn a_verdict_answered_otherwise_is_a_problem_naming_the_path_and_both_sides() {
    let entry = seeded(
        "seeded-satisfied-expected-violated-answered",
        EXPECTS_VIOLATED_SATISFIED,
        VERDICTS,
    );
    let problem = sole_problem(&entry);
    let lowered = problem.to_lowercase();
    assert!(
        problem.contains(&entry.id.to_string())
            && problem.contains("`A/constraint[0]`")
            && lowered.contains("satisfied")
            && lowered.contains("violated"),
        "the problem names the entry, the path, the expectation and the answer: {problem}"
    );
}

#[test]
fn an_entry_whose_summary_and_arguments_are_answered_as_expected_gives_no_problem() {
    let entry = seeded(
        "seeded-summary-answered-as-expected",
        EXPECTS_SUMMARY_AS_ANSWERED,
        SUMMARISED,
    );
    let problems = listed(&entry);
    assert!(
        problems.is_empty(),
        "a summary and verdicts on arguments answered as expected are no problem: \
         {problems:#?}"
    );
}

#[test]
fn a_summary_answered_otherwise_is_a_problem_naming_the_path() {
    let entry = seeded(
        "seeded-empty-summary-expected-counts-answered",
        EXPECTS_SUMMARY_OF_NOTHING,
        SUMMARISED,
    );
    let problem = sole_problem(&entry);
    assert!(
        problem.contains(&entry.id.to_string()) && problem.contains("`S/summary`"),
        "the problem names the entry and the path: {problem}"
    );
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

const PRESENCE: &str = "structure def Fan { param d : Length = 40mm  constraint d > 1mm }\n\
                        structure def Case { param cooled : Bool = false  \
                        sub fan : Fan where cooled }\n\
                        structure def Top {\n\
                            param x : Bool\n\
                            sub c : Case { cooled = x }\n\
                            sub off : Case\n\
                            sub on : Case { cooled = true }\n\
                            let p = present(self.c.fan)\n\
                            let q = present(self.off.fan)\n\
                            let r = present(self.on.fan)\n\
                            let fl = self.c.fan.d\n\
                        }\n";

/// `PRESENCE` as it is answered: `x` is a root's parameter with no value,
/// so `c.fan`'s guard is undefined of class partial and its presence is
/// undetermined, as is every path below it. `present` of it is undefined,
/// of `off.fan`, whose guard is false, false, and of `on.fan` true; a read
/// below it is undefined. The summary counts `c.fan` once as undetermined,
/// and nothing inside it, and `c`'s verdict on arguments, whose one argument
/// reads `x`; `off.fan` is absent and not counted.
const EXPECTS_PRESENCE_AS_ANSWERED: &str = r#"tests = "seeded"
rule = "seeded"
provenance = "PRD 12.1 rule 10"
needs = ["instance", "guard", "constraint", "summary"]
answer_basis = "seeded"

[[expect]]
path = "Top.c.fan"
presence = "undetermined"

[[expect]]
path = "Top.c.fan"
undetermined_because = "partial"

[[expect]]
path = "Top.c.fan.d"
presence = "undetermined"

[[expect]]
path = "Top.p"
value = "undefined"

[[expect]]
path = "Top.q"
value = "false"

[[expect]]
path = "Top.r"
value = "true"

[[expect]]
path = "Top.fl"
value = "undefined"

[[expect]]
path = "Top/summary"
summary = { violated = 0, undetermined = 2, failed = 0 }
"#;

#[test]
fn an_entry_of_presence_rows_answered_as_expected_gives_no_problem() {
    let entry = seeded(
        "seeded-presence-answered-as-expected",
        EXPECTS_PRESENCE_AS_ANSWERED,
        PRESENCE,
    );
    let problems = listed(&entry);
    assert!(
        problems.is_empty(),
        "presence undetermined, `present` and a read below such a member answered as \
         expected are no problem: {problems:#?}"
    );
}
