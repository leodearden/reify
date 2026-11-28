//! A definition's units of source: each expression the second output
//! compiles on its own, kept beside the member table, which names each unit
//! by its id; and how the table lowering compiles a member's units.

use reify_ast::MemberDecl;
use reify_compiler::CompiledSourceUnit;
use reify_core::{DefinitionName, Diagnostic, ModuleName, PathName, Type};
use reify_ir::CompiledExpr;

use crate::local_scope::LocalScope;
use crate::reference_table::ReferenceTable;
use crate::unit_content::UnitContent;

/// A unit's position in its definition's [`Units`]. Only the lowering that
/// fills the units mints one, so a definition's table and its units agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UnitId(u32);

impl UnitId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// One unit of source: its compiled tree, what the tree reads, and what it
/// means. Two units are equal when they mean the same.
#[derive(Debug, Clone)]
pub struct Unit {
    pub tree: CompiledExpr,
    pub references: ReferenceTable,
    pub content: UnitContent,
}

impl PartialEq for Unit {
    fn eq(&self, other: &Self) -> bool {
        self.content == other.content
    }
}

impl Eq for Unit {}

/// A definition's units, in id order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Units {
    units: Vec<Unit>,
}

impl Units {
    /// The units of one definition, the unit of id `k` at position `k`.
    pub(crate) fn new(units: Vec<Unit>) -> Self {
        Self { units }
    }

    /// The unit `id` names. Panics on an id of another definition's units
    /// that this definition has no unit at.
    pub fn get(&self, id: UnitId) -> &Unit {
        self.units.get(id.index()).unwrap_or_else(|| {
            panic!(
                "a unit id names a unit of its own definition: {} of {}",
                id.index(),
                self.units.len()
            )
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = (UnitId, &Unit)> {
        self.units
            .iter()
            .enumerate()
            .map(|(index, unit)| (unit_id(index), unit))
    }

    pub fn len(&self) -> usize {
        self.units.len()
    }

    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }
}

/// One argument a member writes: of a sub, for one of its definition's
/// parameters, or of an applied constraint definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Argument {
    pub parameter: PathName,
    pub written: ArgumentScope,
    /// Written with a guard.
    pub guarded: bool,
    /// The argument's expression; `None` where this output builds no unit
    /// for it.
    pub unit: Option<UnitId>,
}

/// Which scope an argument's names resolve in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArgumentScope {
    /// The caller's: an argument written in the call's parentheses (D10(g)).
    Call,
    /// The braces' rule (PRD 5.4): an assignment written in a sub's braces.
    Braces,
}

/// A unit compiled by the table lowering, before its references are typed
/// against the program's tables.
pub(crate) struct PendingUnit {
    pub(crate) compiled: CompiledSourceUnit,
    pub(crate) frame: UnitFrame,
}

/// Where a unit stands, as its references are typed.
pub(crate) struct UnitFrame {
    /// The definition of the instance the unit is about: its own names, and
    /// `self` outside braces, read that instance.
    pub(crate) instance: DefinitionName,
    /// The definition whose text wrote the sub's braces the unit is written
    /// in; `None` for a unit written in its instance's own text.
    pub(crate) writer: Option<DefinitionName>,
    /// The module whose text the unit is.
    pub(crate) text: Option<ModuleName>,
}

/// The units one definition's table lowering compiles, each given the id of
/// its position.
#[derive(Default)]
pub(crate) struct UnitSink {
    pending: Vec<PendingUnit>,
}

impl UnitSink {
    pub(crate) fn push(&mut self, unit: PendingUnit) -> UnitId {
        let id = unit_id(self.pending.len());
        self.pending.push(unit);
        id
    }

    pub(crate) fn into_pending(self) -> Vec<PendingUnit> {
        self.pending
    }
}

/// The unit of the member `decl`'s own expression, compiled in `local`: a
/// param's default, expected to be of the param's `declared_type`; a let's
/// value, expected to be of its type when one is written; a constraint's
/// verdict, a `Bool`. `compiled` is a let's value already compiled for its
/// type, which is not compiled again. `None` for a form with no expression of
/// its own.
pub(crate) fn own_unit(
    decl: &MemberDecl,
    declared_type: Option<&Type>,
    compiled: Option<CompiledSourceUnit>,
    local: &LocalScope<'_, '_>,
    frame: UnitFrame,
    diagnostics: &mut Vec<Diagnostic>,
    sink: &mut UnitSink,
) -> Option<UnitId> {
    let compiled = match (compiled, decl) {
        (Some(compiled), _) => compiled,
        (None, MemberDecl::Param(param)) => {
            local.compile(param.default.as_ref()?, declared_type, diagnostics)
        }
        (None, MemberDecl::Let(binding)) => {
            local.compile(&binding.value, declared_type, diagnostics)
        }
        (None, MemberDecl::Constraint(constraint)) => {
            local.compile(&constraint.expr, Some(&Type::Bool), diagnostics)
        }
        (None, _) => return None,
    };
    Some(sink.push(PendingUnit { compiled, frame }))
}

fn unit_id(index: usize) -> UnitId {
    UnitId(
        u32::try_from(index)
            .unwrap_or_else(|_| panic!("a definition has fewer than 2^32 units: {index}")),
    )
}
