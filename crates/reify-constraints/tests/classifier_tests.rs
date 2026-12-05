//! Tests for ConstraintClassifier — classifying constraint expressions
//! into their appropriate ConstraintDomain.

use reify_compiler::relation_signatures::RELATION_FN_NAMES;
use reify_constraints::ConstraintClassifier;
use reify_core::Type;
use reify_ir::{CompiledExpr, ConstraintDomain, Value};
use reify_test_support::*;

/// The first constraint of `template`, as the compiler emits it from `source`.
#[track_caller]
fn compiled_constraint(source: &str, template: &str) -> CompiledExpr {
    let mut problem = compiled_resolution_problem(source, template);
    problem.constraints.remove(0).1
}

/// Scalar comparisons (thickness > 2mm) should classify as Dimensional.
#[test]
fn classify_scalar_comparison_as_dimensional() {
    // thickness > 2mm
    let thickness = value_ref("Bracket", "thickness");
    let two_mm = literal(mm(2.0));
    let expr = gt(thickness, two_mm);

    let domain = ConstraintClassifier::classify(&expr);
    assert_eq!(domain, ConstraintDomain::Dimensional);
}

/// Bool literal equality (x == true) should classify as Logical.
#[test]
fn classify_bool_eq_as_logical() {
    let x = value_ref_typed("Part", "flag", Type::Bool);
    let t = literal(Value::Bool(true));
    let expr = eq(x, t);

    let domain = ConstraintClassifier::classify(&expr);
    assert_eq!(domain, ConstraintDomain::Logical);
}

/// Mixed expression (x > 2mm && y == true) should classify as CrossDomain.
#[test]
fn classify_mixed_as_cross_domain() {
    // x > 2mm (Dimensional)
    let x = value_ref("Part", "x");
    let dim_part = gt(x, literal(mm(2.0)));

    // y == true (Logical)
    let y = value_ref_typed("Part", "flag", Type::Bool);
    let logic_part = eq(y, literal(Value::Bool(true)));

    // Combined: dim AND logic → CrossDomain
    let expr = and(dim_part, logic_part);

    let domain = ConstraintClassifier::classify(&expr);
    assert_eq!(domain, ConstraintDomain::CrossDomain);
}

/// Pure arithmetic on dimensionless Reals should classify as Dimensional.
#[test]
fn classify_dimensionless_real_as_dimensional() {
    let x = value_ref_typed("Part", "ratio", Type::dimensionless_scalar());
    let threshold = literal(Value::Real(0.5));
    let expr = gt(x, threshold);

    let domain = ConstraintClassifier::classify(&expr);
    assert_eq!(domain, ConstraintDomain::Dimensional);
}

/// The compiler's arity-2 `distance` query over `point3`s, inline in a
/// `constraint`, classifies as Geometric.
#[test]
fn classify_compiled_inline_distance_as_geometric() {
    let expr = compiled_constraint(
        r#"structure def P {
    let x : Length = auto
    let y : Length = auto
    constraint distance(point3(x, y, 0mm), point3(0mm, 0mm, 0mm)) == 10mm
}"#,
        "P",
    );

    assert_eq!(
        ConstraintClassifier::classify(&expr),
        ConstraintDomain::Geometric,
        "the compiler's `distance` over points must route Geometric: {expr:?}"
    );
}

/// A conditional whose only geometric call sits in its then-branch, with a
/// numeric condition and a numeric else-branch, is Geometric. It would be
/// Dimensional if the walk missed the call inside the branch.
#[test]
fn classify_conditional_with_geometric_branch_as_geometric() {
    let expr = compiled_constraint(
        r#"structure def P {
    param ratio : Real = 0.7
    let x : Length = auto
    constraint if ratio > 0.5 then distance(point3(x, 0mm, 0mm), point3(0mm, 0mm, 0mm)) == 10mm else x > 1mm
}"#,
        "P",
    );

    assert_eq!(
        ConstraintClassifier::classify(&expr),
        ConstraintDomain::Geometric,
        "the geometric call in the then-branch must route the conditional Geometric: {expr:?}"
    );
}

