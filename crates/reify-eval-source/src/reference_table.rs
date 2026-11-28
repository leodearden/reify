//! The table of what a unit reads: each reference its tree reads by a
//! unit-local id, where the reference's path starts, its steps typed against
//! the program's member tables, and what it reads at their end.
//!
//! These are this crate's own types, so that no expression-compiler type is
//! part of the second output.

use reify_core::{PathName, PathStep, ValueCellId};

/// The references one unit reads, in the order its compile minted them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReferenceTable {
    references: Vec<Reference>,
}

impl ReferenceTable {
    pub fn iter(&self) -> std::slice::Iter<'_, Reference> {
        self.references.iter()
    }

    /// The reference the unit's tree reads as `id`.
    pub fn get(&self, id: &ValueCellId) -> Option<&Reference> {
        self.references.iter().find(|reference| &reference.id == id)
    }

    pub fn len(&self) -> usize {
        self.references.len()
    }

    pub fn is_empty(&self) -> bool {
        self.references.is_empty()
    }
}

impl<'t> IntoIterator for &'t ReferenceTable {
    type Item = &'t Reference;
    type IntoIter = std::slice::Iter<'t, Reference>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// One thing a unit reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The id the unit's tree reads it as, local to the unit.
    pub id: ValueCellId,
    pub root: ReferenceRoot,
    pub steps: Vec<PathStep>,
    pub read: ReferenceRead,
}

/// Where a reference's steps start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferenceRoot {
    /// The instance the unit is about.
    Instance,
    /// The instance whose text wrote the sub's braces the unit is written in.
    Writer,
    /// A binder of the unit's own expression.
    Binder(ValueCellId),
}

/// What a reference reads at the end of its steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferenceRead {
    /// The value there.
    Value,
    /// Whether the thing there is present.
    Presence,
    /// A structural query of the instance there.
    Query(InstanceQuery),
    /// The unknown an `auto` argument for `parameter` stands for.
    ArgumentUnknown { parameter: PathName },
}

/// The structural queries an instance answers about its own members.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstanceQuery {
    Children,
    Members,
    Descendants,
}
