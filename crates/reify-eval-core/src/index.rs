//! The index of each live state (contract 4.4, 5.5, 6): the final answer at
//! every path answered in it, with the inputs it was made of. A state is a
//! snapshot, or a view a body of a state opened, which has its snapshot's
//! inputs and its own answers, and supposes what the state it was opened
//! in supposes as well as its own substitution. Within a state a path is
//! answered once; a snapshot's index is kept while the host holds its
//! snapshot or a live request is on it, and a view's while the run that
//! opened it runs and holds the view's handle.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use imbl::OrdMap;

use crate::content::Content;
use crate::declaration::Declaration;
use crate::declared_children::ChildSteps;
use crate::dependence::Dependence;
use crate::input::{Input, InputKey};
use crate::limits::Limits;
use crate::outcome::{Erased, Outcome};
use crate::path_table::PathId;
use crate::rested_on::Read;
use crate::snapshot::{Snapshot, SnapshotId};

/// A view, numbered in the order the core opened it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ViewId(u64);

/// Which state a node is of: a snapshot, or a view opened in one of its
/// states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct StateId {
    pub snapshot: SnapshotId,
    pub view: Option<ViewId>,
}

impl StateId {
    pub fn of(snapshot: SnapshotId) -> Self {
        Self {
            snapshot,
            view: None,
        }
    }
}

/// A node of one state, where its final answer is filed: within a state a
/// path is answered once, by at most one body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct NodeKey {
    pub state: StateId,
    pub path: PathId,
}

/// A place an answer read (contract 4.4), as its index entry records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Place {
    /// Its own declaration: read from its parent's answer at its step, or,
    /// for a root, from its snapshot input.
    OwnDeclaration,
    /// A node, the declaration of a declarer a passed binding was read
    /// through (PRD 13.2 point 30), or a snapshot input.
    Read(Read),
}

/// What an answer read, in the order it read it, each place with the
/// content it read there.
pub(crate) type Reads = Arc<[(Place, Content)]>;

/// What an answer that read only its own declaration read: that
/// declaration, of `content`.
pub(crate) fn own_declaration(content: Content) -> Reads {
    Arc::new([(Place::OwnDeclaration, content)])
}

/// A path's final answer: its outcome, its content and, when a body
/// produced it, the declaration of the node that body ran for and the
/// steps of the children that run declared (contract 7.1); the level of
/// the deepest substitution it depended on, which is never above its
/// state's own; what it read; when it was filed; and what keeps a new
/// snapshot from inheriting it.
#[derive(Clone)]
pub(crate) struct Entry {
    pub outcome: Outcome<Erased>,
    pub declaration: Option<Arc<Declaration>>,
    pub content: Content,
    pub children_declared: ChildSteps,
    pub dependence: Dependence,
    pub reads: Reads,
    /// Its place in the order answers are filed in the core's indexes,
    /// given when it is filed.
    pub seq: u64,
    /// Whether the run that produced it opened a view, or the lookup that
    /// found it checked what a view-opener's trials rested on.
    pub opened_view: bool,
    /// Whether its path is a child a running body declared, or under one.
    pub under_declared_child: bool,
}

impl Entry {
    /// An answer no body produced: it has no declaration, declared no
    /// children and read nothing.
    pub fn settled(outcome: Outcome<Erased>, content: Content, dependence: Dependence) -> Self {
        Self {
            outcome,
            declaration: None,
            content,
            children_declared: ChildSteps::none(),
            dependence,
            reads: Arc::new([]),
            seq: 0,
            opened_view: false,
            under_declared_child: false,
        }
    }

    /// The answer of the node declared `declaration` at a path its view
    /// supposes: the supposed outcome, which depended on the substitution
    /// that supposes it, at that substitution's level.
    pub fn supposed(supposed: &Supposed, level: Dependence, declaration: Arc<Declaration>) -> Self {
        Self {
            declaration: Some(declaration),
            ..Self::settled(supposed.outcome.clone(), supposed.content, level)
        }
    }
}

