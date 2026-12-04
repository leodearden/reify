//! The instance node kinds of the new evaluation core, and the corpus they
//! are built under: docs/prds/instances-on-the-core.md section 5.1.

mod adapter;
mod arguments_verdict;
mod as_value;
mod cause;
mod cell;
mod cell_result;
mod collection;
mod constraint;
mod content;
mod core_seam;
mod declarations;
mod definition_table;
mod elements;
mod failure;
mod forall_block;
mod forall_values;
mod guards;
mod host;
mod instance;
mod kind_ids;
mod member_kinds;
mod member_lists;
mod member_table;
mod member_values;
mod presence;
mod step_map;
mod structure_value;
mod summary;
mod summary_result;
mod table_site;
#[cfg(test)]
mod test_support;
mod unit_key;
mod unsupplied;
mod verdict;
mod written_arguments;
mod written_braces;

pub use cause::Class;
pub use failure::{CountFailure, InstanceFailure, Unbuilt};
pub use host::{
    AnswerFailure, BodyRuns, DemandError, GroupCounts, Host, HostAnswer, Loaded, Settings,
    SummaryAnswer, Totals, VerdictAnswer,
};
pub use member_kinds::MemberKinds;
pub use structure_value::DECIDED_VALUES_FIELD;
