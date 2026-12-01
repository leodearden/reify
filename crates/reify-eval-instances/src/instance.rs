//! The instance kind (PRD 5.4): one kind makes every instance, a root or a
//! sub, from its definition's member table and the table of member kinds.
//!
//! An instance declares one child per named member, the names inside a
//! group's branches included, at the place of the name's first declaration.
//! Every member is declared under the guards it is written under, outermost
//! first and its own last, and reads them before anything else
//! ([`crate::guards`]); a sub's instance reads its guards before its table.
//! A name declared at or below an else branch or a match arm, or declared
//! more than once where any declaration is guarded, answers no-kind-supplied
//! under a guard: those are θ₂'s (#10648). Otherwise the name's last
//! declaration decides, which is the definition's own where it re-declares
//! an inherited member, and its row of the table of member kinds gives the
//! kind that evaluates it; an empty row answers no-kind-supplied. A cell
//! is declared with the unit of the argument its declarer wrote for it,
//! where one was written, keyed by the writer's definition; else with its
//! own unit, keyed by the instance's definition; else with none. A guarded
//! braces argument is read under its guard, with the parameter's own unit
//! as its default; several arguments for one parameter, any guarded,
//! answer no-kind-supplied under a guard (θ₂, #10648); and one with no unit
//! the failure naming it. A member with no name gets no child here: its
//! steps belong to the kind that evaluates it. A root also declares `defs`,
//! the definition table.
//!
//! An instance also declares `/constraint[k]` for each member that gives a
//! verdict (PRD 5.3), numbered by its position among them in table order,
//! the members inside branches included, so the members inherited from
//! traits come first, as the member table lists them. A constraint is
//! evaluated under its guards; one at or below an alternative answers
//! no-kind-supplied under a guard, and one whose row is empty, or that has
//! no unit, no-kind-supplied; each keeps its `k`, so a later kind numbers
//! nothing anew. A forall block is numbered among them and evaluated by the
//! forall-block kind where it ranges over a collection path; over anything
//! else it answers no-kind-supplied.
//!
//! A collection is declared as a sub of its elements' definition is, with
//! its count cell, for a list, or its entries, for a keyed one. An instance
//! declares `/count[name]` for each list collection its count constraints
//! give the count of: a cell of the count constraint's unit, declared under
//! that constraint's guards, which gives no verdict and takes no `k`. Where
//! more than one count constraint names one collection, its count cell
//! fails `count-given-more-than-once`, under no guard.
//!
//! An instance declares `/guard[k]` for each guard its table numbers (PRD
//! 5.4): a cell of the guard's unit, read at the instance, declared under
//! the guards enclosing it. A guard at or below an alternative has no unit
//! and answers no-kind-supplied under a guard. A sub's instance also
//! declares `/braces/guard[k]` for the guard of each argument its declarer
//! wrote under one: a cell of the guard's unit, read by the braces' rule,
//! keyed by the writer's definition; one with no unit answers the failure
//! naming an argument with no unit (#10653).
//!
//! Every instance declares `summary` and `arguments`, the built-in verdict
//! on its arguments, which is given the parameters its declarer wrote an
//! argument for, each with its argument's braces guard and whether the
//! instance's table declares it. The summary is handed what it reads: each
//! constraint, each forall block, each member that is an instance or a
//! collection, every other named member, and each guard and count cell; it
//! reads the verdict on arguments, a fixed child, untold.

use reify_core::{DefinitionName, PathName};
use reify_eval_core::{Cx, Declaration, Hash128, InputKey, Kind, KindId, Produced, Ref, Step};
use reify_eval_source::{
    ArgumentScope, CollectionMember, DeclaredType, Guard, Member, MemberKind, MemberTable,
};

use crate::content::content_of;
use crate::core_seam;
use crate::declarations::{
    self, ARGUMENTS, AT_ROOT, AtRoot, CellSource, Collection, CollectionBy, DEFINITION, Given,
    Instantiation, MEMBER_KINDS, SummaryReads, TABLE,
};
use crate::failure::{CountFailure, InstanceFailure, Unbuilt};
use crate::guards;
use crate::kind_ids;
use crate::member_kinds::MemberKinds;
use crate::step_map;
use crate::unit_key;
use crate::written_arguments::{WrittenArgument, WrittenArguments};

pub(crate) struct InstanceKind;

