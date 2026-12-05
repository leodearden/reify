//! The confirmations going on (contract 4.4): each new snapshot's walk over
//! what it inherited, and the re-checks of inherited entries, for that walk
//! or for a reader. A walk covers its snapshot's own state, never a view
//! opened in it, and goes with that snapshot's index.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::confirm::{Change, Check, Confirmer, Decision, Walk};
use crate::counters::Counters;
use crate::index::{Entry, Indexes, NodeKey, StateId};
use crate::kept;
use crate::kinds::Kinds;
use crate::path_table::{PathId, PathTable};
use crate::requests::Requests;
use crate::snapshot::{Edited, SnapshotId};

#[derive(Default)]
pub(crate) struct Confirming {
    /// The confirmation of each new snapshot's inherited entries, while it
    /// goes on.
    walks: BTreeMap<SnapshotId, Walk>,
    /// The inherited entries being re-checked.
    confirmers: BTreeMap<NodeKey, Confirmer>,
}

/// What stepping a queued re-check found.
pub(crate) enum Stepped {
    /// Every read is as it was: the entry, now no longer re-checked, is
    /// confirmed.
    Confirmed(Entry),
    /// A read differs: the node is to be answered again.
    Differs,
    /// The read it is at awaits the answer at this path.
    Awaits(PathId),
    /// The read it is at is of the child at this path, which the entry
    /// records its run declaring: it is to be declared again as recorded
    /// (O2), and the re-check queued again.
    Declares(PathId),
}

/// How far a walk went on.
pub(crate) enum WalkOn {
    /// No live request is on its snapshot: it is dropped, and the entries
    /// it did not reach stay unconfirmed.
    Abandoned,
    /// It waits on an entry being worked on; whether it moved first.
    Waiting { moved: bool },
    /// It started re-checking the entry at this key, its current entry,
    /// which is to be queued.
    Rechecking(NodeKey),
    /// It chose the entry at `key` as its current entry, to be re-checked
    /// as the child its declarer at `declarer` records: the child is to be
    /// declared again as recorded (O2), then its re-check started.
    RecheckingDeclared { declarer: NodeKey, key: NodeKey },
    /// It ended: every entry of its snapshot's index counts as answered.
    Ended,
}

impl Confirming {
    /// Starts confirming what the index of `state` inherited from the
    /// snapshot `edited` names, the new snapshot's demand being kept: what
    /// the source's live requests kept is taken over, and the kept readers
    /// of each place that changed are dirty, and so is each entry whose
    /// back-read node was not inherited with it.
    pub fn start(
        &mut self,
        state: StateId,
        edited: &Edited,
        requests: &Requests,
        indexes: &mut Indexes,
        paths: &PathTable,
        counters: &mut Counters,
    ) {
        let source_demand = requests.demands_on(edited.from);
        let taken = kept::take_over(indexes, state, edited, source_demand, paths);
        counters.count_index_entries_touched(taken.removed);
        let walk = Walk::start(
            Arc::clone(&edited.changed),
            &taken.changed,
            &taken.orphans,
            indexes.of(state),
        );
        self.walks.insert(state.snapshot, walk);
    }

    /// Drops the walk of each snapshot in `dropped`, whose index was
    /// dropped, so that no walk outlives the index it confirms.
    pub fn forget(&mut self, dropped: &BTreeSet<SnapshotId>) {
        self.walks.retain(|snapshot, _| !dropped.contains(snapshot));
    }

    /// Whether the node at `key` is an inherited entry whose confirmation
    /// goes on and has not reached it.
    pub fn is_unconfirmed(&self, key: NodeKey, indexes: &Indexes) -> bool {
        self.walk(key).is_some() && indexes.of(key.state).unconfirmed(key.path).is_some()
    }

    /// Whether the node at `key` is the dirty entry its snapshot's walk is
    /// working on.
    pub fn is_current(&self, key: NodeKey) -> bool {
        self.walk(key)
            .is_some_and(|walk| walk.current() == Some(key.path))
    }

    /// The entry each walk is working on, while a live request is on its
    /// snapshot.
    pub fn current<'a>(&'a self, requests: &'a Requests) -> impl Iterator<Item = NodeKey> + 'a {
        self.walks.iter().filter_map(|(snapshot, walk)| {
            let path = walk.current()?;
            let state = StateId::of(*snapshot);
            requests
                .any_on(*snapshot)
                .then_some(NodeKey { state, path })
        })
    }

