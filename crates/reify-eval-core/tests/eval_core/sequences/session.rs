//! Runs a case on a core, as a host would, and checks what the core tells
//! it: every final answer equals the reference interpreter's for its
//! snapshot and path (check 1 of PRD 5.5), every request the core leaves
//! idle holds one answer per demanded path unless the core ended it by its
//! paths budget, which it may do only when the demand needs more paths
//! resolved than the budget allows, and must do then for the first request
//! on a snapshot, and a fresh core asked for the same paths in another
//! order answers the same (the order check). The core runs in the debug
//! mode, and a final answer it re-derives otherwise from its snapshot's
//! index fails the run (check 3). What the run reached is counted, so a
//! test can show it is not vacuous.

use std::collections::{BTreeMap, BTreeSet};

use reify_eval_core::{
    Answer, Budget, Core, Demand, Erased, Event, Failure, Kind, Link, Path, Ref, Request,
    RequestError, RequestId, Snapshot, SnapshotId, Space, Step, StepKey, Store,
};

use super::case::{Case, HostEvent, Then};
use super::charge::charged;
use super::design::{Inputs, Key, ModelPath, ModelRef, ToyKind, Val, to_core};
use super::expected::{Expect, Expected, Out};
use super::flag_shapes;
use super::fresh::{Answered, FreshMismatch, Order, fresh_check};
use super::inherited_shapes::{self, Side};
use super::mismatch::{Mismatch, SeenRederived};
use super::nested_shapes;
use super::reach::{Reach, Shape};
use super::reference::{Reference, Trial};
use super::seen::Seen;
use super::trials_rested_on::{
    Member, RestedOn, SolveAt, at_sibling_instances, before_view, declared_otherwise, edit_shapes,
};
use crate::probe::{Log, Probe};
use crate::toy;

/// What the cell at `cell` reads at `at`, the ref it is blocked by: one of
/// its bindings, or the element "from"/[i] its "pick" reads i for.
fn blocking_read(reference: &mut Reference, cell: &ModelPath, at: &Ref) -> Option<Expect> {
    let decl = reference.declaration_at(cell).ok()??;
    let mut reads: Vec<ModelRef> = decl.bindings.into_keys().map(read_of).collect();
    let pick = reference.read_at(cell, &read_of(String::from("pick")));
    if let Ok(Expect::Value(Out::Int(pick))) = pick
        && let Ok(pick) = u64::try_from(pick)
    {
        reads.push(ModelRef {
            binding: String::from("from"),
            steps: vec![Step::index(pick)],
        });
    }
    let read = reads.into_iter().find(|read| read.to_core() == *at)?;
    reference.read_at(cell, &read).ok()
}

/// The ref to the binding `binding` itself.
fn read_of(binding: String) -> ModelRef {
    ModelRef {
        binding,
        steps: Vec::new(),
    }
}

/// The shapes the answer `outcome` at `path`, one step below the call at
/// `call`, reached: a child the call's run declared, and where, or a path
/// at a site step of a call that declared nothing on its "when".
fn below_call(
    reference: &mut Reference,
    call: &ModelPath,
    path: &ModelPath,
    outcome: &Expect,
) -> Vec<Shape> {
    let when = reference.read_at(call, &read_of(String::from("when")));
    let when_reads = |holds| when == Ok(Expect::Value(Out::Bool(holds)));
    let step = path.steps.last().expect("a path below a call has a step");
    if !reference.declared_by_run(path) {
        let at_site = step.space() == toy::CALL_SPACE;
        return match at_site && *outcome == Expect::Absent && when_reads(false) {
            true => vec![Shape::ChildOnUntakenBranch],
            false => Vec::new(),
        };
    }
    let mut reached = vec![Shape::BodyDeclaredChild];
    if let StepKey::Chain(links) = step.key()
        && links.iter().any(|link| matches!(link, Link::Iteration(_)))
    {
        reached.push(Shape::ChildDeclaredInLoop);
    }
    if when_reads(true) {
        reached.push(Shape::ChildOnTakenBranch);
    }
    reached
}

/// The shapes the trials of the solve at `solve` reached: each kind of
/// structure a trial answered, a guard path present in one trial and
/// absent in another, and a collection path whose count differs between
/// two.
fn trial_shapes(reference: &Reference, solve: &ModelPath) -> BTreeSet<Shape> {
    let mut reached = BTreeSet::new();
    let mut guards: BTreeMap<&ModelPath, BTreeSet<bool>> = BTreeMap::new();
    let mut counts: BTreeMap<&ModelPath, BTreeSet<u64>> = BTreeMap::new();
    for (path, expected) in reference.trials(solve).iter().flat_map(Trial::answers) {
        let shape = match expected.node {
            Some(ToyKind::Cell) => Shape::TrialReachedCell,
            Some(ToyKind::Guard) => Shape::TrialReachedGuard,
            Some(ToyKind::Collection) => Shape::TrialReachedCollection,
            Some(ToyKind::Call) => Shape::TrialReachedCall,
            _ => continue,
        };
        reached.insert(shape);
        match (expected.node, &expected.outcome) {
            (Some(ToyKind::Guard), Expect::Value(_) | Expect::Absent) => {
                let present = expected.outcome != Expect::Absent;
                guards.entry(path).or_default().insert(present);
            }
            (Some(ToyKind::Collection), Expect::Value(Out::Elements { count, .. })) => {
                counts.entry(path).or_default().insert(*count);
            }
            _ => {}
        }
    }
    if guards.values().any(|presence| presence.len() > 1) {
        reached.insert(Shape::TrialChangedGuard);
    }
    if counts.values().any(|count| count.len() > 1) {
        reached.insert(Shape::TrialChangedCount);
    }
    reached
}

/// Whether `read` is the failure of a limit setting.
fn is_limit_failure(read: &Expect) -> bool {
    matches!(
        read,
        Expect::Failure(Failure::TooDeep { .. } | Failure::TooManyChildren { .. })
    )
}

/// A core with every honest toy kind and the toy kernel, built on
/// `store`, in the debug mode: every final answer it tells is re-derived
/// from its snapshot's index (check 3).
pub fn toy_core(store: Store) -> Core {
    core_with_probe::<Probe>(store)
}

/// `toy_core` with `P` registered in the probe's place, so that a core
/// built with another probe differs from it in that one kind.
pub fn core_with_probe<P: Kind<Out = Log>>(store: Store) -> Core {
    toy::ungated(
        toy::with_every_kind()
            .kind::<P>()
            .expect("the probe's id is not a toy kind's")
            .debug_mode()
            .on_store(store),
        &toy::Watch::default(),
    )
}

/// Which check asked a fresh core.
#[derive(Clone, Copy)]
enum FreshCheck {
    /// Check 2: on the session core's selection, in the session's order.
    Selection,
    /// The order check: on an empty store, latest first.
    Order,
}

/// Runs `case` on a core `make_core` builds on an empty store, checking
/// after every host event; then check 2 and the order check, each on a
/// core `make_core` builds on the store that check names.
pub fn check(case: &Case, make_core: &dyn Fn(Store) -> Core) -> Result<Reach, Mismatch> {
    let mut session = Session::new(case, make_core(Store::default()));
    for (at, event) in case.events.iter().enumerate() {
        session.host_event(at, event)?;
    }
    session.finish(case.events.len())?;
    session.fresh_check(FreshCheck::Selection, make_core)?;
    session.fresh_check(FreshCheck::Order, make_core)?;
    Ok(session.reach)
}

/// A request the session opened, live while it holds the handle.
struct Opened {
    handle: Option<Request>,
    snapshot: usize,
    /// The host event that opened it.
    event: usize,
    /// Whether a Drive left it live, unfinished.
    left_live: bool,
    /// The paths budget it was given; none for no bound.
    budget: Option<u64>,
    /// Whether it was the first request opened on its core snapshot.
    first_on_snapshot: bool,
    /// How many Solve bodies the core had started when a request was
    /// first opened on its core snapshot.
    solve_runs_at_first_open: u64,
    /// Whether the core ended it when its budget ran out.
    ended_by_budget: bool,
    /// Whether it was told the answer of a solve.
    told_solve: bool,
    /// What it inherited, as the first request on a snapshot edited from
    /// one whose live requests were each answered in full.
    inheriting: Option<Inheriting>,
    demanded: BTreeMap<Path, ModelPath>,
    told: BTreeSet<Path>,
}

impl Opened {
    fn answered_in_full(&self) -> bool {
        self.told.len() == self.demanded.len()
    }
}

