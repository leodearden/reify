//! What a cell's unit may ask that no kind of this crate evaluates yet,
//! each with the leaf that builds it. A cell that asks one answers this
//! crate's failure under `no-kind-supplied`, naming it: never a default.
//!
//! Forms of the tree are found by one census before the first round: the
//! evaluator has no hook for them, and some panic without engine context.
//! The census is conservative: a form in an arm no round would take still
//! counts. Reads are the reader's to find, when the walk asks for one, so a
//! read in an untaken arm fails nothing (rule A).

use std::ops::ControlFlow;

use reify_core::Type;
use reify_ir::{CompiledExpr, CompiledExprKind, DeterminacyPredicateKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unbuilt {
    /// A constructor call, which makes an instance (#10651).
    MakingAnInstance,
    /// A call of a function written in source, the standard library's
    /// included (#10651).
    UserFunction,
    /// `undetermined`, `constrained` or `partially_determined` (#10661).
    StateTest,
    /// A selector, or a node typed geometry, feature or selector (#10611).
    SelectorOrGeometry,
    /// A purpose's reflective query on its subject (#10657).
    PurposeReflection,
    /// A reflective list of cells (#10650).
    ReflectiveList,
    /// A meta access, which the evaluator cannot answer without the meta
    /// blocks no cell is given.
    MetaAccess,
    /// `present(..)` (#10647).
    Presence,
    /// `children`, `members` or `descendants` (#10650).
    StructuralQuery,
    /// An instance read as a value (#10650).
    InstanceAsValue,
    /// A read through a binder or a value (#10652).
    ReadThroughBinder,
    /// A path step other than a member, such as an element (#10649).
    ElementStep,
    /// The unknown an `auto` argument stands for (#10655, #10656).
    ArgumentUnknown,
    /// An argument the second output built no unit for: one in braces that
    /// also declare a `let`, or whose names no one scope binds (#10653).
    ArgumentWithNoUnit,
}

/// The first form of `tree`, in pre-order, that no kind evaluates yet.
pub(crate) fn census(tree: &CompiledExpr) -> Option<Unbuilt> {
    fn visit(node: &CompiledExpr) -> ControlFlow<Unbuilt> {
        if let Some(unbuilt) = unbuilt_form(node) {
            return ControlFlow::Break(unbuilt);
        }
        node.try_for_each_child(&mut visit)
    }
    match visit(tree) {
        ControlFlow::Break(unbuilt) => Some(unbuilt),
        ControlFlow::Continue(()) => None,
    }
}

/// A read is the reader's to answer, whatever its type: a read of a
/// geometry member no kind supplies is blocked (scenario G1).
fn unbuilt_form(node: &CompiledExpr) -> Option<Unbuilt> {
    let read = matches!(node.kind, CompiledExprKind::ValueRef(_));
    if !read
        && matches!(
            node.result_type,
            Type::Geometry | Type::Feature | Type::Selector(_)
        )
    {
        return Some(Unbuilt::SelectorOrGeometry);
    }
    match &node.kind {
        CompiledExprKind::StructureInstanceCtor { .. } => Some(Unbuilt::MakingAnInstance),
        CompiledExprKind::UserFunctionCall { .. } => Some(Unbuilt::UserFunction),
        CompiledExprKind::DeterminacyPredicate { kind, .. } => match kind {
            DeterminacyPredicateKind::Determined => None,
            DeterminacyPredicateKind::Undetermined
            | DeterminacyPredicateKind::Constrained
            | DeterminacyPredicateKind::PartiallyDetermined => Some(Unbuilt::StateTest),
        },
        CompiledExprKind::AdHocSelector { .. }
        | CompiledExprKind::ResolveSelector { .. }
        | CompiledExprKind::CrossSubGeometryRef(_) => Some(Unbuilt::SelectorOrGeometry),
        CompiledExprKind::PurposeReflectiveAggregation { .. } => Some(Unbuilt::PurposeReflection),
        CompiledExprKind::ReflectiveCellList(_) => Some(Unbuilt::ReflectiveList),
        CompiledExprKind::MetaAccess { .. } => Some(Unbuilt::MetaAccess),
        CompiledExprKind::Literal(_)
        | CompiledExprKind::ValueRef(_)
        | CompiledExprKind::BinOp { .. }
        | CompiledExprKind::UnOp { .. }
        | CompiledExprKind::FunctionCall { .. }
        | CompiledExprKind::Conditional { .. }
        | CompiledExprKind::Match { .. }
        | CompiledExprKind::Lambda { .. }
        | CompiledExprKind::ListLiteral(_)
        | CompiledExprKind::SetLiteral(_)
        | CompiledExprKind::MapLiteral(_)
        | CompiledExprKind::IndexAccess { .. }
        | CompiledExprKind::MethodCall { .. }
        | CompiledExprKind::Quantifier { .. }
        | CompiledExprKind::OptionSome(_)
        | CompiledExprKind::OptionNone
        | CompiledExprKind::RangeConstructor { .. }
        | CompiledExprKind::VariantCtor { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Unbuilt, census};
    use crate::test_support::{compiled, member_unit};

    const SOURCE: &str = "structure def Plate { param t : Length = 1mm }\n\
                          fn twice(x : Length) -> Length { x * 2 }\n\
                          structure def A { param t : Length = 1mm  sub s : Plate  \
                          let c = Plate()  \
                          let f = twice(t)  \
                          let k = constrained(t)  \
                          let pd = partially_determined(t)  \
                          let u = undetermined(t)  \
                          let plain = t * 2 + 1mm  \
                          let d = if determined(self.s.t) then t else 0mm }\n";

    fn census_of(member: &str) -> Option<Unbuilt> {
        let definitions = compiled(SOURCE);
        census(&member_unit(&definitions, "A", member).tree)
    }

    #[test]
    fn making_an_instance_is_not_built() {
        assert_eq!(census_of("c"), Some(Unbuilt::MakingAnInstance));
    }

    #[test]
    fn a_user_function_is_not_built() {
        assert_eq!(census_of("f"), Some(Unbuilt::UserFunction));
    }

    #[test]
    fn the_state_tests_but_determined_are_not_built() {
        for member in ["k", "pd", "u"] {
            assert_eq!(census_of(member), Some(Unbuilt::StateTest), "`{member}`");
        }
    }

    #[test]
    fn arithmetic_and_determined_are_built() {
        assert_eq!(census_of("plain"), None);
        assert_eq!(census_of("d"), None);
    }
}
