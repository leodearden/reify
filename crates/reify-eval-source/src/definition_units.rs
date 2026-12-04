//! The second pass of the lowering. Once every definition's table of the
//! program exists, each definition's compiled units are finished into its
//! units of source: their references typed against the tables, and their
//! content computed; and what it uses is recorded.

use std::collections::HashMap;

use reify_core::{DefinitionName, Diagnostic, ModuleName, Type};

use crate::definition_list::{Definition, LoweredDefinition};
use crate::member_kind::MemberKind;
use crate::member_table::{DeclaredType, LoweredTable, Member, MemberTable, Visibility};
use crate::module_context::{ModuleContext, ModuleSet};
use crate::reference_table::{self, ForbiddenReads, MemberView, Roots, Standing, Tables};
use crate::unit::{PendingUnit, Unit, Units};
use crate::unit_content::{self, FunctionContents};
use crate::uses;

/// The definitions `lowered`, each with its units finished and its uses
/// recorded. The steps of a reference may reach a definition of `stdlib`, the
/// standard library's finished part; every definition's module is one of
/// `modules`. A defect found typing a unit's references goes to
/// `diagnostics`.
pub(crate) fn finish<'p, 'm>(
    lowered: Vec<LoweredDefinition>,
    stdlib: &[Definition],
    modules: &ModuleSet<'p, 'm>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<Definition> {
    let mut tables = Vec::with_capacity(lowered.len());
    let mut pending = Vec::with_capacity(lowered.len());
    let mut used = Vec::with_capacity(lowered.len());
    for LoweredDefinition { name, table, marks } in lowered {
        let LoweredTable {
            members,
            pending: units,
            type_arguments,
            sub_edges: _,
        } = table;
        used.push(uses::uses(
            &name,
            &members,
            &type_arguments,
            &units,
            modules,
        ));
        tables.push((name, marks, members));
        pending.push(units);
    }
    let index = Index::new(
        tables
            .iter()
            .map(|(name, _, members)| (name, members))
            .chain(stdlib.iter().map(|d| (&d.name, &d.members))),
        modules,
    );
    let mut functions = FunctionContents::default();
    let units: Vec<Units> = pending
        .into_iter()
        .map(|units| {
            Units::new(
                units
                    .into_iter()
                    .map(|unit| finished(unit, &index, &mut functions, diagnostics))
                    .collect(),
            )
        })
        .collect();
    tables
        .into_iter()
        .zip(units)
        .zip(used)
        .map(|(((name, marks, members), units), uses)| Definition {
            name,
            members,
            units,
            uses,
            marks,
        })
        .collect()
}

fn finished<'m>(
    pending: PendingUnit,
    index: &Index<'_, '_, 'm>,
    functions: &mut FunctionContents<'m>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Unit {
    let PendingUnit {
        compiled,
        constructs: _,
        frame,
        reader,
        span,
    } = pending;
    let roots = Roots {
        instance: &frame.instance,
        writer: frame.writer.as_ref(),
        text: frame.text.as_ref(),
        braces_lets: &frame.braces_lets,
        element: frame.element.as_ref(),
    };
    let mut reports = ForbiddenReads {
        reader: reader.words(&frame.instance),
        span,
        diagnostics,
    };
    let references = reference_table::typed(
        &compiled.references,
        &compiled.expr,
        &roots,
        index,
        &mut reports,
    );
    reference_table::missing_reads(
        &compiled.missing_members,
        &compiled.expr,
        &roots,
        index,
        &mut reports,
    );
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
        content: unit_content::content(
            &compiled.expr,
            &references,
            &roots,
            text,
            index.modules,
            functions,
        ),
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

    /// What `member`, of a definition declared in `module`, stands at. Its
    /// value type is written where the member is.
    fn standing(&self, member: &Member, module: &'p ModuleContext<'m>) -> Standing {
        match (member.kind, &member.declared_type) {
            (MemberKind::Sub, DeclaredType::Definition(definition)) => {
                Standing::Instance(definition.clone())
            }
            (MemberKind::Collection, DeclaredType::Definition(definition)) => {
                Standing::Collection(definition.clone())
            }
            (MemberKind::Cell, DeclaredType::Value(ty)) => {
                self.value_in(member.written_in(module, self.modules), ty)
            }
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

    /// The member `name` of `table`: a top-level member first, then one
    /// inside a branch. A name several arms of a match group declare is a
    /// cluster, which the walk does not see into; it is a private `let` when
    /// any arm's is.
    fn member_in(
        &self,
        table: &MemberTable,
        name: &str,
        module: &'p ModuleContext<'m>,
    ) -> Option<MemberView> {
        let named = |member: &&Member| member.name.as_ref().is_some_and(|n| n.as_str() == name);
        if let Some(member) = table.iter().find(named) {
            return Some(MemberView {
                standing: self.standing(member, module),
                private_let: is_private_let(member),
                braces_lets: braces_lets(member),
            });
        }
        table.iter().find_map(|member| {
            let found: Vec<MemberView> = member
                .branches
                .iter()
                .filter_map(|branch| self.member_in(branch, name, module))
                .collect();
            let private_let = found.iter().any(|view| view.private_let);
            let mut found = found.into_iter();
            let first = found.next()?;
            let standing = match (member.kind, found.next()) {
                (MemberKind::MatchGroup, Some(_)) => Standing::Opaque,
                _ => first.standing,
            };
            Some(MemberView {
                standing,
                private_let,
                braces_lets: first.braces_lets,
            })
        })
    }
}

/// The names of the `let`s the braces of `member`, a sub, declare and hold,
/// those in their `where` blocks included: the cells of its braces' table
/// the braces do not reject, as they reject every `param`.
fn braces_lets(member: &Member) -> Vec<String> {
    let mut lets = Vec::new();
    if let Some(table) = &member.braces {
        held_cell_names(table, &mut lets);
    }
    lets
}

/// The name of each cell of `table` the braces it is written in do not
/// reject, those its branches hold included.
fn held_cell_names(table: &MemberTable, into: &mut Vec<String>) {
    for member in table {
        if matches!(member.kind, MemberKind::Cell | MemberKind::GeometryMember)
            && !member.rejected
            && let Some(name) = &member.name
        {
            into.push(name.as_str().to_string());
        }
        for branch in &member.branches {
            held_cell_names(branch, into);
        }
    }
}

/// Whether `member` is a `let` that is not `pub` (spec 7.4): a value or
/// geometry cell that is not visible from outside its instance.
fn is_private_let(member: &Member) -> bool {
    matches!(member.kind, MemberKind::Cell | MemberKind::GeometryMember)
        && member.visibility == Visibility::Private
}

impl Tables for Index<'_, '_, '_> {
    fn member(&self, definition: &DefinitionName, name: &str) -> Option<MemberView> {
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
