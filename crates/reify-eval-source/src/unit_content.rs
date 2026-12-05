//! What a unit of source means, as one hash: the content a unit is compared
//! and keyed by. It holds no definition name and no source position: the
//! compiled tree's hash covers neither, its references are local to it, and
//! a read of the instance itself, with a trait call dispatched on it, is
//! hashed by meaning, not by the conformer's name. It holds the body of every
//! function the unit reaches, since editing one changes what the unit
//! computes (docs/prds/instances-on-the-core.md Part 11, item 5).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use reify_compiler::{TopologyTemplate, assoc_fn_symbol};
use reify_core::hash::ContentHash;
use reify_core::{DefinitionName, InstancePath, PathName, PathStep, Type, ValueCellId};
use reify_ir::{CompiledExpr, CompiledExprKind, CompiledFunction};

use crate::module_context::{ModuleContext, ModuleSet};
use crate::reference_table::{
    ElementOf, InstanceQuery, Reference, ReferenceRead, ReferenceRoot, ReferenceTable, Roots,
};

/// The version of the built-in code a unit's operators and built-in
/// functions run, folded into every unit's content. Bump it when what a
/// built-in computes changes.
const BUILT_IN_CODE_VERSION: u64 = 1;

/// A unit's content: equal for two units that mean the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnitContent(ContentHash);

impl UnitContent {
    pub fn hash(self) -> ContentHash {
        self.0
    }
}

/// The content of the unit whose compiled tree is `tree`, whose references
/// are `references`, whose roots are `roots` and whose text is `text`'s,
/// among `modules`. A function the tree reaches, calling it or through a
/// function that does, is folded in once, in the order a depth-first walk in
/// tree order first calls it; a call with no body here, a built-in's, is the
/// built-in code's version. A function's content is taken from `functions`,
/// computed there the first time any unit reaches it.
pub(crate) fn content<'p, 'm>(
    tree: &CompiledExpr,
    references: &ReferenceTable,
    roots: &Roots<'_>,
    text: &'p ModuleContext<'m>,
    modules: &ModuleSet<'p, 'm>,
    functions: &mut FunctionContents<'m>,
) -> UnitContent {
    let own = InstanceReads::of_unit(references, roots, modules);
    let mut callees = Callees {
        modules,
        own: &own,
        functions,
        folded: HashSet::new(),
        contents: Vec::new(),
    };
    callees.visit(tree, text);
    let parts = [
        ContentHash::of_u64(BUILT_IN_CODE_VERSION),
        own.by_meaning(tree.clone()).content_hash,
    ]
    .into_iter()
    .chain(references.iter().map(reference_content))
    .chain(callees.contents);
    UnitContent(ContentHash::combine_all(parts))
}

/// The content of each function the units of one lowering reach, with its
/// body by meaning, each computed once: a body per function, a content per
/// function and the conformer a call of it is dispatched on, if any.
#[derive(Default)]
pub(crate) struct FunctionContents<'m> {
    bodies: HashMap<ByAddress<'m, CompiledFunction>, Rc<FunctionBody>>,
    contents: HashMap<
        (
            ByAddress<'m, CompiledFunction>,
            Option<ByAddress<'m, TopologyTemplate>>,
        ),
        ContentHash,
    >,
}

impl<'m> FunctionContents<'m> {
    fn body(&mut self, function: &'m CompiledFunction) -> Rc<FunctionBody> {
        Rc::clone(
            self.bodies
                .entry(ByAddress(function))
                .or_insert_with(|| Rc::new(FunctionBody::of(function))),
        )
    }

    /// The content of `function`, whose body is `body`, called by a unit
    /// whose reads of the instance itself are `own`.
    fn content(
        &mut self,
        function: &'m CompiledFunction,
        body: &FunctionBody,
        own: &InstanceReads<'m>,
    ) -> ContentHash {
        let conformer = own.conformer_of(function);
        let key = (
            ByAddress(function),
            conformer
                .as_ref()
                .map(|conformer| ByAddress(conformer.template)),
        );
        *self
            .contents
            .entry(key)
            .or_insert_with(|| body.content(&InstanceReads::in_body(function, conformer)))
    }
}

