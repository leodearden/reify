//! The as-value kind (PRD 5.4): its instance read as a value. It is handed
//! its instance's definition and parameters as a constant, and reads each
//! parameter's cell in one batch. A parameter with a value gives its field
//! that value; one that is undefined, or whose presence is undetermined,
//! gives its field undefined, since the value still exists (D13 item 16);
//! an absent one is left out; a failed one blocks the value. Its result is
//! a cell's, so whatever reads a cell reads it. The summary never reads it.

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref};
use reify_ir::Value;

use crate::cell_result::CellResult;
use crate::core_seam::{self, Answered};
use crate::declarations::{AsValueReads, INSTANCE, PARAMETERS};
use crate::kind_ids;
use crate::step_map;
use crate::structure_value::StructureValue;

pub(crate) struct AsValueKind;

impl Kind for AsValueKind {
    type Out = CellResult;
    const ID: KindId = kind_ids::AS_VALUE;
    const VERSION: u32 = 1;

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
            let field = match answered {
                Answered::Value(field) => field,
                Answered::Undefined(_) | Answered::PresenceUndetermined(_) => Value::Undef,
                Answered::Absent => continue,
                Answered::Failed => return core_seam::blocked_by(at),
                Answered::NotACell => {
                    panic!(
                        "the parameter `{}` is declared a cell, but its node is not",
                        parameter.as_str()
                    )
                }
            };
            value = value.with_field(parameter.clone(), field);
        }
        core_seam::value(CellResult::new(value.into_value(), None, &[]))
    }

    fn content(out: &CellResult) -> Option<Hash128> {
        Some(out.content())
    }
}
