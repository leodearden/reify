//! The snapshot input key of a unit of source (PRD 15 item 5): its
//! definition's path text and its index. Keyed by place and not by content,
//! an edit to one literal changes one input's content and not its key, so
//! the instance that declares the unit's cell keeps its result. This is the
//! one function that builds the key, and nothing parses one back.

use reify_core::DefinitionName;
use reify_eval_core::InputKey;
use reify_eval_source::UnitId;

use crate::step_map;

pub(crate) fn of(definition: &DefinitionName, unit: UnitId) -> InputKey {
    InputKey::named(format!(
        "instances.unit[{}#{}]",
        step_map::definition_text(definition),
        unit.index()
    ))
}