/// A reference compared and hashed by the address it holds: each function and
/// template of the program is one value, borrowed for the whole lowering.
struct ByAddress<'m, T>(&'m T);

impl<T> Clone for ByAddress<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ByAddress<'_, T> {}

impl<T> PartialEq for ByAddress<'_, T> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl<T> Eq for ByAddress<'_, T> {}

impl<T> Hash for ByAddress<'_, T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::ptr::hash(self.0, state);
    }
}

/// The functions a unit reaches, each folded once, at its first call.
struct Callees<'s, 'p, 'm> {
    modules: &'s ModuleSet<'p, 'm>,
    /// The unit's reads of the instance itself.
    own: &'s InstanceReads<'m>,
    functions: &'s mut FunctionContents<'m>,
    folded: HashSet<ByAddress<'m, CompiledFunction>>,
    contents: Vec<ContentHash>,
}

impl<'p, 'm> Callees<'_, 'p, 'm> {
    /// Fold each function `expr`, written in `module`'s text, calls, and
    /// those its body reaches in turn.
    fn visit(&mut self, expr: &CompiledExpr, module: &'p ModuleContext<'m>) {
        if let CompiledExprKind::UserFunctionCall { function_name, .. } = &expr.kind {
            for (function, declaring) in self.modules.functions_called(module, function_name) {
                if !self.folded.insert(ByAddress(function)) {
                    continue;
                }
                let body = self.functions.body(function);
                self.contents
                    .push(self.functions.content(function, &body, self.own));
                for written in body.expressions() {
                    self.visit(written, declaring);
                }
            }
        }
        expr.for_each_child(&mut |child| self.visit(child, module));
    }
}

/// A function's compiled text, by meaning: its parameters' defaults, its let
/// bindings and its result.
struct FunctionBody {
    defaults: Vec<Option<CompiledExpr>>,
    lets: Vec<(String, CompiledExpr)>,
    result: CompiledExpr,
}

impl FunctionBody {
    fn of(function: &CompiledFunction) -> Self {
        Self {
            defaults: function
                .param_defaults
                .iter()
                .map(|default| default.clone().map(without_copied_members))
                .collect(),
            lets: function
                .body
                .let_bindings
                .iter()
                .map(|(name, value)| (name.clone(), without_copied_members(value.clone())))
                .collect(),
            result: without_copied_members(function.body.result_expr.clone()),
        }
    }

    /// The body's content, its reads of the instance `own` names hashed by
    /// meaning.
    fn content(&self, own: &InstanceReads<'_>) -> ContentHash {
        let hash = |expr: &CompiledExpr| own.by_meaning(expr.clone()).content_hash;
        let defaults = self.defaults.iter().map(|default| match default {
            Some(expr) => ContentHash::of_u64(1).combine(hash(expr)),
            None => ContentHash::of_u64(0),
        });
        let lets = self
            .lets
            .iter()
            .map(|(name, value)| ContentHash::of_str(name).combine(hash(value)));
        ContentHash::combine_all([
            ContentHash::combine_all(defaults),
            ContentHash::combine_all(lets),
            hash(&self.result),
        ])
    }

    fn expressions(&self) -> impl Iterator<Item = &CompiledExpr> {
        self.defaults
            .iter()
            .flatten()
            .chain(self.lets.iter().map(|(_, value)| value))
            .chain([&self.result])
    }
}

/// `expr` with each constructor in it without the existing compile's copy of
/// the constructed definition's members (its defaults, lets and geometry
/// lets), which the new mode's constructor does not carry, and every hash
/// rebuilt. So editing a definition's default changes that default's unit,
/// not a function that constructs the definition.
fn without_copied_members(mut expr: CompiledExpr) -> CompiledExpr {
    drop_copied_members(&mut expr);
    expr.map_value_refs(&mut |id| id)
}

fn drop_copied_members(expr: &mut CompiledExpr) {
    if let CompiledExprKind::StructureInstanceCtor {
        defaults,
        lets,
        geometry_lets,
        ..
    } = &mut expr.kind
    {
        defaults.clear();
        lets.clear();
        geometry_lets.clear();
    }
    expr.for_each_child_mut(&mut drop_copied_members);
}

