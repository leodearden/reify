//! Scenario H6, the two-places run (docs/prds/instances-on-the-core.md
//! section 5.8): each eligible ready entry is evaluated at its roots, then
//! at a second place, the sub `r` of a holder definition appended to its
//! entry file. A node reused at a second place costs no body run when its
//! reads give equal contents (contract 5.3), so each counted path answers
//! there as at its root, with no body run of any kind.
//!
//! The roots are those evaluate_step declares, found on the file as written
//! before any holder is appended, since a holder uses its root. Only the
//! paths under a declared root are compared: a path under another answers
//! absent at its root, which the holder would declare. Each root those
//! paths name is held; a declared root they do not name is loaded and not
//! held.
//!
//! An entry is eligible when it has a path under a declared root, no
//! compile-error row and no `[settings]`, and each held root is a
//! definition of the entry module whose evaluated cells all have a unit: a
//! cell with none reads the root marker, which a sub has not. A cell is
//! evaluated wherever it is written, under a guard or in a then-branch,
//! except at or below an else branch or a match arm, which answers
//! no-kind-supplied (θ₂, #10648). A path is counted unless it is the root
//! itself, whose node is asked once beforehand with the holder's
//! machinery, or its root answer is `cycle`, `limit` or `blocked`. An
//! excluded path's answers are compared alone.
//!
//! A ring's nodes are answered `cycle` by no body, so they have no stored
//! result to reuse, and each cell of a ring runs its body once at every new
//! place, whoever reads it first. So every evaluated cell that answers
//! `cycle` at its root, looked for through the root's subs down to the
//! depth of its deepest row, is asked at the second place before any
//! counted path, and those asks together must cost one body run per ring
//! cell and nothing more. A node outside the rings that a ring cell reads
//! is first asked at the second place in that window; reused, it costs no
//! run, and a reuse miss of it is the extra run the count shows. A counted
//! path that reads a ring, a summary say, then finds it answered, and its
//! zero-run check is about reuse alone.
//!
//! A cell below a sub that answers `cycle` answers its declarer's failure
//! and runs no body, so it is no ring cell and is not asked first. A ring
//! whose nodes are no member cells, a guard or count cell, a collection, an
//! instance or a member list, is not looked for: no typed path names a
//! member list, so its nodes cannot be counted, and its paths that answer
//! `cycle` are excluded and compared alone.

use reify_core::{DefinitionName, InstancePath, PathName, PathStep};
use reify_eval_instances::{AnswerFailure, DemandError, Host, HostAnswer, MemberKinds, Settings};
use reify_eval_source::{
    DeclaredType, DefinitionList, Member, MemberKind, MemberTable, compile_entry,
};

use crate::compile_step::entry_file;
use crate::corpus_tree::{LoadedEntry, Problem};
use crate::declared_roots::{declared_roots, named_roots};
use crate::evaluate_step::{demanded, path_rows};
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

/// The paths of one entry asked at their second places, and the ring cells
/// asked there first.
#[derive(Default)]
struct Checked {
    ring: Vec<String>,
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
    let rows_paths = demanded(&rows);
    let declared = declared_roots(entry, &written, &rows_paths);
    let paths: Vec<&InstancePath> = rows_paths
        .into_iter()
        .filter(|path| declared.contains(path.root()))
        .collect();
    let named = named_roots(&paths);
    if paths.is_empty() || !named.iter().all(|root| rooted_here(&written, root)) {
        return None;
    }

    let held = holders(&written, &named);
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
    let loaded_roots: Vec<DefinitionName> = declared
        .into_iter()
        .chain(held.iter().map(|held| held.holder.clone()))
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
    let ring: Vec<InstancePath> = held
        .iter()
        .flat_map(|held| cells_below(&definitions, &held.root, deepest(&paths, &held.root)))
        .filter(|cell| {
            is_cycle(&host.answer(&loaded, cell))
                && !subs_above(cell).any(|sub| is_cycle(&host.answer(&loaded, &sub)))
        })
        .collect();
    let before = host.body_runs();
    for cell in &ring {
        let _ = host.answer(&loaded, &held_of(cell).second_place(cell));
    }
    let ring_runs = host.body_runs().since(&before).total();
    if ring_runs != ring.len() as u64 {
        problems.push(problem(format!(
            "the {} ring cells cost {ring_runs} body runs at the second place, where each \
             runs once and nothing else runs: a node a ring cell reads was not reused, or \
             a ring cell lies deeper than the cells looked for",
            ring.len()
        )));
    }
    checked.ring = ring.iter().map(ToString::to_string).collect();

