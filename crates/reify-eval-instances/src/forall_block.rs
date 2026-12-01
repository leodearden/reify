//! The forall-block kind (PRD 5.4).

#[cfg(test)]
mod tests {
    use reify_core::{PathElement, PathKey};
    use reify_eval_core::{Kind, Step};

    use super::{BlockElements, ForallBlockKind};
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

    fn over(by: ElementsBy) -> BlockElements {
        BlockElements::of(&Elements {
            definition: in_entry("Vent"),
            by,
        })
    }

    #[test]
    fn a_block_over_a_list_declares_one_constraint_per_element_then_its_summary() {
        let block = over(ElementsBy::Positions(4));
        assert_eq!(
            declared_steps::<ForallBlockKind>(&block),
            [at(0), at(1), at(2), at(3), step_map::summary()]
        );
        let third = ForallBlockKind::declares(&block, &at(2)).expect("element 2 is declared");
        assert_eq!(third.kind(), kind_ids::CONSTRAINT);
        assert_eq!(third, declarations::element_constraint(&at(2)));
        assert!(ForallBlockKind::declares(&block, &at(4)).is_none());
        assert_eq!(
            ForallBlockKind::declares(&block, &step_map::summary()),
            Some(declarations::summary(&SummaryReads {
                constraints: vec![at(0), at(1), at(2), at(3)],
                ..SummaryReads::default()
            }))
        );
    }

    #[test]
    fn a_block_over_keys_steps_by_key_in_order() {
        let entry = || WrittenArguments::new(in_entry("Manifold"), Vec::new());
        let block = over(ElementsBy::Keys(vec![
            (PathKey::new("intake"), entry()),
            (PathKey::new("exhaust"), entry()),
        ]));
        assert_eq!(
            declared_steps::<ForallBlockKind>(&block),
            [keyed("intake"), keyed("exhaust"), step_map::summary()]
        );
        assert!(ForallBlockKind::declares(&block, &keyed("other")).is_none());
    }
}
