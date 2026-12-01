//! A definition's member table: every member it declares or inherits, in
//! order, each with its kind, declared type, visibility and the ids of its
//! units of source.

use std::collections::BTreeMap;

use reify_ast::{
    ConstraintInstDecl, Expr, ForallConstraintBody, ForallConstraintDecl, LetDecl, MemberDecl,
    PurposeApplicationDecl, SubDecl, TraitBoundRef, TypeExpr, TypeExprKind,
};
use reify_compiler::{
    CompilationScope, CompiledSourceUnit, CompiledTrait, DefaultKind, ElementBinder, ReferenceRead,
    ReferenceRoot, RequirementKind, SourceStep, SourceUnitNames, TopologyTemplate,
};
use reify_core::{
    DefinitionName, Diagnostic, DiagnosticCode, DiagnosticLabel, PathKey, PathName, PathStep,
    SourceSpan, Type,
};
use reify_ir::CompiledExprKind;

use crate::collection_counts::{self, CountRules, CountSource, ListCollection};
use crate::collection_member::{
    CollectionMember, KeyedEntry, TableCollections, element_written, list_or_keyed,
};
use crate::count_constraint;
use crate::definition_scope::DefinitionNames;
use crate::group::{self, held_branches};
use crate::guard::{self, Guard};
use crate::inherited_members::inherited_members;
use crate::local_scope::LocalScope;
use crate::member_kind::{self, MemberKind};
use crate::module_context::{ModuleContext, ModuleSet, identifier};
use crate::recursion::SubEdge;
use crate::unit::{
    self, Argument, PendingUnit, Reader, UnitFrame, UnitScope, UnitSink, WrittenBraces,
};
use crate::unit_id::UnitId;

/// One member of a definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The member's own name; `None` for a form that names nothing.
    pub name: Option<PathName>,
    pub kind: MemberKind,
    pub declared_type: DeclaredType,
    pub origin: MemberOrigin,
    /// The guard the member is written with: its trailing `where`, or for a
    /// guarded group its block's condition. The guards enclosing it are
    /// those of the groups it is written in.
    pub guard: Option<Guard>,
    pub visibility: Visibility,
    /// The member's own expression: a param's default, a let's value or a
    /// constraint's verdict; `None` for a form with none, or one this output
    /// builds no unit for.
    pub unit: Option<UnitId>,
    /// The arguments a sub or an applied constraint definition writes.
    pub arguments: Vec<Argument>,
    /// What a collection, a count constraint or a forall block says of
    /// collections; `None` for every other kind.
    pub collection: Option<CollectionMember>,
    /// The members a guarded group holds (its then-members, then its
    /// else-members) or a match group holds (one branch per arm); empty for
    /// every other kind. Which are alternatives,
    /// [`Member::branch_is_alternative`] says.
    pub branches: Vec<MemberTable>,
}

impl Member {
    /// Whether the members of this group's branch `branch` are written in
    /// an alternative: a `where` block's else branch, or any arm of a
    /// match, which θ₂ (#10648) builds. Such members, and their guards,
    /// have no units. A `where` block's then-branch is written under the
    /// block's guard alone.
    pub fn branch_is_alternative(&self, branch: usize) -> bool {
        group::is_alternative(self.kind, branch)
    }

    /// The module whose bindings the names written in this member's form
    /// resolve in, for a member of a definition declared in `declaring`: the
    /// declaring trait's module for an inherited member, else `declaring`.
    pub(crate) fn written_in<'p, 'm>(
        &self,
        declaring: &'p ModuleContext<'m>,
        modules: &ModuleSet<'p, 'm>,
    ) -> &'p ModuleContext<'m> {
        match &self.origin {
            MemberOrigin::Own => declaring,
            MemberOrigin::Inherited(declared_by) => {
                modules.module(declared_by.module()).unwrap_or_else(|| {
                    panic!(
                        "the trait `{}` is declared in a module of the program",
                        declared_by.name().as_str()
                    )
                })
            }
        }
    }
}

/// Whether a member is visible from outside the instance that has it, by
/// spec 7.4's default: a `let` is visible only when written `pub`; a param, a
/// sub, a collection and a port always are; every other form never is. The
/// `priv` modifier is the existing compile's to check, in its expression
/// compiler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Visibility {
    Public,
    Private,
}

/// What a member's form says its value is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclaredType {
    /// The form declares no type.
    None,
    /// A cell's type.
    Value(Type),
    /// The definition a sub instantiates, or a collection's element.
    Definition(DefinitionName),
    /// A port's type, or an applied constraint definition's or applied
    /// purpose's name, as written; the leaf that lowers the member resolves it.
    Written(PathName),
}

