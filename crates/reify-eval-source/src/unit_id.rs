//! The id that names a unit of source: its position in its definition's
//! units.

/// A unit's position in its definition's [`Units`](crate::Units). Only the
/// lowering that fills the units mints one, so a definition's table and its
/// units agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UnitId(u32);

impl UnitId {
    /// The id of the unit at `index` of its definition's units.
    pub(crate) fn at(index: usize) -> Self {
        Self(
            u32::try_from(index)
                .unwrap_or_else(|_| panic!("a definition has fewer than 2^32 units: {index}")),
        )
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }
}
