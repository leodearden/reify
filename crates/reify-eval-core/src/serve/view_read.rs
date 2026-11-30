//! A read through a view (contract 6). The view is opened on its first
//! read: each item of its substitution names a place relative to the
//! opener, as the opener's own reads do, and no two name one place. Each
//! read through it is resolved relative to the opener in the same way, and
//! answered in the view's own index.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::content::Content;
use crate::declaration::Declaration;
use crate::failure::Failure;
use crate::index::{Index, StateId, Supposed};
use crate::outcome::Outcome;
use crate::path_table::{PathId, PathTable};
use crate::record::Reading;
use crate::reference::Ref;
use crate::resolve::{Target, target};
use crate::serve::read;
use crate::substitution::Substitution;
use crate::wanted::Wanted;

/// The body that opened a view, which every ref of the view is relative
/// to: its path, its declaration and its own state's index.
pub(crate) struct Opener<'a> {
    pub path: PathId,
    pub declaration: &'a Declaration,
    pub index: &'a Index,
}

impl Opener<'_> {
    /// The place `r` names when the opener reads it, and the declarers a
    /// passed binding was read through on the way.
    fn target(&self, r: &Ref, paths: &mut PathTable) -> (Target, Vec<PathId>) {
        target(self.path, self.declaration, r, paths, self.index)
    }
}

/// What a view supposes: the outcome at each place, and each declarer a
/// passed binding was read through as its substitution's refs named their
/// places, in item order.
pub(crate) struct Opened {
    pub supposed: BTreeMap<PathId, Supposed>,
    pub through: Vec<PathId>,
}

/// The outcome supposed at each place `substitution` names, read by
/// `opener` in its own state, with the declarers its refs walked through.
/// An item whose ref names no node's place, or a place an earlier item
/// names, is the opener's failure (contract 6: what a view substitutes has
/// exactly one path).
pub(crate) fn open(
    opener: &Opener<'_>,
    substitution: &Substitution,
    paths: &mut PathTable,
) -> Result<Opened, Failure> {
    let mut supposed = BTreeMap::new();
    let mut walked = Vec::new();
    for (r, outcome) in substitution.items() {
        let not_supposable = || Failure::NotSupposable { at: r.clone() };
        let (Target::Node(place), through) = opener.target(r, paths) else {
            return Err(not_supposable());
        };
        walked.extend(through);
        if supposed.contains_key(&place) {
            return Err(not_supposable());
        }
        let erased = match outcome {
            Outcome::Value(input) => input.outcome(),
            Outcome::Failure(failure) => Outcome::Failure(failure.clone()),
            Outcome::Absent => Outcome::Absent,
        };
        let content = Content::of_supposed(outcome);
        supposed.insert(
            place,
            Supposed {
                outcome: erased,
                content,
            },
        );
    }
    Ok(Opened {
        supposed,
        through: walked,
    })
}

/// The reading of `wanted` through the view `view`, which supposes
/// `substitution` and whose index is `view_index`, asked by `opener`.
pub(crate) fn serve(
    opener: &Opener<'_>,
    substitution: &Substitution,
    wanted: Arc<[Wanted]>,
    paths: &mut PathTable,
    view: StateId,
    view_index: &Index,
) -> Reading {
    let mut reading = Reading::through(Arc::clone(&wanted), view, substitution.clone());
    for item in wanted.iter() {
        let Wanted::Ref(r) = item else {
            unreachable!("a read through a view names a place, and declares no child")
        };
        let (place, through) = opener.target(r, paths);
        read::settle(place, through, &mut reading, view_index);
    }
    reading
}
