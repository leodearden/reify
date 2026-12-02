//! How many resolutions a correct core charges to a request's paths budget
//! (contract 7.6): a range, within which the order of the core's work
//! moves the charge.
//!
//! Nothing runs that nothing waits on: a body whose last waiter goes is
//! dropped then (contract 10; Leo's ruling of 2026-11-28, esc-10729-2). So
//! every resolution on the first request's snapshot is charged to it, and
//! it is charged at least every path a fresh reference resolves answering
//! the demand, its trials included.
//!
//! The order moves the charge only through a call dropped and needed again
//! in the same request: it is resolved again, and its body runs again from
//! its start. A call is dropped only as it takes over a path that waited on
//! it, by declaring the child at that path. It then holds nothing but that
//! child, since toy calls await one thing at a time, so a drop cascades
//! nowhere. Each later start of a call needs an arrival the earlier starts
//! did not serve, and each costs one resolution of the call. An arrival is
//! a needed place at or below the call: a demanded path, or a place some
//! read named. For a call its parent's run declared, it is also that run,
//! declaring the call again, unless the call is itself a needed place: a
//! demand or read of the call and its parent's run declaring it each start
//! a run that its starter awaits to its answer, so whichever comes first
//! answers the call and the other starts nothing. So the core charges at
//! most the least plus, over every call whose run declared a child, one
//! fewer than its distinct arrivals, whatever its order.
//!
//! A trial of a solve is charged to the request the solve's resolution is,
//! by the same rule, its demand being the places the solve read through
//! its view; so is a trial opened inside it, through its own reference. A
//! solve a trial deferred is resolved in the reference the trial's solve
//! runs in, as the core resolves it in the state the view was opened in,
//! and counted there.

use std::collections::BTreeSet;

use super::design::ModelPath;
use super::reference::Reference;

/// The least and the most resolutions a correct core charges a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Charged {
    pub least: usize,
    pub most: usize,
}

/// What a correct core charges the first request on a snapshot whose
/// demand is `demanded`, which `reference` answered.
pub fn charged(reference: &Reference, demanded: &[ModelPath]) -> Charged {
    let least = reference.paths_resolved();
    Charged {
        least,
        most: least + reruns(reference, demanded),
    }
}

/// How many more resolutions than one some order of a correct core's work
/// gives the calls `reference` and its trials ran answering `demanded`.
fn reruns(reference: &Reference, demanded: &[ModelPath]) -> usize {
    let needed: BTreeSet<&ModelPath> = demanded.iter().chain(reference.places_read()).collect();
    let here: usize = reference
        .calls_that_declared()
        .map(|call| arrivals(reference, &needed, call).saturating_sub(1))
        .sum();
    let in_trials: usize = reference
        .every_trial()
        .map(|trial| reruns(trial.reference(), trial.demand()))
        .sum();
    here + in_trials
}

/// How many distinct arrivals may start the call at `call`: each of the
/// `needed` places at or below it and, where its parent's run declared it,
/// that run, unless `call` is itself needed: a demand or read of it and
/// that run each start a run awaited to its answer, so they start the call
/// once.
fn arrivals(reference: &Reference, needed: &BTreeSet<&ModelPath>, call: &ModelPath) -> usize {
    let at_or_below = needed
        .iter()
        .filter(|path| **path == call || is_below(path, call))
        .count();
    let by_its_parent = reference.declared_by_run(call) && !needed.contains(call);
    at_or_below + usize::from(by_its_parent)
}

/// Whether `path` is strictly below `above`.
fn is_below(path: &ModelPath, above: &ModelPath) -> bool {
    path.root == above.root
        && path.steps.len() > above.steps.len()
        && path.steps.starts_with(&above.steps)
}

#[cfg(test)]
mod tests {
    use reify_eval_core::Step;

    use super::super::design::*;
    use super::super::reference::Reference;
    use super::charged;

