//! What each kind of this crate is declared with: the names of its
//! bindings, the snapshot inputs and places they name, and the marker a
//! root's declaration alone binds. One function builds each input key, and
//! nothing parses one back.
//!
//! An instance, a root or a sub, holds its definition as a constant; a sub
//! also holds the arguments its declarer wrote, and the members it wrote in
//! the sub's braces where it wrote braces, and binds that declarer as its
//! writer. A cell binds its unit and the instance its unit's names are
//! read through, or, with no unit, the root marker passed from its
//! instance. A cell given a braces argument under a guard binds that
//! guard's `k` and the units on either side of it in place of a unit. A
//! constraint binds its unit and its own instance, as a cell of its own
//! unit does; one written in a sub's braces also binds the writer passed
//! on, as a braces cell does. The verdict on an instance's arguments binds
//! that instance and the parameters given an argument; the summary binds it
//! and the steps it reads, which the instance hands it, so neither reads
//! the instance's own result. An instance's value binds it and, handed as a
//! constant, its definition and its parameters; a list of member values
//! binds its declarer and, as a constant, what it lists. Every member an instance declares, a guard
//! cell included, is declared under the guards it is written under
//! ([`under_guards`]): it binds its declarer and their guard cells' steps,
//! outermost first, and reads them before anything else.
//!
//! A collection is declared as a sub is, its definition its elements', and
//! binds where its count is, a count cell of its declarer, for a list, or
//! its entries, for a keyed one. Each element is an instance its collection
//! declares, given the definition table, member table, table of member
//! kinds and writer its collection was, and, for a keyed one, what its
//! entry wrote, bound as a sub's arguments and braces are. A forall block
//! binds its body and its own instance as a constraint does, the writer
//! passed on included where it is written in braces, and the collection it
//! ranges over, below its instance or passed through its writer; each
//! constraint it declares is the constraint kind's, binding its block's
//! body, instance and writer, and the element it is about. A forall block
//! over a range or a list of values binds its body, instance and writer
//! likewise, and the unit of what it ranges over; each constraint it
//! declares binds its block's body, instance and writer, and its value as a
//! constant element.

use reify_core::{DefinitionName, PathKey, PathName};
use reify_eval_core::{Binding, Declaration, Input, InputKey, KindId, Ref, Step};

use crate::cell_result::CellResult;
use crate::content::content_of;
use crate::failure::InstanceFailure;
use crate::kind_ids;
use crate::member_lists::MemberValues;
use crate::step_map;
use crate::written_arguments::WrittenArguments;
use crate::written_braces::WrittenBraces;

/// A definition's member table.
pub(crate) const TABLE: &str = "table";
/// The definition table, `defs`.
pub(crate) const DEFS: &str = "defs";
/// The table of member kinds.
pub(crate) const MEMBER_KINDS: &str = "member_kinds";
/// The root marker: bound on a root's instance alone.
pub(crate) const AT_ROOT: &str = "at_root";
/// The program's definition names.
pub(crate) const NAMES: &str = "names";
/// The failure an unsupplied member answers.
pub(crate) const FAILURE: &str = "failure";
/// The instance a cell's unit reads its own names through.
pub(crate) const INSTANCE: &str = "instance";
/// The instance that wrote a sub's arguments, which a unit's `self` names
/// in braces.
pub(crate) const WRITER: &str = "writer";
/// The element a forall block's constraint is about, which its unit's
/// variable names.
pub(crate) const ELEMENT: &str = "element";
/// The unit of source a cell or a constraint evaluates.
pub(crate) const UNIT: &str = "unit";
/// The unit of a braces argument written under a guard, which the cell it
/// is given evaluates where that guard holds.
pub(crate) const GUARDED_ARGUMENT: &str = "guarded_argument";
/// A cell's own default unit, which a parameter given a guarded braces
/// argument evaluates where the argument's guard is false.
pub(crate) const DEFAULT: &str = "default";
/// The `k` of the braces guard of the argument a cell is given, a cell of
/// the cell's own instance; bound only on a cell given such an argument.
pub(crate) const ARGUMENT_GUARD: &str = "argument_guard";
/// The definition an instance is of.
pub(crate) const DEFINITION: &str = "definition";
/// The arguments a sub's declarer wrote.
pub(crate) const ARGUMENTS: &str = "arguments";
/// The members an instance's declarer wrote in its braces; bound only on
/// a sub written with braces and on an element of a keyed collection.
pub(crate) const BRACES: &str = "braces";
/// The parameters an instance's declarer wrote an argument for.
pub(crate) const GIVEN: &str = "given";
/// What a summary reads.
pub(crate) const READS: &str = "reads";
/// What an instance's value reads: its definition and its parameters.
pub(crate) const PARAMETERS: &str = "parameters";
/// What a list of member values reads, below its declarer.
pub(crate) const LISTED: &str = "listed";
/// The instance that declares a guarded member, whose guard cells it reads.
pub(crate) const DECLARER: &str = "declarer";
/// The step of each guard cell a member is under, outermost first.
pub(crate) const GUARDS: &str = "guards";
/// A list collection's count cell, a cell of the collection's declarer.
pub(crate) const COUNT: &str = "count";
/// A keyed collection's entries: each key, with what its braces write.
pub(crate) const KEYS: &str = "keys";
/// The collection a forall block ranges over.
pub(crate) const COLLECTION: &str = "collection";
/// The unit of what a forall block over values ranges over: a range of
/// `Int`, or a list.
pub(crate) const VALUES: &str = "values";

