//! The reference interpreter: what each path of a snapshot answers, worked
//! out directly from the design model and the meaning of the toy kinds,
//! with no store, index or executor and no code shared with the core or the
//! toy kinds' bodies. It remembers each path's answer within one snapshot,
//! so a design whose nodes read one another many times stays linear. A
//! path whose answer needs its own answer is on a ring and answers "cycle"
//! (contract 7.7); arithmetic past i64, which no evaluation can answer, it
//! reports as invalid rather than as an outcome.
//!
//! A call declares its children as it runs (contract 7.1), so each child is
//! answered before its call, with its own outcome. A child path asked
//! before its call ran is resolving, waiting on its call's answer, when
//! the call declares it. That child is the call's only waiter, since a
//! second on the recursion would have re-entered the call and halted as a
//! ring first. So the call stops there, as the core drops a call nothing
//! waits on any more (contract 10), and the child is worked out in its own
//! frame. The call runs again from its start if it is wanted again.
//!
//! A solve tries each candidate in a trial of its own (contract 6): a
//! reference over the same inputs whose memo is its own, as the core's
//! view has an index of its own, in which a node at a place the solve's
//! unknowns name answers the candidate's part and every other path is
//! worked out afresh. The solve resolves each constraint relative to
//! itself and reads it there. The solve's own path is in progress outside
//! the trial, so a trial that reads it halts as a ring that the solve's
//! own frame answers "cycle" (contract 7.7).
//!
//! Beside each answer the memo keeps its level: how deep the deepest
//! supposition it depended on is, none being the snapshot's level and a
//! trial opened in a reference of level k being at level k+1. A solve met
//! inside a trial decides by what it took in before its first trial, its
//! declaration and its problem. If that depended on the trial's own
//! supposition, its trials open inside the trial, supposing the trial's
//! places as well as its own, its own winning where both name a place. If
//! not, it is the same computation as in the reference its trial's solve
//! runs in: the trial halts, and that solve answers the path there, gives
//! the trial that answer and reads again. A path that is the solve of its
//! trial or of an enclosing one halts as that solve's ring.

use std::any::type_name;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use reify_eval_core::{Failure, Kind, Limit, Space, Step, StepKey};

use super::case::Case;
use super::dependence::{Seeds, Trace, depended};
use super::design::{
    Bind, Decl, Inputs, Key, ModelPath, ModelRef, Part, PartType, Site, ToyKind, Val, call_step,
    constraint, unknown,
};
use super::expected::{
    Expect, Expected, Invalid, Out, Typed, out_of, part_out, typed_bool, typed_calls, typed_decl,
    typed_int, typed_members, typed_problem, typed_shape, typed_solution,
};
use crate::probe::{Log, Saw, Sight};
use crate::toy;

/// How deep the deepest supposition an answer depended on: none (0) is an
/// answer of the snapshot, and a trial opened in a reference of level k is
/// at level k+1. An answer worked out from several takes the greatest.
type Level = usize;

/// Why working out a path stopped short of its answer: the case is
/// invalid, or the recursion re-entered `entered`, which is in progress, so
/// every path worked out from there up to the latest is on one ring. With
/// one ref per read in every generated kind, each node waits on one other,
/// and these are the paths whose waits the core closes into a ring at rest.
/// In a trial, the recursion may instead have reached the node of the
/// solve that opened the trial at level `opener`, its own or an enclosing
/// one, which is in progress outside it: every path worked out from there
/// up to that solve is on a ring through it, and the trial that solve
/// opened hands the solve's own frame that ring. Either carries the
/// greatest level the frames it has passed had reached. Or the call whose
/// frame it leaves was dropped: it stopped once it declared the child
/// whose resolution entered it, as the core drops a call nothing waits on
/// any more (contract 10). The child's own frame works the child out, and
/// the call runs again from its start if it is wanted again. Or a solve
/// at `path` in a trial took in nothing that depended on the trial's own
/// supposition: the trial's solve answers it in its own reference, and
/// every frame of the trial worked out from there up runs again.
enum Halt {
    Invalid(Invalid),
    Ring { entered: ModelPath, reached: Level },
    Reopened { opener: Level, reached: Level },
    Dropped,
    Defer { path: ModelPath },
}

impl From<Invalid> for Halt {
    fn from(invalid: Invalid) -> Self {
        Halt::Invalid(invalid)
    }
}

impl Halt {
    /// What a public call reports.
    ///
    /// # Panics
    ///
    /// On a ring: the path it re-entered was entered within the same call,
    /// whose own frame answers it, and a trial, whose halt at its opener is
    /// a ring of the opener's, is called by no public call. On a dropped
    /// call: the child that entered it was resolving within the same call,
    /// and that child's frame takes the halt. On a deferral: only a trial
    /// defers, and the solve that opened it takes the halt.
    fn invalid(self) -> Invalid {
        match self {
            Halt::Invalid(invalid) => invalid,
            Halt::Ring { entered, .. } => {
                unreachable!("the ring entered at {entered:?} is answered by that path's frame")
            }
            Halt::Reopened { .. } => {
                unreachable!("a trial's halt at its opener is the opener's ring")
            }
            Halt::Dropped => unreachable!("a dropped call's halt is taken by its child's frame"),
            Halt::Defer { .. } => {
                unreachable!("a trial's deferral is taken by the solve that opened it")
            }
        }
    }

    /// The halt as it leaves a frame that had reached `level`.
    fn passing(self, level: Level) -> Self {
        match self {
            Halt::Ring { entered, reached } => Halt::Ring {
                entered,
                reached: reached.max(level),
            },
            Halt::Reopened { opener, reached } => Halt::Reopened {
                opener,
                reached: reached.max(level),
            },
            other => other,
        }
    }
}

/// A path's answer, shared with the memo, and its level.
#[derive(Clone)]
struct Answered {
    expected: Rc<Expected>,
    level: Level,
}

/// The first path of `case` the reference has no answer for, trying every
/// path the case demands on every snapshot it makes.
pub fn first_invalid(case: &Case) -> Option<Invalid> {
    let demanded: BTreeSet<_> = case.demanded().collect();
    case.snapshots().into_iter().find_map(|inputs| {
        let mut reference = Reference::new(inputs);
        demanded
            .iter()
            .find_map(|path| reference.answer(path).err())
    })
}

/// What a path is before any body runs: a node with its declaration, or
/// an outcome reached without one.
#[derive(Clone)]
enum Declared {
    Node(Rc<Decl>),
    Settled(Expect),
}

/// A place a node's work reached: one a read named, or a child its run
/// declared and read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reached {
    Read(ModelPath),
    Child(ModelPath),
}

impl Reached {
    pub fn path(&self) -> &ModelPath {
        match self {
            Reached::Read(path) | Reached::Child(path) => path,
        }
    }
}

/// What a ref names: an outcome settled without a node (nothing, an input
/// or a constant), or a place.
enum Target {
    Settled(Expect),
    Path(ModelPath),
}

/// What one trial supposes: the outcome at each place its view
/// substitutes, and the path of the solve that opened the view.
struct Supposition {
    opener: ModelPath,
    supposed: BTreeMap<ModelPath, Expect>,
}

/// How trying one candidate of a solve ended.
enum Tried {
    /// Every constraint held.
    Held,
    /// A constraint did not hold.
    Failed,
    /// The substitution named no place of its own: the solve's failure.
    Ended(Failure),
}

