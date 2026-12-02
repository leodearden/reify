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
//!
//! A guarded cell, a guard cell under an enclosing guard included, reads
//! its guards before anything else ([`guards::hold`]). A parameter given a
//! braces argument under a guard binds no unit: which unit it evaluates is
//! the guard's to say. It binds the guard's `k`, and reads that guard's
//! cell: true, it evaluates the argument; false, its own default, or it
//! has no value given; undefined, it is undefined of the guard's class;
//! failed, it is blocked by the guard. A cell with a unit reads no guard
//! `k`, so only a cell with none pays that read.

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref};
use reify_eval_source::Unit;
use reify_ir::Value;

use crate::adapter::drive::{self, Ended};
use crate::cause::Undefined;
use crate::cell_result::CellResult;
use crate::core_seam;
use crate::declarations::{
    ARGUMENT_GUARD, AT_ROOT, AtRoot, DEFAULT, GUARDED_ARGUMENT, INSTANCE, UNIT,
};
use crate::failure::InstanceFailure;
use crate::guards::{self, GuardReading};
use crate::kind_ids;
use crate::step_map;

pub(crate) struct CellKind;

impl Kind for CellKind {
    type Out = CellResult;
    const ID: KindId = kind_ids::CELL;
    const VERSION: u32 = 5;

    async fn run(cx: &Cx) -> Produced<CellResult> {
        if let Err(answered) = guards::hold(cx, Self::ID).await {
            return answered;
        }
        match core_seam::optional::<Unit, _>(cx, &Ref::binding(UNIT)).await {
            Ok(Some(unit)) => evaluated(cx, &unit).await,
            Ok(None) => {
                match core_seam::optional::<u64, _>(cx, &Ref::binding(ARGUMENT_GUARD)).await {
                    Ok(Some(k)) => under_argument_guard(cx, *k).await,
                    Ok(None) => no_value_given(cx).await,
                    Err(answered) => answered,
                }
            }
            Err(answered) => answered,
        }
    }

    fn content(out: &CellResult) -> Option<Hash128> {
        Some(out.content())
    }
}

/// The cell given an argument under the braces guard `k` of its instance:
/// the argument where the guard holds, else its own default.
///
/// # Panics
///
/// As [`guards::reading`] says.
async fn under_argument_guard(cx: &Cx, k: u64) -> Produced<CellResult> {
    let at = Ref::binding(INSTANCE).step(step_map::braces_guard(k));
    match guards::reading(&at, k, guards::read(cx, &at).await) {
        GuardReading::Holds => from_unit(cx, GUARDED_ARGUMENT).await,
        GuardReading::DoesNotHold => from_unit(cx, DEFAULT).await,
        GuardReading::Failed => core_seam::blocked_by(at),
        GuardReading::Undetermined(class) => core_seam::value(CellResult::new(
            Value::Undef,
            Undefined::read(vec![(at, class)]),
            &[],
        )),
    }
}

/// The cell evaluated from the unit its binding `unit` names, or, with
/// none bound, with no value given.
async fn from_unit(cx: &Cx, unit: &str) -> Produced<CellResult> {
    match core_seam::optional::<Unit, _>(cx, &Ref::binding(unit)).await {
        Ok(Some(unit)) => evaluated(cx, &unit).await,
        Ok(None) => no_value_given(cx).await,
        Err(answered) => answered,
    }
}

/// The cell with no value given, partial where its instance is a root.
async fn no_value_given(cx: &Cx) -> Produced<CellResult> {
    match core_seam::optional::<AtRoot, _>(cx, &Ref::binding(AT_ROOT)).await {
        Ok(at_root) => core_seam::value(CellResult::no_value_given(at_root.is_some())),
        Err(answered) => answered,
    }
}

async fn evaluated(cx: &Cx, unit: &Unit) -> Produced<CellResult> {
    match drive::run(cx, unit).await {
        Ended::Finished(end) => {
            core_seam::value(CellResult::new(end.value, end.undefined, &end.diagnostics))
        }
        Ended::Blocked(at) => core_seam::blocked_by(at),
        Ended::Unsupplied(unbuilt) => {
            core_seam::failed(kind_ids::CELL, &InstanceFailure::NotBuilt(unbuilt))
        }
    }
}
