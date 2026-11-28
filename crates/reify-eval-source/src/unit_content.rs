//! What a unit of source means, as one hash: the content a unit is compared
//! and keyed by. It holds no definition name and no source position: the
//! compiled tree's hash covers neither, and its references are local to it.
//! It holds the body of every function the unit reaches, since editing one
//! changes what the unit computes (docs/prds/instances-on-the-core.md Part 11,
//! item 5).

use reify_core::hash::ContentHash;
use reify_core::{DefinitionName, InstancePath, PathName, PathStep, ValueCellId};
use reify_ir::{CompiledExpr, CompiledExprKind, CompiledFunction};

use crate::module_context::{ModuleContext, ModuleSet};
use crate::reference_table::{
    InstanceQuery, Reference, ReferenceRead, ReferenceRoot, ReferenceTable,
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
/// are `references` and whose text is `text`'s, among `modules`. A function
/// the tree reaches, calling it or through a function that does, is folded
/// in once, in the order a depth-first walk in tree order first calls it; a
/// call with no body here, a built-in's, is the built-in code's version.
pub(crate) fn content<'p, 'm>(
    tree: &CompiledExpr,
    references: &ReferenceTable,
    text: &'p ModuleContext<'m>,
    modules: &ModuleSet<'p, 'm>,
) -> UnitContent {
    let mut callees = Callees {
        modules,
        folded: Vec::new(),
        contents: Vec::new(),
    };
    callees.visit(tree, text);
    let parts = [
        ContentHash::of_u64(BUILT_IN_CODE_VERSION),
        tree.content_hash,
    ]
    .into_iter()
    .chain(references.iter().map(reference_content))
    .chain(callees.contents);
    UnitContent(ContentHash::combine_all(parts))
}

/// The functions a unit reaches, each folded once, at its first call.
struct Callees<'s, 'p, 'm> {
    modules: &'s ModuleSet<'p, 'm>,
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
                self.contents.push(body.content());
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

    fn content(&self) -> ContentHash {
        let defaults = self.defaults.iter().map(|default| match default {
            Some(expr) => ContentHash::of_u64(1).combine(expr.content_hash),
            None => ContentHash::of_u64(0),
        });
        let lets = self
            .lets
            .iter()
            .map(|(name, value)| ContentHash::of_str(name).combine(value.content_hash));
        ContentHash::combine_all([
            ContentHash::combine_all(defaults),
            ContentHash::combine_all(lets),
            self.result.content_hash,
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