/// What a request that inherited took over: the snapshot its own was
/// edited from, and the paths the live requests there demanded.
#[derive(Clone)]
struct Inheriting {
    from: usize,
    kept: Vec<ModelPath>,
}

/// A solve answer the session checked.
struct ToldSolve {
    /// The host event after which it was told.
    event: usize,
    snapshot: usize,
    path: ModelPath,
}

struct Session {
    core: Core,
    models: Vec<Inputs>,
    /// The snapshot each snapshot was edited from; none for the first.
    edited_from: Vec<Option<usize>>,
    snapshots: Vec<Snapshot>,
    references: Vec<Option<Reference>>,
    requests: BTreeMap<RequestId, Opened>,
    /// Every core snapshot a request has been opened on, with how many
    /// Solve bodies the core had started when the first was. Model
    /// snapshots with equal inputs are one core snapshot, with one index.
    opened_on: BTreeMap<SnapshotId, u64>,
    /// The first final answer at each path of each snapshot, in order.
    first: Vec<Answered<Seen>>,
    answered: BTreeSet<(usize, Path)>,
    /// Every solve answer checked, in order.
    told_solves: Vec<ToldSolve>,
    reach: Reach,
}

impl Session {
    fn new(case: &Case, mut core: Core) -> Self {
        let models = case.snapshots();
        let initial = core.snapshot(to_core(&models[0]));
        let edits = case.events.iter().filter_map(|event| match event {
            HostEvent::Edit { from, .. } => Some(Some(*from)),
            _ => None,
        });
        Self {
            references: models.iter().map(|_| None).collect(),
            edited_from: [None].into_iter().chain(edits).collect(),
            models,
            snapshots: vec![initial],
            core,
            requests: BTreeMap::new(),
            opened_on: BTreeMap::new(),
            first: Vec::new(),
            answered: BTreeSet::new(),
            told_solves: Vec::new(),
            reach: Reach::default(),
        }
    }

    fn host_event(&mut self, at: usize, event: &HostEvent) -> Result<(), Mismatch> {
        match event {
            HostEvent::Edit { from, changes } => {
                if *from + 1 != self.snapshots.len() {
                    self.reach.reached(Shape::EditFromNonLatest);
                }
                if changes.iter().any(|(key, _)| matches!(key, Key::Limit(_))) {
                    self.reach.reached(Shape::LimitEdited);
                }
                let changed = changes
                    .iter()
                    .map(|(key, value)| (key.to_core(), value.as_ref().map(Val::to_core)));
                let next = self.snapshot(at, *from).edit(changed);
                self.snapshots.push(next);
                self.take_events(at)
            }
            HostEvent::Evaluate {
                on,
                paths,
                budget,
                then,
            } => {
                let request = self.open(at, *on, paths, false, *budget);
                self.core.run();
                self.close(request, *then);
                self.take_events(at)?;
                self.complete(at, Some(request))?;
                let opened = &self.requests[&request];
                if opened.told_solve && self.solve_runs() == opened.solve_runs_at_first_open {
                    self.reach.reached(Shape::SolveFoundInStore);
                }
                self.within_budget(at, request)
            }
            HostEvent::Drive {
                on,
                paths,
                turns,
                then,
            } => {
                let request = self.open(at, *on, paths, *then == Then::Leave, None);
                for _ in 0..*turns {
                    self.core.turn();
                }
                if *turns == 0 && *then == Then::End {
                    self.reach.reached(Shape::DriveZeroEnded);
                }
                self.close(request, *then);
                self.take_events(at)
            }
        }
    }

    /// How many Solve bodies the core has started.
    fn solve_runs(&self) -> u64 {
        self.core.counters().body_runs(toy::Solve::ID)
    }

    /// After the last event: runs what is left, checks it, and ends every
    /// live request.
    fn finish(&mut self, at: usize) -> Result<(), Mismatch> {
        self.core.run();
        self.take_events(at)?;
        self.complete(at, None)?;
        let live: Vec<_> = self.requests.keys().copied().collect();
        for request in live {
            self.close(request, Then::End);
        }
        self.core.drain();
        let rederived = self.core.counters().answers_rederived();
        self.reach.reached_times(Shape::AnswerRederived, rederived);
        Ok(())
    }

    /// A fresh core asked for every answered path gives the same answers.
    /// Check 2 builds it on the session core's selection and asks in the
    /// session's order. Every result is treated as deterministic until leaf
    /// ο, so none is selected; ο selects those that are not. The order
    /// check builds it on an empty store and asks latest first.
    fn fresh_check(
        &mut self,
        check: FreshCheck,
        make_core: &dyn Fn(Store) -> Core,
    ) -> Result<(), Mismatch> {
        let (core, order) = match check {
            FreshCheck::Selection => (
                make_core(self.core.selected_store(|_| false)),
                Order::Session,
            ),
            FreshCheck::Order => (make_core(Store::default()), Order::Reverse),
        };
        let snapshots: Vec<_> = self.models.iter().map(to_core).collect();
        let compared = fresh_check(core, order, &snapshots, &self.first, Seen::of_answer)
            .map_err(|mismatch| self.fresh_mismatch(check, mismatch))?;
        if let FreshCheck::Order = check {
            let compared = u64::try_from(compared).expect("a count fits u64");
            self.reach.reached_times(Shape::OrderComparison, compared);
        }
        Ok(())
    }

    /// `mismatch`, found by `check`, at the model path the session
    /// demanded.
    fn fresh_mismatch(&self, check: FreshCheck, mismatch: FreshMismatch<Seen>) -> Mismatch {
        match mismatch {
            FreshMismatch::Differs {
                snapshot,
                path,
                session,
                fresh,
            } => {
                let (path, session, fresh) =
                    (self.model_path(&path), Box::new(session), Box::new(fresh));
                match check {
                    FreshCheck::Selection => Mismatch::Fresh {
                        snapshot,
                        path,
                        session,
                        fresh,
                    },
                    FreshCheck::Order => Mismatch::Order {
                        snapshot,
                        path,
                        session,
                        fresh,
                    },
                }
            }
            FreshMismatch::Unanswered {
                snapshot,
                path,
                ended,
            } => {
                let path = self.model_path(&path);
                match check {
                    FreshCheck::Selection => Mismatch::FreshUnanswered {
                        snapshot,
                        path,
                        ended,
                    },
                    FreshCheck::Order => Mismatch::OrderUnanswered {
                        snapshot,
                        path,
                        ended,
                    },
                }
            }
        }
    }

    /// The model path a request demanded as `path`.
    fn model_path(&self, path: &Path) -> ModelPath {
        self.requests
            .values()
            .find_map(|opened| opened.demanded.get(path).cloned())
            .expect("an answered path was demanded")
    }

    fn snapshot(&self, at: usize, index: usize) -> &Snapshot {
        self.snapshots
            .get(index)
            .unwrap_or_else(|| panic!("event {at} names snapshot {index}, which is not made yet"))
    }

    fn open(
        &mut self,
        at: usize,
        on: usize,
        paths: &[ModelPath],
        left_live: bool,
        budget: Option<u64>,
    ) -> RequestId {
        let demanded: BTreeMap<_, _> = paths
            .iter()
            .map(|path| (path.to_core(), path.clone()))
            .collect();
        let snapshot = self.snapshot(at, on).clone();
        let solve_runs = self.solve_runs();
        let first_on_snapshot = !self.opened_on.contains_key(&snapshot.id());
        let solve_runs_at_first_open = *self.opened_on.entry(snapshot.id()).or_insert(solve_runs);
        let inheriting = first_on_snapshot.then(|| self.inheriting(on)).flatten();
        if inheriting.is_some() {
            self.reach.reached(Shape::Inherited);
        }
        let handle = self.core.evaluate(
            &snapshot,
            Demand::of(demanded.keys().cloned()),
            budget.map_or_else(Budget::unlimited, Budget::paths),
        );
        let id = handle.id();
        let opened = Opened {
            handle: Some(handle),
            snapshot: on,
            event: at,
            left_live,
            budget,
            first_on_snapshot,
            solve_runs_at_first_open,
            ended_by_budget: false,
            told_solve: false,
            inheriting,
            demanded,
            told: BTreeSet::new(),
        };
        self.requests.insert(id, opened);
        id
    }

