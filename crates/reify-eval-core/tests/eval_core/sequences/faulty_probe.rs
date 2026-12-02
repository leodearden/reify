//! The signal of the flag comparison: a probe that misreports whether its
//! reads depended on their view's substitution, registered in the core
//! under test in the honest probe's place, is caught by check 1.

use std::marker::PhantomData;

use reify_eval_core::{Core, Cx, Kind, KindId, Outcome, Produced, Store};

use super::case::{Case, HostEvent, Then};
use super::design::*;
use super::generator::gate_cases;
use super::mismatch::MismatchKind;
use super::session::{check, toy_core};
use crate::probe::{Log, Probe, Saw, Sight};
use crate::toy;

/// A wrong rule for a probe's flag: what it reports for a read that gave
/// `sight` and depended as `depended` says.
trait Fault: 'static {
    fn depended(sight: &Sight, depended: bool) -> bool;
}

/// Every read is reported independent.
struct NeverDepended;

impl Fault for NeverDepended {
    fn depended(_: &Sight, _: bool) -> bool {
        false
    }
}

/// Every read is reported dependent.
struct AlwaysDepended;

impl Fault for AlwaysDepended {
    fn depended(_: &Sight, _: bool) -> bool {
        true
    }
}

/// A read that gave a failure is reported independent.
struct FailuresNotDepended;

impl Fault for FailuresNotDepended {
    fn depended(sight: &Sight, depended: bool) -> bool {
        depended && !matches!(sight, Sight::Failed(_))
    }
}

/// A read that gave absent is reported independent.
struct AbsentNotDepended;

impl Fault for AbsentNotDepended {
    fn depended(sight: &Sight, depended: bool) -> bool {
        depended && *sight != Sight::Absent
    }
}

/// The probe, each flag of its log, an inner probe's included, reported
/// by the fault `F`.
struct FaultyProbe<F>(PhantomData<fn() -> F>);

impl<F: Fault> Kind for FaultyProbe<F> {
    type Out = Log;
    const ID: KindId = Probe::ID;
    const VERSION: u32 = Probe::VERSION;

    async fn run(cx: &Cx) -> Produced<Log> {
        match <Probe as Kind>::run(cx).await {
            Produced::Outcome(Outcome::Value(log)) => {
                Produced::Outcome(Outcome::of(misreported::<F>(&log)))
            }
            honest => honest,
        }
    }
}

/// `log` with each flag reported by `F`.
fn misreported<F: Fault>(log: &Log) -> Log {
    let saw = |saw: &Saw| {
        let sight = match &saw.sight {
            Sight::Log(inner) => Sight::Log(misreported::<F>(inner)),
            other => other.clone(),
        };
        Saw {
            depended: F::depended(&sight, saw.depended),
            sight,
        }
    };
    Log(log
        .0
        .iter()
        .map(|trial| trial.iter().map(saw).collect())
        .collect())
}

/// A core with every toy kind and the faulty probe in the probe's place:
/// the only builder that registers it, so no other test sees it.
fn faulty_core<F: Fault>(store: Store) -> Core {
    let builder = toy::with_every_kind()
        .kind::<FaultyProbe<F>>()
        .expect("the probe's id is not a toy kind's");
    toy::ungated(builder.debug_mode().on_store(store), &toy::Watch::default())
}

/// The root r holding n, a cell over "n0" = 1, and the probe log over n,
/// trying 2 and 3, whose reads are a cell over n, a cell over "i0", the
/// member none, which nothing declares, a cell over n divided by zero, and
/// list/[3], past the count of list, a collection counting n; asked for
/// once.
fn probe_case() -> Case {
    let read = |name: &str| declarer([step(name)]);
    let held = members([
        (step("n"), cell([input("n0")])),
        (step("dependent"), cell([read("n")])),
        (step("independent"), cell([input("i0")])),
        (
            step("by_zero"),
            divided(cell([read("n")]), constant(int(0))),
        ),
        (step("list"), collection(read("n"), input("element"))),
        (
            step("log"),
            probe(
                input("problem"),
                [read("n")],
                [
                    read("dependent"),
                    read("independent"),
                    read("none"),
                    read("by_zero"),
                    declarer([step("list"), index(3)]),
                ],
            ),
        ),
    ]);
    let candidates = [2, 3].map(|n| vec![Part::Int(n)]);
    Case {
        inputs: inputs([
            (root("r"), declaration(scope("r.m"))),
            (named("r.m"), held),
            (named("n0"), int(1)),
            (named("i0"), int(7)),
            (named("element"), declaration(cell([]))),
            (named("problem"), problem(candidates, 5)),
        ]),
        events: vec![HostEvent::Evaluate {
            on: 0,
            paths: vec![path("r", [step("log")])],
            budget: None,
            then: Then::End,
        }],
    }
}

/// Whether check 1 reports the probe with the fault `F` on `case`.
fn caught<F: Fault>(case: &Case) -> bool {
    check(case, &faulty_core::<F>).is_err_and(|mismatch| mismatch.kind() == MismatchKind::Reference)
}

/// `caught` instantiated at one fault.
type CatchesFault = fn(&Case) -> bool;

#[test]
fn a_probe_misreporting_whether_its_reads_depended_is_caught_by_check_1() {
    let case = probe_case();
    if let Err(mismatch) = check(&case, &toy_core) {
        panic!("the honest probe passes: {mismatch}");
    }
    for (fault, caught) in [
        ("never depended", caught::<NeverDepended>(&case)),
        ("always depended", caught::<AlwaysDepended>(&case)),
        (
            "failures not depended",
            caught::<FailuresNotDepended>(&case),
        ),
        ("absent not depended", caught::<AbsentNotDepended>(&case)),
    ] {
        assert!(caught, "{fault}");
    }
}

/// Each fault is caught at some gate case the honest probe passes: the
/// generated probe reads what each misreport gets wrong.
#[test]
fn each_misreporting_probe_is_caught_by_check_1_at_a_gate_case_the_honest_probe_passes() {
    let mut uncaught: Vec<(&str, CatchesFault)> = vec![
        ("never depended", caught::<NeverDepended>),
        ("always depended", caught::<AlwaysDepended>),
        ("failures not depended", caught::<FailuresNotDepended>),
        ("absent not depended", caught::<AbsentNotDepended>),
    ];
    for (_, case) in gate_cases() {
        if uncaught.is_empty() {
            break;
        }
        let (here, still): (Vec<_>, Vec<_>) = uncaught
            .iter()
            .copied()
            .partition(|(_, caught)| caught(&case));
        if !here.is_empty() && check(&case, &toy_core).is_ok() {
            uncaught = still;
        }
    }
    let faults: Vec<&str> = uncaught.iter().map(|(fault, _)| *fault).collect();
    assert!(
        faults.is_empty(),
        "no gate case the honest probe passes catches the faults {faults:?}"
    );
}
