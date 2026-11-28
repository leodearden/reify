//! What a unit of source means, as one hash: the content a unit is compared
//! and keyed by. It holds no definition name and no source position.

use reify_core::hash::ContentHash;
use reify_ir::CompiledExpr;

/// A unit's content: equal for two units that mean the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnitContent(ContentHash);

impl UnitContent {
    pub fn hash(self) -> ContentHash {
        self.0
    }
}

/// The content of the unit whose compiled tree is `tree`.
pub(crate) fn content(tree: &CompiledExpr) -> UnitContent {
    UnitContent(tree.content_hash)
}
