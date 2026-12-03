//! Paths asked of one core, each alone in a request: what the core told
//! at each, how many bodies it ran to tell it, and how often it probed
//! the store.

use reify_eval_core::{
    Budget, Core, Demand, Event, Input, InputKey, Kind, Path, Request, RequestError, RequestId,
    Snapshot,
};

use crate::sequences::seen::Seen;
use crate::toy;

/// What a request for one path was told: its answer, or else the error
/// the core ended the request with, or neither.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    Answer(Seen),
    Ended(RequestError),
    Nothing,
}

/// What asking one path came to.
#[derive(Debug, Clone, PartialEq)]
pub struct Probed {
    pub told: Told,
    /// How many bodies of the toy kinds the core started for it.
    pub body_runs: u64,
    /// How many of those were bodies of the toy solve.
    pub solve_runs: u64,
    /// How many times it probed the store for what is filed at a key.
    pub store_lookups: u64,
}

/// What `core` has done so far: the bodies of the toy kinds started, those
/// of the toy solve, and the store probed.
#[derive(Clone, Copy)]
struct Work {
    body_runs: u64,
    solve_runs: u64,
    store_lookups: u64,
}

impl Work {
    fn of(core: &Core) -> Self {
        let counters = core.counters();
        let runs = |(kind, _): &(_, toy::Register)| counters.body_runs(*kind);
        Self {
            body_runs: toy::TOY_KINDS.iter().map(runs).sum(),
            solve_runs: counters.body_runs(toy::Solve::ID),
            store_lookups: counters.store_lookups(),
        }
    }
}

/// What `request` was told at `path` among `events`.
fn told(events: Vec<Event>, request: RequestId, path: &Path) -> Told {
    let mut told = Told::Nothing;
    for event in events {
        match event {
            Event::Answered {
                request: to,
                path: at,
                answer,
                ..
            } if to == request && at == *path => return Told::Answer(Seen::of_answer(answer)),
            Event::Ended {
                request: to, error, ..
            } if to == request => told = Told::Ended(error),
            _ => {}
        }
    }
    told
}

/// Asks `core` for `path` alone in a request on `snapshot`, run to rest:
/// what it came to, and the request, left live.
pub fn asked(core: &mut Core, snapshot: &Snapshot, path: &Path) -> (Probed, Request) {
    let before = Work::of(core);
    let demand = Demand::of([path.clone()]);
    let request = core.evaluate(snapshot, demand, Budget::unlimited());
    core.run();
    let told = told(core.take_events(), request.id(), path);
    let after = Work::of(core);
    let probed = Probed {
        told,
        body_runs: after.body_runs - before.body_runs,
        solve_runs: after.solve_runs - before.solve_runs,
        store_lookups: after.store_lookups - before.store_lookups,
    };
    (probed, request)
}

/// Asks `core` for each of `paths` in turn on one snapshot of `inputs`,
/// each alone in a request run to rest and then ended.
pub fn asked_in_turn(
    mut core: Core,
    inputs: Vec<(InputKey, Input)>,
    paths: &[&Path],
) -> Vec<Probed> {
    let snapshot = core.snapshot(inputs);
    let mut probed = Vec::new();
    for path in paths {
        let (told, request) = asked(&mut core, &snapshot, path);
        core.end(request);
        probed.push(told);
    }
    core.drain();
    probed
}

mod tests {
    use super::{Told, asked_in_turn};
    use crate::sequences::seen::Seen;
    use crate::toy;

    #[test]
    fn each_path_asked_in_turn_is_told_its_answer_and_counted_its_own_body_runs() {
        let [members, root] = toy::root_scope("root", toy::members([("x", toy::cell(&["x"]))]));
        let inputs = vec![members, root, toy::named("x", 4_i64)];
        let (x, nothing) = (toy::member("x"), toy::member("nothing"));
        let probed = asked_in_turn(toy::with_every_kind().build(), inputs, &[&x, &nothing, &x]);
        let told: Vec<_> = probed.iter().map(|probed| probed.told.clone()).collect();
        let int = Told::Answer(Seen::Int(4));
        assert_eq!(told, [int.clone(), Told::Answer(Seen::Absent), int]);
        let runs: Vec<_> = probed.iter().map(|probed| probed.body_runs).collect();
        assert_eq!(
            runs,
            [2, 0, 0],
            "the root scope and x run for the first ask alone"
        );
    }
}