/// Where a member is declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberOrigin {
    /// In the definition's own body.
    Own,
    /// In the body of this trait, which the definition conforms to; the
    /// definition's own body declares no member of that name.
    Inherited(DefinitionName),
}

/// A definition's members, in order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MemberTable {
    members: Vec<Member>,
}

impl MemberTable {
    pub fn iter(&self) -> std::slice::Iter<'_, Member> {
        self.members.iter()
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    /// What the count rules read of this table, its branches included.
    fn count_rules(&self) -> CountRules<'_> {
        let mut rules = CountRules::default();
        self.gather_counts(&mut rules);
        rules
    }

    fn gather_counts<'t>(&'t self, rules: &mut CountRules<'t>) {
        for member in self {
            match (&member.collection, &member.name) {
                (Some(CollectionMember::List), Some(name)) => {
                    rules.lists.push(ListCollection {
                        name,
                        element: match &member.declared_type {
                            DeclaredType::Definition(definition) => Some(definition),
                            _ => None,
                        },
                    });
                }
                (Some(CollectionMember::Count { collection }), _) => {
                    rules.counts.push(CountSource {
                        collection,
                        unit: member.unit,
                    });
                }
                _ => {}
            }
            for branch in &member.branches {
                branch.gather_counts(rules);
            }
        }
    }
}

impl<'t> IntoIterator for &'t MemberTable {
    type Item = &'t Member;
    type IntoIter = std::slice::Iter<'t, Member>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A definition as its table is lowered from it: its qualified name, the
/// traits it is written to conform to, and its own body.
pub(crate) struct DefinitionBody<'a> {
    pub(crate) name: &'a DefinitionName,
    pub(crate) bounds: &'a [TraitBoundRef],
    pub(crate) members: &'a [MemberDecl],
}

/// A definition's table as lowered from its source, with the units its
/// members name, compiled; the unit of id `k` is `pending[k]`.
pub(crate) struct LoweredTable {
    pub(crate) members: MemberTable,
    pub(crate) pending: Vec<PendingUnit>,
    /// The definitions its subs' type arguments name, in the order written,
    /// each resolved where its sub is written.
    pub(crate) type_arguments: Vec<DefinitionName>,
    /// Its single subs whose definition resolves, in table order.
    pub(crate) sub_edges: Vec<SubEdge>,
}

/// The table of `definition`, declared in `module`, whose existing-compile
/// template is `template`: the members it inherits from the traits it
/// conforms to, except one whose name its own body declares, which its own
/// member stands for; then its own. Each unit is compiled as its member is
/// lowered, so the units are in table order.
pub(crate) fn lower_definition<'p, 'm>(
    definition: &DefinitionBody<'_>,
    template: &TopologyTemplate,
    module: &'p ModuleContext<'m>,
    modules: &ModuleSet<'p, 'm>,
    diagnostics: &mut Vec<Diagnostic>,
) -> LoweredTable {
    let inherited = inherited_members(
        definition.name,
        definition.bounds,
        module,
        modules,
        diagnostics,
    );
    let names = DefinitionNames::own(template, module);
    let scope = names.scope();
    let mut collections = TableCollections::default();
    collections.gather(definition.members, module);
    for member in &inherited {
        collections.gather([member.decl], member.declared_in);
    }
    let mut lowering = Lowering {
        definition: definition.name,
        template,
        names: &names,
        scope: &scope,
        modules,
        collections,
        units: UnitSink::default(),
        next_guard: 0,
        type_arguments: Vec::new(),
        sub_edges: Vec::new(),
        diagnostics,
    };
    let own_names: Vec<&str> = definition.members.iter().filter_map(member_name).collect();
    let mut members: Vec<Member> = inherited
        .iter()
        .filter(|member| member_name(member.decl).is_none_or(|name| !own_names.contains(&name)))
        .map(|member| {
            let written = WrittenIn {
                origin: MemberOrigin::Inherited(member.from.clone()),
                names: member.declared_in,
                trait_declaration: Some(member.declared_by),
                under_guard: false,
                in_alternative: false,
            };
            lowering.member(member.decl, &written)
        })
        .collect();
    let own = WrittenIn {
        origin: MemberOrigin::Own,
        names: module,
        trait_declaration: None,
        under_guard: false,
        in_alternative: false,
    };
    members.extend(lowering.table(definition.members, &own).members);
    let members = MemberTable { members };
    collection_counts::check(
        &members.count_rules(),
        &lowering.collections,
        &lowering.units,
        lowering.diagnostics,
    );
    LoweredTable {
        members,
        pending: lowering.units.into_pending(),
        type_arguments: lowering.type_arguments,
        sub_edges: lowering.sub_edges,
    }
}

