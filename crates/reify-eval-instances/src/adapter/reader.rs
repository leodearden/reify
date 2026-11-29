//! One round's store (PRD 5.5): the answers a unit's reads have so far. An
//! answered reference reads its value, an absent one `Undef`; an unanswered
//! one is not here yet and is recorded missing, once, in first-asked order.
//! An id outside the reference table reads `Undef` (reify-expr's reader
//! contract). A stand-in for `determined(x)` reads whether `x` is defined
//! once `x` is answered, and is not here yet, with `x` missing, before.

use std::cell::RefCell;
use std::collections::HashMap;

use reify_core::ValueCellId;
use reify_eval_source::ReferenceTable;
use reify_expr::{CellRead, PendingReader};
use reify_ir::Value;

use super::state_tests::DeterminedReads;

pub(super) struct Reader<'r> {
    references: &'r ReferenceTable,
    determined: &'r DeterminedReads,
    answers: &'r HashMap<ValueCellId, Value>,
    missing: RefCell<Vec<ValueCellId>>,
}

impl<'r> Reader<'r> {
    pub(super) fn new(
        references: &'r ReferenceTable,
        determined: &'r DeterminedReads,
        answers: &'r HashMap<ValueCellId, Value>,
    ) -> Self {
        Self {
            references,
            determined,
            answers,
            missing: RefCell::default(),
        }
    }

    /// The references this round asked for and found no answer to, in
    /// first-asked order.
    pub(super) fn missing(self) -> Vec<ValueCellId> {
        self.missing.into_inner()
    }

    fn not_here_yet(&self, reference: &ValueCellId) -> CellRead {
        let mut missing = self.missing.borrow_mut();
        if !missing.contains(reference) {
            missing.push(reference.clone());
        }
        CellRead::NotHereYet
    }
}

impl PendingReader for Reader<'_> {
    fn read(&self, id: &ValueCellId) -> CellRead {
        if let Some(cell) = self.determined.cell_of(id) {
            return match self.answers.get(cell) {
                Some(value) => CellRead::Here(Value::Bool(!value.is_undef())),
                None => self.not_here_yet(cell),
            };
        }
        if self.references.get(id).is_none() {
            return CellRead::Here(Value::Undef);
        }
        match self.answers.get(id) {
            Some(value) => CellRead::Here(value.clone()),
            None => self.not_here_yet(id),
        }
    }
}
