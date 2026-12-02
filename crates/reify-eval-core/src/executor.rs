//! The executor: works out the paths a request demands and runs every body
//! that is ready, on the thread that calls it. What one answer sets off is
//! worked through a queue, never by recursion. At rest, with no body ready
//! and no section running, every node in progress awaits another, so a
//! request still waiting waits on a ring; each ring is broken by the rule of
//! `cycle` (contract 7.7), and the work goes on.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::mem;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::task::Poll;

use crate::answer::Answer;
use crate::budget::Budget;
use crate::confirm::{Change, Check, Confirmer, Decision, Walk};
use crate::content::Content;
use crate::core_id::CoreId;
use crate::counters::Counters;
use crate::cycle;
use crate::declaration::Declaration;
use crate::declared_children::{Conflict, RunDeclarers};
use crate::demand::Demand;
use crate::dependence::Dependence;
use crate::event::{Event, RequestError, RequestId};
use crate::failure::{Failure, OutsideFailure, panic_message};
use crate::finish;
use crate::index::{self, Declared, Entry, Indexes, NodeKey, StateId};
use crate::input::{Input, InputKey};
use crate::job::Report;
use crate::kept::{self, Source};
use crate::key::Key;
use crate::kinds::Kinds;
use crate::limit_check;
use crate::limits::Limits;
use crate::lookup::{CheckStep, Lookup};
use crate::mailbox::{Ask, Posted};
use crate::outcome::{Erased, Outcome};
use crate::path_table::{PathId, PathTable};
use crate::produced::Produced;
use crate::ready::ReadyQueue;
use crate::record::{Answers, Reading};
use crate::recorder;
use crate::rederive::{self, Verdict};
use crate::requests::{Request, Requests};
use crate::resolve::{
    self, DeclaredBelow, Target, declared_below, declared_content, root_declaration,
};
use crate::resource::Resources;
use crate::rested_on::{Read, RestedOn};
use crate::serve;
use crate::serve::section::{Delivery, InFlight};
use crate::serve::view_read::{Opener, Opens};
use crate::snapshot::{Edited, Snapshot, SnapshotId, SnapshotTokens};
use crate::store::{Store, Stored, StoredResult};
use crate::substitution::Substitution;
use crate::task::Task;
use crate::waits::Waits;
use crate::wanted::Wanted;

/// What is left after a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Idle,
    SectionsRunning(usize),
}

/// What is left to do after a node's answer, worked in order.
enum Work {
    /// The node at the key has its final answer.
    Answered(NodeKey, Entry),
    /// The entry inherited at the key is confirmed: what it read is as it
    /// was (contract 4.4).
    Confirmed(NodeKey, Entry),
    /// The path at the key can now be worked out: it is a root, or its
    /// parent has its final answer.
    Resolve(NodeKey),
}

impl Work {
    fn key(&self) -> NodeKey {
        match self {
            Work::Answered(key, _) | Work::Confirmed(key, _) | Work::Resolve(key) => *key,
        }
    }
}

pub(crate) struct Executor {
    core: CoreId,
    kinds: Kinds,
    paths: PathTable,
    snapshots: Arc<SnapshotTokens>,
    indexes: Indexes,
    store: Store,
    /// How many records of what a view-opener's trials rested on the store
    /// keeps for the same earlier reads; unset, every one.
    rested_on_alternatives: Option<usize>,
    /// Whether each final answer told is re-derived (`Builder::debug_mode`).
    debug_mode: bool,
    /// The nodes following the store for a result filed for them.
    lookups: BTreeMap<NodeKey, Lookup>,
    /// The inherited entries being re-checked (contract 4.4).
    confirmers: BTreeMap<NodeKey, Confirmer>,
    /// The confirmation of each new snapshot's inherited entries, while it
    /// goes on.
    walks: BTreeMap<SnapshotId, Walk>,
    tasks: BTreeMap<NodeKey, Task>,
    /// The paths waiting to be worked out: each on its parent's answer,
    /// or, at a view's opener's own path under that view or a view inside
    /// it, on the opener's own node (contract 7.7).
    resolving: BTreeSet<NodeKey>,
    /// The nodes under a view whose body opened a view having taken in
    /// nothing that depended on that view's own substitution: each waits on
    /// its path in the state the view was opened in, and answers as it does
    /// there. With each, the level of the deepest substitution it had
    /// depended on.
    deferring: BTreeMap<NodeKey, Dependence>,
    waits: Waits,
    /// The read each body or lookup waiting on its reads has outstanding,
    /// kept until every node it awaits is answered and dropped with it.
    readings: BTreeMap<NodeKey, Reading>,
    ready: ReadyQueue<NodeKey>,
    requests: Requests,
    counters: Counters,
    events: Vec<Event>,
    in_flight: InFlight,
    resources: Resources,
}

impl Executor {
    pub fn new(
        kinds: Kinds,
        store: Store,
        rested_on_alternatives: Option<usize>,
        debug_mode: bool,
    ) -> Self {
        let core = CoreId::fresh();
        Self {
            core,
            kinds,
            paths: PathTable::default(),
            snapshots: Arc::default(),
            indexes: Indexes::default(),
            store,
            rested_on_alternatives,
            debug_mode,
            lookups: BTreeMap::new(),
            confirmers: BTreeMap::new(),
            walks: BTreeMap::new(),
            tasks: BTreeMap::new(),
            resolving: BTreeSet::new(),
            deferring: BTreeMap::new(),
            waits: Waits::default(),
            readings: BTreeMap::new(),
            ready: ReadyQueue::default(),
            requests: Requests::new(core),
            counters: Counters::default(),
            events: Vec::new(),
            in_flight: InFlight::default(),
            resources: Resources::new(),
        }
    }

