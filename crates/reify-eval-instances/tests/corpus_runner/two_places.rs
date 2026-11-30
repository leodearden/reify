//! Scenario H6, the two-places run (docs/prds/instances-on-the-core.md
//! section 5.8): each eligible ready entry is evaluated at its roots, then
//! at a second place, the sub `r` of a holder definition appended to its
//! entry file. A node reused at a second place costs no body run when its
//! reads give equal contents (contract 5.3), so each counted path answers
//! there as at its root, with no body run of any kind.
//!
//! An entry is eligible when it has path rows, no compile-error row and no
//! `[settings]`, and each root is a definition of the entry module whose
//! unguarded cells all have a unit: a cell with none reads the root
//! marker, which a sub has not. A path is counted unless it is the root
//! itself, whose node is asked once beforehand with the holder's machinery,
//! or its root answer is `cycle`, `limit` or `blocked`. An excluded path's
//! answers are compared alone.
//!
//! A ring's nodes are answered `cycle` by no body, so they have no stored
//! result to reuse, and a ring runs its bodies at every new place, whoever
//! reads it first. So each path whose root answer is `cycle` is asked at
//! the second place before any counted path: a counted path that reads the
//! ring, a summary say, then finds it answered, and its zero-run check is
//! about reuse alone. Nothing else is asked early, since an early ask of
//! what a counted path reads would hide a reuse miss of it.

use reify_core::{DefinitionName, InstancePath, PathName, PathStep};
use reify_eval_instances::{AnswerFailure, DemandError, Host, HostAnswer, MemberKinds, Settings};
use reify_eval_source::{DefinitionList, MemberKind, compile_entry};

use crate::compile_step::entry_file;
use crate::corpus_tree::{LoadedEntry, Problem};
use crate::evaluate_step::{demanded, path_rows, roots};
use crate::expectation::Form;
use crate::ready::ready_entries;

/// The sub of each holder that is the second place of its root.
const SECOND_PLACE: &str = "r";

/// What asking one path gave.
type Asked = Result<HostAnswer, DemandError>;

/// One root and the holder whose sub `r` is its second place.
struct Held {
    root: DefinitionName,
    holder: DefinitionName,
}

impl Held {
    /// `path`, a path under the root, at the second place.
    fn second_place(&self, path: &InstancePath) -> InstancePath {
        let mut steps = vec![PathStep::Member(second_place_name())];
        steps.extend(path.steps().iter().cloned());
        InstancePath::from_steps(self.holder.clone(), steps)
            .unwrap_or_else(|error| panic!("`{path}` below a sub is a path: {error}"))
    }
}

fn second_place_name() -> PathName {
    PathName::new(SECOND_PLACE).expect("an identifier")
}

/// The paths of one entry asked at their second places.
#[derive(Default)]
struct Checked {
    counted: Vec<String>,
    excluded: Vec<String>,
}

