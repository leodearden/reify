//! The second pass of the lowering. Once every definition's table of the
//! program exists, each definition's compiled units are finished into its
//! units of source: their references typed against the tables, and their
//! content computed.

use std::collections::HashMap;

use reify_core::{DefinitionName, ModuleName, Type};

use crate::definition_list::{Definition, LoweredDefinition};
use crate::member_kind::MemberKind;
use crate::member_table::{DeclaredType, Member, MemberTable};
use crate::module_context::{ModuleContext, ModuleSet};
use crate::reference_table::{self, Roots, Standing, Tables};
use crate::unit::{PendingUnit, Unit, Units};
use crate::unit_content;

/// The definitions `lowered`, each with its units finished. The steps of a
/// reference may reach a definition of `stdlib`, the standard library's
/// finished part; every definition's module is one of `modules`.
pub(crate) fn finish(
    lowered: Vec<LoweredDefinition>,
    stdlib: &[Definition],
    modules: &ModuleSet<'_, '_>,
) -> Vec<Definition> {
    let (tables, pending): (Vec<(DefinitionName, MemberTable)>, Vec<Vec<PendingUnit>>) = lowered
        .into_iter()
        .map(|definition| {
            let LoweredDefinition { name, table } = definition;
            ((name, table.members), table.pending)
        })
        .unzip();
    let index = Index::new(
        tables
            .iter()
            .map(|(name, members)| (name, members))
            .chain(stdlib.iter().map(|d| (&d.name, &d.members))),
        modules,
    );
    let units: Vec<Units> = pending
        .into_iter()
        .map(|units| {
            Units::new(
                units
                    .into_iter()
                    .map(|unit| finished(unit, &index))
                    .collect(),
            )
        })
        .collect();
    tables
        .into_iter()
        .zip(units)
        .map(|((name, members), units)| Definition {
            name,
            members,
            units,
            uses: Vec::new(),
        })
        .collect()
}

fn finished(pending: PendingUnit, index: &Index<'_, '_, '_>) -> Unit {
    let PendingUnit { compiled, frame } = pending;
    let roots = Roots {
        instance: &frame.instance,
        writer: frame.writer.as_ref(),
        text: frame.text.as_ref(),
    };
    let references = reference_table::typed(&compiled.references, &compiled.expr, &roots, index);
    let text = index
        .modules
        .module(frame.text.as_ref())
        .unwrap_or_else(|| {
            panic!(
                "a unit of `{}` is written in a module of the program",
                frame.instance.name().as_str()
            )
        });
    Unit {
        content: unit_content::content(&compiled.expr, &references, text, index.modules),
        references,
        tree: compiled.expr,
    }
}

/// Every member table of the program, with the module declaring each
/// definition, where the names its members' types are written in bind.
struct Index<'i, 'p, 'm> {
    tables: HashMap<&'i DefinitionName, (&'i MemberTable, &'p ModuleContext<'m>)>,
    modules: &'i ModuleSet<'p, 'm>,
}

impl<'i, 'p, 'm> Index<'i, 'p, 'm> {
    fn new(
        tables: impl Iterator<Item = (&'i DefinitionName, &'i MemberTable)>,
        modules: &'i ModuleSet<'p, 'm>,
    ) -> Self {
        let tables = tables
            .map(|(name, members)| {
                let declaring = modules.module(name.module()).unwrap_or_else(|| {
                    panic!(
                        "the definition `{}` is declared in a module of the program",
                        name.name().as_str()
                    )
                });
                (name, (members, declaring))
            })
            .collect();
        Self { tables, modules }
    }

    /// What `member`, of a definition declared in `module`, stands at.
    fn standing(&self, member: &Member, module: &ModuleContext<'_>) -> Standing {
        match (member.kind, &member.declared_type) {
            (MemberKind::Sub, DeclaredType::Definition(definition)) => {
                Standing::Instance(definition.clone())
            }
            (MemberKind::Collection, DeclaredType::Definition(definition)) => {
                Standing::Collection(definition.clone())
            }
            (MemberKind::Cell, DeclaredType::Value(ty)) => self.value_in(module, ty),
            _ => Standing::Opaque,
        }
    }

    /// What a value of `ty`, written in `module`, stands at: a value, or a
    /// list of values, of a definition the program lists.
    fn value_in(&self, module: &ModuleContext<'_>, ty: &Type) -> Standing {
        let listed = |written: &str| {
            module
                .sub_target(written)
                .map(|target| target.name)
                .filter(|name| self.tables.contains_key(name))
        };
        match ty {
            Type::StructureRef(written) => {
                listed(written).map_or(Standing::Opaque, Standing::Value)
            }
            Type::List(element) | Type::Set(element) | Type::Keyed(element) => match &**element {
                Type::StructureRef(written) => {
                    listed(written).map_or(Standing::Opaque, Standing::Values)
                }
                _ => Standing::Opaque,
            },
            _ => Standing::Opaque,
        }
    }

    /// What the member `name` of `table` stands at: a top-level member
    /// first, then one inside a branch. A name several arms of a match group
    /// declare is a cluster, which the walk does not see into.
    fn member_in(
        &self,
        table: &MemberTable,
        name: &str,
        module: &ModuleContext<'_>,
    ) -> Option<Standing> {
        let named = |member: &&Member| member.name.as_ref().is_some_and(|n| n.as_str() == name);
        if let Some(member) = table.iter().find(named) {
            return Some(self.standing(member, module));
        }
        table.iter().find_map(|member| {
            let mut found = member
                .branches
                .iter()
                .filter_map(|branch| self.member_in(branch, name, module));
            let first = found.next()?;
            match (member.kind, found.next()) {
                (MemberKind::MatchGroup, Some(_)) => Some(Standing::Opaque),
                _ => Some(first),
            }
        })
    }
}

impl Tables for Index<'_, '_, '_> {
    fn member(&self, definition: &DefinitionName, name: &str) -> Option<Standing> {
        let (table, module) = self.tables.get(definition)?;
        self.member_in(table, name, module)
    }

    fn value(&self, module: Option<&ModuleName>, ty: &Type) -> Standing {
        match self.modules.module(module) {
            Some(module) => self.value_in(module, ty),
            None => Standing::Opaque,
        }
    }
}
