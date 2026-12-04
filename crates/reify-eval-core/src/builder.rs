//! What a core is built with.

use crate::executor::Executor;
use crate::host::Core;
use crate::kind::Kind;
use crate::kinds::{DuplicateKind, Kinds};
use crate::store::Store;

#[derive(Default)]
pub struct Builder {
    kinds: Kinds,
    store: Store,
    rested_on_alternatives: Option<usize>,
    debug_mode: bool,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn kind<K: Kind>(mut self) -> Result<Self, DuplicateKind> {
        self.kinds.add::<K>()?;
        Ok(self)
    }

    /// The store the core starts with, holding results another core
    /// filed; empty unless given. Nothing is seeded into a core after it is
    /// built.
    pub fn on_store(mut self, store: Store) -> Self {
        self.store = store;
        self
    }

    /// How many alternative records of what a view-opener's trials rested
    /// on the store keeps for the same earlier reads (contract 6, 7.6): a
    /// record past `count` displaces the oldest, with its result, and with
    /// none kept no view-opener is filed. Unset, it keeps every one: the
    /// bound a host applies is the host's, never the core's.
    pub fn rested_on_alternatives(mut self, count: usize) -> Self {
        self.rested_on_alternatives = Some(count);
        self
    }

    /// Builds the core in the debug mode (contract 4.4, PRD 5.5 check 3):
    /// every final answer it tells is re-derived from its snapshot's index,
    /// by following the store from the node's recipe, and one that does not
    /// agree is told as `Event::Disagreed` after it. Off unless asked for; it
    /// moves no counter but `Counters::answers_rederived`.
    pub fn debug_mode(mut self) -> Self {
        self.debug_mode = true;
        self
    }

    pub fn build(self) -> Core {
        let executor = Executor::new(
            self.kinds,
            self.store,
            self.rested_on_alternatives,
            self.debug_mode,
        );
        Core::new(executor)
    }
}