/// One view a view-opener (a solve or a probe) opened: the reference that
/// answered the reads made through it, the places those reads named, in
/// order, and the paths it deferred to the reference the opener runs in.
pub struct Trial {
    reference: Reference,
    demand: Vec<ModelPath>,
    deferrals: Vec<Deferral>,
    /// How many paths the reference the opener runs in resolved answering
    /// the paths the trial deferred.
    resolved_deferring: usize,
}

/// A view-opener a trial met that took in nothing depending on the trial's
/// own supposition: its path, and what it answered in the reference the
/// trial's opener runs in, which the trial answers there too; none where
/// working it out there halted, as on a ring through the trial's opener.
pub struct Deferral {
    pub path: ModelPath,
    pub answer: Option<Expected>,
}

impl Trial {
    pub fn reference(&self) -> &Reference {
        &self.reference
    }

    /// The places the opener's reads through the view named, in order:
    /// what the trial was demanded.
    pub fn demand(&self) -> &[ModelPath] {
        &self.demand
    }

    /// The places the trial's own view substitutes, not those of a trial it
    /// is inside.
    pub fn supposed(&self) -> impl Iterator<Item = &ModelPath> {
        self.reference
            .suppositions
            .last()
            .into_iter()
            .flat_map(|supposition| supposition.supposed.keys())
    }

    /// Each path the trial answered, with its answer.
    pub fn answers(&self) -> impl Iterator<Item = (&ModelPath, &Expected)> {
        self.reference
            .answers
            .iter()
            .filter_map(|(path, answer)| Some((path, &*answer.as_ref().ok()?.expected)))
    }

    /// What the trial answered at `path`, if it answered there.
    pub fn answer(&self, path: &ModelPath) -> Option<&Expected> {
        let answered = self.reference.answers.get(path)?.as_ref().ok()?;
        Some(&answered.expected)
    }

    /// The view-openers the trial deferred, in order.
    pub fn deferrals(&self) -> &[Deferral] {
        &self.deferrals
    }

    /// How many distinct paths the trial worked out the declaration of.
    pub fn paths_resolved(&self) -> usize {
        self.reference.paths_resolved()
    }

    /// Where dependence on the trial's own substitution starts: the places
    /// its own view supposes that exist here, and its opener.
    pub fn own_seeds(&self) -> Seeds {
        self.seeds(self.reference.suppositions.last())
    }

    /// Where dependence on any substitution the trial is under starts: its
    /// own and those of the trials it is inside.
    pub fn any_seeds(&self) -> Seeds {
        self.seeds(&self.reference.suppositions)
    }

    fn seeds<'a>(&self, suppositions: impl IntoIterator<Item = &'a Rc<Supposition>>) -> Seeds {
        let mut seeds = Seeds::default();
        for supposition in suppositions {
            seeds.openers.insert(supposition.opener.clone());
            let places = supposition.supposed.keys();
            let exist = places.filter(|place| self.reference.declares_node(place));
            seeds.supposed.extend(exist.cloned());
        }
        seeds
    }
}

/// The answers of one snapshot, or of one trial under it.
pub struct Reference {
    /// The snapshot's inputs, shared with each trial under it.
    inputs: Rc<Inputs>,
    /// The snapshot's depth setting.
    depth: Option<u64>,
    /// The snapshot's children-per-node setting.
    children: Option<u64>,
    answers: BTreeMap<ModelPath, Result<Answered, Invalid>>,
    /// Each path's declaration, with the level it depended on.
    declared: BTreeMap<ModelPath, (Declared, Level)>,
    /// Each path whose answer is being worked out.
    in_progress: BTreeSet<ModelPath>,
    /// The level each frame working a node out has reached so far, the
    /// latest last.
    frames: Vec<Level>,
    /// Each path whose declaration waits on its parent's answer.
    resolving: BTreeSet<ModelPath>,
    /// The distinct steps each call's furthest run declared a child at, in
    /// the order it first declared them.
    run_children: BTreeMap<ModelPath, Vec<Step>>,
    /// Each child a call's run declared, with the call and how many places
    /// the call's work had reached when it first declared it.
    declaring_runs: BTreeMap<ModelPath, (ModelPath, usize)>,
    /// Every place a read named.
    read: BTreeSet<ModelPath>,
    /// What each node's work reached, in order.
    reached: BTreeMap<ModelPath, Vec<Reached>>,
    /// The snapshot inputs each node's reads named.
    inputs_read: BTreeMap<ModelPath, BTreeSet<Key>>,
    /// The declarers each node's passed bindings were read through.
    read_through: BTreeMap<ModelPath, BTreeSet<ModelPath>>,
    work_outs: usize,
    /// What this reference supposes, if it is a trial: what each trial it
    /// is inside supposes, the outermost first, then its own.
    suppositions: Vec<Rc<Supposition>>,
    /// The trials each view-opener ran, in order.
    trials: BTreeMap<ModelPath, Vec<Trial>>,
}

impl Reference {
    pub fn new(inputs: Inputs) -> Self {
        Self::supposing(Rc::new(inputs), Vec::new())
    }

    fn supposing(inputs: Rc<Inputs>, suppositions: Vec<Rc<Supposition>>) -> Self {
        Self {
            depth: setting(&inputs, Limit::Depth),
            children: setting(&inputs, Limit::ChildrenPerNode),
            inputs,
            answers: BTreeMap::new(),
            declared: BTreeMap::new(),
            in_progress: BTreeSet::new(),
            frames: Vec::new(),
            resolving: BTreeSet::new(),
            run_children: BTreeMap::new(),
            declaring_runs: BTreeMap::new(),
            read: BTreeSet::new(),
            reached: BTreeMap::new(),
            inputs_read: BTreeMap::new(),
            read_through: BTreeMap::new(),
            work_outs: 0,
            suppositions,
            trials: BTreeMap::new(),
        }
    }

    pub fn answer(&mut self, path: &ModelPath) -> Result<Expected, Invalid> {
        self.shared(path)
            .map(|answered| Expected::clone(&answered.expected))
            .map_err(Halt::invalid)
    }

    /// The answer at `path`, shared with the memo. A path re-entered while
    /// it is in progress halts the recursion; each path the halt passes
    /// back through is on the ring and answers "cycle", and the re-entered
    /// path's own frame returns that answer to its reader. In a trial, the
    /// solve that opened it, or a trial it is inside, is in progress
    /// outside it: a halt there passes back through every frame up to that
    /// solve, each but a solve's own path answering "cycle". A call that
    /// stopped at a child asked before it ran passes that on to the child's
    /// frame, and a trial's deferral to the solve that opened it, and
    /// nothing is memoised.
    fn shared(&mut self, path: &ModelPath) -> Result<Answered, Halt> {
        if let Some(known) = self.answers.get(path) {
            return known.clone().map_err(Halt::from);
        }
        if self.in_progress.contains(path) {
            return Err(Halt::Ring {
                entered: path.clone(),
                reached: 0,
            });
        }
        self.in_progress.insert(path.clone());
        let worked = self.work_out(path);
        self.in_progress.remove(path);
        let answer = match worked {
            Ok(answered) => Ok(answered),
            Err(Halt::Invalid(invalid)) => Err(invalid),
            Err(Halt::Ring { entered, reached }) => {
                let on_ring = self.on_ring(path, reached);
                return if entered == *path {
                    Ok(on_ring)
                } else {
                    Err(Halt::Ring { entered, reached })
                };
            }
            Err(Halt::Reopened { opener, reached }) => {
                return Err(self.reopened(path, opener, reached));
            }
            Err(halt @ (Halt::Dropped | Halt::Defer { .. })) => return Err(halt),
        };
        self.answers.insert(path.clone(), answer.clone());
        answer.map_err(Halt::from)
    }

