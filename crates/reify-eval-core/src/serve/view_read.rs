//! A read through a view (contract 6). The view is opened on its first
//! read: each item of its substitution names a place relative to the
//! opener, as the opener's own reads do, and no two name one place. Each
//! read through it is resolved relative to the opener in the same way, and
//! answered in the view's own index.
//!
//! A body evaluated under a view decides, when it opens a view, whether it
//! follows that view's trial: by what it has taken in, its declaration and
//! every read before. If any of that depended on the view's own
//! substitution, it is a different computation under each trial, and its
//! view opens inside that view. Otherwise it is the same computation as in
//! the state that view was opened in, and its node defers to its node
//! there.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::content::Content;
use crate::declaration::Declaration;
use crate::dependence::Dependence;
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

/// Where the view a body opens is opened.
pub(crate) enum Opens {
    /// In the body's own state: a snapshot, or a view whose own
    /// substitution what the body took in depended on.
    Here,
    /// Nowhere: the body is the same computation as in this state, the one
    /// its own state's view was opened in, and its node defers to its node
    /// there.
    Defers(StateId),
}

/// Where the view a body of the state whose index is `index` opens, its
/// run having depended on substitutions as deep as `reached` by what it
/// took in before.
pub(crate) fn opens(index: &Index, reached: Dependence) -> Opens {
    match index.parent() {
        Some(parent) if !reached.is_own(index.level()) => Opens::Defers(parent),
        _ => Opens::Here,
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