/// An instance: whether it is a root, the members it declares, its
/// constraints, the `k`th at position `k`, the count cells of its list
/// collections, its guard cells, the guard cells of its arguments, and the
/// parameters its declarer gave an argument.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct PresentInstance {
    at_root: bool,
    members: Vec<DeclaredMember>,
    constraints: Vec<DeclaredConstraint>,
    counts: Vec<DeclaredCount>,
    guards: Vec<DeclaredGuard>,
    braces_guards: Vec<DeclaredBracesGuard>,
    given: Vec<Given>,
}

/// A named member, how it is evaluated, and the guards it is declared
/// under, outermost first.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredMember {
    name: PathName,
    evaluated_by: Evaluation,
    guards: Vec<u64>,
}

/// A constraint, and the guards it is declared under.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredConstraint {
    evaluated_by: ConstraintEvaluation,
    guards: Vec<u64>,
}

/// The count cell of the list collection `collection`, how it is
/// evaluated, and the guards it is declared under.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredCount {
    collection: PathName,
    evaluated_by: Evaluation,
    guards: Vec<u64>,
}

/// The guard cell `k` of an argument written in the sub's braces, and how
/// it is evaluated.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredBracesGuard {
    k: u64,
    evaluated_by: Evaluation,
}

/// The guard cell `k`, and the guards enclosing it, which it is declared
/// under.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredGuard {
    k: u64,
    evaluated_by: Evaluation,
    guards: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Evaluation {
    /// By the kind its row gives, instantiating as `sub` says where the
    /// member is a sub.
    Kind {
        kind: KindId,
        sub: Option<Instantiation>,
    },
    /// By the collection kind.
    Collection(Collection),
    /// By the cell kind, from `source`.
    Cell(CellSource),
    /// By no kind: the member answers this failure.
    Failure(InstanceFailure),
}

/// How a constraint is evaluated.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ConstraintEvaluation {
    /// By the constraint kind, from the unit at the key.
    Constraint(InputKey),
    /// By the forall-block kind, from the body at `body`, over the
    /// collection at the core steps `over`.
    ForallBlock { body: InputKey, over: Vec<Step> },
    /// By no kind: the constraint answers this failure.
    Failure(InstanceFailure),
}

impl Kind for InstanceKind {
    type Out = PresentInstance;
    const ID: KindId = kind_ids::INSTANCE;
    const VERSION: u32 = 6;

    async fn run(cx: &Cx) -> Produced<PresentInstance> {
        match instance(cx).await {
            Ok(instance) => core_seam::value(instance),
            Err(answered) => answered,
        }
    }

    fn content(out: &PresentInstance) -> Option<Hash128> {
        Some(content_of(out))
    }

    fn declares(out: &PresentInstance, step: &Step) -> Option<Declaration> {
        if out.at_root && *step == step_map::defs() {
            return Some(declarations::definition_table());
        }
        if *step == step_map::summary() {
            return Some(declarations::summary(&out.summary_reads()));
        }
        if *step == step_map::arguments() {
            return Some(declarations::arguments_verdict(&out.given));
        }
        if let Some(k) = step_map::constraint_index(step) {
            let constraint = out.constraints.get(usize::try_from(k).ok()?)?;
            let declaration = constraint.evaluated_by.declaration();
            return Some(declarations::under_guards(declaration, &constraint.guards));
        }
        if let Some(collection) = step_map::count_name(step) {
            let count = out
                .counts
                .iter()
                .find(|count| count.collection == collection)?;
            let declaration = count.evaluated_by.declaration(out.at_root);
            return Some(declarations::under_guards(declaration, &count.guards));
        }
        if let Some(k) = step_map::guard_index(step) {
            let guard = out.guards.iter().find(|guard| guard.k == k)?;
            let declaration = guard.evaluated_by.declaration(out.at_root);
            return Some(declarations::under_guards(declaration, &guard.guards));
        }
        if let Some(k) = step_map::braces_guard_index(step) {
            let guard = out.braces_guards.iter().find(|guard| guard.k == k)?;
            return Some(guard.evaluated_by.declaration(out.at_root));
        }
        let name = step_map::member_name(step)?;
        let member = out.members.iter().find(|member| member.name == name)?;
        let declaration = member.evaluated_by.declaration(out.at_root);
        Some(declarations::under_guards(declaration, &member.guards))
    }