pub(crate) fn member_kinds_key() -> InputKey {
    InputKey::named("instances.member-kinds")
}

pub(crate) fn at_root_key() -> InputKey {
    InputKey::named("instances.at-root")
}

pub(crate) fn definition_names_key() -> InputKey {
    InputKey::named("instances.definition-names")
}

pub(crate) fn member_table_key(definition: &DefinitionName) -> InputKey {
    InputKey::named(format!(
        "instances.member-table[{}]",
        step_map::definition_text(definition)
    ))
}

/// The value of the root marker input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct AtRoot;

/// The instance at the root of `definition`: its table, the table of
/// member kinds and the root marker, each a snapshot input.
pub(crate) fn root_instance(definition: &DefinitionName) -> Declaration {
    Declaration::new(kind_ids::INSTANCE)
        .bind(TABLE, Binding::Input(member_table_key(definition)))
        .bind(MEMBER_KINDS, Binding::Input(member_kinds_key()))
        .bind(AT_ROOT, Binding::Input(at_root_key()))
        .bind(DEFINITION, definition_constant(definition))
}

/// The definition an instance is of, as a constant its declaration holds.
fn definition_constant(definition: &DefinitionName) -> Binding {
    Binding::Constant(Input::of(definition.clone(), content_of(definition)))
}

/// Where a cell's value comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum CellSource {
    /// The unit at `unit`, its names read at the cell's own instance.
    Own { unit: InputKey },
    /// A call-form argument: the writer's unit at `unit`, the caller's
    /// expression, its names read at the writer.
    Call { unit: InputKey },
    /// A braces assignment: the writer's unit at `unit`, a bare name read at
    /// the cell's own instance and `self` at the writer.
    Braces { unit: InputKey },
    /// A braces assignment under the braces guard `guard`, of the cell's
    /// instance: as `Braces` is where the guard holds, else from the
    /// parameter's own `default`, or with no value given. It binds no
    /// `unit`, since the guard decides which unit it evaluates.
    GuardedBraces {
        unit: InputKey,
        guard: u64,
        default: Option<InputKey>,
    },
    /// No unit: no value is given.
    Nothing,
}

/// A cell, declared by its instance, as `source` says.
pub(crate) fn cell(source: &CellSource) -> Declaration {
    let declaration = Declaration::new(kind_ids::CELL);
    let own_instance = Binding::Declarer(Vec::new());
    let writer = Binding::Passed(Ref::binding(WRITER));
    match source {
        CellSource::Own { unit } => own_unit(declaration, unit),
        CellSource::Call { unit } => declaration
            .bind(UNIT, Binding::Input(unit.clone()))
            .bind(INSTANCE, writer),
        CellSource::Braces { unit } => declaration
            .bind(UNIT, Binding::Input(unit.clone()))
            .bind(INSTANCE, own_instance)
            .bind(WRITER, writer),
        CellSource::GuardedBraces {
            unit,
            guard,
            default,
        } => {
            let guarded = declaration
                .bind(GUARDED_ARGUMENT, Binding::Input(unit.clone()))
                .bind(INSTANCE, own_instance)
                .bind(WRITER, writer)
                .bind(
                    ARGUMENT_GUARD,
                    Binding::Constant(Input::of(*guard, content_of(guard))),
                )
                .bind(AT_ROOT, Binding::Passed(Ref::binding(AT_ROOT)));
            match default {
                Some(default) => guarded.bind(DEFAULT, Binding::Input(default.clone())),
                None => guarded,
            }
        }
        CellSource::Nothing => declaration.bind(AT_ROOT, Binding::Passed(Ref::binding(AT_ROOT))),
    }
}

