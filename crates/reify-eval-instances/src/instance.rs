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
//! declaration decides, and its row of the table of member kinds gives the
//! kind that evaluates it; an empty row answers no-kind-supplied. The member
//! table lists a name once where the definition re-declares an inherited
//! member, and where several traits' declarations of a cell fold into one
//! (PRD 5.2, spec 8.8). Any other name declared more than once with no guard
//! reaches here once per declaration: one body's repeated name, or traits'
//! declarations the table does not fold, such as two `sub`s or `fn`s of one
//! name, a `let` with no written type, or cells of different forms or types.
//! Its last declaration decides it until rule E (θ₂, #10648). A cell
//! is declared with the unit of the argument its declarer wrote for it,
//! where one was written, keyed by the writer's definition; else with its
//! own unit, keyed by the instance's definition; else with none. A guarded
//! braces argument is read under its guard, with the parameter's own unit
//! as its default; several arguments for one parameter, any guarded,
//! answer no-kind-supplied under a guard (θ₂, #10648); and one with no unit
//! the failure naming what was written with no unit. A member with no name
//! gets no child here: its steps belong to the kind that evaluates it. A
//! root also declares `defs`, the definition table.
//!
//! An instance also declares `/constraint[k]` for each member that gives a
//! verdict (PRD 5.3), numbered by its position among them in table order,
//! the members inside branches included, so the members inherited from
//! traits come first, as the member table lists them. A constraint is
//! evaluated under its guards; one at or below an alternative answers
//! no-kind-supplied under a guard, and one whose row is empty, or that has
//! no unit, no-kind-supplied; each keeps its `k`, so a later kind numbers
//! nothing anew.
//!
//! An instance declares `/guard[k]` for each guard its table numbers (PRD
//! 5.4): a cell of the guard's unit, read at the instance, declared under
//! the guards enclosing it. A guard at or below an alternative has no unit
//! and answers no-kind-supplied under a guard.
//!
//! A sub's instance also declares what its declarer wrote in its braces,
//! by the same code as its definition's table, at the other site
//! ([`crate::table_site`]): each member at `/braces.name`, each constraint
//! at `/braces/constraint[k]`, numbered among the braces' constraints, and
//! each guard a member there writes at `/braces/guard[k]`, beside the
//! guard of each argument written under one: one `k` sequence. Their units
//! are the writer's, keyed by the writer's definition, and read a bare name
//! at the instance and `self` at the writer. Arguments are given only to
//! the definition's members. Something written in braces that the second
//! output built no unit for answers the failure naming it.
//!
//! Every instance declares `summary` and `arguments`, the built-in verdict
//! on its arguments, which is given the parameters its declarer wrote an
//! argument for, each with its argument's braces guard and whether the
//! instance's table declares it. The summary is handed what it reads: each
//! constraint, each member that is an instance, every other named member
//! and each guard cell; it reads the verdict on arguments, a fixed child,
//! untold.

use reify_core::{DefinitionName, PathName};
use reify_eval_core::{Cx, Declaration, Hash128, Kind, KindId, Produced, Ref, Step};
use reify_eval_source::{ArgumentScope, DeclaredType, Guard, Member, MemberKind, MemberTable};

use crate::content::content_of;
use crate::core_seam;
use crate::declarations::{
    self, ARGUMENTS, AT_ROOT, AtRoot, BRACES, CellSource, ConstraintSource, DEFINITION, Given,
    Instantiation, MEMBER_KINDS, SummaryReads, TABLE,
};
use crate::failure::{InstanceFailure, Unbuilt};
use crate::guards;
use crate::kind_ids;
use crate::member_kinds::MemberKinds;
use crate::step_map;
use crate::table_site::TableSite;
use crate::unit_key;
use crate::written_arguments::{WrittenArgument, WrittenArguments};
use crate::written_braces::WrittenBraces;

pub(crate) struct InstanceKind;

/// An instance: whether it is a root, what its definition's table
/// declares, what the table written in its braces declares, the guard
/// cells of its arguments among the braces', and the parameters its
/// declarer gave an argument.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct PresentInstance {
    at_root: bool,
    own: Declared,
    braces: Declared,
    given: Vec<Given>,
}

/// What one table declares: its members, its constraints, the `k`th at
/// position `k`, and its guard cells.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct Declared {
    members: Vec<DeclaredMember>,
    constraints: Vec<DeclaredConstraint>,
    guards: Vec<DeclaredGuard>,
}