/// What a node was declared as in its state, `D` being an outcome that may
/// be no declaration or a node's own declaration; the level of the
/// deepest substitution that depended on: that of the parent's answer it
/// was read from, or of what the run that declared it had read, in a
/// snapshot none; the content of that declaration as its own read; and
/// whether its path is a child a running body declared, or under one.
#[derive(Clone)]
pub(crate) struct Declared<D = Arc<Declaration>> {
    pub declaration: D,
    pub dependence: Dependence,
    pub read: Content,
    pub under_declared_child: bool,
}

/// An outcome a view supposes at a path, with its content.
#[derive(Clone)]
pub(crate) struct Supposed {
    pub outcome: Outcome<Erased>,
    pub content: Content,
}

/// What a view's index holds beyond a snapshot's: the path of the node
/// whose run opened it, the state that run is in, and the outcome it
/// supposes at each path, with the level of the substitution that
/// supposes it.
struct Opened {
    opener: PathId,
    parent: StateId,
    supposed: BTreeMap<PathId, (Supposed, Dependence)>,
}

pub(crate) struct Index {
    inputs: OrdMap<InputKey, Input>,
    limits: Limits,
    /// The state's own level: none for a snapshot, one past the level of
    /// the state a view was opened in.
    level: Dependence,
    entries: OrdMap<PathId, Entry>,
    /// The declaration of each node whose run has declared a child, filed
    /// when it first declares one: a child's passed binding is read
    /// through it while its declarer may still be running.
    declarers: OrdMap<PathId, Arc<Declaration>>,
    /// A view's opener and substitution; none for a snapshot.
    opened: Option<Opened>,
}

impl Index {
    pub fn input(&self, key: &InputKey) -> Option<&Input> {
        self.inputs.get(key)
    }

    /// The snapshot's limit settings.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    pub fn entry(&self, path: PathId) -> Option<&Entry> {
        self.entries.get(&path)
    }

    /// The state's own level.
    pub fn level(&self) -> Dependence {
        self.level
    }

    /// The outcome the index's view supposes at `path`, if any, with the
    /// level of the substitution that supposes it.
    pub fn supposed(&self, path: PathId) -> Option<(&Supposed, Dependence)> {
        let (supposed, level) = self.opened.as_ref()?.supposed.get(&path)?;
        Some((supposed, *level))
    }

    /// The path of the node whose run opened the index's view; none for a
    /// snapshot.
    pub fn opener(&self) -> Option<PathId> {
        self.opened.as_ref().map(|opened| opened.opener)
    }

    /// The state the index's view was opened in, where its opener runs;
    /// none for a snapshot.
    pub fn parent(&self) -> Option<StateId> {
        self.opened.as_ref().map(|opened| opened.parent)
    }

    /// The declaration of the node at `path`, known where its run declared
    /// a child or its answer is filed with one.
    pub fn declaration(&self, path: PathId) -> Option<&Declaration> {
        let filed = || self.entries.get(&path)?.declaration.as_ref();
        self.declarers
            .get(&path)
            .or_else(filed)
            .map(|declaration| &**declaration)
    }
}

#[derive(Default)]
pub(crate) struct Indexes {
    by_state: BTreeMap<StateId, Index>,
    /// How many views have been opened.
    views: u64,
    /// How many answers have been filed.
    filed: u64,
}

impl Indexes {
    /// The index of `snapshot`, made empty if it has none.
    ///
    /// # Panics
    ///
    /// If a limit setting of `snapshot` is not a u64.
    pub fn open(&mut self, snapshot: &Snapshot) {
        self.by_state
            .entry(StateId::of(snapshot.id()))
            .or_insert_with(|| Index {
                inputs: snapshot.inputs().clone(),
                limits: Limits::of(snapshot.inputs()),
                level: Dependence::NONE,
                entries: OrdMap::new(),
                declarers: OrdMap::new(),
                opened: None,
            });
    }

