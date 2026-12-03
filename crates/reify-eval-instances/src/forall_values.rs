//! The forall-values kind (PRD 5.4): a forall block over a range of `Int`
//! or a list of values gives one verdict per value, each its own constraint,
//! about that value, at the value's position below the block, and declares
//! its `summary`, which reads them as constraints. A guarded block reads its
//! guards first ([`guards::hold`]). It then evaluates the unit of what it
//! ranges over in rounds, as the constraint kind evaluates its unit: an
//! undefined range leaves the block's presence undetermined, naming that
//! unit, and a failed read blocks it. A range is held by its two ends, never
//! as a list, and its steps are yielded without being built, so the core's
//! limit on children reads them only to one past the setting.

use reify_core::PathElement;
use reify_eval_core::{Cx, Declaration, Hash128, Kind, KindId, Produced, Ref, Step};
use reify_eval_source::Unit;
use reify_ir::Value;

use crate::adapter::drive::{self, Ended};
use crate::cause::Undefined;
use crate::cell_result::CellResult;
use crate::content::content_of;
use crate::core_seam;
use crate::declarations::{self, SummaryReads, VALUES};
use crate::failure::InstanceFailure;
use crate::guards;
use crate::kind_ids;
use crate::presence::PresenceUndetermined;
use crate::step_map;

pub(crate) struct ForallValuesKind;

/// The values a forall block ranges over, the value at position `p` being
/// the one its constraint at `element(p)` is about.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum BlockValues {
    /// The integers from `first` to `last`, both included; never empty.
    Range { first: i64, last: i64 },
    /// A list's values, in order. A range with no values is held as an
    /// empty list.
    List(Vec<CellResult>),
}

impl BlockValues {
    /// The values the range from `lower` to `upper`, each end included or
    /// not as written, holds.
    fn range(lower: i64, lower_inclusive: bool, upper: i64, upper_inclusive: bool) -> Self {
        let first = i128::from(lower) + i128::from(!lower_inclusive);
        let last = i128::from(upper) - i128::from(!upper_inclusive);
        if last < first {
            return BlockValues::List(Vec::new());
        }
        let end = |at: i128| i64::try_from(at).expect("an end of a non-empty range lies within it");
        BlockValues::Range {
            first: end(first),
            last: end(last),
        }
    }

    /// The values of `items`: a defined item as it is, an undefined one as
    /// an operation that had no value, since the list gives no cause of its
    /// own for one item.
    fn list(items: &[Value]) -> Self {
        BlockValues::List(
            items
                .iter()
                .map(|item| {
                    let undefined = item.is_undef().then(Undefined::operation);
                    CellResult::new(item.clone(), undefined, &[])
                })
                .collect(),
        )
    }

    /// The position of the last value; none where there is no value.
    fn last_position(&self) -> Option<u64> {
        match self {
            BlockValues::Range { first, last } => Some(last.abs_diff(*first)),
            BlockValues::List(values) => (values.len() as u64).checked_sub(1),
        }
    }

    /// The value at `position`; none past the last.
    fn at(&self, position: u64) -> Option<CellResult> {
        match self {
            BlockValues::Range { first, last } => {
                let value = first.checked_add_unsigned(position)?;
                (value <= *last).then(|| CellResult::new(Value::Int(value), None, &[]))
            }
            BlockValues::List(values) => usize::try_from(position)
                .ok()
                .and_then(|position| values.get(position))
                .cloned(),
        }
    }

    /// The step of each value, yielded in order without being built up
    /// front.
    fn steps(&self) -> impl Iterator<Item = Step> + '_ {
        self.last_position()
            .into_iter()
            .flat_map(|last| 0..=last)
            .map(|position| step_map::element(&PathElement::Index(position)))
    }

    fn content(&self) -> Hash128 {
        match self {
            BlockValues::Range { first, last } => content_of(&(0u8, first, last)),
            BlockValues::List(values) => {
                let contents: Vec<Hash128> = values.iter().map(CellResult::content).collect();
                content_of(&(1u8, contents))
            }
        }
    }
}

