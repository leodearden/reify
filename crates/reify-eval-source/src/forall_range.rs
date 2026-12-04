//! What a forall block ranges over: a list or keyed collection named alone,
//! of the instance that declares the block or of the writer of the braces it
//! is written in, or the values of a range of `Int` or a list.

use reify_ast::Expr;
use reify_compiler::{
    CompiledSourceUnit, ElementStanding, ReferenceRead, ReferenceRoot, SourceStep, SourceUnitNames,
};
use reify_core::{DefinitionName, Diagnostic, PathStep, Type};
use reify_ir::{CompiledExpr, CompiledExprKind};

use crate::module_context::identifier;
use crate::reference_table::ElementOf;
use crate::unit::{Reader, UnitScope, UnitSink};
use crate::unit_id::UnitId;

/// What a forall block ranges over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForallOver {
    /// The collection the member steps reach from `root`.
    Collection {
        root: CollectionRoot,
        steps: Vec<PathStep>,
    },
    /// The values of this unit: a range of `Int`, or a list.
    Values(UnitId),
}

/// The instance a forall block's collection steps start from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CollectionRoot {
    /// The instance that declares the block: in braces, the sub's or the
    /// entry's element.
    Instance,
    /// The writer of the braces the block is written in.
    Writer,
}

/// What a forall block ranges over, as the lowering finds it.
pub(crate) enum Ranged {
    /// A collection, named alone.
    Collection(RangedOver),
    /// The values of the unit `unit`, each of type `value`.
    Values { unit: UnitId, value: Type },
}

impl Ranged {
    /// What the block's variable stands at as its constraint compiles, and
    /// what it names in that constraint's frame.
    pub(crate) fn standing(&self) -> (ElementStanding<'_>, ElementOf) {
        match self {
            Self::Collection(over) => (
                ElementStanding::Instance(&over.written),
                ElementOf::Instance(over.element.clone()),
            ),
            Self::Values { value, .. } => (
                ElementStanding::Value(value),
                ElementOf::Value(value.clone()),
            ),
        }
    }

    /// What the block's member says it ranges over.
    pub(crate) fn over(self) -> ForallOver {
        match self {
            Self::Collection(over) => ForallOver::Collection {
                root: over.root,
                steps: vec![PathStep::Member(identifier(&over.collection))],
            },
            Self::Values { unit, .. } => ForallOver::Values(unit),
        }
    }
}

/// The collection a forall block ranges over, named alone.
pub(crate) struct RangedOver {
    root: CollectionRoot,
    collection: String,
    /// The definition of its elements.
    element: DefinitionName,
    /// The name its elements' definition has in the compile scope.
    written: String,
}

/// What a forall block written over `collection`, compiled once in `own`,
/// ranges over: a collection named alone, or the values of a range of `Int`
/// or a list, whose compile becomes a unit of `units`. `None` when it is
/// neither.
pub(crate) fn ranged(
    collection: &Expr,
    own: &UnitScope<'_, '_>,
    units: &mut UnitSink,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Ranged> {
    let compiled = own.local.compile(collection, None, diagnostics);
    if let Some(over) = ranged_over(&compiled, own) {
        return Some(Ranged::Collection(over));
    }
    let value = value_type(&compiled.expr)?;
    let unit = own.push(compiled, Reader::ForallRange, collection.span, units);
    Some(Ranged::Values { unit, value })
}

/// The type of each value a forall block's compiled range `range` holds,
/// when the block ranges over its values: a range written with two `Int`
/// bounds, or a list.
fn value_type(range: &CompiledExpr) -> Option<Type> {
    match (&range.kind, &range.result_type) {
        (
            CompiledExprKind::RangeConstructor {
                lower: Some(lower),
                upper: Some(upper),
                ..
            },
            _,
        ) if lower.result_type == Type::Int && upper.result_type == Type::Int => Some(Type::Int),
        (_, Type::List(value)) => Some((**value).clone()),
        _ => None,
    }
}

/// The collection that `compiled`, a forall block's collection compiled in
/// `own`, names alone: where the compile resolved the name, read as a value,
/// to a list or keyed collection of the instance `own`'s names are about, or
/// of the writer of the braces they are written in, as the scope that root
/// resolves in declares it.
fn ranged_over(compiled: &CompiledSourceUnit, own: &UnitScope<'_, '_>) -> Option<RangedOver> {
    let [reference] = compiled.references.as_slice() else {
        return None;
    };
    let read_alone =
        matches!(&compiled.expr.kind, CompiledExprKind::ValueRef(id) if *id == reference.id);
    let (true, ReferenceRead::Value, [SourceStep::Member(name)]) =
        (read_alone, &reference.read, reference.steps.as_slice())
    else {
        return None;
    };
    let (root, declaring) = match (&reference.root, own.local.names) {
        (ReferenceRoot::Own, _) => (CollectionRoot::Instance, own.local.scope),
        (ReferenceRoot::Writer, SourceUnitNames::Braces { writer, .. }) => {
            (CollectionRoot::Writer, writer)
        }
        _ => return None,
    };
    if !declaring.collection_sub_names.contains(name)
        && !declaring.keyed_sub_keys.contains_key(name)
    {
        return None;
    }
    let (Type::List(written) | Type::Keyed(written)) = &compiled.expr.result_type else {
        return None;
    };
    let Type::StructureRef(written) = &**written else {
        return None;
    };
    Some(RangedOver {
        root,
        collection: name.clone(),
        element: own.definitions.constructed(written)?,
        written: written.clone(),
    })
}
