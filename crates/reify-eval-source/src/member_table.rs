//! A definition's member table: every member it declares or inherits, in
//! order, each with its kind, declared type, visibility and the ids of its
//! units of source.

use std::collections::{BTreeMap, HashSet};

use reify_ast::{
    ConstraintInstDecl, Expr, ForallConstraintBody, ForallConstraintDecl, LetDecl, MemberDecl,
    PurposeApplicationDecl, SubDecl, TraitBoundRef, TypeExpr, TypeExprKind,
};
use reify_compiler::{
    CompilationScope, CompiledSourceUnit, CompiledTrait, ElementBinder, ElementStanding,
    ReferenceRead, ReferenceRoot, SourceStep, SourceUnitNames, TopologyTemplate,
};
use reify_core::{
    DefinitionName, Diagnostic, DiagnosticCode, DiagnosticLabel, PathKey, PathName, PathStep,
    SourceSpan, Type,
};
use reify_ir::{CompiledExpr, CompiledExprKind};

use crate::braces::{self, WrittenLet};
use crate::braces_let_types::{self, BracesLetTypes, LetTyping};
use crate::collection_counts::{self, CountRules, CountSource, ListCollection};
use crate::collection_member::{TableCollections, element_written, list_or_keyed};
use crate::count_constraint;
use crate::definition_scope::DefinitionNames;
use crate::group::{self, held_branches};
use crate::guard::{self, BracesGuards, Guard};
use crate::inherited_members::{inherited_members, trait_cell_type};
use crate::local_scope::LocalScope;
use crate::member_kind::{self, MemberKind};
use crate::module_context::{ModuleContext, ModuleSet, identifier};
use crate::recursion::SubEdge;
use crate::reference_table::ElementOf;
use crate::unit::{
    self, Argument, PendingUnit, Reader, UnitFrame, UnitScope, UnitSink, WrittenInstance,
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
    /// collections; `None` for every other kind, and for a member the braces
    /// it is written in reject.
    pub collection: Option<CollectionMember>,
    /// The members a guarded group holds (its then-members, then its
    /// else-members) or a match group holds (one branch per arm); empty for
    /// every other kind. Which are alternatives,
    /// [`Member::branch_is_alternative`] says.
    pub branches: Vec<MemberTable>,
    /// The members a single sub's braces write besides its assignments,
    /// which are its arguments, lowered as a definition's members are; `None`
    /// for a sub with no braces and for every other form.
    pub braces: Option<MemberTable>,
    /// Whether the sub's braces the member is written in cannot hold it, or
    /// a member that holds it (PRD 5.7): it is listed with its branches
    /// alone, with no units, arguments, collection or braces. Always `false`
    /// for a definition's own or inherited member.
    pub rejected: bool,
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

    /// The tables written inside this member: a group's branches, then the
    /// braces of a single sub, or of each entry of a keyed one.
    pub(crate) fn held_tables(&self) -> impl Iterator<Item = &MemberTable> {
        let entries = match &self.collection {
            Some(CollectionMember::Keyed(entries)) => entries.as_slice(),
            _ => &[],
        };
        self.branches
            .iter()
            .chain(&self.braces)
            .chain(entries.iter().filter_map(|entry| entry.braces.as_ref()))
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
    /// definition's own body declares no member of that name. For a cell
    /// several traits declare alike, the trait whose declaration supplies
    /// its value (a refining trait over one it refines, else the first in
    /// bound order), else the first that declares it.
    Inherited(DefinitionName),
}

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
    /// A forall block, over what `over` says; `None` when what it ranges
    /// over is neither a collection named alone nor a range of `Int` or a
    /// list, which is not built.
    Forall { over: Option<ForallOver> },
}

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