    fn steps(out: &PresentInstance) -> impl Iterator<Item = Step> {
        let defs = out.at_root.then(step_map::defs);
        let members = out
            .members
            .iter()
            .map(|member| step_map::member(&member.name));
        let constraints = (0..out.constraints.len() as u64).map(step_map::constraint);
        let fixed = [step_map::summary(), step_map::arguments()];
        defs.into_iter()
            .chain(members)
            .chain(constraints)
            .chain(out.count_steps())
            .chain(out.guard_steps())
            .chain(fixed)
    }
}

impl PresentInstance {
    /// What the instance's summary reads.
    fn summary_reads(&self) -> SummaryReads {
        let mut constraints = Vec::new();
        let mut blocks = Vec::new();
        for (k, constraint) in (0..).zip(&self.constraints) {
            let read_as = match constraint.evaluated_by {
                ConstraintEvaluation::ForallBlock { .. } => &mut blocks,
                ConstraintEvaluation::Constraint(_) | ConstraintEvaluation::Failure(_) => {
                    &mut constraints
                }
            };
            read_as.push(step_map::constraint(k));
        }
        let (instances, others): (Vec<&DeclaredMember>, Vec<&DeclaredMember>) = self
            .members
            .iter()
            .partition(|member| member.evaluated_by.makes_an_instance());
        let steps = |members: Vec<&DeclaredMember>| {
            members
                .into_iter()
                .map(|member| step_map::member(&member.name))
                .collect()
        };
        SummaryReads {
            constraints,
            instances: steps(instances),
            others: steps(others),
            non_member_cells: self.guard_steps().chain(self.count_steps()).collect(),
            blocks,
        }
    }

    /// The steps of the count cells of the instance's list collections.
    fn count_steps(&self) -> impl Iterator<Item = Step> + '_ {
        self.counts
            .iter()
            .map(|count| step_map::count(&count.collection))
    }

    /// The steps of the instance's guard cells, then of its arguments'.
    fn guard_steps(&self) -> impl Iterator<Item = Step> + '_ {
        let own = self.guards.iter().map(|guard| step_map::guard(guard.k));
        let braces = self
            .braces_guards
            .iter()
            .map(|guard| step_map::braces_guard(guard.k));
        own.chain(braces)
    }
}

impl Evaluation {
    /// Whether a member evaluated so is an instance, made by the instance
    /// kind of a definition, or a collection of instances: either declares
    /// a `summary`.
    fn makes_an_instance(&self) -> bool {
        match self {
            Evaluation::Kind { kind, sub: Some(_) } => *kind == kind_ids::INSTANCE,
            Evaluation::Collection(_) => true,
            Evaluation::Kind { sub: None, .. } | Evaluation::Cell(_) | Evaluation::Failure(_) => {
                false
            }
        }
    }

    /// The child evaluated so, declared by an instance that is a root or
    /// not.
    fn declaration(&self, at_root: bool) -> Declaration {
        match self {
            Evaluation::Kind { kind, sub } => declarations::member(*kind, sub.as_ref(), at_root),
            Evaluation::Collection(collection) => declarations::collection(collection, at_root),
            Evaluation::Cell(source) => declarations::cell(source),
            Evaluation::Failure(failure) => declarations::unsupplied(failure),
        }
    }
}

impl ConstraintEvaluation {
    /// The constraint evaluated so.
    fn declaration(&self) -> Declaration {
        match self {
            ConstraintEvaluation::Constraint(unit) => declarations::constraint(unit),
            ConstraintEvaluation::ForallBlock { body, over } => {
                declarations::forall_block(body, over)
            }
            ConstraintEvaluation::Failure(failure) => declarations::unsupplied(failure),
        }
    }
}

/// The instance the body reads, or what it answers instead: a sub under a
/// guard that does not hold is not there. It is a root where its
/// declaration binds the root marker, which only a root's does.
async fn instance(cx: &Cx) -> Result<PresentInstance, Produced<PresentInstance>> {
    guards::hold(cx, InstanceKind::ID).await?;
    let at_root = core_seam::optional::<AtRoot, _>(cx, &Ref::binding(AT_ROOT))
        .await?
        .is_some();
    let table = core_seam::need::<MemberTable, _>(cx, &Ref::binding(TABLE)).await?;
    let member_kinds = core_seam::need::<MemberKinds, _>(cx, &Ref::binding(MEMBER_KINDS)).await?;
    let definition = core_seam::need::<DefinitionName, _>(cx, &Ref::binding(DEFINITION)).await?;
    let arguments =
        core_seam::optional::<WrittenArguments, _>(cx, &Ref::binding(ARGUMENTS)).await?;
    let scope = Scope {
        definition: &definition,
        arguments: arguments.as_deref(),
    };
    Ok(present_instance(at_root, &table, &member_kinds, &scope))
}