    pub fn add_resource<R: 'static>(&mut self, make: impl FnOnce() -> R + Send + 'static) {
        self.resources.add(make);
    }

    pub fn snapshot(&mut self, inputs: impl IntoIterator<Item = (InputKey, Input)>) -> Snapshot {
        Snapshot::new(self.core, &self.snapshots, inputs)
    }

    /// Opens a request on `snapshot` for `demand`. At the first request on
    /// a snapshot an edit made, its index inherits what is kept then on the
    /// snapshot it was edited from, where `kept::inherits` allows, and the
    /// inherited entries are confirmed outward from what changed (contract
    /// 4.4); otherwise its index starts empty.
    pub fn evaluate(&mut self, snapshot: &Snapshot, demand: Demand, budget: Budget) -> Request {
        self.core.refuse_foreign(snapshot.id().core, "a snapshot");
        self.prune();
        let state = StateId::of(snapshot.id());
        let inheriting = self.inheriting(snapshot);
        match &inheriting {
            Some(edited) => self.indexes.inherit(snapshot, edited.from),
            None => self.indexes.open(snapshot),
        }
        let request = self.requests.open(snapshot.id(), budget);
        let paths = &mut self.paths;
        let demanded: Vec<_> = demand
            .into_paths()
            .map(|path| NodeKey {
                state,
                path: paths.intern(&path),
            })
            .collect();
        for key in &demanded {
            if self.requests.demand(request.id(), *key) {
                self.indexes.keep_demand(*key, &self.paths);
            }
        }
        if let Some(edited) = inheriting {
            self.start_walk(state, &edited);
        }
        for key in demanded {
            self.demand(request.id(), key);
        }
        request
    }

    /// What `snapshot`, which has no index yet, inherits from: the snapshot
    /// it was edited from, if an edit made it and `kept::inherits` allows.
    fn inheriting(&self, snapshot: &Snapshot) -> Option<Edited> {
        if self.indexes.is_open(StateId::of(snapshot.id())) {
            return None;
        }
        let edited = snapshot.edited()?;
        let from = StateId::of(edited.from);
        let source = Source {
            index: self.indexes.is_open(from).then(|| self.indexes.of(from)),
            live: self.requests.any_on(edited.from),
            unfinished: self.requests.unfinished_on(edited.from),
        };
        let limits = Limits::of(snapshot.inputs());
        kept::inherits(&source, &limits).then(|| edited.clone())
    }

    /// Starts confirming what the index of `state` inherited from the
    /// snapshot `edited` names, the new snapshot's demand being kept: what
    /// the source's live requests kept is taken over, and the kept readers
    /// of each place that changed are dirty.
    fn start_walk(&mut self, state: StateId, edited: &Edited) {
        let source_demand = self.requests.demands_on(edited.from);
        let taken = kept::take_over(&mut self.indexes, state, edited, source_demand, &self.paths);
        self.counters.count_index_entries_touched(taken.removed);
        let walk = Walk::start(
            Arc::clone(&edited.changed),
            &taken.changed,
            &taken.orphans,
            self.indexes.of(state),
        );
        self.walks.insert(state.snapshot, walk);
    }

    /// Ends `request`, letting go of what only its demand kept, then drops
    /// every node in progress that no live request still waits on, directly or through what it reads (contract
    /// 10). A running section such a body started is told through
    /// `cancelled`; what it makes is released when it is delivered.
    pub fn end(&mut self, request: Request) {
        self.core.refuse_foreign(request.id().core, "a request");
        let demanded = self.requests.end(request);
        self.release(demanded);
        self.drop_unwanted_work();
        self.prune();
    }

    /// Takes the keeper an ended request's demand was from each node it
    /// demanded (contract 4.4).
    fn release(&mut self, demanded: BTreeSet<NodeKey>) {
        for key in demanded {
            let removed = self.indexes.release_keeper(key, &self.paths);
            self.counters.count_index_entries_touched(removed);
        }
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        mem::take(&mut self.events)
    }

    /// Takes in what resource threads have reported, without blocking, then
    /// runs every ready body until none is ready. If then no section is
    /// running, breaks the rings of waits and runs what that makes ready,
    /// until no ring is left. A finished section is delivered only by
    /// `wait` or `drain`, so what a turn does to bodies depends on the order
    /// of the host's calls alone.
    pub fn turn(&mut self) -> Turn {
        self.prune();
        while let Some(report) = self.resources.try_receive() {
            self.take_in(report);
        }
        loop {
            while let Some(key) = self.ready.pop() {
                self.advance(key);
            }
            if self.walk_on() {
                continue;
            }
            let running = self.in_flight.running();
            if running > 0 {
                return Turn::SectionsRunning(running);
            }
            if !self.break_rings() {
                break;
            }
        }
        self.refuse_stuck();
        Turn::Idle
    }

    /// Blocks until one running section is delivered, then takes a turn.
    pub fn wait(&mut self) -> Turn {
        self.deliver_one();
        self.turn()
    }

    pub fn run(&mut self) {
        let mut turn = self.turn();
        while turn != Turn::Idle {
            turn = self.wait();
        }
    }

    /// Runs until no section is running, nothing a section produced is
    /// waiting to be delivered, and no release is waiting to run.
    pub fn drain(&mut self) {
        self.turn();
        loop {
            if self.deliver_one() {
                self.turn();
            } else if self.resources.pending_releases() > 0 {
                let report = self.resources.receive();
                self.take_in(report);
            } else {
                return;
            }
        }
    }

    pub fn counters(&self) -> &Counters {
        &self.counters
    }

    /// The store, taken out before the rest of the executor is dropped.
    pub fn into_store(mut self) -> Store {
        mem::take(&mut self.store)
    }

    pub fn selected_store(&self, keep: impl FnMut(&StoredResult) -> bool) -> Store {
        self.store.selected(keep)
    }

    /// Drops the index of each snapshot that is no longer live: the host
    /// holds it in no value and no live request is on it (contract 4.4).
    /// A confirmation of such a snapshot's entries, abandoned, goes with
    /// its index, so that it never outlives the index it confirms.
    ///
    /// # Panics
    ///
    /// If a node in progress is on such a snapshot: work on a snapshot
    /// keeps its index.
    fn prune(&mut self) {
        let (requests, snapshots) = (&self.requests, &self.snapshots);
        snapshots.forget_unheld();
        let dropped = self
            .indexes
            .prune(|snapshot| snapshots.is_held(snapshot) || requests.any_on(snapshot));
        if let Some(key) = self
            .nodes_in_progress()
            .find(|key| dropped.contains(&key.state.snapshot))
        {
            index::lost(key.state);
        }
        self.walks.retain(|snapshot, _| !dropped.contains(snapshot));
    }

    /// Tells the request the answer at `key`, which it demands, at once
    /// where it is already answered in the snapshot; otherwise the request
    /// wants it until it is answered. A path inherited and not yet
    /// confirmed waits for the end of the confirmation, which confirms it
    /// with the rest or leaves it to be worked out (contract 4.4). A
    /// request its budget has ended is told nothing more.
    fn demand(&mut self, request: RequestId, key: NodeKey) {
        if !self.requests.is_live(request) {
            return;
        }
        if let Some(entry) = self.indexes.of(key.state).entry(key.path) {
            let answer = Answer::Final(entry.outcome.clone());
            return self.tell(request, key, answer);
        }
        self.requests.want(request, key);
        if !self.is_unconfirmed(key) {
            self.ensure(key);
        }
    }

    /// Whether the node at `key` is an inherited entry whose confirmation
    /// goes on and has not reached it.
    fn is_unconfirmed(&self, key: NodeKey) -> bool {
        key.state.view.is_none()
            && self.walks.contains_key(&key.state.snapshot)
            && self.indexes.of(key.state).unconfirmed(key.path).is_some()
    }

    /// Whether the node at `key` is the dirty entry its snapshot's
    /// confirmation is working on.
    fn is_walk_current(&self, key: NodeKey) -> bool {
        key.state.view.is_none()
            && self
                .walks
                .get(&key.state.snapshot)
                .is_some_and(|walk| walk.current() == Some(key.path))
    }

    /// The nodes the core works for: each node a live request wants, and
    /// the entry each confirmation is working on, while a live request is
    /// on its snapshot.
    fn needed(&self) -> Vec<NodeKey> {
        let current = self.walks.iter().filter_map(|(snapshot, walk)| {
            let path = walk.current()?;
            let state = StateId::of(*snapshot);
            self.requests
                .any_on(*snapshot)
                .then_some(NodeKey { state, path })
        });
        self.requests.wanted().chain(current).collect()
    }

    /// Every node in progress: a lookup, a body, a path waiting on its
    /// parent's answer, or a node deferring to its path in another state.
    fn nodes_in_progress(&self) -> impl Iterator<Item = &NodeKey> {
        self.lookups
            .keys()
            .chain(self.confirmers.keys())
            .chain(self.tasks.keys())
            .chain(&self.resolving)
            .chain(self.deferring.keys())
    }

    /// Whether `key` is among `nodes_in_progress`, found without walking
    /// them.
    fn in_progress(&self, key: NodeKey) -> bool {
        self.is_reader(key) || self.resolving.contains(&key) || self.deferring.contains_key(&key)
    }

    /// Whether `key` is a lookup, a re-check of an inherited entry or a
    /// body: a node in progress that reads.
    fn is_reader(&self, key: NodeKey) -> bool {
        self.lookups.contains_key(&key)
            || self.confirmers.contains_key(&key)
            || self.tasks.contains_key(&key)
    }

    fn answered(&self, key: NodeKey) -> bool {
        self.indexes.of(key.state).entry(key.path).is_some()
    }

    /// Sees that `key` will be answered: walks up to the nearest ancestor
    /// that is answered or in progress, each path on the way waiting on its
    /// parent, and works out the topmost path that can be worked out now.
    /// An inherited entry not yet confirmed on the way is re-checked for
    /// whoever needs it (contract 4.4), and the walk stops there.
    fn ensure(&mut self, key: NodeKey) {
        if self.answered(key) || self.in_progress(key) {
            return;
        }
        if self.is_unconfirmed(key) {
            return self.recheck(key, false);
        }
        let mut at = key;
        while let Some((parent, _)) = self.paths.parent(at.path) {
            let parent = NodeKey {
                state: key.state,
                path: parent,
            };
            if self.answered(parent) {
                break;
            }
            self.resolving.insert(at);
            self.waits.add(at, parent);
            if self.in_progress(parent) {
                return;
            }
            if self.is_unconfirmed(parent) {
                return self.recheck(parent, false);
            }
            at = parent;
        }
        self.work(Work::Resolve(at));
    }

    /// Works through what `first` sets off, in order. Work on a view that
    /// has closed, as its opener's run ended or dropped it, is dropped.
    fn work(&mut self, first: Work) {
        let mut queue = VecDeque::from([first]);
        while let Some(work) = queue.pop_front() {
            if !self.indexes.is_open(work.key().state) {
                continue;
            }
            match work {
                Work::Answered(key, entry) => {
                    let limits = self.indexes.of(key.state).limits();
                    let entry = limit_check::children(entry, limits, &self.kinds);
                    recorder::answered(key, &entry, &self.indexes, &self.paths, &mut self.tasks);
                    let answer = Answer::Final(entry.outcome.clone());
                    self.counters.count_index_entry_touched();
                    let inherited = self.is_unconfirmed(key).then(|| {
                        let index = self.indexes.of(key.state);
                        index.unconfirmed(key.path).cloned()
                    });
                    let change = Change::between(inherited.flatten().as_ref(), &entry);
                    let waiting = finish::Waiting {
                        resolving: &mut self.resolving,
                        deferring: &mut self.deferring,
                        paths: &self.paths,
                    };
                    let answered = finish::answered(
                        key,
                        entry,
                        &mut self.indexes,
                        &mut self.waits,
                        &mut self.requests,
                        waiting,
                    );
                    self.counters.count_index_entries_touched(answered.touched);
                    self.walk_settled(key, &change);
                    self.pass_on(key, answer, answered, &mut queue);
                }
                Work::Confirmed(key, entry) => {
                    let answer = Answer::Final(entry.outcome.clone());
                    let touched = self.indexes.confirm(key, entry, &self.paths);
                    self.counters.count_index_entries_touched(touched);
                    let waiting = finish::Waiting {
                        resolving: &mut self.resolving,
                        deferring: &mut self.deferring,
                        paths: &self.paths,
                    };
                    let answered =
                        finish::released(key, &mut self.waits, &mut self.requests, waiting);
                    self.walk_settled(key, &Change::NONE);
                    self.pass_on(key, answer, answered, &mut queue);
                }
                Work::Resolve(key) if self.unwanted(key) => {}
                Work::Resolve(key) => queue.extend(self.resolve(key)),
            }
        }
    }

    /// Acts on `answered`, what the final answer `answer`, now counting as
    /// answered at `key`, concerns: tells each request, queues on `queue`
    /// each path now to be worked out and each node that deferred to it,
    /// and resumes each reader it was the last to answer.
    fn pass_on(
        &mut self,
        key: NodeKey,
        answer: Answer<Erased>,
        answered: finish::Answered,
        queue: &mut VecDeque<Work>,
    ) {
        for request in answered.tell {
            self.tell(request, key, answer.clone());
        }
        queue.extend(answered.resolve.into_iter().map(Work::Resolve));
        for follower in answered.follow {
            let entry = self.indexes.of(key.state).entry(key.path);
            let entry = entry.expect("an answer is filed before it is followed");
            queue.push_back(Work::Answered(follower, entry.clone()));
        }
        for reader in answered.resume {
            self.resume_reader(reader);
        }
    }

    /// Whether no live request wants `key`, nothing awaits it and no
    /// confirmation is working on it: a path its parent's answer released
    /// after the reader that awaited it was dropped, or a reader whose last
    /// waiter was a path it has just taken over by declaring it.
    fn unwanted(&self, key: NodeKey) -> bool {
        self.requests.wanting(&key).next().is_none()
            && !self.waits.is_awaited(key)
            && !self.is_walk_current(key)
    }

    /// Works out what the path at `key` is: a root from its snapshot input,
    /// read with the typed read a body uses (decision D11); any other path
    /// as `declared_below` gives it, a child a running body or lookup
    /// declared just as `declare` works it out.
    fn resolve(&mut self, key: NodeKey) -> Option<Work> {
        let index = self.indexes.of(key.state);
        let declared = match self.paths.parent(key.path) {
            None => {
                let root = self
                    .paths
                    .as_root(key.path)
                    .expect("a path with no parent is a root");
                let declaration = root_declaration(root, index);
                Declared {
                    read: declared_content(&declaration),
                    declaration,
                    dependence: Dependence::NONE,
                    run_declarers: RunDeclarers::default(),
                }
            }
            Some((parent, step)) => {
                match declared_below(key.path, parent, step, index, &self.kinds) {
                    Some(DeclaredBelow::ByRun(declared)) => {
                        return self.work_out_declared_by_run(key, declared);
                    }
                    Some(DeclaredBelow::ByParent(declared)) => declared,
                    None => unreachable!(
                        "a path no run declared is worked out once its parent is answered"
                    ),
                }
            }
        };
        recorder::resolved(key, &self.indexes, &self.paths, &mut self.tasks);
        self.work_out(key, declared)
    }

    /// Works out the child at `key` as a running body or lookup declared
    /// it, `declared`, telling the record of the opener of its view where
    /// that run is not known to depend on the view's substitution.
    fn work_out_declared_by_run(&mut self, key: NodeKey, declared: Declared) -> Option<Work> {
        if !declared
            .dependence
            .is_own(self.indexes.of(key.state).level())
        {
            recorder::declared_by_independent_run(key, &self.indexes, &mut self.tasks);
        }
        self.work_out(key, declared.map_declaration(Outcome::Value))
    }

    /// Works out the path at `key`, which resolved to `declared`, or which
    /// a body declared so (contract 7.1). A declaration of a node too deep
    /// for the snapshot's depth setting answers that failure; one at its
    /// view's opener's own path is the opener's, which awaits it; one at a
    /// path its view supposes answers the supposed outcome; any other
    /// declaration starts a lookup; any other outcome is the path's answer.
    /// A path no live request needs once its resolution is charged is not
    /// worked out.
    fn work_out(&mut self, key: NodeKey, declared: Declared<Outcome<Declaration>>) -> Option<Work> {
        if !self.charge_resolution(key) {
            return None;
        }
        self.counters.count_path_resolved();
        let declared = declared.map_declaration(|declaration| match declaration {
            Outcome::Value(_) => {
                let depth = self.paths.depth(key.path);
                let limits = self.indexes.of(key.state).limits();
                limit_check::depth(depth, limits).map_or(declaration, Outcome::Failure)
            }
            other => other,
        });
        let (content, outcome) = match &declared.declaration {
            Outcome::Value(_) if let Some(runs_in) = self.opener_runs_in(key) => {
                self.await_opener(key, runs_in);
                return None;
            }
            Outcome::Value(declaration) => {
                let declaration = Arc::clone(declaration);
                if let Some((supposed, level)) = self.indexes.of(key.state).supposed(key.path) {
                    let entry = Entry::supposed(supposed, level, declaration);
                    return Some(Work::Answered(key, entry));
                }
                self.look_up(key, declared.map_declaration(|_| declaration));
                return None;
            }
            Outcome::Failure(failure) => (
                Content::of_failure(failure),
                Outcome::Failure(failure.clone()),
            ),
            Outcome::Absent => (Content::absent(), Outcome::Absent),
        };
        let entry = Entry {
            reads: index::own_declaration(declared.read),
            run_declarers: declared.run_declarers,
            ..Entry::settled(outcome, content, declared.dependence)
        };
        Some(Work::Answered(key, entry))
    }

    /// The state the run of the opener at `key`'s path is in, where that
    /// path, under `key`'s state, is the opener of its view or of a view
    /// its view was opened inside.
    fn opener_runs_in(&self, key: NodeKey) -> Option<StateId> {
        self.indexes.opener_runs_in(key.state, key.path)
    }

    /// Makes the node at `key`, the own path of the opener of its view or
    /// of a view its view was opened inside, which the view's structure
    /// declares a node, wait on the opener's own node, which is running in
    /// `runs_in`: so a node under the view that needs it waits on the
    /// running opener, a ring (contract 7.7). What is above it under the
    /// view has been worked out there, so where the view gives it no node,
    /// it answers that instead (contract 6, structure follows). It waits,
    /// as a path waiting to be worked out, until the view closes.
    fn await_opener(&mut self, key: NodeKey, runs_in: StateId) {
        let opener = NodeKey {
            state: runs_in,
            path: key.path,
        };
        self.resolving.insert(key);
        self.waits.add(key, opener);
    }

    /// Works out the child at `path`, which the reader at `reader`, its
    /// parent, declared `declaration` and awaits, a child a running body
    /// declared; the declaration depends on each substitution what the
    /// reader read so far did. The reader's own declaration, `declarer`, is
    /// filed first, so that the child's passed bindings can be read through
    /// it while the reader runs, and after it is dropped; then what the
    /// child is declared as, so that `resolve` works it out so if it is
    /// asked for once the reader's run has ended (contract 7.1). A path
    /// already answered, or already a lookup, a body or deferring, is left
    /// as it is; an inherited entry not yet confirmed is re-checked against
    /// it (`recheck_as_declared`); a path waiting on its parent is taken
    /// over, its wait on the parent ended, since the parent's run is what
    /// declares it. Taking it over can leave the reader with nothing
    /// waiting on it: the reader is then dropped with whatever only it
    /// kept (contract 10), before the child is worked out for whoever needs
    /// it.
    fn declare(
        &mut self,
        reader: NodeKey,
        declarer: &Arc<Declaration>,
        path: PathId,
        declaration: Arc<Declaration>,
    ) {
        self.indexes
            .file_declarer(reader.state, reader.path, declarer);
        let key = NodeKey {
            state: reader.state,
            path,
        };
        let declared = Declared {
            read: Content::of_declaration(&declaration),
            declaration,
            dependence: self.dependence_so_far(reader),
            run_declarers: self.run_declarers_of(reader).and(reader.path),
        };
        self.indexes
            .file_declared_by_run(key.state, key.path, &declared);
        self.take_up_declared(reader, key, declared);
    }

    /// Declares the child at `child` again as the inherited entry of its
    /// declarer at `declarer`, not yet confirmed, records it (O2), filing
    /// as `declare` does; what it was declared as.
    fn redeclare(&mut self, declarer: NodeKey, child: PathId) -> Declared {
        let entry = self.indexes.of(declarer.state).unconfirmed(declarer.path);
        let entry = entry.expect("a child is declared again from its declarer's inherited entry");
        let (_, step) = self.paths.parent(child).expect("a child has a parent");
        let declared = resolve::recorded(declarer.path, step, entry);
        let declared = declared.expect("a child declared again is one its declarer records");
        let declaration = entry.declaration.clone();
        let declaration = declaration.expect("a node whose run declared a child has a declaration");
        let state = declarer.state;
        self.indexes
            .file_declarer(state, declarer.path, &declaration);
        self.indexes.file_declared_by_run(state, child, &declared);
        declared
    }

    /// Takes up the child at `key`, which the reader at `reader` has just
    /// declared `declared`, as `declare` says.
    fn take_up_declared(&mut self, reader: NodeKey, key: NodeKey, declared: Declared) {
        let running = self.lookups.contains_key(&key) || self.tasks.contains_key(&key);
        if self.answered(key) || running || self.deferring.contains_key(&key) {
            return;
        }
        if self.is_unconfirmed(key) && !self.resolving.contains(&key) {
            return self.recheck_as_declared(key, reader);
        }
        let rechecking = self.confirmers.remove(&key).is_some();
        let took_over = self.resolving.remove(&key) || rechecking;
        if took_over {
            self.waits.forget(key);
        }
        if took_over && self.unwanted(reader) {
            self.drop_unwanted_work();
        }
        if let Some(work) = self.work_out_declared_by_run(key, declared) {
            self.work(work);
        }
    }

    /// The level of the deepest substitution the answer of the node in
    /// progress at `key` depends on by what it has read so far: a lookup's
    /// or a body's, or what a deferring node had reached; a path waiting on
    /// its parent has read nothing.
    fn dependence_so_far(&self, key: NodeKey) -> Dependence {
        match (self.lookups.get(&key), self.tasks.get(&key)) {
            (Some(lookup), _) => lookup.dependence(),
            (None, Some(task)) => task.dependence(),
            (None, None) => self
                .deferring
                .get(&key)
                .copied()
                .unwrap_or(Dependence::NONE),
        }
    }

    /// Re-checks the inherited entry at `key`, not yet confirmed, against
    /// the declaration its declarer at `declarer` has just filed, rather
    /// than looking it up afresh: a re-check of it that waits on the
    /// declarer stops waiting and is queued again, which can leave the
    /// declarer with nothing waiting on it (contract 10); otherwise one
    /// starts.
    fn recheck_as_declared(&mut self, key: NodeKey, declarer: NodeKey) {
        if !self.confirmers.contains_key(&key) {
            return self.recheck(key, false);
        }
        if self.waits.awaits(key).any(|awaited| awaited == declarer) {
            self.waits.forget(key);
            self.queue(key);
            if self.unwanted(declarer) {
                self.drop_unwanted_work();
            }
        }
    }

    /// The ancestors whose runs declared the way down to the path of the
    /// lookup or body at `key`; none for any other node.
    fn run_declarers_of(&self, key: NodeKey) -> RunDeclarers {
        match (self.lookups.get(&key), self.tasks.get(&key)) {
            (Some(lookup), _) => lookup.run_declarers().clone(),
            (None, Some(task)) => task.run_declarers().clone(),
            (None, None) => RunDeclarers::default(),
        }
    }

    /// Charges the resolution of `key` to every live request that needs it:
    /// each that wants a node waiting on `key`, directly or through other
    /// waits. Each whose budget allows no more is ended instead, by the
    /// route `end` takes; whether `key` is still needed. Nothing is charged
    /// while no live request on the snapshot has a bounded budget. Finding
    /// the requests walks every node waiting on `key`, so under a bounded
    /// budget a chain of n waiting bodies costs on the order of n² steps.
    fn charge_resolution(&mut self, key: NodeKey) -> bool {
        if !self.requests.any_bounded_on(key.state.snapshot) {
            return true;
        }
        let needing: BTreeSet<RequestId> = self
            .waits
            .reach_waiters(key)
            .iter()
            .flat_map(|node| self.requests.wanting(node))
            .collect();
        let exhausted = self.requests.charge(&needing);
        if exhausted.is_empty() {
            return true;
        }
        for (request, snapshot, budget) in exhausted {
            self.events.push(Event::Ended {
                request,
                snapshot,
                error: RequestError::PathsBudgetExhausted { budget },
            });
            let demanded = self.requests.end_id(request);
            self.release(demanded);
        }
        self.drop_unwanted_work();
        !self.unwanted(key)
    }

    /// Removes the lookup or body at `key`, with the read it waits on, if
    /// any, returning the body. The view a lookup checks a record in, and
    /// the views the body's run opened and still holds, close.
    fn remove_reader(&mut self, key: NodeKey) -> Option<Task> {
        self.readings.remove(&key);
        self.confirmers.remove(&key);
        if let Some(view) = self
            .lookups
            .remove(&key)
            .and_then(|lookup| lookup.check_view())
        {
            self.close(view);
        }
        let task = self.tasks.remove(&key)?;
        for view in task.views() {
            self.close(view);
        }
        Some(task)
    }

    /// Closes `view`, whose opener's run has ended or dropped its handle:
    /// every node in progress on it is withdrawn, each body abandoned, and
    /// its index dropped.
    fn close(&mut self, view: StateId) {
        for key in self.nodes_on(view) {
            if let Some(task) = self.withdraw(key) {
                task.abandon();
            }
        }
        self.indexes.close(view);
    }

    /// Every node in progress on `view`. Keys order by state first, so
    /// each collection's keys of the view are found by ranging out both
    /// ways from the view's key at its opener's path, at the cost of what
    /// the view holds.
    fn nodes_on(&self, view: StateId) -> Vec<NodeKey> {
        let opener = self.indexes.of(view).opener();
        let pivot = NodeKey {
            state: view,
            path: opener.expect("a view's index names its opener"),
        };
        let resolving = around(
            self.resolving.range(pivot..),
            self.resolving.range(..pivot).rev(),
            view,
        );
        keys_around(&self.lookups, pivot)
            .chain(keys_around(&self.tasks, pivot))
            .chain(resolving)
            .chain(keys_around(&self.deferring, pivot))
            .collect()
    }

    /// Takes the node at `key` out of the nodes in progress: the lookup or
    /// body there with the read it waits on, the path waiting on its
    /// parent, or the node deferring; and ends every wait of its own. What
    /// it read under a view is noted in its opener's record as a drop
    /// (contract 6). Returns the body, for the caller to discard or
    /// abandon.
    fn withdraw(&mut self, key: NodeKey) -> Option<Task> {
        let dependence = self.dependence_so_far(key);
        recorder::dropped(key, dependence, &self.indexes, &self.paths, &mut self.tasks);
        self.resolving.remove(&key);
        self.deferring.remove(&key);
        self.waits.forget(key);
        let task = self.remove_reader(key);
        self.walk_dropped(key);
        task
    }

    /// Queues a lookup for the node at `key`, `declared` so, which starts
    /// at its recipe's key; a kind the core was not built with fails
    /// outside the inputs.
    fn look_up(&mut self, key: NodeKey, declared: Declared) {
        let kind_id = declared.declaration.kind();
        let Some(kind) = self.kinds.get(kind_id) else {
            let unknown = OutsideFailure::UnknownKind { kind: kind_id.0 };
            return self.end_outside(key, unknown);
        };
        let start = Key::of_recipe(kind.recipe());
        let lookup = Lookup::new(declared, start);
        self.lookups.insert(key, lookup);
        self.queue(key);
    }

    /// Drops the lookup at `key`, with the read it waits on, its waits and
    /// the view it checks a record in, and starts the body of its node from
    /// the beginning; whatever waits on the node waits on that body.
    fn miss(&mut self, key: NodeKey) {
        self.readings.remove(&key);
        self.waits.forget(key);
        let lookup = self
            .lookups
            .remove(&key)
            .expect("a lookup that misses is in progress");
        if let Some(view) = lookup.check_view() {
            self.close(view);
        }
        self.start(key, lookup.miss());
    }

    /// Starts the body of the node at `key`, `declared` so, whose lookup
    /// found nothing.
    fn start(&mut self, key: NodeKey, declared: Declared) {
        let kind_id = declared.declaration.kind();
        let kind = self
            .kinds
            .get(kind_id)
            .expect("a lookup is made only for a kind the core was built with");
        self.counters.count_body_run(kind_id);
        self.tasks.insert(key, Task::start(kind, declared));
        self.queue(key);
    }

    /// Starts re-checking the entry inherited at `key`, not yet confirmed:
    /// for the confirmation of its snapshot, as the entry it works on, if
    /// `current`, otherwise for whoever needs it. The entry is touched.
    fn recheck(&mut self, key: NodeKey, current: bool) {
        let index = self.indexes.of(key.state);
        let entry = index
            .unconfirmed(key.path)
            .expect("a re-check is of an inherited entry");
        self.counters.count_index_entry_touched();
        if let Some(walk) = self.walks.get_mut(&key.state.snapshot) {
            walk.begin(key.path, current);
        }
        self.confirmers.insert(key, Confirmer::new(entry.clone()));
        self.queue(key);
    }

    /// Steps the re-check at `key` if it is queued: a read that awaits a
    /// node waits on it, as a lookup's does; every read as it was confirms
    /// the entry; a read that differs answers the node again.
    fn step_confirmer(&mut self, key: NodeKey) {
        let Some(confirmer) = self.confirmers.get_mut(&key) else {
            return;
        };
        if !confirmer.take_queued() {
            return;
        }
        let index = self.indexes.of(key.state);
        match confirmer.check(key.path, index, &self.paths, &self.kinds) {
            Check::Same => {
                let confirmer = self
                    .confirmers
                    .remove(&key)
                    .expect("a re-check stepped is held");
                self.work(Work::Confirmed(key, confirmer.into_entry()));
            }
            Check::Differs => self.answer_again(key),
            Check::Declares(child) => {
                let declared = self.redeclare(key, child);
                let child = NodeKey {
                    state: key.state,
                    path: child,
                };
                self.take_up_declared(key, child, declared);
                self.queue(key);
            }
            Check::Awaits(path) => {
                let node = NodeKey {
                    state: key.state,
                    path,
                };
                self.waits.add(key, node);
                self.ensure(node);
            }
        }
    }

    /// Ends the re-check at `key`, and answers its node again by the
    /// routine (contract 4.2): once its parent is answered, if it is not
    /// and no run or lookup in this state declared the path, whose run
    /// may be the one waiting on it. A re-check on a ring of waits ends so
    /// too, as a lookup there misses.
    fn answer_again(&mut self, key: NodeKey) {
        self.confirmers.remove(&key);
        self.waits.forget(key);
        let parent = self.paths.parent(key.path).map(|(parent, _)| NodeKey {
            state: key.state,
            path: parent,
        });
        let index = self.indexes.of(key.state);
        let declared_by_run = index.declared_by_run(key.path).is_some();
        match parent {
            Some(parent) if !self.answered(parent) && !declared_by_run => {
                self.resolving.insert(key);
                self.waits.add(key, parent);
                self.ensure(parent);
            }
            _ => self.work(Work::Resolve(key)),
        }
    }

    /// Notes in its snapshot's confirmation, if one goes on, that the
    /// entry at `key` counts as answered, as `change` says it differs from
    /// the one inherited there.
    fn walk_settled(&mut self, key: NodeKey, change: &Change) {
        if key.state.view.is_some() || !self.walks.contains_key(&key.state.snapshot) {
            return;
        }
        let paths = &mut self.paths;
        let children: Vec<_> = change
            .children()
            .iter()
            .map(|step| paths.child(key.path, step))
            .collect();
        if let Some(walk) = self.walks.get_mut(&key.state.snapshot) {
            walk.settled(key.path, change, &children, self.indexes.of(key.state));
        }
    }

    /// Defers the inherited entry at `key`, whose re-check or new answer
    /// was dropped: its readers re-check it on their own behalf, if they
    /// still read it, and it is passed over otherwise.
    fn walk_dropped(&mut self, key: NodeKey) {
        if key.state.view.is_some() {
            return;
        }
        let Some(walk) = self.walks.get_mut(&key.state.snapshot) else {
            return;
        };
        if walk.is_working_on(key.path) {
            walk.defer(key.path, self.indexes.of(key.state));
        }
    }

    /// Takes each confirmation on as far as it goes now; whether any moved.
    fn walk_on(&mut self) -> bool {
        let snapshots: Vec<_> = self.walks.keys().copied().collect();
        let mut moved = false;
        for snapshot in snapshots {
            moved |= self.walk_on_snapshot(snapshot);
        }
        moved
    }

    /// Takes the confirmation of `snapshot`'s inherited entries on, while
    /// it works on no entry: decides on the next dirty entry, deferring
    /// each it can until it starts a re-check, and ends once none is left
    /// and nothing is being worked on. An entry it was working on that is
    /// no longer in progress, its new answer not worked out, is deferred.
    /// Once no live request is on the snapshot it is abandoned, and the
    /// entries it did not reach stay unconfirmed: any later answer at one
    /// of them is the routine's. Whether it moved.
    fn walk_on_snapshot(&mut self, snapshot: SnapshotId) -> bool {
        if !self.requests.any_on(snapshot) {
            self.walks.remove(&snapshot);
            return false;
        }
        let state = StateId::of(snapshot);
        let walk = &self.walks[&snapshot];
        let stalled: Vec<_> = walk
            .working()
            .filter(|path| !self.in_progress(NodeKey { state, path: *path }))
            .collect();
        let mut moved = !stalled.is_empty();
        for path in stalled {
            self.walk_dropped(NodeKey { state, path });
        }
        loop {
            let walk = self
                .walks
                .get_mut(&snapshot)
                .expect("a confirmation going on");
            if walk.current().is_some() {
                return moved;
            }
            let index = self.indexes.of(state);
            let Some(path) = walk.next(index) else {
                if walk.is_working() {
                    return moved;
                }
                self.end_walk(snapshot);
                return true;
            };
            let key = NodeKey { state, path };
            let demanded = self.requests.demands(key);
            let (decision, looked) = walk.decide(path, demanded, index, &self.paths);
            self.counters.count_index_entries_touched(looked);
            moved = true;
            match decision {
                Decision::Recheck => {
                    self.recheck(key, true);
                    return true;
                }
                Decision::RecheckDeclaredBy(declarer) => {
                    let declarer = NodeKey {
                        state,
                        path: declarer,
                    };
                    self.redeclare(declarer, path);
                    self.recheck(key, true);
                    return true;
                }
                Decision::Defer => walk.defer(path, index),
            }
        }
    }

    /// Ends the confirmation of `snapshot`'s inherited entries: each
    /// deferred entry no reader re-checked is passed over and removed, and
    /// every other entry it did not reach counts as answered, nothing it
    /// read having changed. Each node a live request on the snapshot wants
    /// is then told, where it is answered, or worked out.
    fn end_walk(&mut self, snapshot: SnapshotId) {
        let state = StateId::of(snapshot);
        let walk = self
            .walks
            .remove(&snapshot)
            .expect("a confirmation going on");
        for path in walk.passed_over(self.indexes.of(state)) {
            let removed = self
                .indexes
                .remove_unconfirmed(NodeKey { state, path }, &self.paths);
            self.counters.count_index_entries_touched(removed);
        }
        self.indexes.end_confirming(state);
        let wanted: Vec<_> = self
            .requests
            .wanted()
            .filter(|key| key.state == state)
            .collect();
        for key in wanted {
            let Some(entry) = self.indexes.of(state).entry(key.path) else {
                self.ensure(key);
                continue;
            };
            let answer = Answer::Final(entry.outcome.clone());
            for request in self.requests.settle(&key) {
                self.tell(request, key, answer.clone());
            }
        }
    }

    /// Queues the lookup or body at `key` to be stepped, once however often
    /// it is queued before its step.
    fn queue(&mut self, key: NodeKey) {
        let owed = match (self.lookups.get_mut(&key), self.tasks.get_mut(&key)) {
            (Some(lookup), _) => lookup.queue(),
            (None, Some(task)) => task.owe_poll(),
            (None, None) => self.confirmers.get_mut(&key).is_some_and(Confirmer::queue),
        };
        if owed {
            self.ready.push(key);
        }
    }

    /// Drops every node in progress that no live request still waits on,
    /// directly or through the wait relation (contract 10), in key order:
    /// once a request ends, a paths budget runs out, rings are broken, a
    /// failure outside the inputs releases a wait, or a reader loses its
    /// last waiter by declaring the child that waiter waited through. A
    /// dropped body is abandoned, so a running section it started is told
    /// through `cancelled`. Each run walks every node a live request waits
    /// on, directly or through other waits, and every node in progress; the
    /// last of those occasions comes once per reader dropped, so a demand
    /// reached through d nested calls, each dropped as it declares the
    /// next, costs on the order of d times the nodes in progress.
    fn drop_unwanted_work(&mut self) {
        let kept = self.waits.reach(self.needed());
        let unwanted: BTreeSet<_> = self
            .nodes_in_progress()
            .filter(|key| !kept.contains(key))
            .copied()
            .collect();
        for key in unwanted {
            if let Some(task) = self.withdraw(key) {
                task.abandon();
            }
        }
    }

    /// At rest, breaks every ring of waits a live request needs (contract
    /// 7.7): each lookup on a ring that holds one misses and its body
    /// starts; each node of a ring that holds none answers "cycle". Then
    /// drops the work no live request still waits on; whether it broke any.
    /// Every node that answers leaves the nodes in progress before any
    /// answers, so no answer on a ring resumes a node on it or works out a
    /// path on it. Withdrawing a view's opener closes the view, whose nodes
    /// then answer nothing. A ring's nodes depended on each substitution any
    /// node on the ring had read an answer that depended on, as deep as
    /// their own state sees; in a snapshot on none.
    fn break_rings(&mut self) -> bool {
        let (lookups, confirmers) = (&self.lookups, &self.confirmers);
        let broken = cycle::broken(&self.waits, self.needed(), |key| {
            lookups.contains_key(key) || confirmers.contains_key(key)
        });
        if broken.is_empty() {
            return false;
        }
        for key in broken.missed {
            if self.lookups.contains_key(&key) {
                self.miss(key);
            } else if self.confirmers.contains_key(&key) {
                self.answer_again(key);
            }
        }
        let mut cycles = Vec::new();
        for ring in broken.answered {
            let reached = ring.iter().map(|key| self.dependence_so_far(*key)).max();
            let reached = reached.unwrap_or(Dependence::NONE);
            for key in ring {
                let level = self.indexes.of(key.state).level();
                cycles.push((key, cycle::entry(reached.min(level))));
            }
        }
        for (key, _) in &cycles {
            if let Some(task) = self.withdraw(*key) {
                task.discard();
            }
        }
        for (key, entry) in cycles {
            self.work(Work::Answered(key, entry));
        }
        self.drop_unwanted_work();
        true
    }

    /// # Panics
    ///
    /// If a live request still wants a node at rest with every ring broken:
    /// every node in progress then awaits another, so the nodes a request
    /// waits on would hold a ring.
    fn refuse_stuck(&self) {
        let stuck: Vec<_> = self
            .requests
            .wanting_any()
            .into_iter()
            .map(|(request, _, wanted)| {
                let paths: Vec<_> = wanted.iter().map(|key| self.paths.path(key.path)).collect();
                (request, paths)
            })
            .collect();
        assert!(
            stuck.is_empty(),
            "at rest with no ring of waits left, live requests still want {stuck:?}"
        );
    }

    /// Steps the lookup at `key` if it is queued, or polls the body there
    /// if it is owed a poll and serves what it asks. A body that opened a
    /// view reads only through its views from then on (O9): a read of a
    /// ref or a child ends its run with that failure, while a section,
    /// which reads nothing, is served.
    fn advance(&mut self, key: NodeKey) {
        if self.lookups.contains_key(&key) {
            return self.step_lookup(key);
        }
        if self.confirmers.contains_key(&key) {
            return self.step_confirmer(key);
        }
        let Some(task) = self.tasks.get_mut(&key) else {
            return;
        };
        if !task.take_poll() {
            return;
        }
        let posted = match catch_unwind(AssertUnwindSafe(|| task.poll())) {
            Ok(Poll::Ready(Produced::Outcome(outcome))) => return self.finish(key, outcome),
            Ok(Poll::Ready(Produced::Outside(failure))) => return self.end_outside(key, failure),
            Ok(Poll::Pending) => task.take_posted(),
            Err(payload) => {
                let message = panic_message(&*payload);
                return self.end_outside(key, OutsideFailure::BodyPanicked { message });
            }
        };
        for view in task.take_dropped_views() {
            self.close(view);
        }
        let task = self
            .tasks
            .get_mut(&key)
            .expect("closing a body's views leaves the body");
        match posted {
            Posted::Ask(Ask::Read(_)) if task.has_opened_view() => {
                task.recording().refuse();
                self.finish(key, Outcome::Failure(Failure::ReadOutsideView));
            }
            Posted::Ask(Ask::Read(wanted)) => {
                let index = self.indexes.of(key.state);
                let declaration = task.declaration();
                let children = task.children();
                let served = serve::read::serve(
                    key.path,
                    key.state,
                    declaration,
                    wanted.into(),
                    children,
                    &mut self.paths,
                    index,
                );
                let reading = match served {
                    Ok(reading) => reading,
                    Err(Conflict { step }) => {
                        let conflict = Failure::ConflictingChild { step };
                        return self.finish(key, Outcome::Failure(conflict));
                    }
                };
                let awaited = reading.awaited();
                if awaited.is_empty() {
                    let answers = reading.reply(index);
                    return self.reply_to_body(key, answers);
                }
                let declaration = Arc::clone(declaration);
                self.await_reading(key, reading, awaited, &declaration);
            }
            Posted::Ask(Ask::ViewRead {
                ordinal,
                substitution,
                wanted,
            }) => self.read_through_view(key, ordinal, &substitution, wanted),
            Posted::Ask(Ask::Exclusive(ask)) => {
                let cancel = task.cancel_flag();
                match self.in_flight.start(&key, ask, cancel, &mut self.resources) {
                    Ok(serial) => {
                        task.begin_section(serial);
                        self.counters.count_section();
                    }
                    Err(failure) => self.end_outside(key, failure),
                }
            }
            Posted::TwoRequestsAtOnce => {
                self.finish(key, Outcome::Failure(Failure::TwoRequestsAtOnce))
            }
            Posted::Nothing => self.end_outside(key, OutsideFailure::WaitedOutsideCore),
        }
    }

    /// Serves the read of `wanted` that the body at `key` made through its
    /// run's view `ordinal`, which supposes `substitution`, opening the view
    /// on its first read.
    fn read_through_view(
        &mut self,
        key: NodeKey,
        ordinal: u32,
        substitution: &Substitution,
        wanted: Arc<[Wanted]>,
    ) {
        let task = self.tasks.get(&key).expect("a body that asked is held");
        let opened = task.view(ordinal);
        let Some(view) = opened.or_else(|| self.open_view(key, ordinal, substitution)) else {
            return;
        };
        let task = &self.tasks[&key];
        let opener = Opener {
            path: key.path,
            declaration: task.declaration(),
            index: self.indexes.of(key.state),
        };
        let (paths, view_index) = (&mut self.paths, self.indexes.of(view));
        let reading =
            serve::view_read::serve(&opener, substitution, wanted, paths, view, view_index);
        let awaited = reading.awaited();
        if awaited.is_empty() {
            let answers = reading.reply(self.indexes.of(view));
            return self.reply_to_body(key, answers);
        }
        let declaration = Arc::clone(task.declaration());
        self.await_reading(key, reading, awaited, &declaration);
    }

    /// Opens the view `ordinal` of the run of the body at `key`, which
    /// supposes `substitution`, on the run's first read through it, and
    /// returns its state; none where the body ends or defers instead.
    /// Opening it notes in the body's record what the view supposes and the
    /// declaration of each declarer its refs walked through, before anything
    /// is read through it, so those members come first. A body under a view
    /// opens its view inside that view, or defers, by the rule of
    /// `serve::view_read::opens`; a substitution that names no place of its
    /// own is the body's answer. A view opened inside a view leaves the
    /// records of the enclosing openers unfileable.
    fn open_view(
        &mut self,
        key: NodeKey,
        ordinal: u32,
        substitution: &Substitution,
    ) -> Option<StateId> {
        let task = self.tasks.get_mut(&key).expect("a body that asked is held");
        let index = self.indexes.of(key.state);
        if let Opens::Defers(parent) = serve::view_read::opens(index, task.dependence()) {
            self.defer(key, parent);
            return None;
        }
        let opener = Opener {
            path: key.path,
            declaration: task.declaration(),
            index,
        };
        let opened = match serve::view_read::open(&opener, substitution, &mut self.paths) {
            Ok(opened) => opened,
            Err(failure) => {
                task.recording().refuse();
                self.finish(key, Outcome::Failure(failure));
                return None;
            }
        };
        let view = self.indexes.open_view(key.state, key.path, opened.supposed);
        task.opened(ordinal, view);
        task.recording().supposes(substitution);
        let index = self.indexes.of(key.state);
        recorder::walked(task.recording(), &opened.through, index);
        recorder::opened_inside(key.state, &self.indexes, &mut self.tasks);
        Some(view)
    }

    /// Discards the body at `key`, which opened a view under its state's
    /// view having taken in nothing that depended on that view's own
    /// substitution, and makes its node answer as its path does in
    /// `parent`, the state its state's view was opened in: at once where
    /// that is answered, otherwise once it is, waiting on it meanwhile.
    /// What the run declared stays declared.
    fn defer(&mut self, key: NodeKey, parent: StateId) {
        let task = self.remove_reader(key).expect("a body that defers is held");
        let reached = task.dependence();
        task.discard();
        if let Some(entry) = self.indexes.of(parent).entry(key.path) {
            let entry = entry.clone();
            return self.work(Work::Answered(key, entry));
        }
        let there = NodeKey {
            state: parent,
            path: key.path,
        };
        self.deferring.insert(key, reached);
        self.waits.add(key, there);
        self.ensure(there);
    }

    /// Follows the store for the lookup at `key` if it is queued: first
    /// past the request it awaited, if any, then from key to key while
    /// each request stored can be answered at once. A result found is the
    /// node's answer, with the node's own declaration, and no body runs; a
    /// request that awaits a node makes the lookup wait as a body would;
    /// a request that declares a child declares it at the lookup's own path
    /// and awaits it; a key where nothing is filed starts the body from its
    /// beginning, and so would a request in conflict with the children the
    /// lookup declared. Only keys that collide could file one: a key hashes
    /// every child item of the requests on the way to it, so those requests
    /// are one run's, and that run met no conflict among them. At records
    /// of what a view-opener's trials rested on it checks them
    /// (`step_check`), and a lookup in a view misses there (contract 6): its
    /// body then decides whether it follows the view. A lookup checking a
    /// record resumes with the member it awaited, answered in the view that
    /// checks it.
    fn step_lookup(&mut self, key: NodeKey) {
        let Some(lookup) = self.lookups.get_mut(&key) else {
            return;
        };
        if !lookup.take_queued() {
            return;
        }
        if let Some(reading) = self.readings.remove(&key) {
            let state = reading.state();
            let answers = reading.reply(self.indexes.of(state));
            if lookup.is_checking() {
                return self.step_check(key, Some(answers));
            }
            self.advance_lookup(key, answers);
        }
        self.follow(key);
    }

    /// Notes what the lookup at `key` read, as `answers` give it, in the
    /// record of the opener of its view, if any, then moves it past the
    /// request it read.
    fn advance_lookup(&mut self, key: NodeKey, answers: Answers) {
        recorder::reads(key, &answers, &self.indexes, &self.paths, &mut self.tasks);
        self.lookups
            .get_mut(&key)
            .expect("a lookup advanced is held")
            .advance(answers, self.indexes.of(key.state));
    }

    /// Follows the store for the lookup at `key` from where it stands.
    fn follow(&mut self, key: NodeKey) {
        loop {
            let index = self.indexes.of(key.state);
            let lookup = self
                .lookups
                .get_mut(&key)
                .expect("a lookup followed is held");
            self.counters.count_store_lookup();
            let wanted = match self.store.probe(lookup.key()) {
                Some(Stored::Next(wanted)) => Arc::clone(wanted),
                Some(Stored::RestedOn(_)) if key.state.view.is_some() => return self.miss(key),
                Some(Stored::RestedOn(records)) => {
                    lookup.check(records.clone());
                    return self.step_check(key, None);
                }
                Some(Stored::Result(result)) => {
                    let (outcome, content) = (result.outcome.clone(), result.content);
                    return self.found(key, outcome, content);
                }
                None => return self.miss(key),
            };
            let served = serve::read::serve(
                key.path,
                key.state,
                lookup.declaration(),
                wanted,
                lookup.children(),
                &mut self.paths,
                index,
            );
            let Ok(reading) = served else {
                return self.miss(key);
            };
            let awaited = reading.awaited();
            if !awaited.is_empty() {
                let declaration = Arc::clone(lookup.declaration());
                return self.await_reading(key, reading, awaited, &declaration);
            }
            let answers = reading.reply(index);
            self.advance_lookup(key, answers);
        }
    }

    /// Answers the node of the lookup at `key` with the result it found,
    /// `outcome` of `content`, with the node's own declaration; no body
    /// runs. The view it checked a record in closes.
    fn found(&mut self, key: NodeKey, outcome: Outcome<Erased>, content: Content) {
        let lookup = self
            .lookups
            .remove(&key)
            .expect("a lookup that finds is held");
        if let Some(view) = lookup.check_view() {
            self.close(view);
        }
        let entry = lookup.found(outcome, content);
        self.work(Work::Answered(key, entry));
    }

    /// Goes on with the lookup at `key`'s check of the records of what a
    /// view-opener's trials rested on, `answered` being the answer to the
    /// member it awaited, if any. A record applies if it frames the
    /// lookup's node, a view at the node's path supposing what the trials
    /// supposed opens, and each member, answered there in turn, did not
    /// depend on the substitution and has the content recorded, a
    /// declaration member being compared at once with the declaration the
    /// lookup's own snapshot holds for its node; the check stops at the
    /// first that differs. The result after a record that applies is the
    /// node's answer; nothing filed there, or no record that applies, is a
    /// miss.
    fn step_check(&mut self, key: NodeKey, mut answered: Option<Answers>) {
        loop {
            let lookup = self
                .lookups
                .get_mut(&key)
                .expect("a lookup checked is held");
            let step = lookup.check_step().expect("a lookup checked is checking");
            if let Some(answers) = answered.take() {
                let CheckStep::Member(record, member, _) = &step else {
                    unreachable!("a check awaits only a member");
                };
                let recorded = record.members()[*member].1;
                let held = answers
                    .items()
                    .all(|item| !item.depended && item.content == recorded);
                if held {
                    lookup.member_held();
                } else {
                    self.next_record(key);
                }
                continue;
            }
            match step {
                CheckStep::Exhausted => return self.miss(key),
                CheckStep::Held(after) => {
                    self.counters.count_store_lookup();
                    let Some(Stored::Result(result)) = self.store.probe(after) else {
                        return self.miss(key);
                    };
                    let (outcome, content) = (result.outcome.clone(), result.content);
                    return self.found(key, outcome, content);
                }
                CheckStep::Open(record) => {
                    if !self.open_check(key, &record) {
                        self.next_record(key);
                    }
                }
                CheckStep::Member(record, member, view) => {
                    let (recorded, content) = &record.members()[member];
                    let read = recorded.read_from(key.path, &mut self.paths);
                    let place = match read {
                        Some(Read::Input(input)) => Target::Input(input),
                        Some(Read::Node(path)) => Target::Node(path),
                        Some(Read::Declaration(path)) => {
                            let declaration = if path == key.path {
                                Some(&**lookup.declaration())
                            } else {
                                self.indexes.of(key.state).declaration(path)
                            };
                            if declaration.map(Content::of_declaration) == Some(*content) {
                                lookup.member_held();
                            } else {
                                self.next_record(key);
                            }
                            continue;
                        }
                        None => {
                            self.next_record(key);
                            continue;
                        }
                    };
                    let mut reading = Reading::check(view);
                    serve::read::settle(place, Vec::new(), &mut reading, self.indexes.of(view));
                    let awaited = reading.awaited();
                    if awaited.is_empty() {
                        answered = Some(reading.reply(self.indexes.of(view)));
                        continue;
                    }
                    let declaration = Arc::clone(lookup.declaration());
                    return self.await_reading(key, reading, awaited, &declaration);
                }
            }
        }
    }

    /// Opens the view in which the lookup at `key` checks `record`, if the
    /// record frames its node: at the node's path, supposing what the
    /// record's trials supposed at the places its refs name from there, as
    /// the lookup's own snapshot resolves them. The record's first members
    /// are the declarations those refs walked through, so a substitution
    /// resolved to other places misses before anything is evaluated in the
    /// view. Whether it opened.
    fn open_check(&mut self, key: NodeKey, record: &RestedOn) -> bool {
        let lookup = &self.lookups[&key];
        let index = self.indexes.of(key.state);
        let declaration = lookup.declaration();
        let depth = self.paths.depth(key.path);
        if !record.frames(declaration.content(), index.limits(), depth) {
            return false;
        }
        let opener = Opener {
            path: key.path,
            declaration,
            index,
        };
        let opened = serve::view_read::open(&opener, record.substitution(), &mut self.paths);
        let Ok(opened) = opened else {
            return false;
        };
        let view = self.indexes.open_view(key.state, key.path, opened.supposed);
        self.lookups
            .get_mut(&key)
            .expect("a lookup checked is held")
            .opened_check(view);
        true
    }

    /// Moves the lookup at `key` on to its next record, closing the view
    /// that checked the one that did not apply.
    fn next_record(&mut self, key: NodeKey) {
        let lookup = self
            .lookups
            .get_mut(&key)
            .expect("a lookup checked is held");
        if let Some(view) = lookup.next_record() {
            self.close(view);
        }
    }

    /// Keeps the reading of the reader at `key`, declared `declaration`,
    /// until each node in `awaited`, of the reading's state, is answered,
    /// and makes the reader wait on them, declaring the children the
    /// reading lists.
    fn await_reading(
        &mut self,
        key: NodeKey,
        mut reading: Reading,
        awaited: BTreeSet<PathId>,
        declaration: &Arc<Declaration>,
    ) {
        let to_declare = reading.take_to_declare();
        let state = reading.state();
        self.readings.insert(key, reading);
        let nodes = awaited.into_iter().map(|path| NodeKey { state, path });
        self.await_nodes(key, nodes.collect(), to_declare, declaration);
    }

    /// Makes the reader at `key`, declared `declaration`, wait on each of
    /// `nodes` before any of them is worked out, so that none can answer
    /// the reading early; then declares each child in `to_declare`, and
    /// sees that each other node will be answered. Stops once the reader is
    /// dropped: a node that fails outside the inputs as it is worked out
    /// drops it at once.
    fn await_nodes(
        &mut self,
        key: NodeKey,
        nodes: Vec<NodeKey>,
        to_declare: Vec<(PathId, Arc<Declaration>)>,
        declaration: &Arc<Declaration>,
    ) {
        for node in &nodes {
            self.waits.add(key, *node);
        }
        for (path, child) in to_declare {
            if !self.is_reader(key) {
                return;
            }
            self.declare(key, declaration, path, child);
        }
        for node in nodes {
            if !self.is_reader(key) {
                return;
            }
            self.ensure(node);
        }
    }

    /// Queues the lookup at `key`, whose reading awaits nothing more, to
    /// move on when it is next stepped; or replies to the body there and
    /// queues it.
    fn resume_reader(&mut self, key: NodeKey) {
        if self.lookups.contains_key(&key) || self.confirmers.contains_key(&key) {
            return self.queue(key);
        }
        if !self.tasks.contains_key(&key) {
            return;
        }
        if let Some(reading) = self.readings.remove(&key) {
            let state = reading.state();
            let answers = reading.reply(self.indexes.of(state));
            self.reply_to_body(key, answers);
        }
    }

    /// Replies `answers` to the body at `key`, noting what it read in the
    /// record of the opener of its view, if any, or in its own record where
    /// it read through a view it opened, and queues it.
    fn reply_to_body(&mut self, key: NodeKey, answers: Answers) {
        recorder::replied(key, &answers, &self.indexes, &self.paths, &mut self.tasks);
        let task = self.tasks.get_mut(&key).expect("a body replied to is held");
        task.answer_read(answers, self.indexes.of(key.state));
        self.queue(key);
    }

    /// Ends a node whose body produced `outcome`, filing it in the store.
    fn finish(&mut self, key: NodeKey, outcome: Outcome<Erased>) {
        let Some(task) = self.remove_reader(key) else {
            return;
        };
        let place = finish::Place {
            path: key.path,
            paths: &self.paths,
            limits: self.indexes.of(key.state).limits(),
            alternatives: self.rested_on_alternatives,
        };
        let entry = finish::filed(task.finish(), outcome, &self.kinds, &mut self.store, place);
        self.work(Work::Answered(key, entry));
    }

    /// Ends a node with a failure outside the inputs, stored nowhere, and
    /// with it every node that waited on it, in turn: each is dropped and
    /// pending to every live request that wanted it. Then, if any of them
    /// awaited something, drops the work no live request still waits on; a
    /// node that awaits nothing keeps no other work.
    fn end_outside(&mut self, key: NodeKey, failure: OutsideFailure) {
        let mut released_a_wait = self.waits.awaits(key).next().is_some();
        let mut queue = VecDeque::from([key]);
        while let Some(key) = queue.pop_front() {
            if let Some(task) = self.withdraw(key) {
                task.discard();
            }
            let failed = finish::failed_outside(key, &mut self.waits, &mut self.requests);
            for request in failed.tell {
                self.tell(request, key, Answer::Pending(failure.clone()));
            }
            released_a_wait |= !failed.dropped.is_empty();
            queue.extend(failed.dropped);
        }
        if released_a_wait {
            self.drop_unwanted_work();
        }
    }

    /// Tells `request` the answer at `key`. In the debug mode a final
    /// answer is re-derived from its snapshot's index (contract 4.4), and a
    /// disagreement is told after it.
    fn tell(&mut self, request: RequestId, key: NodeKey, answer: Answer<Erased>) {
        let verdict = match answer {
            Answer::Final(_) if self.debug_mode => self.rederive(key),
            _ => Verdict::Unchecked,
        };
        let (snapshot, path) = (key.state.snapshot, self.paths.path(key.path));
        self.events.push(Event::Answered {
            request,
            snapshot,
            path: path.clone(),
            answer,
        });
        match verdict {
            Verdict::Unchecked => {}
            Verdict::Agrees => self.counters.count_answer_rederived(),
            Verdict::Disagrees(rederived) => {
                self.counters.count_answer_rederived();
                self.events.push(Event::Disagreed {
                    request,
                    snapshot,
                    path,
                    rederived,
                });
            }
        }
    }

    /// Re-derives the final answer filed at `key` from its index.
    fn rederive(&mut self, key: NodeKey) -> Verdict {
        let index = self.indexes.of(key.state);
        let Some(entry) = index.entry(key.path) else {
            return Verdict::Unchecked;
        };
        rederive::rederive(key, entry, &self.kinds, &self.store, index, &mut self.paths)
    }

    /// Delivers the earliest finished section, blocking until one has
    /// finished; `false` if no section is running.
    fn deliver_one(&mut self) -> bool {
        if self.in_flight.running() == 0 {
            return false;
        }
        loop {
            if let Some(delivery) = self.in_flight.deliver(&mut self.resources) {
                self.hand_over(delivery);
                return true;
            }
            let report = self.resources.receive();
            self.take_in(report);
        }
    }

    /// Gives a finished section's product to the task still waiting on it,
    /// or ends that task's node with the section's failure. With no task
    /// waiting, the product is dropped here, which releases what it holds.
    fn hand_over(&mut self, delivery: Delivery) {
        let Delivery {
            key,
            serial,
            product,
        } = delivery;
        let Some(task) = self
            .tasks
            .get_mut(&key)
            .filter(|task| task.waits_on(serial))
        else {
            return;
        };
        match product {
            Ok(product) => {
                task.resume(product);
                self.queue(key);
            }
            Err(failure) => self.end_outside(key, failure),
        }
    }

    /// The task still waiting on section `serial`: the one that started it
    /// may have been dropped, and another started in its place.
    fn waiting_on(&self, serial: u64) -> Option<NodeKey> {
        let key = self.in_flight.starter(serial)?;
        let task = self.tasks.get(key)?;
        task.waits_on(serial).then_some(*key)
    }

    fn take_in(&mut self, report: Report) {
        match report {
            Report::Progress { serial, note } => {
                let Some(key) = self.waiting_on(serial) else {
                    return;
                };
                let path = self.paths.path(key.path);
                for request in self.requests.wanting(&key) {
                    let note = Arc::clone(&note);
                    self.events.push(Event::Progress {
                        request,
                        snapshot: key.state.snapshot,
                        path: path.clone(),
                        note,
                    });
                }
            }
            Report::Finished { serial, product } => self.in_flight.arrived(serial, product),
            Report::Released => self.resources.acknowledge_release(),
        }
    }
}

