//! A definition's units of source: each expression the second output
//! compiles on its own, kept beside the member table, which names each unit
//! by its id.

use reify_compiler::CompiledSourceUnit;
use reify_core::PathName;
use reify_ir::CompiledExpr;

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

fn unit_id(index: usize) -> UnitId {
    UnitId(
        u32::try_from(index)
            .unwrap_or_else(|_| panic!("a definition has fewer than 2^32 units: {index}")),
    )
}
