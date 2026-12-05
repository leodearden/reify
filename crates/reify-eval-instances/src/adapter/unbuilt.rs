//! Finding what a cell's unit asks that no kind of this crate evaluates
//! yet (`Unbuilt`). A cell that asks one answers this crate's failure under
//! `no-kind-supplied`, naming it: never a default.
//!
//! Forms of the tree are found by one census before the first round: the
//! evaluator has no hook for them, and some panic without engine context.
//! The census is conservative: a form in an arm no round would take still
//! counts. Reads are the reader's to find, when the walk asks for one, so a
//! read in an untaken arm fails nothing (rule A).

use std::ops::ControlFlow;

use reify_core::Type;
use reify_ir::{CompiledExpr, CompiledExprKind, DeterminacyPredicateKind, Value};

use crate::failure::Unbuilt;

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
    if opens_a_structure_value(node) {
        return Some(Unbuilt::OpeningAValue);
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
        CompiledExprKind::PurposeReflectiveAggregation { .. }
        | CompiledExprKind::ReflectiveCellList(_) => Some(Unbuilt::PurposeReflection),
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

/// The type the existing compile gives an element of a structural query and
/// a purpose's generic subject: a copy of reify-compiler's
/// `WILDCARD_STRUCTURE_KIND`, recorded in PRD section 16.
const WILDCARD_STRUCTURE: &str = "Structure";

/// A member read on a structure value that the second output's walk did not
/// type: the compiler lowers `<receiver>.<member>` on a structure-typed
/// receiver to an index by the member's name. Only a parameter read through
/// a read of a concrete structure type stays built, since the walk routes
/// every other member of such a receiver to a reference. A receiver that is
/// not a read, or a read typed as the wildcard structure (an element of
/// `self.children` and its kin) or as a trait object, is opening a value
/// (#10652); an index computed from data is #10886's.
fn opens_a_structure_value(node: &CompiledExpr) -> bool {
    let CompiledExprKind::IndexAccess { object, index } = &node.kind else {
        return false;
    };
    if !matches!(index.kind, CompiledExprKind::Literal(Value::String(_))) {
        return false;
    }
    let read = matches!(object.kind, CompiledExprKind::ValueRef(_));
    match &object.result_type {
        Type::StructureRef(name) => !read || name == WILDCARD_STRUCTURE,
        Type::TraitObject(_) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::census;
    use crate::failure::Unbuilt;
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

    /// Member reads on a collection's element value: through a computed
    /// index, through a conditional, through a quantifier's binder, through
    /// a binder over `self.children`, which the walk types as the wildcard
    /// structure, and through a binder typed as a trait object.
    const VALUES: &str = "trait Tr { param d : Length = 1mm }\n\
                          structure def Vent { param w : Length = 2mm  pub let r = w / 2 }\n\
                          structure def B { sub vs : List<Vent>  constraint vs.count == 2  \
                          param ts : List<Tr>  \
                          param i : Int = 0  \
                          let wi = vs[i].w  \
                          let pick = (if i > 0 then vs[0] else vs[1]).w  \
                          let q = forall v in vs: v.w > 1mm  \
                          let qc = forall c in self.children: c.r == c.r  \
                          let qw = forall c in self.children: c.w == c.w  \
                          let qt = forall t in ts: t.d > 0mm }\n";

    fn census_of_value_read(member: &str) -> Option<Unbuilt> {
        let definitions = compiled(VALUES);
        census(&member_unit(&definitions, "B", member).tree)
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

    #[test]
    fn a_member_read_on_a_structure_value_that_is_not_a_read_opens_a_value() {
        assert_eq!(census_of_value_read("wi"), Some(Unbuilt::OpeningAValue));
        assert_eq!(census_of_value_read("pick"), Some(Unbuilt::OpeningAValue));
    }

    #[test]
    fn a_concretely_typed_binders_parameter_read_is_built() {
        assert_eq!(census_of_value_read("q"), None);
    }

    #[test]
    fn a_member_read_through_a_binder_the_walk_cannot_type_opens_a_value() {
        assert_eq!(census_of_value_read("qc"), Some(Unbuilt::OpeningAValue));
        assert_eq!(census_of_value_read("qw"), Some(Unbuilt::OpeningAValue));
        assert_eq!(census_of_value_read("qt"), Some(Unbuilt::OpeningAValue));
    }
}
