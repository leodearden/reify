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
//! nothing anew. A forall block is numbered among them. It is evaluated by
//! the forall-block kind where it ranges over a collection (below the
//! instance, or, written in braces, below the writer), by the forall-values
//! kind where it ranges over a range of `Int` or a list of values, and
//! otherwise answers no-kind-supplied.
//!
//! A collection is declared as a sub of its elements' definition is, with
//! its count cell, for a list, or its entries, for a keyed one, each entry
//! with the arguments and the braces it writes for its element. An instance
//! declares `/count[name]` for each list collection its count constraints
//! give the count of: a cell of the count constraint's unit, declared under
//! that constraint's guards, which gives no verdict and takes no `k`. Where
//! more than one count constraint names one collection, its count cell
//! fails `count-given-more-than-once`, under no guard.
//!
//! An instance declares `/guard[k]` for each guard its table numbers (PRD
//! 5.4): a cell of the guard's unit, read at the instance, declared under
//! the guards enclosing it. A guard at or below an alternative has no unit
//! and answers no-kind-supplied under a guard.
//!
//! A sub's instance, or a keyed collection's element, also declares what
//! its declarer wrote in its braces, by the same code as its definition's
//! table, at the other site ([`crate::table_site`]): each member at
//! `/braces.name`, each constraint at `/braces/constraint[k]`, numbered
//! among the braces' constraints, and each guard a member there writes at
//! `/braces/guard[k]`, beside the guard of each argument written under
//! one: one `k` sequence. Their units are the writer's, keyed by the
//! writer's definition, and read a bare name at the instance and `self` at
//! the writer. Arguments are given only to the definition's members.
//! Something written in braces that the second output built no unit for
//! answers the failure naming it. Braces declare no count cell and no
//! collection: a count written there is an ordinary constraint. They do
//! declare forall blocks, numbered among the braces' constraints.
//!
//! Every instance declares `summary`, `arguments`, the built-in verdict on
//! its arguments, and `as-value`, itself read as a value. The verdict is
//! given the parameters its declarer wrote an argument for, each with its
//! argument's braces guard and whether the instance's table declares it.
//! The value is given the definition and each name of its table whose role
//! is a parameter. Every instance also declares its member lists,
//! `children`, `members` and `descendants`, each a list of member values
//! ([`crate::member_lists`]) over the names of its table whose role is a sub
//! or a collection, in declaration order; braces declare neither. A name
//! one declaration decides takes that declaration's role. A name of θ₂'s,
//! which answers no-kind-supplied, takes every role any of its declarations
//! gives it ([`Role::of_any`]), so the value and the lists read it and are
//! blocked, whatever its declarations' order, rather than leave it out.
//! The summary is handed what it reads:
//! each constraint, each forall block, each member that is an instance or a
//! collection, every other named member, and each guard and count cell; it
//! reads the verdict on arguments, a fixed child, untold.

use reify_core::{DefinitionName, PathName};
use reify_eval_core::{Cx, Declaration, Hash128, InputKey, Kind, KindId, Produced, Ref, Step};
use reify_eval_source::{
    ArgumentScope, CollectionMember, CollectionRoot, DeclaredType, ForallOver, Guard,
    InstanceQuery, KeyedEntry, Member, MemberKind, MemberTable,
};

use crate::content::content_of;
use crate::core_seam;
use crate::declarations::{
    self, ARGUMENTS, AT_ROOT, AsValueReads, AtRoot, BRACES, CellSource, Collection, CollectionAt,
    CollectionBy, ConstraintSource, DEFINITION, Given, Instantiation, MEMBER_KINDS, SummaryReads,
    TABLE, WrittenEntry,
};
use crate::failure::{CountFailure, InstanceFailure, Unbuilt};
use crate::guards;
use crate::kind_ids;
use crate::member_kinds::MemberKinds;
use crate::member_lists::{self, Contained};
use crate::step_map;
use crate::table_site::TableSite;
use crate::unit_key;
use crate::written_arguments::{WrittenArgument, WrittenArguments};
use crate::written_braces::WrittenBraces;

pub(crate) struct InstanceKind;

/// An instance: whether it is a root, what its definition's table
/// declares, what the table written in its braces declares, the guard
/// cells of its arguments among the braces', the parameters its declarer
/// gave an argument, and what its value reads.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct PresentInstance {
    at_root: bool,
    own: Declared,
    braces: Declared,
    given: Vec<Given>,
    as_value: AsValueReads,
}