/// A named member, how it is evaluated, and the guard cells it is declared
/// under, outermost first.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredMember {
    name: PathName,
    evaluated_by: Evaluation,
    guards: Vec<Step>,
}

/// A constraint, and the guard cells it is declared under.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredConstraint {
    evaluated_by: ConstraintEvaluation,
    guards: Vec<Step>,
}

/// The guard cell `k`, how it is evaluated, and the guard cells enclosing
/// it, which it is declared under.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredGuard {
    k: u64,
    evaluated_by: Evaluation,
    guards: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Evaluation {
    /// By the kind its row gives, instantiating as `sub` says where the
    /// member is a sub.
    Kind {
        kind: KindId,
        sub: Option<Instantiation>,
    },
    /// By the cell kind, from `source`.
    Cell(CellSource),
    /// By no kind: the member answers this failure.
    Failure(InstanceFailure),
}

/// How a constraint is evaluated.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ConstraintEvaluation {
    /// By the constraint kind, from `source`.
    Constraint(ConstraintSource),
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
            return out.own.constraint(k);
        }
        if let Some(k) = step_map::braces_constraint_index(step) {
            return out.braces.constraint(k);
        }
        if let Some(k) = step_map::guard_index(step) {
            return out.own.guard(k, out.at_root);
        }
        if let Some(k) = step_map::braces_guard_index(step) {
            return out.braces.guard(k, out.at_root);
        }
        if let Some(name) = step_map::member_name(step) {
            return out.own.member(&name, out.at_root);
        }
        let name = step_map::braces_member_name(step)?;
        out.braces.member(&name, out.at_root)
    }

    fn steps(out: &PresentInstance) -> impl Iterator<Item = Step> {
        let defs = out.at_root.then(step_map::defs);
        let members = out.member_steps().map(|(step, _)| step);
        let fixed = [step_map::summary(), step_map::arguments()];
        defs.into_iter()
            .chain(members)
            .chain(out.constraint_steps())
            .chain(out.guard_steps())
            .chain(fixed)
    }
}

impl PresentInstance {
    /// What the instance's summary reads.
    fn summary_reads(&self) -> SummaryReads {
        let (instances, others): (Vec<_>, Vec<_>) = self
            .member_steps()
            .partition(|(_, member)| member.evaluated_by.makes_an_instance());
        let steps = |members: Vec<(Step, &DeclaredMember)>| {
            members.into_iter().map(|(step, _)| step).collect()
        };
        SummaryReads {
            constraints: self.constraint_steps().collect(),
            instances: steps(instances),
            others: steps(others),
            guards: self.guard_steps().collect(),
        }
    }

    /// The step of each member the instance declares, with the member: its
    /// definition's, then those written in its braces.
    fn member_steps(&self) -> impl Iterator<Item = (Step, &DeclaredMember)> + '_ {
        let own = self
            .own
            .members
            .iter()
            .map(|member| (step_map::member(&member.name), member));
        let braces = self
            .braces
            .members
            .iter()
            .map(|member| (step_map::braces_member(&member.name), member));
        own.chain(braces)
    }

    /// The steps of the instance's constraints, its definition's, then
    /// those written in its braces.
    fn constraint_steps(&self) -> impl Iterator<Item = Step> + '_ {
        let own = (0..self.own.constraints.len() as u64).map(step_map::constraint);
        let braces = (0..self.braces.constraints.len() as u64).map(step_map::braces_constraint);
        own.chain(braces)
    }

    /// The steps of the instance's guard cells, then of those written in
    /// its braces.
    fn guard_steps(&self) -> impl Iterator<Item = Step> + '_ {
        let own = self.own.guards.iter().map(|guard| step_map::guard(guard.k));
        let braces = self
            .braces
            .guards
            .iter()
            .map(|guard| step_map::braces_guard(guard.k));
        own.chain(braces)
    }
}

impl Evaluation {
    /// Whether a member evaluated so is an instance, made by the instance
    /// kind of a definition.
    fn makes_an_instance(&self) -> bool {
        matches!(self, Evaluation::Kind { kind, sub: Some(_) } if *kind == kind_ids::INSTANCE)
    }

    /// The child evaluated so, declared by an instance that is a root or
    /// not.
    fn declaration(&self, at_root: bool) -> Declaration {
        match self {
            Evaluation::Kind { kind, sub } => declarations::member(*kind, sub.as_ref(), at_root),
            Evaluation::Cell(source) => declarations::cell(source),
            Evaluation::Failure(failure) => declarations::unsupplied(failure),
        }
    }
}