    /// Passes on, from the frame of `path`, a trial's halt at the solve
    /// that opened the trial at level `opener`: `path` is on that solve's
    /// ring, and answers "cycle" unless it is a solve's own path, which is
    /// the solve's node outside the trial.
    fn reopened(&mut self, path: &ModelPath, opener: Level, reached: Level) -> Halt {
        if self.opener_level(path).is_none() {
            self.on_ring(path, reached);
        }
        Halt::Reopened { opener, reached }
    }

    /// Answers `path` "cycle", as a node on a ring whose frames passed so
    /// far had reached `reached`; at no level above this reference's own.
    /// Frames further out on the ring are not counted, which can only
    /// lower the level of a failure, and a failure declares nothing and
    /// opens no view, so no other answer depends on it.
    fn on_ring(&mut self, path: &ModelPath, reached: Level) -> Answered {
        let on_ring = Answered {
            expected: Rc::new(Expected {
                node: self.node_declared(path),
                outcome: Expect::Failure(Failure::Cycle),
            }),
            level: reached.min(self.level()),
        };
        self.answers.insert(path.clone(), Ok(on_ring.clone()));
        on_ring
    }

    /// The level of this reference: how many trials it is, counting the
    /// trials it is inside; none for the snapshot.
    fn level(&self) -> Level {
        self.suppositions.len()
    }

    /// The level of the trial the solve at `path` opened, if this reference
    /// is that trial or inside it.
    fn opener_level(&self, path: &ModelPath) -> Option<Level> {
        let opened = |supposition: &Rc<Supposition>| supposition.opener == *path;
        Some(self.suppositions.iter().position(opened)? + 1)
    }

    /// The outcome this reference supposes at `path`, and the level of the
    /// trial whose view substitutes there, the innermost where several do.
    fn supposed(&self, path: &ModelPath) -> Option<(&Expect, Level)> {
        let mut by_level = self.suppositions.iter().enumerate().rev();
        by_level.find_map(|(at, supposition)| Some((supposition.supposed.get(path)?, at + 1)))
    }

    /// The level the frame in progress has reached.
    ///
    /// # Panics
    ///
    /// Where no frame is in progress.
    fn reached(&self) -> Level {
        *self.frames.last().expect("a node is being worked out")
    }

    /// Raises the frame in progress to `level`, the level of an answer it
    /// read. A read made outside a node's work raises nothing.
    fn raise(&mut self, level: Level) {
        if let Some(reached) = self.frames.last_mut() {
            *reached = (*reached).max(level);
        }
    }

    /// The trials the view-opener at `opener` ran, in order.
    pub fn trials(&self, opener: &ModelPath) -> &[Trial] {
        self.trials.get(opener).map_or(&[], Vec::as_slice)
    }

    /// Every trial any view-opener ran here, not those run inside them.
    pub fn every_trial(&self) -> impl Iterator<Item = &Trial> {
        self.trials.values().flatten()
    }

    /// Each view-opener that ran trials here, a solve or a probe, with its
    /// trials in order.
    pub fn openers_tried(&self) -> impl Iterator<Item = (&ModelPath, &[Trial])> {
        self.trials
            .iter()
            .filter(|(_, trials)| !trials.is_empty())
            .map(|(opener, trials)| (opener, trials.as_slice()))
    }

    /// How many resolutions the trials run here account for: each path
    /// they and the trials inside them worked out the declaration of, and
    /// each path resolved here answering the openers they deferred, which a
    /// core resolves only for a trial it runs.
    pub fn resolved_for_trials(&self) -> usize {
        let for_trial = |trial: &Trial| trial.paths_resolved() + trial.resolved_deferring;
        self.every_trial().map(for_trial).sum()
    }

    /// The kind of the node declared at `path`, if its declaration has
    /// been worked out and is a node.
    fn node_declared(&self, path: &ModelPath) -> Option<ToyKind> {
        match &self.declared.get(path)?.0 {
            Declared::Node(decl) => Some(decl.kind),
            Declared::Settled(_) => None,
        }
    }

    /// How many times a path's answer has been worked out, memo aside.
    pub fn work_outs(&self) -> usize {
        self.work_outs
    }

    /// How many distinct paths the reference and each of its trials have
    /// worked out the declaration of: the paths the core resolves for the
    /// same reads, in the snapshot and in each view. A path waiting on a
    /// ring halts before it is worked out, as the core answers it "cycle"
    /// without resolving it.
    pub fn paths_resolved(&self) -> usize {
        let trials: usize = self.every_trial().map(Trial::paths_resolved).sum();
        self.declared.len() + trials
    }

    /// Whether a call's run declared a child at `path`, as answering it
    /// found.
    pub fn declared_by_run(&self, path: &ModelPath) -> bool {
        path.parent()
            .is_some_and(|(call, step)| self.steps_declared_by(&call).contains(step))
    }

    /// The distinct steps the run of the call at `call` declared a child
    /// at, in the order it first declared them; none if no run did.
    pub fn steps_declared_by(&self, call: &ModelPath) -> &[Step] {
        self.run_children.get(call).map_or(&[], Vec::as_slice)
    }

    /// Each call whose run declared a child.
    pub fn calls_that_declared(&self) -> impl Iterator<Item = &ModelPath> {
        self.run_children
            .iter()
            .filter(|(_, steps)| !steps.is_empty())
            .map(|(call, _)| call)
    }

    /// Each call whose run declared a child but that is not answered here:
    /// each stopped once it declared a child read here, and nothing here
    /// read the call itself.
    pub fn dropped_calls(&self) -> impl Iterator<Item = &ModelPath> {
        self.calls_that_declared()
            .filter(|call| !self.answers.get(*call).is_some_and(Result::is_ok))
    }

    /// Each path answered here.
    pub fn paths_answered(&self) -> impl Iterator<Item = &ModelPath> {
        self.answers
            .iter()
            .filter(|(_, answer)| answer.is_ok())
            .map(|(path, _)| path)
    }

    /// Whether a node is declared at `path` here, as far as answering found.
    pub fn declares_node(&self, path: &ModelPath) -> bool {
        matches!(self.declared.get(path), Some((Declared::Node(_), _)))
    }

    /// Every place a read of the reference named.
    pub fn places_read(&self) -> impl Iterator<Item = &ModelPath> {
        self.read.iter()
    }

    /// What the work of the node at `node` reached, in order.
    pub fn reached_by(&self, node: &ModelPath) -> &[Reached] {
        self.reached.get(node).map_or(&[], Vec::as_slice)
    }

    fn reach(&mut self, node: &ModelPath, reached: Reached) {
        self.reached.entry(node.clone()).or_default().push(reached);
    }

    /// The snapshot inputs the reads of the node at `node` named.
    pub fn inputs_read_by(&self, node: &ModelPath) -> impl Iterator<Item = &Key> {
        self.inputs_read.get(node).into_iter().flatten()
    }