/// The instance of the member table `table` in `scope`, a root or not.
fn present_instance(
    at_root: bool,
    table: &MemberTable,
    member_kinds: &MemberKinds,
    scope: &Scope<'_>,
) -> PresentInstance {
    let members = declared_members(table, member_kinds, scope);
    let arguments = scope.arguments;
    PresentInstance {
        at_root,
        constraints: declared_constraints(table, member_kinds, scope.definition),
        counts: declared_counts(table, member_kinds, scope.definition),
        guards: declared_guards(table, scope.definition),
        braces_guards: arguments.map(declared_braces_guards).unwrap_or_default(),
        given: arguments
            .map(|arguments| given(arguments, &members))
            .unwrap_or_default(),
        members,
    }
}

/// The guard cell of each argument `arguments` writes under a guard: a
/// cell of its unit, read by the braces' rule, keyed by the writer's
/// definition.
fn declared_braces_guards(arguments: &WrittenArguments) -> Vec<DeclaredBracesGuard> {
    arguments
        .guards()
        .map(|guard| DeclaredBracesGuard {
            k: guard.index,
            evaluated_by: match guard.unit {
                Some(unit) => Evaluation::Cell(CellSource::Braces {
                    unit: unit_key::of(arguments.writer(), unit),
                }),
                None => Evaluation::Failure(InstanceFailure::NotBuilt(Unbuilt::ArgumentWithNoUnit)),
            },
        })
        .collect()
}

/// Each parameter `arguments` gives an argument, with that argument's
/// braces guard and whether `members`, the instance's, declare it.
fn given(arguments: &WrittenArguments, members: &[DeclaredMember]) -> Vec<Given> {
    arguments
        .parameters()
        .into_iter()
        .map(|parameter| Given {
            argument_guard: match arguments.for_parameter(&parameter) {
                Some(WrittenArgument::Guarded { guard, .. }) => Some(guard.index),
                _ => None,
            },
            declared: members.iter().any(|member| member.name == parameter),
            parameter,
        })
        .collect()
}

/// What an instance's members are evaluated in: its definition, and the
/// arguments its declarer wrote, which a root has none of.
struct Scope<'s> {
    definition: &'s DefinitionName,
    arguments: Option<&'s WrittenArguments>,
}

/// Where a member is written: the guards enclosing it, outermost first,
/// and whether that is at or below an else branch or a match arm, which
/// θ₂ (#10648) evaluates; no guard of an alternative is among them.
#[derive(Debug, Clone, Default)]
struct Placement {
    guards: Vec<u64>,
    in_alternative: bool,
}

impl Placement {
    /// The guards a member written here with `guard` is under: these, then
    /// its own, which an alternative's member does not add.
    fn under(&self, guard: Option<Guard>) -> Vec<u64> {
        let own = guard.filter(|_| !self.in_alternative);
        self.guards
            .iter()
            .copied()
            .chain(own.map(|guard| guard.index))
            .collect()
    }

    /// Where the members of the branch `branch` of the group `member`,
    /// written here, are written: in an alternative where the member table
    /// says the branch is one, else under the group's guard.
    fn inside(&self, member: &Member, branch: usize) -> Placement {
        if member.branch_is_alternative(branch) {
            Placement {
                guards: self.guards.clone(),
                in_alternative: true,
            }
        } else {
            Placement {
                guards: self.under(member.guard),
                in_alternative: self.in_alternative,
            }
        }
    }

    /// Whether `member`, written here, is under any guard or in an
    /// alternative.
    fn is_guarded(&self, member: &Member) -> bool {
        self.in_alternative || member.guard.is_some() || !self.guards.is_empty()
    }
}

/// Every declaration of one name, in table order, each with where it is
/// written.
struct Written<'t> {
    name: PathName,
    declarations: Vec<(&'t Member, Placement)>,
}

