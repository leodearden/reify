//! The host (PRD 5.1 layer 5): it loads the second output's definition list
//! into a snapshot and answers typed paths in this crate's own terms.

mod answer;
mod body_runs;
mod core_calls;
mod demand;
mod load;

use reify_core::{DefinitionName, InstancePath};
use reify_eval_core::Snapshot;
use reify_eval_source::DefinitionList;

pub use answer::{AnswerFailure, GroupCounts, HostAnswer, SummaryAnswer, Totals, VerdictAnswer};
pub use body_runs::BodyRuns;
pub use demand::DemandError;

use crate::member_kinds::MemberKinds;
use core_calls::OnCore;

pub struct Host {
    on_core: OnCore,
}

/// A loaded program. It belongs to the host that loaded it, and is answered
/// on that host only.
pub struct Loaded(Snapshot);

/// The limits a program is loaded under. By default nothing is bounded.
// G-allow: the host's interface; its production caller is the session layer (#10551), and the corpus runner exercises it until then
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settings {
    /// How many steps below its root a path may reach; a deeper one fails
    /// `limit`.
    pub path_depth: Option<u32>,
}

impl Host {
    // G-allow: the host's interface; its production caller is the session layer (#10551), and the corpus runner exercises it until then
    pub fn new() -> Self {
        Self {
            on_core: OnCore::new(),
        }
    }

    /// The program of `definitions`, its members evaluated by
    /// `member_kinds`, with an instance at each of `roots` it defines,
    /// under the limits of `settings`.
    // G-allow: the host's interface; its production caller is the session layer (#10551), and the corpus runner exercises it until then
    pub fn load(
        &mut self,
        definitions: &DefinitionList,
        member_kinds: &MemberKinds,
        roots: &[DefinitionName],
        settings: &Settings,
    ) -> Loaded {
        Loaded(
            self.on_core
                .snapshot(load::inputs(definitions, member_kinds, roots, settings)),
        )
    }

    /// How many bodies each kind has run on this host so far.
    // G-allow: a measurement of the host's core; read by scenario_h6, and by υ (#10664) and φ (#10665)
    pub fn body_runs(&self) -> BodyRuns {
        self.on_core.body_runs()
    }

    /// The answer at `path` of the program `loaded`.
    // G-allow: the host's interface; its production caller is the session layer (#10551), and the corpus runner exercises it until then
    pub fn answer(
        &mut self,
        loaded: &Loaded,
        path: &InstancePath,
    ) -> Result<HostAnswer, DemandError> {
        let at = demand::core_path(path)?;
        Ok(self.on_core.answer(&loaded.0, at))
    }
}

impl Default for Host {
    fn default() -> Self {
        Self::new()
    }
}
