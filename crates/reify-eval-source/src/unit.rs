//! A definition's units of source: each expression the second output
//! compiles on its own, kept beside the member table, which names each unit
//! by its id; and how the table lowering compiles a member's units.

use std::collections::BTreeMap;

use reify_ast::{Expr, MemberDecl, SubDecl};
use reify_compiler::CompiledSourceUnit;
use reify_core::{
    DefinitionName, Diagnostic, DiagnosticCode, DiagnosticLabel, ModuleName, PathName, SourceSpan,
    Type,
};
use reify_ir::CompiledExpr;

use crate::definition_scope::DefinitionNames;
use crate::guard::{BracesGuards, Guard};
use crate::local_scope::LocalScope;
use crate::module_context::identifier;
use crate::reference_table::ReferenceTable;
use crate::unit_content::UnitContent;
use crate::unit_id::UnitId;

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
            .map(|(index, unit)| (UnitId::at(index), unit))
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
    /// The guard it is written with, numbered among its braces' guards.
    pub guard: Option<Guard>,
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
    /// The definition each of `compiled`'s instance requests makes an
    /// instance of, in request order, as the unit's scope bound it.
    pub(crate) constructs: Vec<DefinitionName>,
    pub(crate) frame: UnitFrame,
    pub(crate) reader: Reader,
    /// The unit's expression.
    pub(crate) span: SourceSpan,
}

/// What a unit is the expression of, as a message about what it reads names
/// it.
#[derive(Clone)]
pub(crate) enum Reader {
    /// The own expression of the member of this name.
    Member(String),
    /// An argument for `parameter` that `of` writes: a sub, or an applied
    /// constraint definition.
    Argument { parameter: String, of: String },
    /// A constraint's verdict, which names nothing.
    Constraint,
    /// The condition of a guard: of the member or argument this reader names,
    /// or of a form that names nothing, a `where` block say, when `None`.
    Guard(Option<Box<Reader>>),
    /// What `reader` names, written in the braces of the sub `sub`.
    InBraces { sub: String, reader: Box<Reader> },
}

impl Reader {
    /// The reader of a unit about an instance of `instance`, in words.
    pub(crate) fn words(&self, instance: &DefinitionName) -> String {
        match self {
            Reader::Member(name) => format!("`{name}`"),
            Reader::Argument { parameter, of } => format!("the argument `{parameter}` of `{of}`"),
            Reader::Constraint => format!("a constraint of `{}`", instance.name().as_str()),
            Reader::Guard(Some(guarded)) => format!("the guard of {}", guarded.words(instance)),
            Reader::Guard(None) => format!("a guard of `{}`", instance.name().as_str()),
            Reader::InBraces { sub, reader } => match &**reader {
                Reader::Constraint => format!("the constraint in the braces of `{sub}`"),
                Reader::Guard(None) => format!("a guard in the braces of `{sub}`"),
                reader => format!("{} in the braces of `{sub}`", reader.words(instance)),
            },
        }
    }

    /// This reader, of a unit written in the braces of the sub `braces_of`
    /// when given.
    pub(crate) fn written_in(self, braces_of: Option<&str>) -> Reader {
        match braces_of {
            None => self,
            Some(sub) => Reader::InBraces {
                sub: sub.to_string(),
                reader: Box::new(self),
            },
        }
    }
}

/// Where a unit stands, as its references are typed.
#[derive(Clone)]
pub(crate) struct UnitFrame {
    /// The definition of the instance the unit is about: its own names, and
    /// `self` outside braces, read that instance.
    pub(crate) instance: DefinitionName,
    /// The definition whose text wrote the sub's braces the unit is written
    /// in; `None` for a unit written in its instance's own text.
    pub(crate) writer: Option<DefinitionName>,
    /// The module whose text the unit is.
    pub(crate) text: Option<ModuleName>,
    /// The type of each `let` of the braces the unit is written in; empty
    /// for a unit written outside braces.
    pub(crate) braces_lets: BTreeMap<String, Type>,
}