    /// Opens an empty index for a new view in `parent`, which the run of
    /// the node at `opener` in that state opened, supposing `own`: it has
    /// the parent's inputs and limit settings, its level is one past the
    /// parent's, and it supposes what the parent supposes, each place at
    /// the level it was supposed at, and `own` at its own level, which
    /// wins at a place both name.
    ///
    /// # Panics
    ///
    /// If the index of `parent` was never opened or has been dropped.
    pub fn open_view(
        &mut self,
        parent: StateId,
        opener: PathId,
        own: BTreeMap<PathId, Supposed>,
    ) -> StateId {
        let enclosing = self.of(parent);
        let (inputs, level) = (enclosing.inputs.clone(), enclosing.level.inside());
        let mut supposed = enclosing
            .opened
            .as_ref()
            .map(|opened| opened.supposed.clone())
            .unwrap_or_default();
        supposed.extend(own.into_iter().map(|(path, own)| (path, (own, level))));
        let index = Index {
            limits: Limits::of(&inputs),
            inputs,
            level,
            entries: OrdMap::new(),
            declarers: OrdMap::new(),
            opened: Some(Opened {
                opener,
                parent,
                supposed,
            }),
        };
        self.views += 1;
        let state = StateId {
            snapshot: parent.snapshot,
            view: Some(ViewId(self.views)),
        };
        self.by_state.insert(state, index);
        state
    }

    /// The state the run of the node at `path` is in, where `path` is the
    /// opener of `state`'s view or of a view `state`'s view was opened
    /// inside (contract 7.7); none where it is the opener of none.
    ///
    /// # Panics
    ///
    /// If the index of `state`, or of a state it was opened inside, was
    /// never opened or has been dropped.
    pub fn opener_runs_in(&self, state: StateId, path: PathId) -> Option<StateId> {
        let mut at = self.of(state);
        while let Some(opened) = &at.opened {
            if opened.opener == path {
                return Some(opened.parent);
            }
            at = self.of(opened.parent);
        }
        None
    }

    /// Drops the index of `state`, a view whose opener's run has ended.
    pub fn close(&mut self, state: StateId) {
        self.by_state.remove(&state);
    }

    /// Whether the index of `state` is kept.
    pub fn is_open(&self, state: StateId) -> bool {
        self.by_state.contains_key(&state)
    }

    /// # Panics
    ///
    /// If the index of `state` was never opened or has been dropped.
    pub fn of(&self, state: StateId) -> &Index {
        self.by_state.get(&state).unwrap_or_else(|| lost(state))
    }

    /// Files the final answer at `path` in the index of `state`, next in
    /// the order answers are filed.
    ///
    /// # Panics
    ///
    /// If the index of `state` was never opened or has been dropped, or if
    /// `entry` depended on a substitution deeper than `state`'s own: a state
    /// sees no substitution of a view opened inside it.
    pub fn file(&mut self, state: StateId, path: PathId, mut entry: Entry) {
        let Some(index) = self.by_state.get_mut(&state) else {
            lost(state)
        };
        assert!(
            entry.dependence <= index.level,
            "an answer in {state:?} depends on no substitution deeper than its own level {:?}, \
             but the one at {path:?} depended at {:?}",
            index.level,
            entry.dependence,
        );
        self.filed += 1;
        entry.seq = self.filed;
        index.entries.insert(path, entry);
    }

    /// Files `declaration` as that of the node at `path` in the index of
    /// `state`, which declares a child: within a state a node has one
    /// declaration.
    ///
    /// # Panics
    ///
    /// If the index of `state` was never opened or has been dropped.
    pub fn file_declarer(&mut self, state: StateId, path: PathId, declaration: &Arc<Declaration>) {
        let Some(index) = self.by_state.get_mut(&state) else {
            lost(state)
        };
        index
            .declarers
            .entry(path)
            .or_insert_with(|| Arc::clone(declaration));
    }

    /// Drops the index of each state on a snapshot `live` says is not live,
    /// returning those snapshots.
    pub fn prune(&mut self, live: impl Fn(SnapshotId) -> bool) -> BTreeSet<SnapshotId> {
        let mut dropped = BTreeSet::new();
        self.by_state.retain(|state, _| {
            let kept = live(state.snapshot);
            if !kept {
                dropped.insert(state.snapshot);
            }
            kept
        });
        dropped
    }

    pub fn clear(&mut self) {
        self.by_state.clear();
    }
}

/// Refuses work on a state whose index is gone: work on a state keeps its
/// index.
pub(crate) fn lost(state: StateId) -> ! {
    panic!("work on a state keeps its index, and {state:?} has none")
}