/// Where a constraint's verdict, or a forall block's body, comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum ConstraintSource {
    /// The unit at `unit`, its names read at the constraint's own instance.
    Own { unit: InputKey },
    /// A constraint written in a sub's braces: the writer's unit at `unit`,
    /// a bare name read at the constraint's own instance and `self` at the
    /// writer.
    Braces { unit: InputKey },
}

/// A constraint of the instance that declares it, as `source` says.
pub(crate) fn constraint(source: &ConstraintSource) -> Declaration {
    of_source(Declaration::new(kind_ids::CONSTRAINT), source)
}

/// `declaration` evaluating the unit `source` names, its names read as
/// `source` says.
fn of_source(declaration: Declaration, source: &ConstraintSource) -> Declaration {
    match source {
        ConstraintSource::Own { unit } => own_unit(declaration, unit),
        ConstraintSource::Braces { unit } => {
            own_unit(declaration, unit).bind(WRITER, Binding::Passed(Ref::binding(WRITER)))
        }
    }
}

/// `declaration` evaluating `unit`, its names read at its declarer.
fn own_unit(declaration: Declaration, unit: &InputKey) -> Declaration {
    declaration
        .bind(UNIT, Binding::Input(unit.clone()))
        .bind(INSTANCE, Binding::Declarer(Vec::new()))
}

/// A parameter its instance's declarer wrote an argument for: the `k` of
/// the braces guard that argument is written under, if any, and whether the
/// instance's table declares that name anywhere.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Given {
    pub(crate) parameter: PathName,
    pub(crate) argument_guard: Option<u64>,
    pub(crate) declared: bool,
}

/// The built-in verdict on its declarer's arguments, `given` the
/// parameters written an argument for, none at a root.
pub(crate) fn arguments_verdict(given: &[Given]) -> Declaration {
    let given = given.to_vec();
    let content = content_of(&given);
    Declaration::new(kind_ids::ARGUMENTS_VERDICT)
        .bind(INSTANCE, Binding::Declarer(Vec::new()))
        .bind(GIVEN, Binding::Constant(Input::of(given, content)))
}

/// What a summary is told to read, each a step of its declarer: each
/// constraint, whose verdict it reads; each member that is an instance or a
/// collection, whose summary it reads; every other member; each cell that
/// is no member, a guard cell or a count cell, whose failure only it
/// counts; and each forall block, whose summary it reads into its
/// constraints. The verdict on arguments is a fixed child of every
/// instance, which it reads untold.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct SummaryReads {
    pub(crate) constraints: Vec<Step>,
    pub(crate) instances: Vec<Step>,
    pub(crate) others: Vec<Step>,
    pub(crate) non_member_cells: Vec<Step>,
    pub(crate) blocks: Vec<Step>,
}

/// The summary of its declarer, reading what `reads` says.
pub(crate) fn summary(reads: &SummaryReads) -> Declaration {
    Declaration::new(kind_ids::SUMMARY)
        .bind(INSTANCE, Binding::Declarer(Vec::new()))
        .bind(
            READS,
            Binding::Constant(Input::of(reads.clone(), content_of(reads))),
        )
}

/// What an instance's value is handed: its definition, and the name of each
/// of its parameters, in table order.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct AsValueReads {
    pub(crate) definition: DefinitionName,
    pub(crate) parameters: Vec<PathName>,
}

/// The value of its declarer, reading what `reads` says.
pub(crate) fn as_value(reads: &AsValueReads) -> Declaration {
    Declaration::new(kind_ids::AS_VALUE)
        .bind(INSTANCE, Binding::Declarer(Vec::new()))
        .bind(
            PARAMETERS,
            Binding::Constant(Input::of(reads.clone(), content_of(reads))),
        )
}

