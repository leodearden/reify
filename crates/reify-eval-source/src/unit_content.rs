//! What a unit of source means, as one hash: the content a unit is compared
//! and keyed by. It holds no definition name and no source position: the
//! compiled tree's hash covers neither, its references are local to it, and
//! a read of the instance itself, with a trait call dispatched on it, is
//! hashed by meaning, not by the conformer's name. It holds the body of every
//! function the unit reaches, since editing one changes what the unit
//! computes (docs/prds/instances-on-the-core.md Part 11, item 5).

use reify_compiler::{TopologyTemplate, assoc_fn_symbol};
use reify_core::hash::ContentHash;
use reify_core::{DefinitionName, InstancePath, PathName, PathStep, Type, ValueCellId};
use reify_ir::{CompiledExpr, CompiledExprKind, CompiledFunction};

use crate::module_context::{ModuleContext, ModuleSet};
use crate::reference_table::{
    InstanceQuery, Reference, ReferenceRead, ReferenceRoot, ReferenceTable, Roots,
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
/// built-in code's version.
pub(crate) fn content<'p, 'm>(
    tree: &CompiledExpr,
    references: &ReferenceTable,
    roots: &Roots<'_>,
    text: &'p ModuleContext<'m>,
    modules: &ModuleSet<'p, 'm>,
) -> UnitContent {
    let own = InstanceReads::of_unit(references, roots, modules);
    let mut callees = Callees {
        modules,
        own: &own,
        folded: Vec::new(),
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

/// The functions a unit reaches, each folded once, at its first call.
struct Callees<'s, 'p, 'm> {
    modules: &'s ModuleSet<'p, 'm>,
    /// The unit's reads of the instance itself.
    own: &'s InstanceReads<'m>,
    folded: Vec<&'m CompiledFunction>,
    contents: Vec<ContentHash>,
}

impl<'p, 'm> Callees<'_, 'p, 'm> {
    /// Fold each function `expr`, written in `module`'s text, calls, and
    /// those its body reaches in turn.
    fn visit(&mut self, expr: &CompiledExpr, module: &'p ModuleContext<'m>) {
        if let CompiledExprKind::UserFunctionCall { function_name, .. } = &expr.kind {
            for (function, declaring) in self.modules.functions_called(module, function_name) {
                if self
                    .folded
                    .iter()
                    .any(|folded| std::ptr::eq(*folded, function))
                {
                    continue;
                }
                self.folded.push(function);
                let body = FunctionBody::of(function);
                self.contents
                    .push(body.content(&self.own.of_conformer_fn(function)));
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
                .map(|default| default.clone().map(by_meaning))
                .collect(),
            lets: function
                .body
                .let_bindings
                .iter()
                .map(|(name, value)| (name.clone(), by_meaning(value.clone())))
                .collect(),
            result: by_meaning(function.body.result_expr.clone()),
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

/// `expr` by meaning: each constructor in it without the existing compile's
/// copy of the constructed definition's members (its defaults, lets and
/// geometry lets), which the new mode's constructor does not carry, and every
/// hash rebuilt. So editing a definition's default changes that default's
/// unit, not a function that constructs the definition.
fn by_meaning(mut expr: CompiledExpr) -> CompiledExpr {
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

impl<'m> InstanceReads<'m> {
    /// The reads of a unit whose roots are `roots`: each reference with no steps
    /// that reads the value of the instance the unit is about, or in a sub's
    /// braces of the writer. Their ids are local to the unit already.
    fn of_unit(
        references: &ReferenceTable,
        roots: &Roots<'_>,
        modules: &ModuleSet<'_, 'm>,
    ) -> Self {
        let reads = references
            .iter()
            .filter(|reference| {
                reference.steps.is_empty() && matches!(reference.read, ReferenceRead::Value)
            })
            .filter_map(|reference| {
                let definition = match &reference.root {
                    ReferenceRoot::Instance => roots.instance,
                    ReferenceRoot::Writer => roots.writer?,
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

    /// The reads of its `self` parameter in `function`'s body, when
    /// `function` is the per-conformer function of a trait call dispatched on
    /// one of these reads; else none. Every parameter's and let's id in such
    /// a body is minted in the function's own symbol, so each is renamed.
    fn of_conformer_fn(&self, function: &CompiledFunction) -> InstanceReads<'m> {
        let conformer = self.reads.iter().find_map(|(_, template)| {
            dispatched_by_meaning(template, &function.name).map(|name| (*template, name))
        });
        match conformer {
            Some((template, by_meaning)) => InstanceReads {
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
