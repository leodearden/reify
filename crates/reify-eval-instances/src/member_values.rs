//! The member-values kind (PRD 5.4): a list of the values of present
//! members, an instance's `children`, `members` or `descendants`, or a
//! collection's value or descendants. It is handed what it lists as a
//! constant ([`crate::member_lists`]), reads all of it in one batch, and
//! folds it in order. A failed read blocks the list; an absent member is
//! left out; a member that is undefined, or whose presence is undetermined,
//! makes the whole list undefined (design Part 5); every other value is one
//! element, or a list spliced in. Its result is a cell's, so whatever reads
//! a cell reads it.

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref};
use reify_ir::Value;

use crate::cause::{Class, Undefined};
use crate::cell_result::CellResult;
use crate::core_seam::{self, Answered};
use crate::declarations::{INSTANCE, LISTED};
use crate::kind_ids;
use crate::member_lists::{Listed, MemberValues};

pub(crate) struct MemberValuesKind;

impl Kind for MemberValuesKind {
    type Out = CellResult;
    const ID: KindId = kind_ids::MEMBER_VALUES;
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<CellResult> {
        let listed = match core_seam::need::<MemberValues, _>(cx, &Ref::binding(LISTED)).await {
            Ok(listed) => listed,
            Err(answered) => return answered,
        };
        let refs: Vec<Ref> = listed
            .0
            .iter()
            .map(|read| {
                let (Listed::Value(steps) | Listed::Splice(steps)) = read;
                steps
                    .iter()
                    .cloned()
                    .fold(Ref::binding(INSTANCE), Ref::step)
            })
            .collect();
        let answers = core_seam::read_cells(cx, &refs).await;
        if let Some((at, _)) = refs
            .iter()
            .zip(&answers)
            .find(|(_, answered)| **answered == Answered::Failed)
        {
            return core_seam::blocked_by(at.clone());
        }
        let mut values = Vec::new();
        let mut undefined: Vec<(Ref, Class)> = Vec::new();
        for ((read, at), answered) in listed.0.iter().zip(refs).zip(answers) {
            match answered {
                Answered::Absent => {}
                Answered::Value(Value::Undef) => undefined.push((at, Class::Other)),
                Answered::Undefined(cause) => undefined.push((at, cause.class())),
                Answered::PresenceUndetermined(class) => undefined.push((at, class)),
                Answered::Value(value) => match (read, value) {
                    (Listed::Value(_), value) => values.push(value),
                    (Listed::Splice(_), Value::List(spliced)) => values.extend(spliced),
                    (Listed::Splice(_), other) => {
                        panic!("a spliced read at {at:?} is a list, not {other:?}")
                    }
                },
                Answered::NotACell => panic!("a listed read at {at:?} is a cell, but it is none"),
                Answered::Failed => unreachable!("a failed read blocked the list above"),
            }
        }
        let result = match Undefined::read(undefined) {
            Some(cause) => CellResult::new(Value::Undef, Some(cause), &[]),
            None => CellResult::new(Value::List(values), None, &[]),
        };
        core_seam::value(result)
    }

    fn content(out: &CellResult) -> Option<Hash128> {
        Some(out.content())
    }
}