/// The entry's checked paths and every problem the two places gave; none
/// where the entry is not eligible.
fn two_places(entry: &LoadedEntry) -> Option<(Checked, Vec<Problem>)> {
    let problem = |what: String| Problem::new(&entry.id, what);
    let (rows, _) = path_rows(entry);
    let has_compile_error = entry
        .record
        .expect
        .iter()
        .any(|row| matches!(row.form, Form::CompileError { .. }));
    if rows.is_empty() || has_compile_error || entry.record.settings.is_some() {
        return None;
    }
    let file = entry_file(entry)?;
    let path_of_file = entry.sources.import_root.join(&file.name);
    let written = compile_entry(&path_of_file, &file.text).ok()?.definitions;
    let paths = demanded(&rows);
    let roots = roots(&paths);
    if !roots.iter().all(|root| rooted_here(&written, root)) {
        return None;
    }

    let held = holders(&written, &roots);
    let mut text = file.text.clone();
    for Held { root, holder } in &held {
        text.push_str(&format!(
            "\nstructure def {} {{ sub {SECOND_PLACE} : {} }}\n",
            holder.name().as_str(),
            root.name().as_str()
        ));
    }
    let definitions = match compile_entry(&path_of_file, &text) {
        Ok(output) => output.definitions,
        Err(refusal) => {
            return Some((
                Checked::default(),
                vec![problem(format!(
                    "the second output refused the entry file with its holders: {refusal:?}"
                ))],
            ));
        }
    };

    let mut host = Host::new();
    let loaded_roots: Vec<DefinitionName> = held
        .iter()
        .flat_map(|held| [held.root.clone(), held.holder.clone()])
        .collect();
    let loaded = host.load(
        &definitions,
        &MemberKinds::built(),
        &loaded_roots,
        &Settings::default(),
    );
    let at_root: Vec<(&InstancePath, Asked)> = paths
        .iter()
        .map(|path| (*path, host.answer(&loaded, path)))
        .collect();
    for held in &held {
        let _ = host.answer(
            &loaded,
            &held.second_place(&InstancePath::new(held.root.clone())),
        );
    }

    let mut checked = Checked::default();
    let mut problems = Vec::new();
    let held_of = |path: &InstancePath| {
        held.iter()
            .find(|held| held.root == *path.root())
            .expect("every path's root is held")
    };
    let (cycles, rest): (Vec<_>, Vec<_>) = at_root
        .iter()
        .partition(|(_, answer)| matches!(answer, Ok(HostAnswer::Failed(AnswerFailure::Cycle))));
    let (counted, excluded): (Vec<_>, Vec<_>) = rest
        .into_iter()
        .partition(|(path, answer)| is_counted(path, answer));
    let in_order = cycles
        .into_iter()
        .map(|row| (row, false))
        .chain(counted.into_iter().map(|row| (row, true)))
        .chain(excluded.into_iter().map(|row| (row, false)));
    for ((path, answer), counts_runs) in in_order {
        let second = held_of(path).second_place(path);
        let before = host.body_runs();
        let again = host.answer(&loaded, &second);
        let runs = host.body_runs().since(&before);
        if again != *answer {
            problems.push(problem(format!(
                "`{path}` is answered {answer:?}, but `{second}` {again:?}"
            )));
        }
        if counts_runs && runs.total() != 0 {
            problems.push(problem(format!(
                "`{second}` cost body runs {runs:?}, where `{path}` was answered before"
            )));
        }
        let list = if counts_runs {
            &mut checked.counted
        } else {
            &mut checked.excluded
        };
        list.push(path.to_string());
    }
    Some((checked, problems))
}

/// Whether `root` is a definition of the entry module whose unguarded
/// cells all have a unit.
fn rooted_here(definitions: &DefinitionList, root: &DefinitionName) -> bool {
    root.module().is_none()
        && definitions.get(root).is_some_and(|definition| {
            definition
                .members
                .iter()
                .filter(|member| member.kind == MemberKind::Cell && !member.guarded)
                .all(|member| member.unit.is_some())
        })
}

/// A holder for each of `roots`, each named as no definition of
/// `definitions` and no other holder is.
fn holders(definitions: &DefinitionList, roots: &[DefinitionName]) -> Vec<Held> {
    let mut held: Vec<Held> = Vec::new();
    for root in roots {
        let taken = |name: &DefinitionName| {
            definitions.get(name).is_some() || held.iter().any(|held| held.holder == *name)
        };
        let holder = (0..)
            .map(|n| {
                let text = format!("TwoPlaces{}{n}", root.name().as_str());
                DefinitionName::new(None, PathName::new(text).expect("an identifier"))
            })
            .find(|name| !taken(name))
            .expect("some holder name is free");
        held.push(Held {
            root: root.clone(),
            holder,
        });
    }
    held
}

/// Whether the path `path`, answered `answer` at its root, is counted.
fn is_counted(path: &InstancePath, answer: &Asked) -> bool {
    !path.steps().is_empty()
        && !matches!(
            answer,
            Ok(HostAnswer::Failed(
                AnswerFailure::Cycle | AnswerFailure::Limit | AnswerFailure::Blocked
            ))
        )
}

/// Scenario H6.
#[test]
fn scenario_h6() {
    let (ready, mut problems) = ready_entries();
    let mut checked_entries = 0;
    for entry in &ready {
        let Some((checked, found)) = two_places(entry) else {
            continue;
        };
        checked_entries += 1;
        println!(
            "{}: counted {:?}; excluded {:?}",
            entry.id, checked.counted, checked.excluded
        );
        problems.extend(found);
    }
    assert!(
        checked_entries > 0,
        "the two-places run checks at least one entry"
    );
    let listed: Vec<String> = problems.iter().map(ToString::to_string).collect();
    assert!(
        problems.is_empty(),
        "{} two-places problems in the corpus:\n{}",
        problems.len(),
        listed.join("\n")
    );
}