    /// The declarers the passed bindings the node at `node` read were read
    /// through.
    pub fn read_through_by(&self, node: &ModelPath) -> impl Iterator<Item = &ModelPath> {
        self.read_through.get(node).into_iter().flatten()
    }

    /// The declaration of the node at `path`, if one is declared there.
    pub fn declaration_at(&mut self, path: &ModelPath) -> Result<Option<Decl>, Invalid> {
        Ok(match self.declaration(path).map_err(Halt::invalid)?.0 {
            Declared::Node(decl) => Some(Decl::clone(&decl)),
            Declared::Settled(_) => None,
        })
    }

    /// What the node at `reader` reads at `r`; absent where no node is
    /// declared there.
    pub fn read_at(&mut self, reader: &ModelPath, r: &ModelRef) -> Result<Expect, Invalid> {
        let read = match self.declaration(reader) {
            Ok((Declared::Node(decl), _)) => self.read(reader, &decl, r),
            Ok((Declared::Settled(_), _)) => Ok(Expect::Absent),
            Err(halt) => Err(halt),
        };
        read.map_err(Halt::invalid)
    }

    /// The answer at `path`: what its declaration works out to, in a frame
    /// of its own that starts at the declaration's level.
    fn work_out(&mut self, path: &ModelPath) -> Result<Answered, Halt> {
        self.work_outs += 1;
        let (declared, level) = self.declaration(path)?;
        self.frames.push(level);
        let ran = self.run(path, &declared);
        let reached = self.frames.pop().expect("the frame pushed above");
        ran.map_err(|halt| halt.passing(reached))
    }

    /// What the node `declared` at `path` works out to: in a trial whose
    /// view substitutes there, the outcome supposed, at that trial's level.
    /// In a trial, a node at the path of the solve that opened it, or a
    /// trial it is inside, is that solve, in progress outside the trial;
    /// only once the trial's structure declares a node there, so that where
    /// it declares none, the trial answers that.
    fn run(&mut self, path: &ModelPath, declared: &Declared) -> Result<Answered, Halt> {
        let decl = match declared {
            Declared::Node(decl) => Rc::clone(decl),
            Declared::Settled(outcome) => return Ok(self.answered(None, outcome.clone())),
        };
        if let Some(opener) = self.opener_level(path) {
            return Err(Halt::Reopened { opener, reached: 0 });
        }
        if let Some((supposed, level)) = self.supposed(path) {
            let outcome = self.within_children(path, decl.kind, supposed.clone());
            let expected = Rc::new(Expected {
                node: Some(decl.kind),
                outcome,
            });
            return Ok(Answered { expected, level });
        }
        let outcome = match decl.kind {
            ToyKind::Cell => self.cell(path, &decl)?,
            ToyKind::Scope => self.members(path, &decl)?,
            ToyKind::Guard => self.guard(path, &decl)?,
            ToyKind::Collection => self.collection(path, &decl)?,
            ToyKind::Shape => self.shape(path, &decl)?,
            ToyKind::Measure => self.measure(path, &decl)?,
            ToyKind::Call => self.call(path, &decl)?,
            ToyKind::Solve => self.solve(path, &decl)?,
            ToyKind::Solved(part_type) => self.solved(path, &decl, part_type)?,
            ToyKind::Probe => self.probe(path, &decl)?,
        };
        let outcome = self.within_children(path, decl.kind, outcome);
        Ok(self.answered(Some(decl.kind), outcome))
    }

    /// The answer `outcome` of a node of kind `node`, if any, at the level
    /// its frame has reached.
    fn answered(&self, node: Option<ToyKind>, outcome: Expect) -> Answered {
        Answered {
            expected: Rc::new(Expected { node, outcome }),
            level: self.reached(),
        }
    }

    /// A root from its snapshot input, read as a declaration; a child its
    /// parent's run declared as that run declared it, the run that stopped
    /// at it included; any other path from what its parent's answer
    /// declares at its step. A node deeper than the depth setting is that
    /// failure instead. Its level is its parent's answer's, or what the run
    /// that declared it had reached; a root's is none.
    fn declaration(&mut self, path: &ModelPath) -> Result<(Declared, Level), Halt> {
        if let Some(known) = self.declared.get(path) {
            return Ok(known.clone());
        }
        let (declared, level) = match path.parent() {
            None => match typed_decl(self.input(&Key::Root(path.root.clone()))) {
                Typed::Value(decl) => (Declared::Node(Rc::new(decl)), 0),
                Typed::Absent => (Declared::Settled(Expect::Absent), 0),
                Typed::Failure(failure) => (Declared::Settled(Expect::Failure(failure)), 0),
            },
            Some((parent, step)) => {
                self.resolving.insert(path.clone());
                let above = self.shared(&parent);
                self.resolving.remove(path);
                let above = match above {
                    Err(Halt::Dropped) => {
                        let by_run = self.declared.get(path);
                        return Ok(by_run.expect("a call stops at a child it declared").clone());
                    }
                    above => above?,
                };
                let declared = match (above.expected.node, &above.expected.outcome) {
                    (_, Expect::Failure(failure)) => {
                        Declared::Settled(Expect::Failure(failure.clone()))
                    }
                    (Some(kind), Expect::Value(out)) => declares(kind, out, step)
                        .map_or(Declared::Settled(Expect::Absent), |decl| {
                            Declared::Node(Rc::new(decl))
                        }),
                    _ => Declared::Settled(Expect::Absent),
                };
                (declared, above.level)
            }
        };
        let declared = match (declared, self.too_deep(path)) {
            (Declared::Node(_), Some(failure)) => Declared::Settled(Expect::Failure(failure)),
            (declared, _) => declared,
        };
        self.declared
            .insert(path.clone(), (declared.clone(), level));
        Ok((declared, level))
    }

    /// The failure of a node at `path` if it is more steps below its root
    /// than the depth setting allows.
    fn too_deep(&self, path: &ModelPath) -> Option<Failure> {
        let limit = self.depth?;
        let depth = u64::try_from(path.steps.len()).expect("a path's depth fits in a u64");
        (depth > limit).then_some(Failure::TooDeep { limit })
    }

    /// `outcome`, what a node of `kind` at `path` works out, or the failure
    /// of a node that declares more children than the children setting
    /// allows: by its value, or, for a call, by its run.
    fn within_children(&self, path: &ModelPath, kind: ToyKind, outcome: Expect) -> Expect {
        let (Some(limit), Expect::Value(out)) = (self.children, &outcome) else {
            return outcome;
        };
        let count = |count: usize| u64::try_from(count).expect("a count of children fits in a u64");
        let children = match (kind, out) {
            (ToyKind::Scope | ToyKind::Guard, Out::Members(members)) => count(members.len()),
            (ToyKind::Collection, Out::Elements { count, .. }) => *count,
            (ToyKind::Call, _) => count(self.steps_declared_by(path).len()),
            _ => 0,
        };
        if children > limit {
            Expect::Failure(Failure::TooManyChildren { limit })
        } else {
            outcome
        }
    }

    /// What the snapshot input at `key` reads.
    pub fn input(&self, key: &Key) -> Expect {
        self.inputs
            .get(key)
            .map_or(Expect::Absent, |value| Expect::Value(out_of(value)))
    }