    /// What the first request on snapshot `on` inherits, read from the
    /// session's own record: from the snapshot it was edited from, when a
    /// live request is on that one, each live request there was answered
    /// in full, and the two hold equal limit settings.
    ///
    /// The core has one more condition, which the record cannot see: the
    /// source's own inherited entries must all be confirmed. A source
    /// whose confirmation still runs, or was abandoned when its last live
    /// request ended mid-way, gives nothing. Whether a confirmation ended
    /// is not readable from what the requests were told: a request may be
    /// unanswered because a fresh node is still being worked out, after
    /// the confirmation ended. So this model can name an inheritance the
    /// core did not make, and never misses one it made. That direction is
    /// the one `within_budget` can stand. A missed inheritance would hold
    /// a request that shared resolutions to a fresh evaluation's least,
    /// and fail it. A wrongly named one only skips that check for the
    /// request, and may count an inheritance shape the core did not
    /// reach, and that only where the source itself inherited and its
    /// confirmation did not end.
    fn inheriting(&self, on: usize) -> Option<Inheriting> {
        let from = self.edited_from[on]?;
        let source = self.snapshots[from].id();
        let live: Vec<&Opened> = self
            .requests
            .values()
            .filter(|opened| opened.handle.is_some())
            .filter(|opened| self.snapshots[opened.snapshot].id() == source)
            .collect();
        let limits = |inputs: &Inputs| -> Vec<(Key, Val)> {
            let limits = inputs
                .iter()
                .filter(|(key, _)| matches!(key, Key::Limit(_)));
            limits
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        };
        let inherits = !live.is_empty()
            && live.iter().all(|opened| opened.answered_in_full())
            && limits(&self.models[from]) == limits(&self.models[on]);
        let kept = live
            .iter()
            .flat_map(|opened| opened.demanded.values().cloned());
        inherits.then(|| Inheriting {
            from,
            kept: kept.collect(),
        })
    }

    fn close(&mut self, request: RequestId, then: Then) {
        if then == Then::End {
            let opened = self.requests.get_mut(&request);
            if let Some(handle) = opened.and_then(|opened| opened.handle.take()) {
                self.core.end(handle);
            }
        }
    }

    fn take_events(&mut self, at: usize) -> Result<(), Mismatch> {
        for event in self.core.take_events() {
            match event {
                Event::Answered {
                    request,
                    path,
                    answer,
                    ..
                } => self.answered(at, request, path, answer)?,
                Event::Ended { request, error, .. } => self.ended(at, request, error)?,
                Event::Disagreed {
                    request,
                    path,
                    rederived,
                    ..
                } => {
                    return Err(Mismatch::Disagreed {
                        event: at,
                        snapshot: self.opened(request).snapshot,
                        path: self.model_path(&path),
                        rederived: SeenRederived::of(rederived),
                    });
                }
                Event::Progress { .. } => {}
            }
        }
        Ok(())
    }

    /// Accepts the core's end of `request` after event `at` only as the end
    /// of the budget it was given, told once; the request is then owed no
    /// answer, and ending it again does nothing.
    fn ended(
        &mut self,
        at: usize,
        request: RequestId,
        error: RequestError,
    ) -> Result<(), Mismatch> {
        let opened = self.opened(request);
        match &error {
            RequestError::PathsBudgetExhausted { budget }
                if opened.budget == Some(*budget) && !opened.ended_by_budget =>
            {
                opened.ended_by_budget = true;
                if let Some(handle) = opened.handle.take() {
                    self.core.end(handle);
                }
                Ok(())
            }
            _ => Err(Mismatch::Ended {
                event: at,
                snapshot: opened.snapshot,
                error,
            }),
        }
    }

    /// Checks what the budget of `request`, an Evaluate run until the core
    /// is idle, did: the core ends a request only when its demand needs
    /// more paths resolved than its budget allows, and, for the first
    /// request on its snapshot, whose resolutions no other request shares,
    /// always then, unless it inherited: what the snapshot it was edited
    /// from keeps is confirmed, not resolved again (contract 4.4), so it
    /// shares resolutions as a later request does. What the demand needs
    /// is at least what a fresh reference resolves answering it, give or
    /// take its trials: a solve found in the store resolves only the view
    /// that checks what its trials rested on, and one whose check misses
    /// resolves that view and then its trials, so the trials' resolutions,
    /// and those of the solves they deferred to the snapshot, are not
    /// surely charged and may be charged once more. A call dropped once
    /// nothing waits on it and needed again in the same request is
    /// resolved again, and whether that need comes after the drop depends
    /// on the order of the core's work: so the demand needs at most that
    /// and one more for each arrival at such a call after its first.
    fn within_budget(&mut self, at: usize, request: RequestId) -> Result<(), Mismatch> {
        let opened = &self.requests[&request];
        let Some(budget) = opened.budget else {
            return Ok(());
        };
        let (snapshot, ended) = (opened.snapshot, opened.ended_by_budget);
        let mut fresh = Reference::new(self.models[snapshot].clone());
        for path in opened.demanded.values() {
            fresh.answer(path).map_err(|invalid| Mismatch::Invalid {
                event: at,
                snapshot,
                invalid,
            })?;
        }
        let count = |count: usize| u64::try_from(count).expect("a count fits u64");
        let in_trials = fresh.resolved_for_trials();
        let demanded: Vec<ModelPath> = opened.demanded.values().cloned().collect();
        let charged = charged(&fresh, &demanded);
        let needed = count(charged.most + in_trials);
        let least = count(charged.least.saturating_sub(in_trials));
        let shares_nothing = opened.first_on_snapshot && opened.inheriting.is_none();
        let allowed = match (shares_nothing, ended) {
            (_, true) => budget < needed,
            (true, false) => budget >= least,
            (false, false) => true,
        };
        if !allowed {
            return Err(Mismatch::Budget {
                event: at,
                snapshot,
                budget,
                needed,
                least,
                ended,
            });
        }
        let shape = match ended {
            true => Shape::EndedByBudget,
            false => Shape::AnsweredWithinBudget,
        };
        self.reach.reached(shape);
        Ok(())
    }

    fn opened(&mut self, request: RequestId) -> &mut Opened {
        self.requests
            .get_mut(&request)
            .expect("the core tells only requests this session opened")
    }

    /// Checks the answer `request` was told at `path` after event `at`.
    fn answered(
        &mut self,
        at: usize,
        request: RequestId,
        path: Path,
        answer: Answer<Erased>,
    ) -> Result<(), Mismatch> {
        let opened = self.opened(request);
        let snapshot = opened.snapshot;
        if opened.ended_by_budget {
            return Err(Mismatch::AnsweredAfterEnd {
                event: at,
                snapshot,
                path,
            });
        }
        let opened_at = opened.event;
        let late_for_left_live = opened.left_live && opened_at < at;
        let Some(model_path) = opened.demanded.get(&path).cloned() else {
            return Err(Mismatch::Unasked {
                event: at,
                snapshot,
                path,
            });
        };
        if !opened.told.insert(path.clone()) {
            return Err(Mismatch::Twice {
                event: at,
                snapshot,
                path: model_path,
            });
        }
        let expected = self
            .reference(snapshot)
            .answer(&model_path)
            .map_err(|invalid| Mismatch::Invalid {
                event: at,
                snapshot,
                invalid,
            })?;
        let (core, reference) = (
            Seen::of_answer(answer),
            Seen::of_expected(&expected.outcome),
        );
        if core != reference {
            return Err(Mismatch::Reference {
                event: at,
                snapshot,
                path: model_path,
                core: Box::new(core),
                reference: Box::new(reference),
            });
        }
        self.reach.answer_checked(snapshot);
        self.census(snapshot, &model_path, &expected);
        if late_for_left_live {
            self.reach.reached(Shape::LeftLiveAnswer);
        }
        let first = self.answered.insert((snapshot, path.clone()));
        if first {
            self.reach.path_answered();
            self.first.push(Answered {
                snapshot,
                path,
                seen: core,
            });
        }
        if expected.node == Some(ToyKind::Solve) {
            self.opened(request).told_solve = true;
            if first {
                self.rested_on_census(snapshot, &model_path);
            }
            self.sibling_census(opened_at, snapshot, &model_path);
            self.told_solves.push(ToldSolve {
                event: at,
                snapshot,
                path: model_path,
            });
        }
        let opened = &self.requests[&request];
        if opened.answered_in_full()
            && let Some(inheriting) = opened.inheriting.clone()
        {
            let demanded: Vec<ModelPath> = opened.demanded.values().cloned().collect();
            self.inheritance_census(&inheriting, snapshot, &demanded);
        }
        Ok(())
    }

