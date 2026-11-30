//! What the host answers at a typed path, in this crate's own terms: no
//! engine type leaks into these.

use std::any::Any;

use reify_eval_core::{Erased, Value};

use crate::cause::Class;
use crate::cell_result::CellResult;
use crate::failure::InstanceFailure;
use crate::instance::PresentInstance;
use crate::verdict::{Verdict, VerdictState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostAnswer {
    Absent,
    /// An instance.
    Present,
    /// A cell's value.
    Value(reify_ir::Value),
    /// A constraint's verdict.
    Verdict(VerdictAnswer),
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerFailure {
    Cycle,
    /// A depth or children limit of the snapshot.
    Limit,
    /// What the node read failed.
    Blocked,
    /// This crate's own failure.
    Instance(InstanceFailure),
    /// Any other failure of the core's, as text: a fault, not an outcome a
    /// corpus row expects.
    Fault(String),
}

/// The answer a value gives.
pub(crate) fn of_value(value: &Erased) -> HostAnswer {
    let any: &dyn Any = value;
    if any.is::<PresentInstance>() {
        HostAnswer::Present
    } else if let Some(cell) = any.downcast_ref::<CellResult>() {
        HostAnswer::Value(cell.value.clone())
    } else if let Some(verdict) = any.downcast_ref::<Verdict>() {
        HostAnswer::Verdict(verdict_answer(verdict))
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
