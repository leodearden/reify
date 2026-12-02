//! A running body and what it was started with.

use std::collections::BTreeMap;
use std::mem;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use crate::cancel::Cancel;
use crate::content::Content;
use crate::cx::Cx;
use crate::declaration::Declaration;
use crate::declared_children::{ChildSteps, DeclaredChildren};
use crate::dependence::Dependence;
use crate::erased_kind::{Body, ErasedKind};
use crate::index::{Declared, Index, NodeKey, Place, StateId};
use crate::job::Product;
use crate::key::Chain;
use crate::mailbox::{Mailbox, Posted, Reply};
use crate::outcome::Erased;
use crate::produced::Produced;
use crate::record::Answers;
use crate::rested_on::Recording;

/// What a finished body leaves for its node's answer.
pub(crate) struct Finished {
    pub declaration: Arc<Declaration>,
    /// The keys its reads took it through.
    pub chain: Chain,
    /// The steps of the children its run declared.
    pub children: ChildSteps,
    /// The level of the deepest substitution its answer depended on.
    pub dependence: Dependence,
    /// Whether its run opened a view.
    pub opened_view: bool,
    /// What the trials of its views rested on.
    pub recording: Recording<NodeKey>,
    /// What its answer read in its own state, in order: its own
    /// declaration, then what its reads named.
    pub reads: Vec<(Place, Content)>,
    /// Whether its path is a child a running body declared, or under one.
    pub under_declared_child: bool,
}

pub(crate) struct Task {
    declaration: Arc<Declaration>,
    /// The level of the deepest substitution its answer depends on so far:
    /// its declaration's, or that of an answer a read of its own returned.
    dependence: Dependence,
    /// The state of each view its run opened, by ordinal, once its first
    /// read opened it.
    views: BTreeMap<u32, StateId>,
    /// The keys its reads have taken it through, from its recipe's key.
    chain: Chain,
    /// The children its answered reads declared.
    children: DeclaredChildren,
    /// What the trials of its views have rested on so far.
    recording: Recording<NodeKey>,
    /// What it has read in its own state so far, in order, from its own
    /// declaration.
    reads: Vec<(Place, Content)>,
    under_declared_child: bool,
    mailbox: Arc<Mailbox>,
    cancel: Cancel,
    /// The section the body waits on, if it waits on one.
    section: Option<u64>,
    /// Whether the body is queued to be polled. A ready-queue entry for a
    /// task that is not owed a poll is stale: left by a dropped task whose
    /// successor has the same key.
    owed_poll: bool,
    body: Body,
}

impl Task {
    /// Starts the body of `kind` for a node `declared` so.
    pub fn start(kind: &dyn ErasedKind, declared: Declared) -> Self {
        let Declared {
            declaration,
            dependence,
            read,
            under_declared_child,
        } = declared;
        let mailbox = Arc::new(Mailbox::new());
        let cancel = Cancel::default();
        let body = kind.start(Cx::new(Arc::clone(&mailbox), cancel.clone()));
        Self {
            declaration,
            dependence,
            views: BTreeMap::new(),
            chain: Chain::new(kind.recipe()),
            children: DeclaredChildren::default(),
            recording: Recording::default(),
            reads: vec![(Place::OwnDeclaration, read)],
            under_declared_child,
            mailbox,
            cancel,
            section: None,
            owed_poll: false,
            body,
        }
    }

    pub fn declaration(&self) -> &Arc<Declaration> {
        &self.declaration
    }

    /// The children its answered reads declared.
    pub fn children(&self) -> &DeclaredChildren {
        &self.children
    }

    /// The level of the deepest substitution its answer depends on so far.
    pub fn dependence(&self) -> Dependence {
        self.dependence
    }

    /// The state of the view its run opened as `ordinal`, if a read has
    /// opened it.
    pub fn view(&self, ordinal: u32) -> Option<StateId> {
        self.views.get(&ordinal).copied()
    }

    /// Records that `state` is the view its run opened as `ordinal`.
    pub fn opened(&mut self, ordinal: u32, state: StateId) {
        self.views.insert(ordinal, state);
    }

    /// Whether its run has opened a view, by `Cx::suppose`, whether or not
    /// it has read through it yet.
    pub fn has_opened_view(&self) -> bool {
        self.mailbox.has_opened_view()
    }