    let (counted, excluded): (Vec<_>, Vec<_>) = at_root
        .iter()
        .partition(|(path, answer)| is_counted(path, answer));
    let in_order = counted
        .into_iter()
        .map(|row| (row, true))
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

/// Whether `root` is a definition of the entry module whose evaluated
/// cells all have a unit.
fn rooted_here(definitions: &DefinitionList, root: &DefinitionName) -> bool {
    root.module().is_none()
        && definitions.get(root).is_some_and(|definition| {
            evaluated_members(&definition.members)
                .into_iter()
                .filter(|member| member.kind == MemberKind::Cell)
                .all(|member| member.unit.is_some())
        })
}

/// Each member of `table` an instance evaluates, in table order: its own,
/// and those of each group branch that is no alternative, at any depth.
fn evaluated_members(table: &MemberTable) -> Vec<&Member> {
    let mut members = Vec::new();
    for member in table {
        members.push(member);
        for (at, branch) in member.branches.iter().enumerate() {
            if !member.branch_is_alternative(at) {
                members.extend(evaluated_members(branch));
            }
        }
    }
    members
}

/// Each evaluated cell below `root`, through its evaluated subs, at most
/// `depth` member steps down, each once: what a ring can be made of.
fn cells_below(
    definitions: &DefinitionList,
    root: &DefinitionName,
    depth: usize,
) -> Vec<InstancePath> {
    let mut cells: Vec<InstancePath> = Vec::new();
    let mut open = vec![(root.clone(), Vec::new())];
    while let Some((definition, steps)) = open.pop() {
        let Some(written) = definitions.get(&definition) else {
            continue;
        };
        for member in evaluated_members(&written.members) {
            let Some(name) = &member.name else {
                continue;
            };
            let mut below: Vec<PathStep> = steps.clone();
            below.push(PathStep::Member(name.clone()));
            match (member.kind, &member.declared_type) {
                (MemberKind::Cell, _) => {
                    let cell = InstancePath::from_steps(root.clone(), below)
                        .unwrap_or_else(|error| panic!("a cell below a root is a path: {error}"));
                    if !cells.contains(&cell) {
                        cells.push(cell);
                    }
                }
                (MemberKind::Sub, DeclaredType::Definition(sub)) if below.len() < depth => {
                    open.push((sub.clone(), below));
                }
                _ => {}
            }
        }
    }
    cells
}

/// The path of each sub `cell` lies below, outermost first: its proper
/// prefixes below its root.
fn subs_above(cell: &InstancePath) -> impl Iterator<Item = InstancePath> + '_ {
    (1..cell.steps().len()).map(move |depth| {
        InstancePath::from_steps(cell.root().clone(), cell.steps()[..depth].to_vec())
            .unwrap_or_else(|error| panic!("a prefix of `{cell}` is a path: {error}"))
    })
}

/// The most steps any of `paths` under `root` takes.
fn deepest(paths: &[&InstancePath], root: &DefinitionName) -> usize {
    paths
        .iter()
        .filter(|path| path.root() == root)
        .map(|path| path.steps().len())
        .max()
        .unwrap_or(0)
}

fn is_cycle(answer: &Asked) -> bool {
    matches!(answer, Ok(HostAnswer::Failed(AnswerFailure::Cycle)))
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

/// A root is held only when every cell it evaluates has a unit: a guarded
/// cell or one in a then-branch with none reads the root marker, and one
/// in an else branch is not evaluated.
#[test]
fn a_root_with_an_evaluated_cell_of_no_unit_is_not_held() {
    let written = compile_entry(
        std::path::Path::new("/nonexistent/two-places.ri"),
        "structure def Guarded { param on : Bool = true  param d : Length where on }\n\
         structure def Then { param on : Bool = true  where on { param d : Length } }\n\
         structure def Else { param on : Bool = true  \
         where on { param d : Length = 1mm } else { param e : Length } }\n",
    )
    .expect("the second output lowers the source")
    .definitions;
    let held = |name: &str| {
        let root = DefinitionName::new(None, PathName::new(name).expect("an identifier"));
        rooted_here(&written, &root)
    };
    assert_eq!(
        [held("Guarded"), held("Then"), held("Else")],
        [false, false, true]
    );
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
            "{}: ring {:?}; counted {:?}; excluded {:?}",
            entry.id, checked.ring, checked.counted, checked.excluded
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