/// Where the members being lowered are written.
struct WrittenIn<'l, 'm> {
    origin: MemberOrigin,
    /// The module whose bindings the members' written names resolve in.
    names: &'l ModuleContext<'m>,
    /// The trait whose body declares the members; `None` for the
    /// definition's own.
    trait_declaration: Option<&'m CompiledTrait>,
    /// Whether the members are written in a group's branch, which a guard or
    /// a match holds.
    under_guard: bool,
    /// Whether the members are at or below an else branch or a match arm,
    /// which θ₂ (#10648) builds: such a member has no units, nor has its
    /// guard.
    in_alternative: bool,
}

impl<'l, 'm> WrittenIn<'l, 'm> {
    /// Where the members of a group's branch written here are written: an
    /// `alternative` is an else branch or a match arm.
    fn in_branch(&self, alternative: bool) -> Self {
        Self {
            origin: self.origin.clone(),
            names: self.names,
            trait_declaration: self.trait_declaration,
            under_guard: true,
            in_alternative: self.in_alternative || alternative,
        }
    }
}

/// What one member's form writes: everything of its table entry but its
/// name, kind, origin, guard and visibility.
struct WrittenMember {
    declared_type: DeclaredType,
    /// A let's value, compiled to find its type, which is its unit.
    compiled: Option<CompiledSourceUnit>,
    branches: Vec<MemberTable>,
}

impl WrittenMember {
    fn new(declared_type: DeclaredType) -> Self {
        Self {
            declared_type,
            compiled: None,
            branches: Vec::new(),
        }
    }

    /// A guarded or match group, which holds its members in `branches`.
    fn group(branches: Vec<MemberTable>) -> Self {
        Self {
            declared_type: DeclaredType::None,
            compiled: None,
            branches,
        }
    }
}

/// What lowering one definition's members reads and reports into.
struct Lowering<'l> {
    definition: &'l DefinitionName,
    template: &'l TopologyTemplate,
    /// What `scope` is built on.
    names: &'l DefinitionNames<'l, 'l>,
    /// The scope the definition's expressions compile in.
    scope: &'l CompilationScope<'l>,
    /// Where the definitions a sub's braces are about are declared.
    modules: &'l ModuleSet<'l, 'l>,
    /// What a count constraint and a forall block are recognised against.
    collections: TableCollections,
    units: UnitSink,
    /// The `k` the next guard lowered takes.
    next_guard: u64,
    type_arguments: Vec<DefinitionName>,
    sub_edges: Vec<SubEdge>,
    diagnostics: &'l mut Vec<Diagnostic>,
}

