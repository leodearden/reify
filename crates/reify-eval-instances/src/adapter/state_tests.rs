//! The tests of state a cell's unit asks of what it reads (PRD 5.5).
//!
//! `determined(x)`: the evaluator answers a state test from a map of
//! determinacy states, never through its reader, so each `determined` is
//! rewritten into a read of a stand-in id, which the adapter's reader
//! answers whether `x` is defined once `x` is answered. The walk reaches the
//! stand-in exactly where it would reach the predicate, so a predicate in an
//! untaken arm is never read (rule A). The other state tests are left in the
//! tree, for the census of what is not built.
//!
//! `present(x)`: compiled as a read of its own, which [`presence`] answers
//! from what the read of `x` gave (D13 item 18).

use reify_core::{Type, ValueCellId};
use reify_ir::{CompiledExpr, CompiledExprKind, DeterminacyPredicateKind, Value};

use crate::cause::Class;
use crate::core_seam::Answered;

/// What `present(x)` reads, from what the read of `x` gave: true for any
/// value, an undefined one included, or a node that is no cell; false where
/// nothing is there; undefined of the guard's class where its presence is
/// undetermined. `None` where the read failed, which blocks the reader as any
/// failed read does.
pub(crate) fn presence(answered: &Answered) -> Option<(Value, Option<Class>)> {
    match answered {
        Answered::Value(_) | Answered::Undefined(_) | Answered::NotACell => {
            Some((Value::Bool(true), None))
        }
        Answered::Absent => Some((Value::Bool(false), None)),
        Answered::PresenceUndetermined(class) => Some((Value::Undef, Some(*class))),
        Answered::Failed => None,
    }
}

/// Each stand-in of a rewritten tree, with the cell it stands in for.
#[derive(Debug, Default)]
pub(crate) struct DeterminedReads {
    stand_ins: Vec<(ValueCellId, ValueCellId)>,
}

impl DeterminedReads {
    /// The cell `id` stands in for; none where `id` is no stand-in.
    pub(crate) fn cell_of(&self, id: &ValueCellId) -> Option<&ValueCellId> {
        self.stand_ins
            .iter()
            .find(|(stand_in, _)| stand_in == id)
            .map(|(_, cell)| cell)
    }

    /// The stand-in for `cell`, one per cell.
    fn stand_in_for(&mut self, cell: &ValueCellId) -> ValueCellId {
        if let Some((stand_in, _)) = self.stand_ins.iter().find(|(_, known)| known == cell) {
            return stand_in.clone();
        }
        let stand_in = ValueCellId::new(STAND_IN_ENTITY, self.stand_ins.len().to_string());
        self.stand_ins.push((stand_in.clone(), cell.clone()));
        stand_in
    }
}

/// The entity of every stand-in: no reference of a unit and no binder is
/// minted under it.
const STAND_IN_ENTITY: &str = "$determined";

/// `tree` with each `determined` predicate read through a stand-in. The
/// rewritten tree is only evaluated: the content hashes above a stand-in are
/// the unit's own.
pub(crate) fn rewritten(tree: &CompiledExpr) -> (CompiledExpr, DeterminedReads) {
    let mut tree = tree.clone();
    let mut determined = DeterminedReads::default();
    rewrite(&mut tree, &mut determined);
    (tree, determined)
}

fn rewrite(node: &mut CompiledExpr, determined: &mut DeterminedReads) {
    if let CompiledExprKind::DeterminacyPredicate {
        kind: DeterminacyPredicateKind::Determined,
        cell,
    } = &node.kind
    {
        *node = CompiledExpr::value_ref(determined.stand_in_for(cell), Type::Bool);
        return;
    }
    node.for_each_child_mut(&mut |child| rewrite(child, determined));
}

#[cfg(test)]
mod tests {
    use reify_core::ValueCellId;
    use reify_ir::{CompiledExpr, CompiledExprKind, DeterminacyPredicateKind};

    use reify_ir::Value;

    use super::{presence, rewritten};
    use crate::cause::{Class, Undefined};
    use crate::core_seam::Answered;
    use crate::test_support::{compiled, member_unit};

    #[test]
    fn presence_tells_a_value_from_nothing_there_from_undetermined() {
        let present = Some((Value::Bool(true), None));
        assert_eq!(presence(&Answered::Value(Value::Int(1))), present);
        assert_eq!(
            presence(&Answered::Undefined(Undefined::literal())),
            present,
            "a cell holding undefined is there"
        );
        assert_eq!(
            presence(&Answered::NotACell),
            present,
            "an instance is there"
        );
        assert_eq!(
            presence(&Answered::Absent),
            Some((Value::Bool(false), None))
        );
        assert_eq!(
            presence(&Answered::PresenceUndetermined(Class::Partial)),
            Some((Value::Undef, Some(Class::Partial)))
        );
        assert_eq!(presence(&Answered::Failed), None);
    }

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
        let cells = predicate_cells(&unit.tree);
        let [cell] = &cells[..] else {
            panic!("`z` holds one predicate: {cells:?}");
        };

        let (tree, determined) = rewritten(&unit.tree);

        assert!(predicates(&tree).is_empty(), "no predicate is left");
        let read = reads(&tree);
        let stand_ins: Vec<&ValueCellId> = read
            .iter()
            .filter_map(|id| determined.cell_of(id))
            .collect();
        assert_eq!(
            stand_ins,
            [cell],
            "the read stands in for the predicate's cell"
        );
        for id in read {
            assert!(
                unit.references.get(&id).is_none(),
                "a stand-in is no reference of the unit: {id:?}"
            );
            assert_eq!(determined.cell_of(&id), Some(cell));
        }
        assert!(
            determined.cell_of(cell).is_none(),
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