    /// What the node at `reader`, declared `decl`, reads at `r`.
    fn read(&mut self, reader: &ModelPath, decl: &Rc<Decl>, r: &ModelRef) -> Result<Expect, Halt> {
        match self.target(reader, decl, r)? {
            Target::Settled(outcome) => Ok(outcome),
            Target::Path(target) => {
                self.read.insert(target.clone());
                self.reach(reader, Reached::Read(target.clone()));
                let answered = self.shared(&target)?;
                self.raise(answered.level);
                Ok(answered.expected.outcome.clone())
            }
        }
    }

    /// What the node at `reader`, declared `decl`, names at `r`: an unset
    /// binding names nothing; an input or a constant names its value, and
    /// nothing with steps below it; a binding relative to the declarer names
    /// nothing on a root; a passed binding is the declarer's own binding,
    /// the steps still to take carried along (contract 2.1).
    fn target(
        &mut self,
        reader: &ModelPath,
        decl: &Rc<Decl>,
        r: &ModelRef,
    ) -> Result<Target, Halt> {
        let (mut node, mut decl) = (reader.clone(), Rc::clone(decl));
        let (mut name, mut steps) = (r.binding.clone(), r.steps.clone());
        loop {
            let declarer = node.parent().map(|(declarer, _)| declarer);
            match (decl.bindings.get(&name).cloned(), declarer) {
                (Some(Bind::Input(input)), _) if steps.is_empty() => {
                    let key = Key::Named(input);
                    let read = self.input(&key);
                    self.inputs_read
                        .entry(reader.clone())
                        .or_default()
                        .insert(key);
                    return Ok(Target::Settled(read));
                }
                (Some(Bind::Constant(value)), _) if steps.is_empty() => {
                    return Ok(Target::Settled(Expect::Value(out_of(&value))));
                }
                (Some(Bind::Declarer(place)), Some(declarer)) => {
                    let target = place
                        .iter()
                        .chain(&steps)
                        .fold(declarer, |at, step| at.child(step.clone()));
                    return Ok(Target::Path(target));
                }
                (Some(Bind::Passed(passed)), Some(declarer)) => {
                    let (Declared::Node(declarer_decl), _) = self.declaration(&declarer)? else {
                        unreachable!("a node's declarer is a node: its value declared it")
                    };
                    let through = self.read_through.entry(reader.clone()).or_default();
                    through.insert(declarer.clone());
                    steps = passed.steps.iter().chain(&steps).cloned().collect();
                    name = passed.binding;
                    decl = declarer_decl;
                    node = declarer;
                }
                _ => return Ok(Target::Settled(Expect::Absent)),
            }
        }
    }

    fn read_binding(
        &mut self,
        at: &ModelPath,
        decl: &Rc<Decl>,
        name: &str,
    ) -> Result<Expect, Halt> {
        self.read(at, decl, &bare(name))
    }

    /// The i64s at "0", "1", … until one reads absent; then, if "pick"
    /// reads i, the i64 at "from"/[i] added, absent at a negative i; then,
    /// if "divisor" reads an i64, the sum divided by it, truncating, and
    /// zero the cell's own failure.
    fn cell(&mut self, at: &ModelPath, decl: &Rc<Decl>) -> Result<Expect, Halt> {
        let sum = match self.cell_sum(at, decl)? {
            Typed::Value(sum) => sum,
            Typed::Absent => return Ok(Expect::Absent),
            Typed::Failure(failure) => return Ok(Expect::Failure(failure)),
        };
        let divisor = ModelRef {
            binding: String::from("divisor"),
            steps: Vec::new(),
        };
        Ok(match self.term(at, decl, &divisor)? {
            Typed::Absent => Expect::Value(Out::Int(sum)),
            Typed::Value(0) => Expect::Failure(Failure::OfKind {
                kind: toy::Cell::ID,
                code: toy::DIVISION_BY_ZERO,
            }),
            Typed::Value(divisor) => {
                let quotient = sum
                    .checked_div(divisor)
                    .ok_or_else(|| Invalid::Overflow { path: at.clone() })?;
                Expect::Value(Out::Int(quotient))
            }
            Typed::Failure(failure) => Expect::Failure(failure),
        })
    }

    /// The cell's terms added, with the picked element; absent where the
    /// cell is.
    fn cell_sum(&mut self, at: &ModelPath, decl: &Rc<Decl>) -> Result<Typed<i64>, Halt> {
        let mut sum = 0_i64;
        for term in 0_u32.. {
            let r = ModelRef {
                binding: term.to_string(),
                steps: Vec::new(),
            };
            match self.term(at, decl, &r)? {
                Typed::Value(value) => sum = add(sum, value, at)?,
                Typed::Absent => break,
                failed @ Typed::Failure(_) => return Ok(failed),
            }
        }
        let pick = ModelRef {
            binding: String::from("pick"),
            steps: Vec::new(),
        };
        let pick = match self.term(at, decl, &pick)? {
            Typed::Value(pick) => pick,
            Typed::Absent => return Ok(Typed::Value(sum)),
            failed @ Typed::Failure(_) => return Ok(failed),
        };
        let Ok(pick) = u64::try_from(pick) else {
            return Ok(Typed::Absent);
        };
        let from = ModelRef {
            binding: String::from("from"),
            steps: vec![Step::index(pick)],
        };
        Ok(match self.term(at, decl, &from)? {
            Typed::Value(value) => Typed::Value(add(sum, value, at)?),
            other => other,
        })
    }

    /// What the cell at `at` reads at `r` as an i64. A failure ends the
    /// cell: a wrong type is its answer, whether found by this read or by
    /// the node read, and any other makes it blocked by `r`.
    fn term(&mut self, at: &ModelPath, decl: &Rc<Decl>, r: &ModelRef) -> Result<Typed<i64>, Halt> {
        Ok(match typed_int(self.read(at, decl, r)?) {
            Typed::Failure(wrong @ Failure::WrongType { .. }) => Typed::Failure(wrong),
            Typed::Failure(_) => Typed::Failure(Failure::BlockedBy { at: r.to_core() }),
            read => read,
        })
    }

    /// The members at "members".
    fn members(&mut self, at: &ModelPath, decl: &Rc<Decl>) -> Result<Expect, Halt> {
        Ok(
            match typed_members(self.read_binding(at, decl, "members")?) {
                Typed::Value(members) => Expect::Value(Out::Members(members)),
                Typed::Absent => Expect::Absent,
                Typed::Failure(failure) => Expect::Failure(failure),
            },
        )
    }

    /// Its members while "condition" reads true; absent while it reads
    /// false or nothing.
    fn guard(&mut self, at: &ModelPath, decl: &Rc<Decl>) -> Result<Expect, Halt> {
        match typed_bool(self.read_binding(at, decl, "condition")?) {
            Typed::Value(true) => self.members(at, decl),
            Typed::Value(false) | Typed::Absent => Ok(Expect::Absent),
            Typed::Failure(failure) => Ok(Expect::Failure(failure)),
        }
    }

    /// The count at "count", none below zero, and the declaration at
    /// "element".
    fn collection(&mut self, at: &ModelPath, decl: &Rc<Decl>) -> Result<Expect, Halt> {
        let count = match typed_int(self.read_binding(at, decl, "count")?) {
            Typed::Value(count) => u64::try_from(count).unwrap_or(0),
            Typed::Absent => return Ok(Expect::Absent),
            Typed::Failure(failure) => return Ok(Expect::Failure(failure)),
        };
        Ok(match typed_decl(self.read_binding(at, decl, "element")?) {
            Typed::Value(element) => Expect::Value(Out::Elements { count, element }),
            Typed::Absent => Expect::Absent,
            Typed::Failure(failure) => Expect::Failure(failure),
        })
    }

