//! The table of what a unit reads: each reference its tree reads by a
//! unit-local id, where the reference's path starts, its steps typed against
//! the program's member tables, and what it reads at their end.
//!
//! These are this crate's own types, so that no expression-compiler type is
//! part of the second output. The expression compiler gives each reference's
//! steps as written; [`typed`] walks them against the member tables. That walk
//! is where a name is resolved against another definition's members, so it is
//! where a read of a `let` that is not `pub` is reported (PRD D13 item 14).
//! [`missing_reads`] walks a path the expression compiler found no member at
//! the same way, so that a read of a `let` a sub's braces declare, from
//! outside them, is reported as that (PRD D10(f)).
//!
//! The rule sees only what the walk types. A match arm's binder has no type
//! here, so a read through it stands at nothing and is taken as written; and
//! a member with no unit, one in an else branch or a match arm say, is not
//! walked at all. A read of a private `let` along either path is therefore not
//! reported yet: it is once the binder is typed, or the member has a unit,
//! since both reach [`typed`]. A guarded member has its units, so its reads
//! are walked.

use std::collections::BTreeMap;

use reify_compiler::{
    LocalReference, MissingMember, ReferenceRead as WrittenRead, ReferenceRoot as WrittenRoot,
    SourceStep, StructuralQuery,
};
use reify_core::{
    DefinitionName, Diagnostic, DiagnosticCode, DiagnosticLabel, ModuleName, PathElement, PathKey,
    PathName, PathStep, SourceSpan, Type, ValueCellId,
};
use reify_ir::{CompiledExpr, CompiledExprKind};

use crate::module_context::identifier;

/// The references one unit reads, in the order its compile minted them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReferenceTable {
    references: Vec<Reference>,
}

impl ReferenceTable {
    pub fn iter(&self) -> std::slice::Iter<'_, Reference> {
        self.references.iter()
    }

    /// The reference the unit's tree reads as `id`.
    pub fn get(&self, id: &ValueCellId) -> Option<&Reference> {
        self.references.iter().find(|reference| &reference.id == id)
    }

    pub fn len(&self) -> usize {
        self.references.len()
    }

    pub fn is_empty(&self) -> bool {
        self.references.is_empty()
    }
}

impl<'t> IntoIterator for &'t ReferenceTable {
    type Item = &'t Reference;
    type IntoIter = std::slice::Iter<'t, Reference>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// One thing a unit reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The id the unit's tree reads it as, local to the unit.
    pub id: ValueCellId,
    pub root: ReferenceRoot,
    pub steps: Vec<PathStep>,
    pub read: ReferenceRead,
}

/// Where a reference's steps start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferenceRoot {
    /// The instance the unit is about.
    Instance,
    /// The instance whose text wrote the sub's braces the unit is written in.
    Writer,
    /// A binder of the unit's own expression.
    Binder(ValueCellId),
    /// The element a forall block ranges over, which the block's variable
    /// names in its constraint's unit.
    Element,
}

/// What a reference reads at the end of its steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferenceRead {
    /// The value there.
    Value,
    /// Whether the thing there is present.
    Presence,
    /// A structural query of the instance there.
    Query(InstanceQuery),
    /// The unknown an `auto` argument for `parameter` stands for.
    ArgumentUnknown { parameter: PathName },
}

/// The structural queries an instance answers about its own members.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstanceQuery {
    Children,
    Members,
    Descendants,
}

/// What the steps taken so far stand at.
#[derive(Debug, Clone)]
pub(crate) enum Standing {
    /// An instance of the definition: a root, a sub, a collection's element.
    Instance(DefinitionName),
    /// A collection of the definition's instances.
    Collection(DefinitionName),
    /// A value of the definition: a cell holding a structure value, or a
    /// binder bound to one.
    Value(DefinitionName),
    /// A list of values of the definition.
    Values(DefinitionName),
    /// What the walk does not see into: a port, geometry, a cell typed by a
    /// trait or a type parameter, a cluster with several arms, anything
    /// unresolved. The steps after it are taken as written.
    Opaque,
}

/// A member as the walk sees it.
pub(crate) struct MemberView {
    /// What a step to the member stands at.
    pub(crate) standing: Standing,
    /// Whether it is a `let` that is not `pub`, which only its own
    /// definition's text may read. Of a name several branches declare, any.
    pub(crate) private_let: bool,
    /// The names of the `let`s its braces declare, when it is a sub written
    /// with braces; only the members of the same braces may read them.
    pub(crate) braces_lets: Vec<String>,
}

