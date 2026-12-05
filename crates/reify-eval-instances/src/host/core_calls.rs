//! The seam between the host and the core's host interface (PRD 5.1 rule
//! 8): the only file that calls it, and the only one that matches the
//! core's `Answer` and `Failure`, so a core task adding a variant edits this
//! file and `core_seam` only.
//!
//! What each helper promises:
//! - `new`: a core built with every kind of this crate;
//! - `snapshot`: the snapshot of the inputs given;
//! - `edit`: the snapshot made from `previous` by `changes` (contract 2.4),
//!   each `Some` set and each `None` removed; it is of `previous`'s core,
//!   and `previous` is unchanged and still answers;
//! - `answer`: the answer at one path, in a request of its own, run to idle
//!   and ended;
//! - `body_runs`: the core's count of body runs so far of each kind `new`
//!   registers, through the one `Registered::kind` call that adds it; a
//!   later kind leaf adds its kind with one more
//!   `.and_then(Registered::kind::<NewKind>)`.
//!
//! The claim of determinism: the same snapshot answers the same path alike,
//! whatever was asked before.

use reify_eval_core::{
    Answer, Budget, Builder, Core, Demand, DuplicateKind, Erased, Event, Failure, Input, InputKey,
    Kind, KindId, Outcome, Path, Snapshot,
};

use crate::arguments_verdict::ArgumentsVerdictKind;
use crate::as_value::AsValueKind;
use crate::cell::CellKind;
use crate::collection::CollectionKind;
use crate::constraint::ConstraintKind;
use crate::definition_table::DefinitionTableKind;
use crate::failure::InstanceFailure;
use crate::forall_block::ForallBlockKind;
use crate::forall_values::ForallValuesKind;
use crate::host::answer::{self, AnswerFailure, HostAnswer};
use crate::host::body_runs::BodyRuns;
use crate::instance::InstanceKind;
use crate::member_table::MemberTableKind;
use crate::member_values::MemberValuesKind;
use crate::presence::PresenceUndetermined;
use crate::summary::SummaryKind;
use crate::unsupplied::UnsuppliedKind;

pub(crate) struct OnCore {
    core: Core,
    /// The kinds the core was built with.
    kinds: Vec<KindId>,
}

/// A core's builder and the id of each kind added to it, so a kind
/// registered is a kind counted.
#[derive(Default)]
struct Registered {
    builder: Builder,
    kinds: Vec<KindId>,
}

impl Registered {
    fn kind<K: Kind>(self) -> Result<Self, DuplicateKind> {
        let mut kinds = self.kinds;
        kinds.push(K::ID);
        Ok(Self {
            builder: self.builder.kind::<K>()?,
            kinds,
        })
    }
}

impl OnCore {
    pub(crate) fn new() -> Self {
        let registered = Registered::default()
            .kind::<ArgumentsVerdictKind>()
            .and_then(Registered::kind::<AsValueKind>)
            .and_then(Registered::kind::<CellKind>)
            .and_then(Registered::kind::<CollectionKind>)
            .and_then(Registered::kind::<ConstraintKind>)
            .and_then(Registered::kind::<DefinitionTableKind>)
            .and_then(Registered::kind::<ForallBlockKind>)
            .and_then(Registered::kind::<ForallValuesKind>)
            .and_then(Registered::kind::<InstanceKind>)
            .and_then(Registered::kind::<MemberTableKind>)
            .and_then(Registered::kind::<MemberValuesKind>)
            .and_then(Registered::kind::<SummaryKind>)
            .and_then(Registered::kind::<UnsuppliedKind>)
            .expect("this crate's kind ids are distinct");
        Self {
            core: registered.builder.build(),
            kinds: registered.kinds,
        }
    }

    pub(crate) fn snapshot(&mut self, inputs: Vec<(InputKey, Input)>) -> Snapshot {
        self.core.snapshot(inputs)
    }

    pub(crate) fn body_runs(&self) -> BodyRuns {
        let counters = self.core.counters();
        BodyRuns::of(
            self.kinds
                .iter()
                .map(|kind| (kind.0, counters.body_runs(*kind))),
        )
    }

    /// # Panics
    ///
    /// If the idle core gave no answer at `path`, which contract 2.5 rules
    /// out.
    pub(crate) fn answer(&mut self, snapshot: &Snapshot, path: Path) -> HostAnswer {
        let request = self
            .core
            .evaluate(snapshot, Demand::of([path.clone()]), Budget::unlimited());
        self.core.run();
        let answer = self
            .core
            .take_events()
            .into_iter()
            .find_map(|event| match event {
                Event::Answered {
                    request: to,
                    path: at,
                    answer,
                    ..
                } if to == request.id() && at == path => Some(answer),
                _ => None,
            });
        self.core.end(request);
        let answer = answer.unwrap_or_else(|| panic!("the idle core gave no answer at {path:?}"));
        host_answer(answer)
    }
}

pub(crate) fn edit(previous: &Snapshot, changes: Vec<(InputKey, Option<Input>)>) -> Snapshot {
    previous.edit(changes)
}

fn host_answer(answer: Answer<Erased>) -> HostAnswer {
    match answer {
        Answer::Final(Outcome::Value(value)) => answer::of_value(&*value),
        Answer::Final(Outcome::Absent) => HostAnswer::Absent,
        Answer::Final(Outcome::Failure(failure)) => HostAnswer::Failed(answer_failure(failure)),
        Answer::Pending(failure) => HostAnswer::Pending(format!("{failure:?}")),
    }
}

fn answer_failure(failure: Failure) -> AnswerFailure {
    match &failure {
        Failure::Cycle => AnswerFailure::Cycle,
        Failure::TooDeep { .. } | Failure::TooManyChildren { .. } => AnswerFailure::Limit,
        Failure::BlockedBy { .. } => AnswerFailure::Blocked,
        Failure::Described { description, .. } => {
            if let Some(instance) = description.read::<InstanceFailure>() {
                AnswerFailure::Instance(instance.clone())
            } else if let Some(undetermined) = description.read::<PresenceUndetermined>() {
                AnswerFailure::PresenceUndetermined(undetermined.class)
            } else {
                AnswerFailure::Fault(format!("{failure:?}"))
            }
        }
        Failure::WrongType { .. }
        | Failure::TwoRequestsAtOnce
        | Failure::OfKind { .. }
        | Failure::ConflictingChild { .. }
        | Failure::NotSupposable { .. }
        | Failure::ReadOutsideView => AnswerFailure::Fault(format!("{failure:?}")),
    }
}