/// The units one definition's table lowering compiles, each given the id of
/// its position.
#[derive(Default)]
pub(crate) struct UnitSink {
    pending: Vec<PendingUnit>,
}

impl UnitSink {
    pub(crate) fn push(&mut self, unit: PendingUnit) -> UnitId {
        let id = UnitId::at(self.pending.len());
        self.pending.push(unit);
        id
    }

    /// The compile of the unit `id`, which this sink minted.
    pub(crate) fn compiled(&self, id: UnitId) -> &CompiledSourceUnit {
        &self.pending[id.index()].compiled
    }

    pub(crate) fn into_pending(self) -> Vec<PendingUnit> {
        self.pending
    }
}

/// Where units compile, and the frame each gets.
pub(crate) struct UnitScope<'l, 'm> {
    pub(crate) local: LocalScope<'l, 'm>,
    /// What `local`'s compile scope was built on, which binds each
    /// constructor call a unit makes.
    pub(crate) definitions: &'l DefinitionNames<'l, 'l>,
    pub(crate) frame: UnitFrame,
}

impl UnitScope<'_, '_> {
    /// The unit of `expr`, expected to be of `expected_type` when given.
    pub(crate) fn unit(
        &self,
        expr: &Expr,
        expected_type: Option<&Type>,
        reader: Reader,
        diagnostics: &mut Vec<Diagnostic>,
        sink: &mut UnitSink,
    ) -> UnitId {
        let compiled = self.local.compile(expr, expected_type, diagnostics);
        self.push(compiled, reader, expr.span, sink)
    }

    fn push(
        &self,
        compiled: CompiledSourceUnit,
        reader: Reader,
        span: SourceSpan,
        sink: &mut UnitSink,
    ) -> UnitId {
        sink.push(PendingUnit {
            constructs: self.constructs(&compiled),
            compiled,
            frame: self.frame.clone(),
            reader,
            span,
        })
    }

    /// The definition each constructor call of `compiled` makes an instance
    /// of, in request order. The scope bound each call it compiled, so one
    /// that does not resolve is a defect of this crate and panics.
    fn constructs(&self, compiled: &CompiledSourceUnit) -> Vec<DefinitionName> {
        compiled
            .instance_requests
            .iter()
            .map(|request| {
                self.definitions
                    .constructed(&request.definition)
                    .unwrap_or_else(|| {
                        panic!(
                            "the constructor call of `{}` in a unit about `{}` names a \
                             definition its scope binds",
                            request.definition,
                            self.frame.instance.name().as_str()
                        )
                    })
            })
            .collect()
    }
}

/// The unit of the member `decl`'s own expression, compiled in `scope`: a
/// param's default, expected to be of the param's `declared_type`; a let's
/// value, expected to be of its type when one is written; a constraint's
/// verdict, which has a unit only when it is a `Bool`. `compiled` is a let's
/// value already compiled for its type, which is not compiled again. A member
/// written in the braces of the sub `braces_of` is read as one. `None` for a
/// form with no expression of its own, and for a constraint of another type.
pub(crate) fn own_unit(
    decl: &MemberDecl,
    declared_type: Option<&Type>,
    compiled: Option<CompiledSourceUnit>,
    scope: &UnitScope<'_, '_>,
    braces_of: Option<&str>,
    diagnostics: &mut Vec<Diagnostic>,
    sink: &mut UnitSink,
) -> Option<UnitId> {
    let (expr, expected_type, reader, type_problem) = match decl {
        MemberDecl::Param(param) => (
            param.default.as_ref()?,
            declared_type,
            Reader::Member(param.name.clone()),
            None,
        ),
        MemberDecl::Let(binding) => (
            &binding.value,
            declared_type,
            Reader::Member(binding.name.clone()),
            None,
        ),
        MemberDecl::Constraint(constraint) => (
            &constraint.expr,
            Some(&Type::Bool),
            Reader::Constraint,
            Some(constraint_type_problem),
        ),
        _ => return None,
    };
    let reader = reader.written_in(braces_of);
    let compiled =
        compiled.unwrap_or_else(|| scope.local.compile(expr, expected_type, diagnostics));
    if let Some(type_problem) = type_problem
        && let Err(problem) = type_problem(&compiled.expr.result_type, expr.span)
    {
        diagnostics.extend(problem);
        return None;
    }
    Some(scope.push(compiled, reader, expr.span, sink))
}

