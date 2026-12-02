//! What the executor tells a running view-opener's record of what its
//! trials rested on (contract 6), as the nodes of its views read and
//! answer. A view a lookup opened to check a record records nothing.

use std::collections::BTreeMap;

use crate::content::Content;
use crate::dependence::Dependence;
use crate::failure::Failure;
use crate::index::{Entry, Index, Indexes, NodeKey, StateId};
use crate::input::InputKey;
use crate::outcome::Outcome;
use crate::path_table::{PathId, PathTable};
use crate::record::Answers;
use crate::rested_on::{Read, Recording};
use crate::task::Task;

/// The record of the running body that opened the view `state`, if
/// `state` is an open view a body opened. The body runs in the state the
/// view was opened in.
fn of<'a>(
    state: StateId,
    indexes: &Indexes,
    tasks: &'a mut BTreeMap<NodeKey, Task>,
) -> Option<&'a mut Recording<NodeKey>> {
    state.view?;
    if !indexes.is_open(state) {
        return None;
    }
    let index = indexes.of(state);
    let opener = NodeKey {
        state: index.parent()?,
        path: index.opener()?,
    };
    tasks.get_mut(&opener).map(Task::recording)
}

/// Refuses the record of each running body whose trials hold `state`,
/// where a body has just opened a view: the opener of `state`'s view and
/// of each view that view was opened inside. What a view opened inside
/// their trials reads, no record of theirs sees (contract 6), so their
/// runs are filed nowhere; the new view's opener's own record is filed as
/// any record.
pub(crate) fn opened_inside(
    state: StateId,
    indexes: &Indexes,
    tasks: &mut BTreeMap<NodeKey, Task>,
) {
    let mut index = indexes.of(state);
    while let (Some(parent), Some(opener)) = (index.parent(), index.opener()) {
        let opener = NodeKey {
            state: parent,
            path: opener,
        };
        if let Some(task) = tasks.get_mut(&opener) {
            task.recording().refuse();
        }
        index = indexes.of(parent);
    }
}

/// Notes what the lookup or body at `reader` read in its own state, as
/// `answers` give it: each item that did not depend, and the declaration
/// of each declarer a passed binding was read through, which its parent's
/// answer holds; a declarer that is the opener or above it has its
/// declaration noted too, since its step from its parent is the opener's
/// own path step, and so does a root declarer, whose declaration is its
/// snapshot input. What a reader read through a view of its own is not of
/// its state, and is its own record's.
pub(crate) fn reads(
    reader: NodeKey,
    answers: &Answers,
    indexes: &Indexes,
    paths: &PathTable,
    tasks: &mut BTreeMap<NodeKey, Task>,
) {
    if answers.through_view().is_some() {
        return;
    }
    let Some(recording) = of(reader.state, indexes, tasks) else {
        return;
    };
    let index = indexes.of(reader.state);
    for item in answers.items() {
        for declarer in item.through {
            let key = NodeKey {
                state: reader.state,
                path: *declarer,
            };
            let parent = paths.parent(*declarer).map(|(parent, _)| parent);
            match parent {
                Some(_) if recording.is_declared_by_independent_run(key) => {
                    recording.note_unpinned(reader);
                }
                None => note_declaration(recording, reader, *declarer, index),
                Some(parent) => {
                    note_answer(recording, reader, parent, index);
                    if is_on_openers_path(*declarer, index, paths) {
                        note_declaration(recording, reader, *declarer, index);
                    }
                }
            }
        }
        if let (Some(read), false) = (item.read, item.depended) {
            recording.note(reader, read.clone(), item.content);
        }
    }
}

/// Notes what the body at `reader` read, as `answers` give it, before they
/// are replied to it: a read through a view it opened, in its own record;
/// any other, as `reads` does, in the record of the opener of its view.
pub(crate) fn replied(
    reader: NodeKey,
    answers: &Answers,
    indexes: &Indexes,
    paths: &PathTable,
    tasks: &mut BTreeMap<NodeKey, Task>,
) {
    if answers.through_view().is_some() {
        read_through_view(reader, answers, indexes, tasks);
    } else {
        reads(reader, answers, indexes, paths, tasks);
    }
}

/// Notes, in the record of the body at `opener`, what it read through a
/// view it opened, as `answers` give it: the declaration of each declarer
/// a passed binding of its own was read through, as its own state holds
/// it, then each item that did not depend.
fn read_through_view(
    opener: NodeKey,
    answers: &Answers,
    indexes: &Indexes,
    tasks: &mut BTreeMap<NodeKey, Task>,
) {
    let recording = tasks
        .get_mut(&opener)
        .expect("a body that read through its view is held")
        .recording();
    let index = indexes.of(opener.state);
    for item in answers.items() {
        walked(recording, item.through, index);
        if let (Some(read), false) = (item.read, item.depended) {
            recording.rested_on(read.clone(), || item.content);
        }
    }
}