impl ConstraintEvaluation {
    /// The constraint evaluated so.
    fn declaration(&self) -> Declaration {
        match self {
            ConstraintEvaluation::Constraint(source) => declarations::constraint(source),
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
    let braces = core_seam::optional::<WrittenBraces, _>(cx, &Ref::binding(BRACES)).await?;
    let written = Written {
        definition: &definition,
        table: &table,
        arguments: arguments.as_deref(),
        braces: braces.as_deref(),
    };
    Ok(written.present(at_root, &member_kinds))
}

/// What an instance is made from: its definition and that definition's
/// table, and what its declarer wrote for it, the arguments and the
/// braces, which a root has none of.
struct Written<'w> {
    definition: &'w DefinitionName,
    table: &'w MemberTable,
    arguments: Option<&'w WrittenArguments>,
    braces: Option<&'w WrittenBraces>,
}

impl Written<'_> {
    /// The instance, a root or not, made from this with `member_kinds`. The
    /// braces' guard cells are the arguments' and the braces members', in
    /// the order of their `k`, which is the order they are written in.
    fn present(&self, at_root: bool, member_kinds: &MemberKinds) -> PresentInstance {
        let own = Declared::of(
            self.table,
            member_kinds,
            &Scope {
                site: TableSite::Definition(self.definition),
                arguments: self.arguments,
            },
        );
        let mut braces = match self.braces {
            Some(braces) => Declared::of(
                &braces.table,
                member_kinds,
                &Scope {
                    site: TableSite::Braces {
                        writer: &braces.writer,
                    },
                    arguments: None,
                },
            ),
            None => Declared::default(),
        };
        braces
            .guards
            .extend(self.arguments.into_iter().flat_map(argument_guards));
        braces.guards.sort_by_key(|guard| guard.k);
        PresentInstance {
            at_root,
            given: self
                .arguments
                .map(|arguments| given(arguments, &own.members))
                .unwrap_or_default(),
            own,
            braces,
        }
    }
}

impl Declared {
    /// What `table`, written where `scope` says, declares.
    fn of(table: &MemberTable, member_kinds: &MemberKinds, scope: &Scope<'_>) -> Self {
        Declared {
            members: declared_members(table, member_kinds, scope),
            constraints: declared_constraints(table, member_kinds, scope.site),
            guards: declared_guards(table, scope.site),
        }
    }

    /// The constraint at position `k`, under its guards.
    fn constraint(&self, k: u64) -> Option<Declaration> {
        let constraint = self.constraints.get(usize::try_from(k).ok()?)?;
        let declaration = constraint.evaluated_by.declaration();
        Some(declarations::under_guards(declaration, &constraint.guards))
    }

    /// The guard cell `k`, under the guards enclosing it, declared by an
    /// instance that is a root or not.
    fn guard(&self, k: u64, at_root: bool) -> Option<Declaration> {
        let guard = self.guards.iter().find(|guard| guard.k == k)?;
        let declaration = guard.evaluated_by.declaration(at_root);
        Some(declarations::under_guards(declaration, &guard.guards))
    }

    /// The member `name`, under its guards, declared by an instance that is
    /// a root or not.
    fn member(&self, name: &PathName, at_root: bool) -> Option<Declaration> {
        let member = self.members.iter().find(|member| member.name == *name)?;
        let declaration = member.evaluated_by.declaration(at_root);
        Some(declarations::under_guards(declaration, &member.guards))
    }
}

/// The guard cell of each argument `arguments` writes under a guard, among
/// the braces' guard cells: a cell of its unit, read by the braces' rule,
/// keyed by the writer's definition.
fn argument_guards(arguments: &WrittenArguments) -> impl Iterator<Item = DeclaredGuard> + '_ {
    arguments.guards().map(|guard| DeclaredGuard {
        k: guard.index,
        evaluated_by: match guard.unit {
            Some(unit) => Evaluation::Cell(CellSource::Braces {
                unit: unit_key::of(arguments.writer(), unit),
            }),
            None => Evaluation::Failure(written_with_no_unit()),
        },
        guards: Vec::new(),
    })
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

/// What the members of one table are evaluated in: where they are
/// written, and the arguments the instance's declarer wrote, given only to
/// its definition's members.
struct Scope<'s> {
    site: TableSite<'s>,
    arguments: Option<&'s WrittenArguments>,
}

