//! The walk in which the host leaves each request live until its next ask
//! has run to rest, and holds only the snapshot it last asked on: a
//! snapshot it edits from that one then inherits what that one kept
//! (contract 4.4). For every session of up to a given number of asks,
//! shortest first, and every state of the family, one core makes the
//! session and then asks for every path of that state in turn. Every
//! answer the host is told, in the session and after it, is compared with
//! what a core on an empty store tells there. The first difference is the
//! walk's result.

use std::fmt;

use reify_eval_core::{Core, Path, Store};

use super::family::{Ask, Family, State};
use super::fresh::FreshAnswers;
use super::probe::Told;
use super::session::{Ending, Session};
use super::walk::sessions;

/// An answer a host is told, asking one core with each request left live
/// until the next, otherwise than a core on an empty store tells it.
#[derive(Debug)]
pub struct Mismatch {
    family: &'static str,
    /// Each ask in words, the last being the one answered otherwise.
    asks: Vec<String>,
    told: Told,
    on_an_empty_store: Told,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "an answer is told where a fresh run gives another")?;
        writeln!(f, "design family: {}", self.family)?;
        writeln!(
            f,
            "a host asks one core, each alone in a request run to rest and left live until \
             the next has run to rest, each on a snapshot edited from the one asked on before:"
        )?;
        for (at, ask) in self.asks.iter().enumerate() {
            writeln!(f, "  {}. {ask}", at + 1)?;
        }
        write!(
            f,
            "the last is answered {:?} where a core on an empty store answers {:?}",
            self.told, self.on_an_empty_store
        )
    }
}

/// What an inheriting walk reached, counted, so that a walk in which no
/// snapshot told anything it inherited shows.
#[derive(Debug, Default)]
pub struct Reached {
    sessions: u64,
    compared: u64,
    /// Told on a snapshot edited from the one asked on before, with no
    /// body run and no store probed, where a core on an empty store asked
    /// for the same paths in turn runs a body.
    told_from_what_was_inherited: u64,
}

impl Reached {
    fn counts(&self) -> [(&'static str, u64); 3] {
        [
            ("sessions", self.sessions),
            ("answers compared", self.compared),
            (
                "told from what was inherited",
                self.told_from_what_was_inherited,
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

/// One family walked on cores `make_core` builds.
struct Walk<'a> {
    family: &'a Family,
    make_core: &'a dyn Fn(Store) -> Core,
    /// Every path compared, in the order a core is asked for them.
    paths: Vec<&'a Path>,
    fresh: FreshAnswers<'a>,
    reached: Reached,
}

impl Walk<'_> {
    /// Makes the session of `asks` on one core and then asks it for every
    /// path of `state` in turn, comparing every answer told.
    fn compare_after(&mut self, asks: &[Ask], state: &State) -> Result<(), Box<Mismatch>> {
        let edited = asks.last().is_some_and(|last| last.state != *state);
        let then = self.paths.iter().map(|path| Ask {
            state: state.clone(),
            path: (*path).clone(),
        });
        let every_ask: Vec<_> = asks.iter().cloned().chain(then).collect();
        let core = (self.make_core)(Store::default());
        let mut session = Session::new(core, Ending::AtTheNextAsk);
        for (at, ask) in every_ask.iter().enumerate() {
            let probed = session.ask(self.family, ask);
            let compared = self
                .paths
                .iter()
                .position(|path| **path == ask.path)
                .expect("a session asks only for compared paths");
            let fresh = self.fresh.of(&ask.state);
            if probed.told != fresh.alone[compared] {
                return Err(Box::new(Mismatch {
                    family: self.family.name,
                    asks: every_ask[..=at]
                        .iter()
                        .map(|ask| self.family.described_ask(ask))
                        .collect(),
                    told: probed.told,
                    on_an_empty_store: fresh.alone[compared].clone(),
                }));
            }
            let inherited = probed.body_runs == 0
                && probed.store_lookups == 0
                && fresh.in_turn[compared].body_runs > 0;
            let after_the_session = at >= asks.len();
            self.reached.compared += 1;
            self.reached.told_from_what_was_inherited +=
                u64::from(edited && after_the_session && inherited);
        }
        Ok(())
    }
}

/// Walks every session of one to `longest` asks over `family` on cores
/// `make_core` builds, leaving each request live until the next; what the
/// walk reached, or the first mismatch.
pub fn walk(
    family: &Family,
    make_core: &dyn Fn(Store) -> Core,
    longest: u32,
) -> Result<Reached, Box<Mismatch>> {
    let mut walk = Walk {
        family,
        make_core,
        paths: family.compared().collect(),
        fresh: FreshAnswers::new(family, make_core),
        reached: Reached::default(),
    };
    let choices = family.asks();
    for length in 1..=longest {
        for asks in sessions(&choices, length) {
            walk.reached.sessions += 1;
            for state in family.states() {
                walk.compare_after(&asks, &state)?;
            }
        }
    }
    Ok(walk.reached)
}
