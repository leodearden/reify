//! What the host answers at a typed path, in this crate's own terms: no
//! engine type leaks into these.

use std::any::Any;

use reify_eval_core::{Erased, Value};

use crate::cause::Class;
use crate::cell_result::CellResult;
use crate::elements::Elements;
use crate::failure::InstanceFailure;
use crate::forall_block::BlockElements;
use crate::forall_values::BlockValues;
use crate::instance::PresentInstance;
use crate::summary_result::{Group, SummaryResult};
use crate::verdict::{Verdict, VerdictState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostAnswer {
    Absent,
    /// An instance, a collection of instances, or a forall block.
    Present,
    /// A cell's value.
    Value(reify_ir::Value),
    /// A verdict: a constraint's, or the built-in one on arguments.
    Verdict(VerdictAnswer),
    /// An instance's summary.
    Summary(SummaryAnswer),
    Failed(AnswerFailure),
    /// No answer follows from the inputs: a failure outside them, as text.
    Pending(String),
    /// A value of a type no answer classifies yet, by its type's name.
    Internal(&'static str),
}

/// A verdict's state, and when it is undetermined, the class of why. Its
/// refs are not here: an explanation by path is the session layer's
/// (#10551).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictAnswer {
    Satisfied,
    Violated,
    Undetermined(Class),
}

/// A summary's counts in each of its four groups. What is counted is not
/// here, for the same reason as a verdict's refs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SummaryAnswer {
    pub constraints: GroupCounts,
    /// Everything at or below a purpose instance.
    pub purposes: GroupCounts,
    /// The built-in verdicts on arguments.
    pub arguments: GroupCounts,
    /// The members that failed.
    pub members: GroupCounts,
}

/// What one group of a summary counts, the undetermined by class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupCounts {
    pub violated: u32,
    pub undetermined_partial: u32,
    pub undetermined_other: u32,
    pub failed: u32,
}

/// A summary's counts summed over its groups, the undetermined of both
/// classes together: what a summary expectation states (PRD 5.4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub violated: u32,
    pub undetermined: u32,
    pub failed: u32,
}

impl SummaryAnswer {
    /// The summary's counts, summed over the groups.
    // G-allow: an expectation's three counts (PRD 5.4); the corpus runner reads it, and the session layer's `check` (#10551) will
    pub fn totals(&self) -> Totals {
        [
            self.constraints,
            self.purposes,
            self.arguments,
            self.members,
        ]
        .iter()
        .fold(Totals::default(), |totals, group| Totals {
            violated: totals.violated + group.violated,
            undetermined: totals.undetermined
                + group.undetermined_partial
                + group.undetermined_other,
            failed: totals.failed + group.failed,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerFailure {
    Cycle,
    /// A depth or children limit of the snapshot.
    Limit,
    /// What the node read failed.
    Blocked,
    /// This crate's own failure.
    Instance(InstanceFailure),
    /// Whether the node is there is undetermined: a guard it is under is
    /// undefined, of this class.
    PresenceUndetermined(Class),
    /// Any other failure of the core's, as text: a fault, not an outcome a
    /// corpus row expects.
    Fault(String),
}

/// The answer a value gives.
pub(crate) fn of_value(value: &Erased) -> HostAnswer {
    let any: &dyn Any = value;
    if any.is::<PresentInstance>()
        || any.is::<Elements>()
        || any.is::<BlockElements>()
        || any.is::<BlockValues>()
    {
        HostAnswer::Present
    } else if let Some(cell) = any.downcast_ref::<CellResult>() {
        HostAnswer::Value(cell.value.clone())
    } else if let Some(verdict) = any.downcast_ref::<Verdict>() {
        HostAnswer::Verdict(verdict_answer(verdict))
    } else if let Some(summary) = any.downcast_ref::<SummaryResult>() {
        HostAnswer::Summary(summary_answer(summary))
    } else {
        HostAnswer::Internal(<Erased as Value>::type_name(value))
    }
}

fn verdict_answer(verdict: &Verdict) -> VerdictAnswer {
    match &verdict.state {
        VerdictState::Satisfied => VerdictAnswer::Satisfied,
        VerdictState::Violated => VerdictAnswer::Violated,
        VerdictState::Undetermined(undefined) => VerdictAnswer::Undetermined(undefined.class()),
    }
}

fn summary_answer(summary: &SummaryResult) -> SummaryAnswer {
    SummaryAnswer {
        constraints: group_counts(&summary.constraints),
        purposes: group_counts(&summary.purposes),
        arguments: group_counts(&summary.arguments),
        members: group_counts(&summary.members),
    }
}

fn group_counts(group: &Group) -> GroupCounts {
    let count = |n: usize| u32::try_from(n).expect("a summary counts fewer than u32::MAX entries");
    let of_class = |class| {
        count(
            group
                .undetermined
                .iter()
                .filter(|(_, of)| *of == class)
                .count(),
        )
    };
    GroupCounts {
        violated: count(group.violated.len()),
        undetermined_partial: of_class(Class::Partial),
        undetermined_other: of_class(Class::Other),
        failed: count(group.failed.len()),
    }
}
