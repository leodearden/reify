//! The cell kind (PRD 5.4 and 5.5): a parameter or a `let`, evaluated from
//! its unit of source in rounds. Each need of the rounds is answered by one
//! batched read of the cells it names; the body answers the value, with
//! why it is undefined where it is, blocked by the first failed read, or
//! this crate's failure naming what the unit asks that no kind evaluates
//! yet. A cell with no unit, a parameter with no default, has no value
//! given, and answers undefined.
//!
//! Such a cell reads the root marker, its dependency on whether its
//! instance is a root (PRD 5.4): no value given is partial at a root and
//! other below one. A sub's instance binds no marker, which is why the
//! two-places run leaves such a root out.

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref};
use reify_eval_source::Unit;

use crate::adapter::drive::{self, Ended};
use crate::cell_result::CellResult;
use crate::core_seam;
use crate::declarations::{AT_ROOT, AtRoot, UNIT};
use crate::failure::InstanceFailure;
use crate::kind_ids;

pub(crate) struct CellKind;

impl Kind for CellKind {
    type Out = CellResult;
    const ID: KindId = kind_ids::CELL;
    const VERSION: u32 = 2;

    async fn run(cx: &Cx) -> Produced<CellResult> {
        match core_seam::optional::<Unit, _>(cx, &Ref::binding(UNIT)).await {
            Ok(Some(unit)) => evaluated(cx, &unit).await,
            Ok(None) => match core_seam::optional::<AtRoot, _>(cx, &Ref::binding(AT_ROOT)).await {
                Ok(at_root) => core_seam::value(CellResult::no_value_given(at_root.is_some())),
                Err(answered) => answered,
            },
            Err(answered) => answered,
        }
    }

    fn content(out: &CellResult) -> Option<Hash128> {
        Some(out.content())
    }
}

async fn evaluated(cx: &Cx, unit: &Unit) -> Produced<CellResult> {
    match drive::run(cx, unit).await {
        Ended::Finished(evaluation) => core_seam::value(CellResult::new(
            evaluation.value,
            evaluation.undefined,
            &evaluation.diagnostics,
        )),
        Ended::Blocked(at) => core_seam::blocked_by(at),
        Ended::Unsupplied(unbuilt) => {
            core_seam::failed(kind_ids::CELL, &InstanceFailure::NotBuilt(unbuilt))
        }
    }
}
