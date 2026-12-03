//! The oracle: what a core on an empty store tells at each compared path
//! of a state of a family, worked out once per state.

use std::collections::BTreeMap;

use reify_eval_core::{Core, Path, Store};

use super::family::{Family, State};
use super::probe::{Probed, Told, asked_in_turn};

/// What a core on an empty store tells at each compared path of a state,
/// in the order `Family::compared` gives them.
pub struct Fresh {
    /// Each path asked alone of a core of its own: the answers compared.
    pub alone: Vec<Told>,
    /// The paths asked in turn of one core, as a core holding results is
    /// asked: what it took to tell each, which a core holding results is
    /// held against.
    pub in_turn: Vec<Probed>,
}

/// The fresh answers of each state of `family` asked for so far, on cores
/// `make_core` builds.
pub struct FreshAnswers<'a> {
    family: &'a Family,
    make_core: &'a dyn Fn(Store) -> Core,
    paths: Vec<&'a Path>,
    of_state: BTreeMap<State, Fresh>,
}

impl<'a> FreshAnswers<'a> {
    pub fn new(family: &'a Family, make_core: &'a dyn Fn(Store) -> Core) -> Self {
        Self {
            family,
            make_core,
            paths: family.compared().collect(),
            of_state: BTreeMap::new(),
        }
    }

    /// What a core on an empty store tells at each path of `state`.
    pub fn of(&mut self, state: &State) -> &Fresh {
        let Self {
            family,
            make_core,
            paths,
            of_state,
        } = self;
        of_state.entry(state.clone()).or_insert_with(|| {
            let inputs = || family.inputs(state);
            let empty = || make_core(Store::default());
            let alone = |path| asked_in_turn(empty(), inputs(), &[path]).remove(0).told;
            Fresh {
                alone: paths.iter().copied().map(alone).collect(),
                in_turn: asked_in_turn(empty(), inputs(), paths),
            }
        })
    }
}
