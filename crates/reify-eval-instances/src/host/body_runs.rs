//! How many bodies each kind of this crate has run on a host's core, by the
//! kind's id text: what the two-places run measures (PRD 5.8; contract 5.3,
//! a node reused at a second place costs no body run).

use std::collections::BTreeMap;

// G-allow: the host's interface; its production caller is the session layer (#10551), and the corpus runner exercises it until then
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyRuns {
    by_kind: BTreeMap<&'static str, u64>,
}

impl BodyRuns {
    pub(crate) fn of(by_kind: impl IntoIterator<Item = (&'static str, u64)>) -> Self {
        Self {
            by_kind: by_kind.into_iter().collect(),
        }
    }

    /// The runs of each kind since `earlier` was counted.
    // G-allow: the host's interface; its production caller is the session layer (#10551), and the corpus runner exercises it until then
    pub fn since(&self, earlier: &BodyRuns) -> BodyRuns {
        Self::of(self.by_kind.iter().map(|(kind, runs)| {
            let before = earlier.by_kind.get(kind).copied().unwrap_or(0);
            (*kind, runs.saturating_sub(before))
        }))
    }

    /// The runs of every kind together.
    // G-allow: the host's interface; its production caller is the session layer (#10551), and the corpus runner exercises it until then
    pub fn total(&self) -> u64 {
        self.by_kind.values().sum()
    }
}
