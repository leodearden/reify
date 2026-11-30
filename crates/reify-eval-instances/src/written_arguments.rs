//! The arguments a sub's declarer wrote (PRD 5.4): the writer's definition,
//! and each argument's parameter, scope, guard and unit. The instance of
//! the sub holds them as a constant, so its cells follow its arguments.

use std::hash::{Hash, Hasher};

use reify_core::{DefinitionName, PathName};
use reify_eval_core::Hash128;
use reify_eval_source::{Argument, ArgumentScope, Guard, UnitId};

use crate::content::{content_of, hash_arguments};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WrittenArguments {
    writer: DefinitionName,
    arguments: Vec<Argument>,
}

/// What was written for one parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WrittenArgument {
    /// The unit `unit`, written in `written_in`.
    Unit {
        written_in: ArgumentScope,
        unit: UnitId,
    },
    /// A braces assignment of the unit `unit`, under the braces guard
    /// `guard`, which has a unit.
    Guarded { guard: Guard, unit: UnitId },
    /// Several arguments, any of them guarded: θ₂'s (#10648).
    SeveralGuarded,
    /// An argument the second output built no unit for, or whose guard it
    /// built none for.
    NoUnit,
}

impl WrittenArguments {
    pub(crate) fn new(writer: DefinitionName, arguments: Vec<Argument>) -> Self {
        Self { writer, arguments }
    }

    pub(crate) fn writer(&self) -> &DefinitionName {
        &self.writer
    }

    /// What was written for `parameter`: its last argument, unless there
    /// are several and any is guarded; none where no argument names it.
    pub(crate) fn for_parameter(&self, parameter: &PathName) -> Option<WrittenArgument> {
        let written: Vec<&Argument> = self
            .arguments
            .iter()
            .filter(|argument| argument.parameter == *parameter)
            .collect();
        let last = written.last()?;
        if written.len() > 1 && written.iter().any(|argument| argument.guard.is_some()) {
            return Some(WrittenArgument::SeveralGuarded);
        }
        Some(match (last.unit, last.guard) {
            (Some(unit), None) => WrittenArgument::Unit {
                written_in: last.written,
                unit,
            },
            (Some(unit), Some(guard)) if guard.unit.is_some() => {
                WrittenArgument::Guarded { guard, unit }
            }
            _ => WrittenArgument::NoUnit,
        })
    }

    /// The guard of each argument written under one, in written order: each
    /// a cell of the sub's instance at `/braces/guard[k]`.
    pub(crate) fn guards(&self) -> impl Iterator<Item = Guard> + '_ {
        self.arguments.iter().filter_map(|argument| argument.guard)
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