/// The program's member tables, as the walk reads them.
pub(crate) trait Tables {
    /// The member `name` of `definition`; `None` when the definition has no
    /// member of that name.
    fn member(&self, definition: &DefinitionName, name: &str) -> Option<MemberView>;

    /// What a value of type `ty`, written in the module `module`, stands at.
    fn value(&self, module: Option<&ModuleName>, ty: &Type) -> Standing;
}

/// The definitions a unit's roots stand at.
pub(crate) struct Roots<'r> {
    /// The definition of the instance the unit is about.
    pub(crate) instance: &'r DefinitionName,
    /// The definition whose text wrote the braces the unit is written in.
    pub(crate) writer: Option<&'r DefinitionName>,
    /// The module whose text the unit is, where its binders' types are
    /// written.
    pub(crate) text: Option<&'r ModuleName>,
    /// The type of each `let` of the braces the unit is written in.
    pub(crate) braces_lets: &'r BTreeMap<String, Type>,
    /// What a forall block's variable names, in the unit of the block's
    /// constraint.
    pub(crate) element: Option<&'r ElementOf>,
}

/// What a forall block's variable names.
#[derive(Debug, Clone)]
pub(crate) enum ElementOf {
    /// An element of the collection it ranges over, an instance of this
    /// definition.
    Instance(DefinitionName),
    /// One of the values it ranges over, of this type.
    Value(Type),
}

/// Where a unit's reads that it may not make are reported: the unit, in
/// words, and its expression.
pub(crate) struct ForbiddenReads<'d> {
    pub(crate) reader: String,
    pub(crate) span: SourceSpan,
    pub(crate) diagnostics: &'d mut Vec<Diagnostic>,
}

impl ForbiddenReads<'_> {
    /// A read of `writer`'s `let` `name`, written in the braces of its sub
    /// `sub`, from outside those braces, at `span`.
    fn braces_let(&mut self, name: &str, sub: &str, writer: &DefinitionName, span: SourceSpan) {
        self.diagnostics.push(
            Diagnostic::error(format!(
                "`{name}` is a `let` written in the braces of `{sub}` and can be read only \
                 there; write the `let` in `{}`",
                writer.name().as_str()
            ))
            .with_code(DiagnosticCode::BracesLetReadFromOutside)
            .with_label(DiagnosticLabel::new(span, "read from outside the braces")),
        );
    }

    fn private_let(&mut self, name: &str, definition: &DefinitionName) {
        self.diagnostics.push(
            Diagnostic::error(format!(
                "{} reads `{name}`, a `let` of `{}` that is not `pub`",
                self.reader,
                definition.name().as_str()
            ))
            .with_code(DiagnosticCode::PrivateLetReadFromAnotherDefinition)
            .with_label(DiagnosticLabel::new(self.span, "this expression")),
        );
    }
}

/// The references of the unit `tree`, as the expression compiler wrote
/// them, with their steps typed against `tables`. A step to a private `let`
/// of an instance whose text the unit is not is reported to `private`; the
/// reference is kept.
pub(crate) fn typed(
    references: &[LocalReference],
    tree: &CompiledExpr,
    roots: &Roots<'_>,
    tables: &impl Tables,
    reports: &mut ForbiddenReads<'_>,
) -> ReferenceTable {
    ReferenceTable {
        references: references
            .iter()
            .map(|reference| {
                let (root, walk) = walked(
                    &reference.root,
                    &reference.steps,
                    tree,
                    roots,
                    tables,
                    reports,
                );
                let mut steps = walk.steps;
                if reads_as_value(&reference.read, &walk.standing) {
                    steps.push(PathStep::AsValue);
                }
                Reference {
                    id: reference.id.clone(),
                    root,
                    steps,
                    read: read(&reference.read),
                }
            })
            .collect(),
    }
}

/// Whether a reference read as `read`, whose walk ends at `standing`, reads
/// the `as-value` there: a value read of an instance or a collection does
/// (decision 11, PRD 5.4).
fn reads_as_value(read: &WrittenRead, standing: &Standing) -> bool {
    matches!(read, WrittenRead::Value)
        && matches!(standing, Standing::Instance(_) | Standing::Collection(_))
}

