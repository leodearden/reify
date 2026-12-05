//! The children a run has declared (contract 7.1), by step. A step declared
//! again with an equal declaration names the same child, and with a
//! different one is a conflict. A node's answer records each child with its
//! declaration: that record is what the child reads as its own declaration
//! wherever the run that declared it is not running.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::declaration::Declaration;
use crate::path_table::PathId;
use crate::step::Step;

/// A run declaring a different declaration at `step` than it already
/// declared there.
pub(crate) struct Conflict {
    pub step: Step,
}

#[derive(Default)]
pub(crate) struct DeclaredChildren {
    by_step: BTreeMap<Step, Arc<Declaration>>,
}

impl DeclaredChildren {
    /// Whether `declaration` at `step` is a child these do not hold yet:
    /// `false` where they hold an equal one there, a conflict where they
    /// hold a different one.
    pub fn is_new(&self, step: &Step, declaration: &Declaration) -> Result<bool, Conflict> {
        match self.by_step.get(step) {
            None => Ok(true),
            Some(earlier) if **earlier == *declaration => Ok(false),
            Some(_) => Err(Conflict { step: step.clone() }),
        }
    }

    /// Holds the child `declaration` at `step` from now on, unless it is a
    /// conflict.
    pub fn declare(&mut self, step: &Step, declaration: &Arc<Declaration>) -> Result<(), Conflict> {
        if self.is_new(step, declaration)? {
            self.by_step.insert(step.clone(), Arc::clone(declaration));
        }
        Ok(())
    }

    /// Holds the children of `more` too, which were each checked against
    /// these and found no conflict.
    pub fn extend(&mut self, more: DeclaredChildren) {
        self.by_step.extend(more.by_step);
    }

    pub fn into_record(self) -> ChildDeclarations {
        ChildDeclarations(Arc::new(self.by_step))
    }
}

/// The children a run declared, each with its declaration, by step: what a
/// node's answer records of them.
#[derive(Clone)]
pub(crate) struct ChildDeclarations(Arc<BTreeMap<Step, Arc<Declaration>>>);

impl ChildDeclarations {
    pub fn none() -> Self {
        ChildDeclarations(Arc::default())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn contains(&self, step: &Step) -> bool {
        self.0.contains_key(step)
    }

    /// The declaration of the child declared at `step`, if any.
    pub fn at(&self, step: &Step) -> Option<&Arc<Declaration>> {
        self.0.get(step)
    }

    /// The steps at which these and `other` differ: declared by one only,
    /// or declared otherwise.
    pub fn differing_steps(&self, other: &ChildDeclarations) -> Vec<Step> {
        if Arc::ptr_eq(&self.0, &other.0) {
            return Vec::new();
        }
        let mine = self.0.keys().filter(|step| self.at(step) != other.at(step));
        let theirs = other.0.keys().filter(|step| !self.contains(step));
        mine.chain(theirs).cloned().collect()
    }
}

/// The ancestors of a path whose runs declared the next step down toward
/// it (contract 7.1): none for a root; for a child a run declared, those of
/// its declarer and the declarer; for any other path, those of its parent.
#[derive(Clone, Default)]
pub(crate) struct RunDeclarers(Arc<[PathId]>);

impl RunDeclarers {
    /// Those of a child declared by the run of `declarer`, whose own these
    /// are.
    pub fn with_declarer(&self, declarer: PathId) -> Self {
        RunDeclarers(self.0.iter().copied().chain([declarer]).collect())
    }

    pub fn contains(&self, path: PathId) -> bool {
        self.0.contains(&path)
    }
}
