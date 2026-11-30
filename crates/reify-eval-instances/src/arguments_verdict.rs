//! The built-in verdict on an instance's arguments (PRD 5.4): it reads the
//! cell of each parameter its declarer gave an argument, in one batch. It
//! is blocked by the first such cell that failed (decision B5); it is
//! undetermined by every argument whose value is undefined and is not the
//! literal `undef` (D13 item 3); else satisfied, as it is at a root, which
//! is given none. It never takes part in a solve (D13 item 4). An argument
//! to a member that is an instance answers this crate's failure naming an
//! instance read as a value, as a cell's read of one does.
//!
//! An argument given to a parameter that is absent is θ₁'s (#10647):
//! decision D10(a) makes the verdict violated. The one argument that finds
//! no parameter today names one its definition does not declare, which the
//! second output accepts and no ruling covers; it is counted here as a read
//! of nothing there, undefined of class other, and that is no rule.

use reify_core::PathName;
use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref};

use crate::cause::{Cause, Class, Undefined};
use crate::core_seam::{self, Answered};
use crate::declarations::{GIVEN, INSTANCE};
use crate::failure::{InstanceFailure, Unbuilt};
use crate::kind_ids;
use crate::step_map;
use crate::verdict::{Verdict, VerdictState};

pub(crate) struct ArgumentsVerdictKind;

impl Kind for ArgumentsVerdictKind {
    type Out = Verdict;
    const ID: KindId = kind_ids::ARGUMENTS_VERDICT;
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Verdict> {
        let given = match core_seam::need::<Vec<PathName>, _>(cx, &Ref::binding(GIVEN)).await {
            Ok(given) => given,
            Err(answered) => return answered,
        };
        let cells: Vec<Ref> = given
            .iter()
            .map(|parameter| Ref::binding(INSTANCE).step(step_map::member(parameter)))
            .collect();
        let answers = core_seam::read_cells(cx, &cells).await;
        let mut undetermined = Vec::new();
        for (at, answered) in cells.iter().zip(answers) {
            match answered {
                Answered::Failed => return core_seam::blocked_by(at.clone()),
                Answered::NotACell => {
                    return core_seam::failed(
                        kind_ids::ARGUMENTS_VERDICT,
                        &InstanceFailure::NotBuilt(Unbuilt::InstanceAsValue),
                    );
                }
                Answered::Undefined(undefined) if *undefined.cause() == Cause::LiteralUndef => {}
                Answered::Undefined(undefined) => {
                    undetermined.push((at.clone(), undefined.class()))
                }
                Answered::PresenceUndetermined(class) => undetermined.push((at.clone(), class)),
                Answered::Absent | Answered::Value(reify_ir::Value::Undef) => {
                    undetermined.push((at.clone(), Class::Other));
                }
                Answered::Value(_) => {}
            }
        }
        let state = match Undefined::read(undetermined) {
            Some(undefined) => VerdictState::Undetermined(undefined),
            None => VerdictState::Satisfied,
        };
        core_seam::value(Verdict {
            state,
            about: cells,
        })
    }

    fn content(out: &Verdict) -> Option<Hash128> {
        Some(out.content())
    }
}
