//! What a walk reached, counted, so that a walk that passed because no
//! stored result was ever found shows.

use std::fmt;

use reify_eval_core::Path;

use super::family::{Ask, State};
use super::probe::Probed;

/// One path of one snapshot, asked of a core on a session's store and of
/// a core on an empty store, each after the same paths before it.
pub struct Compared<'a> {
    /// What the session asked.
    pub asks: &'a [Ask],
    pub state: &'a State,
    pub path: &'a Path,
    pub on_the_store: &'a Probed,
    pub on_an_empty_store: &'a Probed,
    /// How many results of the toy solve the session's store holds.
    pub stored_solves: usize,
    /// The places the family instantiates one source of members at.
    pub places: &'a [Path],
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Reached {
    pub sessions: u64,
    pub compared: u64,
    /// Told with no body run where an empty store needs one.
    pub told_from_the_store: u64,
    /// Of those, on a snapshot the session never asked on.
    pub told_from_the_store_on_another_snapshot: u64,
    /// Told with no solve run where an empty store needs one.
    pub solves_found: u64,
    /// Of those, on a snapshot the session never asked on.
    pub solves_found_on_another_snapshot: u64,
    /// Of those, at a place of the family the session asked nothing at.
    pub solves_found_at_another_place: u64,
    /// A solve run although the store holds a solve's result.
    pub solves_run_past_a_stored_one: u64,
}

/// Whether `path` is `place` or below it.
fn is_at(path: &Path, place: &Path) -> bool {
    path.root_name() == place.root_name() && path.steps().starts_with(place.steps())
}

impl Reached {
    pub fn session(&mut self) {
        self.sessions += 1;
    }

    pub fn compared(&mut self, compared: &Compared) {
        let Compared {
            asks,
            state,
            path,
            on_the_store,
            on_an_empty_store,
            stored_solves,
            places,
        } = compared;
        let another_snapshot = asks.iter().all(|asked| asked.state != **state);
        let another_place = places
            .iter()
            .any(|place| is_at(path, place) && asks.iter().all(|asked| !is_at(&asked.path, place)));
        let from_the_store = on_the_store.body_runs == 0 && on_an_empty_store.body_runs > 0;
        let solve_found = on_the_store.solve_runs == 0 && on_an_empty_store.solve_runs > 0;
        let past_a_stored_one = on_the_store.solve_runs > 0 && *stored_solves > 0;
        self.compared += 1;
        self.told_from_the_store += u64::from(from_the_store);
        self.told_from_the_store_on_another_snapshot +=
            u64::from(from_the_store && another_snapshot);
        self.solves_found += u64::from(solve_found);
        self.solves_found_on_another_snapshot += u64::from(solve_found && another_snapshot);
        self.solves_found_at_another_place += u64::from(solve_found && another_place);
        self.solves_run_past_a_stored_one += u64::from(past_a_stored_one);
    }

    fn counts(&self) -> [(&'static str, u64); 8] {
        [
            ("sessions", self.sessions),
            ("answers compared", self.compared),
            ("told from the store", self.told_from_the_store),
            (
                "told from the store on another snapshot",
                self.told_from_the_store_on_another_snapshot,
            ),
            ("stored solves found", self.solves_found),
            (
                "stored solves found on another snapshot",
                self.solves_found_on_another_snapshot,
            ),
            (
                "stored solves found at another place",
                self.solves_found_at_another_place,
            ),
            (
                "solves run past a stored one",
                self.solves_run_past_a_stored_one,
            ),
        ]
    }

    /// The name of each count that is zero.
    pub fn unreached(&self) -> Vec<&'static str> {
        let counts = self.counts().into_iter();
        counts
            .filter(|(_, count)| *count == 0)
            .map(|(name, _)| name)
            .collect()
    }
}

impl fmt::Display for Reached {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let counts: Vec<_> = self
            .counts()
            .iter()
            .map(|(name, count)| format!("{name}: {count}"))
            .collect();
        write!(f, "{}", counts.join(", "))
    }
}
