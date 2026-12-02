//! The debug mode's check (contract 4.4, PRD 5.5 check 3): a final answer
//! told is re-derived from its snapshot's index. Its own declaration is
//! worked out again, from its parent's answer or its root input; one that
//! is not a node's is the answer. Otherwise the store is followed from the
//! node's recipe, each stored request served against the index, where every
//! item must already be answered, to the result filed at the chain's end.
//! Facts about paths that are never stored, and answers a view-opener's
//! records give, get no verdict.

use std::sync::Arc;

use crate::content::Content;
use crate::declaration::Declaration;
use crate::declared_children::DeclaredChildren;
use crate::event::Rederived;
use crate::failure::Failure;
use crate::index::{Entry, Index, NodeKey};
use crate::key::Key;
use crate::kinds::Kinds;
use crate::limit_check;
use crate::outcome::{Erased, Outcome};
use crate::path_table::PathTable;
use crate::resolve::{declaration_of, root_declaration};
use crate::serve;
use crate::store::{Store, Stored};

/// What re-deriving an answer found.
pub(crate) enum Verdict {
    Agrees,
    Disagrees(Rederived),
    /// The answer is not one re-derivation can check: a fact about paths,
    /// never stored (a ring's "cycle", a failure of the depth setting), or
    /// an answer a view-opener's run or records give.
    Unchecked,
}

/// Re-derives `entry`, the final answer told at `key`, from `index`, its
/// state's, following `store` without counting a lookup.
pub(crate) fn rederive(
    key: NodeKey,
    entry: &Entry,
    kinds: &Kinds,
    store: &Store,
    index: &Index,
    paths: &mut PathTable,
) -> Verdict {
    let too_deep = matches!(entry.outcome, Outcome::Failure(Failure::TooDeep { .. }));
    if entry.reads.is_empty() || entry.opened_view || too_deep {
        return Verdict::Unchecked;
    }
    let Some(declared) = declared(key, entry, kinds, index, paths) else {
        return Verdict::Unchecked;
    };
    let declaration = match declared {
        Outcome::Value(declaration) => declaration,
        Outcome::Failure(failure) => {
            let content = Content::of_failure(&failure);
            return compare(entry, Outcome::Failure(failure), content);
        }
        Outcome::Absent => return compare(entry, Outcome::Absent, Content::absent()),
    };
    if limit_check::depth(paths.depth(key.path), index.limits()).is_some() {
        return Verdict::Unchecked;
    }
    follow(key, entry, declaration, kinds, store, index, paths)
}

/// What the node at `key` is declared as: a root by its snapshot input; a
/// child its parent's run declared, which may be answered while that run
/// still goes on, as `entry`'s own declaration, which only that run gives;
/// any other child by its parent's answer at its step. None for a child a
/// run declared whose answer has no declaration.
fn declared(
    key: NodeKey,
    entry: &Entry,
    kinds: &Kinds,
    index: &Index,
    paths: &PathTable,
) -> Option<Outcome<Declaration>> {
    let Some((parent, step)) = paths.parent(key.path) else {
        let root = paths
            .as_root(key.path)
            .expect("a path with no parent is a root");
        return Some(root_declaration(root, index));
    };
    match index.entry(parent) {
        Some(parent) if !parent.children_declared.contains(step) => {
            Some(declaration_of(step, parent, kinds))
        }
        _ => entry.declaration.clone().map(Outcome::Value),
    }
}

/// Follows `store` from the recipe of the node at `key`, declared
/// `declaration`, to the result filed at the chain's end, and compares it,
/// after the children setting, with `entry`.
fn follow(
    key: NodeKey,
    entry: &Entry,
    declaration: Arc<Declaration>,
    kinds: &Kinds,
    store: &Store,
    index: &Index,
    paths: &mut PathTable,
) -> Verdict {
    let Some(kind) = kinds.get(declaration.kind()) else {
        return Verdict::Unchecked;
    };
    let mut at = Key::of_recipe(kind.recipe());
    let mut children = DeclaredChildren::default();
    loop {
        let wanted = match store.probe(at) {
            None => return Verdict::Disagrees(Rederived::NothingFiled),
            Some(Stored::RestedOn(_)) => return Verdict::Unchecked,
            Some(Stored::Result(result)) => {
                let found = Entry {
                    declaration: Some(declaration),
                    children_declared: children.into_steps(),
                    ..Entry::settled(result.outcome.clone(), result.content, entry.dependence)
                };
                let found = limit_check::children(found, index.limits(), kinds);
                return compare(entry, found.outcome, found.content);
            }
            Some(Stored::Next(wanted)) => Arc::clone(wanted),
        };
        let served = serve::read::serve(
            key.path,
            key.state,
            &declaration,
            wanted,
            &children,
            paths,
            index,
        );
        let reading = match served {
            Ok(reading) => reading,
            Err(conflict) => {
                let step = conflict.step;
                return Verdict::Disagrees(Rederived::ChildConflict { step });
            }
        };
        if let Some(node) = reading.awaited().first() {
            return Verdict::Disagrees(Rederived::Unanswered(paths.path(*node)));
        }
        let mut answers = reading.reply(index);
        answers.record_children(&mut children);
        at = at.then(answers.wanted(), answers.contents());
    }
}

/// Whether `entry` agrees with the answer re-derived, `outcome` of
/// `content`.
fn compare(entry: &Entry, outcome: Outcome<Erased>, content: Content) -> Verdict {
    if content == entry.content {
        Verdict::Agrees
    } else {
        Verdict::Disagrees(Rederived::Outcome(outcome))
    }
}
