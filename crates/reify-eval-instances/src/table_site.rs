//! Where the members of a table an instance declares are written (PRD
//! 5.4): in the text of the instance's own definition, or in the braces its
//! declarer wrote for it. That one axis decides everything that differs
//! between the two tables as they are declared: whose units their unit ids
//! are, how a member's own unit reads its names, and the step of the guard
//! cell a member written there is under. A unit written in braces reads a
//! bare name at the instance and `self` at the writer, and its guard cells
//! are the instance's children below `/braces`.

use reify_core::DefinitionName;
use reify_eval_core::{InputKey, Step};
use reify_eval_source::UnitId;

use crate::declarations::{CellSource, ConstraintSource};
use crate::step_map;
use crate::unit_key;

#[derive(Debug, Clone, Copy)]
pub(crate) enum TableSite<'s> {
    /// The text of the instance's own definition, this one.
    Definition(&'s DefinitionName),
    /// The braces the instance's declarer, of the definition `writer`,
    /// wrote for it.
    Braces { writer: &'s DefinitionName },
}

impl TableSite<'_> {
    /// Whether the table is written in braces.
    pub(crate) fn in_braces(&self) -> bool {
        matches!(self, TableSite::Braces { .. })
    }

    /// The definition whose units the table's unit ids are.
    pub(crate) fn owner(&self) -> &DefinitionName {
        match self {
            TableSite::Definition(definition) => definition,
            TableSite::Braces { writer } => writer,
        }
    }

    /// The input key of the table's unit `unit`.
    pub(crate) fn unit(&self, unit: UnitId) -> InputKey {
        unit_key::of(self.owner(), unit)
    }

    /// A cell evaluating its member's own unit `unit`.
    pub(crate) fn cell(&self, unit: UnitId) -> CellSource {
        let unit = self.unit(unit);
        match self {
            TableSite::Definition(_) => CellSource::Own { unit },
            TableSite::Braces { .. } => CellSource::Braces { unit },
        }
    }

    /// A constraint evaluating its member's own unit `unit`.
    pub(crate) fn constraint(&self, unit: UnitId) -> ConstraintSource {
        let unit = self.unit(unit);
        match self {
            TableSite::Definition(_) => ConstraintSource::Own { unit },
            TableSite::Braces { .. } => ConstraintSource::Braces { unit },
        }
    }

    /// The step of the guard cell `k` of the table.
    pub(crate) fn guard_step(&self, k: u64) -> Step {
        match self {
            TableSite::Definition(_) => step_map::guard(k),
            TableSite::Braces { .. } => step_map::braces_guard(k),
        }
    }
}
