//! The seam between this crate's kinds and the core's body interface (PRD
//! 5.1 rule 8): the only file that builds what a body returns (`Produced`,
//! `Outcome`, `Failure`), and the only one that may call `read_all`. A core
//! task that changes those types edits this file and `host/core_calls`
//! only.
//!
//! The claim of determinism (PRD 5.4, rule 8): no kind of this crate opens a
//! view or uses what was there last time, so every result follows from its
//! reads alone.
//!
//! What each helper promises:
//! - `need`: the value at a ref, or what the body answers instead: absent
//!   where the ref names nothing, blocked by the ref where it failed;
//! - `optional`: the value at a ref, or none where the ref names nothing;
//!   blocked by the ref where it failed;
//! - `value` and `passed_on`: the body answers a value it made, or one it
//!   read, unchanged;
//! - `read_cells`: what each of a batch of refs gave, read as cells in one
//!   request: a cell's defined value, its undefined value's cause, absent,
//!   a node that is no cell, a node whose presence is undetermined with its
//!   class, or failed;
//! - `read_each`: what each of a batch of refs gave, read as `T` in one
//!   request: a value, absent, presence undetermined with its class, or
//!   failed, a value of another type included;
//! - `failures_at`: what each of a batch of refs, read in one request,
//!   answered: a failure, presence undetermined with its class, or an
//!   answer, whatever the type of a value there;
//! - `blocked_by`: the body answers that what it read at a ref failed;
//! - `failed`: the body answers this crate's own failure, described;
//! - `absent`: the body answers that its node is not there, a member whose
//!   guard is false (first used by θ₁, #10647);
//! - `presence_undetermined`: the body answers that whether its node is
//!   there is undetermined, described (first used by θ₁, #10647).
//!
//! `Answered` is what one read of a cell gave, in the adapter's terms: a
//! defined value, an undefined one with its cause, nothing there, a node
//! whose presence is undetermined, a failure the reader is blocked by, or a
//! node that is no cell. Presence undetermined is decoded here, once, for
//! every batched read.

use std::sync::Arc;

use reify_eval_core::{Cx, Description, Failure, KindId, Outcome, Produced, Ref, Value, Wanted};

use crate::cause::{Class, Undefined};
use crate::cell_result::CellResult;
use crate::failure::InstanceFailure;
use crate::presence::PresenceUndetermined;

/// What one read of a `T` gave.
pub(crate) enum Read<T> {
    Value(Arc<T>),
    Absent,
    PresenceUndetermined(Class),
    Failed,
}

/// What one read of a cell gave.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Answered {
    Value(reify_ir::Value),
    Undefined(Undefined),
    Absent,
    PresenceUndetermined(Class),
    Failed,
    NotACell,
}

/// What one read gave, whatever the type of a value there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fate {
    Answered,
    PresenceUndetermined(Class),
    Failed,
}

pub(crate) async fn need<T: Value, Out: Value>(cx: &Cx, at: &Ref) -> Result<Arc<T>, Produced<Out>> {
    match optional::<T, Out>(cx, at).await? {
        Some(value) => Ok(value),
        None => Err(Produced::Outcome(Outcome::Absent)),
    }
}

pub(crate) async fn optional<T: Value, Out: Value>(
    cx: &Cx,
    at: &Ref,
) -> Result<Option<Arc<T>>, Produced<Out>> {
    match cx.read::<T>(at).await {
        Outcome::Value(value) => Ok(Some(value)),
        Outcome::Absent => Ok(None),
        Outcome::Failure(_) => Err(blocked_by(at.clone())),
    }
}

pub(crate) async fn read_cells(cx: &Cx, at: &[Ref]) -> Vec<Answered> {
    cx.read_all::<CellResult>(&wanted(at))
        .await
        .into_iter()
        .map(|outcome| match outcome {
            Outcome::Value(cell) => match &cell.undefined {
                Some(undefined) => Answered::Undefined(undefined.clone()),
                None => Answered::Value(cell.value.clone()),
            },
            Outcome::Absent => Answered::Absent,
            Outcome::Failure(Failure::WrongType { .. }) => Answered::NotACell,
            Outcome::Failure(failure) => match presence_undetermined_class(&failure) {
                Some(class) => Answered::PresenceUndetermined(class),
                None => Answered::Failed,
            },
        })
        .collect()
}

pub(crate) async fn read_each<T: Value>(cx: &Cx, at: &[Ref]) -> Vec<Read<T>> {
    cx.read_all::<T>(&wanted(at))
        .await
        .into_iter()
        .map(|outcome| match outcome {
            Outcome::Value(value) => Read::Value(value),
            Outcome::Absent => Read::Absent,
            Outcome::Failure(failure) => match presence_undetermined_class(&failure) {
                Some(class) => Read::PresenceUndetermined(class),
                None => Read::Failed,
            },
        })
        .collect()
}

/// Read as cells: a value of another type, which the typed read answers
/// as a wrong type, is an answer, as `read_cells` treats a node that is no
/// cell.
pub(crate) async fn failures_at(cx: &Cx, at: &[Ref]) -> Vec<Fate> {
    cx.read_all::<CellResult>(&wanted(at))
        .await
        .into_iter()
        .map(|outcome| match outcome {
            Outcome::Failure(Failure::WrongType { .. }) | Outcome::Value(_) | Outcome::Absent => {
                Fate::Answered
            }
            Outcome::Failure(failure) => match presence_undetermined_class(&failure) {
                Some(class) => Fate::PresenceUndetermined(class),
                None => Fate::Failed,
            },
        })
        .collect()
}

/// The class of `failure` where it says a node's presence is undetermined.
fn presence_undetermined_class(failure: &Failure) -> Option<Class> {
    match failure {
        Failure::Described { description, .. } => description
            .read::<PresenceUndetermined>()
            .map(|undetermined| undetermined.class),
        _ => None,
    }
}

fn wanted(at: &[Ref]) -> Vec<Wanted> {
    at.iter().cloned().map(Wanted::Ref).collect()
}

pub(crate) fn blocked_by<T: Value>(at: Ref) -> Produced<T> {
    Produced::Outcome(Outcome::Failure(Failure::BlockedBy { at }))
}

pub(crate) fn value<T: Value>(value: T) -> Produced<T> {
    Produced::Outcome(Outcome::of(value))
}

pub(crate) fn passed_on<T: Value>(value: Arc<T>) -> Produced<T> {
    Produced::Outcome(Outcome::Value(value))
}

pub(crate) fn absent<T: Value>() -> Produced<T> {
    Produced::Outcome(Outcome::Absent)
}

pub(crate) fn presence_undetermined<T: Value>(
    kind: KindId,
    undetermined: &PresenceUndetermined,
) -> Produced<T> {
    Produced::Outcome(Outcome::Failure(Failure::Described {
        kind,
        code: PresenceUndetermined::CODE,
        description: Description::of(undetermined.clone(), undetermined.content()),
    }))
}

pub(crate) fn failed<T: Value>(kind: KindId, failure: &InstanceFailure) -> Produced<T> {
    Produced::Outcome(Outcome::Failure(Failure::Described {
        kind,
        code: failure.code(),
        description: Description::of(failure.clone(), failure.content()),
    }))
}
