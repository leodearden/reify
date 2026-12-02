//! The walk: every session of up to a given number of asks over a family,
//! shortest first, and after each one every path of every state compared
//! between a core built on the session's store and a core on an empty
//! store. The first difference is the walk's result, so it is one of the
//! shortest there is.

use std::collections::BTreeMap;
use std::fmt;

use reify_eval_core::{Core, Path, Store};

use super::family::{Ask, Family, State, shown};
use super::probe::{Probed, Told, asked_in_turn};
use super::reached::{Compared, Reached};
use super::session::Session;

/// A path a core on a session's store answers otherwise than a core on an
/// empty store.
#[derive(Debug, Clone, PartialEq)]
pub struct Mismatch {
    family: &'static str,
    /// Each ask of the session, in words.
    asks: Vec<String>,
    /// The snapshot compared, in words.
    snapshot: String,
    /// The paths the core on the session's store was asked for first.
    asked_before: Vec<String>,
    path: String,
    on_the_store: Told,
    on_an_empty_store: Told,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "a stored result is found where a fresh run gives another"
        )?;
        writeln!(f, "design family: {}", self.family)?;
        writeln!(
            f,
            "a host asks one core, each alone in a request run to rest:"
        )?;
        for (at, ask) in self.asks.iter().enumerate() {
            writeln!(f, "  {}. {ask}", at + 1)?;
        }
        writeln!(
            f,
            "then a core built on that core's store, on the snapshot [{}],",
            self.snapshot
        )?;
        if !self.asked_before.is_empty() {
            writeln!(f, "  asked first, each alone, for {:?},", self.asked_before)?;
        }
        writeln!(f, "  answers {} with {:?}", self.path, self.on_the_store)?;
        write!(
            f,
            "where a core on an empty store answers {:?}",
            self.on_an_empty_store
        )
    }
}

/// What a core on an empty store tells at each compared path of a state.
struct Fresh {
    /// Each path asked alone of a core of its own: the answers compared.
    alone: Vec<Told>,
    /// The paths asked in turn of one core, as the core on a session's
    /// store is asked: the body runs its are held against.
    in_turn: Vec<Probed>,
}

/// One family walked on cores `make_core` builds.
struct Walk<'a> {
    family: &'a Family,
    make_core: &'a dyn Fn(Store) -> Core,
    /// Every path compared, in the order a core is asked for them.
    paths: Vec<&'a Path>,
    fresh: BTreeMap<State, Fresh>,
    reached: Reached,
}

impl Walk<'_> {
    fn core_on(&self, store: Store) -> Core {
        (self.make_core)(store)
    }

    fn fresh(&mut self, state: &State) {
        if self.fresh.contains_key(state) {
            return;
        }
        let inputs = || self.family.inputs(state);
        let empty = || self.core_on(Store::default());
        let alone = |path| asked_in_turn(empty(), inputs(), &[path]).remove(0).told;
        let fresh = Fresh {
            alone: self.paths.iter().copied().map(alone).collect(),
            in_turn: asked_in_turn(empty(), inputs(), &self.paths),
        };
        self.fresh.insert(state.clone(), fresh);
    }

    /// The paths asked before the one at `at`, unless a core on the
    /// session's store asked for that one alone answers it as `told` too.
    fn asked_before(
        &self,
        session: &Session,
        state: &State,
        at: usize,
        told: &Told,
    ) -> Vec<String> {
        let core = self.core_on(session.store().0);
        let alone = asked_in_turn(core, self.family.inputs(state), &[self.paths[at]]).remove(0);
        match alone.told == *told {
            true => Vec::new(),
            false => self.paths[..at].iter().copied().map(shown).collect(),
        }
    }

    /// Compares every path of every state after the session of `asks`.
    fn compare_after(&mut self, asks: &[Ask]) -> Result<(), Box<Mismatch>> {
        let family = self.family;
        let session = Session::held(family, self.core_on(Store::default()), asks);
        self.reached.session();
        for state in family.states() {
            self.fresh(&state);
            let (store, stored_solves) = session.store();
            let on_the_store =
                asked_in_turn(self.core_on(store), family.inputs(&state), &self.paths);
            for (at, on_the_store) in on_the_store.iter().enumerate() {
                let fresh = &self.fresh[&state];
                if on_the_store.told != fresh.alone[at] {
                    let told = &on_the_store.told;
                    return Err(Box::new(Mismatch {
                        family: family.name,
                        asks: asks.iter().map(|ask| family.described_ask(ask)).collect(),
                        snapshot: family.described(&state),
                        asked_before: self.asked_before(&session, &state, at, told),
                        path: shown(self.paths[at]),
                        on_the_store: told.clone(),
                        on_an_empty_store: fresh.alone[at].clone(),
                    }));
                }
                self.reached.compared(&Compared {
                    asks,
                    state: &state,
                    path: self.paths[at],
                    on_the_store,
                    on_an_empty_store: &fresh.in_turn[at],
                    stored_solves,
                    places: &family.places,
                });
            }
        }
        Ok(())
    }
}

/// Every session of `length` asks among `choices`, in the order of a
/// counter whose digits are the asks.
fn sessions(choices: &[Ask], length: u32) -> impl Iterator<Item = Vec<Ask>> + '_ {
    let count = choices.len().pow(length);
    (0..count).map(move |mut number| {
        let mut asks = Vec::new();
        for _ in 0..length {
            asks.push(choices[number % choices.len()].clone());
            number /= choices.len();
        }
        asks
    })
}

/// Walks every session of one to `longest` asks over `family` on cores
/// `make_core` builds; what the walk reached, or the first mismatch.
pub fn walk(
    family: &Family,
    make_core: &dyn Fn(Store) -> Core,
    longest: u32,
) -> Result<Reached, Box<Mismatch>> {
    let mut walk = Walk {
        family,
        make_core,
        paths: family.compared().collect(),
        fresh: BTreeMap::new(),
        reached: Reached::default(),
    };
    let choices = family.asks();
    for length in 1..=longest {
        for asks in sessions(&choices, length) {
            walk.compare_after(&asks)?;
        }
    }
    Ok(walk.reached)
}

mod tests {
    use super::sessions;

    #[test]
    fn the_sessions_of_a_length_are_every_sequence_of_that_many_choices() {
        let family = crate::store_validity::families::cells_behind_a_guard();
        let choices = &family.asks()[..3];
        let of_two: Vec<_> = sessions(choices, 2).collect();
        assert_eq!(of_two.len(), 9);
        let distinct = (0..9).all(|a| (0..a).all(|b| of_two[a] != of_two[b]));
        assert!(distinct, "{of_two:?}");
    }
}
