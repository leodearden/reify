//! The crate-root seam of the solver's predicate home (solver-crates-layering
//! D15): every name here is imported from `reify_constraints` itself.

use reify_constraints::{objective_is_money, signed_term_contribution};
use reify_core::{DimensionVector, Type};
use reify_ir::{CompiledExpr, ObjectiveSense, ObjectiveSet, ObjectiveTerm, Value};

fn scalar(v: f64, dimension: DimensionVector) -> CompiledExpr {
    CompiledExpr::literal(
        Value::Scalar {
            si_value: v,
            dimension,
        },
        Type::Scalar { dimension },
    )
}

fn money(v: f64) -> CompiledExpr {
    scalar(v, DimensionVector::MONEY)
}

fn term(sense: ObjectiveSense, weight: f64) -> ObjectiveTerm {
    let mut term = ObjectiveTerm::new(sense, money(0.0));
    term.weight = weight;
    term
}

fn objective_of(exprs: Vec<CompiledExpr>) -> ObjectiveSet {
    let mut objective = ObjectiveSet::single(ObjectiveSense::Minimize, money(0.0));
    objective.terms = exprs
        .into_iter()
        .map(|expr| ObjectiveTerm::new(ObjectiveSense::Minimize, expr))
        .collect();
    objective
}

#[test]
fn an_objective_is_money_iff_it_has_terms_and_every_term_is_money() {
    assert!(!objective_is_money(&objective_of(vec![])), "no terms");
    assert!(objective_is_money(&objective_of(vec![
        money(1.0),
        money(2.0)
    ])));
    assert!(
        !objective_is_money(&objective_of(vec![
            money(1.0),
            scalar(1.0, DimensionVector::LENGTH)
        ])),
        "one Length term"
    );
    let boolean = CompiledExpr::literal(Value::Bool(true), Type::Bool);
    assert!(
        !objective_is_money(&objective_of(vec![boolean])),
        "a non-Scalar term"
    );
}

#[test]
fn a_term_contributes_its_weighted_value_negated_when_maximized() {
    assert_eq!(
        signed_term_contribution(&term(ObjectiveSense::Minimize, 2.0), 3.0),
        6.0
    );
    assert_eq!(
        signed_term_contribution(&term(ObjectiveSense::Maximize, 2.0), 3.0),
        -6.0
    );
    let minimize = ObjectiveTerm::new(ObjectiveSense::Minimize, money(0.0));
    let maximize = ObjectiveTerm::new(ObjectiveSense::Maximize, money(0.0));
    assert_eq!(signed_term_contribution(&minimize, 4.5), 4.5);
    assert_eq!(signed_term_contribution(&maximize, 4.5), -4.5);
}

/// The fold every caller ran before the helper existed.
fn legacy_fold(terms: &[(ObjectiveTerm, f64)]) -> f64 {
    let mut acc = 0.0_f64;
    for (term, v) in terms {
        match term.sense {
            ObjectiveSense::Minimize => acc += term.weight * v,
            ObjectiveSense::Maximize => acc -= term.weight * v,
        }
    }
    acc
}

fn helper_fold(terms: &[(ObjectiveTerm, f64)]) -> f64 {
    let mut acc = 0.0_f64;
    for (term, v) in terms {
        acc += signed_term_contribution(term, *v);
    }
    acc
}

#[test]
fn folding_contributions_is_bit_identical_to_the_legacy_signed_fold() {
    let senses = [ObjectiveSense::Minimize, ObjectiveSense::Maximize];
    let mut cases: Vec<Vec<(ObjectiveTerm, f64)>> = Vec::new();
    for sense in senses {
        for (w, v) in [
            (1.0, 0.0),
            (1.0, -0.0),
            (2.5, -0.0),
            (10.0, 1e308),
            (10.0, -1e308),
            (0.3, 0.7),
        ] {
            cases.push(vec![(term(sense, w), v)]);
        }
    }
    cases.push(vec![
        (term(ObjectiveSense::Minimize, 2.0), 3.0),
        (term(ObjectiveSense::Maximize, 0.5), 7.25),
        (term(ObjectiveSense::Minimize, 1.0), -0.0),
        (term(ObjectiveSense::Maximize, 3.0), 1e-300),
    ]);
    for terms in &cases {
        let (legacy, helper) = (legacy_fold(terms), helper_fold(terms));
        assert_eq!(
            helper.to_bits(),
            legacy.to_bits(),
            "{helper:e} vs legacy {legacy:e} for {:?}",
            terms
                .iter()
                .map(|(t, v)| (t.sense, t.weight, *v))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_nan_value_contributes_nan() {
    for sense in [ObjectiveSense::Minimize, ObjectiveSense::Maximize] {
        assert!(signed_term_contribution(&term(sense, 2.0), f64::NAN).is_nan());
    }
}