/// One member per name `table`, the member table of the instance `scope`
/// says, declares, in the order of each name's first declaration.
fn declared_members(
    table: &MemberTable,
    member_kinds: &MemberKinds,
    scope: &Scope<'_>,
) -> Vec<DeclaredMember> {
    let mut written: Vec<Written<'_>> = Vec::new();
    each_member(table, &Placement::default(), &mut |member, placement| {
        let Some(name) = &member.name else {
            return;
        };
        let declaration = (member, placement.clone());
        match written.iter_mut().find(|written| written.name == *name) {
            Some(written) => written.declarations.push(declaration),
            None => written.push(Written {
                name: name.clone(),
                declarations: vec![declaration],
            }),
        }
    });
    written
        .into_iter()
        .map(|written| {
            let (evaluated_by, guards) =
                evaluation(&written.name, &written.declarations, member_kinds, scope);
            DeclaredMember {
                name: written.name,
                evaluated_by,
                guards,
            }
        })
        .collect()
}

/// Visits each member of `table` in table order, with where it is
/// written, walking into branches.
fn each_member<'t>(
    table: &'t MemberTable,
    placement: &Placement,
    visit: &mut impl FnMut(&'t Member, &Placement),
) {
    for member in table {
        visit(member, placement);
        for (at, branch) in member.branches.iter().enumerate() {
            each_member(branch, &placement.inside(member, at), visit);
        }
    }
}

/// Whether a member of kind `kind` gives a verdict, and so is numbered
/// among an instance's constraints; a count constraint gives its
/// collection's count instead.
fn gives_verdict(kind: MemberKind) -> bool {
    matches!(
        kind,
        MemberKind::Constraint
            | MemberKind::AppliedConstraintDefinition
            | MemberKind::ForallConstraint
    )
}

/// How each member of `table`, the member table of `definition`, that
/// gives a verdict is evaluated, in table order.
fn declared_constraints(
    table: &MemberTable,
    member_kinds: &MemberKinds,
    definition: &DefinitionName,
) -> Vec<DeclaredConstraint> {
    let mut constraints = Vec::new();
    each_member(table, &Placement::default(), &mut |member, placement| {
        if gives_verdict(member.kind) {
            constraints.push(DeclaredConstraint {
                evaluated_by: constraint_evaluation(member, placement, member_kinds, definition),
                guards: placement.under(member.guard),
            });
        }
    });
    constraints
}

/// How the constraint `member` of `definition`, written at `placement`, is
/// evaluated: by the constraint kind where its row gives that kind and it
/// has a unit; by the forall-block kind where its row gives that kind, it
/// has a unit and it ranges over a collection path.
fn constraint_evaluation(
    member: &Member,
    placement: &Placement,
    member_kinds: &MemberKinds,
    definition: &DefinitionName,
) -> ConstraintEvaluation {
    if placement.in_alternative {
        return ConstraintEvaluation::Failure(no_kind_supplied(member, true));
    }
    let unsupplied = || ConstraintEvaluation::Failure(no_kind_supplied(member, false));
    let (Some(kind), Some(unit)) = (member_kinds.recipe(member.kind), member.unit) else {
        return unsupplied();
    };
    let unit = unit_key::of(definition, unit);
    if kind == kind_ids::CONSTRAINT {
        return ConstraintEvaluation::Constraint(unit);
    }
    match ranges_over(member) {
        Some(over) if kind == kind_ids::FORALL_BLOCK => {
            ConstraintEvaluation::ForallBlock { body: unit, over }
        }
        _ => unsupplied(),
    }
}

/// The core steps, below its instance, of the collection the forall block
/// `member` ranges over; none where it ranges over no collection path, or
/// one with a step no kind declares.
fn ranges_over(member: &Member) -> Option<Vec<Step>> {
    match &member.collection {
        Some(CollectionMember::Forall { over: Some(over) }) => step_map::core_steps(over).ok(),
        _ => None,
    }
}