/// One entry of a keyed collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyedEntry {
    pub key: PathKey,
    /// The arguments the entry's braces write, their guards numbered among
    /// the entry's own braces guards.
    pub arguments: Vec<Argument>,
    /// The members the entry's braces write besides its assignments, lowered
    /// as a single sub's are ([`Member::braces`]). An entry is always written
    /// with braces, so this is `Some`, of an empty table when they hold
    /// assignments alone.
    pub braces: Option<MemberTable>,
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
    collections.gather(definition.members);
    for member in &inherited {
        collections.gather([member.decl]);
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
                braces: None,
                held_by_rejected: false,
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
        braces: None,
        held_by_rejected: false,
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
    /// The braces the members are written in, a sub's or a keyed entry's;
    /// `None` for a definition's own members.
    braces: Option<&'l BracesIn<'l, 'm>>,
    /// Whether the braces reject a member that holds the members: they are
    /// rejected with it, and judged no further.
    held_by_rejected: bool,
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
            braces: self.braces,
            held_by_rejected: self.held_by_rejected,
        }
    }

    /// Where the members held by a member the braces reject, written here,
    /// are written.
    fn in_rejected_member(&self) -> Self {
        Self {
            origin: self.origin.clone(),
            names: self.names,
            trait_declaration: self.trait_declaration,
            under_guard: self.under_guard,
            in_alternative: self.in_alternative,
            braces: self.braces,
            held_by_rejected: true,
        }
    }

    /// Where the members of the braces `braces`, of a sub or a keyed entry
    /// written here, are written.
    fn in_braces<'b>(&self, braces: &'b BracesIn<'b, 'm>) -> WrittenIn<'b, 'm>
    where
        'l: 'b,
    {
        WrittenIn {
            origin: self.origin.clone(),
            names: self.names,
            trait_declaration: self.trait_declaration,
            under_guard: self.under_guard,
            in_alternative: self.in_alternative,
            braces: Some(braces),
            held_by_rejected: false,
        }
    }
}

/// A single sub's braces, or a keyed entry's, as the members written in them
/// are lowered. Their names follow the braces' rule (PRD 5.4): a `let` of the
/// same braces, then a member of the definition the braces are about, then
/// the writer's; `self` is the writer.
struct BracesIn<'b, 'm> {
    /// The sub whose braces they are, or the collection whose entry's they
    /// are.
    sub: &'b str,
    /// The scope their units compile in; `None` where this output builds no
    /// unit for them.
    scope: Option<&'b UnitScope<'b, 'm>>,
    /// The `k` of each guard the braces write.
    guards: &'b BracesGuards,
    /// The type of each `let` the braces write, and the compile that typed
    /// each untyped one, which is its unit.
    lets: &'b BracesLetTypes<'b>,
}

/// What one member's form writes: everything of its table entry but its
/// name, kind, origin, guard and visibility.
struct WrittenMember {
    declared_type: DeclaredType,
    unit: OwnUnit,
    branches: Vec<MemberTable>,
}

/// What a member's own unit is, where its units compile.
enum OwnUnit {
    /// Its form's own expression, compiled.
    OfItsForm,
    /// A let's value, compiled to find its type.
    Compiled(Box<CompiledSourceUnit>),
    /// None: a `let` on a ring of untyped braces `let`s has no type to
    /// compile its value to.
    Withheld,
}

impl WrittenMember {
    fn new(declared_type: DeclaredType) -> Self {
        Self {
            declared_type,
            unit: OwnUnit::OfItsForm,
            branches: Vec::new(),
        }
    }

    /// A guarded or match group, which holds its members in `branches`.
    fn group(branches: Vec<MemberTable>) -> Self {
        Self::new(DeclaredType::None).with_branches(branches)
    }

    fn with_branches(self, branches: Vec<MemberTable>) -> Self {
        Self { branches, ..self }
    }