/// What one table declares: its members, its constraints, the `k`th at
/// position `k`, the count cells of the list collections its count
/// constraints give the count of, and its guard cells.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct Declared {
    members: Vec<DeclaredMember>,
    constraints: Vec<DeclaredConstraint>,
    counts: Vec<DeclaredCount>,
    guards: Vec<DeclaredGuard>,
}

/// A named member, how it is evaluated, the guard cells it is declared
/// under, outermost first, and its role ([`Role`]): whether its instance's
/// value reads it as a parameter, and whether its instance's member lists
/// list it as a sub or a collection.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredMember {
    name: PathName,
    evaluated_by: Evaluation,
    guards: Vec<Step>,
    parameter: bool,
    contained: Option<Contained>,
}

/// A constraint, and the guard cells it is declared under.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredConstraint {
    evaluated_by: ConstraintEvaluation,
    guards: Vec<Step>,
}

/// The count cell of the list collection `collection`, how it is
/// evaluated, and the guard cells it is declared under.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeclaredCount {
    collection: PathName,
    evaluated_by: Evaluation,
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
    /// By the constraint kind, from `source`.
    Constraint(ConstraintSource),
    /// By the forall-block kind, from the body `body` names, over the
    /// collection at `over`.
    ForallBlock {
        body: ConstraintSource,
        over: CollectionAt,
    },
    /// By the forall-values kind, from the body `body` names, over the
    /// values of the unit at `values`.
    ForallValues {
        body: ConstraintSource,
        values: InputKey,
    },
    /// By no kind: the constraint answers this failure.
    Failure(InstanceFailure),
}

impl Kind for InstanceKind {
    type Out = PresentInstance;
    const ID: KindId = kind_ids::INSTANCE;
    const VERSION: u32 = 11;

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
        if *step == step_map::as_value() {
            return Some(declarations::as_value(&out.as_value));
        }
        if let Some(query) = STRUCTURAL_QUERIES
            .into_iter()
            .find(|query| *step == step_map::structural_query(*query))
        {
            return Some(declarations::member_values(&out.own.member_values(query)));
        }
        if let Some(k) = step_map::constraint_index(step) {
            return out.own.constraint(k);
        }
        if let Some(k) = step_map::braces_constraint_index(step) {
            return out.braces.constraint(k);
        }
        if let Some(collection) = step_map::count_name(step) {
            return out.own.count(&collection, out.at_root);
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
        let constraints = out.constraint_steps().map(|(step, _)| step);
        let fixed = [
            step_map::summary(),
            step_map::arguments(),
            step_map::as_value(),
        ];
        let queries = STRUCTURAL_QUERIES.map(step_map::structural_query);
        defs.into_iter()
            .chain(members)
            .chain(constraints)
            .chain(out.count_steps())
            .chain(out.guard_steps())
            .chain(fixed)
            .chain(queries)
    }
}

/// The structural queries every instance answers, each a member list.
const STRUCTURAL_QUERIES: [InstanceQuery; 3] = [
    InstanceQuery::Children,
    InstanceQuery::Members,
    InstanceQuery::Descendants,
];