impl Lowering<'_> {
    fn table(&mut self, members: &[MemberDecl], written: &WrittenIn<'_, '_>) -> MemberTable {
        MemberTable {
            members: members
                .iter()
                .map(|decl| self.member(decl, written))
                .collect(),
        }
    }

    /// The member `decl` lowers to. Its guard takes its `k` before the
    /// members a block holds are lowered, so guards are numbered pre-order.
    fn member(&mut self, decl: &MemberDecl, written: &WrittenIn<'_, '_>) -> Member {
        let name = member_name(decl);
        let own = UnitScope {
            local: own_scope(self.scope, written),
            definitions: self.names,
            frame: self.own_frame(written),
        };
        let own = (!written.in_alternative).then_some(&own);
        let guard = self.guard(decl, own);
        let form = self.written_member(decl, written);
        let table_type = match &form.declared_type {
            DeclaredType::Value(ty) => Some(ty),
            _ => None,
        };
        let existing_type = name.and_then(|name| template_cell_type(self.template, name));
        let counted = self.counted(decl);
        let kind = match counted {
            Some(_) => MemberKind::CountConstraint,
            None => member_kind::kind(decl, table_type.into_iter().chain(existing_type)),
        };
        let expected_type = table_type.filter(|ty| **ty != Type::Error).cloned();
        let (collection, unit) = match (decl, counted) {
            (_, Some((collection, count))) => self.count(collection, count, own),
            (MemberDecl::ForallConstraint(block), None) => self.forall(block, written, own),
            _ => {
                let unit = own.and_then(|own| {
                    unit::own_unit(
                        decl,
                        expected_type.as_ref(),
                        form.compiled,
                        own,
                        self.diagnostics,
                        &mut self.units,
                    )
                });
                (self.collection(decl, written, own), unit)
            }
        };
        let arguments = self.arguments(decl, written, own);
        if let MemberDecl::Sub(sub) = decl
            && !sub.is_collection
            && sub.keyed_members.is_empty()
            && let DeclaredType::Definition(target) = &form.declared_type
        {
            self.sub_edges.push(SubEdge {
                declarer: self.definition.clone(),
                target: target.clone(),
                guarded: guard.is_some() || written.under_guard,
                name: sub.name.clone(),
                span: sub.span,
            });
        }
        Member {
            name: name.map(identifier),
            kind,
            declared_type: form.declared_type,
            origin: written.origin.clone(),
            guard,
            visibility: visibility(decl),
            unit,
            arguments,
            collection,
            branches: form.branches,
        }
    }

    /// The collection `decl` gives the count of, and its count, when it is a
    /// count constraint.
    fn counted<'d>(&self, decl: &'d MemberDecl) -> Option<(&'d str, &'d Expr)> {
        let MemberDecl::Constraint(constraint) = decl else {
            return None;
        };
        count_constraint::counted(&constraint.expr, &self.collections.lists())
    }

    /// A count constraint of `collection`, whose unit is `count`, an `Int`.
    fn count(
        &mut self,
        collection: &str,
        count: &Expr,
        own: Option<&UnitScope<'_, '_>>,
    ) -> (Option<CollectionMember>, Option<UnitId>) {
        let unit = own.map(|own| {
            own.unit(
                count,
                Some(&Type::Int),
                Reader::Count(collection.to_string()),
                self.diagnostics,
                &mut self.units,
            )
        });
        let counts = CollectionMember::Count {
            collection: identifier(collection),
        };
        (Some(counts), unit)
    }

    /// What a list or keyed sub `decl` says of its collection: a keyed one
    /// its entries, each with the arguments its braces write.
    fn collection(
        &mut self,
        decl: &MemberDecl,
        written: &WrittenIn<'_, '_>,
        own: Option<&UnitScope<'_, '_>>,
    ) -> Option<CollectionMember> {
        let MemberDecl::Sub(sub) = decl else {
            return None;
        };
        if list_or_keyed(sub)? {
            return Some(CollectionMember::List);
        }
        let entries = sub
            .keyed_members
            .iter()
            .map(|entry| KeyedEntry {
                key: PathKey::new(entry.key.as_str()),
                arguments: self.written_arguments(
                    element_written(sub),
                    &sub.name,
                    &[],
                    &WrittenBraces::of_entry(entry),
                    written,
                    own,
                ),
            })
            .collect();
        Some(CollectionMember::Keyed(entries))
    }

    /// The forall block `block`: what it ranges over, and the unit of its
    /// constraint, a `Bool` about one element, which the block's variable
    /// names. It ranges over a collection when what it is written over is a
    /// collection of the table, named alone; only then, and for a constraint
    /// written with no guard of its own, is the unit built.
    fn forall(
        &mut self,
        block: &ForallConstraintDecl,
        written: &WrittenIn<'_, '_>,
        own: Option<&UnitScope<'_, '_>>,
    ) -> (Option<CollectionMember>, Option<UnitId>) {
        let over = own.and_then(|own| self.ranged_over(&block.collection, own));
        let unit = match (&over, &block.body) {
            (Some(over), ForallConstraintBody::Constraint(constraint))
                if constraint.where_clause.is_none() =>
            {
                let binder = ElementBinder {
                    name: &block.variable,
                    definition: &over.written,
                };
                let local = LocalScope {
                    element: Some(binder),
                    ..own_scope(self.scope, written)
                };
                let frame = UnitFrame {
                    element: Some(over.element.clone()),
                    ..self.own_frame(written)
                };
                let scope = UnitScope {
                    local,
                    definitions: self.names,
                    frame,
                };
                Some(scope.unit(
                    &constraint.expr,
                    Some(&Type::Bool),
                    Reader::Constraint,
                    self.diagnostics,
                    &mut self.units,
                ))
            }
            _ => None,
        };
        let over = over.map(|over| vec![PathStep::Member(identifier(&over.collection))]);
        (Some(CollectionMember::Forall { over }), unit)
    }

    /// The collection of the table that `collection`, compiled in `own`,
    /// names alone.
    fn ranged_over(&mut self, collection: &Expr, own: &UnitScope<'_, '_>) -> Option<RangedOver> {
        let compiled = own.local.compile(collection, None, self.diagnostics);
        let [reference] = compiled.references.as_slice() else {
            return None;
        };
        let read_alone =
            matches!(&compiled.expr.kind, CompiledExprKind::ValueRef(id) if *id == reference.id);
        let (true, ReferenceRoot::Own, ReferenceRead::Value, [SourceStep::Member(name)]) = (
            read_alone,
            &reference.root,
            &reference.read,
            reference.steps.as_slice(),
        ) else {
            return None;
        };
        let element = self.collections.named(name)?.element.clone()?;
        let (Type::List(written) | Type::Keyed(written)) = &compiled.expr.result_type else {
            return None;
        };
        let Type::StructureRef(written) = &**written else {
            return None;
        };
        Some(RangedOver {
            collection: name.clone(),
            element,
            written: written.clone(),
        })
    }

    /// The guard `decl` writes, numbered next. Its condition, a `Bool`,
    /// compiles in `own` when the member's units do; one that reads a member
    /// it guards is reported.
    fn guard(&mut self, decl: &MemberDecl, own: Option<&UnitScope<'_, '_>>) -> Option<Guard> {
        let condition = guard::condition(decl)?;
        let index = self.next_guard;
        self.next_guard += 1;
        let Some(own) = own else {
            return Some(Guard { index, unit: None });
        };
        let unit = own.unit(
            condition,
            Some(&Type::Bool),
            guard_reader(decl),
            self.diagnostics,
            &mut self.units,
        );
        let guarded = guarded_names(decl);
        if let Some(read) = guard::guarded_read(self.units.compiled(unit), &guarded) {
            self.diagnostics.push(
                Diagnostic::error(format!("the guard of `{read}` reads `{read}`"))
                    .with_code(DiagnosticCode::GuardReadsGuardedMember)
                    .with_label(DiagnosticLabel::new(condition.span, "this guard")),
            );
        }
        Some(Guard {
            index,
            unit: Some(unit),
        })
    }

    /// The arguments `decl` writes: a single sub's, or an applied constraint
    /// definition's. Their units compile only when the member's do, which
    /// `own` gives the scope of.
    fn arguments(
        &mut self,
        decl: &MemberDecl,
        written: &WrittenIn<'_, '_>,
        own: Option<&UnitScope<'_, '_>>,
    ) -> Vec<Argument> {
        match decl {
            MemberDecl::Sub(sub) if sub.is_collection || !sub.keyed_members.is_empty() => {
                Vec::new()
            }
            MemberDecl::Sub(sub) => self.sub_arguments(sub, written, own),
            MemberDecl::ConstraintInst(applied) => unit::call_arguments(
                &applied.args,
                &applied.name,
                own,
                |_| None,
                self.diagnostics,
                &mut self.units,
            ),
            _ => Vec::new(),
        }
    }

    /// The arguments of the single sub `sub`.
    fn sub_arguments(
        &mut self,
        sub: &SubDecl,
        written: &WrittenIn<'_, '_>,
        own: Option<&UnitScope<'_, '_>>,
    ) -> Vec<Argument> {
        self.written_arguments(
            &sub.structure_name,
            &sub.name,
            &sub.args,
            &WrittenBraces::of_sub(sub),
            written,
            own,
        )
    }

    /// The arguments `of`, a sub or a keyed entry, writes for an instance of
    /// the definition `target` names: `call`, in parentheses, then `braces`.
    /// A call-form argument is the caller's expression (D10(g)), on the
    /// definition's own names. A braces assignment follows the braces' rule
    /// (PRD 5.4): its names are the target's members, then the writer's, and
    /// `self` is the writer; the definitions it names bind as
    /// [`DefinitionNames::braces`] binds them. The assignments of braces that
    /// also declare a `let` get no unit: what they read of the let is typed
    /// only once braces lets are lowered. Nor do those of braces whose names
    /// no one scope can bind.
    fn written_arguments(
        &mut self,
        target: &str,
        of: &str,
        call: &[(String, Expr)],
        braces: &WrittenBraces<'_>,
        written: &WrittenIn<'_, '_>,
        own: Option<&UnitScope<'_, '_>>,
    ) -> Vec<Argument> {
        let target = written.names.sub_target(target);
        let parameters = target.as_ref().map(|target| target.template);
        let parameter_type = |parameter: &str| {
            parameters
                .and_then(|template| template_cell_type(template, parameter))
                .filter(|ty| **ty != Type::Error)
        };
        let braces_units_built = own.is_some() && !braces.declare_a_let();
        let braces_names = target
            .as_ref()
            .filter(|_| braces_units_built)
            .and_then(|target| {
                let declaring = self.modules.module(target.name.module())?;
                let names =
                    DefinitionNames::braces(target, declaring, self.template, written.names)?;
                Some((target, names))
            });
        let braces_scope = braces_names
            .as_ref()
            .map(|(target, names)| (*target, names, names.scope()));
        let lets = BTreeMap::new();
        let braces_scope = braces_scope
            .as_ref()
            .map(|(target, names, scope)| UnitScope {
                local: LocalScope {
                    scope,
                    names: SourceUnitNames::Braces {
                        lets: &lets,
                        writer: self.scope,
                    },
                    element: None,
                    text: written.names,
                },
                definitions: names,
                frame: UnitFrame {
                    instance: target.name.clone(),
                    writer: Some(self.definition.clone()),
                    text: written.names.name().cloned(),
                    element: None,
                },
            });
        let mut arguments = unit::call_arguments(
            call,
            of,
            own,
            parameter_type,
            self.diagnostics,
            &mut self.units,
        );
        arguments.extend(unit::braces_arguments(
            braces,
            of,
            braces_scope.as_ref(),
            parameter_type,
            self.diagnostics,
            &mut self.units,
        ));
        arguments
    }

    /// The frame of a unit written `written` about the definition's own
    /// instance.
    fn own_frame(&self, written: &WrittenIn<'_, '_>) -> UnitFrame {
        UnitFrame {
            instance: self.definition.clone(),
            writer: None,
            text: written.names.name().cloned(),
            element: None,
        }
    }

    /// The group `decl`, of kind `kind`, written here: each branch it holds
    /// lowered where it is written, in an alternative or not.
    fn group(
        &mut self,
        decl: &MemberDecl,
        kind: MemberKind,
        written: &WrittenIn<'_, '_>,
    ) -> WrittenMember {
        let branches = held_branches(decl)
            .into_iter()
            .enumerate()
            .map(|(at, members)| {
                let inside = written.in_branch(group::is_alternative(kind, at));
                self.table(members, &inside)
            })
            .collect();
        WrittenMember::group(branches)
    }

    /// What the form `decl` writes, lowered.
    fn written_member(&mut self, decl: &MemberDecl, written: &WrittenIn<'_, '_>) -> WrittenMember {
        match decl {
            MemberDecl::Param(param) => {
                WrittenMember::new(self.cell_type(&param.name, param.span, written))
            }
            MemberDecl::Let(binding) => match binding.type_expr {
                Some(_) => WrittenMember::new(self.cell_type(&binding.name, binding.span, written)),
                None => self.untyped_let(binding, written),
            },
            MemberDecl::ConstraintInst(ConstraintInstDecl { name, .. })
            | MemberDecl::PurposeApplication(PurposeApplicationDecl { name, .. }) => {
                WrittenMember::new(DeclaredType::Written(identifier(name)))
            }
            MemberDecl::Sub(sub) => {
                for argument in &sub.type_args {
                    definitions_named(argument, written.names, &mut self.type_arguments);
                }
                WrittenMember::new(self.sub_definition(sub, written.names))
            }
            MemberDecl::GuardedGroup(_) => self.group(decl, MemberKind::GuardedGroup, written),
            MemberDecl::MatchArmDeclGroup(_) => self.group(decl, MemberKind::MatchGroup, written),
            MemberDecl::Port(port) => {
                WrittenMember::new(DeclaredType::Written(identifier(&port.type_name)))
            }
            MemberDecl::Constraint(_)
            | MemberDecl::Minimize(_)
            | MemberDecl::Maximize(_)
            | MemberDecl::AssociatedType(_)
            | MemberDecl::Fn(_)
            | MemberDecl::Sketch(_)
            | MemberDecl::Connect(_)
            | MemberDecl::Chain(_)
            | MemberDecl::MetaBlock(_)
            | MemberDecl::ForallConnect(_)
            | MemberDecl::ForallConstraint(_)
            | MemberDecl::Relate(_) => WrittenMember::new(DeclaredType::None),
        }
    }

    /// The existing compile's resolution of the written type of the cell
    /// `name`: the definition's cell of that name, or for a member a trait
    /// declares and the definition has no cell of, the trait's. An
    /// unresolved type is reported and kept as [`Type::Error`].
    fn cell_type(
        &mut self,
        name: &str,
        span: SourceSpan,
        written: &WrittenIn<'_, '_>,
    ) -> DeclaredType {
        let resolved = match template_cell_type(self.template, name) {
            Some(ty) => Some(ty),
            None => written
                .trait_declaration
                .and_then(|declared| trait_cell_type(declared, name)),
        };
        match resolved {
            Some(ty) if *ty != Type::Error => DeclaredType::Value(ty.clone()),
            _ => {
                self.report(
                    DiagnosticCode::UnresolvedType,
                    format!("the type of `{name}` does not resolve"),
                    span,
                );
                DeclaredType::Value(Type::Error)
            }
        }
    }

    /// A `let` written with no type: its value compiled once, with the
    /// result type as the let's declared type. The compile is the let's
    /// unit, if it has one.
    fn untyped_let(&mut self, binding: &LetDecl, written: &WrittenIn<'_, '_>) -> WrittenMember {
        let compiled =
            own_scope(self.scope, written).compile(&binding.value, None, self.diagnostics);
        let declared_type = DeclaredType::Value(compiled.expr.result_type.clone());
        let mut form = WrittenMember::new(declared_type);
        form.compiled = Some(compiled);
        form
    }

    /// The definition `sub`, written in a body of the module `names`,
    /// instantiates: a keyed sub's element, else its written target.
    fn sub_definition(&mut self, sub: &SubDecl, names: &ModuleContext<'_>) -> DeclaredType {
        let element = element_written(sub);
        match names.sub_target(element) {
            Some(target) => DeclaredType::Definition(target.name),
            None => {
                self.report(
                    DiagnosticCode::UnknownSubStructure,
                    format!(
                        "the sub `{}` names `{element}`, which is no definition",
                        sub.name
                    ),
                    sub.span,
                );
                DeclaredType::None
            }
        }
    }

    fn report(&mut self, code: DiagnosticCode, message: String, span: SourceSpan) {
        let definition = self.definition.name().as_str();
        self.diagnostics.push(
            Diagnostic::error(format!("in `{definition}`: {message}"))
                .with_code(code)
                .with_label(DiagnosticLabel::new(span, "this member")),
        );
    }
}

