//! The arguments a sub's declarer wrote (PRD 5.4): the writer's definition,
//! and each argument's parameter, scope, guard and unit. The instance of
//! the sub holds them as a constant, so its cells follow its arguments.

use std::hash::{Hash, Hasher};

use reify_core::{DefinitionName, PathName};
use reify_eval_core::Hash128;
use reify_eval_source::{Argument, ArgumentScope, UnitId};

use crate::content::{content_of, hash_arguments};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WrittenArguments {
    writer: DefinitionName,
    arguments: Vec<Argument>,
}

/// What was written for one parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WrittenArgument {
    /// Under a guard, which no kind reads yet.
    Guarded,
    /// The unit `unit`, written in `written_in`.
    Unit {
        written_in: ArgumentScope,
        unit: UnitId,
    },
    /// An argument the second output built no unit for.
    NoUnit,
}

impl WrittenArguments {
    pub(crate) fn new(writer: DefinitionName, arguments: Vec<Argument>) -> Self {
        Self { writer, arguments }
    }

    pub(crate) fn writer(&self) -> &DefinitionName {
        &self.writer
    }

    /// What was written for `parameter`: guarded where any of its
    /// arguments is, else its last; none where no argument names it.
    pub(crate) fn for_parameter(&self, parameter: &PathName) -> Option<WrittenArgument> {
        let mut written = self
            .arguments
            .iter()
            .filter(|argument| argument.parameter == *parameter)
            .peekable();
        written.peek()?;
        let mut last = None;
        for argument in written {
            if argument.guard.is_some() {
                return Some(WrittenArgument::Guarded);
            }
            last = Some(argument);
        }
        let argument = last.expect("an argument names the parameter");
        Some(match argument.unit {
            Some(unit) => WrittenArgument::Unit {
                written_in: argument.written,
                unit,
            },
            None => WrittenArgument::NoUnit,
        })
    }

    /// Each parameter an argument is written for, once, in written order.
    pub(crate) fn parameters(&self) -> Vec<PathName> {
        let mut parameters: Vec<PathName> = Vec::new();
        for argument in &self.arguments {
            if !parameters.contains(&argument.parameter) {
                parameters.push(argument.parameter.clone());
            }
        }
        parameters
    }

    pub(crate) fn content(&self) -> Hash128 {
        content_of(self)
    }
}

impl Hash for WrittenArguments {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.writer.hash(state);
        hash_arguments(&self.arguments, state);
    }
}
