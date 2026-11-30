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
//! braces argument under a guard then reads that guard's cell: true, it
//! evaluates the argument; false, its own default, or it has no value
//! given; undefined, it is undefined of the guard's class; failed, it is
//! blocked by the guard.

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref};
use reify_eval_source::Unit;
use reify_ir::Value;

use crate::adapter::drive::{self, Ended};
use crate::cause::{Class, Undefined};
use crate::cell_result::CellResult;
use crate::core_seam::{self, Answered};
use crate::declarations::{ARGUMENT_GUARD, AT_ROOT, AtRoot, DEFAULT, UNIT};
use crate::failure::InstanceFailure;
use crate::guards;
use crate::kind_ids;

pub(crate) struct CellKind;

impl Kind for CellKind {
    type Out = CellResult;
    const ID: KindId = kind_ids::CELL;
    const VERSION: u32 = 4;

    async fn run(cx: &Cx) -> Produced<CellResult> {
        if let Err(answered) = guards::hold(cx, Self::ID).await {
            return answered;
        }
        match argument_guard(cx).await {
            Ok(true) => from_unit(cx, UNIT).await,
            Ok(false) => from_unit(cx, DEFAULT).await,
            Err(answered) => answered,
        }
    }

    fn content(out: &CellResult) -> Option<Hash128> {
        Some(out.content())
    }
}

/// Whether the cell evaluates its argument: true where it is given none
/// under a guard, which binds no guard cell, so nothing is there; else
/// whether that guard holds. `Err` is what the body answers instead.
///
/// # Panics
///
/// If the guard is a defined value other than a `Bool`, an earlier stage's
/// fault, as [`guards::hold`] says.
async fn argument_guard(cx: &Cx) -> Result<bool, Produced<CellResult>> {
    let at = Ref::binding(ARGUMENT_GUARD);
    let answered = core_seam::read_cells(cx, std::slice::from_ref(&at))
        .await
        .pop()
        .expect("one read gives one answer");
    let class = match answered {
        Answered::Absent | Answered::Value(Value::Bool(true)) => return Ok(true),
        Answered::Value(Value::Bool(false)) => return Ok(false),
        Answered::Failed => return Err(core_seam::blocked_by(at)),
        Answered::Undefined(undefined) => undefined.class(),
        Answered::PresenceUndetermined(class) => class,
        Answered::Value(Value::Undef) => Class::Other,
        Answered::Value(other) => {
            panic!("a guard's unit is typed Bool, but it evaluated to {other:?}")
        }
        Answered::NotACell => panic!("a braces guard is declared a cell, but it is no cell"),
    };
    let undefined = Undefined::read(vec![(at, class)]);
    Err(core_seam::value(CellResult::new(
        Value::Undef,
        undefined,
        &[],
    )))
}

/// The cell evaluated from the unit its binding `unit` names, or, with
/// none bound, with no value given.
async fn from_unit(cx: &Cx, unit: &str) -> Produced<CellResult> {
    match core_seam::optional::<Unit, _>(cx, &Ref::binding(unit)).await {
        Ok(Some(unit)) => evaluated(cx, &unit).await,
        Ok(None) => match core_seam::optional::<AtRoot, _>(cx, &Ref::binding(AT_ROOT)).await {
            Ok(at_root) => core_seam::value(CellResult::no_value_given(at_root.is_some())),
            Err(answered) => answered,
        },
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