/// The scope a unit written `written` compiles in when its names are those
/// of the definition `scope` describes.
fn own_scope<'s, 'm>(
    scope: &'s CompilationScope<'s>,
    written: &'s WrittenIn<'_, 'm>,
) -> LocalScope<'s, 'm> {
    LocalScope {
        scope,
        names: SourceUnitNames::Own,
        element: None,
        text: written.names,
    }
}

/// What the guard `decl` writes is the condition of, as a message names it.
fn guard_reader(decl: &MemberDecl) -> Reader {
    let guarded = match decl {
        MemberDecl::Constraint(_) => Some(Reader::Constraint),
        _ => member_name(decl).map(|name| Reader::Member(name.to_string())),
    };
    Reader::Guard(guarded.map(Box::new))
}

/// The names the guard `decl` writes guards, which are those it declares:
/// its member's own, or for a `where` block every name declared in either
/// branch, nested ones included.
fn guarded_names(decl: &MemberDecl) -> Vec<&str> {
    let mut names = Vec::new();
    declared_names(decl, &mut names);
    names
}

/// The names the form `decl` declares: its own, then those of the members
/// its branches hold.
fn declared_names<'d>(decl: &'d MemberDecl, into: &mut Vec<&'d str>) {
    into.extend(member_name(decl));
    for member in held_branches(decl).into_iter().flatten() {
        declared_names(member, into);
    }
}