    /// Counts the shapes reached by the request on `on` demanding
    /// `demanded`, answered in full, which inherited `inheriting`, as the
    /// reference decides them for both snapshots.
    fn inheritance_census(&mut self, inheriting: &Inheriting, on: usize, demanded: &[ModelPath]) {
        let from = inheriting.from;
        for path in &inheriting.kept {
            if self.reference(from).answer(path).is_err() {
                return;
            }
        }
        self.reference(on);
        let (before, after) = self.references.split_at_mut(on);
        let (Some(earlier), Some(later)) = (before[from].as_mut(), after[0].as_mut()) else {
            unreachable!("both references were made above, the earlier first")
        };
        let earlier = Side {
            inputs: &self.models[from],
            reference: earlier,
            demanded: &inheriting.kept,
        };
        let later = Side {
            inputs: &self.models[on],
            reference: later,
            demanded,
        };
        for shape in inherited_shapes::shapes(earlier, later) {
            self.reach.reached(shape);
        }
    }

    /// Counts the solve at `solve`, told on `snapshot` to a request opened
    /// at event `opened_at`, where it is the same member of a sibling
    /// instance as a solve told before that event, declared otherwise as
    /// the reference decides it.
    fn sibling_census(&mut self, opened_at: usize, snapshot: usize, solve: &ModelPath) {
        let earlier: Vec<(usize, ModelPath)> = self
            .told_solves
            .iter()
            .filter(|told| told.event < opened_at && at_sibling_instances(&told.path, solve))
            .map(|told| (told.snapshot, told.path.clone()))
            .collect();
        if earlier.is_empty() {
            return;
        }
        let Some(later) = SolveAt::of(self.reference(snapshot), solve) else {
            return;
        };
        let found = earlier.into_iter().any(|(at, path)| {
            SolveAt::of(self.reference(at), &path)
                .is_some_and(|earlier| declared_otherwise(&earlier, &later))
        });
        if found {
            self.reach.reached(Shape::SolveAtSiblingDeclaredOtherwise);
        }
    }

    /// Counts the shapes the edit that made `snapshot` reached for the
    /// solve at `solve`, first answered there: where the edit changed an
    /// input but neither the solve's declaration nor its problem, the reads
    /// before its view, and its trials there read through a view, what
    /// they rested on in the snapshot edited from against what they rest on
    /// now, as the reference decides them.
    fn rested_on_census(&mut self, snapshot: usize, solve: &ModelPath) {
        let Some(from) = self.edited_from[snapshot] else {
            return;
        };
        if self.models[from] == self.models[snapshot] {
            return;
        }
        let earlier = before_view(self.reference(from), solve);
        let later = before_view(self.reference(snapshot), solve);
        let (Some(earlier), Some(later)) = (earlier, later) else {
            return;
        };
        if earlier != later || self.reference(from).trials(solve).is_empty() {
            return;
        }
        let Some(earlier) = RestedOn::of(self.reference(from), solve) else {
            return;
        };
        let reference = self.reference(snapshot);
        let Some(later) = RestedOn::of(reference, solve) else {
            return;
        };
        let shapes = edit_shapes(&earlier, &later, |member| match member {
            Member::Node(path) => reference.answer(path).ok().map(|answer| answer.outcome),
            Member::Input(key) => Some(reference.input(key)),
        });
        for shape in shapes {
            self.reach.reached(shape);
        }
    }

    /// Counts the shapes the answer `expected` at `path` reached: from the
    /// node's kind and outcome, its declaration, and its parent's answer.
    fn census(&mut self, snapshot: usize, path: &ModelPath, expected: &Expected) {
        let reference = self.reference(snapshot);
        let mut reached = Vec::new();
        match (expected.node, &expected.outcome) {
            (Some(ToyKind::Cell), Expect::Value(_)) => {
                reached.push(Shape::CellValue);
                let decl = reference.declaration_at(path).ok().flatten();
                if decl.is_some_and(|decl| decl.bindings.contains_key("pick")) {
                    reached.push(Shape::PickerValue);
                }
            }
            (Some(ToyKind::Scope), Expect::Value(_)) => reached.push(Shape::ScopeValue),
            (Some(ToyKind::Guard), Expect::Value(_)) => reached.push(Shape::GuardValue),
            (Some(ToyKind::Guard), Expect::Absent) => {
                let condition = ModelRef {
                    binding: String::from("condition"),
                    steps: Vec::new(),
                };
                if reference.read_at(path, &condition) == Ok(Expect::Value(Out::Bool(false))) {
                    reached.push(Shape::GuardAbsentOnFalse);
                }
            }
            (Some(ToyKind::Collection), Expect::Value(_)) => reached.push(Shape::CollectionValue),
            (Some(ToyKind::Shape), Expect::Value(_)) => reached.push(Shape::BoxValue),
            (Some(ToyKind::Measure), Expect::Value(_)) => reached.push(Shape::MeasureValue),
            (Some(ToyKind::Call), Expect::Value(_)) => reached.push(Shape::CallValue),
            (Some(ToyKind::Solve), Expect::Value(_)) => reached.push(Shape::SolveValue),
            (Some(ToyKind::Solved(_)), Expect::Value(_)) => reached.push(Shape::SolvedPart),
            (_, Expect::Failure(Failure::WrongType { .. })) => reached.push(Shape::WrongType),
            (Some(ToyKind::Cell), Expect::Failure(Failure::OfKind { kind, code }))
                if *kind == toy::Cell::ID && *code == toy::DIVISION_BY_ZERO =>
            {
                reached.push(Shape::DivisionByZero)
            }
            (Some(ToyKind::Solve), Expect::Failure(Failure::OfKind { kind, code }))
                if *kind == toy::Solve::ID && *code == toy::NO_CANDIDATE_HOLDS =>
            {
                reached.push(Shape::SolveFoundNoCandidate)
            }
            (Some(ToyKind::Cell), Expect::Failure(Failure::BlockedBy { at })) => {
                reached.push(Shape::BlockedBy);
                if blocking_read(reference, path, at).is_some_and(|read| is_limit_failure(&read)) {
                    reached.push(Shape::BlockedByLimit);
                }
            }
            (_, Expect::Failure(Failure::TooDeep { .. })) => reached.push(Shape::TooDeep),
            (_, Expect::Failure(Failure::TooManyChildren { .. })) => {
                reached.push(Shape::TooManyChildren)
            }
            (Some(_), Expect::Failure(Failure::Cycle)) => reached.push(Shape::Cycle),
            (None, Expect::Failure(Failure::Cycle)) => reached.push(Shape::CycleThroughStructure),
            _ => {}
        }
        if let Some((parent, step)) = path.parent()
            && let Ok(above) = reference.answer(&parent)
        {
            match (above.node, &above.outcome, step.space(), step.key()) {
                (Some(ToyKind::Guard), Expect::Absent, _, _) => {
                    reached.push(Shape::UnderAbsentGuard)
                }
                (
                    Some(ToyKind::Collection),
                    Expect::Value(Out::Elements { count, .. }),
                    Space::Default,
                    StepKey::Index(at),
                ) => {
                    if expected.node.is_some() {
                        reached.push(Shape::CollectionElement);
                    }
                    if at >= count {
                        reached.push(Shape::IndexPastCount);
                    }
                }
                _ => {}
            }
            if above.node == Some(ToyKind::Call) {
                reached.extend(below_call(reference, &parent, path, &expected.outcome));
            }
        }
        if expected.node == Some(ToyKind::Solve) {
            reached.extend(trial_shapes(reference, path));
            reached.extend(nested_shapes::shapes(reference, path));
        }
        if expected.node == Some(ToyKind::Probe) {
            reached.extend(flag_shapes::shapes(reference, path, &expected.outcome));
        }
        for shape in reached {
            self.reach.reached(shape);
        }
    }

    fn reference(&mut self, snapshot: usize) -> &mut Reference {
        let model = &self.models[snapshot];
        self.references[snapshot].get_or_insert_with(|| Reference::new(model.clone()))
    }

    /// Every live request, and `this` request unless the core ended it by
    /// its budget, holds an answer at each path it demanded: the core is
    /// idle, so none is still coming.
    fn complete(&self, at: usize, this: Option<RequestId>) -> Result<(), Mismatch> {
        let owed = self.requests.iter().filter(|(id, opened)| {
            !opened.ended_by_budget && (opened.handle.is_some() || Some(**id) == this)
        });
        for (_, opened) in owed {
            let missing = opened
                .demanded
                .iter()
                .find(|(path, _)| !opened.told.contains(*path));
            if let Some((_, path)) = missing {
                return Err(Mismatch::Unanswered {
                    event: at,
                    snapshot: opened.snapshot,
                    path: path.clone(),
                });
            }
        }
        Ok(())
    }
}

mod tests {
    use reify_eval_core::{
        Budget, Builder, Core, Cx, Demand, Kind, KindId, Outcome, OutsideFailure, Produced, Ref,
        Store,
    };