impl PresentInstance {
    /// What the instance's summary reads.
    fn summary_reads(&self) -> SummaryReads {
        let (blocks, constraints): (Vec<_>, Vec<_>) = self
            .constraint_steps()
            .partition(|(_, constraint)| constraint.evaluated_by.is_a_forall_block());
        let (instances, others): (Vec<_>, Vec<_>) = self
            .member_steps()
            .partition(|(_, member)| member.evaluated_by.makes_an_instance());
        SummaryReads {
            constraints: steps_of(constraints),
            instances: steps_of(instances),
            others: steps_of(others),
            non_member_cells: self.guard_steps().chain(self.count_steps()).collect(),
            blocks: steps_of(blocks),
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

    /// The step of each constraint the instance declares, with the
    /// constraint: its definition's, then those written in its braces.
    fn constraint_steps(&self) -> impl Iterator<Item = (Step, &DeclaredConstraint)> + '_ {
        let own = (0..)
            .zip(&self.own.constraints)
            .map(|(k, constraint)| (step_map::constraint(k), constraint));
        let braces = (0..)
            .zip(&self.braces.constraints)
            .map(|(k, constraint)| (step_map::braces_constraint(k), constraint));
        own.chain(braces)
    }

    /// The steps of the count cells of the instance's list collections.
    fn count_steps(&self) -> impl Iterator<Item = Step> + '_ {
        self.own
            .counts
            .iter()
            .map(|count| step_map::count(&count.collection))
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

/// The steps of `declared`, each paired with what is declared at it.
fn steps_of<T>(declared: Vec<(Step, T)>) -> Vec<Step> {
    declared.into_iter().map(|(step, _)| step).collect()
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
    /// Whether a constraint evaluated so is a forall block, which gives no
    /// verdict of its own and declares a `summary`.
    fn is_a_forall_block(&self) -> bool {
        match self {
            ConstraintEvaluation::ForallBlock { .. }
            | ConstraintEvaluation::ForallValues { .. } => true,
            ConstraintEvaluation::Constraint(_) | ConstraintEvaluation::Failure(_) => false,
        }
    }

    /// The constraint evaluated so.
    fn declaration(&self) -> Declaration {
        match self {
            ConstraintEvaluation::Constraint(source) => declarations::constraint(source),
            ConstraintEvaluation::ForallBlock { body, over } => {
                declarations::forall_block(body, over)
            }
            ConstraintEvaluation::ForallValues { body, values } => {
                declarations::forall_values(body, values)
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
    ///
    /// # Panics
    ///
    /// If the braces give a collection's count, which the second output
    /// reads only of a definition's own table: an earlier stage's fault.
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
        assert!(
            braces.counts.is_empty(),
            "a count is given only in a definition's own table, but braces give {:?}",
            braces.counts
        );
        PresentInstance {
            at_root,
            given: self
                .arguments
                .map(|arguments| given(arguments, &own.members))
                .unwrap_or_default(),
            as_value: AsValueReads {
                definition: self.definition.clone(),
                parameters: own
                    .members
                    .iter()
                    .filter(|member| member.parameter)
                    .map(|member| member.name.clone())
                    .collect(),
            },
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
            counts: declared_counts(table, member_kinds, scope.site),
            guards: declared_guards(table, scope.site),
        }
    }

    /// The constraint at position `k`, under its guards.
    fn constraint(&self, k: u64) -> Option<Declaration> {
        let constraint = self.constraints.get(usize::try_from(k).ok()?)?;
        let declaration = constraint.evaluated_by.declaration();
        Some(declarations::under_guards(declaration, &constraint.guards))
    }

    /// The count cell of the list collection `collection`, under its
    /// guards, declared by an instance that is a root or not.
    fn count(&self, collection: &PathName, at_root: bool) -> Option<Declaration> {
        let count = self
            .counts
            .iter()
            .find(|count| count.collection == *collection)?;
        let declaration = count.evaluated_by.declaration(at_root);
        Some(declarations::under_guards(declaration, &count.guards))
    }

    /// The guard cell `k`, under the guards enclosing it, declared by an
    /// instance that is a root or not.
    fn guard(&self, k: u64, at_root: bool) -> Option<Declaration> {
        let guard = self.guards.iter().find(|guard| guard.k == k)?;
        let declaration = guard.evaluated_by.declaration(at_root);
        Some(declarations::under_guards(declaration, &guard.guards))
    }

    /// What `query` lists of these members: each sub and collection, in
    /// declaration order.
    fn member_values(&self, query: InstanceQuery) -> member_lists::MemberValues {
        member_lists::of_members(
            query,
            self.members
                .iter()
                .filter_map(|member| member.contained.map(|contained| (&member.name, contained))),
        )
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
            let (evaluated_by, guards, role) =
                evaluation(&written.name, &written.declarations, member_kinds, scope);
            DeclaredMember {
                parameter: role.parameter,
                contained: role.contained,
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
/// has a unit; where its row gives the forall-block kind and it has a unit,
/// by that kind when it ranges over a collection path, and by the
/// forall-values kind when it ranges over the values of a unit.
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
        (Some(kind), Some(unit)) if kind == kind_ids::FORALL_BLOCK => match &member.collection {
            Some(CollectionMember::Forall {
                over: Some(ForallOver::Values(values)),
            }) => ConstraintEvaluation::ForallValues {
                body: site.constraint(unit),
                values: site.unit(*values),
            },
            _ => match ranges_over(member) {
                Some(over) => ConstraintEvaluation::ForallBlock {
                    body: site.constraint(unit),
                    over,
                },
                None => ConstraintEvaluation::Failure(no_kind_supplied(member, false)),
            },
        },
        _ => ConstraintEvaluation::Failure(no_kind_supplied(member, false)),
    }
}

/// Where the collection the forall block `member` ranges over is, below its
/// instance or its writer; none where it ranges over no collection path, or
/// one with a step no kind declares.
fn ranges_over(member: &Member) -> Option<CollectionAt> {
    let Some(CollectionMember::Forall {
        over: Some(ForallOver::Collection { root, steps }),
    }) = &member.collection
    else {
        return None;
    };
    let steps = step_map::core_steps(steps).ok()?;
    Some(match root {
        CollectionRoot::Instance => CollectionAt::Instance(steps),
        CollectionRoot::Writer => CollectionAt::Writer(steps),
    })
}

/// The count cell of each list collection the count constraints of
/// `table`, written at `site`, give the count of, in the order of each
/// collection's first count constraint.
fn declared_counts(
    table: &MemberTable,
    member_kinds: &MemberKinds,
    site: TableSite<'_>,
) -> Vec<DeclaredCount> {
    let mut counts: Vec<DeclaredCount> = Vec::new();
    each_member(
        table,
        site,
        &Placement::default(),
        &mut |member, placement| {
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
                evaluated_by: count_evaluation(member, placement, member_kinds, site),
                guards: placement.under(site, member.guard),
            });
        },
    );
    counts
}

/// How the count cell the count constraint `member`, written at `site` and
/// `placement`, gives is evaluated: a cell of its unit where its row gives
/// the cell kind.
fn count_evaluation(
    member: &Member,
    placement: &Placement,
    member_kinds: &MemberKinds,
    site: TableSite<'_>,
) -> Evaluation {
    if placement.in_alternative {
        return Evaluation::Failure(no_kind_supplied(member, true));
    }
    match (member_kinds.recipe(member.kind), member.unit) {
        (Some(kind), Some(unit)) if kind == kind_ids::CELL => Evaluation::Cell(site.cell(unit)),
        _ => Evaluation::Failure(no_kind_supplied(member, false)),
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

/// What a name is to its instance's value and member lists: whether the
/// value reads it as a parameter, and whether the lists list it as a sub or
/// a collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Role {
    parameter: bool,
    contained: Option<Contained>,
}

impl Role {
    /// The role `member` declares.
    fn of(member: &Member) -> Self {
        Self {
            parameter: member.parameter,
            contained: match member.kind {
                MemberKind::Sub => Some(Contained::Sub),
                MemberKind::Collection => Some(Contained::Collection),
                _ => None,
            },
        }
    }

    /// Every role any of `declarations` declares: a parameter if any is
    /// one, contained as the first contained one is. A name that answers
    /// no-kind-supplied takes this, so the value and the lists read it and
    /// fail whatever its declarations' order, rather than leave it out.
    fn of_any(declarations: &[(&Member, Placement)]) -> Self {
        let roles = || declarations.iter().map(|(member, _)| Self::of(member));
        Self {
            parameter: roles().any(|role| role.parameter),
            contained: roles().find_map(|role| role.contained),
        }
    }
}

/// How `name`, with `declarations`, is evaluated in `scope`, the guard
/// cells it is declared under, and its role. One declaration outside an
/// alternative is evaluated by its row under its guards. A name of θ₂'s
/// answers no-kind-supplied under a guard, taking every role any of its
/// declarations declares: one declared in an alternative, under the guards
/// enclosing it, or one declared more than once where any declaration is
/// guarded, under none (rule E). Otherwise the last declaration decides.
fn evaluation(
    name: &PathName,
    declarations: &[(&Member, Placement)],
    member_kinds: &MemberKinds,
    scope: &Scope<'_>,
) -> (Evaluation, Vec<Step>, Role) {
    if let [(member, placement)] = declarations {
        if placement.in_alternative {
            let failure = Evaluation::Failure(no_kind_supplied(member, true));
            return (failure, placement.guards.clone(), Role::of(member));
        }
        let guards = placement.under(scope.site, member.guard);
        return (
            by_row(name, member, member_kinds, scope),
            guards,
            Role::of(member),
        );
    }
    if let Some((guarded, _)) = declarations
        .iter()
        .find(|(member, placement)| placement.is_guarded(member))
    {
        return (
            Evaluation::Failure(no_kind_supplied(guarded, true)),
            Vec::new(),
            Role::of_any(declarations),
        );
    }
    let (deciding, _) = declarations
        .last()
        .expect("a written name has a declaration");
    (
        by_row(name, deciding, member_kinds, scope),
        Vec::new(),
        Role::of(deciding),
    )
}

/// How `name`, decided by its declaration `deciding`, is evaluated in
/// `scope` by its row of the table of member kinds. A sub or a collection
/// whose definition did not resolve has no table to make an instance of,
/// so no kind evaluates it. A sub's arguments and braces, and those of a
/// keyed collection's entries, are written by the definition whose units
/// they are.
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
            braces: written_braces(writer, deciding.braces.as_ref()),
        }),
        DeclaredType::None | DeclaredType::Value(_) | DeclaredType::Written(_) => None,
    };
    if kind == kind_ids::COLLECTION {
        return match (sub, collection_by(name, deciding, writer)) {
            (Some(elements), Some(by)) => Evaluation::Collection(Collection { elements, by }),
            _ => Evaluation::Failure(no_kind_supplied(deciding, false)),
        };
    }
    if kind == kind_ids::INSTANCE && sub.is_none() {
        return Evaluation::Failure(no_kind_supplied(deciding, false));
    }
    Evaluation::Kind { kind, sub }
}

