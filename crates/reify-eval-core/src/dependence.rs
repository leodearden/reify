//! How far an answer depended on what views suppose (contract 6): the
//! depth of the deepest view whose substitution it depended on. None (0)
//! is an answer of the snapshot; a view opened in a state of level k is at
//! level k+1. An answer worked out from several takes the greatest.

/// The depth of the deepest view whose substitution an answer depended
/// on; also a state's own level, the depth of its view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Dependence(usize);

impl Dependence {
    /// An answer of the snapshot, or a snapshot's own level.
    pub const NONE: Self = Self(0);

    /// The level of a view opened in a state of this level.
    pub fn inside(self) -> Self {
        Self(self.0 + 1)
    }

    /// Whether an answer of this level depended on the substitution of the
    /// state at level `state` itself: in a snapshot, which supposes
    /// nothing, no answer did.
    pub fn is_own(self, state: Self) -> bool {
        state != Self::NONE && self == state
    }
}