    fn with_unit(self, unit: OwnUnit) -> Self {
        Self { unit, ..self }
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
    /// What a count constraint is recognised against.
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
    /// A member written in a sub's braces reads the braces' scope, guards and
    /// `let` types, never the definition's; one the braces cannot hold is
    /// reported and listed with its branches alone, with no units, arguments,
    /// collection or braces, and what it holds is rejected with it,
    /// unreported.
    fn member(&mut self, decl: &MemberDecl, written: &WrittenIn<'_, '_>) -> Member {
        let name = member_name(decl);
        let rejected = written.held_by_rejected
            || written.braces.is_some_and(|braces| {
                let rejection =
                    braces::rejection(decl, braces.sub, self.definition.name().as_str());
                let rejected = rejection.is_some();
                self.diagnostics.extend(rejection);
                rejected
            });
        let definition_scope = UnitScope {
            local: own_scope(self.scope, written),
            definitions: self.names,
            frame: self.own_frame(written),
        };
        let own = match written.braces {
            Some(braces) => braces.scope,
            None => Some(&definition_scope),
        }
        .filter(|_| !written.in_alternative && !rejected);
        let guard = self.guard(decl, own, written.braces);
        let form = if rejected {
            self.rejected_member(decl, written)
        } else {
            self.written_member(decl, written)
        };
        let table_type = match &form.declared_type {
            DeclaredType::Value(ty) => Some(ty),
            _ => None,
        };
        let existing_type = name
            .filter(|_| written.braces.is_none())
            .and_then(|name| template_cell_type(self.template, name));
        let counted = self.counted(decl, written);
        let kind = match counted {
            Some(_) => MemberKind::CountConstraint,
            None => member_kind::kind(decl, table_type.into_iter().chain(existing_type)),
        };
        let expected_type = match decl {
            MemberDecl::Let(binding) if binding.type_expr.is_none() => None,
            _ => table_type.filter(|ty| **ty != Type::Error).cloned(),
        };
        let (collection, unit) = match (decl, counted) {
            _ if rejected => (None, None),
            (_, Some((collection, count))) => self.count(collection, count, own),
            (MemberDecl::ForallConstraint(block), None) => self.forall(block, own),
            (MemberDecl::Sub(sub), None) => (self.collection(sub, written, own), None),
            _ => {
                let unit = own.and_then(|own| {
                    let compiled = match form.unit {
                        OwnUnit::OfItsForm => None,
                        OwnUnit::Compiled(compiled) => Some(*compiled),
                        OwnUnit::Withheld => return None,
                    };
                    unit::own_unit(
                        decl,
                        expected_type.as_ref(),
                        compiled,
                        own,
                        written.braces.map(|braces| braces.sub),
                        self.diagnostics,
                        &mut self.units,
                    )
                });
                (None, unit)
            }
        };
        let (arguments, braces) = match decl {
            _ if rejected => (Vec::new(), None),
            MemberDecl::Sub(sub) if !sub.is_collection && sub.keyed_members.is_empty() => {
                self.written_instance(&WrittenInstance::of_sub(sub), written, own)
            }
            _ => (self.arguments(decl, own), None),
        };
        if let MemberDecl::Sub(sub) = decl
            && written.braces.is_none()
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
            braces,
            rejected,
        }
    }

