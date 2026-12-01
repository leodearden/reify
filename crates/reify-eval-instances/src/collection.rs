//! The collection kind (PRD 5.4).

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
