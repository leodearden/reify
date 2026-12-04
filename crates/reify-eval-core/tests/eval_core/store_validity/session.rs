//! A session a host holds with one core over a family: paths asked one
//! after the other, each alone in a request run to rest, each on a
//! snapshot of the family the host makes by editing the one it asked on
//! before.

use std::collections::BTreeMap;

use reify_eval_core::{Core, Kind, Request, Snapshot, Store, StoredResult};

use super::family::{Ask, Family, State};
use super::probe::{Probed, asked};
use crate::toy;

/// When the host ends each ask's request.
#[derive(Clone, Copy, PartialEq)]
pub enum Ending {
    /// Once the ask has run to rest. The host holds every snapshot it
    /// made, so going back to one finds its index.
    AtRest,
    /// Once the next ask has run to rest, so that a snapshot edited from
    /// the last one inherits what that one kept (contract 4.4). The host
    /// holds only the snapshot it last asked on, so going back to another
    /// makes it again by an edit.
    AtTheNextAsk,
}

pub struct Session {
    core: Core,
    ending: Ending,
    /// Each snapshot the host holds, by its state.
    snapshots: BTreeMap<State, Snapshot>,
    /// The state last asked on.
    last: Option<State>,
    /// The request of the last ask, while it is left live.
    live: Option<Request>,
}

impl Session {
    pub fn new(core: Core, ending: Ending) -> Self {
        Self {
            core,
            ending,
            snapshots: BTreeMap::new(),
            last: None,
            live: None,
        }
    }

    /// The session that made `asks` in order of `core`, ending each
    /// request as `ending` says.
    pub fn held(family: &Family, core: Core, ending: Ending, asks: &[Ask]) -> Self {
        let mut session = Self::new(core, ending);
        for ask in asks {
            session.ask(family, ask);
        }
        session
    }

    /// Asks for `ask`'s path alone in a request on its snapshot, run to
    /// rest; what it came to.
    pub fn ask(&mut self, family: &Family, ask: &Ask) -> Probed {
        let snapshot = self.snapshot(family, &ask.state);
        let (probed, request) = asked(&mut self.core, &snapshot, &ask.path);
        match self.ending {
            Ending::AtRest => self.core.end(request),
            Ending::AtTheNextAsk => {
                if let Some(before) = self.live.replace(request) {
                    self.core.end(before);
                }
                self.snapshots.retain(|state, _| *state == ask.state);
            }
        }
        self.last = Some(ask.state.clone());
        probed
    }

    /// The snapshot `state` is: the one the host holds for it, or else the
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
