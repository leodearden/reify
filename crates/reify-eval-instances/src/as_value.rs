//! The as-value kind (PRD 5.4): its instance read as a value. It is handed
//! its instance's definition and parameters as a constant, and reads each
//! parameter's cell in one batch. A parameter with a value gives its field
//! that value; one that is undefined, or whose presence is undetermined,
//! gives its field undefined, since the value still exists (D13 item 16);
//! an absent one is left out; a failed one blocks the value. A parameter
//! whose node is no cell leaves the value not built, naming selectors and
//! geometry: only a geometry parameter can be one, once a kind evaluates
//! it, and how a structure value carries it is the geometry design's
//! (#10611). Until then a geometry parameter's row is empty, so it fails and
//! blocks the value. Its result is a cell's, so whatever reads a cell reads
//! it. The summary never reads it.

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref};
use reify_ir::Value;

use crate::cell_result::CellResult;
use crate::core_seam::{self, Answered};
use crate::declarations::{AsValueReads, INSTANCE, PARAMETERS};
use crate::failure::{InstanceFailure, Unbuilt};
use crate::kind_ids;
use crate::step_map;
use crate::structure_value::StructureValue;

pub(crate) struct AsValueKind;

impl Kind for AsValueKind {
    type Out = CellResult;
    const ID: KindId = kind_ids::AS_VALUE;
    const VERSION: u32 = 2;

    async fn run(cx: &Cx) -> Produced<CellResult> {
        let reads = match core_seam::need::<AsValueReads, _>(cx, &Ref::binding(PARAMETERS)).await {
            Ok(reads) => reads,
            Err(answered) => return answered,
        };
        let cells: Vec<Ref> = reads
            .parameters
            .iter()
            .map(|parameter| Ref::binding(INSTANCE).step(step_map::member(parameter)))
            .collect();
        let answers = core_seam::read_cells(cx, &cells).await;
        let mut value = StructureValue::new(reads.definition.clone());
        for ((parameter, at), answered) in reads.parameters.iter().zip(cells).zip(answers) {
            match field(answered) {
                Ok(Some(field)) => value = value.with_field(parameter.clone(), field),
                Ok(None) => {}
                Err(Unmade::Blocked) => return core_seam::blocked_by(at),
                Err(Unmade::NotBuilt(unbuilt)) => {
                    return core_seam::failed(Self::ID, &InstanceFailure::NotBuilt(unbuilt));
                }
            }
        }
        core_seam::value(CellResult::new(value.into_value(), None, &[]))
    }

    fn content(out: &CellResult) -> Option<Hash128> {
        Some(out.content())
    }
}

/// Why the value is not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unmade {
    /// A parameter failed.
    Blocked,
    /// A parameter's node is no cell.
    NotBuilt(Unbuilt),
}

/// What a parameter answering `answered` gives the value: its field, or
/// none where it is left out; `Err` where the value is not made.
fn field(answered: Answered) -> Result<Option<Value>, Unmade> {
    match answered {
        Answered::Value(field) => Ok(Some(field)),
        Answered::Undefined(_) | Answered::PresenceUndetermined(_) => Ok(Some(Value::Undef)),
        Answered::Absent => Ok(None),
        Answered::Failed => Err(Unmade::Blocked),
        Answered::NotACell => Err(Unmade::NotBuilt(Unbuilt::SelectorOrGeometry)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cause::Class;

    #[test]
    fn each_answer_of_a_parameter_gives_its_field_or_leaves_it_out() {
        assert_eq!(
            field(Answered::Value(Value::Int(3))),
            Ok(Some(Value::Int(3)))
        );
        assert_eq!(
            field(Answered::PresenceUndetermined(Class::Other)),
            Ok(Some(Value::Undef))
        );
        assert_eq!(field(Answered::Absent), Ok(None));
        assert_eq!(field(Answered::Failed), Err(Unmade::Blocked));
    }

    /// Only a geometry parameter's node can be no cell, once a kind
    /// evaluates one (#10611): the value is then not built, and nothing
    /// panics.
    #[test]
    fn a_parameter_whose_node_is_no_cell_leaves_the_value_not_built() {
        assert_eq!(
            field(Answered::NotACell),
            Err(Unmade::NotBuilt(Unbuilt::SelectorOrGeometry))
        );
    }
}