/// A list of the values `values` names, below its declarer.
pub(crate) fn member_values(values: &MemberValues) -> Declaration {
    Declaration::new(kind_ids::MEMBER_VALUES)
        .bind(INSTANCE, Binding::Declarer(Vec::new()))
        .bind(
            LISTED,
            Binding::Constant(Input::of(values.clone(), content_of(values))),
        )
}

/// What a sub instantiates: its definition, the arguments its declarer
/// wrote, and the members it wrote in the sub's braces, if it wrote braces.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Instantiation {
    pub(crate) definition: DefinitionName,
    pub(crate) arguments: WrittenArguments,
    pub(crate) braces: Option<WrittenBraces>,
}

/// What a collection is: its elements' definition, with the arguments its
/// declarer wrote, and how many elements it has.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Collection {
    pub(crate) elements: Instantiation,
    pub(crate) by: CollectionBy,
}

/// How many elements a collection has.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum CollectionBy {
    /// A list: as many as the count cell of the collection of this name
    /// says.
    Count(PathName),
    /// Keyed: one per entry, in source order.
    Keys(Vec<WrittenEntry>),
}

/// What one entry of a keyed collection wrote for its element: the
/// arguments its braces write, and the members they write besides.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct WrittenEntry {
    pub(crate) key: PathKey,
    pub(crate) arguments: WrittenArguments,
    pub(crate) braces: Option<WrittenBraces>,
}

/// A collection, declared by an instance that is a root or not: as a sub of
/// its elements' definition is, binding its count cell or its entries.
pub(crate) fn collection(collection: &Collection, at_root: bool) -> Declaration {
    let declaration = member(kind_ids::COLLECTION, Some(&collection.elements), at_root);
    match &collection.by {
        CollectionBy::Count(name) => {
            declaration.bind(COUNT, Binding::Declarer(vec![step_map::count(name)]))
        }
        CollectionBy::Keys(entries) => declaration.bind(
            KEYS,
            Binding::Constant(Input::of(entries.clone(), content_of(entries))),
        ),
    }
}

/// An element of a collection: an instance of `definition`, given what its
/// `entry` wrote, as a sub is given what its declarer wrote; a list's
/// elements have no entry. Its definition table, member table, table of
/// member kinds and writer are its collection's; it is no root and is
/// under no guard.
pub(crate) fn element(definition: &DefinitionName, entry: Option<&WrittenEntry>) -> Declaration {
    let passed = |name: &str| Binding::Passed(Ref::binding(name));
    let declaration = Declaration::new(kind_ids::INSTANCE)
        .bind(DEFS, passed(DEFS))
        .bind(MEMBER_KINDS, passed(MEMBER_KINDS))
        .bind(TABLE, passed(TABLE))
        .bind(DEFINITION, definition_constant(definition))
        .bind(WRITER, passed(WRITER));
    match entry {
        Some(entry) => written(declaration, &entry.arguments, entry.braces.as_ref()),
        None => declaration,
    }
}

/// `declaration` holding what its instance's declarer wrote for it: the
/// `arguments`, and the `braces` where it wrote braces.
fn written(
    declaration: Declaration,
    arguments: &WrittenArguments,
    braces: Option<&WrittenBraces>,
) -> Declaration {
    let declaration = declaration.bind(
        ARGUMENTS,
        Binding::Constant(Input::of(arguments.clone(), arguments.content())),
    );
    match braces {
        Some(braces) => declaration.bind(
            BRACES,
            Binding::Constant(Input::of(braces.clone(), braces.content())),
        ),
        None => declaration,
    }
}

/// Where the collection a forall block ranges over is, as core steps.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum CollectionAt {
    /// Below the instance that declares the block.
    Instance(Vec<Step>),
    /// Below that instance's writer.
    Writer(Vec<Step>),
}

impl CollectionAt {
    fn binding(&self) -> Binding {
        match self {
            CollectionAt::Instance(steps) => Binding::Declarer(steps.clone()),
            CollectionAt::Writer(steps) => Binding::Passed(
                steps
                    .iter()
                    .fold(Ref::binding(WRITER), |at, step| at.step(step.clone())),
            ),
        }
    }
}

/// A forall block of the instance that declares it, whose body is the unit
/// `body` names, ranging over the collection at `over`.
pub(crate) fn forall_block(body: &ConstraintSource, over: &CollectionAt) -> Declaration {
    of_source(Declaration::new(kind_ids::FORALL_BLOCK), body).bind(COLLECTION, over.binding())
}

