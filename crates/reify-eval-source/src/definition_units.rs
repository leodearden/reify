//! The second pass of the lowering: once every definition's table of the
//! program exists, each definition's compiled units are finished into its
//! units of source.

use crate::definition_list::{Definition, LoweredDefinition};
use crate::reference_table::ReferenceTable;
use crate::unit::{PendingUnit, Unit, Units};
use crate::unit_content;

/// The definitions `lowered`, each with its units finished.
pub(crate) fn finish(lowered: Vec<LoweredDefinition>) -> Vec<Definition> {
    lowered
        .into_iter()
        .map(|definition| Definition {
            name: definition.name,
            members: definition.table.members,
            units: Units::new(definition.table.pending.into_iter().map(unit).collect()),
            uses: Vec::new(),
        })
        .collect()
}

fn unit(pending: PendingUnit) -> Unit {
    let tree = pending.compiled.expr;
    Unit {
        content: unit_content::content(&tree),
        references: ReferenceTable::default(),
        tree,
    }
}