/// Why a constraint whose expression, written at `span`, is of type `ty` has
/// no unit: it is not a `Bool`. The poison `Error` gives no report, since the
/// expression compiler reported its cause.
fn constraint_type_problem(ty: &Type, span: SourceSpan) -> Result<(), Option<Diagnostic>> {
    match ty {
        Type::Bool => Ok(()),
        Type::Error => Err(None),
        other => Err(Some(
            Diagnostic::error(format!(
                "a constraint must be a `Bool`, but this expression is a `{other}`"
            ))
            .with_code(DiagnosticCode::ConstraintExpressionNotBool)
            .with_label(DiagnosticLabel::new(span, "not a `Bool`")),
        )),
    }
}

/// The arguments of the single sub `sub`: its call-form arguments, whose
/// units compile in `call`, then its braces assignments, whose units compile
/// in `braces`, each expected to be of the type `parameter_type` gives its
/// parameter. An assignment's guard is numbered among the braces' guards, and
/// its condition, a `Bool`, compiles in `braces` too. With no scope, the
/// arguments and guards are listed with no unit.
pub(crate) fn sub_arguments<'t>(
    sub: &SubDecl,
    call: Option<&UnitScope<'_, '_>>,
    braces: Option<&UnitScope<'_, '_>>,
    parameter_type: impl Fn(&str) -> Option<&'t Type>,
    diagnostics: &mut Vec<Diagnostic>,
    sink: &mut UnitSink,
) -> Vec<Argument> {
    let mut arguments = call_arguments(
        &sub.args,
        &sub.name,
        call,
        &parameter_type,
        diagnostics,
        sink,
    );
    let braces_guards = BracesGuards::of(sub);
    for (parameter, value, guard) in sub.guarded_spec_param_overrides() {
        let reader = argument_reader(parameter, &sub.name);
        let unit = braces.map(|scope| {
            scope.unit(
                value,
                parameter_type(parameter),
                reader.clone(),
                diagnostics,
                sink,
            )
        });
        let guard = guard.map(|clause| Guard {
            index: braces_guards.index(&clause.condition),
            unit: braces.map(|scope| {
                scope.unit(
                    &clause.condition,
                    Some(&Type::Bool),
                    Reader::Guard(Some(Box::new(reader))),
                    diagnostics,
                    sink,
                )
            }),
        });
        arguments.push(Argument {
            parameter: identifier(parameter),
            written: ArgumentScope::Braces,
            guard,
            unit,
        });
    }
    arguments
}

/// The arguments written in the parentheses of a call `of` writes, each
/// `(parameter, value)`, with units compiled in `scope` as [`sub_arguments`]
/// does.
pub(crate) fn call_arguments<'t>(
    written: &[(String, Expr)],
    of: &str,
    scope: Option<&UnitScope<'_, '_>>,
    parameter_type: impl Fn(&str) -> Option<&'t Type>,
    diagnostics: &mut Vec<Diagnostic>,
    sink: &mut UnitSink,
) -> Vec<Argument> {
    let mut arguments = Vec::with_capacity(written.len());
    for (parameter, value) in written {
        let unit = scope.map(|scope| {
            scope.unit(
                value,
                parameter_type(parameter),
                argument_reader(parameter, of),
                diagnostics,
                sink,
            )
        });
        arguments.push(Argument {
            parameter: identifier(parameter),
            written: ArgumentScope::Call,
            guard: None,
            unit,
        });
    }
    arguments
}

fn argument_reader(parameter: &str, of: &str) -> Reader {
    Reader::Argument {
        parameter: parameter.to_string(),
        of: of.to_string(),
    }
}
