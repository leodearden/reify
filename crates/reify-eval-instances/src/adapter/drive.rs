//! A unit driven to its end on the core (PRD 5.5): each need of its rounds
//! is answered by one batched read of the cells it names. The cell kind, the
//! constraint kind and the forall-values kind share it, and each decides
//! what its result is.

use reify_eval_core::{Cx, Ref};
use reify_eval_source::Unit;

use super::rounds::{Next, Rounds, UnitEnd};
use crate::core_seam;
use crate::failure::Unbuilt;

/// How a unit's rounds ended.
pub(crate) enum Ended {
    Finished(UnitEnd),
    /// Blocked by what it read at the ref, which failed.
    Blocked(Ref),
    /// The unit asks something no kind evaluates yet.
    Unsupplied(Unbuilt),
}

pub(crate) async fn run(cx: &Cx, unit: &Unit) -> Ended {
    let mut rounds = Rounds::new(unit);
    loop {
        match rounds.next() {
            Next::Need(need) => rounds.answer(core_seam::read_cells(cx, &need).await),
            Next::Finished(end) => return Ended::Finished(end),
            Next::Blocked(at) => return Ended::Blocked(at),
            Next::Unsupplied(unbuilt) => return Ended::Unsupplied(unbuilt),
        }
    }
}