    use super::super::case::{Case, HostEvent, Then};
    use super::super::design::*;
    use super::super::expected::Invalid;
    use super::super::mismatch::Mismatch;
    use super::super::reach::{Reach, Shape};
    use super::super::seen::Seen;
    use super::{check, toy_core};
    use crate::toy;

    /// Root scope "r" with a cell "a" over "x" and a cell "b" adding "a"
    /// and "y".
    fn design() -> Inputs {
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (
                named("r.m"),
                members([
                    (step("a"), cell([input("x")])),
                    (step("b"), cell([declarer([step("a")]), input("y")])),
                ]),
            ),
            (named("x"), int(1)),
            (named("y"), int(2)),
        ])
    }

    fn r(steps: &[&str]) -> ModelPath {
        path("r", steps.iter().map(|name| step(name)))
    }

    fn edit_x(from: usize, x: i64) -> HostEvent {
        HostEvent::Edit {
            from,
            changes: vec![(named("x"), Some(int(x)))],
        }
    }

    #[test]
    fn answers_on_an_edited_snapshot_and_on_the_one_it_came_from_are_checked() {
        let case = Case {
            inputs: design(),
            events: vec![
                HostEvent::Evaluate {
                    on: 0,
                    paths: vec![r(&["a"]), r(&["b"])],
                    budget: None,
                    then: Then::End,
                },
                edit_x(0, 5),
                HostEvent::Evaluate {
                    on: 1,
                    paths: vec![r(&["b"])],
                    budget: None,
                    then: Then::End,
                },
                HostEvent::Evaluate {
                    on: 0,
                    paths: vec![r(&["b"]), r(&[])],
                    budget: None,
                    then: Then::Leave,
                },
            ],
        };
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert!(reach.checked_on(0) > 0, "{reach:?}");
        assert!(reach.checked_on(1) > 0, "{reach:?}");
        assert_eq!(reach.answered(), 4, "a, b and the root on 0, b on 1");
        assert_eq!(reach.order_compared(), reach.answered(), "{reach:?}");
    }

    fn driven_then_edited(then: Then) -> Case {
        Case {
            inputs: design(),
            events: vec![
                HostEvent::Drive {
                    on: 0,
                    paths: vec![r(&["b"])],
                    turns: 0,
                    then,
                },
                edit_x(0, 5),
                HostEvent::Evaluate {
                    on: 1,
                    paths: vec![r(&["b"])],
                    budget: None,
                    then: Then::End,
                },
            ],
        }
    }

    #[test]
    fn a_request_left_live_unfinished_is_answered_and_checked_after_later_events() {
        let case = driven_then_edited(Then::Leave);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert!(reach.count(Shape::LeftLiveAnswer) > 0, "{reach:?}");
    }

    #[test]
    fn a_request_ended_unfinished_is_owed_no_answer() {
        let case = driven_then_edited(Then::End);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert!(reach.count(Shape::DriveZeroEnded) > 0, "{reach:?}");
    }

    /// Root scope "r" holding the solve s of the int unknown n and the
    /// flag unknown f, whose constraints are the member m of the guard g
    /// on f, the element [2] of the collection col counting n, the call p
    /// over n and the cell k, n - 3, which fails the first candidate's
    /// trial; beside the solve `none` of a problem with no candidate.
    fn solve_design() -> Inputs {
        let s = || declarer([step("s")]);
        let unknowns = [declarer([step("n")]), declarer([step("f")])];
        let constraints = [
            declarer([step("g"), step("m")]),
            declarer([step("col"), index(2)]),
            declarer([step("p")]),
            declarer([step("k")]),
        ];
        let held = members([
            (step("s"), solve(input("problem"), unknowns, constraints)),
            (step("n"), solved_int(s(), 0)),
            (step("f"), solved_flag(s(), 1)),
            (step("g"), guard(declarer([step("f")]), "g.m")),
            (step("col"), collection(declarer([step("n")]), input("el"))),
            (step("p"), call([declarer([step("n")])], input("calls"))),
            (step("k"), cell([declarer([step("n")]), input("minus")])),
            (step("none"), solve(input("empty"), [], [])),
        ]);
        let candidates = [(2, false), (3, true)].map(|(n, f)| vec![Part::Int(n), Part::Flag(f)]);
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (named("r.m"), held),
            (named("g.m"), members([(step("m"), cell([input("one")]))])),
            (named("el"), declaration(cell([]))),
            (
                named("calls"),
                calls_value([site(&[1], false, 0, cell([]))]),
            ),
            (named("minus"), int(-3)),
            (named("one"), int(1)),
            (named("problem"), problem(candidates, 4)),
            (named("empty"), problem([], 0)),
        ])
    }

    fn evaluate(paths: Vec<ModelPath>, budget: Option<u64>) -> HostEvent {
        HostEvent::Evaluate {
            on: 0,
            paths,
            budget,
            then: Then::End,
        }
    }

    #[test]
    fn a_solve_over_a_cell_a_guard_a_collection_and_a_call_is_checked_and_each_trial_shape_counted()
    {
        let paths = vec![r(&["s"]), r(&["n"]), r(&["f"]), r(&["none"])];
        let case = Case {
            inputs: solve_design(),
            events: vec![evaluate(paths, None)],
        };
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        let shapes = [
            Shape::SolveValue,
            Shape::SolveFoundNoCandidate,
            Shape::SolvedPart,
            Shape::TrialReachedCell,
            Shape::TrialReachedGuard,
            Shape::TrialReachedCollection,
            Shape::TrialReachedCall,
            Shape::TrialChangedGuard,
            Shape::TrialChangedCount,
        ];
        for shape in shapes {
            assert!(reach.count(shape) > 0, "{shape:?}: {reach:?}");
        }
    }

    /// Root scope "r" holding the solve s of the int unknown n over the
    /// candidates n = 1 and n = 4, whose one constraint is the cell k:
    /// `k`.
    fn one_unknown_solve(k: Decl) -> Inputs {
        let held = members([
            (
                step("s"),
                solve(
                    input("problem"),
                    [declarer([step("n")])],
                    [declarer([step("k")])],
                ),
            ),
            (step("n"), solved_int(declarer([step("s")]), 0)),
            (step("k"), k),
        ]);
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (named("r.m"), held),
            (named("minus"), int(-3)),
            (
                named("problem"),
                problem([1, 4].map(|n| vec![Part::Int(n)]), 1),
            ),
        ])
    }

    #[test]
    fn a_solve_whose_trials_reach_their_own_solve_is_checked() {
        let case = Case {
            inputs: one_unknown_solve(cell([declarer([step("s")])])),
            events: vec![evaluate(vec![r(&["s"]), r(&["k"]), r(&["n"])], None)],
        };
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert!(reach.count(Shape::Cycle) > 0, "{reach:?}");
        assert!(reach.count(Shape::BlockedBy) > 0, "{reach:?}");
    }

    /// On a cold store the snapshot resolves r and r/s, and each of the two
    /// trials r, r/k and the supposed r/n: eight paths, which a budget of
    /// seven cannot hold and one of eight does. Found in the store after an
    /// unrelated edit, the solve resolves r and r/s, and r in the view that
    /// checks what its trials rested on: three paths, which a budget of
    /// three holds, though a fresh reference resolves eight.
    #[test]
    fn a_budgeted_request_for_a_solve_is_judged_with_the_trials_resolutions() {
        let k = cell([declarer([step("n")]), input("minus")]);
        for (budget, shape) in [(7, Shape::EndedByBudget), (8, Shape::AnsweredWithinBudget)] {
            let case = Case {
                inputs: one_unknown_solve(k.clone()),
                events: vec![evaluate(vec![r(&["s"])], Some(budget))],
            };
            let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
            assert_eq!(reach.count(shape), 1, "budget {budget}: {reach:?}");
        }
        let case = Case {
            inputs: one_unknown_solve(k),
            events: vec![
                evaluate(vec![r(&["s"])], None),
                HostEvent::Edit {
                    from: 0,
                    changes: vec![(named("unrelated"), Some(int(1)))],
                },
                HostEvent::Evaluate {
                    on: 1,
                    paths: vec![r(&["s"])],
                    budget: Some(3),
                    then: Then::End,
                },
            ],
        };
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(Shape::AnsweredWithinBudget), 1, "{reach:?}");
    }

    /// Root scope "r" holding the solve s of the int unknown n over the
    /// candidates n = 1 and n = 4, whose one constraint is the cell k: n,
    /// the cell z and the input "w" added. z adds the member v, 2, of the
    /// guard g on the input "flag", then n, so it reads n only while "flag"
    /// reads true; it reads false, and "w" reads -3, so the solve is n = 4.
    fn solve_resting_on_z_and_w() -> Inputs {
        let held = members([
            (
                step("s"),
                solve(
                    input("problem"),
                    [declarer([step("n")])],
                    [declarer([step("k")])],
                ),
            ),
            (step("n"), solved_int(declarer([step("s")]), 0)),
            (
                step("k"),
                cell([declarer([step("n")]), declarer([step("z")]), input("w")]),
            ),
            (
                step("z"),
                cell([declarer([step("g"), step("v")]), declarer([step("n")])]),
            ),
            (step("g"), guard(input("flag"), "g.m")),
        ]);
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (named("r.m"), held),
            (
                named("g.m"),
                members([(step("v"), cell([constant(int(2))]))]),
            ),
            (named("flag"), flag(false)),
            (named("w"), int(-3)),
            (
                named("problem"),
                problem([1, 4].map(|n| vec![Part::Int(n)]), 1),
            ),
        ])
    }

    /// The solve of `solve_resting_on_z_and_w` evaluated, then evaluated
    /// again on the snapshot `changes` make of it.
    fn solve_after_edit(changes: Vec<(Key, Option<Val>)>) -> Reach {
        let case = Case {
            inputs: solve_resting_on_z_and_w(),
            events: vec![
                evaluate(vec![r(&["s"])], None),
                HostEvent::Edit { from: 0, changes },
                HostEvent::Evaluate {
                    on: 1,
                    paths: vec![r(&["s"]), r(&["n"])],
                    budget: None,
                    then: Then::End,
                },
            ],
        };
        check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"))
    }

    /// With "w" at 0, k reads another content for the input w, which its
    /// trials rested on: the solve runs again, and is n = 1.
    #[test]
    fn an_edit_to_an_input_a_trial_read_beside_the_unknown_is_counted_as_a_member_changed() {
        let reach = solve_after_edit(vec![(named("w"), Some(int(0)))]);
        assert_eq!(reach.count(Shape::RestedOnMemberChanged), 1, "{reach:?}");
        assert_eq!(reach.count(Shape::RestedOnUnchanged), 0, "{reach:?}");
        assert_eq!(
            reach.count(Shape::RestedOnMemberCameToDepend),
            0,
            "{reach:?}"
        );
        assert_eq!(reach.count(Shape::SolveFoundInStore), 0, "{reach:?}");
    }

    /// An input nothing reads: the trials rested on the same members, and
    /// the solve is found in the store.
    #[test]
    fn an_edit_outside_what_the_trials_read_is_counted_unchanged_and_found_in_the_store() {
        let reach = solve_after_edit(vec![(named("unrelated"), Some(int(1)))]);
        assert_eq!(reach.count(Shape::RestedOnUnchanged), 1, "{reach:?}");
        assert_eq!(reach.count(Shape::RestedOnMemberChanged), 0, "{reach:?}");
        assert_eq!(
            reach.count(Shape::RestedOnMemberCameToDepend),
            0,
            "{reach:?}"
        );
        assert_eq!(reach.count(Shape::SolveFoundInStore), 1, "{reach:?}");
    }

    /// With "flag" true, z, a member while it read only the absent v,
    /// reads n under each trial: the solve runs again, and is n = 1.
    #[test]
    fn an_edit_after_which_a_member_reads_the_unknown_is_counted_as_a_member_come_to_depend() {
        let reach = solve_after_edit(vec![(named("flag"), Some(flag(true)))]);
        assert_eq!(
            reach.count(Shape::RestedOnMemberCameToDepend),
            1,
            "{reach:?}"
        );
        assert_eq!(reach.count(Shape::RestedOnUnchanged), 0, "{reach:?}");
        assert_eq!(reach.count(Shape::SolveFoundInStore), 0, "{reach:?}");
    }

    /// Root scope "r" over "r.m", holding a scope per entry of `arguments`
    /// over the one members source "shared.m", each binding "argument" to
    /// its value. "shared.m" holds the solve s of the int unknown n over
    /// the candidates 0 to 10, whose one constraint is the cell k: n, the
    /// passed argument and -10. So an instance binding 5 solves n = 5, and
    /// one binding 2 solves n = 8.
    fn sibling_instances(arguments: &[(&str, i64)]) -> Inputs {
        let instances = arguments.iter().map(|(name, argument)| {
            let mut instance = scope("shared.m");
            let bound = constant(int(*argument));
            instance.bindings.insert(String::from("argument"), bound);
            (step(name), instance)
        });
        let k = cell([
            declarer([step("n")]),
            passed("argument", []),
            constant(int(-10)),
        ]);
        let shared = members([
            (
                step("s"),
                solve(
                    input("problem"),
                    [declarer([step("n")])],
                    [declarer([step("k")])],
                ),
            ),
            (step("n"), solved_int(declarer([step("s")]), 0)),
            (step("k"), k),
        ]);
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (named("r.m"), members(instances)),
            (named("shared.m"), shared),
            (
                named("problem"),
                problem((0..=10).map(|n| vec![Part::Int(n)]), 1),
            ),
        ])
    }

    #[test]
    fn a_solve_at_a_sibling_instance_declared_otherwise_is_counted_after_an_earlier_request() {
        let on_one_snapshot = Case {
            inputs: sibling_instances(&[("a1", 5), ("a2", 2)]),
            events: vec![
                evaluate(vec![r(&["a1", "s"])], None),
                evaluate(vec![r(&["a2", "s"])], None),
            ],
        };
        let reach =
            check(&on_one_snapshot, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        let shape = Shape::SolveAtSiblingDeclaredOtherwise;
        assert_eq!(reach.count(shape), 1, "on one snapshot: {reach:?}");
        let across_an_edit = Case {
            inputs: sibling_instances(&[("a1", 5), ("a2", 2)]),
            events: vec![
                evaluate(vec![r(&["a1", "s"])], None),
                HostEvent::Edit {
                    from: 0,
                    changes: vec![(named("unrelated"), Some(int(1)))],
                },
                HostEvent::Evaluate {
                    on: 1,
                    paths: vec![r(&["a2", "s"])],
                    budget: None,
                    then: Then::End,
                },
            ],
        };
        let reach =
            check(&across_an_edit, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(shape), 1, "across an edit: {reach:?}");
    }

    /// One request demands both: they run concurrently, so neither lookup
    /// meets the other's record.
    #[test]
    fn sibling_instances_demanded_in_one_request_are_not_counted() {
        let case = Case {
            inputs: sibling_instances(&[("a1", 5), ("a2", 2)]),
            events: vec![evaluate(vec![r(&["a1", "s"]), r(&["a2", "s"])], None)],
        };
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        let shape = Shape::SolveAtSiblingDeclaredOtherwise;
        assert_eq!(reach.count(shape), 0, "{reach:?}");
    }

    #[test]
    fn a_sibling_instance_declared_alike_is_not_counted() {
        let case = Case {
            inputs: sibling_instances(&[("a1", 5), ("a3", 5)]),
            events: vec![
                evaluate(vec![r(&["a1", "s"])], None),
                evaluate(vec![r(&["a3", "s"])], None),
            ],
        };
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        let shape = Shape::SolveAtSiblingDeclaredOtherwise;
        assert_eq!(reach.count(shape), 0, "{reach:?}");
    }

    #[test]
    fn a_ring_is_counted_at_its_nodes_and_at_a_path_that_waited_on_it() {
        let case = Case {
            inputs: inputs([
                (root("r"), declaration(scope("r.m"))),
                (
                    named("r.m"),
                    members([
                        (step("a"), cell([declarer([step("b")])])),
                        (step("b"), cell([declarer([step("a")])])),
                        (step("c"), cell([declarer([step("c"), step("x")])])),
                    ]),
                ),
            ]),
            events: vec![HostEvent::Evaluate {
                on: 0,
                paths: vec![r(&["a"]), r(&["b"]), r(&["c", "x"])],
                budget: None,
                then: Then::End,
            }],
        };
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert!(reach.count(Shape::Cycle) > 0, "{reach:?}");
        assert!(reach.count(Shape::CycleThroughStructure) > 0, "{reach:?}");
    }

    #[test]
    fn limit_failures_a_cell_blocked_by_one_and_an_edit_of_a_limit_are_counted() {
        let case = Case {
            inputs: inputs([
                (root("r"), declaration(scope("r.m"))),
                (
                    named("r.m"),
                    members([
                        (step("c"), collection(input("two"), input("e"))),
                        (step("p"), picker(input("one"), declarer([step("c")]))),
                    ]),
                ),
                (named("two"), int(2)),
                (named("one"), int(1)),
                (named("e"), declaration(cell([]))),
                (depth_limit(), bound(1)),
            ]),
            events: vec![
                HostEvent::Evaluate {
                    on: 0,
                    paths: vec![r(&["p"]), path("r", [step("c"), index(0)])],
                    budget: None,
                    then: Then::End,
                },
                HostEvent::Edit {
                    from: 0,
                    changes: vec![(children_limit(), Some(bound(1)))],
                },
                HostEvent::Evaluate {
                    on: 1,
                    paths: vec![r(&[]), r(&["p"])],
                    budget: None,
                    then: Then::End,
                },
            ],
        };
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        let shapes = [
            Shape::TooDeep,
            Shape::BlockedByLimit,
            Shape::LimitEdited,
            Shape::TooManyChildren,
        ];
        for shape in shapes {
            assert!(reach.count(shape) > 0, "{shape:?}: {reach:?}");
        }
    }

    #[test]
    fn a_call_its_children_in_a_loop_and_on_each_branch_are_counted() {
        let calls = calls_value([
            site(&[1], true, 0, cell([])),
            site(&[2], false, 1, cell([])),
        ]);
        let over = |flag| when(call([input("x")], input("k")), input(flag));
        let case = Case {
            inputs: inputs([
                (root("r"), declaration(scope("r.m"))),
                (
                    named("r.m"),
                    members([(step("p"), over("on")), (step("q"), over("off"))]),
                ),
                (named("k"), calls),
                (named("x"), int(3)),
                (named("on"), flag(true)),
                (named("off"), flag(false)),
            ]),
            events: vec![HostEvent::Evaluate {
                on: 0,
                paths: vec![
                    r(&["p"]),
                    path("r", [step("p"), call_step(&[1], Some(0))]),
                    path("r", [step("p"), call_step(&[2], None)]),
                    path("r", [step("q"), call_step(&[1], Some(0))]),
                ],
                budget: None,
                then: Then::End,
            }],
        };
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        let shapes = [
            (Shape::CallValue, 1),
            (Shape::BodyDeclaredChild, 2),
            (Shape::ChildDeclaredInLoop, 1),
            (Shape::ChildOnTakenBranch, 2),
            (Shape::ChildOnUntakenBranch, 1),
        ];
        for (shape, count) in shapes {
            assert_eq!(reach.count(shape), count, "{shape:?}: {reach:?}");
        }
    }

    /// Root scope "r1" whose one member is a call over "i2" with two
    /// looping sites, the second declaring a call: demanding the first
    /// site's child, with `budget`, as G0 found at seed 1362.
    fn child_demanded_before_its_call_ran(budget: u64) -> Case {
        let sites = calls_value([
            site(&[2, 7], true, -2, cell([constant(int(0)), input("i4")])),
            site(&[1], true, 2, call([constant(int(0))], input("k9"))),
        ]);
        Case {
            inputs: inputs([
                (root("r1"), declaration(scope("s7"))),
                (named("i2"), int(0)),
                (named("k8"), sites),
                (
                    named("s7"),
                    members([(step("m0"), call([input("i2")], input("k8")))]),
                ),
            ]),
            events: vec![HostEvent::Evaluate {
                on: 0,
                paths: vec![path("r1", [step("m0"), call_step(&[2, 7], Some(0))])],
                budget: Some(budget),
                then: Then::End,
            }],
        }
    }

    /// The child is answered once r1, its call and the child are resolved.
    /// The call is dropped once it has declared the child, so its second
    /// child is never resolved, and a budget of three is enough.
    #[test]
    fn a_child_demanded_before_its_call_ran_is_answered_within_the_paths_up_to_it() {
        let case = child_demanded_before_its_call_ran(3);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(Shape::AnsweredWithinBudget), 1, "{reach:?}");
    }

    /// `child_demanded_before_its_call_ran`'s design with a member cell
    /// "m1" reading the call's first child: demanding the cell, with
    /// `budget`.
    fn cell_reading_a_child_before_its_call_ran(budget: u64) -> Case {
        let mut case = child_demanded_before_its_call_ran(budget);
        let reader = cell([declarer([step("m0"), call_step(&[2, 7], Some(0))])]);
        let Some(Val::Members(members)) = case.inputs.get_mut(&named("s7")) else {
            unreachable!("the design's root scope holds its members at s7")
        };
        members.insert(step("m1"), reader);
        let HostEvent::Evaluate { paths, .. } = &mut case.events[0] else {
            unreachable!("the case evaluates once")
        };
        *paths = vec![path("r1", [step("m1")])];
        case
    }

    /// The cell is answered once r1, the cell, the call and its first
    /// child are resolved. The call is dropped once it has declared the
    /// child, so its second child is never resolved, and a budget of four
    /// is enough while one of three is not (found while tightening the
    /// budget check).
    #[test]
    fn a_cell_reading_a_child_before_its_call_ran_is_answered_within_the_paths_up_to_it() {
        let case = cell_reading_a_child_before_its_call_ran(4);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(Shape::AnsweredWithinBudget), 1, "{reach:?}");
        let case = cell_reading_a_child_before_its_call_ran(3);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(Shape::EndedByBudget), 1, "{reach:?}");
    }

    #[test]
    fn a_child_whose_own_paths_exceed_the_budget_ends_the_first_request() {
        let case = child_demanded_before_its_call_ran(2);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(Shape::EndedByBudget), 1, "{reach:?}");
    }

    /// Root scope "r": a call "m0" over "i" whose one site [1] declares a
    /// plain cell, a cell "m2" reading the cell "m3" and then the call, and
    /// "m3", a cell over "i". One request for m0's child and m2, with
    /// `budget`.
    fn dropped_and_wanted_again(budget: u64) -> Case {
        let m2 = cell([declarer([step("m3")]), declarer([step("m0")])]);
        Case {
            inputs: inputs([
                (root("r"), declaration(scope("r.m"))),
                (
                    named("r.m"),
                    members([
                        (step("m0"), call([input("i")], input("k"))),
                        (step("m2"), m2),
                        (step("m3"), cell([input("i")])),
                    ]),
                ),
                (named("i"), int(1)),
                (named("k"), calls_value([site(&[1], false, 0, cell([]))])),
            ]),
            events: vec![HostEvent::Evaluate {
                on: 0,
                paths: vec![path("r", [step("m0"), call_step(&[1], None)]), r(&["m2"])],
                budget: Some(budget),
                then: Then::End,
            }],
        }
    }

    /// What a toy core counts answering `case`'s one request with no
    /// budget: the paths it resolved and the call bodies it started.
    fn resolved_and_call_runs_unbounded(case: &Case) -> (u64, u64) {
        let HostEvent::Evaluate { paths, .. } = &case.events[0] else {
            unreachable!("the case evaluates once")
        };
        let mut core = toy_core(Store::default());
        let snapshot = core.snapshot(to_core(&case.inputs));
        let demand = Demand::of(paths.iter().map(ModelPath::to_core));
        let request = core.evaluate(&snapshot, demand, Budget::unlimited());
        core.run();
        core.end(request);
        let counters = core.counters();
        (counters.paths_resolved(), counters.body_runs(toy::Call::ID))
    }

    /// The reference resolves five paths: r, m0, its child, m2 and m3. The
    /// core reaches m0's child before m2 reads m0, so it drops m0 there and
    /// resolves it again for m2: six, with m0's body run twice. So a budget
    /// of five may end the request, and one of six answers it.
    #[test]
    fn a_call_dropped_and_wanted_again_in_one_request_needs_one_resolution_more() {
        assert_eq!(
            resolved_and_call_runs_unbounded(&dropped_and_wanted_again(5)),
            (6, 2),
            "this test's premise moved, not the budget check: it needs the core's order \
             of work to reach m0's child, dropping m0, before m2 reads m0"
        );
        let case = dropped_and_wanted_again(5);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(Shape::EndedByBudget), 1, "{reach:?}");
        let case = dropped_and_wanted_again(6);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(Shape::AnsweredWithinBudget), 1, "{reach:?}");
    }

    /// Root cell "c" over two inputs, evaluated with `budgets` in turn.
    fn sum_of_two_within(budgets: &[Option<u64>]) -> Case {
        let evaluate = |budget| HostEvent::Evaluate {
            on: 0,
            paths: vec![path("c", [])],
            budget,
            then: Then::End,
        };
        Case {
            inputs: inputs([
                (root("c"), declaration(cell([input("a"), input("b")]))),
                (named("a"), int(2)),
                (named("b"), int(3)),
            ]),
            events: budgets.iter().copied().map(evaluate).collect(),
        }
    }

    #[test]
    fn a_request_the_core_ends_by_its_budget_is_owed_no_answer() {
        let case = sum_of_two_within(&[Some(0)]);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(Shape::EndedByBudget), 1, "{reach:?}");
        assert_eq!(reach.answered(), 0, "{reach:?}");
    }

    #[test]
    fn a_request_within_its_budget_is_answered() {
        let case = sum_of_two_within(&[Some(1)]);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(Shape::AnsweredWithinBudget), 1, "{reach:?}");
        assert_eq!(reach.checked_on(0), 1, "{reach:?}");
    }

    #[test]
    fn a_request_after_a_budget_end_on_the_same_snapshot_is_answered_and_checked() {
        let case = sum_of_two_within(&[Some(0), None]);
        let reach = check(&case, &toy_core).unwrap_or_else(|mismatch| panic!("{mismatch}"));
        assert_eq!(reach.count(Shape::EndedByBudget), 1, "{reach:?}");
        assert_eq!(reach.checked_on(0), 1, "{reach:?}");
    }

    /// Registered in place of the toy cell: reads its binding "extra",
    /// which the reference's cell never reads, then runs the toy cell.
    struct OverReadingCell;

    impl Kind for OverReadingCell {
        type Out = i64;
        const ID: KindId = toy::Cell::ID;
        const VERSION: u32 = toy::Cell::VERSION;

        async fn run(cx: &Cx) -> Produced<i64> {
            let _ = cx.read::<i64>(&Ref::binding("extra")).await;
            <toy::Cell as Kind>::run(cx).await
        }
    }

    #[test]
    fn a_core_resolving_paths_the_demand_does_not_need_is_reported_against_the_budget() {
        let over_reading = decl(
            ToyKind::Cell,
            [("0", input("y")), ("extra", declarer([step("a")]))],
        );
        let case = Case {
            inputs: inputs([
                (root("r"), declaration(scope("r.m"))),
                (
                    named("r.m"),
                    members([(step("a"), cell([input("x")])), (step("b"), over_reading)]),
                ),
                (named("x"), int(1)),
                (named("y"), int(2)),
            ]),
            events: vec![HostEvent::Evaluate {
                on: 0,
                paths: vec![r(&["b"])],
                budget: Some(2),
                then: Then::End,
            }],
        };
        let expected = Mismatch::Budget {
            event: 0,
            snapshot: 0,
            budget: 2,
            needed: 2,
            least: 2,
            ended: true,
        };
        assert_eq!(
            check(&case, &with_cell_kind::<OverReadingCell>),
            Err(expected)
        );
    }

    /// Registered in place of the toy cell: answers 0 whatever it binds.
    struct ZeroCell;

    impl Kind for ZeroCell {
        type Out = i64;
        const ID: KindId = toy::Cell::ID;
        const VERSION: u32 = toy::Cell::VERSION;

        async fn run(_cx: &Cx) -> Produced<i64> {
            Produced::Outcome(Outcome::of(0))
        }
    }

    /// Registered in place of the toy cell: fails outside the inputs.
    struct OutsideCell;

    impl Kind for OutsideCell {
        type Out = i64;
        const ID: KindId = toy::Cell::ID;
        const VERSION: u32 = toy::Cell::VERSION;

        async fn run(_cx: &Cx) -> Produced<i64> {
            Produced::Outside(OutsideFailure::OutOfMemory { resource: "test" })
        }
    }

    fn with_cell_kind<K: Kind>(store: Store) -> Core {
        Builder::new()
            .kind::<K>()
            .and_then(|builder| builder.kind::<toy::Scope>())
            .expect("the kind ids are distinct")
            .on_store(store)
            .build()
    }

    fn sum_of_two() -> Case {
        Case {
            inputs: inputs([
                (root("c"), declaration(cell([input("a"), input("b")]))),
                (named("a"), int(2)),
                (named("b"), int(3)),
            ]),
            events: vec![
                edit_x(0, 1),
                HostEvent::Evaluate {
                    on: 1,
                    paths: vec![path("c", [])],
                    budget: None,
                    then: Then::End,
                },
            ],
        }
    }

    #[test]
    fn a_cell_that_answers_zero_is_reported_against_the_reference() {
        let found = check(&sum_of_two(), &with_cell_kind::<ZeroCell>);
        let expected = Mismatch::Reference {
            event: 1,
            snapshot: 1,
            path: path("c", []),
            core: Box::new(Seen::Int(0)),
            reference: Box::new(Seen::Int(5)),
        };
        assert_eq!(found, Err(expected));
    }

    #[test]
    fn a_pending_answer_is_reported_against_the_reference() {
        let found = check(&sum_of_two(), &with_cell_kind::<OutsideCell>);
        let pending = OutsideFailure::OutOfMemory { resource: "test" };
        let expected = Mismatch::Reference {
            event: 1,
            snapshot: 1,
            path: path("c", []),
            core: Box::new(Seen::Pending(pending)),
            reference: Box::new(Seen::Int(5)),
        };
        assert_eq!(found, Err(expected));
    }

    /// Root scope "r" with the one member "a" declared `a`, and an
    /// Evaluate of "a".
    fn evaluate_a(a: Decl) -> Case {
        Case {
            inputs: inputs([
                (root("r"), declaration(scope("r.m"))),
                (named("r.m"), members([(step("a"), a)])),
            ]),
            events: vec![HostEvent::Evaluate {
                on: 0,
                paths: vec![r(&["a"])],
                budget: None,
                then: Then::End,
            }],
        }
    }

    #[test]
    fn an_answer_on_a_case_the_reference_cannot_judge_is_reported_invalid() {
        let mut case = evaluate_a(cell([input("big"), input("big")]));
        case.inputs.insert(named("big"), int(i64::MAX));
        let found = check(&case, &with_cell_kind::<ZeroCell>);
        let expected = Mismatch::Invalid {
            event: 0,
            snapshot: 0,
            invalid: Invalid::Overflow { path: r(&["a"]) },
        };
        assert_eq!(found, Err(expected));
    }

    /// A resource that counts the cells run on its core.
    struct Ran(i64);

    /// Registered in place of the toy cell: reads its term "0", so that
    /// cells over different terms are different results in the store, then
    /// answers how many cells ran on its core before it, so its answer
    /// depends on the order of requests.
    struct CountingCell;

    impl Kind for CountingCell {
        type Out = i64;
        const ID: KindId = toy::Cell::ID;
        const VERSION: u32 = toy::Cell::VERSION;

        async fn run(cx: &Cx) -> Produced<i64> {
            let _ = cx.read::<i64>(&Ref::binding("0")).await;
            let before = cx
                .exclusive(|ran: &mut Ran, _| {
                    ran.0 += 1;
                    ran.0 - 1
                })
                .await;
            Produced::Outcome(Outcome::of(before))
        }
    }

    fn counting_core(store: Store) -> Core {
        let mut core = with_cell_kind::<CountingCell>(store);
        core.add_resource(|| Ran(0));
        core
    }

    #[test]
    fn an_answer_that_depends_on_the_order_of_requests_is_reported_at_its_model_path() {
        let evaluate = |name| HostEvent::Evaluate {
            on: 0,
            paths: vec![path(name, [])],
            budget: None,
            then: Then::End,
        };
        let case = Case {
            inputs: inputs([
                (root("c0"), declaration(cell([]))),
                (root("c1"), declaration(cell([input("one")]))),
                (named("one"), int(1)),
            ]),
            events: vec![evaluate("c0"), evaluate("c1")],
        };
        let expected = Mismatch::Order {
            snapshot: 0,
            path: path("c1", []),
            session: Box::new(Seen::Int(1)),
            fresh: Box::new(Seen::Int(0)),
        };
        assert_eq!(check(&case, &counting_core), Err(expected));
    }

    #[test]
    fn an_answer_that_depends_on_history_is_reported_by_the_fresh_core_check() {
        let case = Case {
            inputs: inputs([
                (root("c0"), declaration(cell([]))),
                (root("c1"), declaration(cell([input("one")]))),
                (named("one"), int(1)),
            ]),
            events: vec![
                HostEvent::Drive {
                    on: 0,
                    paths: vec![path("c0", [])],
                    turns: 1,
                    then: Then::End,
                },
                HostEvent::Evaluate {
                    on: 0,
                    paths: vec![path("c1", [])],
                    budget: None,
                    then: Then::End,
                },
            ],
        };
        let expected = Mismatch::Fresh {
            snapshot: 0,
            path: path("c1", []),
            session: Box::new(Seen::Int(1)),
            fresh: Box::new(Seen::Int(0)),
        };
        assert_eq!(check(&case, &counting_core), Err(expected));
    }
}
