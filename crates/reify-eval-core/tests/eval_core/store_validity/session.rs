//! A session a host holds with one core over a family: paths asked one
//! after the other, each alone in a request run to rest and then ended,
//! each on a snapshot of the family the host makes by editing the one it
//! asked on before.

use std::collections::BTreeMap;

use reify_eval_core::{Budget, Core, Demand, Kind, Snapshot, Store, StoredResult};

use super::family::{Ask, Family, State};
use crate::toy;

pub struct Session {
    core: Core,
    /// Each snapshot made so far, held, by its state.
    snapshots: BTreeMap<State, Snapshot>,
    /// The state last asked on.
    last: Option<State>,
}

impl Session {
    /// The session that made `asks` in order of `core`.
    pub fn held(family: &Family, core: Core, asks: &[Ask]) -> Self {
        let mut session = Self {
            core,
            snapshots: BTreeMap::new(),
            last: None,
        };
        for ask in asks {
            session.ask(family, ask);
        }
        session
    }

    fn ask(&mut self, family: &Family, ask: &Ask) {
        let snapshot = self.snapshot(family, &ask.state);
        let demand = Demand::of([ask.path.clone()]);
        let request = self.core.evaluate(&snapshot, demand, Budget::unlimited());
        self.core.run();
        self.core.take_events();
        self.core.end(request);
        self.last = Some(ask.state.clone());
    }

    /// The snapshot `state` is: the one made for it before, or else the
    /// snapshot last asked on, edited; the first is made whole.
    fn snapshot(&mut self, family: &Family, state: &State) -> Snapshot {
        if let Some(made) = self.snapshots.get(state) {
            return made.clone();
        }
        let made = match &self.last {
            Some(last) => self.snapshots[last].edit(family.edit(last, state)),
            None => self.core.snapshot(family.inputs(state)),
        };
        self.snapshots.insert(state.clone(), made.clone());
        made
    }

    /// The session's store, to build another core on, without the boxes
    /// of the toy kernel, which live in this core's resource; and how
    /// many results of the toy solve it holds.
    pub fn store(&self) -> (Store, usize) {
        let mut solves = 0;
        let store = self.core.selected_store(|result: &StoredResult| {
            solves += usize::from(result.kind() == toy::Solve::ID);
            result.kind() != toy::Shape::ID
        });
        (store, solves)
    }
}