    /// Root scope "r": a call "m0" whose term reads its sibling cell "m1",
    /// with two sites of one child each; a cell "m2" reading the call; a
    /// cell "m3" reading the call's first child.
    fn design() -> Inputs {
        let sites = calls_value([
            site(&[1], false, 0, cell([])),
            site(&[2], false, 0, cell([])),
        ]);
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (
                named("r.m"),
                members([
                    (step("m0"), call([declarer([step("m1")])], input("k"))),
                    (step("m1"), cell([input("x")])),
                    (step("m2"), cell([declarer([step("m0")])])),
                    (
                        step("m3"),
                        cell([declarer([step("m0"), call_step(&[1], None)])]),
                    ),
                ]),
            ),
            (named("k"), sites),
            (named("x"), int(1)),
        ])
    }

    /// The least and the most resolutions a correct core charges answering
    /// `demanded` on `design`, from a fresh reference answering it in order.
    fn bounds_on(design: Inputs, demanded: &[ModelPath]) -> (usize, usize) {
        let mut reference = Reference::new(design);
        for path in demanded {
            reference.answer(path).expect("the design is valid");
        }
        let charged = charged(&reference, demanded);
        (charged.least, charged.most)
    }

    fn bounds(demanded: &[ModelPath]) -> (usize, usize) {
        bounds_on(design(), demanded)
    }

    fn at(steps: impl IntoIterator<Item = Step>) -> ModelPath {
        path("r", steps)
    }

    #[test]
    fn a_call_stops_at_its_demanded_child_and_what_it_read_before_is_charged() {
        let child = at([step("m0"), call_step(&[1], None)]);
        assert_eq!(
            bounds(&[child]),
            (4, 4),
            "r, m0, m1 and the child; the second child is never resolved"
        );
    }

    #[test]
    fn a_call_whose_value_is_read_is_charged_with_its_whole_run() {
        assert_eq!(bounds(&[at([step("m2")])]), (6, 6));
    }

    #[test]
    fn a_cell_reading_a_child_of_a_call_is_charged_with_the_call_up_to_that_child() {
        assert_eq!(bounds(&[at([step("m3")])]), (5, 5));
    }

    #[test]
    fn a_call_whose_demanded_child_is_declared_last_is_charged_with_every_child() {
        let second = at([step("m0"), call_step(&[2], None)]);
        assert_eq!(bounds(&[second]), (5, 5));
    }

    #[test]
    fn a_call_reached_through_its_child_and_through_its_value_may_be_resolved_twice() {
        let child = at([step("m0"), call_step(&[1], None)]);
        assert_eq!(
            bounds(&[child, at([step("m2")])]),
            (6, 7),
            "the call is dropped at its child if m2 reads it only after that"
        );
    }

    /// Root scope "r": a call "c" whose one site [1] declares a call, whose
    /// own one site [1] declares a plain cell; and a cell "m" reading the
    /// place `read`.
    fn a_call_declaring_a_call(read: Bind) -> Inputs {
        let inner = calls_value([site(&[1], false, 0, cell([]))]);
        let outer = calls_value([site(&[1], false, 0, call([], input("inner")))]);
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (
                named("r.m"),
                members([
                    (step("c"), call([input("x")], input("outer"))),
                    (step("m"), cell([read])),
                ]),
            ),
            (named("inner"), inner),
            (named("outer"), outer),
            (named("x"), int(1)),
        ])
    }

    #[test]
    fn a_call_child_whose_child_is_demanded_and_whose_value_is_read_may_be_resolved_again() {
        let inner = call_step(&[1], None);
        let design = a_call_declaring_a_call(declarer([step("c"), inner.clone()]));
        let demanded = [at([step("c"), inner.clone(), inner]), at([step("m")])];
        assert_eq!(
            bounds_on(design, &demanded),
            (5, 7),
            "r, c, its child, that child's child and m; each call may be dropped and \
             resolved again for m"
        );
    }

    #[test]
    fn a_call_child_dropped_with_its_call_is_resolved_again_when_its_call_runs_again() {
        let inner = call_step(&[1], None);
        let design = a_call_declaring_a_call(declarer([step("c")]));
        let demanded = [at([step("c"), inner.clone(), inner]), at([step("m")])];
        assert_eq!(
            bounds_on(design, &demanded),
            (5, 7),
            "c's second run, for m, declares its child again, which was dropped with it"
        );
    }

    /// Root scope "r": the solve "s" of the int unknown "n", whose one
    /// constraint is the first child of the call "c" over n, which has two
    /// sites of one child each.
    fn solve_over_a_call_s_child() -> Inputs {
        let sites = calls_value([
            site(&[1], false, 0, cell([])),
            site(&[2], false, 0, cell([])),
        ]);
        let first_child = declarer([step("c"), call_step(&[1], None)]);
        let held = members([
            (
                step("s"),
                solve(input("problem"), [declarer([step("n")])], [first_child]),
            ),
            (step("n"), solved_int(declarer([step("s")]), 0)),
            (step("c"), call([declarer([step("n")])], input("k"))),
        ]);
        inputs([
            (root("r"), declaration(scope("r.m"))),
            (named("r.m"), held),
            (named("k"), sites),
            (named("problem"), problem([vec![Part::Int(1)]], 1)),
        ])
    }

    #[test]
    fn a_call_in_a_trial_stops_at_the_child_read_and_is_charged_up_to_it() {
        assert_eq!(
            bounds_on(solve_over_a_call_s_child(), &[at([step("s")])]),
            (6, 6),
            "r and s; in the trial r, c, n and the child read; the second child is never resolved"
        );
    }
}