/// The keys of `map` of `pivot`'s state, found by ranging out both ways
/// from `pivot`.
fn keys_around<V>(map: &BTreeMap<NodeKey, V>, pivot: NodeKey) -> impl Iterator<Item = NodeKey> {
    let up = map.range(pivot..).map(|(key, _)| key);
    let down = map.range(..pivot).rev().map(|(key, _)| key);
    around(up, down, pivot.state)
}

/// The keys of `state` among `up`, the keys from one of `state`'s upward,
/// and `down`, the keys below it downward.
fn around<'a>(
    up: impl Iterator<Item = &'a NodeKey>,
    down: impl Iterator<Item = &'a NodeKey>,
    state: StateId,
) -> impl Iterator<Item = NodeKey> {
    let on_state = move |key: &&NodeKey| key.state == state;
    up.take_while(on_state)
        .chain(down.take_while(on_state))
        .copied()
}

impl Drop for Executor {
    /// Bodies, lookups, the reads they wait on, indexes, the store and
    /// untaken answers go before the resources, so what they hold is queued
    /// for release before each resource thread stops.
    fn drop(&mut self) {
        for (_, task) in mem::take(&mut self.tasks) {
            task.discard();
        }
        self.lookups.clear();
        self.confirmers.clear();
        self.readings.clear();
        self.indexes.clear();
        self.store.clear();
        self.events.clear();
    }
}
