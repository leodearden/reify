//! This crate's failures, in its own terms (contract 9): a code, and a
//! description the host reads back by its type.
//!
//! The first code is `no-kind-supplied` (PRD 5.4): a member that no kind
//! evaluates, because its row of the table of member kinds is empty, or
//! because it is under a guard θ₂ (#10648) owns: at or below an else branch
//! or a match arm, or one of several declarations of a name; or a cell
//! whose unit asks something no kind of this crate evaluates yet, which
//! names it (PRD 5.5); or something a sub's declarer wrote for it with no
//! unit. A member whose presence is undetermined answers the code of
//! [`crate::presence`], a description of its own.
//!
//! A list collection's count answers a code of its own where the collection
//! is present but its count is not given (`count-not-given`), is given by
//! more than one count constraint (`count-given-more-than-once`), or is
//! negative (`count-negative`): D13 item 2.

use reify_eval_core::Hash128;
use reify_eval_source::MemberKind;

use crate::content::content_of;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InstanceFailure {
    NoKindSupplied {
        member: MemberKind,
        /// Under a guard θ₂ (#10648) owns: in an alternative, or one of
        /// several declarations of a name where any is guarded.
        under_guard: bool,
    },
    NotBuilt(Unbuilt),
    Count(CountFailure),
}

impl InstanceFailure {
    pub fn code(&self) -> &'static str {
        match self {
            InstanceFailure::NoKindSupplied { .. } | InstanceFailure::NotBuilt(_) => {
                "no-kind-supplied"
            }
            InstanceFailure::Count(CountFailure::NotGiven) => "count-not-given",
            InstanceFailure::Count(CountFailure::GivenMoreThanOnce) => "count-given-more-than-once",
            InstanceFailure::Count(CountFailure::Negative) => "count-negative",
        }
    }

    pub(crate) fn content(&self) -> Hash128 {
        content_of(self)
    }
}

/// Why a present list collection has no count of its elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CountFailure {
    /// Its one count constraint is absent: the guard it is under is false.
    NotGiven,
    /// More than one count constraint is written for it.
    GivenMoreThanOnce,
    /// Its count is negative.
    Negative,
}

/// What a cell's unit may ask that no kind of this crate evaluates yet,
/// each with the leaf that builds it; and what a sub's declarer wrote that
/// the second output built no unit for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unbuilt {
    /// A constructor call, which makes an instance (#10651).
    MakingAnInstance,
    /// A call of a function written in source, the standard library's
    /// included (#10651).
    UserFunction,
    /// `undetermined`, `constrained` or `partially_determined` (#10661).
    StateTest,
    /// A selector, or a node typed geometry, feature or selector, a
    /// parameter read into its instance's value included (#10611).
    SelectorOrGeometry,
    /// A purpose's reflective query on its subject, or the reflective list
    /// of cells the old engine expands one to (#10657).
    PurposeReflection,
    /// A meta access, which the evaluator cannot answer without the meta
    /// blocks no cell is given (#10865).
    MetaAccess,
    /// An instance read as a value where no `as-value` is read: a read the
    /// second output's walk did not type as an instance, such as one of a
    /// match arm's cluster (#10648); or an argument the arguments verdict
    /// judges whose member is an instance.
    InstanceAsValue,
    /// A read through a binder (#10652).
    ReadThroughBinder,
    /// A step that opens a cell's value as an instance, or a member read on
    /// a structure value that the second output's walk did not type
    /// (#10652).
    OpeningAValue,
    /// The unknown an `auto` argument stands for (#10655, #10656).
    ArgumentUnknown,
    /// Something a sub's declarer wrote for it that the second output built
    /// no unit for: an argument, or a member or guard written in its
    /// braces, where no one scope binds the names written there, a bare name
    /// of the braces binding two definitions.
    WrittenWithNoUnit,
}
