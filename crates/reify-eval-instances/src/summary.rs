//! The summary kind (PRD 5.4): what its instance's verdicts, members and
//! child instances come to, in four groups. It reads, in four batches:
//! the verdict of each constraint its declaration names, into the
//! constraints group, with the verdict on arguments, a fixed child of
//! every instance, into the arguments group; the summary of each member
//! that is an instance, merged below that member's step, or that member
//! failed; every other member, counted failed where it failed, whether
//! or not a verdict reads it (D13 item 1); and each guard cell, counted
//! only where it failed. It never reads `defs`, `as-value`, `problem` or
//! `solves`.
//!
//! A node whose presence is undetermined is counted once, as undetermined
//! of its class, in the group its failure would be counted in, and nothing
//! inside it is (PRD 5.4, appendix B item 4); it is never counted failed. A
//! guard cell of undetermined presence is not counted: the member it guards
//! is.

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref, Step};

use crate::core_seam::{self, Fate, Read};
use crate::declarations::{INSTANCE, READS, SummaryReads};
use crate::kind_ids;
use crate::step_map;
use crate::summary_result::{Below, Group, SummaryResult};
use crate::verdict::{Verdict, VerdictState};

pub(crate) struct SummaryKind;

impl Kind for SummaryKind {
    type Out = SummaryResult;
    const ID: KindId = kind_ids::SUMMARY;
    const VERSION: u32 = 2;

    async fn run(cx: &Cx) -> Produced<SummaryResult> {
        let reads = match core_seam::need::<SummaryReads, _>(cx, &Ref::binding(READS)).await {
            Ok(reads) => reads,
            Err(answered) => return answered,
        };
        let mut summary = SummaryResult::default();
        count_verdicts(cx, &reads.constraints, &mut summary).await;
        count_instances(cx, &reads.instances, &mut summary).await;
        count_others(cx, &reads.others, &mut summary.members).await;
        count_guards(cx, &reads.guards, &mut summary.members).await;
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

/// Reads the verdict of each of `constraints` and the verdict on
/// arguments in one batch, each into its group.
async fn count_verdicts(cx: &Cx, constraints: &[Step], summary: &mut SummaryResult) {
    let arguments = step_map::arguments();
    let steps: Vec<Step> = constraints.iter().chain([&arguments]).cloned().collect();
    let mut read = core_seam::read_each::<Verdict>(cx, &of_instance(&steps, &[])).await;
    let of_arguments = read
        .pop()
        .expect("the batch ends with the verdict on arguments");
    count_verdict(arguments, of_arguments, &mut summary.arguments);
    for (step, read) in constraints.iter().zip(read) {
        count_verdict(step.clone(), read, &mut summary.constraints);
    }
}

/// Counts the verdict read at `step` into `group`.
fn count_verdict(step: Step, read: Read<Verdict>, group: &mut Group) {
    let below = Below::at(step);
    match read {
        Read::Value(verdict) => match &verdict.state {
            VerdictState::Satisfied => {}
            VerdictState::Violated => group.violated.push(below),
            VerdictState::Undetermined(undefined) => {
                group.undetermined.push((below, undefined.class()));
            }
        },
        Read::PresenceUndetermined(class) => group.undetermined.push((below, class)),
        Read::Failed => group.failed.push(below),
        Read::Absent => {}
    }
}

async fn count_instances(cx: &Cx, instances: &[Step], summary: &mut SummaryResult) {
    let at = of_instance(instances, &[step_map::summary()]);
    let read = core_seam::read_each::<SummaryResult>(cx, &at).await;
    for (step, read) in instances.iter().zip(read) {
        match read {
            Read::Value(child) => summary.with_child(step, &child),
            Read::PresenceUndetermined(class) => summary
                .members
                .undetermined
                .push((Below::at(step.clone()), class)),
            Read::Failed => summary.members.failed.push(Below::at(step.clone())),
            Read::Absent => {}
        }
    }
}

async fn count_others(cx: &Cx, others: &[Step], members: &mut Group) {
    let fates = core_seam::failures_at(cx, &of_instance(others, &[])).await;
    for (step, fate) in others.iter().zip(fates) {
        let below = Below::at(step.clone());
        match fate {
            Fate::Failed => members.failed.push(below),
            Fate::PresenceUndetermined(class) => members.undetermined.push((below, class)),
            Fate::Answered => {}
        }
    }
}

/// Counts each of `guards` that failed; one of undetermined presence is
/// not counted, since the member it guards is.
async fn count_guards(cx: &Cx, guards: &[Step], members: &mut Group) {
    let fates = core_seam::failures_at(cx, &of_instance(guards, &[])).await;
    for (step, fate) in guards.iter().zip(fates) {
        if fate == Fate::Failed {
            members.failed.push(Below::at(step.clone()));
        }
    }
}
