//! The id each kind of this crate is registered under and its declarations
//! name. It imports no kind, so a declaration names a kind without
//! importing it.

use reify_eval_core::KindId;

pub(crate) const DEFINITION_TABLE: KindId = KindId("instances.definition-table");
pub(crate) const MEMBER_TABLE: KindId = KindId("instances.member-table");
pub(crate) const INSTANCE: KindId = KindId("instances.instance");
pub(crate) const UNSUPPLIED: KindId = KindId("instances.unsupplied");
pub(crate) const CELL: KindId = KindId("instances.cell");
pub(crate) const CONSTRAINT: KindId = KindId("instances.constraint");
pub(crate) const ARGUMENTS_VERDICT: KindId = KindId("instances.arguments-verdict");
pub(crate) const AS_VALUE: KindId = KindId("instances.as-value");
pub(crate) const SUMMARY: KindId = KindId("instances.summary");
pub(crate) const COLLECTION: KindId = KindId("instances.collection");
pub(crate) const FORALL_BLOCK: KindId = KindId("instances.forall-block");
pub(crate) const FORALL_VALUES: KindId = KindId("instances.forall-values");
pub(crate) const MEMBER_VALUES: KindId = KindId("instances.member-values");