/// The visibility the form `decl` gives its member ([`Visibility`]).
fn visibility(decl: &MemberDecl) -> Visibility {
    match decl {
        MemberDecl::Let(binding) if binding.is_pub => Visibility::Public,
        MemberDecl::Param(_) | MemberDecl::Sub(_) | MemberDecl::Port(_) => Visibility::Public,
        MemberDecl::Let(_)
        | MemberDecl::Constraint(_)
        | MemberDecl::ConstraintInst(_)
        | MemberDecl::PurposeApplication(_)
        | MemberDecl::Minimize(_)
        | MemberDecl::Maximize(_)
        | MemberDecl::GuardedGroup(_)
        | MemberDecl::MatchArmDeclGroup(_)
        | MemberDecl::AssociatedType(_)
        | MemberDecl::Fn(_)
        | MemberDecl::Sketch(_)
        | MemberDecl::Connect(_)
        | MemberDecl::Chain(_)
        | MemberDecl::MetaBlock(_)
        | MemberDecl::ForallConnect(_)
        | MemberDecl::ForallConstraint(_)
        | MemberDecl::Relate(_) => Visibility::Private,
    }
}

/// The name the form `decl` gives itself; `None` for a form that names
/// nothing.
fn member_name(decl: &MemberDecl) -> Option<&str> {
    match decl {
        MemberDecl::Param(param) => Some(&param.name),
        MemberDecl::Let(binding) => Some(&binding.name),
        MemberDecl::Sub(sub) => Some(&sub.name),
        MemberDecl::AssociatedType(associated) => Some(&associated.name),
        MemberDecl::Fn(function) => Some(&function.name),
        MemberDecl::Port(port) => Some(&port.name),
        MemberDecl::Sketch(sketch) => Some(&sketch.name),
        MemberDecl::Constraint(_)
        | MemberDecl::ConstraintInst(_)
        | MemberDecl::Minimize(_)
        | MemberDecl::Maximize(_)
        | MemberDecl::GuardedGroup(_)
        | MemberDecl::MatchArmDeclGroup(_)
        | MemberDecl::Connect(_)
        | MemberDecl::Chain(_)
        | MemberDecl::MetaBlock(_)
        | MemberDecl::ForallConnect(_)
        | MemberDecl::ForallConstraint(_)
        | MemberDecl::Relate(_)
        | MemberDecl::PurposeApplication(_) => None,
    }
}

