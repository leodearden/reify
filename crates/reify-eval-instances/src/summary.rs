//! The summary kind (PRD 5.4): what its instance's verdicts, members and
//! child instances come to, in four groups. It reads what its declaration
//! says, in three batches: each verdict, those of the constraints into the
//! constraints group and the verdict on arguments into the arguments group;
//! the summary of each member that is an instance, merged below that
//! member's step, or that member failed; and every other member, counted
//! failed where it failed, whether or not a verdict reads it (D13 item 1).
//! It never reads `defs`, `as-value`, `problem` or `solves`.

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref, Step};

use crate::core_seam::{self, Read};
use crate::declarations::{INSTANCE, READS, SummaryReads};
use crate::kind_ids;
use crate::step_map;
use crate::summary_result::{Below, Group, SummaryResult};
use crate::verdict::{Verdict, VerdictState};

pub(crate) struct SummaryKind;

impl Kind for SummaryKind {
    type Out = SummaryResult;
    const ID: KindId = kind_ids::SUMMARY;
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<SummaryResult> {
        let reads = match core_seam::need::<SummaryReads, _>(cx, &Ref::binding(READS)).await {
            Ok(reads) => reads,
            Err(answered) => return answered,
        };
        let mut summary = SummaryResult::default();
        count_verdicts(cx, &reads.verdicts, &mut summary).await;
        count_instances(cx, &reads.instances, &mut summary).await;
        count_others(cx, &reads.others, &mut summary.members).await;
        core_seam::value(summary)
    }

    fn content(out: &SummaryResult) -> Option<Hash128> {
        Some(out.content())
    }
}

/// The ref of each of `steps` of the instance, then `below` further down.
fn of_instance(steps: &[Step], below: &[Step]) -> Vec<Ref> {
    steps
        .iter()
        .map(|step| {
            let at = Ref::binding(INSTANCE).step(step.clone());
            below.iter().cloned().fold(at, Ref::step)
        })
        .collect()
}

async fn count_verdicts(cx: &Cx, verdicts: &[Step], summary: &mut SummaryResult) {
    let read = core_seam::read_each::<Verdict>(cx, &of_instance(verdicts, &[])).await;
    for (step, read) in verdicts.iter().zip(read) {
        let group = if *step == step_map::arguments() {
            &mut summary.arguments
        } else {
            &mut summary.constraints
        };
        let below = Below::at(step.clone());
        match read {
            Read::Value(verdict) => match &verdict.state {
                VerdictState::Satisfied => {}
                VerdictState::Violated => group.violated.push(below),
                VerdictState::Undetermined(undefined) => {
                    group.undetermined.push((below, undefined.class()));
                }
            },
            Read::Failed => group.failed.push(below),
            Read::Absent => {}
        }
    }
}

async fn count_instances(cx: &Cx, instances: &[Step], summary: &mut SummaryResult) {
    let at = of_instance(instances, &[step_map::summary()]);
    let read = core_seam::read_each::<SummaryResult>(cx, &at).await;
    for (step, read) in instances.iter().zip(read) {
        match read {
            Read::Value(child) => summary.with_child(step, &child),
            Read::Failed => summary.members.failed.push(Below::at(step.clone())),
            Read::Absent => {}
        }
    }
}

async fn count_others(cx: &Cx, others: &[Step], members: &mut Group) {
    let failed = core_seam::failures_at(cx, &of_instance(others, &[])).await;
    for (step, failed) in others.iter().zip(failed) {
        if failed {
            members.failed.push(Below::at(step.clone()));
        }
    }
}