    /// How `answered`, the answer at `key`, differs from the entry
    /// inherited there, if that is not confirmed yet. Ask it before the
    /// answer is filed in the index: filing settles the path, and this
    /// then finds no change.
    pub fn change(&self, key: NodeKey, answered: &Entry, indexes: &Indexes) -> Change {
        if !self.is_unconfirmed(key, indexes) {
            return Change::NONE;
        }
        Change::between(indexes.of(key.state).unconfirmed(key.path), answered)
    }

    /// Notes in its snapshot's walk, if one goes on, that the entry at
    /// `key` counts as answered, as `change` says it differs from the one
    /// inherited there, the children at the steps where the two records of
    /// declared children differ included.
    pub fn settled(
        &mut self,
        key: NodeKey,
        change: &Change,
        indexes: &Indexes,
        paths: &mut PathTable,
    ) {
        let Some(walk) = self.walk_mut(key) else {
            return;
        };
        let children: Vec<_> = change
            .children()
            .iter()
            .map(|step| paths.child(key.path, step))
            .collect();
        walk.settled(key.path, change, &children, indexes.of(key.state));
    }

    /// Defers the inherited entry at `key`, whose re-check or new answer
    /// was dropped: its readers re-check it on their own behalf, if they
    /// still read it, and it is passed over otherwise.
    pub fn dropped(&mut self, key: NodeKey, indexes: &Indexes) {
        let Some(walk) = self.walk_mut(key) else {
            return;
        };
        if walk.is_working_on(key.path) {
            walk.defer(key.path, indexes.of(key.state));
        }
    }

    /// The inherited entries being re-checked.
    pub fn rechecks(&self) -> impl Iterator<Item = &NodeKey> {
        self.confirmers.keys()
    }

    pub fn is_rechecking(&self, key: NodeKey) -> bool {
        self.confirmers.contains_key(&key)
    }

    /// Starts re-checking the entry inherited at `key`, not yet confirmed:
    /// for the walk of its snapshot, as the entry it works on, if
    /// `current`, otherwise for whoever needs it. The entry is touched.
    /// The re-check is not queued.
    pub fn recheck(
        &mut self,
        key: NodeKey,
        current: bool,
        indexes: &Indexes,
        counters: &mut Counters,
    ) {
        let entry = indexes
            .of(key.state)
            .unconfirmed(key.path)
            .expect("a re-check is of an inherited entry");
        counters.count_index_entry_touched();
        if let Some(walk) = self.walk_mut(key) {
            walk.begin(key.path, current);
        }
        self.confirmers.insert(key, Confirmer::new(entry.clone()));
    }

    /// Marks the re-check at `key`, if any, queued to be stepped: `false`
    /// if there is none or it already was.
    pub fn queue(&mut self, key: NodeKey) -> bool {
        self.confirmers.get_mut(&key).is_some_and(Confirmer::queue)
    }

    /// Steps the re-check at `key` if it is queued, reading again what the
    /// entry read, in its state's index; a re-check that confirms the
    /// entry ends. None if there is no such re-check, or it is not queued.
    pub fn step(
        &mut self,
        key: NodeKey,
        indexes: &Indexes,
        paths: &PathTable,
        kinds: &Kinds,
    ) -> Option<Stepped> {
        let confirmer = self.confirmers.get_mut(&key)?;
        if !confirmer.take_queued() {
            return None;
        }
        let stepped = match confirmer.check(key.path, indexes.of(key.state), paths, kinds) {
            Check::Same => {
                let confirmer = self
                    .confirmers
                    .remove(&key)
                    .expect("a re-check stepped is held");
                Stepped::Confirmed(confirmer.into_entry())
            }
            Check::Differs => Stepped::Differs,
            Check::Awaits(path) => Stepped::Awaits(path),
            Check::Declares(child) => Stepped::Declares(child),
        };
        Some(stepped)
    }

    /// Ends the re-check at `key`, if any; whether there was one.
    pub fn end_recheck(&mut self, key: NodeKey) -> bool {
        self.confirmers.remove(&key).is_some()
    }