impl Kind for ForallValuesKind {
    type Out = BlockValues;
    const ID: KindId = kind_ids::FORALL_VALUES;
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<BlockValues> {
        if let Err(answered) = guards::hold(cx, Self::ID).await {
            return answered;
        }
        let at = Ref::binding(VALUES);
        let unit = match core_seam::need::<Unit, _>(cx, &at).await {
            Ok(unit) => unit,
            Err(answered) => return answered,
        };
        match drive::run(cx, &unit).await {
            Ended::Finished(end) => {
                match end.value {
                    Value::Range {
                        lower: Some(lower),
                        upper: Some(upper),
                        lower_inclusive,
                        upper_inclusive,
                    } => match (*lower, *upper) {
                        (Value::Int(lower), Value::Int(upper)) => core_seam::value(
                            BlockValues::range(lower, lower_inclusive, upper, upper_inclusive),
                        ),
                        ends => panic!(
                            "a forall block's range unit is built only for two `Int` bounds, \
                         and gave the ends {ends:?}"
                        ),
                    },
                    Value::List(items) => core_seam::value(BlockValues::list(&items)),
                    Value::Undef => {
                        let undefined = end.undefined.expect("an undefined unit end has its cause");
                        let undetermined = PresenceUndetermined {
                            undefined_at: at,
                            class: undefined.class(),
                        };
                        core_seam::presence_undetermined(Self::ID, &undetermined)
                    }
                    other => panic!(
                        "a forall block's range unit is built only for a range of `Int` or a list, \
                     and gave {other:?}"
                    ),
                }
            }
            Ended::Blocked(at) => core_seam::blocked_by(at),
            Ended::Unsupplied(unbuilt) => {
                core_seam::failed(Self::ID, &InstanceFailure::NotBuilt(unbuilt))
            }
        }
    }

    fn content(out: &BlockValues) -> Option<Hash128> {
        Some(out.content())
    }

    fn declares(out: &BlockValues, step: &Step) -> Option<Declaration> {
        if *step == step_map::summary() {
            return Some(declarations::summary(&SummaryReads {
                constraints: out.steps().collect(),
                ..SummaryReads::default()
            }));
        }
        let PathElement::Index(position) = step_map::element_of(step)? else {
            return None;
        };
        out.at(position)
            .map(|value| declarations::value_constraint(&value))
    }

    fn steps(out: &BlockValues) -> impl Iterator<Item = Step> {
        out.steps().chain([step_map::summary()])
    }
}

#[cfg(test)]
mod tests {
    use reify_core::PathElement;
    use reify_eval_core::{Kind, Step};
    use reify_ir::Value;

    use super::{BlockValues, ForallValuesKind};
    use crate::cause::Undefined;
    use crate::cell_result::CellResult;
    use crate::declarations::{self, SummaryReads};
    use crate::step_map;
    use crate::test_support::declared_steps;

    fn at(position: u64) -> Step {
        step_map::element(&PathElement::Index(position))
    }

    fn int(value: i64) -> CellResult {
        CellResult::new(Value::Int(value), None, &[])
    }

    #[test]
    fn a_range_declares_one_constraint_per_value_then_its_summary() {
        let block = BlockValues::range(3, true, 5, true);
        assert_eq!(
            declared_steps::<ForallValuesKind>(&block),
            [at(0), at(1), at(2), step_map::summary()]
        );
        assert_eq!(
            ForallValuesKind::declares(&block, &at(2)),
            Some(declarations::value_constraint(&int(5)))
        );
        assert!(ForallValuesKind::declares(&block, &at(3)).is_none());
        assert_eq!(
            ForallValuesKind::declares(&block, &step_map::summary()),
            Some(declarations::summary(&SummaryReads {
                constraints: vec![at(0), at(1), at(2)],
                ..SummaryReads::default()
            }))
        );
    }

    #[test]
    fn an_exclusive_end_leaves_its_value_out_and_an_empty_range_holds_none() {
        let upper_excluded = BlockValues::range(0, true, 2, false);
        assert_eq!(
            declared_steps::<ForallValuesKind>(&upper_excluded),
            [at(0), at(1), step_map::summary()]
        );
        assert_eq!(BlockValues::range(0, false, 2, true).at(0), Some(int(1)));
        let empty = BlockValues::range(2, true, 1, true);
        assert_eq!(empty, BlockValues::List(Vec::new()));
        assert_eq!(
            declared_steps::<ForallValuesKind>(&empty),
            [step_map::summary()]
        );
    }

    #[test]
    fn the_widest_range_is_held_by_its_ends() {
        let widest = BlockValues::range(i64::MIN, true, i64::MAX, true);
        assert_eq!(widest.last_position(), Some(u64::MAX));
        assert_eq!(widest.at(u64::MAX), Some(int(i64::MAX)));
        assert_eq!(
            BlockValues::range(i64::MAX, false, i64::MAX, true),
            BlockValues::List(Vec::new())
        );
    }

    #[test]
    fn a_list_holds_each_value_and_an_undefined_one_as_an_operation_with_none() {
        let block = BlockValues::list(&[Value::Int(7), Value::Undef]);
        assert_eq!(
            declared_steps::<ForallValuesKind>(&block),
            [at(0), at(1), step_map::summary()]
        );
        assert_eq!(block.at(0), Some(int(7)));
        assert_eq!(
            block.at(1),
            Some(CellResult::new(
                Value::Undef,
                Some(Undefined::operation()),
                &[]
            ))
        );
        assert_eq!(block.at(2), None);
    }

    #[test]
    fn two_value_constraints_whose_values_differ_are_different_declarations() {
        assert_ne!(
            declarations::value_constraint(&int(1)),
            declarations::value_constraint(&int(2))
        );
    }
}
