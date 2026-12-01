//! A collection's elements (PRD 5.4): what the collection kind answers, and
//! what a forall block ranges over. A list's elements are its positions,
//! as many as its count; a keyed collection's are its keys, in source
//! order, each with the arguments its entry's braces write. Each element
//! is an instance of the collection's element definition, declared at its
//! element step.
//!
//! It imports no kind, so a forall block reads a collection's elements
//! without importing the collection kind.

use reify_core::{DefinitionName, PathElement, PathKey};
use reify_eval_core::{Declaration, Step};

use crate::declarations;
use crate::step_map;
use crate::written_arguments::WrittenArguments;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Elements {
    pub(crate) definition: DefinitionName,
    pub(crate) by: ElementsBy,
}

/// Which elements a collection has.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum ElementsBy {
    /// The positions from 0 up to this count.
    Positions(u64),
    /// These keys, in source order, each with its entry's arguments.
    Keys(Vec<(PathKey, WrittenArguments)>),
}

impl Elements {
    /// The step of each element, yielded in order without being built up
    /// front.
    pub(crate) fn steps(&self) -> Box<dyn Iterator<Item = Step> + '_> {
        match &self.by {
            ElementsBy::Positions(count) => Box::new(
                (0..*count).map(|position| step_map::element(&PathElement::Index(position))),
            ),
            ElementsBy::Keys(entries) => Box::new(
                entries
                    .iter()
                    .map(|(key, _)| step_map::element(&PathElement::Key(key.clone()))),
            ),
        }
    }

    /// The instance at the element step `step`; none where `step` is no
    /// element of these.
    pub(crate) fn declaration(&self, step: &Step) -> Option<Declaration> {
        match (&self.by, step_map::element_of(step)?) {
            (ElementsBy::Positions(count), PathElement::Index(position)) if position < *count => {
                Some(declarations::element(&self.definition, None))
            }
            (ElementsBy::Keys(entries), PathElement::Key(key)) => entries
                .iter()
                .find(|(written, _)| *written == key)
                .map(|(_, arguments)| declarations::element(&self.definition, Some(arguments))),
            _ => None,
        }
    }
}
