//! The collection kind (PRD 5.4): a list or keyed collection answers its
//! elements, each an instance of its element definition, and declares its
//! `summary`, which reads them as instances. A guarded collection reads its
//! guards first ([`guards::hold`]), so under a false guard it is absent, not
//! empty.
//!
//! A keyed collection has one element per entry its declaration binds. A
//! list collection has as many as its count cell says: an undefined count
//! leaves the collection's presence undetermined, naming the count cell; a
//! count whose presence is undetermined does the same; an absent count,
//! whose count constraint's guard is false, fails `count-not-given`; a
//! negative one fails `count-negative`; and a failed one blocks the
//! collection.

use reify_core::{DefinitionName, PathKey};
use reify_eval_core::{Cx, Declaration, Hash128, Kind, KindId, Produced, Ref, Step};

use crate::cause::Class;
use crate::content::content_of;
use crate::core_seam::{self, Answered};
use crate::declarations::{self, COUNT, DEFINITION, KEYS, SummaryReads};
use crate::elements::{Elements, ElementsBy};
use crate::failure::{CountFailure, InstanceFailure};
use crate::guards;
use crate::kind_ids;
use crate::presence::PresenceUndetermined;
use crate::step_map;
use crate::written_arguments::WrittenArguments;

pub(crate) struct CollectionKind;

impl Kind for CollectionKind {
    type Out = Elements;
    const ID: KindId = kind_ids::COLLECTION;
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Elements> {
        match elements(cx).await {
            Ok(elements) => core_seam::value(elements),
            Err(answered) => answered,
        }
    }

    fn content(out: &Elements) -> Option<Hash128> {
        Some(content_of(out))
    }

    fn declares(out: &Elements, step: &Step) -> Option<Declaration> {
        if *step == step_map::summary() {
            return Some(declarations::summary(&SummaryReads {
                instances: out.steps(),
                ..SummaryReads::default()
            }));
        }
        out.declaration(step)
    }

    fn steps(out: &Elements) -> impl Iterator<Item = Step> {
        out.steps().into_iter().chain([step_map::summary()])
    }
}

/// The elements of the collection the body reads, or what it answers
/// instead.
async fn elements(cx: &Cx) -> Result<Elements, Produced<Elements>> {
    guards::hold(cx, CollectionKind::ID).await?;
    let definition = core_seam::need::<DefinitionName, _>(cx, &Ref::binding(DEFINITION)).await?;
    let keys =
        core_seam::optional::<Vec<(PathKey, WrittenArguments)>, _>(cx, &Ref::binding(KEYS)).await?;
    let by = match keys {
        Some(entries) => ElementsBy::Keys(entries.to_vec()),
        None => ElementsBy::Positions(positions(cx).await?),
    };
    Ok(Elements {
        definition: (*definition).clone(),
        by,
    })
}

/// How many elements the list collection the body reads has: its count
/// cell's value, or what the collection answers instead.
///
/// # Panics
///
/// If the count cell is no cell, which an instance never declares it, or
/// if it is a defined value other than an `Int`: the second output types a
/// count's unit `Int`. Each is an earlier stage's fault.
async fn positions(cx: &Cx) -> Result<u64, Produced<Elements>> {
    let at = Ref::binding(COUNT);
    let answered = core_seam::read_cells(cx, std::slice::from_ref(&at))
        .await
        .pop()
        .expect("one read gives one answer");
    let undetermined = |class: Class| {
        let undetermined = PresenceUndetermined {
            undefined_at: at.clone(),
            class,
        };
        core_seam::presence_undetermined(CollectionKind::ID, &undetermined)
    };
    let failed = |failure: CountFailure| {
        core_seam::failed(CollectionKind::ID, &InstanceFailure::Count(failure))
    };
    match answered {
        Answered::Value(reify_ir::Value::Int(count)) => {
            u64::try_from(count).map_err(|_| failed(CountFailure::Negative))
        }
        Answered::Value(reify_ir::Value::Undef) => Err(undetermined(Class::Other)),
        Answered::Undefined(undefined) => Err(undetermined(undefined.class())),
        Answered::PresenceUndetermined(class) => Err(undetermined(class)),
        Answered::Absent => Err(failed(CountFailure::NotGiven)),
        Answered::Failed => Err(core_seam::blocked_by(at)),
        Answered::Value(other) => {
            panic!("the count at {at:?} is typed Int, but it evaluated to {other:?}")
        }
        Answered::NotACell => panic!("the count at {at:?} is declared a cell, but it is none"),
    }
}

#[cfg(test)]
mod tests {
    use reify_core::{PathElement, PathKey, PathName};
    use reify_eval_core::{Kind, Step};
    use reify_eval_source::{Argument, ArgumentScope};

    use super::CollectionKind;
    use crate::declarations::{self, SummaryReads};
    use crate::elements::{Elements, ElementsBy};
    use crate::kind_ids;
    use crate::step_map;
    use crate::test_support::{declared_steps, in_entry};
    use crate::written_arguments::WrittenArguments;

    fn at(position: u64) -> Step {
        step_map::element(&PathElement::Index(position))
    }

    fn keyed(key: &str) -> Step {
        step_map::element(&PathElement::Key(PathKey::new(key)))
    }

    /// The arguments `Asm` writes in an entry's braces, one per parameter
    /// named.
    fn written(parameters: &[&str]) -> WrittenArguments {
        let arguments = parameters
            .iter()
            .map(|parameter| Argument {
                parameter: PathName::new(*parameter).expect("an identifier"),
                written: ArgumentScope::Braces,
                guard: None,
                unit: None,
            })
            .collect();
        WrittenArguments::new(in_entry("Asm"), arguments)
    }

    fn summary_of(elements: Vec<Step>) -> SummaryReads {
        SummaryReads {
            instances: elements,
            ..SummaryReads::default()
        }
    }

    #[test]
    fn a_list_steps_through_its_positions_then_its_summary() {
        let elements = Elements {
            definition: in_entry("Vent"),
            by: ElementsBy::Positions(3),
        };
        assert_eq!(
            declared_steps::<CollectionKind>(&elements),
            [at(0), at(1), at(2), step_map::summary()]
        );
        let last = CollectionKind::declares(&elements, &at(2)).expect("element 2 is declared");
        assert_eq!(last.kind(), kind_ids::INSTANCE);
        assert!(CollectionKind::declares(&elements, &at(3)).is_none());
        assert_eq!(
            CollectionKind::declares(&elements, &step_map::summary()),
            Some(declarations::summary(&summary_of(vec![
                at(0),
                at(1),
                at(2)
            ])))
        );
    }

    #[test]
    fn a_keyed_collection_steps_through_its_keys_in_source_order() {
        let entries = vec![
            (PathKey::new("intake"), written(&["w"])),
            (PathKey::new("exhaust"), written(&[])),
        ];
        let elements = Elements {
            definition: in_entry("Vent"),
            by: ElementsBy::Keys(entries),
        };
        assert_eq!(
            declared_steps::<CollectionKind>(&elements),
            [keyed("intake"), keyed("exhaust"), step_map::summary()]
        );
        assert_eq!(
            CollectionKind::declares(&elements, &keyed("intake")),
            Some(declarations::element(
                &in_entry("Vent"),
                Some(&written(&["w"]))
            ))
        );
        assert!(CollectionKind::declares(&elements, &keyed("missing")).is_none());
        assert_eq!(
            CollectionKind::declares(&elements, &step_map::summary()),
            Some(declarations::summary(&summary_of(vec![
                keyed("intake"),
                keyed("exhaust")
            ])))
        );
    }
}