/// The count cell of each list collection the count constraints of
/// `table`, the member table of `definition`, give the count of, in the
/// order of each collection's first count constraint.
fn declared_counts(
    table: &MemberTable,
    member_kinds: &MemberKinds,
    definition: &DefinitionName,
) -> Vec<DeclaredCount> {
    let mut counts: Vec<DeclaredCount> = Vec::new();
    each_member(table, &Placement::default(), &mut |member, placement| {
        let Some(CollectionMember::Count { collection }) = &member.collection else {
            return;
        };
        if let Some(given) = counts
            .iter_mut()
            .find(|count| count.collection == *collection)
        {
            given.evaluated_by =
                Evaluation::Failure(InstanceFailure::Count(CountFailure::GivenMoreThanOnce));
            given.guards = Vec::new();
            return;
        }
        counts.push(DeclaredCount {
            collection: collection.clone(),
            evaluated_by: count_evaluation(member, placement, member_kinds, definition),
            guards: placement.under(member.guard),
        });
    });
    counts
}

/// How the count cell the count constraint `member` of `definition`,
/// written at `placement`, gives is evaluated: a cell of its unit where
/// its row gives the cell kind.
fn count_evaluation(
    member: &Member,
    placement: &Placement,
    member_kinds: &MemberKinds,
    definition: &DefinitionName,
) -> Evaluation {
    if placement.in_alternative {
        return Evaluation::Failure(no_kind_supplied(member, true));
    }
    match (member_kinds.recipe(member.kind), member.unit) {
        (Some(kind), Some(unit)) if kind == kind_ids::CELL => Evaluation::Cell(CellSource::Own {
            unit: unit_key::of(definition, unit),
        }),
        _ => Evaluation::Failure(no_kind_supplied(member, false)),
    }
}

/// The guard cell of each guard `table`, the member table of `definition`,
/// numbers: a cell of its unit, read at the instance, or, at or below an
/// alternative, a guard of θ₂'s with no unit.
fn declared_guards(table: &MemberTable, definition: &DefinitionName) -> Vec<DeclaredGuard> {
    let mut guards = Vec::new();
    each_member(table, &Placement::default(), &mut |member, placement| {
        let Some(guard) = member.guard else {
            return;
        };
        let evaluated_by = match guard.unit {
            Some(unit) if !placement.in_alternative => Evaluation::Cell(CellSource::Own {
                unit: unit_key::of(definition, unit),
            }),
            _ => Evaluation::Failure(InstanceFailure::NoKindSupplied {
                member: MemberKind::Cell,
                under_guard: true,
            }),
        };
        guards.push(DeclaredGuard {
            k: guard.index,
            evaluated_by,
            guards: placement.guards.clone(),
        });
    });
    guards
}

/// How `name`, with `declarations`, is evaluated in `scope`, and the
/// guards it is declared under. One declaration outside an alternative is
/// evaluated by its row under its guards. A name of θ₂'s answers
/// no-kind-supplied under a guard: one declared in an alternative, under
/// the guards enclosing it, or one declared more than once where any
/// declaration is guarded, under none (rule E).
fn evaluation(
    name: &PathName,
    declarations: &[(&Member, Placement)],
    member_kinds: &MemberKinds,
    scope: &Scope<'_>,
) -> (Evaluation, Vec<u64>) {
    if let [(member, placement)] = declarations {
        if placement.in_alternative {
            let failure = Evaluation::Failure(no_kind_supplied(member, true));
            return (failure, placement.guards.clone());
        }
        let guards = placement.under(member.guard);
        return (by_row(name, member, member_kinds, scope), guards);
    }
    if let Some((guarded, _)) = declarations
        .iter()
        .find(|(member, placement)| placement.is_guarded(member))
    {
        return (
            Evaluation::Failure(no_kind_supplied(guarded, true)),
            Vec::new(),
        );
    }
    let (deciding, _) = declarations
        .last()
        .expect("a written name has a declaration");
    (by_row(name, deciding, member_kinds, scope), Vec::new())
}

