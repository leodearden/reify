//! What a constraint answers (PRD 5.4): satisfied, violated, or
//! undetermined with why, and the refs it is about, the core refs it read,
//! relative to its own bindings. No measured value and no diagnostics.

use reify_eval_core::{Hash128, Ref};
use reify_ir::Value;

use crate::cause::Undefined;
use crate::content::content_of;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Verdict {
    pub(crate) state: VerdictState,
    pub(crate) about: Vec<Ref>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum VerdictState {
    Satisfied,
    Violated,
    Undetermined(Undefined),
}

impl Verdict {
    /// The verdict of a Bool unit that evaluated to `value`, undefined as
    /// `undefined` says, having read `about`. The second output types a
    /// constraint's unit Bool, so any other defined value is an earlier
    /// stage's fault: it panics, which the core answers as a fault.
    pub(crate) fn of(value: &Value, undefined: Option<Undefined>, about: Vec<Ref>) -> Self {
        let state = match value {
            Value::Bool(true) => VerdictState::Satisfied,
            Value::Bool(false) => VerdictState::Violated,
            Value::Undef => VerdictState::Undetermined(
                undefined.expect("the rounds give why a value is undefined"),
            ),
            other => panic!("a constraint's unit is typed Bool, but it evaluated to {other:?}"),
        };
        Self { state, about }
    }

    pub(crate) fn content(&self) -> Hash128 {
        content_of(self)
    }
}