/// The constraint a forall block declares about the element at `element`
/// of its collection: its block's body, its names read at its block's
/// instance and writer, and its variable the element.
pub(crate) fn element_constraint(element: &Step) -> Declaration {
    block_constraint().bind(
        ELEMENT,
        Binding::Passed(Ref::binding(COLLECTION).step(element.clone())),
    )
}

/// A forall block over the values of the unit at `values`, whose body is
/// the unit `body` names.
pub(crate) fn forall_values(body: &ConstraintSource, values: &InputKey) -> Declaration {
    of_source(Declaration::new(kind_ids::FORALL_VALUES), body)
        .bind(VALUES, Binding::Input(values.clone()))
}

/// The constraint a forall block over values declares about `value`: its
/// block's body, its names read at its block's instance and writer, and its
/// variable the value, a constant.
pub(crate) fn value_constraint(value: &CellResult) -> Declaration {
    block_constraint().bind(
        ELEMENT,
        Binding::Constant(Input::of(value.clone(), value.content())),
    )
}

/// A constraint a forall block declares, before its element: the block's
/// body, instance and writer passed on. A block not written in braces binds
/// no writer, so on its constraints the writer names nothing, which a unit
/// written outside braces never reads.
fn block_constraint() -> Declaration {
    Declaration::new(kind_ids::CONSTRAINT)
        .bind(UNIT, Binding::Passed(Ref::binding(UNIT)))
        .bind(INSTANCE, Binding::Passed(Ref::binding(INSTANCE)))
        .bind(WRITER, Binding::Passed(Ref::binding(WRITER)))
}

/// `declaration` under the guard cells at `guards`, steps of its declarer,
/// outermost first, which its node reads before anything else
/// ([`crate::guards::hold`]); unchanged under none. Every member an
/// instance declares goes through here.
pub(crate) fn under_guards(declaration: Declaration, guards: &[Step]) -> Declaration {
    if guards.is_empty() {
        return declaration;
    }
    let guards = guards.to_vec();
    let content = content_of(&guards);
    declaration
        .bind(DECLARER, Binding::Declarer(Vec::new()))
        .bind(GUARDS, Binding::Constant(Input::of(guards, content)))
}

/// The definition table a root declares at `defs`.
pub(crate) fn definition_table() -> Declaration {
    Declaration::new(kind_ids::DEFINITION_TABLE).bind(NAMES, Binding::Input(definition_names_key()))
}

/// The member table of `definition`, over its snapshot input.
pub(crate) fn member_table(definition: &DefinitionName) -> Declaration {
    Declaration::new(kind_ids::MEMBER_TABLE)
        .bind(TABLE, Binding::Input(member_table_key(definition)))
}

/// A member no kind evaluates, which answers `failure`.
pub(crate) fn unsupplied(failure: &InstanceFailure) -> Declaration {
    let failure = Input::of(failure.clone(), failure.content());
    Declaration::new(kind_ids::UNSUPPLIED).bind(FAILURE, Binding::Constant(failure))
}

/// A member evaluated by `kind`, instantiating as `sub` says where it is a
/// sub, declared by an instance that is a root or not. Under a root, `defs`
/// and the table are places below the root; below one, they are passed on
/// from the declarer, as is the table of member kinds. A sub's writer is
/// its declarer; its braces are bound only where it was written with them.
pub(crate) fn member(kind: KindId, sub: Option<&Instantiation>, at_root: bool) -> Declaration {
    let defs = if at_root {
        Binding::Declarer(vec![step_map::defs()])
    } else {
        Binding::Passed(Ref::binding(DEFS))
    };
    let declaration = Declaration::new(kind)
        .bind(DEFS, defs)
        .bind(MEMBER_KINDS, Binding::Passed(Ref::binding(MEMBER_KINDS)));
    let Some(Instantiation {
        definition,
        arguments,
        braces,
    }) = sub
    else {
        return declaration;
    };
    let table = if at_root {
        Binding::Declarer(vec![step_map::defs(), step_map::definition(definition)])
    } else {
        Binding::Passed(Ref::binding(DEFS).step(step_map::definition(definition)))
    };
    let declaration = declaration
        .bind(TABLE, table)
        .bind(DEFINITION, definition_constant(definition))
        .bind(WRITER, Binding::Declarer(Vec::new()));
    written(declaration, arguments, braces.as_ref())
}