/// How `name`, decided by its declaration `deciding`, is evaluated in
/// `scope` by its row of the table of member kinds. A sub or a collection
/// whose definition did not resolve has no table to make an instance of,
/// so no kind evaluates it.
fn by_row(
    name: &PathName,
    deciding: &Member,
    member_kinds: &MemberKinds,
    scope: &Scope<'_>,
) -> Evaluation {
    let Some(kind) = member_kinds.recipe(deciding.kind) else {
        return Evaluation::Failure(no_kind_supplied(deciding, false));
    };
    if kind == kind_ids::CELL {
        return cell_evaluation(name, deciding, scope);
    }
    let sub = match &deciding.declared_type {
        DeclaredType::Definition(definition) => Some(Instantiation {
            definition: definition.clone(),
            arguments: WrittenArguments::new(scope.definition.clone(), deciding.arguments.clone()),
        }),
        DeclaredType::None | DeclaredType::Value(_) | DeclaredType::Written(_) => None,
    };
    if kind == kind_ids::COLLECTION {
        return match (sub, collection_by(name, deciding, scope)) {
            (Some(elements), Some(by)) => Evaluation::Collection(Collection { elements, by }),
            _ => Evaluation::Failure(no_kind_supplied(deciding, false)),
        };
    }
    if kind == kind_ids::INSTANCE && sub.is_none() {
        return Evaluation::Failure(no_kind_supplied(deciding, false));
    }
    Evaluation::Kind { kind, sub }
}

/// How many elements the collection `name`, declared by `member`, has in
/// `scope`: its count cell's, for a list; its entries, each with the
/// arguments the instance writes in its braces, for a keyed one.
fn collection_by(name: &PathName, member: &Member, scope: &Scope<'_>) -> Option<CollectionBy> {
    match member.collection.as_ref()? {
        CollectionMember::List => Some(CollectionBy::Count(name.clone())),
        CollectionMember::Keyed(entries) => Some(CollectionBy::Keys(
            entries
                .iter()
                .map(|entry| {
                    let arguments =
                        WrittenArguments::new(scope.definition.clone(), entry.arguments.clone());
                    (entry.key.clone(), arguments)
                })
                .collect(),
        )),
        CollectionMember::Count { .. } | CollectionMember::Forall { .. } => None,
    }
}

/// How the cell `name`, declared by `member`, is evaluated in `scope`: from
/// the argument written for it, else from its own unit, else from nothing.
fn cell_evaluation(name: &PathName, member: &Member, scope: &Scope<'_>) -> Evaluation {
    let Some(arguments) = scope.arguments else {
        return Evaluation::Cell(own_source(member, scope.definition));
    };
    match arguments.for_parameter(name) {
        None => Evaluation::Cell(own_source(member, scope.definition)),
        Some(WrittenArgument::Guarded { guard, unit }) => {
            Evaluation::Cell(CellSource::GuardedBraces {
                unit: unit_key::of(arguments.writer(), unit),
                guard: guard.index,
                default: member.unit.map(|unit| unit_key::of(scope.definition, unit)),
            })
        }
        Some(WrittenArgument::SeveralGuarded) => {
            Evaluation::Failure(no_kind_supplied(member, true))
        }
        Some(WrittenArgument::NoUnit) => {
            Evaluation::Failure(InstanceFailure::NotBuilt(Unbuilt::ArgumentWithNoUnit))
        }
        Some(WrittenArgument::Unit { written_in, unit }) => {
            let unit = unit_key::of(arguments.writer(), unit);
            Evaluation::Cell(match written_in {
                ArgumentScope::Call => CellSource::Call { unit },
                ArgumentScope::Braces => CellSource::Braces { unit },
            })
        }
    }
}

/// The cell `member` of `definition` from its own unit, or from nothing.
fn own_source(member: &Member, definition: &DefinitionName) -> CellSource {
    match member.unit {
        Some(unit) => CellSource::Own {
            unit: unit_key::of(definition, unit),
        },
        None => CellSource::Nothing,
    }
}

fn no_kind_supplied(member: &Member, under_guard: bool) -> InstanceFailure {
    InstanceFailure::NoKindSupplied {
        member: member.kind,
        under_guard,
    }
}

#[cfg(test)]
mod tests {
    use reify_core::PathName;
    use reify_eval_core::{Kind, KindId, Step};
    use reify_eval_source::{DefinitionList, MemberKind};

    use super::{InstanceKind, PresentInstance, Scope, present_instance};
    use crate::declarations::{self, CellSource};
    use crate::kind_ids;
    use crate::member_kinds::MemberKinds;
    use crate::step_map;
    use crate::test_support::{compiled, declared_steps, in_entry};
    use crate::unit_key;

    /// A cell, a sub, a name declared in both branches of a `where` block,
    /// whose guard is the instance's one guard, a member with no name, and a
    /// geometry member.
    const SOURCE: &str = "structure def P {}\nstructure def A { param w : Length = 1mm  sub p : P  \
                          constraint w > 0mm  where w > 1mm { param g : Length = 1mm } else \
                          { param g : Length = 2mm }  let body = box(w, w, w) }\n";