/// Report each of `missing`, the members the paths of the unit `tree` found
/// missing, that is a `let` written in the braces of the sub its path's
/// steps reach: only the members of those braces may read it. The steps are
/// walked as [`typed`] walks a reference's.
pub(crate) fn missing_reads(
    missing: &[MissingMember],
    tree: &CompiledExpr,
    roots: &Roots<'_>,
    tables: &impl Tables,
    reports: &mut ForbiddenReads<'_>,
) {
    for path in missing {
        let (_, walk) = walked(&path.root, &path.steps, tree, roots, tables, reports);
        if let Some(braces) = walk.braces_at
            && braces.lets.contains(&path.member)
        {
            reports.braces_let(&path.member, &braces.sub, &braces.writer, path.span);
        }
    }
}

/// The walk of the steps `steps` from `root`, written in the unit `tree`.
fn walked<'w, 'd, T: Tables>(
    root: &WrittenRoot,
    steps: &[SourceStep],
    tree: &CompiledExpr,
    roots: &Roots<'_>,
    tables: &'w T,
    reports: &'w mut ForbiddenReads<'d>,
) -> (ReferenceRoot, Walk<'w, 'd, T>) {
    let mut walk = Walk {
        steps: Vec::new(),
        standing: Standing::Opaque,
        outside: false,
        braces_at: None,
        tables,
        reports,
    };
    let mut steps = steps;
    let root = match root {
        WrittenRoot::Own => {
            walk.standing = Standing::Instance(roots.instance.clone());
            // A unit written in a sub's braces is its writer's text about
            // the sub's instance.
            walk.outside = roots.writer.is_some();
            ReferenceRoot::Instance
        }
        WrittenRoot::Writer => {
            let writer = roots.writer.unwrap_or_else(|| {
                panic!(
                    "a unit of `{}` reads its writer only when written in braces",
                    roots.instance.name().as_str()
                )
            });
            walk.standing = Standing::Instance(writer.clone());
            ReferenceRoot::Writer
        }
        WrittenRoot::BracesLet => {
            let instance = roots.instance.name().as_str();
            let [SourceStep::Member(name), after @ ..] = steps else {
                panic!("a read of a braces `let` of `{instance}` steps first to the `let`")
            };
            let ty = roots.braces_lets.get(name).unwrap_or_else(|| {
                panic!("`{name}` is a `let` of the braces a unit of `{instance}` is written in")
            });
            walk.steps.push(PathStep::Braces);
            walk.steps.push(PathStep::Member(identifier(name)));
            walk.standing = tables.value(roots.text, ty);
            walk.outside = true;
            steps = after;
            ReferenceRoot::Instance
        }
        WrittenRoot::Binder { id } => {
            walk.standing =
                binder_type(tree, id).map_or(Standing::Opaque, |ty| tables.value(roots.text, &ty));
            walk.outside = true;
            ReferenceRoot::Binder(id.clone())
        }
        WrittenRoot::Element => {
            let element = roots.element.unwrap_or_else(|| {
                panic!(
                    "a unit of `{}` reads a forall block's element only when it binds one",
                    roots.instance.name().as_str()
                )
            });
            walk.standing = match element {
                ElementOf::Instance(definition) => Standing::Instance(definition.clone()),
                ElementOf::Value(ty) => tables.value(roots.text, ty),
            };
            walk.outside = true;
            ReferenceRoot::Element
        }
    };
    for step in steps {
        walk.step(step);
    }
    (root, walk)
}

/// A sub written with braces that declare `let`s, as the last step of a walk
/// reached it.
struct BracesAt {
    sub: String,
    /// The definition whose text wrote the braces.
    writer: DefinitionName,
    lets: Vec<String>,
}

struct Walk<'w, 'd, T> {
    steps: Vec<PathStep>,
    standing: Standing,
    /// Whether the walk stands outside the instance whose text the unit is:
    /// after any step (into a sub, a collection's element or an opened
    /// value), at a binder, or at the instance root of braces.
    outside: bool,
    /// The sub the last step reached, when its braces declare `let`s.
    braces_at: Option<BracesAt>,
    tables: &'w T,
    reports: &'w mut ForbiddenReads<'d>,
}

