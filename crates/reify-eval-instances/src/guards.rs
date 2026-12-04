//! The one rule every guarded member follows (PRD 5.4): before anything
//! else, it reads its guards, outermost first, one at a time, and stops at
//! the first that does not hold. A false guard makes the member absent, an
//! undefined one leaves its presence undetermined of the guard's class, and
//! a failed one blocks it (D13 item 17). Reading one guard per request
//! keeps an inner guard unread under a false outer one.
//!
//! A member's guards are bound as the steps of their cells, of the instance
//! that declares the member: a guard written in the definition's text at
//! `/guard[k]`, one written in a sub's braces at `/braces/guard[k]`. So one
//! rule serves both, and nothing here tells them apart.
//!
//! A guard cell is declared wherever it is read: a member's guards under
//! exactly the enclosing guards already read true, and a braces guard for
//! each argument or member written under one. So a guard cell that answers
//! absent, or is no cell, means the numbering is broken, and the reader
//! panics rather than read a guard as holding or not.

use reify_eval_core::{Cx, KindId, Produced, Ref, Step, Value};

use crate::cause::Class;
use crate::core_seam::{self, Answered};
use crate::declarations::{DECLARER, GUARDS};
use crate::presence::PresenceUndetermined;
use crate::step_map;

/// What one guard cell's answer says of what it guards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GuardReading {
    Holds,
    DoesNotHold,
    /// The guard is undefined, of this class.
    Undetermined(Class),
    Failed,
}

/// What the guard cell at `at`, the guard `k`, answering `answered` says.
///
/// # Panics
///
/// If the cell is absent or no cell, which a declared guard never is, or if
/// it is a defined value other than a `Bool`: the second output types a
/// guard's unit `Bool`. Each is an earlier stage's fault.
pub(crate) fn reading(at: &Ref, k: u64, answered: Answered) -> GuardReading {
    match answered {
        Answered::Value(reify_ir::Value::Bool(true)) => GuardReading::Holds,
        Answered::Value(reify_ir::Value::Bool(false)) => GuardReading::DoesNotHold,
        Answered::Failed => GuardReading::Failed,
        Answered::Undefined(undefined) => GuardReading::Undetermined(undefined.class()),
        Answered::PresenceUndetermined(class) => GuardReading::Undetermined(class),
        Answered::Value(reify_ir::Value::Undef) => GuardReading::Undetermined(Class::Other),
        Answered::Value(other) => {
            panic!("the guard {k} at {at:?} is typed Bool, but it evaluated to {other:?}")
        }
        Answered::Absent => {
            panic!("the guard {k} at {at:?} is declared wherever it is read, but it is absent")
        }
        Answered::NotACell => panic!("the guard {k} at {at:?} is declared a cell, but it is none"),
    }
}

/// The answer of the guard cell at `at`, read alone.
pub(crate) async fn read(cx: &Cx, at: &Ref) -> Answered {
    core_seam::read_cells(cx, std::slice::from_ref(at))
        .await
        .pop()
        .expect("one read gives one answer")
}

/// Whether the member whose kind is `kind` is present under the guards its
/// declaration binds; none bound, it is. `Err` is what the body answers
/// instead.
///
/// # Panics
///
/// As [`reading`] says.
pub(crate) async fn hold<T: Value>(cx: &Cx, kind: KindId) -> Result<(), Produced<T>> {
    let Some(guards) = core_seam::optional::<Vec<Step>, T>(cx, &Ref::binding(GUARDS)).await? else {
        return Ok(());
    };
    for guard in guards.iter() {
        let k = step_map::guard_index(guard)
            .or_else(|| step_map::braces_guard_index(guard))
            .expect("a member's guards are bound as guard steps");
        let at = Ref::binding(DECLARER).step(guard.clone());
        let class = match reading(&at, k, read(cx, &at).await) {
            GuardReading::Holds => continue,
            GuardReading::DoesNotHold => return Err(core_seam::absent()),
            GuardReading::Failed => return Err(core_seam::blocked_by(at)),
            GuardReading::Undetermined(class) => class,
        };
        let undetermined = PresenceUndetermined {
            undefined_at: at,
            class,
        };
        return Err(core_seam::presence_undetermined(kind, &undetermined));
    }
    Ok(())
}
