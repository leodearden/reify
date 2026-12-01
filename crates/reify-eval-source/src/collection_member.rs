//! What a member says of collections: whether a collection is a list or
//! keyed, with its entries; which list collection a count constraint gives
//! the count of; and what a forall block ranges over. And the collections a
//! definition's table writes, which the lowering recognises those against.

use reify_ast::{MemberDecl, SubDecl, TypeExprKind};
use reify_core::{DefinitionName, PathKey, PathName, PathStep, SourceSpan};

use crate::group::held_branches;
use crate::module_context::ModuleContext;
use crate::unit::Argument;

/// What a collection, a count constraint or a forall block says of
/// collections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionMember {
    /// A list collection: how many elements it has is its count cell's
    /// value, which its count constraint gives.
    List,
    /// A keyed collection: one element per entry, in source order.
    Keyed(Vec<KeyedEntry>),
    /// A count constraint, the source of the count cell of the list
    /// collection `collection`.
    Count { collection: PathName },
    /// A forall block, over the collection the member steps `over` reach
    /// from the instance; `None` when what it ranges over is not such a
    /// collection, which is not built.
    Forall { over: Option<Vec<PathStep>> },
}

/// One entry of a keyed collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyedEntry {
    pub key: PathKey,
    /// The arguments the entry's braces write, their guards numbered among
    /// the entry's own braces guards.
    pub arguments: Vec<Argument>,
}

/// A collection the definition's table writes.
pub(crate) struct WrittenCollection {
    pub(crate) name: String,
    pub(crate) list: bool,
    /// The definition of its elements; `None` when the name it is written
    /// with resolves to none.
    pub(crate) element: Option<DefinitionName>,
    pub(crate) span: SourceSpan,
}

/// The collections a definition's table writes, its own and the ones it
/// inherits, inside group branches too; gathered before its members are
/// lowered, since a count constraint or a forall block may be written before
/// its collection.
#[derive(Default)]
pub(crate) struct TableCollections {
    collections: Vec<WrittenCollection>,
}

impl TableCollections {
    /// Add the collections `members`, written in a body of the module
    /// `names`, write.
    pub(crate) fn gather<'d>(
        &mut self,
        members: impl IntoIterator<Item = &'d MemberDecl>,
        names: &ModuleContext<'_>,
    ) {
        for decl in members {
            if let MemberDecl::Sub(sub) = decl
                && let Some(list) = list_or_keyed(sub)
            {
                let element = element_written(sub);
                self.collections.push(WrittenCollection {
                    name: sub.name.clone(),
                    list,
                    element: names.sub_target(element).map(|target| target.name),
                    span: sub.span,
                });
            }
            self.gather(held_branches(decl).into_iter().flatten(), names);
        }
    }

    /// The names of the list collections.
    pub(crate) fn lists(&self) -> Vec<&str> {
        self.collections
            .iter()
            .filter(|collection| collection.list)
            .map(|collection| collection.name.as_str())
            .collect()
    }

    /// The collection named `name`, a list or keyed.
    pub(crate) fn named(&self, name: &str) -> Option<&WrittenCollection> {
        self.collections
            .iter()
            .find(|collection| collection.name == name)
    }

    /// Where the collection `name`, one the table writes, is written.
    pub(crate) fn span_of(&self, name: &str) -> SourceSpan {
        self.named(name).map_or_else(
            || panic!("`{name}` is a collection the table writes"),
            |collection| collection.span,
        )
    }
}

/// Whether `sub` is a list collection (`true`) or a keyed one (`false`);
/// `None` for a single sub.
pub(crate) fn list_or_keyed(sub: &SubDecl) -> Option<bool> {
    if sub.is_collection {
        Some(true)
    } else if !sub.keyed_members.is_empty() {
        Some(false)
    } else {
        None
    }
}

/// The name `sub`'s element, or for a single sub its definition, is written
/// with: a keyed sub `name : Keyed<Element>`'s `Element`, else its written
/// target.
pub(crate) fn element_written(sub: &SubDecl) -> &str {
    if sub.keyed_members.is_empty() {
        return &sub.structure_name;
    }
    match sub.type_args.first().map(|argument| &argument.kind) {
        Some(TypeExprKind::Named { name, .. }) => name,
        _ => &sub.structure_name,
    }
}