impl<T: Tables> Walk<'_, '_, T> {
    /// Take `step`. A count step is the step to its collection's count
    /// cell, which stands in for the step to the collection before it.
    fn step(&mut self, step: &SourceStep) {
        self.braces_at = None;
        let standing = std::mem::replace(&mut self.standing, Standing::Opaque);
        self.standing = match (standing, step) {
            (_, SourceStep::Count) => {
                let collection = match self.steps.pop() {
                    Some(PathStep::Member(name)) => name,
                    other => {
                        panic!("a count step follows the step to its collection, not {other:?}")
                    }
                };
                self.steps.push(PathStep::Count(collection));
                Standing::Opaque
            }
            (Standing::Instance(definition), SourceStep::Member(name)) => {
                self.member(&definition, name)
            }
            (Standing::Value(definition), SourceStep::Member(name)) => {
                self.steps.push(PathStep::Open(None));
                self.outside = true;
                self.member(&definition, name)
            }
            (Standing::Collection(definition), SourceStep::Index(_) | SourceStep::Key(_)) => {
                self.steps.push(as_written(step));
                Standing::Instance(definition)
            }
            (Standing::Values(definition), SourceStep::Index(_) | SourceStep::Key(_)) => {
                self.steps.push(as_written(step));
                Standing::Value(definition)
            }
            _ => {
                self.steps.push(as_written(step));
                Standing::Opaque
            }
        };
        self.outside = true;
    }

    fn member(&mut self, definition: &DefinitionName, name: &str) -> Standing {
        self.steps.push(PathStep::Member(identifier(name)));
        let Some(member) = self.tables.member(definition, name) else {
            return Standing::Opaque;
        };
        if self.outside && member.private_let {
            self.reports.private_let(name, definition);
        }
        if !member.braces_lets.is_empty() {
            self.braces_at = Some(BracesAt {
                sub: name.to_string(),
                writer: definition.clone(),
                lets: member.braces_lets,
            });
        }
        member.standing
    }
}

/// A step as written, converted one to one.
fn as_written(step: &SourceStep) -> PathStep {
    match step {
        SourceStep::Member(name) => PathStep::Member(identifier(name)),
        SourceStep::Index(index) => PathStep::Element(PathElement::Index(
            u64::try_from(*index)
                .unwrap_or_else(|_| panic!("a path's written index is a literal >= 0: {index}")),
        )),
        SourceStep::Key(key) => PathStep::Element(PathElement::Key(PathKey::new(key.as_str()))),
        SourceStep::Count => unreachable!("a count step is typed with the step before it"),
    }
}

fn read(read: &WrittenRead) -> ReferenceRead {
    match read {
        WrittenRead::Value => ReferenceRead::Value,
        WrittenRead::Presence => ReferenceRead::Presence,
        WrittenRead::Query(query) => ReferenceRead::Query(match query {
            StructuralQuery::Children => InstanceQuery::Children,
            StructuralQuery::Members => InstanceQuery::Members,
            StructuralQuery::Descendants => InstanceQuery::Descendants,
        }),
        WrittenRead::ArgumentUnknown { parameter } => ReferenceRead::ArgumentUnknown {
            parameter: identifier(parameter),
        },
    }
}

/// The type `tree` gives the binder `id`: a typed lambda parameter's, or a
/// quantifier's variable's, the element of what it ranges over. `None` for a
/// binder the tree gives no type, a match arm's.
fn binder_type(tree: &CompiledExpr, id: &ValueCellId) -> Option<Type> {
    let found = match &tree.kind {
        CompiledExprKind::Lambda { param_ids, .. } => {
            let position = param_ids.iter().position(|param| param == id);
            match (&tree.result_type, position) {
                (Type::Function { params, .. }, Some(position)) => params.get(position).cloned(),
                _ => None,
            }
        }
        CompiledExprKind::Quantifier {
            variable_id,
            collection,
            ..
        } if variable_id == id => match &collection.result_type {
            Type::List(element) | Type::Set(element) | Type::Keyed(element) => {
                Some((**element).clone())
            }
            _ => None,
        },
        _ => None,
    };
    if found.is_some() {
        return found;
    }
    let mut in_child = None;
    tree.for_each_child(&mut |child| {
        if in_child.is_none() {
            in_child = binder_type(child, id);
        }
    });
    in_child
}