/// Notes, as what an opener's trials rested on, the declaration `index`
/// holds for each declarer in `through`, which a passed binding of the
/// opener's own walked through: in a read through its view, or in a ref of
/// its view's substitution. Each is above the opener, so no member's
/// answer says which declaration was read.
pub(crate) fn walked(recording: &mut Recording<NodeKey>, through: &[PathId], index: &Index) {
    for declarer in through {
        let content = || declaration_content(*declarer, index);
        recording.rested_on(Read::Declaration(*declarer), content);
    }
}

/// The content of the declaration `index` holds for the declarer at
/// `declarer`, which a passed binding was read through.
fn declaration_content(declarer: PathId, index: &Index) -> Content {
    let declaration = index
        .declaration(declarer)
        .expect("a declarer a passed binding was read through has its declaration filed");
    Content::of_declaration(declaration)
}

/// Notes that the reader at `reader` read the answer at `path`, if it is
/// there in `index`, the view's, and did not depend on the view's own
/// substitution.
fn note_answer(recording: &mut Recording<NodeKey>, reader: NodeKey, path: PathId, index: &Index) {
    let depended = |entry: &&Entry| entry.dependence.is_own(index.level());
    if let Some(entry) = index.entry(path).filter(|entry| !depended(entry)) {
        recording.note(reader, Read::Node(path), entry.content);
    }
}

/// Whether `node` is the opener of `index`'s view or above it.
fn is_on_openers_path(node: PathId, index: &Index, paths: &PathTable) -> bool {
    index
        .opener()
        .is_some_and(|opener| paths.steps_up(opener, node).is_some())
}

/// Notes that the reader at `reader` read the declaration `index` holds
/// for the declarer at `declarer`.
fn note_declaration(
    recording: &mut Recording<NodeKey>,
    reader: NodeKey,
    declarer: PathId,
    index: &Index,
) {
    let content = declaration_content(declarer, index);
    recording.note(reader, Read::Declaration(declarer), content);
}

/// Notes the declaration read that works out the path at `key`: a root's
/// snapshot input, or its parent's answer.
pub(crate) fn resolved(
    key: NodeKey,
    indexes: &Indexes,
    paths: &PathTable,
    tasks: &mut BTreeMap<NodeKey, Task>,
) {
    let Some(recording) = of(key.state, indexes, tasks) else {
        return;
    };
    let index = indexes.of(key.state);
    match paths.parent(key.path) {
        Some((parent, _)) => note_answer(recording, key, parent, index),
        None => {
            let root = paths
                .as_root(key.path)
                .expect("a path with no parent is a root");
            let input = InputKey::Root(root.clone());
            let content = index
                .input(&input)
                .map_or_else(Content::absent, Content::of_input);
            recording.note(key, Read::Input(input), content);
        }
    }
}

/// Notes that the child at `child` was declared by a run not known to
/// depend on the substitution.
pub(crate) fn declared_by_independent_run(
    child: NodeKey,
    indexes: &Indexes,
    tasks: &mut BTreeMap<NodeKey, Task>,
) {
    if let Some(recording) = of(child.state, indexes, tasks) {
        recording.declared_by_independent_run(child);
    }
}

/// Notes the final answer `entry` at `key`.
pub(crate) fn answered(
    key: NodeKey,
    entry: &Entry,
    indexes: &Indexes,
    paths: &PathTable,
    tasks: &mut BTreeMap<NodeKey, Task>,
) {
    let about_paths = matches!(
        entry.outcome,
        Outcome::Failure(
            Failure::TooDeep { .. } | Failure::TooManyChildren { .. } | Failure::Cycle
        )
    );
    if let Some(recording) = of(key.state, indexes, tasks) {
        let depended = entry.dependence.is_own(indexes.of(key.state).level());
        recording.answered(key, depended, paths.depth(key.path), about_paths);
    }
}

/// Notes that the node at `key` left the nodes in progress without
/// answering, with the `dependence` of what it read so far: it depended
/// where that is on its view's own substitution.
pub(crate) fn dropped(
    key: NodeKey,
    dependence: Dependence,
    indexes: &Indexes,
    paths: &PathTable,
    tasks: &mut BTreeMap<NodeKey, Task>,
) {
    if let Some(recording) = of(key.state, indexes, tasks) {
        let depended = dependence.is_own(indexes.of(key.state).level());
        recording.dropped(key, depended, paths.depth(key.path));
    }
}