/// The reads of the instance itself in one expression, each with the
/// template of the definition it is an instance of. Such a read is typed by
/// that definition, and a trait call dispatched on it is named by the
/// conformer's symbol; by meaning, neither names the definition.
struct InstanceReads<'m> {
    reads: Vec<(ValueCellId, &'m TopologyTemplate)>,
    /// In a per-conformer function's body, the ids minted in its symbol.
    minted: Option<MintedIds>,
}

/// The ids of a per-conformer function's parameters and lets, minted in its
/// symbol, which names the conformer, and the entity they have by meaning.
struct MintedIds {
    symbol: String,
    by_meaning: String,
}

/// The definition a trait call is dispatched on, by its template, and the
/// call's name by meaning ([`dispatched_by_meaning`]).
struct Conformer<'m> {
    template: &'m TopologyTemplate,
    by_meaning: String,
}

impl<'m> InstanceReads<'m> {
    /// The reads of a unit whose roots are `roots`: each reference that reads
    /// the value of the instance the unit is about, or in a sub's braces of
    /// the writer, its one step `/as-value`. Their ids are local to the unit
    /// already.
    fn of_unit(
        references: &ReferenceTable,
        roots: &Roots<'_>,
        modules: &ModuleSet<'_, 'm>,
    ) -> Self {
        let reads = references
            .iter()
            .filter(|reference| {
                reference.steps == [PathStep::AsValue]
                    && matches!(reference.read, ReferenceRead::Value)
            })
            .filter_map(|reference| {
                let definition = match &reference.root {
                    ReferenceRoot::Instance => roots.instance,
                    ReferenceRoot::Writer => roots.writer?,
                    ReferenceRoot::Element => match roots.element? {
                        ElementOf::Instance(definition) => definition,
                        ElementOf::Value(_) => return None,
                    },
                    ReferenceRoot::Binder(_) => return None,
                };
                Some((reference.id.clone(), template_of(definition, modules)))
            })
            .collect();
        Self {
            reads,
            minted: None,
        }
    }

    /// The conformer a call of `function` is dispatched on, when `function`
    /// is the per-conformer function of a trait call dispatched on one of
    /// these reads.
    fn conformer_of(&self, function: &CompiledFunction) -> Option<Conformer<'m>> {
        self.reads.iter().find_map(|(_, template)| {
            dispatched_by_meaning(template, &function.name).map(|by_meaning| Conformer {
                template,
                by_meaning,
            })
        })
    }

    /// The reads of its `self` parameter in `function`'s body, when a call of
    /// it is dispatched on an instance of `conformer`; else none. Every
    /// parameter's and let's id in such a body is minted in the function's
    /// own symbol, so each is renamed.
    fn in_body(function: &CompiledFunction, conformer: Option<Conformer<'m>>) -> Self {
        match conformer {
            Some(Conformer {
                template,
                by_meaning,
            }) => InstanceReads {
                reads: vec![(ValueCellId::new(&function.name, "self"), template)],
                minted: Some(MintedIds {
                    symbol: function.name.clone(),
                    by_meaning,
                }),
            },
            None => InstanceReads {
                reads: Vec::new(),
                minted: None,
            },
        }
    }

    fn template(&self, id: &ValueCellId) -> Option<&'m TopologyTemplate> {
        self.reads
            .iter()
            .find(|(read, _)| read == id)
            .map(|(_, template)| *template)
    }

    /// `expr` by meaning: each read of the instance typed as [`self_type`],
    /// each trait call dispatched on one named by [`dispatched_by_meaning`],
    /// and every hash rebuilt.
    fn by_meaning(&self, mut expr: CompiledExpr) -> CompiledExpr {
        if self.reads.is_empty() {
            return expr;
        }
        self.retype(&mut expr);
        expr.map_value_refs(&mut |id| match &self.minted {
            Some(minted) if id.entity == minted.symbol => {
                ValueCellId::new(&minted.by_meaning, &id.member)
            }
            _ => id,
        })
    }

    fn retype(&self, expr: &mut CompiledExpr) {
        match &mut expr.kind {
            CompiledExprKind::ValueRef(id) if self.template(id).is_some() => {
                expr.result_type = self_type();
            }
            CompiledExprKind::UserFunctionCall {
                function_name,
                args,
            } => {
                let receiver = args.first().and_then(|receiver| match &receiver.kind {
                    CompiledExprKind::ValueRef(id) => self.template(id),
                    _ => None,
                });
                if let Some(name) =
                    receiver.and_then(|template| dispatched_by_meaning(template, function_name))
                {
                    *function_name = name;
                }
            }
            _ => {}
        }
        expr.for_each_child_mut(&mut |child| self.retype(child));
    }
}

