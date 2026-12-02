//! What the core counts, for tests to assert on in place of time.

use std::collections::BTreeMap;

use crate::kind_id::KindId;

#[derive(Debug, Default)]
pub struct Counters {
    body_runs: BTreeMap<KindId, u64>,
    sections: u64,
    paths_resolved: u64,
    store_lookups: u64,
    index_entries_touched: u64,
    answers_rederived: u64,
}

impl Counters {
    /// How many bodies of `kind` have been started.
    pub fn body_runs(&self, kind: KindId) -> u64 {
        self.body_runs.get(&kind).copied().unwrap_or(0)
    }

    /// How many sections have been started on a resource's thread.
    pub fn sections(&self) -> u64 {
        self.sections
    }

    /// How many times the core has worked out what a path is in a
    /// snapshot: a root from its snapshot input, any other path from its
    /// parent's final answer.
    pub fn paths_resolved(&self) -> u64 {
        self.paths_resolved
    }

    /// How many times the core has probed the store for what is filed at
    /// a key: each step of each lookup.
    pub fn store_lookups(&self) -> u64 {
        self.store_lookups
    }

    /// How many times the core has touched an entry of an index (contract
    /// 2.4, 11 G1): each answer filed in an index, fresh or answered again
    /// after an edit; each inherited entry a confirmation reads, once
    /// however that reading ends, among them each child whose declaration
    /// is compared and each reader looked at to decide whether an entry is
    /// re-checked; each inherited entry removed from its index before it
    /// was confirmed, whether passed over, left out of what a new snapshot
    /// inherits, or let go once nothing keeps it, as a demand is released
    /// or an answer filed again stops reading it; and each kept entry
    /// raised above an answer it read that was filed lying higher than it,
    /// which moves it in the order a confirmation takes entries in.
    /// Confirming an inherited entry files no new answer, so it counts only
    /// as the read. Telling a request an answer, and keeping count of what
    /// is kept and of who read what, touch no entry: an answer no longer
    /// kept stays in its index.
    pub fn index_entries_touched(&self) -> u64 {
        self.index_entries_touched
    }

    /// How many final answers the debug mode re-derived and gave a verdict
    /// on (`Builder::debug_mode`); none with it off. The re-derivation
    /// moves no other counter: it probes the store without counting a
    /// lookup.
    pub fn answers_rederived(&self) -> u64 {
        self.answers_rederived
    }

    pub(crate) fn count_body_run(&mut self, kind: KindId) {
        *self.body_runs.entry(kind).or_default() += 1;
    }

    pub(crate) fn count_section(&mut self) {
        self.sections += 1;
    }

    pub(crate) fn count_path_resolved(&mut self) {
        self.paths_resolved += 1;
    }

    pub(crate) fn count_store_lookup(&mut self) {
        self.store_lookups += 1;
    }

    pub(crate) fn count_index_entry_touched(&mut self) {
        self.count_index_entries_touched(1);
    }

    pub(crate) fn count_index_entries_touched(&mut self, count: u64) {
        self.index_entries_touched += count;
    }

    pub(crate) fn count_answer_rederived(&mut self) {
        self.answers_rederived += 1;
    }
}
