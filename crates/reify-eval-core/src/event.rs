//! What the core tells the host, each tagged with the request it belongs to
//! and the snapshot that request was made on (contract 2.4).

use std::any::Any;
use std::sync::Arc;

use crate::answer::Answer;
use crate::core_id::CoreId;
use crate::outcome::{Erased, Outcome};
use crate::path::Path;
use crate::snapshot::SnapshotId;
use crate::step::Step;

/// Which request: the core that opened it, and its place among that
/// core's requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId {
    pub(crate) core: CoreId,
    pub(crate) serial: u64,
}

#[derive(Debug)]
pub enum Event {
    Answered {
        request: RequestId,
        snapshot: SnapshotId,
        path: Path,
        answer: Answer<Erased>,
    },
    /// A note a section sent while it ran, for a path the request needs.
    Progress {
        request: RequestId,
        snapshot: SnapshotId,
        path: Path,
        note: Arc<dyn Any + Send + Sync>,
    },
    /// In the debug mode, re-deriving the final answer just told to the
    /// request at `path` from the snapshot's index found otherwise:
    /// `rederived` says what. A disagreement is a fault in the core or in a
    /// kind's obligations (contract 4.4), never an answer: the answer told
    /// stands.
    Disagreed {
        request: RequestId,
        snapshot: SnapshotId,
        path: Path,
        rederived: Rederived,
    },
    /// The core ended the request: it is no longer live, and nothing more
    /// is told to it.
    Ended {
        request: RequestId,
        snapshot: SnapshotId,
        error: RequestError,
    },
}

/// What re-deriving a final answer from its snapshot's index found, where
/// it does not agree with the answer told.
#[derive(Debug, Clone)]
pub enum Rederived {
    /// Another outcome: the one the stored chain, or the node's
    /// declaration, gives.
    Outcome(Outcome<Erased>),
    /// The stored chain reads a path the index has not answered.
    Unanswered(Path),
    /// The stored chain reaches a key where nothing is filed.
    NothingFiled,
    /// A request stored on the chain declares the child at `step`
    /// otherwise than the chain before it, or that request itself, already
    /// declared it there: the chain is in conflict with itself and cannot
    /// be followed.
    ChildConflict { step: Step },
}

/// Why the core ended a request. The core ends a request only when its
/// paths budget runs out; a ring of waits, which would leave a request
/// waiting for ever, answers "cycle" at every node of it instead (contract
/// 7.7) and ends no request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// The request needed more paths resolved than its budget, `budget`,
    /// allows (contract 7.6). Nothing is stored for it: work only this
    /// request needed is dropped, and the answers it was told stay final.
    PathsBudgetExhausted { budget: u64 },
}
