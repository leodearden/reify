//! The probe: a view-opener that keeps a log of what each read through
//! its views gave and whether that read depended on the view's own
//! substitution (contract 6), so that a host answer carries the flags a
//! body alone sees. A probe that reads another probe embeds its log, and
//! with it the inner view's flags.

use std::any::type_name;

use reify_eval_core::{
    Binding, Cx, Declaration, Failure, Kind, KindId, Outcome, Produced, Ref, View, Viewed,
};

use crate::toy::{self, Problem};

/// What one read through a probe's view gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Sight {
    Int(i64),
    Absent,
    Failed(Failure),
    /// Another probe's log.
    Log(Log),
}

/// What a read through a view gave, and whether it depended on that
/// view's substitution.
#[derive(Debug, Clone, PartialEq)]
pub struct Saw {
    pub sight: Sight,
    pub depended: bool,
}

impl Saw {
    /// A read that gave `sight`, flagged `depended`.
    pub fn of(sight: Sight, depended: bool) -> Self {
        Saw { sight, depended }
    }

    /// A read that gave the i64 `value`, flagged `depended`.
    pub fn int(value: i64, depended: bool) -> Self {
        Saw::of(Sight::Int(value), depended)
    }

    /// A read that found another probe's log of `trials`, flagged
    /// `depended`.
    pub fn log(trials: Vec<Vec<Saw>>, depended: bool) -> Self {
        Saw::of(Sight::Log(Log(trials)), depended)
    }
}

/// A probe's value: what each of its reads gave, per candidate in order,
/// and per constraint in order within each.
#[derive(Debug, Clone, PartialEq)]
pub struct Log(pub Vec<Vec<Saw>>);

/// Reads the problem at "problem": absent or a failure is its answer. Then,
/// for each candidate in order, opens a view as the toy solve does,
/// supposing the unknowns "u0", "u1", … to be the candidate's parts, and
/// reads every constraint "c0", "c1", … up to the problem's number through
/// it as i64, whatever each gives. A constraint that is another probe is
/// read again as its log. Its value is its log of those reads.
pub struct Probe;

impl Kind for Probe {
    type Out = Log;
    const ID: KindId = KindId("toy.probe");
    const VERSION: u32 = 1;

    async fn run(cx: &Cx) -> Produced<Log> {
        let problem = match cx.read::<Problem>(&Ref::binding("problem")).await {
            Outcome::Value(problem) => problem,
            Outcome::Absent => return Produced::Outcome(Outcome::Absent),
            Outcome::Failure(failure) => return Produced::Outcome(Outcome::Failure(failure)),
        };
        let mut log = Vec::new();
        for candidate in &problem.candidates {
            let view = cx.suppose(toy::supposing(candidate));
            let mut trial = Vec::new();
            for index in 0..problem.constraints {
                trial.push(saw(&view, &Ref::binding(format!("c{index}"))).await);
            }
            log.push(trial);
        }
        Produced::Outcome(Outcome::of(Log(log)))
    }
}

/// What reading `constraint` through `view` gave: an i64, or, where the
/// value found is a log, that log.
async fn saw(view: &View<'_>, constraint: &Ref) -> Saw {
    let Viewed { outcome, depended } = view.read::<i64>(constraint).await;
    match outcome {
        Outcome::Failure(Failure::WrongType { found, .. }) if found == type_name::<Log>() => {
            let Viewed { outcome, depended } = view.read::<Log>(constraint).await;
            Saw::of(sight_of(outcome, |log| Sight::Log(log.clone())), depended)
        }
        outcome => Saw::of(sight_of(outcome, |value| Sight::Int(*value)), depended),
    }
}

/// `outcome` as a sight, its value as `value` renders it.
fn sight_of<T>(outcome: Outcome<T>, value: impl FnOnce(&T) -> Sight) -> Sight {
    match outcome {
        Outcome::Value(found) => value(&*found),
        Outcome::Absent => Sight::Absent,
        Outcome::Failure(failure) => Sight::Failed(failure),
    }
}

/// A probe of the problem `problem` names, whose unknowns "u0", "u1", …
/// are what `unknowns` name and whose constraints "c0", "c1", … are what
/// `constraints` name, in order.
pub fn probe(
    problem: Binding,
    unknowns: impl IntoIterator<Item = Binding>,
    constraints: impl IntoIterator<Item = Binding>,
) -> Declaration {
    toy::solve_shaped(Probe::ID, problem, unknowns, constraints)
}
