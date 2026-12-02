//! The members a sub's declarer wrote in its braces besides its
//! assignments (PRD 5.4): the writer's definition, whose units the members'
//! unit ids are, and the braces' member table. The instance of the sub
//! holds them as a constant, bound only where the sub has braces, so its
//! braces children follow what was written there. An element of a keyed
//! collection holds its entry's braces the same way.

use std::hash::{Hash, Hasher};

use reify_core::DefinitionName;
use reify_eval_core::Hash128;
use reify_eval_source::MemberTable;

use crate::content::{content_of, hash_table};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WrittenBraces {
    pub(crate) writer: DefinitionName,
    pub(crate) table: MemberTable,
}

impl WrittenBraces {
    pub(crate) fn content(&self) -> Hash128 {
        content_of(self)
    }
}

impl Hash for WrittenBraces {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.writer.hash(state);
        hash_table(&self.table, state);
    }
}