/// The type the existing compile gave the cell `name` of `template`, from its
/// value cells, its guarded groups' members or its match-arm groups.
fn template_cell_type<'t>(template: &'t TopologyTemplate, name: &str) -> Option<&'t Type> {
    let cells = template.value_cells.iter().chain(
        template
            .guarded_groups
            .iter()
            .flat_map(|g| g.member_decls()),
    );
    cells
        .filter(|cell| cell.id.member == name)
        .map(|cell| &cell.cell_type)
        .next()
        .or_else(|| {
            template
                .match_arm_groups
                .iter()
                .find(|group| group.name == name)
                .and_then(|group| group.arms.first())
                .map(|arm| &arm.arm_type)
        })
}

/// The type the trait `declared` gives its `param` or typed `let` `name`,
/// whether it requires the member or provides a default.
fn trait_cell_type<'t>(declared: &'t CompiledTrait, name: &str) -> Option<&'t Type> {
    let required = declared
        .required_members
        .iter()
        .filter(|requirement| requirement.name == name)
        .find_map(|requirement| match &requirement.kind {
            RequirementKind::Param(ty) | RequirementKind::Let(ty) => Some(ty),
            RequirementKind::Sub(_) | RequirementKind::Fn(_) | RequirementKind::AssocType(_) => {
                None
            }
        });
    required.or_else(|| {
        declared
            .defaults
            .iter()
            .filter(|default| default.name.as_deref() == Some(name))
            .find_map(|default| match &default.kind {
                DefaultKind::Param { cell_type, .. } => Some(cell_type),
                DefaultKind::Let { cell_type, .. } => cell_type.as_ref(),
                DefaultKind::Constraint(_) | DefaultKind::Fn(_) | DefaultKind::AssocType(_) => None,
            })
    })
}

/// Each definition the type `written`, written in a body of the module
/// `names`, names, as a sub's target binds there: the type itself, or one it
/// is applied to or built from.
fn definitions_named(
    written: &TypeExpr,
    names: &ModuleContext<'_>,
    into: &mut Vec<DefinitionName>,
) {
    match &written.kind {
        TypeExprKind::Named { name, type_args } => {
            into.extend(names.sub_target(name).map(|target| target.name));
            for argument in type_args {
                definitions_named(argument, names, into);
            }
        }
        TypeExprKind::DimensionalOp { left, right, .. } => {
            definitions_named(left, names, into);
            definitions_named(right, names, into);
        }
        TypeExprKind::QualifiedAssoc { base, .. } => definitions_named(base, names, into),
        TypeExprKind::Function {
            params,
            return_type,
        } => {
            for param in params {
                definitions_named(param, names, into);
            }
            definitions_named(return_type, names, into);
        }
        TypeExprKind::IntegerLiteral(_) | TypeExprKind::Auto { .. } => {}
    }
}

/// The collection a forall block ranges over, named alone.
struct RangedOver {
    collection: String,
    /// The definition of its elements.
    element: DefinitionName,
    /// The name its elements' definition has in the compile scope.
    written: String,
}