    /// The snapshots whose walk goes on.
    pub fn snapshots(&self) -> Vec<SnapshotId> {
        self.walks.keys().copied().collect()
    }

    /// The inherited entries `snapshot`'s walk has being re-checked or
    /// answered again.
    pub fn working(&self, snapshot: SnapshotId) -> impl Iterator<Item = NodeKey> + '_ {
        let state = StateId::of(snapshot);
        let walk = self.walks.get(&snapshot);
        walk.into_iter()
            .flat_map(Walk::working)
            .map(move |path| NodeKey { state, path })
    }

    /// Takes the walk of `snapshot` on, while it works on no entry: makes
    /// dirty the back readers of each inherited entry that has left the
    /// index not yet confirmed since, then decides on the next dirty entry,
    /// deferring each it can until it starts a re-check, and ends once none
    /// is left and nothing is being worked on.
    /// Each entry in `stalled`, one it was working on that is no longer in
    /// progress, its new answer not worked out, is deferred first. Once no
    /// live request is on the snapshot it is abandoned instead, and the
    /// entries it did not reach stay unconfirmed: any later answer at one
    /// of them is the routine's.
    pub fn walk_on(
        &mut self,
        snapshot: SnapshotId,
        stalled: &[NodeKey],
        requests: &Requests,
        indexes: &mut Indexes,
        paths: &PathTable,
        counters: &mut Counters,
    ) -> WalkOn {
        if !requests.any_on(snapshot) {
            self.walks.remove(&snapshot);
            return WalkOn::Abandoned;
        }
        let state = StateId::of(snapshot);
        let mut moved = !stalled.is_empty();
        for key in stalled {
            self.dropped(*key, indexes);
        }
        loop {
            let left = indexes.take_left_unconfirmed(state);
            let index = indexes.of(state);
            let walk = self
                .walks
                .get_mut(&snapshot)
                .expect("a confirmation going on");
            walk.left_index(&left, index);
            if walk.current().is_some() {
                return WalkOn::Waiting { moved };
            }
            let Some(path) = walk.next(index) else {
                if walk.is_working() {
                    return WalkOn::Waiting { moved };
                }
                self.end(snapshot, indexes, paths, counters);
                return WalkOn::Ended;
            };
            let key = NodeKey { state, path };
            let demanded = requests.demands(key);
            let (decision, looked) = walk.decide(path, demanded, index, paths);
            counters.count_index_entries_touched(looked);
            moved = true;
            match decision {
                Decision::Recheck => {
                    self.recheck(key, true, indexes, counters);
                    return WalkOn::Rechecking(key);
                }
                Decision::RecheckDeclaredBy(declarer) => {
                    let declarer = NodeKey {
                        state,
                        path: declarer,
                    };
                    return WalkOn::RecheckingDeclared { declarer, key };
                }
                Decision::Defer => walk.defer(path, index),
            }
        }
    }

    /// Ends the walk of `snapshot`: each deferred entry no reader
    /// re-checked is passed over and removed, and every other entry it did
    /// not reach counts as answered, nothing it read having changed.
    fn end(
        &mut self,
        snapshot: SnapshotId,
        indexes: &mut Indexes,
        paths: &PathTable,
        counters: &mut Counters,
    ) {
        let state = StateId::of(snapshot);
        let walk = self
            .walks
            .remove(&snapshot)
            .expect("a confirmation going on");
        for path in walk.passed_over(indexes.of(state)) {
            let removed = indexes.remove_unconfirmed(NodeKey { state, path }, paths);
            counters.count_index_entries_touched(removed);
        }
        indexes.end_confirming(state);
    }

    /// The walk covering `key`, if one goes on.
    fn walk(&self, key: NodeKey) -> Option<&Walk> {
        self.walks.get(&covering(key)?)
    }

    fn walk_mut(&mut self, key: NodeKey) -> Option<&mut Walk> {
        self.walks.get_mut(&covering(key)?)
    }
}

/// The snapshot whose walk would cover `key`: its own, where `key` is of
/// the snapshot's own state; none for a view, which no walk covers.
fn covering(key: NodeKey) -> Option<SnapshotId> {
    key.state.view.is_none().then_some(key.state.snapshot)
}