/// Where a member is written: the guard cells enclosing it, outermost
/// first, and whether that is at or below an else branch or a match arm,
/// which θ₂ (#10648) evaluates; no guard of an alternative is among them.
#[derive(Debug, Clone, Default)]
struct Placement {
    guards: Vec<Step>,
    in_alternative: bool,
}

impl Placement {
    /// The guard cells a member written here at `site` with `guard` is
    /// under: these, then its own, which an alternative's member does not
    /// add.
    fn under(&self, site: TableSite<'_>, guard: Option<Guard>) -> Vec<Step> {
        let own = guard.filter(|_| !self.in_alternative);
        self.guards
            .iter()
            .cloned()
            .chain(own.map(|guard| site.guard_step(guard.index)))
            .collect()
    }

    /// Where the members of the branch `branch` of the group `member`,
    /// written here at `site`, are written: in an alternative where the
    /// member table says the branch is one, else under the group's guard.
    fn inside(&self, site: TableSite<'_>, member: &Member, branch: usize) -> Placement {
        if member.branch_is_alternative(branch) {
            Placement {
                guards: self.guards.clone(),
                in_alternative: true,
            }
        } else {
            Placement {
                guards: self.under(site, member.guard),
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
struct Declarations<'t> {
    name: PathName,
    declarations: Vec<(&'t Member, Placement)>,
}

/// One member per name `table`, written where `scope` says, declares, in
/// the order of each name's first declaration.
fn declared_members(
    table: &MemberTable,
    member_kinds: &MemberKinds,
    scope: &Scope<'_>,
) -> Vec<DeclaredMember> {
    let mut written: Vec<Declarations<'_>> = Vec::new();
    each_member(
        table,
        scope.site,
        &Placement::default(),
        &mut |member, placement| {
            let Some(name) = &member.name else {
                return;
            };
            let declaration = (member, placement.clone());
            match written.iter_mut().find(|written| written.name == *name) {
                Some(written) => written.declarations.push(declaration),
                None => written.push(Declarations {
                    name: name.clone(),
                    declarations: vec![declaration],
                }),
            }
        },
    );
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

/// Visits each member of `table`, written at `site`, in table order, with
/// where it is written, walking into branches.
fn each_member<'t>(
    table: &'t MemberTable,
    site: TableSite<'_>,
    placement: &Placement,
    visit: &mut impl FnMut(&'t Member, &Placement),
) {
    for member in table {
        visit(member, placement);
        for (at, branch) in member.branches.iter().enumerate() {
            each_member(branch, site, &placement.inside(site, member, at), visit);
        }
    }
}

/// Whether a member of kind `kind` gives a verdict, and so is numbered
/// among an instance's constraints. A count constraint is not told apart
/// from a constraint in the member table yet; the leaf that builds counts
/// (#10649) excludes it here.
fn gives_verdict(kind: MemberKind) -> bool {
    matches!(
        kind,
        MemberKind::Constraint
            | MemberKind::AppliedConstraintDefinition
            | MemberKind::ForallConstraint
    )
}

/// How each member of `table`, written at `site`, that gives a verdict is
/// evaluated, in table order.
fn declared_constraints(
    table: &MemberTable,
    member_kinds: &MemberKinds,
    site: TableSite<'_>,
) -> Vec<DeclaredConstraint> {
    let mut constraints = Vec::new();
    each_member(
        table,
        site,
        &Placement::default(),
        &mut |member, placement| {
            if gives_verdict(member.kind) {
                constraints.push(DeclaredConstraint {
                    evaluated_by: constraint_evaluation(member, placement, member_kinds, site),
                    guards: placement.under(site, member.guard),
                });
            }
        },
    );
    constraints
}

/// How the constraint `member`, written at `site` and `placement`, is
/// evaluated: by the constraint kind where its row gives that kind and it
/// has a unit.
fn constraint_evaluation(
    member: &Member,
    placement: &Placement,
    member_kinds: &MemberKinds,
    site: TableSite<'_>,
) -> ConstraintEvaluation {
    if placement.in_alternative {
        return ConstraintEvaluation::Failure(no_kind_supplied(member, true));
    }
    match (member_kinds.recipe(member.kind), member.unit) {
        (Some(kind), Some(unit)) if kind == kind_ids::CONSTRAINT => {
            ConstraintEvaluation::Constraint(site.constraint(unit))
        }
        (Some(kind), None) if kind == kind_ids::CONSTRAINT && site.in_braces() => {
            ConstraintEvaluation::Failure(written_with_no_unit())
        }
        _ => ConstraintEvaluation::Failure(no_kind_supplied(member, false)),
    }
}

/// The guard cell of each guard `table`, written at `site`, numbers: a
/// cell of its unit, read at the instance, or, at or below an alternative,
/// a guard of θ₂'s with no unit.
fn declared_guards(table: &MemberTable, site: TableSite<'_>) -> Vec<DeclaredGuard> {
    let mut guards = Vec::new();
    each_member(
        table,
        site,
        &Placement::default(),
        &mut |member, placement| {
            let Some(guard) = member.guard else {
                return;
            };
            let evaluated_by = match guard.unit {
                Some(unit) if !placement.in_alternative => Evaluation::Cell(site.cell(unit)),
                None if !placement.in_alternative && site.in_braces() => {
                    Evaluation::Failure(written_with_no_unit())
                }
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
        },
    );
    guards
}

/// How `name`, with `declarations`, is evaluated in `scope`, and the
/// guard cells it is declared under. One declaration outside an alternative
/// is evaluated by its row under its guards. A name of θ₂'s answers
/// no-kind-supplied under a guard: one declared in an alternative, under
/// the guards enclosing it, or one declared more than once where any
/// declaration is guarded, under none (rule E).
fn evaluation(
    name: &PathName,
    declarations: &[(&Member, Placement)],
    member_kinds: &MemberKinds,
    scope: &Scope<'_>,
) -> (Evaluation, Vec<Step>) {
    if let [(member, placement)] = declarations {
        if placement.in_alternative {
            let failure = Evaluation::Failure(no_kind_supplied(member, true));
            return (failure, placement.guards.clone());
        }
        let guards = placement.under(scope.site, member.guard);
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
/// `scope` by its row of the table of member kinds. A sub whose definition
/// did not resolve has no table to make an instance of, so no kind
/// evaluates it. A sub's arguments and braces are written by the
/// definition whose units they are.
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
    let writer = scope.site.owner();
    let sub = match &deciding.declared_type {
        DeclaredType::Definition(definition) => Some(Instantiation {
            definition: definition.clone(),
            arguments: WrittenArguments::new(writer.clone(), deciding.arguments.clone()),
            braces: deciding.braces.as_ref().map(|table| WrittenBraces {
                writer: writer.clone(),
                table: table.clone(),
            }),
        }),
        DeclaredType::None | DeclaredType::Value(_) | DeclaredType::Written(_) => None,
    };
    if kind == kind_ids::INSTANCE && sub.is_none() {
        return Evaluation::Failure(no_kind_supplied(deciding, false));
    }
    Evaluation::Kind { kind, sub }
}

/// How the cell `name`, declared by `member`, is evaluated in `scope`: from
/// the argument written for it, else from its own unit, else from nothing.
fn cell_evaluation(name: &PathName, member: &Member, scope: &Scope<'_>) -> Evaluation {
    let Some(arguments) = scope.arguments else {
        return own_evaluation(member, scope.site);
    };
    match arguments.for_parameter(name) {
        None => own_evaluation(member, scope.site),
        Some(WrittenArgument::Guarded { guard, unit }) => {
            Evaluation::Cell(CellSource::GuardedBraces {
                unit: unit_key::of(arguments.writer(), unit),
                guard: guard.index,
                default: member.unit.map(|unit| scope.site.unit(unit)),
            })
        }
        Some(WrittenArgument::SeveralGuarded) => {
            Evaluation::Failure(no_kind_supplied(member, true))
        }
        Some(WrittenArgument::NoUnit) => Evaluation::Failure(written_with_no_unit()),
        Some(WrittenArgument::Unit { written_in, unit }) => {
            let unit = unit_key::of(arguments.writer(), unit);
            Evaluation::Cell(match written_in {
                ArgumentScope::Call => CellSource::Call { unit },
                ArgumentScope::Braces => CellSource::Braces { unit },
            })
        }
    }
}

/// The cell `member`, written at `site`, from its own unit; else, in a
/// definition, from nothing, a parameter with no default; else, in braces,
/// where every member writes a value, the failure naming what has no unit.
fn own_evaluation(member: &Member, site: TableSite<'_>) -> Evaluation {
    match member.unit {
        Some(unit) => Evaluation::Cell(site.cell(unit)),
        None if site.in_braces() => Evaluation::Failure(written_with_no_unit()),
        None => Evaluation::Cell(CellSource::Nothing),
    }
}

fn no_kind_supplied(member: &Member, under_guard: bool) -> InstanceFailure {
    InstanceFailure::NoKindSupplied {
        member: member.kind,
        under_guard,
    }
}

/// What a sub's declarer wrote that the second output built no unit for.
fn written_with_no_unit() -> InstanceFailure {
    InstanceFailure::NotBuilt(Unbuilt::WrittenWithNoUnit)
}

#[cfg(test)]
mod tests {
    use reify_core::PathName;
    use reify_eval_core::{Kind, Step};

    use super::{InstanceKind, PresentInstance, Written};
    use crate::member_kinds::MemberKinds;
    use crate::step_map;
    use crate::test_support::{compiled, declared_steps, in_entry, member_of};
    use crate::written_arguments::WrittenArguments;
    use crate::written_braces::WrittenBraces;

    /// A cell, a sub, a name declared in both branches of a `where` block,
    /// whose guard is the instance's one guard, a member with no name, and a
    /// geometry member.
    const SOURCE: &str = "structure def P {}\nstructure def A { param w : Length = 1mm  sub p : P  \
                          constraint w > 0mm  where w > 1mm { param g : Length = 1mm } else \
                          { param g : Length = 2mm }  let body = box(w, w, w) }\n";

    fn instance_of_a(at_root: bool) -> PresentInstance {
        let definitions = compiled(SOURCE);
        let name = in_entry("A");
        let a = definitions.get(&name).expect("SOURCE defines A");
        let written = Written {
            definition: &name,
            table: &a.members,
            arguments: None,
            braces: None,
        };
        written.present(at_root, &MemberKinds::built())
    }

    /// A sub whose braces write a guarded assignment, a `let`, a constraint,
    /// and a `where` block holding a `let` and a constraint: the braces'
    /// guards are the assignment's, `k` 0, and the block's, `k` 1.
    const BRACES_SOURCE: &str = "structure def Plate { param t : Length = 3mm  param thin : Bool \
                                 = false }\nstructure def Asm { param big : Bool = true  sub p : \
                                 Plate { t = 6mm where big  let u = t * 2  constraint u > 7mm  \
                                 where thin { let b : Length = 2mm  constraint b > 0mm } } }\n";

    /// The instance `Asm.p` of `BRACES_SOURCE`, below a root.
    fn instance_of_p() -> PresentInstance {
        let definitions = compiled(BRACES_SOURCE);
        let plate = in_entry("Plate");
        let p = member_of(&definitions, "Asm", "p");
        let arguments = WrittenArguments::new(in_entry("Asm"), p.arguments.clone());
        let braces = WrittenBraces {
            writer: in_entry("Asm"),
            table: p.braces.clone().expect("`p` is written with braces"),
        };
        let written = Written {
            definition: &plate,
            table: &definitions
                .get(&plate)
                .expect("BRACES_SOURCE defines Plate")
                .members,
            arguments: Some(&arguments),
            braces: Some(&braces),
        };
        written.present(false, &MemberKinds::built())
    }

    fn name(text: &str) -> PathName {
        PathName::new(text).expect("an identifier")
    }

    fn member(text: &str) -> Step {
        step_map::member(&name(text))
    }

    fn braces_member(text: &str) -> Step {
        step_map::braces_member(&name(text))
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

    #[test]
    fn a_sub_steps_through_its_braces_members_constraints_and_guard_cells_after_its_own() {
        let p = instance_of_p();
        assert_eq!(
            declared_steps::<InstanceKind>(&p),
            [
                member("t"),
                member("thin"),
                braces_member("u"),
                braces_member("b"),
                step_map::braces_constraint(0),
                step_map::braces_constraint(1),
                step_map::braces_guard(0),
                step_map::braces_guard(1),
                step_map::summary(),
                step_map::arguments()
            ]
        );
        assert!(InstanceKind::declares(&p, &member("u")).is_none());
        assert!(InstanceKind::declares(&p, &braces_member("t")).is_none());
        assert!(InstanceKind::declares(&p, &step_map::constraint(0)).is_none());
        assert!(InstanceKind::declares(&p, &step_map::braces_constraint(2)).is_none());
        assert!(InstanceKind::declares(&p, &step_map::guard(1)).is_none());
    }
}
