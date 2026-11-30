//! The built-in verdict on an instance's arguments (PRD 5.4). It reads, in
//! one batch, the cell of each parameter its declarer gave an argument and
//! the braces guard of each argument written under one. An argument whose
//! own guard is false is not given, and is skipped; a failed read blocks
//! it, its parameter's or its guard's (decision B5). A parameter the
//! instance's table declares that is absent makes it violated, about
//! exactly those parameters (D10(a)): the session layer (#10551) words that
//! verdict as "put the assignment under the same guard", since nothing else
//! makes it violated. Otherwise it is undetermined by every argument whose
//! value is undefined and is not the literal `undef` (D13 item 3), and by
//! every parameter whose presence is undetermined, each of its class; else
//! satisfied, as it is at a root, which is given none. It never takes part
//! in a solve (D13 item 4). An argument to a member that is an instance
//! answers this crate's failure naming an instance read as a value, as a
//! cell's read of one does.
//!
//! An argument whose own guard is undefined is given or not, undetermined,
//! so with its parameter absent the verdict is not violated by it: it is
//! undetermined, of the guard's class, read at the guard (D10(a) and D13
//! item 3 together; neither names that case alone).
//!
//! An argument naming a parameter the table does not declare, which the
//! second output accepts and no ruling covers, is counted as a read of
//! nothing there, undefined of class other; that is no rule.

use reify_eval_core::{Cx, Hash128, Kind, KindId, Produced, Ref};
use reify_ir::Value;

use crate::cause::{Cause, Class, Undefined};
use crate::core_seam::{self, Answered};
use crate::declarations::{GIVEN, Given, INSTANCE};
use crate::failure::{InstanceFailure, Unbuilt};
use crate::guards::{self, GuardReading};
use crate::kind_ids;
use crate::step_map;
use crate::verdict::{Verdict, VerdictState};

pub(crate) struct ArgumentsVerdictKind;

impl Kind for ArgumentsVerdictKind {
    type Out = Verdict;
    const ID: KindId = kind_ids::ARGUMENTS_VERDICT;
    const VERSION: u32 = 3;

    async fn run(cx: &Cx) -> Produced<Verdict> {
        let given = match core_seam::need::<Vec<Given>, _>(cx, &Ref::binding(GIVEN)).await {
            Ok(given) => given,
            Err(answered) => return answered,
        };
        let of_instance = |step| Ref::binding(INSTANCE).step(step);
        let cells: Vec<Ref> = given
            .iter()
            .map(|given| of_instance(step_map::member(&given.parameter)))
            .collect();
        let guards: Vec<(u64, Ref)> = given
            .iter()
            .filter_map(|given| given.argument_guard)
            .map(|k| (k, of_instance(step_map::braces_guard(k))))
            .collect();
        let wanted: Vec<Ref> = cells
            .iter()
            .cloned()
            .chain(guards.iter().map(|(_, at)| at.clone()))
            .collect();
        let mut answers = core_seam::read_cells(cx, &wanted).await.into_iter();
        let cell_answers: Vec<Answered> = answers.by_ref().take(cells.len()).collect();
        let mut guard_answers = guards.into_iter().zip(answers);
        let mut judged = Judged::default();
        for ((given, at), answered) in given.iter().zip(&cells).zip(cell_answers) {
            let mut undetermined_guard = None;
            if given.argument_guard.is_some() {
                let ((k, guard_at), guard) = guard_answers
                    .next()
                    .expect("one guard is read per guarded argument");
                match guards::reading(&guard_at, k, guard) {
                    GuardReading::Holds => {}
                    GuardReading::DoesNotHold => continue,
                    GuardReading::Failed => return core_seam::blocked_by(guard_at),
                    GuardReading::Undetermined(class) => {
                        undetermined_guard = Some((guard_at, class));
                    }
                }
            }
            if let Err(answered) = judged.add(given, at, answered, undetermined_guard) {
                return answered;
            }
        }
        core_seam::value(judged.verdict(cells))
    }

    fn content(out: &Verdict) -> Option<Hash128> {
        Some(out.content())
    }
}

/// What the parameters given an argument come to so far.
#[derive(Default)]
struct Judged {
    /// Each declared parameter that is absent.
    absent: Vec<Ref>,
    /// Each parameter undefined, or of undetermined presence, with its
    /// class.
    undetermined: Vec<(Ref, Class)>,
}

impl Judged {
    /// Judges the parameter `given`, read at `at` as `answered`, whose
    /// argument's guard is `undetermined_guard` where that guard is
    /// undefined, at its ref and of its class; `Err` is what the body
    /// answers instead.
    fn add(
        &mut self,
        given: &Given,
        at: &Ref,
        answered: Answered,
        undetermined_guard: Option<(Ref, Class)>,
    ) -> Result<(), Produced<Verdict>> {
        match answered {
            Answered::Failed => return Err(core_seam::blocked_by(at.clone())),
            Answered::NotACell => {
                return Err(core_seam::failed(
                    kind_ids::ARGUMENTS_VERDICT,
                    &InstanceFailure::NotBuilt(Unbuilt::InstanceAsValue),
                ));
            }
            Answered::Absent if given.declared => match undetermined_guard {
                Some(guard) => self.undetermined.push(guard),
                None => self.absent.push(at.clone()),
            },
            Answered::Undefined(undefined) if *undefined.cause() == Cause::LiteralUndef => {}
            Answered::Undefined(undefined) => {
                self.undetermined.push((at.clone(), undefined.class()))
            }
            Answered::PresenceUndetermined(class) => self.undetermined.push((at.clone(), class)),
            Answered::Absent | Answered::Value(Value::Undef) => {
                self.undetermined.push((at.clone(), Class::Other));
            }
            Answered::Value(_) => {}
        }
        Ok(())
    }

    /// The verdict, about `cells` unless it is violated, when it is about
    /// the absent parameters alone.
    fn verdict(self, cells: Vec<Ref>) -> Verdict {
        if !self.absent.is_empty() {
            return Verdict {
                state: VerdictState::Violated,
                about: self.absent,
            };
        }
        let state = match Undefined::read(self.undetermined) {
            Some(undefined) => VerdictState::Undetermined(undefined),
            None => VerdictState::Satisfied,
        };
        Verdict {
            state,
            about: cells,
        }
    }
}
