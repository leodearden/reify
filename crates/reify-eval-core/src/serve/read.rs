//! A read ask: each item served in order. A ref's target is settled at
//! once with its content where its answer is known, otherwise it awaits
//! the node it names; a child item goes to the child server, which may
//! find the request in conflict with what the run declared.

use std::sync::Arc;

use crate::content::Content;
use crate::declaration::Declaration;
use crate::declared_children::{Conflict, DeclaredChildren};
use crate::dependence::Dependence;
use crate::index::{Index, StateId};
use crate::outcome::Outcome;
use crate::path_table::{PathId, PathTable};
use crate::record::Reading;
use crate::reference::Ref;
use crate::resolve::{Target, target};
use crate::rested_on::Read;
use crate::serve::child;
use crate::wanted::Wanted;

/// The reading of `wanted`, asked by the node at `reader` declared
/// `declaration`, whose run has declared `by_run`, in the state `state`
/// whose index is `index`.
pub(crate) fn serve(
    reader: PathId,
    state: StateId,
    declaration: &Declaration,
    wanted: Arc<[Wanted]>,
    by_run: &DeclaredChildren,
    paths: &mut PathTable,
    index: &Index,
) -> Result<Reading, Conflict> {
    let mut reading = Reading::new(Arc::clone(&wanted), state);
    for item in wanted.iter() {
        match item {
            Wanted::Ref(r) => serve_ref(reader, declaration, r, paths, index, &mut reading),
            Wanted::Child(step, child) => {
                child::serve(reader, step, child, by_run, paths, index, &mut reading)?;
            }
        }
    }
    Ok(reading)
}

fn serve_ref(
    reader: PathId,
    declaration: &Declaration,
    r: &Ref,
    paths: &mut PathTable,
    index: &Index,
    reading: &mut Reading,
) {
    let (place, through) = target(reader, declaration, r, paths, index);
    settle(place, through, reading, index);
}

/// Settles what `place`, reached through the declarers `through`, each
/// with the content of its declaration, holds in `index` where it is
/// known: an input, a constant and nothing never depend on a substitution.
/// A node not yet answered there is awaited.
pub(crate) fn settle(
    place: Target,
    through: Vec<(PathId, Content)>,
    reading: &mut Reading,
    index: &Index,
) {
    match place {
        Target::Absent => {
            let content = Content::absent();
            reading.settled(Outcome::Absent, content, Dependence::NONE, None, through);
        }
        Target::Input(key) => {
            let (outcome, content) = match index.input(&key) {
                Some(input) => (input.outcome(), Content::of_input(input)),
                None => (Outcome::Absent, Content::absent()),
            };
            let read = Some(Read::Input(key));
            reading.settled(outcome, content, Dependence::NONE, read, through);
        }
        Target::Constant(constant) => {
            let content = Content::of_input(&constant);
            reading.settled(constant.outcome(), content, Dependence::NONE, None, through);
        }
        Target::Node(node) => match index.entry(node) {
            Some(entry) => {
                let (outcome, read) = (entry.outcome.clone(), Some(Read::Node(node)));
                reading.settled(outcome, entry.content, entry.dependence, read, through);
            }
            None => reading.awaits(node, through),
        },
    }
}