    /// A list collection with its count constraint, a forall block over it,
    /// a constraint, and a keyed collection.
    const COLLECTIONS: &str = "structure def Vent { param w : Length = 2mm }\nstructure def Asm { \
                               param n : Int = 2  sub vents : List<Vent>  \
                               constraint vents.count == n * 2  \
                               forall v in vents : constraint v.w > 5mm  constraint n > 0  \
                               sub ducts : Keyed<Vent> { \"a\" => { w = 1mm } } }\n";

    fn instance_of_a(at_root: bool) -> PresentInstance {
        instance_of(&compiled(SOURCE), "A", at_root)
    }

    /// The instance of the entry definition `definition` of `definitions`,
    /// with no arguments written.
    fn instance_of(
        definitions: &DefinitionList,
        definition: &str,
        at_root: bool,
    ) -> PresentInstance {
        let name = in_entry(definition);
        let table = &definitions
            .get(&name)
            .unwrap_or_else(|| panic!("the source defines {definition}"))
            .members;
        let scope = Scope {
            definition: &name,
            arguments: None,
        };
        present_instance(at_root, table, &MemberKinds::built(), &scope)
    }

    fn member(name: &str) -> Step {
        step_map::member(&PathName::new(name).expect("an identifier"))
    }

    #[test]
    fn a_root_steps_through_defs_each_named_member_once_its_constraints_and_fixed_children() {
        let root = instance_of_a(true);
        assert_eq!(
            declared_steps::<InstanceKind>(&root),
            [
                step_map::defs(),
                member("w"),
                member("p"),
                member("g"),
                member("body"),
                step_map::constraint(0),
                step_map::guard(0),
                step_map::summary(),
                step_map::arguments()
            ]
        );
        assert!(InstanceKind::declares(&root, &member("nothing")).is_none());
        assert!(InstanceKind::declares(&root, &step_map::constraint(1)).is_none());
    }

    #[test]
    fn an_instance_below_a_root_steps_through_the_same_but_defs() {
        let below = instance_of_a(false);
        assert_eq!(
            declared_steps::<InstanceKind>(&below),
            [
                member("w"),
                member("p"),
                member("g"),
                member("body"),
                step_map::constraint(0),
                step_map::guard(0),
                step_map::summary(),
                step_map::arguments()
            ]
        );
        assert!(InstanceKind::declares(&below, &step_map::defs()).is_none());
    }

    fn kind_at(instance: &PresentInstance, step: &Step) -> KindId {
        InstanceKind::declares(instance, step)
            .unwrap_or_else(|| panic!("{step:?} is declared"))
            .kind()
    }

    #[test]
    fn a_count_constraint_declares_the_count_cell_and_takes_no_k() {
        let definitions = compiled(COLLECTIONS);
        let root = instance_of(&definitions, "Asm", true);
        let vents = PathName::new("vents").expect("an identifier");
        assert_eq!(
            declared_steps::<InstanceKind>(&root),
            [
                step_map::defs(),
                member("n"),
                member("vents"),
                member("ducts"),
                step_map::constraint(0),
                step_map::constraint(1),
                step_map::count(&vents),
                step_map::summary(),
                step_map::arguments()
            ]
        );
        let count_unit = definitions
            .get(&in_entry("Asm"))
            .expect("COLLECTIONS defines Asm")
            .members
            .iter()
            .find(|member| member.kind == MemberKind::CountConstraint)
            .and_then(|count| count.unit)
            .expect("the count constraint has a unit");
        assert_eq!(
            InstanceKind::declares(&root, &step_map::count(&vents)),
            Some(declarations::cell(&CellSource::Own {
                unit: unit_key::of(&in_entry("Asm"), count_unit),
            }))
        );
        assert_eq!(kind_at(&root, &member("vents")), kind_ids::COLLECTION);
        assert_eq!(kind_at(&root, &member("ducts")), kind_ids::COLLECTION);
        assert_eq!(
            kind_at(&root, &step_map::constraint(0)),
            kind_ids::FORALL_BLOCK
        );
        assert_eq!(
            kind_at(&root, &step_map::constraint(1)),
            kind_ids::CONSTRAINT
        );
    }
}
