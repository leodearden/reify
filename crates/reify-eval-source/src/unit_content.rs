//! What a unit of source means, as one hash: the content a unit is compared
//! and keyed by. It holds no definition name and no source position: the
//! compiled tree's hash covers neither, and its references are local to it.

use reify_core::hash::ContentHash;
use reify_core::{DefinitionName, InstancePath, PathName, PathStep, ValueCellId};
use reify_ir::CompiledExpr;

use crate::reference_table::{
    InstanceQuery, Reference, ReferenceRead, ReferenceRoot, ReferenceTable,
};

/// The version of the built-in code a unit's operators and built-in
/// functions run, folded into every unit's content. Bump it when what a
/// built-in computes changes.
const BUILT_IN_CODE_VERSION: u64 = 1;

/// A unit's content: equal for two units that mean the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnitContent(ContentHash);

impl UnitContent {
    pub fn hash(self) -> ContentHash {
        self.0
    }
}

/// The content of the unit whose compiled tree is `tree` and whose
/// references are `references`.
pub(crate) fn content(tree: &CompiledExpr, references: &ReferenceTable) -> UnitContent {
    let parts = [
        ContentHash::of_u64(BUILT_IN_CODE_VERSION),
        tree.content_hash,
    ]
    .into_iter()
    .chain(references.iter().map(reference_content));
    UnitContent(ContentHash::combine_all(parts))
}

fn reference_content(reference: &Reference) -> ContentHash {
    let Reference {
        id,
        root,
        steps,
        read,
    } = reference;
    ContentHash::combine_all([
        id_content(id),
        root_content(root),
        read_content(read),
        steps_content(steps),
    ])
}

fn id_content(id: &ValueCellId) -> ContentHash {
    ContentHash::of_str(&id.entity).combine(ContentHash::of_str(&id.member))
}

fn root_content(root: &ReferenceRoot) -> ContentHash {
    match root {
        ReferenceRoot::Instance => ContentHash::of_u64(0),
        ReferenceRoot::Writer => ContentHash::of_u64(1),
        ReferenceRoot::Binder(id) => ContentHash::of_u64(2).combine(id_content(id)),
    }
}

fn read_content(read: &ReferenceRead) -> ContentHash {
    match read {
        ReferenceRead::Value => ContentHash::of_u64(0),
        ReferenceRead::Presence => ContentHash::of_u64(1),
        ReferenceRead::Query(query) => {
            ContentHash::of_u64(2).combine(ContentHash::of_u64(match query {
                InstanceQuery::Children => 0,
                InstanceQuery::Members => 1,
                InstanceQuery::Descendants => 2,
            }))
        }
        ReferenceRead::ArgumentUnknown { parameter } => {
            ContentHash::of_u64(3).combine(ContentHash::of_str(parameter.as_str()))
        }
    }
}

/// The steps through the one text form of a path, after a fixed root.
fn steps_content(steps: &[PathStep]) -> ContentHash {
    let root = DefinitionName::new(
        None,
        PathName::new("unit").unwrap_or_else(|e| panic!("`unit` is an identifier: {e:?}")),
    );
    let path = InstancePath::from_steps(root, steps.to_vec()).unwrap_or_else(|e| {
        panic!("a typed reference opens a value only before a member: {steps:?}: {e:?}")
    });
    ContentHash::of_str(&path.to_string())
}