/// The type a read of the instance itself has by meaning: `self` is a
/// keyword, so it names no definition.
fn self_type() -> Type {
    Type::StructureRef("self".to_string())
}

/// The name, by meaning, of a call of `symbol` dispatched on an instance of
/// `template`'s definition, when `symbol` is the per-conformer symbol of one
/// of its instance associated functions: its trait and function, with no
/// conformer. The form is no function's name, so it is no call's either.
fn dispatched_by_meaning(template: &TopologyTemplate, symbol: &str) -> Option<String> {
    template
        .assoc_fns
        .iter()
        .find(|assoc_fn| assoc_fn_symbol(&template.name, assoc_fn) == symbol)
        .map(|assoc_fn| format!("self.({}::{})", assoc_fn.trait_name, assoc_fn.fn_name))
}

/// The existing compile's template of `definition`.
fn template_of<'m>(
    definition: &DefinitionName,
    modules: &ModuleSet<'_, 'm>,
) -> &'m TopologyTemplate {
    modules
        .module(definition.module())
        .and_then(|module| module.own_template(definition.name().as_str()))
        .unwrap_or_else(|| {
            panic!(
                "the definition `{}` has a template in a module of the program",
                definition.name().as_str()
            )
        })
}

fn reference_content(reference: &Reference) -> ContentHash {
    let Reference {
        id,
        root,
        steps,
        read,
    } = reference;
    ContentHash::combine_all([
        id_content(id),
        root_content(root),
        read_content(read),
        steps_content(steps),
    ])
}

fn id_content(id: &ValueCellId) -> ContentHash {
    ContentHash::of_str(&id.entity).combine(ContentHash::of_str(&id.member))
}

fn root_content(root: &ReferenceRoot) -> ContentHash {
    match root {
        ReferenceRoot::Instance => ContentHash::of_u64(0),
        ReferenceRoot::Writer => ContentHash::of_u64(1),
        ReferenceRoot::Binder(id) => ContentHash::of_u64(2).combine(id_content(id)),
        ReferenceRoot::Element => ContentHash::of_u64(3),
    }
}

fn read_content(read: &ReferenceRead) -> ContentHash {
    match read {
        ReferenceRead::Value => ContentHash::of_u64(0),
        ReferenceRead::Presence => ContentHash::of_u64(1),
        ReferenceRead::Query(query) => {
            ContentHash::of_u64(2).combine(ContentHash::of_u64(match query {
                InstanceQuery::Children => 0,
                InstanceQuery::Members => 1,
                InstanceQuery::Descendants => 2,
            }))
        }
        ReferenceRead::ArgumentUnknown { parameter } => {
            ContentHash::of_u64(3).combine(ContentHash::of_str(parameter.as_str()))
        }
    }
}

/// The steps through the one text form of a path, after a fixed root.
fn steps_content(steps: &[PathStep]) -> ContentHash {
    let root = DefinitionName::new(
        None,
        PathName::new("unit").unwrap_or_else(|e| panic!("`unit` is an identifier: {e:?}")),
    );
    let path = InstancePath::from_steps(root, steps.to_vec()).unwrap_or_else(|e| {
        panic!("a typed reference opens a value only before a member: {steps:?}: {e:?}")
    });
    ContentHash::of_str(&path.to_string())
}
