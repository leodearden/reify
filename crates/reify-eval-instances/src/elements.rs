//! A collection's elements (PRD 5.4): what the collection kind answers, and
//! what a forall block ranges over. A list's elements are its positions,
//! as many as its count; a keyed collection's are its keys, in source
//! order, each with what its entry's braces write: arguments, and members
//! besides, which its element declares below itself. Each element is an
//! instance of the collection's element definition, declared at its
//! element step.
//!
//! It imports no kind, so a forall block reads a collection's elements
//! without importing the collection kind.

use reify_core::{DefinitionName, PathElement};
use reify_eval_core::{Declaration, Step};

use crate::declarations::{self, WrittenEntry};
use crate::step_map;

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
    /// One per entry, in source order; built by [`ElementsBy::keys`] alone.
    Keys(KeyedEntries),
}

/// A keyed collection's entries, in source order, no two with one key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct KeyedEntries(Vec<WrittenEntry>);

impl ElementsBy {
    /// The elements of a keyed collection whose entries are `entries`.
    ///
    /// Panics, naming the key, if two entries have one key: the second
    /// output keeps only the first entry of a repeated key, so a repeat here
    /// would declare two elements at one step.
    pub(crate) fn keys(entries: Vec<WrittenEntry>) -> ElementsBy {
        let mut seen = std::collections::HashSet::new();
        for entry in &entries {
            assert!(
                seen.insert(&entry.key),
                "keyed collection has two entries with key {:?}",
                entry.key
            );
        }
        ElementsBy::Keys(KeyedEntries(entries))
    }
}

impl Elements {
    /// The step of each element, yielded in order without being built up
    /// front.
    pub(crate) fn steps(&self) -> Box<dyn Iterator<Item = Step> + '_> {
        match &self.by {
            ElementsBy::Positions(count) => Box::new(
                (0..*count).map(|position| step_map::element(&PathElement::Index(position))),
            ),
            ElementsBy::Keys(KeyedEntries(entries)) => Box::new(
                entries
                    .iter()
                    .map(|entry| step_map::element(&PathElement::Key(entry.key.clone()))),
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
            (ElementsBy::Keys(KeyedEntries(entries)), PathElement::Key(key)) => entries
                .iter()
                .find(|entry| entry.key == key)
                .map(|entry| declarations::element(&self.definition, Some(entry))),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use reify_core::{PathElement, PathKey};

    use super::{Elements, ElementsBy};
    use crate::declarations::WrittenEntry;
    use crate::step_map;
    use crate::test_support::in_entry;
    use crate::written_arguments::WrittenArguments;

    fn entry(key: &str) -> WrittenEntry {
        WrittenEntry {
            key: PathKey::new(key),
            arguments: WrittenArguments::new(in_entry("Manifold"), Vec::new()),
            braces: None,
        }
    }

    #[test]
    fn a_keyed_collections_elements_are_its_keys_in_source_order() {
        let elements = Elements {
            definition: in_entry("Vent"),
            by: ElementsBy::keys(vec![entry("exhaust"), entry("intake")]),
        };
        let keyed = |key: &str| step_map::element(&PathElement::Key(PathKey::new(key)));
        assert_eq!(
            elements.steps().collect::<Vec<_>>(),
            [keyed("exhaust"), keyed("intake")]
        );
    }

    #[test]
    #[should_panic(expected = "keyed collection has two entries with key PathKey(\"intake\")")]
    fn two_entries_with_one_key_are_refused_naming_the_key() {
        ElementsBy::keys(vec![entry("intake"), entry("exhaust"), entry("intake")]);
    }
}
