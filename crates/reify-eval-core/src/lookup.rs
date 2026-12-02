//! A lookup (contract 4.2): a node in progress following the store from
//! its recipe's key through the contents of what each stored request
//! reads, until it reaches a result or a key where nothing is filed. A
//! stored request that declares children declares them again, at the
//! lookup's own path (contract 7.1). At the records of what a
//! view-opener's trials rested on (contract 6) it checks each in turn, in
//! a view of its own that supposes what the trials supposed, member by
//! member in the order they were first read.

use std::mem;
use std::sync::Arc;

use crate::content::Content;
use crate::declaration::Declaration;
use crate::declared_children::{DeclaredChildren, RunDeclarers};
use crate::dependence::Dependence;
use crate::index::{Declared, Entry, Index, Place, StateId};
use crate::key::Key;
use crate::outcome::{Erased, Outcome};
use crate::record::Answers;
use crate::rested_on::RestedOn;

pub(crate) struct Lookup {
    declared: Declared,
    /// The level of the deepest substitution the answer it finds depends
    /// on so far: its declaration's, or that of an answer a request it
    /// moved past read.
    dependence: Dependence,
    key: Key,
    /// The children the requests it moved past declared.
    children: DeclaredChildren,
    /// What the answer it finds read so far, in order: its own
    /// declaration, then what the requests it moved past read.
    reads: Vec<(Place, Content)>,
    /// Whether it is queued to be stepped; as a task's `owed_poll`.
    queued: bool,
    /// The check of the records filed where it stands, once it reaches
    /// them.
    check: Option<Check>,
}

/// A lookup's check of the records at the key `at`: the record it is
/// checking, how many of its members held, and the view it checks them
/// in, once open.
struct Check {
    at: Key,
    records: Vec<Arc<RestedOn>>,
    record: usize,
    held: usize,
    view: Option<StateId>,
}

/// What a check does next.
pub(crate) enum CheckStep {
    /// Open a view for this record, if it can apply.
    Open(Arc<RestedOn>),
    /// Answer the member of the record at this position in the view.
    Member(Arc<RestedOn>, usize, StateId),
    /// Every member held: the result is filed at the key.
    Held(Key),
    /// No record is left to check.
    Exhausted,
}

impl Lookup {
    /// A lookup for a node `declared` so, starting at `key`.
    pub fn new(declared: Declared, key: Key) -> Self {
        Self {
            dependence: declared.dependence,
            reads: vec![(Place::OwnDeclaration, declared.read)],
            declared,
            key,
            children: DeclaredChildren::default(),
            queued: false,
            check: None,
        }
    }

    pub fn declaration(&self) -> &Arc<Declaration> {
        &self.declared.declaration
    }

    /// The children the requests it moved past declared.
    pub fn children(&self) -> &DeclaredChildren {
        &self.children
    }

    /// The ancestors whose runs declared the way down to its node's path.
    pub fn run_declarers(&self) -> &RunDeclarers {
        &self.declared.run_declarers
    }

    /// The level of the deepest substitution the answer it finds depends
    /// on so far.
    pub fn dependence(&self) -> Dependence {
        self.dependence
    }

    /// Gives up the lookup, which found nothing to apply, leaving what the
    /// node was declared as for the body that runs in its place.
    pub fn miss(self) -> Declared {
        self.declared
    }

    /// Gives up the lookup, which found the result `outcome` of `content`:
    /// the node's final answer, with the node's declaration, the children
    /// it declared with theirs, the level of the deepest substitution the
    /// result depended on and what it read. Found after checking what a
    /// view-opener's trials rested on, it is a view-opener's answer.
    pub fn found(self, outcome: Outcome<Erased>, content: Content) -> Entry {
        let opened_view = self.is_checking();
        Entry {
            declaration: Some(self.declared.declaration),
            children_declared: self.children.into_record(),
            reads: self.reads.into(),
            opened_view,
            run_declarers: self.declared.run_declarers,
            ..Entry::settled(outcome, content, self.dependence)
        }
    }

    pub fn key(&self) -> Key {
        self.key
    }

    /// Moves on past the request stored at its key, given what it read in
    /// its own state, whose index is `own`.
    pub fn advance(&mut self, mut answers: Answers, own: &Index) {
        self.dependence = self.dependence.max(answers.dependence());
        answers.record_children(&mut self.children);
        self.reads.extend(answers.places(own));
        self.key = self.key.then(answers.wanted(), answers.contents());
    }

    /// Starts checking `records`, filed where it stands, oldest first.
    pub fn check(&mut self, records: Vec<Arc<RestedOn>>) {
        self.check = Some(Check {
            at: self.key,
            records,
            record: 0,
            held: 0,
            view: None,
        });
    }

    /// Whether it is checking records.
    pub fn is_checking(&self) -> bool {
        self.check.is_some()
    }

    /// What its check does next; none if it is not checking.
    pub fn check_step(&self) -> Option<CheckStep> {
        let check = self.check.as_ref()?;
        let Some(record) = check.records.get(check.record) else {
            return Some(CheckStep::Exhausted);
        };
        Some(match check.view {
            None => CheckStep::Open(Arc::clone(record)),
            Some(_) if check.held == record.members().len() => {
                CheckStep::Held(record.key_after(check.at))
            }
            Some(view) => CheckStep::Member(Arc::clone(record), check.held, view),
        })
    }

    /// Records that the view `view` checks the current record.
    pub fn opened_check(&mut self, view: StateId) {
        if let Some(check) = &mut self.check {
            check.view = Some(view);
        }
    }

    /// Records that the member it answered held.
    pub fn member_held(&mut self) {
        if let Some(check) = &mut self.check {
            check.held += 1;
        }
    }

    /// Moves on to the next record, the current one not applying, and
    /// gives up the view that checked it, to be closed.
    pub fn next_record(&mut self) -> Option<StateId> {
        let check = self.check.as_mut()?;
        check.record += 1;
        check.held = 0;
        check.view.take()
    }

    /// The view its check holds open, to be closed when it ends.
    pub fn check_view(&self) -> Option<StateId> {
        self.check.as_ref()?.view
    }

    /// Marks it queued: `false` if it already was.
    pub fn queue(&mut self) -> bool {
        !mem::replace(&mut self.queued, true)
    }

    /// Whether it was queued, which from then on it is not.
    pub fn take_queued(&mut self) -> bool {
        mem::take(&mut self.queued)
    }
}
