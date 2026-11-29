#[cfg(test)]
mod tests {
    use reify_core::ValueCellId;
    use reify_ir::{CompiledExpr, CompiledExprKind, DeterminacyPredicateKind};

    use super::rewritten;
    use crate::test_support::{compiled, member_unit};

    const SOURCE: &str = "structure def Node { param inp : Bool = false  pub let out : Bool = inp }\n\
                          structure def S { param t : Length = 1mm  sub a : Node  \
                          let z = if determined(self.a.out) then 1 else 2  \
                          let y = t * 2  \
                          let u = undetermined(t) }\n";

    fn predicates(tree: &CompiledExpr) -> Vec<DeterminacyPredicateKind> {
        let mut kinds = Vec::new();
        tree.walk(&mut |node| {
            if let CompiledExprKind::DeterminacyPredicate { kind, .. } = &node.kind {
                kinds.push(*kind);
            }
        });
        kinds
    }

    fn reads(tree: &CompiledExpr) -> Vec<ValueCellId> {
        let mut ids = Vec::new();
        tree.walk(&mut |node| {
            if let CompiledExprKind::ValueRef(id) = &node.kind {
                ids.push(id.clone());
            }
        });
        ids
    }

    #[test]
    fn a_determined_predicate_becomes_a_read_of_a_stand_in_for_its_cell() {
        let definitions = compiled(SOURCE);
        let unit = member_unit(&definitions, "S", "z");
        let [cell] = predicate_cells(&unit.tree)[..] else {
            panic!("`z` holds one predicate");
        };

        let (tree, determined) = rewritten(&unit.tree);

        assert!(predicates(&tree).is_empty(), "no predicate is left");
        let read = reads(&tree);
        let stand_ins: Vec<&ValueCellId> = read
            .iter()
            .filter_map(|id| determined.cell_of(id))
            .collect();
        assert_eq!(stand_ins, [&cell], "the read stands in for the predicate's cell");
        for id in read {
            assert!(
                unit.references.get(&id).is_none(),
                "a stand-in is no reference of the unit: {id:?}"
            );
            assert_eq!(determined.cell_of(&id), Some(&cell));
        }
        assert!(
            determined.cell_of(&cell).is_none(),
            "a reference is no stand-in"
        );
    }

    fn predicate_cells(tree: &CompiledExpr) -> Vec<ValueCellId> {
        let mut cells = Vec::new();
        tree.walk(&mut |node| {
            if let CompiledExprKind::DeterminacyPredicate { cell, .. } = &node.kind {
                cells.push(cell.clone());
            }
        });
        cells
    }

    #[test]
    fn a_tree_with_no_predicate_is_unchanged() {
        let definitions = compiled(SOURCE);
        let unit = member_unit(&definitions, "S", "y");
        let (tree, _) = rewritten(&unit.tree);
        assert_eq!(tree.content_hash, unit.tree.content_hash);
        assert_eq!(reads(&tree), reads(&unit.tree));
    }

    #[test]
    fn the_other_state_tests_are_left_for_the_census() {
        let definitions = compiled(SOURCE);
        let unit = member_unit(&definitions, "S", "u");
        let (tree, _) = rewritten(&unit.tree);
        assert_eq!(predicates(&tree), [DeterminacyPredicateKind::Undetermined]);
    }
}
