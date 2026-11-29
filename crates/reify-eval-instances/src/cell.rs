//! The cell kind (PRD 5.4 and 5.5): a parameter or a `let`, evaluated from
//! its unit of source in rounds. Each need of the rounds is answered by one
//! batched read of the cells it names; the body answers the value, blocked
//! by the first failed read, or this crate's failure naming what the unit
//! asks that no kind evaluates yet. A cell with no unit, a parameter with
//! no default, has no value given, and answers undefined.
//!
//! Such a cell reads the root marker and drops what it reads. The read is
//! its dependency on whether its instance is a root (PRD 5.4): η (#10646)
//! decides the class of that undefined from it, and until then the answer
//! is undefined either way. A sub's instance binds no marker, which is why
//! the two-places run leaves such a root out.

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref};
use reify_eval_source::Unit;
use reify_ir::Value;

use crate::adapter::{Next, Rounds};
use crate::cell_result::CellResult;
use crate::core_seam;
use crate::declarations::{AT_ROOT, AtRoot, UNIT};
use crate::failure::InstanceFailure;
use crate::kind_ids;

pub(crate) struct CellKind;

impl Kind for CellKind {
    type Out = CellResult;
    const ID: KindId = kind_ids::CELL;
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<CellResult> {
        match core_seam::optional::<Unit, _>(cx, &Ref::binding(UNIT)).await {
            Ok(Some(unit)) => evaluated(cx, &unit).await,
            Ok(None) => match core_seam::optional::<AtRoot, _>(cx, &Ref::binding(AT_ROOT)).await {
                Ok(_) => core_seam::value(CellResult::new(Value::Undef, &[])),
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
    let mut rounds = Rounds::new(unit);
    loop {
        match rounds.next() {
            Next::Need(need) => rounds.answer(core_seam::read_cells(cx, &need).await),
            Next::Finished(result) => return core_seam::value(result),
            Next::Blocked(at) => return core_seam::blocked_by(at),
            Next::Unsupplied(unbuilt) => {
                return core_seam::failed(kind_ids::CELL, &InstanceFailure::NotBuilt(unbuilt));
            }
        }
    }
}