    /// The collection `decl` gives the count of, and its count, when it is a
    /// count constraint. A constraint written in braces is none: the
    /// collections are the writer's, and its names are first those of the
    /// definition the braces are about.
    fn counted<'d>(
        &self,
        decl: &'d MemberDecl,
        written: &WrittenIn<'_, '_>,
    ) -> Option<(&'d str, &'d Expr)> {
        let MemberDecl::Constraint(constraint) = decl else {
            return None;
        };
        if written.braces.is_some() {
            return None;
        }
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

    /// What the sub `sub`, a list or keyed one, says of its collection: a
    /// keyed one its entries, each with what its braces write, lowered as a
    /// single sub's are. A key written again is an error, and only its
    /// first entry is lowered. `None` for a single sub.
    fn collection(
        &mut self,
        sub: &SubDecl,
        written: &WrittenIn<'_, '_>,
        own: Option<&UnitScope<'_, '_>>,
    ) -> Option<CollectionMember> {
        if list_or_keyed(sub)? {
            return Some(CollectionMember::List);
        }
        let mut first_spans: BTreeMap<&str, SourceSpan> = BTreeMap::new();
        let entries = sub
            .keyed_members
            .iter()
            .filter(|entry| match first_spans.get(entry.key.as_str()) {
                Some(first) => {
                    self.diagnostics
                        .push(key_written_again(sub, &entry.key, entry.span, *first));
                    false
                }
                None => {
                    first_spans.insert(entry.key.as_str(), entry.span);
                    true
                }
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|entry| {
                let instance = WrittenInstance::of_entry(sub, entry);
                let (arguments, braces) = self.written_instance(&instance, written, own);
                KeyedEntry {
                    key: PathKey::new(entry.key.as_str()),
                    arguments,
                    braces,
                }
            })
            .collect();
        Some(CollectionMember::Keyed(entries))
    }

    /// The forall block `block`: what it ranges over, and the unit of its
    /// constraint, a `Bool` about one element or value, which the block's
    /// variable names. It ranges over a collection when what it is written
    /// over is a collection named alone, and over values when that is a
    /// range of `Int` or a list, whose unit is built first; only then, and
    /// for a constraint written with no guard of its own, is the
    /// constraint's unit built, in `own` with the variable added. Written in
    /// braces, its names follow the braces' rule, so the collection is the
    /// braces' instance's or the writer's.
    fn forall(
        &mut self,
        block: &ForallConstraintDecl,
        own: Option<&UnitScope<'_, '_>>,
    ) -> (Option<CollectionMember>, Option<UnitId>) {
        let Some(own) = own else {
            return (Some(CollectionMember::Forall { over: None }), None);
        };
        let ranged = self.ranged(&block.collection, own);
        let unit = match (&ranged, &block.body) {
            (Some(ranged), ForallConstraintBody::Constraint(constraint))
                if constraint.where_clause.is_none() =>
            {
                let (stands_at, element) = match ranged {
                    Ranged::Collection(over) => (
                        ElementStanding::Instance(&over.written),
                        ElementOf::Instance(over.element.clone()),
                    ),
                    Ranged::Values { value, .. } => (
                        ElementStanding::Value(value),
                        ElementOf::Value(value.clone()),
                    ),
                };
                let binder = ElementBinder {
                    name: &block.variable,
                    stands_at,
                };
                let local = LocalScope {
                    element: Some(binder),
                    ..own.local
                };
                let frame = UnitFrame {
                    element: Some(element),
                    ..own.frame.clone()
                };
                let scope = UnitScope {
                    local,
                    definitions: own.definitions,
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
        let over = ranged.map(|ranged| match ranged {
            Ranged::Collection(over) => ForallOver::Collection {
                root: over.root,
                steps: vec![PathStep::Member(identifier(&over.collection))],
            },
            Ranged::Values { unit, .. } => ForallOver::Values(unit),
        });
        (Some(CollectionMember::Forall { over }), unit)
    }

    /// What a forall block written over `collection`, compiled once in
    /// `own`, ranges over: a collection named alone, or the values of a
    /// range of `Int` or a list, whose compile becomes a unit.
    fn ranged(&mut self, collection: &Expr, own: &UnitScope<'_, '_>) -> Option<Ranged> {
        let compiled = own.local.compile(collection, None, self.diagnostics);
        if let Some(over) = ranged_over(&compiled, own) {
            return Some(Ranged::Collection(over));
        }
        let value = value_type(&compiled.expr)?;
        let unit = own.push(
            compiled,
            Reader::ForallRange,
            collection.span,
            &mut self.units,
        );
        Some(Ranged::Values { unit, value })
    }

    /// The guard `decl` writes: numbered next among the definition's guards,
    /// or for a member written in `braces`, numbered among theirs. Its
    /// condition, a `Bool`, compiles in `own` when the member's units do; one
    /// that reads a member it guards is reported.
    fn guard(
        &mut self,
        decl: &MemberDecl,
        own: Option<&UnitScope<'_, '_>>,
        braces: Option<&BracesIn<'_, '_>>,
    ) -> Option<Guard> {
        let condition = guard::condition(decl)?;
        let index = match braces {
            Some(braces) => braces.guards.index(condition),
            None => {
                self.next_guard += 1;
                self.next_guard - 1
            }
        };
        let Some(own) = own else {
            return Some(Guard { index, unit: None });
        };
        let unit = own.unit(
            condition,
            Some(&Type::Bool),
            guard_reader(decl, braces.map(|braces| braces.sub)),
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

    /// The arguments `decl`, any form but a single sub, writes: an applied
    /// constraint definition's. Their units compile only when the member's
    /// do, which `own` gives the scope of.
    fn arguments(&mut self, decl: &MemberDecl, own: Option<&UnitScope<'_, '_>>) -> Vec<Argument> {
        match decl {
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

    /// The arguments `instance`, a single sub or a keyed entry, writes, then
    /// the members its braces hold besides its assignments. A call-form
    /// argument is the caller's expression (D10(g)), on the definition's own
    /// names. Everything written in the braces follows the braces' rule (PRD
    /// 5.4): a name is a `let` of the braces, then a member of the
    /// instance's definition, then the writer's, and `self` is the writer;
    /// the definitions it names bind as [`DefinitionNames::braces`] binds
    /// them. Their units compile only when the member's do, which `own` gives
    /// the scope of; none do for braces whose names no one scope can bind
    /// (follow-up ticket tkt_0RXKX0G9N84TZGTR6B82TDJZJS).
    fn written_instance(
        &mut self,
        instance: &WrittenInstance<'_>,
        written: &WrittenIn<'_, '_>,
        own: Option<&UnitScope<'_, '_>>,
    ) -> (Vec<Argument>, Option<MemberTable>) {
        let target = written.names.sub_target(instance.definition);
        let parameters = target.as_ref().map(|target| target.template);
        let parameter_type = |parameter: &str| {
            parameters
                .and_then(|template| template_cell_type(template, parameter))
                .filter(|ty| **ty != Type::Error)
        };
        let braces_names = target.as_ref().and_then(|target| {
            let declaring = self.modules.module(target.name.module())?;
            let names = DefinitionNames::braces(target, declaring, self.template, written.names)?;
            Some((target, names))
        });
        let written_lets = braces::written_lets(instance.members.unwrap_or_default());
        if let Some(target) = &target {
            self.diagnostics
                .extend(braces::repeated_lets(&written_lets, instance.of, target));
        }
        let target_scope = braces_names.as_ref().map(|(_, names)| names.scope());
        let lets = self.braces_lets(instance.of, &written_lets, written, target_scope.as_ref());
        let lets = &lets;
        let braces_scope =
            braces_names
                .as_ref()
                .zip(target_scope.as_ref())
                .map(|((target, names), scope)| UnitScope {
                    local: LocalScope {
                        scope,
                        names: SourceUnitNames::Braces {
                            lets: lets.by_name(),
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
                        braces_lets: lets.by_name().clone(),
                        element: None,
                    },
                });
        let units = own.and(braces_scope.as_ref());
        let arguments = unit::instance_arguments(
            instance,
            own,
            units,
            parameter_type,
            self.diagnostics,
            &mut self.units,
        );
        let braces = instance.members.map(|members| {
            let guards = instance.braces_guards();
            let braces = BracesIn {
                sub: instance.of,
                scope: units,
                guards: &guards,
                lets,
            };
            self.table(members, &written.in_braces(&braces))
        });
        (arguments, braces)
    }

    /// How each of `lets`, the `let`s the braces of `sub`, written here,
    /// write, is typed; `sub` names a sub, or a keyed entry's collection. A
    /// typed `let`'s is its written type, resolved in the writer's text with
    /// the writer's type parameters; an untyped one's is its value's,
    /// compiled once in `target_scope`, in dependency order over the untyped
    /// `let`s its value names, and it has none when no scope binds the
    /// braces' names.
    fn braces_lets<'d>(
        &mut self,
        sub: &str,
        lets: &[WrittenLet<'d>],
        written: &WrittenIn<'_, '_>,
        target_scope: Option<&CompilationScope<'_>>,
    ) -> BracesLetTypes<'d> {
        let type_params: HashSet<String> = self
            .template
            .type_params
            .iter()
            .map(|param| param.name.clone())
            .collect();
        let braces = braces_let_types::WrittenBraces {
            sub,
            text: written.names,
            type_params: &type_params,
            scopes: target_scope.map(|target| (target, self.scope)),
        };
        braces_let_types::of(lets, &braces, self.diagnostics)
    }

    /// The frame of a unit written `written` about the definition's own
    /// instance.
    fn own_frame(&self, written: &WrittenIn<'_, '_>) -> UnitFrame {
        UnitFrame {
            instance: self.definition.clone(),
            writer: None,
            text: written.names.name().cloned(),
            braces_lets: BTreeMap::new(),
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

    /// What a member the braces reject writes: the branches it holds, each
    /// member of them rejected with it, and no declared type.
    fn rejected_member(&mut self, decl: &MemberDecl, written: &WrittenIn<'_, '_>) -> WrittenMember {
        let held = written.in_rejected_member();
        match decl {
            MemberDecl::GuardedGroup(_) => self.group(decl, MemberKind::GuardedGroup, &held),
            MemberDecl::MatchArmDeclGroup(_) => self.group(decl, MemberKind::MatchGroup, &held),
            _ => WrittenMember::new(DeclaredType::None),
        }
    }

    /// What the form `decl` writes, lowered. A `let` written in a sub's
    /// braces is typed as the braces type it.
    fn written_member(&mut self, decl: &MemberDecl, written: &WrittenIn<'_, '_>) -> WrittenMember {
        match decl {
            MemberDecl::Param(param) => {
                WrittenMember::new(self.cell_type(&param.name, param.span, written))
            }
            MemberDecl::Let(binding) => match (written.braces, &binding.type_expr) {
                (Some(braces), _) => self.braces_let(binding, braces),
                (None, Some(_)) => {
                    WrittenMember::new(self.cell_type(&binding.name, binding.span, written))
                }
                (None, None) => self.untyped_let(binding, written),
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

    /// What the `let` `binding`, written in `braces`, writes: the type they
    /// give it, and the compile that typed it, which is its unit. A written
    /// type that does not resolve is reported and kept as [`Type::Error`].
    fn braces_let(&mut self, binding: &LetDecl, braces: &BracesIn<'_, '_>) -> WrittenMember {
        match braces.lets.typing(binding) {
            None => WrittenMember::new(DeclaredType::None),
            Some(LetTyping::Written(Type::Error)) => {
                self.report(
                    DiagnosticCode::UnresolvedType,
                    format!("the type of `{}` does not resolve", binding.name),
                    binding.span,
                );
                WrittenMember::new(DeclaredType::Value(Type::Error))
            }
            Some(LetTyping::Written(ty)) => WrittenMember::new(DeclaredType::Value(ty.clone())),
            Some(LetTyping::Compiled(compiled)) => {
                WrittenMember::new(DeclaredType::Value(compiled.expr.result_type.clone()))
                    .with_unit(OwnUnit::Compiled(compiled.clone()))
            }
            Some(LetTyping::Unresolved) => {
                WrittenMember::new(DeclaredType::Value(Type::Error)).with_unit(OwnUnit::Withheld)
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
        WrittenMember::new(declared_type).with_unit(OwnUnit::Compiled(Box::new(compiled)))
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

/// What the guard `decl` writes is the condition of, as a message names it,
/// for a member written in the braces of the sub `braces_of` when given.
fn guard_reader(decl: &MemberDecl, braces_of: Option<&str>) -> Reader {
    let guarded = match decl {
        MemberDecl::Constraint(_) => Some(Reader::Constraint),
        _ => member_name(decl).map(|name| Reader::Member(name.to_string())),
    };
    match guarded {
        Some(guarded) => Reader::Guard(Some(Box::new(guarded.written_in(braces_of)))),
        None => Reader::Guard(None).written_in(braces_of),
    }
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

/// What a forall block ranges over, as the lowering finds it.
enum Ranged {
    /// A collection, named alone.
    Collection(RangedOver),
    /// The values of the unit `unit`, each of type `value`.
    Values { unit: UnitId, value: Type },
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

/// The collection a forall block ranges over, named alone.
struct RangedOver {
    root: CollectionRoot,
    collection: String,
    /// The definition of its elements.
    element: DefinitionName,
    /// The name its elements' definition has in the compile scope.
    written: String,
}

fn key_written_again(
    sub: &SubDecl,
    key: &str,
    repeat: SourceSpan,
    first: SourceSpan,
) -> Diagnostic {
    Diagnostic::error(format!(
        "the key \"{key}\" is written more than once in the keyed sub `{}`",
        sub.name
    ))
    .with_code(DiagnosticCode::DuplicateMemberKey)
    .with_label(DiagnosticLabel::new(repeat, "written again here"))
    .with_label(DiagnosticLabel::new(first, "first written here"))
}
