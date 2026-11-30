//! What the executor tells a running view-opener's record of what its
//! trials rested on (contract 6), as the nodes of its views read and
//! answer. A view a lookup opened to check a record records nothing.

use std::collections::BTreeMap;

use crate::content::Content;
use crate::failure::Failure;
use crate::index::{Entry, Index, Indexes, NodeKey, StateId};
use crate::input::InputKey;
use crate::outcome::Outcome;
use crate::path_table::{PathId, PathTable};
use crate::record::Answers;
use crate::rested_on::{Read, Recording};
use crate::task::Task;

/// The record of the running body that opened the view `state`, if
/// `state` is an open view a body opened.
fn of<'a>(
    state: StateId,
    indexes: &Indexes,
    tasks: &'a mut BTreeMap<NodeKey, Task>,
) -> Option<&'a mut Recording<NodeKey>> {
    state.view?;
    if !indexes.is_open(state) {
        return None;
    }
    let opener = NodeKey {
        state: StateId::of(state.snapshot),
        path: indexes.of(state).opener()?,
    };
    tasks.get_mut(&opener).map(Task::recording)
}

/// Notes what the lookup or body at `reader` read, as `answers` give it:
/// each item that did not depend, and the declaration of each declarer a
/// passed binding was read through, which its parent's answer holds; a
/// declarer that is the opener or above it has its declaration noted too,
/// since its step from its parent is the opener's own path step, and so
/// does a root declarer, whose declaration is its snapshot input.
pub(crate) fn reads(
    reader: NodeKey,
    answers: &Answers,
    indexes: &Indexes,
    paths: &PathTable,
    tasks: &mut BTreeMap<NodeKey, Task>,
) {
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
                    note_answer(recording, reader, parent, index.entry(parent));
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

/// Notes, in the record of the body at `opener`, what it read through a
/// view it opened, if `answers` are of such a read: the declaration of
/// each declarer a passed binding of its own was read through, as its own
/// state holds it, then each item that did not depend.
pub(crate) fn read_through_view(
    opener: NodeKey,
    answers: &Answers,
    indexes: &Indexes,
    tasks: &mut BTreeMap<NodeKey, Task>,
) {
    if answers.through_view().is_none() {
        return;
    }
    let recording = tasks
        .get_mut(&opener)
        .expect("a body that read through its view is held")
        .recording();
    let index = indexes.of(opener.state);
    for item in answers.items() {
        walked(recording, item.through, index);
        if let (Some(read), false) = (item.read, item.depended) {
            recording.rested_on(read.clone(), item.content);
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
        let content = declaration_content(*declarer, index);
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
/// there and did not depend on the substitution.
fn note_answer(
    recording: &mut Recording<NodeKey>,
    reader: NodeKey,
    path: PathId,
    entry: Option<&Entry>,
) {
    if let Some(entry) = entry.filter(|entry| !entry.depended) {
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
        Some((parent, _)) => note_answer(recording, key, parent, index.entry(parent)),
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
        recording.answered(key, entry.depended, paths.depth(key.path), about_paths);
    }
}
