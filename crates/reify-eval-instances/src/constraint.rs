//! The constraint kind (PRD 5.4 and 5.5): a constraint's Bool unit,
//! evaluated in rounds as a cell's is, answers a verdict about what it
//! read; blocked by the first failed read, or this crate's failure naming
//! what the unit asks that no kind evaluates yet. A guarded constraint
//! reads its guards first ([`guards::hold`]).

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref};
use reify_eval_source::Unit;

use crate::adapter::drive::{self, Ended};
use crate::core_seam;
use crate::declarations::UNIT;
use crate::failure::InstanceFailure;
use crate::guards;
use crate::kind_ids;
use crate::verdict::Verdict;

pub(crate) struct ConstraintKind;

impl Kind for ConstraintKind {
    type Out = Verdict;
    const ID: KindId = kind_ids::CONSTRAINT;
    const VERSION: u32 = 2;

    async fn run(cx: &Cx) -> Produced<Verdict> {
        if let Err(answered) = guards::hold(cx, Self::ID).await {
            return answered;
        }
        let unit = match core_seam::need::<Unit, _>(cx, &Ref::binding(UNIT)).await {
            Ok(unit) => unit,
            Err(answered) => return answered,
        };
        match drive::run(cx, &unit).await {
            Ended::Finished(end) => {
                core_seam::value(Verdict::of(&end.value, end.undefined, end.read))
            }
            Ended::Blocked(at) => core_seam::blocked_by(at),
            Ended::Unsupplied(unbuilt) => {
                core_seam::failed(kind_ids::CONSTRAINT, &InstanceFailure::NotBuilt(unbuilt))
            }
        }
    }

    fn content(out: &Verdict) -> Option<Hash128> {
        Some(out.content())
    }
}