/// The braces `table` as the definition `writer` wrote them; none where it
/// wrote no braces.
fn written_braces(writer: &DefinitionName, table: Option<&MemberTable>) -> Option<WrittenBraces> {
    table.map(|table| WrittenBraces {
        writer: writer.clone(),
        table: table.clone(),
    })
}

/// How many elements the collection `name`, declared by `member` in the
/// text of the definition `writer`, has: its count cell's, for a list; its
/// entries, each with the arguments and the braces `writer` wrote for its
/// element, for a keyed one.
fn collection_by(
    name: &PathName,
    member: &Member,
    writer: &DefinitionName,
) -> Option<CollectionBy> {
    match member.collection.as_ref()? {
        CollectionMember::List => Some(CollectionBy::Count(name.clone())),
        CollectionMember::Keyed(entries) => Some(CollectionBy::Keys(
            entries
                .iter()
                .map(|entry| written_entry(writer, entry))
                .collect(),
        )),
        CollectionMember::Count { .. } | CollectionMember::Forall { .. } => None,
    }
}

/// The keyed collection's `entry` as the definition `writer` wrote it.
fn written_entry(writer: &DefinitionName, entry: &KeyedEntry) -> WrittenEntry {
    WrittenEntry {
        key: entry.key.clone(),
        arguments: WrittenArguments::new(writer.clone(), entry.arguments.clone()),
        braces: written_braces(writer, entry.braces.as_ref()),
    }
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
    use reify_eval_core::{Kind, KindId, Step};
    use reify_eval_source::{DefinitionList, InstanceQuery, MemberKind};

    use super::{InstanceKind, PresentInstance, Written};
    use crate::declarations::{self, AsValueReads, CellSource};
    use crate::kind_ids;
    use crate::member_kinds::MemberKinds;
    use crate::member_lists::{Listed, MemberValues};
    use crate::step_map;
    use crate::test_support::{compiled, declared_steps, in_entry, member_of};
    use crate::unit_key;
    use crate::written_arguments::WrittenArguments;
    use crate::written_braces::WrittenBraces;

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
    /// with no arguments and no braces written.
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
        let written = Written {
            definition: &name,
            table,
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
                step_map::arguments(),
                step_map::as_value(),
                step_map::structural_query(InstanceQuery::Children),
                step_map::structural_query(InstanceQuery::Members),
                step_map::structural_query(InstanceQuery::Descendants)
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
                step_map::arguments(),
                step_map::as_value(),
                step_map::structural_query(InstanceQuery::Children),
                step_map::structural_query(InstanceQuery::Members),
                step_map::structural_query(InstanceQuery::Descendants)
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
                step_map::arguments(),
                step_map::as_value(),
                step_map::structural_query(InstanceQuery::Children),
                step_map::structural_query(InstanceQuery::Members),
                step_map::structural_query(InstanceQuery::Descendants)
            ]
        );
        assert!(InstanceKind::declares(&p, &member("u")).is_none());
        assert!(InstanceKind::declares(&p, &braces_member("t")).is_none());
        assert!(InstanceKind::declares(&p, &step_map::constraint(0)).is_none());
        assert!(InstanceKind::declares(&p, &step_map::braces_constraint(2)).is_none());
        assert!(InstanceKind::declares(&p, &step_map::guard(1)).is_none());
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
                step_map::arguments(),
                step_map::as_value(),
                step_map::structural_query(InstanceQuery::Children),
                step_map::structural_query(InstanceQuery::Members),
                step_map::structural_query(InstanceQuery::Descendants)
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

    /// Parameters, one inside a guarded group with a sub, a sub, a `let`
    /// and a `pub let`.
    const VALUE_SOURCE: &str = "structure def Fan { param d : Length = 40mm }\nstructure def C { \
                                param a : Bool = true  param t : Length = 1mm  where a { param \
                                rpm : Int = 1  sub g : Fan }  sub f : Fan  let n = 2  pub let m \
                                = 3 }\n";

    #[test]
    fn an_instance_declares_its_value_handed_its_definition_and_its_parameters_only() {
        let definitions = compiled(VALUE_SOURCE);
        let expected = declarations::as_value(&AsValueReads {
            definition: in_entry("C"),
            parameters: vec![name("a"), name("t"), name("rpm")],
        });
        for at_root in [true, false] {
            let c = instance_of(&definitions, "C", at_root);
            assert_eq!(
                InstanceKind::declares(&c, &step_map::as_value()),
                Some(expected.clone()),
                "at_root {at_root}"
            );
        }
    }

    /// The name `x`, a parameter where `on` holds and a `let` where it does
    /// not, written in the order `first` then `second`.
    fn guarded_parameter_source(first: &str, second: &str) -> String {
        format!(
            "structure def Top {{ param on : Bool = true  where on {{ {first} }}  where not on \
             {{ {second} }}  param y : Int = 3 }}\n"
        )
    }

    #[test]
    fn a_name_answering_no_kind_supplied_is_read_by_the_value_and_lists_whatever_its_order() {
        let param = "param x : Int = 1";
        let let_x = "let x = 2";
        let expected = declarations::as_value(&AsValueReads {
            definition: in_entry("Top"),
            parameters: vec![name("on"), name("x"), name("y")],
        });
        for (first, second) in [(param, let_x), (let_x, param)] {
            let definitions = compiled(&guarded_parameter_source(first, second));
            let top = instance_of(&definitions, "Top", false);
            assert_eq!(
                InstanceKind::declares(&top, &step_map::as_value()),
                Some(expected.clone()),
                "{first} then {second}"
            );
        }
        let sub = "sub x : Fan";
        let children = MemberValues(vec![Listed::Value(vec![member("x"), step_map::as_value()])]);
        for (first, second) in [(sub, let_x), (let_x, sub)] {
            let source = format!(
                "structure def Fan {{ param d : Length = 40mm }}\n{}",
                guarded_parameter_source(first, second)
            );
            let top = instance_of(&compiled(&source), "Top", false);
            assert_eq!(
                InstanceKind::declares(&top, &step_map::structural_query(InstanceQuery::Children)),
                Some(declarations::member_values(&children)),
                "{first} then {second}"
            );
        }
    }

    /// A single sub, a guarded sub, a list collection with its count
    /// constraint, a parameter, a `let` and a constraint.
    const LISTS: &str = "structure def Fan { param d : Length = 40mm }\nstructure def V { param w \
                         : Length = 2mm }\nstructure def L { param a : Bool = true  sub f : Fan  \
                         sub g : Fan where a  sub vs : List<V>  constraint vs.count == 2  let k \
                         = 1  constraint k > 0 }\n";

    #[test]
    fn an_instance_declares_its_member_lists_from_its_subs_and_collections_in_order() {
        let definitions = compiled(LISTS);
        let value = |m: &str| Listed::Value(vec![member(m), step_map::as_value()]);
        let spliced = |m: &str| Listed::Splice(vec![member(m), step_map::as_value()]);
        let below = |m: &str| {
            Listed::Splice(vec![
                member(m),
                step_map::structural_query(InstanceQuery::Descendants),
            ])
        };
        let lists = [
            (
                InstanceQuery::Children,
                vec![value("f"), value("g"), value("vs")],
            ),
            (
                InstanceQuery::Members,
                vec![value("f"), value("g"), spliced("vs")],
            ),
            (
                InstanceQuery::Descendants,
                vec![value("f"), below("f"), value("g"), below("g"), below("vs")],
            ),
        ];
        for at_root in [true, false] {
            let l = instance_of(&definitions, "L", at_root);
            for (query, listed) in &lists {
                assert_eq!(
                    InstanceKind::declares(&l, &step_map::structural_query(*query)),
                    Some(declarations::member_values(&MemberValues(listed.clone()))),
                    "{query:?}, at_root {at_root}"
                );
            }
        }
    }
}
