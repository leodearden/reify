//! Which place a read names, and what a path is declared as (contract
//! 2.1, 7.1-7.4).

use std::sync::Arc;

use crate::content::Content;
use crate::declaration::{Binding, Declaration};
use crate::index::{Declared, Entry, Index};
use crate::input::{Input, InputKey};
use crate::kinds::Kinds;
use crate::outcome::Outcome;
use crate::path::Root;
use crate::path_table::{PathId, PathTable};
use crate::reference::Ref;
use crate::step::Step;

/// What a ref names: nothing, a snapshot input, a constant a declaration
/// holds, or a node of the reader's snapshot.
pub(crate) enum Target {
    Absent,
    Input(InputKey),
    Constant(Input),
    Node(PathId),
}

/// The place `r` names when read by the node at `reader` whose declaration
/// is `declaration`. A passed binding moves to the declarer, whose
/// declaration the index holds (its answer, or its running body, declared
/// the child), carrying the steps still to take; the walk ends at an
/// input, a constant or a place. An unset binding names nothing; a
/// snapshot input or a constant declares no children, so steps below one
/// name nothing; a binding relative to the declarer names nothing on a
/// root, which has no declarer. With the place comes each declarer whose
/// declaration a passed binding was read through, in order: a read the
/// reader's index entry records, not its key (PRD 13.2 point 30).
pub(crate) fn target<'a>(
    reader: PathId,
    declaration: &'a Declaration,
    r: &'a Ref,
    paths: &mut PathTable,
    index: &'a Index,
) -> (Target, Vec<PathId>) {
    let (mut node, mut declaration, mut name) = (reader, declaration, r.binding_name());
    let mut steps = r.steps().to_vec();
    let mut through = Vec::new();
    loop {
        let declarer = paths.parent(node).map(|(declarer, _)| declarer);
        let place = match (declaration.binding(name), declarer) {
            (Some(Binding::Input(key)), _) if steps.is_empty() => Target::Input(key.clone()),
            (Some(Binding::Constant(constant)), _) if steps.is_empty() => {
                Target::Constant(constant.clone())
            }
            (None | Some(Binding::Input(_) | Binding::Constant(_)), _)
            | (Some(Binding::Declarer(_) | Binding::Passed(_)), None) => Target::Absent,
            (Some(Binding::Declarer(place)), Some(declarer)) => {
                let below = place.iter().chain(&steps);
                Target::Node(below.fold(declarer, |at, step| paths.child(at, step)))
            }
            (Some(Binding::Passed(passed)), Some(declarer)) => {
                through.push(declarer);
                declaration = index
                    .declaration(declarer)
                    .expect("a declarer's answer or its run's first child filed its declaration");
                steps = passed.steps().iter().chain(&steps).cloned().collect();
                name = passed.binding_name();
                node = declarer;
                continue;
            }
        };
        return (place, through);
    }
}

/// What a path below a node is declared as in a state.
pub(crate) enum DeclaredBelow {
    /// A child a run or lookup declared: as that run declared it, however
    /// the run ends (contract 7.1).
    ByRun(Declared),
    /// Any other path: as its parent's answer gives it at its step, with
    /// that answer's dependence and run declarers.
    ByParent(Declared<Outcome<Declaration>>),
}

/// What the path at `path`, at `step` below `parent`, is declared as in
/// `index`: as a run or lookup in this state declared it; else as the
/// parent's answer records its run declared it, with that answer's
/// dependence; else as the parent's answer gives it at its step. None
/// where no run in this state declared it and its parent is unanswered.
pub(crate) fn declared_below(
    path: PathId,
    parent: PathId,
    step: &Step,
    index: &Index,
    kinds: &Kinds,
) -> Option<DeclaredBelow> {
    if let Some(declared) = index.declared_by_run(path) {
        return Some(DeclaredBelow::ByRun(declared.clone()));
    }
    let answer = index.entry(parent)?;
    if let Some(declared) = recorded(parent, step, answer) {
        return Some(DeclaredBelow::ByRun(declared));
    }
    let declaration = declaration_of(step, answer, kinds);
    Some(DeclaredBelow::ByParent(Declared {
        read: declared_content(&declaration),
        declaration,
        dependence: answer.dependence,
        run_declarers: answer.run_declarers.clone(),
    }))
}

/// What the child at `step` below `parent`, answered `answer`, was
/// declared as by the run that produced that answer, as its record holds
/// it, with that answer's dependence; none where the run declared nothing
/// there.
pub(crate) fn recorded(parent: PathId, step: &Step, answer: &Entry) -> Option<Declared> {
    let declaration = answer.children_declared.at(step)?;
    Some(Declared {
        read: Content::of_declaration(declaration),
        declaration: Arc::clone(declaration),
        dependence: answer.dependence,
        run_declarers: answer.run_declarers.with_declarer(parent),
    })
}

/// What the child at `step` below a node answered `entry` is, where no run
/// declared it: the declaration its kind gives for that step; absent where
/// it gives none, where the node is absent, or where its value is not of
/// its kind's `Out`, as only a supposed value can be; the node's failure
/// where it failed (design decision).
pub(crate) fn declaration_of(step: &Step, entry: &Entry, kinds: &Kinds) -> Outcome<Declaration> {
    match (&entry.outcome, &entry.declaration) {
        (Outcome::Failure(failure), _) => Outcome::Failure(failure.clone()),
        (Outcome::Value(value), Some(node)) => {
            let kind = kinds
                .get(node.kind())
                .expect("a node with a declaration has a kind the core was built with");
            if !kind.is_out(&**value) {
                return Outcome::Absent;
            }
            kind.declares(&**value, step)
                .map_or(Outcome::Absent, Outcome::of)
        }
        (Outcome::Value(_), None) => {
            unreachable!(
                "a value in the index was produced by a body or supposed at a node, whose \
                 declaration is filed with it"
            )
        }
        (Outcome::Absent, _) => Outcome::Absent,
    }
}

/// What the root `root` is declared as: its snapshot input in `index`,
/// read with the typed read a body uses (decision D11), absent if there is
/// none.
pub(crate) fn root_declaration(root: &Root, index: &Index) -> Outcome<Declaration> {
    let input = index.input(&InputKey::Root(root.clone()));
    let declared = input.map_or(Outcome::Absent, Input::outcome);
    declared.downcast::<Declaration>()
}

/// The content of what a node was declared as, read as its own
/// declaration: a declaration's, a failure's, or absent's.
pub(crate) fn declared_content(declared: &Outcome<Declaration>) -> Content {
    match declared {
        Outcome::Value(declaration) => Content::of_declaration(declaration),
        Outcome::Failure(failure) => Content::of_failure(failure),
        Outcome::Absent => Content::absent(),
    }
}