/// The compiler's `angle` query takes Directions, so it stays Dimensional.
#[test]
fn compiled_angle_query_does_not_classify_geometric() {
    let expr = compiled_constraint(
        r#"structure def A {
    constraint angle(dir(1, 0, 0), dir(0, 1, 0)) >= 10deg
}"#,
        "A",
    );

    assert_eq!(
        ConstraintClassifier::classify(&expr),
        ConstraintDomain::Dimensional,
        "SolveSpace's angle pattern needs segment operands, while the compiler's `angle` \
         takes Directions, so routing it Geometric would hand SolveSpace a shape it cannot \
         lower: {expr:?}"
    );
}

/// Every relation name in the compiler's own vocabulary, called with the
/// compiler's `std::<name>` qualification, classifies as Geometric. The shared
/// verbs `angle`/`distance` are not in that table; the compiled tests above
/// cover them.
#[test]
fn relation_vocabulary_classifies_geometric() {
    let not_geometric: Vec<(&str, ConstraintDomain)> = RELATION_FN_NAMES
        .iter()
        .map(|&name| {
            let call = std_call(name, vec![], Type::Relation);
            (name, ConstraintClassifier::classify(&call))
        })
        .filter(|(_, domain)| *domain != ConstraintDomain::Geometric)
        .collect();

    assert!(
        not_geometric.is_empty(),
        "relation names from the compiler's RELATION_FN_NAMES that do not classify \
         Geometric: {not_geometric:?}"
    );
}

// --- Regression tests for type_system_inconsistency (String misclassification) ---

/// String-typed ValueRefs must NOT set the numeric domain flag.
///
/// Type::is_numeric() explicitly excludes String (only Int|Real|Scalar are numeric),
/// but the classifier's ValueRef arm incorrectly includes Type::String in the numeric
/// match arm. A constraint with only String-typed ValueRefs should NOT set has_numeric.
///
/// With no domain flags set, into_domain() returns Dimensional by default, so a
/// String-only expression still returns Dimensional. The observable bug manifests when
/// String is mixed with Bool (see classify_string_does_not_contribute_numeric_flag).
/// This test verifies String-only expressions produce Dimensional (the no-flags default)
/// rather than CrossDomain or any other domain.
#[test]
fn classify_string_valueref_is_not_numeric() {
    // Two String-typed ValueRefs compared via eq — no numeric or logical content.
    let name_a = value_ref_typed("Part", "name", Type::String);
    let name_b = value_ref_typed("Part", "label", Type::String);
    let expr = eq(name_a, name_b);

    let domain = ConstraintClassifier::classify(&expr);
    // Both before and after the fix, String-only returns Dimensional (the default).
    // The bug is that String incorrectly sets has_numeric; after fix, no flags are set
    // but both paths yield Dimensional. The observable difference is tested below.
    assert_eq!(domain, ConstraintDomain::Dimensional);
}

/// String-typed ValueRefs must NOT contribute the numeric flag.
///
/// When a String-typed ValueRef is combined with a Bool-typed ValueRef, the result
/// should be Logical (only Bool contributes a domain flag). The current buggy code
/// sets has_numeric=true for String, producing CrossDomain instead.
#[test]
fn classify_string_does_not_contribute_numeric_flag() {
    // String-typed ValueRef — should NOT set has_numeric
    let name = value_ref_typed("Part", "name", Type::String);
    // Bool-typed ValueRef — sets has_logical
    let flag = value_ref_typed("Part", "active", Type::Bool);
    // Combine via and() — only Bool should contribute a domain flag
    let expr = and(name, flag);

    let domain = ConstraintClassifier::classify(&expr);
    // Expected: Logical (only has_logical set)
    // Buggy:   CrossDomain (has_numeric from String + has_logical from Bool)
    assert_eq!(
        domain,
        ConstraintDomain::Logical,
        "String ValueRef should not contribute numeric flag; only Bool's logical flag should be set"
    );
}
