//! The one rule every guarded member follows (PRD 5.4): before anything
//! else, it reads its guards, outermost first, one at a time, and stops at
//! the first that does not hold. A false guard makes the member absent, an
//! undefined one leaves its presence undetermined of the guard's class, and
//! a failed one blocks it (D13 item 17). Reading one guard per request
//! keeps an inner guard unread under a false outer one.

use reify_eval_core::{Cx, KindId, Produced, Ref, Value};

use crate::cause::Class;
use crate::core_seam::{self, Answered};
use crate::declarations::{DECLARER, GUARDS};
use crate::presence::PresenceUndetermined;
use crate::step_map;

/// Whether the member whose kind is `kind` is present under the guards its
/// declaration binds; none bound, it is. `Err` is what the body answers
/// instead.
///
/// # Panics
///
/// If a guard is a defined value other than a `Bool`: the second output
/// types a guard's unit `Bool`, so that is an earlier stage's fault.
pub(crate) async fn hold<T: Value>(cx: &Cx, kind: KindId) -> Result<(), Produced<T>> {
    let Some(guards) = core_seam::optional::<Vec<u64>, T>(cx, &Ref::binding(GUARDS)).await? else {
        return Ok(());
    };
    for k in guards.iter() {
        let at = Ref::binding(DECLARER).step(step_map::guard(*k));
        let answered = core_seam::read_cells(cx, std::slice::from_ref(&at))
            .await
            .pop()
            .expect("one read gives one answer");
        let class = match answered {
            Answered::Value(reify_ir::Value::Bool(true)) => continue,
            Answered::Value(reify_ir::Value::Bool(false)) | Answered::Absent => {
                return Err(core_seam::absent());
            }
            Answered::Failed => return Err(core_seam::blocked_by(at)),
            Answered::Undefined(undefined) => undefined.class(),
            Answered::PresenceUndetermined(class) => class,
            Answered::Value(reify_ir::Value::Undef) => Class::Other,
            Answered::Value(other) => {
                panic!("a guard's unit is typed Bool, but it evaluated to {other:?}")
            }
            Answered::NotACell => panic!("a guard is declared a cell, but {at:?} is no cell"),
        };
        let undetermined = PresenceUndetermined { guard: at, class };
        return Err(core_seam::presence_undetermined(kind, &undetermined));
    }
    Ok(())
}
