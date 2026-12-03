//! What a run of the sequences reached: the shapes of design and event
//! the census counts, and the final answers checked, so a test can show a
//! run is not vacuous (PRD 12.1 rule 9).

use std::collections::BTreeMap;

/// Declares `Shape` and `Shape::ALL` from one list, so every shape the
/// enum names is one the census looks for.
macro_rules! shapes {
    ($($(#[$doc:meta])* $shape:ident,)*) => {
        /// A shape of design or event a run reached, counted to show the run
        /// is not vacuous (PRD 12.1 rule 9).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        pub enum Shape {
            $($(#[$doc])* $shape,)*
        }

        impl Shape {
            /// Every shape, in the order declared.
            pub const ALL: &'static [Shape] = &[$(Shape::$shape),*];
        }
    };
}

shapes! {
    /// A cell's value.
    CellValue,
    ScopeValue,
    GuardValue,
    /// A guard answering absent because its condition reads false.
    GuardAbsentOnFalse,
    /// A path below a guard that answers absent.
    UnderAbsentGuard,
    CollectionValue,
    /// A node a collection declares at an index.
    CollectionElement,
    /// An index at or past a collection's count, answering absent.
    IndexPastCount,
    /// The value of a cell that picks an element.
    PickerValue,
    /// A failure naming the type read and the type found.
    WrongType,
    /// A cell answering its own failure: its divisor reads zero.
    DivisionByZero,
    /// A cell blocked by the failure at a ref it read.
    BlockedBy,
    /// "cycle" at a path where a node is declared: a node on a ring of
    /// waits, or one that answers what it read there.
    Cycle,
    /// "cycle" at a path with no declaration of its own: one whose
    /// declaration waited on a ring.
    CycleThroughStructure,
    /// A node deeper than the depth setting, or a path below one.
    TooDeep,
    /// A node declaring more children than the children-per-node setting,
    /// or a path below one.
    TooManyChildren,
    /// A cell blocked by a ref whose answer is a limit failure.
    BlockedByLimit,
    /// A box a shape made on the toy kernel.
    BoxValue,
    /// The volume a measure read from the toy kernel.
    MeasureValue,
    /// A call's value.
    CallValue,
    /// An answer at a path a call's run declared.
    BodyDeclaredChild,
    /// A child a call's run declared at a step whose chain holds an
    /// iteration link.
    ChildDeclaredInLoop,
    /// A child a call's run declared while its "when" reads true.
    ChildOnTakenBranch,
    /// A path at a call's site step answering absent because the call's
    /// "when" reads false.
    ChildOnUntakenBranch,
    /// An answer checked for a request left live after a Drive of no
    /// turns, told after a later event.
    LeftLiveAnswer,
    /// A Drive of no turns whose request is then ended.
    DriveZeroEnded,
    /// An Edit from a snapshot other than the latest.
    EditFromNonLatest,
    /// An Edit that sets or removes a limit setting.
    LimitEdited,
    /// A request given a budget, which the core ended when it ran out.
    EndedByBudget,
    /// A request given a budget, answered at every path it demanded.
    AnsweredWithinBudget,
    /// An answer the order check compared.
    OrderComparison,
    /// A solve's value: the first candidate whose constraints all held.
    SolveValue,
    /// A solve none of whose candidates held.
    SolveFoundNoCandidate,
    /// A solved node's value: its part of a solution.
    SolvedPart,
    /// A cell a trial of a solve answered.
    TrialReachedCell,
    /// A guard a trial of a solve answered.
    TrialReachedGuard,
    /// A collection a trial of a solve answered.
    TrialReachedCollection,
    /// A call a trial of a solve answered.
    TrialReachedCall,
    /// A guard path present in one trial of a solve and absent in another.
    TrialChangedGuard,
    /// A collection path whose count differs between two trials of a solve.
    TrialChangedCount,
    /// An edit after which a solve with the same reads before its view
    /// rested on a member whose content differs from the one it had in the
    /// snapshot edited from.
    RestedOnMemberChanged,
    /// An edit after which a solve's trials rested on the same members,
    /// with the same contents, as in the snapshot edited from.
    RestedOnUnchanged,
    /// An edit after which a member of what a solve's trials rested on in
    /// the snapshot edited from depends on a substituted place in the
    /// later trials.
    RestedOnMemberCameToDepend,
    /// An edit after which a solve with the same reads before its view
    /// answers otherwise, though the only members of what its trials
    /// rested on in the snapshot edited from whose contents changed are
    /// inputs read by no path that answered, only by calls a trial dropped:
    /// calls whose child a trial read with no read of the call itself, so
    /// the core drops each as it declares the child (contract 10). No
    /// member came to depend. A stored solve whose record held no dropped
    /// call's reads would be found after the edit, answering wrongly.
    RestedOnDroppedCallChangedAnswer,
    /// A solve answered with no Solve body started since a request was
    /// first opened on its snapshot: found in the store.
    SolveFoundInStore,
    /// A solve answered at a sibling instance of one whose solve an earlier
    /// request was told: the two places agree before their views, but the
    /// instances are declared otherwise, a trial reads a passed argument
    /// through the instance, and the answers differ. A record of the
    /// earlier solve would be found there wrongly if the declaration on the
    /// solve's path were not a member of what its trials rested on
    /// (contract 6).
    SolveAtSiblingDeclaredOtherwise,
    /// A solve answered inside a trial of another solve, whose answer
    /// depended on that trial's own supposition, and which ran trials of
    /// its own there: its view opened inside the trial's (contract 6, a
    /// view inside a view).
    InnerSolveFollowedOuterTrial,
    /// Two solves of one snapshot answering "cycle", a trial of each
    /// having deferred to the other: each waits on the other's running
    /// body (contract 7.7).
    MutuallyDependentSolves,
    /// A trial deferred a solve to the state its own solve runs in, which
    /// took in nothing that depended on the trial's supposition, and was
    /// given an answer that is not a failure.
    InnerSolveDeferred,
    /// The first request on a snapshot edited from one that a live request
    /// is on, where every live request there has been told an answer at
    /// each path it demanded, and the two snapshots hold equal limit
    /// settings: what the new snapshot inherits is taken then (contract
    /// 4.4).
    Inherited,
    /// After an `Inherited` request is answered in full, a node read by an
    /// answer demanded in both snapshots, which reads a changed input
    /// itself or through what it reads, answers the same in both: the
    /// change stops there, and what read it is confirmed without running.
    InheritedChangeStoppedAtUnchanged,
    /// After an `Inherited` request is answered in full, a node kept in the
    /// snapshot edited from, answered again in the new one, whose reads
    /// there omit a place it read before: a reader whose earlier read
    /// changed left a branch, which must not be brought up to date for it
    /// (PRD 13.1 point 1).
    InheritedReaderLeftBranch,
    /// After an `Inherited` request is answered in full, a node kept in the
    /// snapshot edited from and answered in the new one, answering alike in
    /// both, whose run declared a child in the earlier snapshot that it
    /// does not declare in the later one (contract 7.1, leaf μ₂).
    InheritedChildDisappeared,
    /// After an `Inherited` request is answered in full, a node kept in the
    /// snapshot edited from and answered in the new one, answering alike in
    /// both, whose run declares a child in the later snapshot that it did
    /// not declare in the earlier one (contract 7.1, leaf μ₂).
    InheritedChildAppeared,
    /// A final answer the debug mode re-derived from its snapshot's index
    /// (check 3 of PRD 5.5), so a run shows check 3 ran.
    AnswerRederived,
    /// A read through a probe's view of a declared node that did not depend
    /// on the view's own substitution.
    ViewReadDidNotDepend,
    /// A read through a probe's view of a child a call's run declared before
    /// the run first depended on the substitution, the call itself having
    /// depended.
    ViewReadChildDeclaredBeforeRunDepended,
    /// A read through a probe's view of a child a call's run declared once
    /// the call depended on the substitution, by its declaration or by what
    /// its run had reached.
    ViewReadChildDeclaredAfterRunDepended,
    /// A read through a probe's view answering a failure.
    ViewReadFailure,
    /// A read through a probe's view answering absent.
    ViewReadAbsent,
    /// A read through a probe's view of a node that read a passed binding
    /// and depended on the substitution, though its declaration did not.
    ViewReadArgumentOnTrial,
    /// A read through a probe's view of an opener its trial deferred to the
    /// state the probe runs in, answered with no failure.
    ViewReadDeferredOpener,
    /// A read through the view of a probe that ran trials inside another
    /// probe's trial, which depended on the outer substitution and not on
    /// the inner probe's own.
    NestedViewReadDependedOnlyOnOuter,
    /// A read through the view of a probe that ran trials inside another
    /// probe's trial, which depended on the inner probe's own substitution.
    NestedViewReadDependedOnOwn,
}

/// What a run reached.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    /// Final answers checked, by snapshot index.
    checked: BTreeMap<usize, u64>,
    shapes: BTreeMap<Shape, u64>,
    /// Distinct paths of a snapshot answered.
    answered: u64,
}

impl Reach {
    /// Counts `shape` reached once.
    pub fn reached(&mut self, shape: Shape) {
        self.reached_times(shape, 1);
    }

    /// Counts `shape` reached `times` times.
    pub fn reached_times(&mut self, shape: Shape, times: u64) {
        *self.shapes.entry(shape).or_default() += times;
    }

    /// Counts a final answer checked on snapshot `snapshot`.
    pub fn answer_checked(&mut self, snapshot: usize) {
        *self.checked.entry(snapshot).or_default() += 1;
    }

    /// Counts a distinct path of a snapshot answered.
    pub fn path_answered(&mut self) {
        self.answered += 1;
    }

    /// How many final answers were checked on snapshot `snapshot`.
    pub fn checked_on(&self, snapshot: usize) -> u64 {
        self.checked.get(&snapshot).copied().unwrap_or(0)
    }

    /// How many distinct paths of a snapshot were answered.
    pub fn answered(&self) -> u64 {
        self.answered
    }

    /// How many answers the order check compared.
    pub fn order_compared(&self) -> u64 {
        self.count(Shape::OrderComparison)
    }

    /// Adds what another run reached.
    pub fn add(&mut self, other: &Reach) {
        for (snapshot, checked) in &other.checked {
            *self.checked.entry(*snapshot).or_default() += checked;
        }
        for (shape, count) in &other.shapes {
            *self.shapes.entry(*shape).or_default() += count;
        }
        self.answered += other.answered;
    }

    /// The shapes never reached, in the order of `Shape::ALL`.
    pub fn missing(&self) -> Vec<Shape> {
        Shape::ALL
            .iter()
            .copied()
            .filter(|shape| self.count(*shape) == 0)
            .collect()
    }

    /// How often `shape` was reached.
    pub fn count(&self, shape: Shape) -> u64 {
        self.shapes.get(&shape).copied().unwrap_or(0)
    }
}