    /// A box whose volume is the cube of the i64 at "side".
    fn shape(&mut self, at: &ModelPath, decl: &Rc<Decl>) -> Result<Expect, Halt> {
        Ok(match typed_int(self.read_binding(at, decl, "side")?) {
            Typed::Value(side) => {
                let volume = side
                    .checked_mul(side)
                    .and_then(|square| square.checked_mul(side))
                    .ok_or_else(|| Invalid::Overflow { path: at.clone() })?;
                Expect::Value(Out::Shape { volume })
            }
            Typed::Absent => Expect::Absent,
            Typed::Failure(failure) => Expect::Failure(failure),
        })
    }

    /// The volume of the box at "shape".
    fn measure(&mut self, at: &ModelPath, decl: &Rc<Decl>) -> Result<Expect, Halt> {
        Ok(match typed_shape(self.read_binding(at, decl, "shape")?) {
            Typed::Value(volume) => Expect::Value(Out::Int(volume)),
            Typed::Absent => Expect::Absent,
            Typed::Failure(failure) => Expect::Failure(failure),
        })
    }

    /// The i64s at "0", "1", … until one reads absent, a failure ending it
    /// as it ends a cell. Then "when": false declares nothing and answers
    /// the sum, absent counts as true, a failure is its answer. Then
    /// "calls": absent declares nothing and answers the sum, a failure or a
    /// value of another type is its answer. Then each site's children, in
    /// order, are declared and read one at a time, each the callee with the
    /// site's argument bound to a constant: one at the chain of the site's
    /// numbers given the sum plus the offset, or, for a site that loops,
    /// one per term at that chain then the term's index, given the term.
    /// It answers the sum plus every child's i64: a child absent adds
    /// nothing, a child's wrong type is its answer, any other failure of a
    /// child blocks it by that child, and a second, different declaration
    /// at one step is a conflict.
    fn call(&mut self, at: &ModelPath, decl: &Rc<Decl>) -> Result<Expect, Halt> {
        let mut terms = Vec::new();
        for term in 0_u32.. {
            let r = ModelRef {
                binding: term.to_string(),
                steps: Vec::new(),
            };
            match self.term(at, decl, &r)? {
                Typed::Value(value) => terms.push(value),
                Typed::Absent => break,
                Typed::Failure(failure) => return Ok(Expect::Failure(failure)),
            }
        }
        let sum = terms.iter().try_fold(0, |sum, term| add(sum, *term, at))?;
        match typed_bool(self.read_binding(at, decl, "when")?) {
            Typed::Value(false) => return Ok(Expect::Value(Out::Int(sum))),
            Typed::Value(true) | Typed::Absent => {}
            Typed::Failure(failure) => return Ok(Expect::Failure(failure)),
        }
        let sites = match typed_calls(self.read_binding(at, decl, "calls")?) {
            Typed::Value(sites) => sites,
            Typed::Absent => return Ok(Expect::Value(Out::Int(sum))),
            Typed::Failure(failure) => return Ok(Expect::Failure(failure)),
        };
        let mut run = Vec::new();
        let called = self.call_children(at, &sites, &terms, sum, &mut run);
        let steps: Vec<Step> = run.into_iter().map(|(step, _)| step).collect();
        let earlier = self.steps_declared_by(at);
        debug_assert!(
            steps.starts_with(earlier),
            "a later run of {at:?} reaches at least as far as an earlier one"
        );
        self.run_children.insert(at.clone(), steps);
        called
    }

    /// The call at `at`'s sum plus what the children of `sites` add, each
    /// declared and read in turn; `run` holds the children its run has
    /// declared, with their steps, in order. The run stops at a child that
    /// is resolving, as soon as it has declared it.
    fn call_children(
        &mut self,
        at: &ModelPath,
        sites: &[Site],
        terms: &[i64],
        sum: i64,
        run: &mut Vec<(Step, Decl)>,
    ) -> Result<Expect, Halt> {
        let mut total = sum;
        for site in sites {
            for (step, argument) in site_children(site, terms, sum, at)? {
                let child = at.child(step.clone());
                let callee = given(site, argument);
                match run.iter().find(|(declared, _)| *declared == step) {
                    Some((_, earlier)) if *earlier != callee => {
                        return Ok(Expect::Failure(Failure::ConflictingChild { step }));
                    }
                    Some(_) => {}
                    None => {
                        run.push((step.clone(), callee.clone()));
                        self.declare_child(at, &child, callee);
                    }
                }
                if self.resolving.contains(&child) {
                    return Err(Halt::Dropped);
                }
                self.reach(at, Reached::Child(child.clone()));
                let answered = self.shared(&child)?;
                self.raise(answered.level);
                match typed_int(answered.expected.outcome.clone()) {
                    Typed::Value(value) => total = add(total, value, at)?,
                    Typed::Absent => {}
                    Typed::Failure(wrong @ Failure::WrongType { .. }) => {
                        return Ok(Expect::Failure(wrong));
                    }
                    Typed::Failure(_) => return Ok(Expect::Failure(toy::blocked_by_child(step))),
                }
            }
        }
        Ok(Expect::Value(Out::Int(total)))
    }

    /// The problem at "problem": absent or a failure is its answer. Then
    /// each candidate in order, tried in a trial of its own; the first
    /// whose constraints all hold is its answer, and if none holds, its own
    /// failure. A run a trial's deferral stops leaves no trial behind: the
    /// solve runs again from its start once the deferred path is answered.
    fn solve(&mut self, at: &ModelPath, decl: &Rc<Decl>) -> Result<Expect, Halt> {
        let problem = match typed_problem(self.read_binding(at, decl, "problem")?) {
            Typed::Value(problem) => problem,
            Typed::Absent => return Ok(Expect::Absent),
            Typed::Failure(failure) => return Ok(Expect::Failure(failure)),
        };
        let tried_before = self.trials(at).len();
        for candidate in &problem.candidates {
            let tried = self.try_candidate(at, decl, candidate, problem.constraints);
            match self.unless_deferred(at, tried_before, tried)? {
                Tried::Held => return Ok(Expect::Value(Out::Solution(candidate.clone()))),
                Tried::Failed => {}
                Tried::Ended(failure) => return Ok(Expect::Failure(failure)),
            }
        }
        Ok(Expect::Failure(Failure::OfKind {
            kind: toy::Solve::ID,
            code: toy::NO_CANDIDATE_HOLDS,
        }))
    }

    /// What trying one candidate of the view-opener at `at` gave. On a
    /// deferral, the trials it ran since it had run `tried_before` are
    /// dropped: its run runs again from its start once the deferred path is
    /// answered.
    fn unless_deferred<T>(
        &mut self,
        at: &ModelPath,
        tried_before: usize,
        tried: Result<T, Halt>,
    ) -> Result<T, Halt> {
        if let (Err(Halt::Defer { .. }), Some(trials)) = (&tried, self.trials.get_mut(at)) {
            trials.truncate(tried_before);
        }
        tried
    }