    /// The states of the views its run opened that are still open.
    pub fn views(&self) -> impl Iterator<Item = StateId> + '_ {
        self.views.values().copied()
    }

    /// The states of the views whose handles its body has dropped since it
    /// was last asked, which are no longer its open views. A view dropped
    /// before any read through it opened it has no state.
    pub fn take_dropped_views(&mut self) -> Vec<StateId> {
        let dropped = self.mailbox.take_dropped_views();
        dropped
            .into_iter()
            .filter_map(|ordinal| self.views.remove(&ordinal))
            .collect()
    }

    /// What the trials of its views have rested on so far.
    pub fn recording(&mut self) -> &mut Recording<NodeKey> {
        &mut self.recording
    }

    /// The flag a section this body starts reads as `cancelled`.
    pub fn cancel_flag(&self) -> Cancel {
        self.cancel.clone()
    }

    /// Runs the body until it finishes or is suspended. Nothing wakes a
    /// body: the core queues it again when its reply is in the mailbox.
    pub fn poll(&mut self) -> Poll<Produced<Erased>> {
        self.body
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    }

    /// What the body asked for when it was last suspended.
    pub fn take_posted(&self) -> Posted {
        self.mailbox.take_posted()
    }

    /// Replies to its read, which its chain and its reads record, with the
    /// children it declared; its answer depends from then on on each
    /// substitution any answer did. A read through a view it opened is replied to with what
    /// depended on that view's substitution, which its own answer does not
    /// depend on: its run is in the state that opened the view. Each item
    /// of such a read that did not depend on it is what the trials rested
    /// on, and one read through a passed binding cannot be recorded. `own`
    /// is the index of its own state.
    pub fn answer_read(&mut self, mut answers: Answers, own: &Index) {
        if let Some(substitution) = answers.through_view() {
            for item in answers.items() {
                if !item.through.is_empty() {
                    self.recording.refuse();
                }
                if let (Some(read), false) = (item.read, item.depended) {
                    self.recording.rested_on(read.clone(), item.content);
                }
            }
            let (wanted, contents) = (answers.wanted(), answers.contents());
            self.chain.read_through_view(substitution, wanted, contents);
            self.mailbox.reply(Reply::Viewed(answers.into_viewed()));
            return;
        }
        self.dependence = self.dependence.max(answers.dependence());
        answers.record_children(&mut self.children);
        self.reads.extend(answers.places(own));
        self.chain
            .read(Arc::clone(answers.wanted()), answers.contents());
        self.mailbox.reply(Reply::Outcomes(answers.into_outcomes()));
    }

    pub fn begin_section(&mut self, serial: u64) {
        self.section = Some(serial);
    }

    /// Gives the body what its section returned; it no longer waits.
    pub fn resume(&mut self, product: Product) {
        self.section = None;
        self.mailbox.reply(Reply::Product(product));
    }

    pub fn waits_on(&self, serial: u64) -> bool {
        self.section == Some(serial)
    }

    /// Marks the body as owed a poll: `false` if it already was, so that it
    /// is queued once.
    pub fn owe_poll(&mut self) -> bool {
        !mem::replace(&mut self.owed_poll, true)
    }

    /// Whether the body is owed a poll, which from then on it is not.
    pub fn take_poll(&mut self) -> bool {
        mem::take(&mut self.owed_poll)
    }

    /// Drops the task, so that a panic while dropping what its body holds
    /// cannot escape the core.
    pub fn discard(self) {
        let _ = catch_unwind(AssertUnwindSafe(move || drop(self)));
    }

    /// Discards the finished body, keeping what it was started with, the
    /// chain its reads took it through, the steps of the children they
    /// declared, the level of the deepest substitution its answer depended
    /// on, whether its run opened a view and what it read.
    pub fn finish(self) -> Finished {
        let Self {
            declaration,
            dependence,
            chain,
            children,
            recording,
            reads,
            under_declared_child,
            mailbox,
            body,
            ..
        } = self;
        let opened_view = mailbox.has_opened_view();
        let _ = catch_unwind(AssertUnwindSafe(move || drop((body, mailbox))));
        Finished {
            declaration,
            chain,
            children: children.into_steps(),
            dependence,
            opened_view,
            recording,
            reads,
            under_declared_child,
        }
    }

    /// Tells the section the body waits on, if any, that nobody wants the
    /// node any more, then discards the task.
    pub fn abandon(self) {
        self.cancel.set();
        self.discard();
    }
}