    /// Tries `candidate` as the solve at `at` does: its `constraints` are
    /// read one at a time in a trial supposing its unknowns to be the
    /// candidate's parts, which opens on the first read, and the trial
    /// stops at the first that does not hold. A constraint holds if it
    /// reads absent or an i64 of zero or more.
    fn try_candidate(
        &mut self,
        at: &ModelPath,
        decl: &Rc<Decl>,
        candidate: &[Part],
        constraints: u64,
    ) -> Result<Tried, Halt> {
        if constraints == 0 {
            return Ok(Tried::Held);
        }
        let mut trial = match self.open_trial(at, decl, candidate)? {
            Ok(trial) => trial,
            Err(failure) => return Ok(Tried::Ended(failure)),
        };
        let held = self.constraints_hold(at, decl, &mut trial, constraints);
        self.file_trial(at, trial, &held);
        Ok(if held? { Tried::Held } else { Tried::Failed })
    }

    /// Opens the trial of `candidate` the view-opener at `at` reads its
    /// constraints in, supposing its unknowns to be the candidate's parts.
    /// In a trial, an opener whose frame has not reached the trial's own
    /// level defers instead, before its substitution is worked out;
    /// otherwise its trial opens inside this one, supposing what this one
    /// does as well as its own. A substitution naming no place of its own
    /// is the opener's failure.
    fn open_trial(
        &mut self,
        at: &ModelPath,
        decl: &Rc<Decl>,
        candidate: &[Part],
    ) -> Result<Result<Trial, Failure>, Halt> {
        if self.reached() < self.level() {
            return Err(Halt::Defer { path: at.clone() });
        }
        let supposed = match self.substitution(at, decl, candidate)? {
            Ok(supposed) => supposed,
            Err(failure) => return Ok(Err(failure)),
        };
        let mut suppositions = self.suppositions.clone();
        suppositions.push(Rc::new(Supposition {
            opener: at.clone(),
            supposed,
        }));
        Ok(Ok(Trial {
            reference: Reference::supposing(Rc::clone(&self.inputs), suppositions),
            demand: Vec::new(),
            deferrals: Vec::new(),
            resolved_deferring: 0,
        }))
    }

    /// Files `trial` among the trials of the view-opener at `at`, unless
    /// what was `read` in it halted at a deferral, which leaves no trial
    /// behind.
    fn file_trial<T>(&mut self, at: &ModelPath, trial: Trial, read: &Result<T, Halt>) {
        if !matches!(read, Err(Halt::Defer { .. })) {
            self.trials.entry(at.clone()).or_default().push(trial);
        }
    }

    /// The outcome a trial of the solve at `at` supposes at each place its
    /// unknowns name: `candidate`'s parts, one each. An unknown naming no
    /// node's place, or a place an earlier one names, is the solve's
    /// failure (contract 6: what a view substitutes has exactly one path).
    fn substitution(
        &mut self,
        at: &ModelPath,
        decl: &Rc<Decl>,
        candidate: &[Part],
    ) -> Result<Result<BTreeMap<ModelPath, Expect>, Failure>, Halt> {
        let mut supposed = BTreeMap::new();
        for (index, part) in candidate.iter().enumerate() {
            let r = bare(&unknown(index));
            let not_supposable = Failure::NotSupposable { at: r.to_core() };
            let Target::Path(place) = self.target(at, decl, &r)? else {
                return Ok(Err(not_supposable));
            };
            if supposed.contains_key(&place) {
                return Ok(Err(not_supposable));
            }
            supposed.insert(place, Expect::Value(part_out(*part)));
        }
        Ok(Ok(supposed))
    }

    /// Whether each of the `constraints` of the solve at `at` holds, each
    /// resolved here and read in `trial`, stopping at the first that does
    /// not.
    fn constraints_hold(
        &mut self,
        at: &ModelPath,
        decl: &Rc<Decl>,
        trial: &mut Trial,
        constraints: u64,
    ) -> Result<bool, Halt> {
        for index in 0..constraints {
            let (_, read) = self.read_constraint(at, decl, trial, index)?;
            let held = match typed_int(read) {
                Typed::Value(value) => value >= 0,
                Typed::Absent => true,
                Typed::Failure(_) => false,
            };
            if !held {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// What the constraint `index` of the view-opener at `at` reads in
    /// `trial`, resolved here: the place it names, if any, and its outcome.
    fn read_constraint(
        &mut self,
        at: &ModelPath,
        decl: &Rc<Decl>,
        trial: &mut Trial,
        index: u64,
    ) -> Result<(Option<ModelPath>, Expect), Halt> {
        Ok(match self.target(at, decl, &bare(&constraint(index)))? {
            Target::Settled(outcome) => (None, outcome),
            Target::Path(path) => {
                trial.demand.push(path.clone());
                let outcome = self.read_in(at, trial, &path)?.expected.outcome.clone();
                (Some(path), outcome)
            }
        })
    }

    /// The problem at "problem": absent or a failure is its answer. Then,
    /// for each candidate in order, every constraint read in a trial opened
    /// as a solve's opens, each with whether it depended on the trial's own
    /// substitution: its log of those reads is its answer. A run a trial's
    /// deferral stops leaves no trial behind, as a solve's does.
    fn probe(&mut self, at: &ModelPath, decl: &Rc<Decl>) -> Result<Expect, Halt> {
        let problem = match typed_problem(self.read_binding(at, decl, "problem")?) {
            Typed::Value(problem) => problem,
            Typed::Absent => return Ok(Expect::Absent),
            Typed::Failure(failure) => return Ok(Expect::Failure(failure)),
        };
        let tried_before = self.trials(at).len();
        let mut log = Vec::new();
        for candidate in &problem.candidates {
            let logged = self.log_candidate(at, decl, candidate, problem.constraints);
            match self.unless_deferred(at, tried_before, logged)? {
                Ok(trial) => log.push(trial),
                Err(failure) => return Ok(Expect::Failure(failure)),
            }
        }
        Ok(Expect::Value(Out::Log(Log(log))))
    }

    /// What the probe at `at` logs for `candidate`: each of its
    /// `constraints` read in the candidate's trial, flagged by whether the
    /// place read depended on the trial's own substitution, a settled read
    /// never; nothing, with no constraint, as no read opens the trial; or
    /// the failure of a substitution naming no place of its own.
    fn log_candidate(
        &mut self,
        at: &ModelPath,
        decl: &Rc<Decl>,
        candidate: &[Part],
        constraints: u64,
    ) -> Result<Result<Vec<Saw>, Failure>, Halt> {
        if constraints == 0 {
            return Ok(Ok(Vec::new()));
        }
        let mut trial = match self.open_trial(at, decl, candidate)? {
            Ok(trial) => trial,
            Err(failure) => return Ok(Err(failure)),
        };
        let reads: Result<Vec<_>, Halt> = (0..constraints)
            .map(|index| self.read_constraint(at, decl, &mut trial, index))
            .collect();
        let logged = reads.map(|reads| {
            let own = depended(&trial.reference, &trial.own_seeds());
            let saw = |(place, outcome): (Option<ModelPath>, Expect)| Saw {
                depended: place.is_some_and(|place| own.contains(&place)),
                sight: sight(outcome),
            };
            reads.into_iter().map(saw).collect()
        });
        self.file_trial(at, trial, &logged);
        logged.map(Ok)
    }

    /// The answer at `path` in `trial`, which the solve at `at` opened. A
    /// solve the trial deferred is answered here, given to the trial, and
    /// the trial reads again. A read that reached the solve's own node
    /// under the trial is a ring entered at the solve; one that reached the
    /// solve of a trial this one is inside passes on to that solve.
    fn read_in(
        &mut self,
        at: &ModelPath,
        trial: &mut Trial,
        path: &ModelPath,
    ) -> Result<Answered, Halt> {
        loop {
            match trial.reference.shared(path) {
                Err(Halt::Defer { path: deferred }) => self.answer_deferred(trial, deferred)?,
                Err(Halt::Reopened { opener, reached }) if opener == trial.reference.level() => {
                    return Err(Halt::Ring {
                        entered: at.clone(),
                        reached,
                    });
                }
                read => return read,
            }
        }
    }

    /// Answers here the solve at `deferred`, which `trial` deferred, and
    /// gives the trial that answer, at its level here.
    fn answer_deferred(&mut self, trial: &mut Trial, deferred: ModelPath) -> Result<(), Halt> {
        let before = self.paths_resolved();
        trial.deferrals.push(Deferral {
            path: deferred.clone(),
            answer: None,
        });
        let answered = self.shared(&deferred);
        trial.resolved_deferring += self.paths_resolved() - before;
        let answered = answered?;
        if let Some(deferral) = trial.deferrals.last_mut() {
            deferral.answer = Some(Expected::clone(&answered.expected));
        }
        trial.reference.answers.insert(deferred, Ok(answered));
        Ok(())
    }

    /// The solution at "solve": absent is its answer, and a failure makes
    /// it blocked by the solve. Then its part at the i64 "part" as
    /// `part_type`: past the end it is absent, and a part of the other type
    /// is a wrong type naming both.
    fn solved(
        &mut self,
        at: &ModelPath,
        decl: &Rc<Decl>,
        part_type: PartType,
    ) -> Result<Expect, Halt> {
        let solve = bare("solve");
        let parts = match typed_solution(self.read(at, decl, &solve)?) {
            Typed::Value(parts) => parts,
            Typed::Absent => return Ok(Expect::Absent),
            Typed::Failure(_) => {
                return Ok(Expect::Failure(Failure::BlockedBy {
                    at: solve.to_core(),
                }));
            }
        };
        let index = match typed_int(self.read_binding(at, decl, "part")?) {
            Typed::Value(index) => index,
            Typed::Absent => return Ok(Expect::Absent),
            Typed::Failure(failure) => return Ok(Expect::Failure(failure)),
        };
        let Some(part) = usize::try_from(index).ok().and_then(|at| parts.get(at)) else {
            return Ok(Expect::Absent);
        };
        let expected = match part_type {
            PartType::Int => type_name::<i64>(),
            PartType::Flag => type_name::<bool>(),
        };
        Ok(match (part_type, part_out(*part)) {
            (PartType::Int, value @ Out::Int(_)) | (PartType::Flag, value @ Out::Bool(_)) => {
                Expect::Value(value)
            }
            (_, found) => Expect::Failure(Failure::WrongType {
                expected,
                found: found.type_name(),
            }),
        })
    }

    /// Enters the child the run of the call at `call` declared `decl` at
    /// `path` in the memo of declarations, as a path resolved: a node, or
    /// the depth failure of a node too deep; at the level the run has
    /// reached. The first time, notes how far the call's work had reached.
    fn declare_child(&mut self, call: &ModelPath, path: &ModelPath, decl: Decl) {
        let declared = match self.too_deep(path) {
            Some(failure) => Declared::Settled(Expect::Failure(failure)),
            None => Declared::Node(Rc::new(decl)),
        };
        let level = self.reached();
        self.declared.insert(path.clone(), (declared, level));
        let reached = self.reached_by(call).len();
        self.declaring_runs
            .entry(path.clone())
            .or_insert_with(|| (call.clone(), reached));
    }
}

impl Trace for Reference {
    fn worked_out(&self) -> impl Iterator<Item = &ModelPath> {
        self.paths_answered().chain(self.dropped_calls())
    }

    fn places_reached(&self, path: &ModelPath) -> impl Iterator<Item = &ModelPath> {
        self.reached_by(path).iter().map(Reached::path)
    }

    fn read_through(&self, path: &ModelPath) -> impl Iterator<Item = &ModelPath> {
        self.read_through_by(path)
    }

    fn declaring_run(&self, path: &ModelPath) -> Option<(&ModelPath, usize)> {
        let (call, reached) = self.declaring_runs.get(path)?;
        Some((call, *reached))
    }
}

/// What a probe's read of `outcome` as an i64 gives: where the value read
/// is another probe's log, that log. A failure the node answered is that
/// failure, whatever it names.
fn sight(outcome: Expect) -> Sight {
    if let Expect::Value(Out::Log(log)) = outcome {
        return Sight::Log(log);
    }
    match typed_int(outcome) {
        Typed::Value(value) => Sight::Int(value),
        Typed::Absent => Sight::Absent,
        Typed::Failure(failure) => Sight::Failed(failure),
    }
}

/// A ref to the binding `name`, with no steps below it.
fn bare(name: &str) -> ModelRef {
    ModelRef {
        binding: name.to_owned(),
        steps: Vec::new(),
    }
}

/// The step and the argument of each child `site` declares, for the call
/// at `at` whose terms are `terms` and whose sum is `sum`.
fn site_children(
    site: &Site,
    terms: &[i64],
    sum: i64,
    at: &ModelPath,
) -> Result<Vec<(Step, i64)>, Invalid> {
    if !site.each {
        let argument = add(sum, site.offset, at)?;
        return Ok(vec![(call_step(&site.sites, None), argument)]);
    }
    Ok((0_u64..)
        .zip(terms)
        .map(|(index, term)| (call_step(&site.sites, Some(index)), *term))
        .collect())
}

/// `site`'s callee with `argument` bound at the site's argument, as a
/// constant.
fn given(site: &Site, argument: i64) -> Decl {
    let mut callee = site.callee.clone();
    let constant = Bind::Constant(Val::Int(argument));
    callee.bindings.insert(site.argument.clone(), constant);
    callee
}

/// The declaration a node of `kind` whose value is `out` gives the child
/// at `step`.
fn declares(kind: ToyKind, out: &Out, step: &Step) -> Option<Decl> {
    match (kind, out) {
        (ToyKind::Scope | ToyKind::Guard, Out::Members(members)) => members.get(step).cloned(),
        (ToyKind::Collection, Out::Elements { count, element }) => {
            match (step.space(), step.key()) {
                (Space::Default, StepKey::Index(index)) if index < count => Some(element.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

fn add(sum: i64, value: i64, at: &ModelPath) -> Result<i64, Invalid> {
    sum.checked_add(value)
        .ok_or_else(|| Invalid::Overflow { path: at.clone() })
}

/// The snapshot's setting of `limit`, if any.
///
/// # Panics
///
/// If the setting is not a bound, as the core refuses it.
fn setting(inputs: &Inputs, limit: Limit) -> Option<u64> {
    match inputs.get(&Key::Limit(limit))? {
        Val::Bound(bound) => Some(*bound),
        other => panic!("the limit setting {limit:?} must be a bound, and is {other:?}"),
    }
}

mod tests;
