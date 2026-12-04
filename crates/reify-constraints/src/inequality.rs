//! A constraint's inequality leaves, each read oriented `greater ≥ lesser`
//! (solver-crates-layering D15). The slack and floor collectors, HC4 and the
//! solver's predicates all take their `Ge`/`Gt`/`Le`/`Lt` orientation from here.

use reify_core::Type;
use reify_ir::{BinOp, CompiledExpr, CompiledExprKind};

/// One order comparison, read as `greater ≥ lesser` (`>` when `strict`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct InequalityLeaf<'a> {
    pub(crate) greater: &'a CompiledExpr,
    pub(crate) lesser: &'a CompiledExpr,
    pub(crate) strict: bool,
}

impl<'a> InequalityLeaf<'a> {
    /// `Some` for a `>=`, `>`, `<=` or `<` node; `None` for anything else,
    /// `And` included: split conjunctions with [`for_each_leaf_conjunct`].
    pub(crate) fn of(leaf: &'a CompiledExpr) -> Option<Self> {
        let CompiledExprKind::BinOp { op, left, right } = &leaf.kind else {
            return None;
        };
        let (greater, lesser) = match op {
            BinOp::Ge | BinOp::Gt => (left, right),
            BinOp::Le | BinOp::Lt => (right, left),
            _ => return None,
        };
        Some(Self {
            greater,
            lesser,
            strict: matches!(op, BinOp::Gt | BinOp::Lt),
        })
    }

    /// `greater − lesser`: positive when the leaf holds with margin.
    pub(crate) fn slack(&self) -> CompiledExpr {
        CompiledExpr::binop(
            BinOp::Sub,
            self.greater.clone(),
            self.lesser.clone(),
            self.slack_type().clone(),
        )
    }

    /// The slack's type, which is the greater operand's.
    pub(crate) fn slack_type(&self) -> &'a Type {
        &self.greater.result_type
    }
}

/// Visit every LEAF CONJUNCT of `expr` — i.e. split on `BinOp::And` all the way
/// down and hand `f` each non-`And` node, in left-to-right order. A non-`And`
/// expression is its own single leaf.
///
/// The one leaf walk shared by the slack and floor collectors (through
/// [`for_each_inequality_leaf`]), the bound derivation, the pre-solve
/// refutation and the solver's acceptance (`leaf_verdicts`, one verdict per
/// leaf), so none of them can disagree about what a leaf is. If a future
/// change teaches them another STRUCTURAL connective — splitting `Or`, the
/// blind spot the abstention docs repeatedly name — it belongs here, once, and
/// they all inherit it. Only the solver's cost, `constraint_violation`,
/// composes `And` and `Or` by its own recursion and does not use this walk.
pub(crate) fn for_each_leaf_conjunct(expr: &CompiledExpr, f: &mut impl FnMut(&CompiledExpr)) {
    if let CompiledExprKind::BinOp {
        op: BinOp::And,
        left,
        right,
    } = &expr.kind
    {
        for_each_leaf_conjunct(left, &mut *f);
        for_each_leaf_conjunct(right, f);
    } else {
        f(expr);
    }
}

/// Visit every inequality leaf of `expr`'s `And` conjunction, left to right.
/// `==`, `!=`, `Or` and non-comparison conjuncts yield nothing.
pub(crate) fn for_each_inequality_leaf(expr: &CompiledExpr, mut f: impl FnMut(InequalityLeaf<'_>)) {
    for_each_leaf_conjunct(expr, &mut |leaf| {
        if let Some(leaf) = InequalityLeaf::of(leaf) {
            f(leaf);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use reify_core::{DimensionVector, Type, ValueCellId};
    use reify_ir::{BinOp, CompiledExpr, CompiledExprKind, Value};

    fn real_ref(name: &str) -> CompiledExpr {
        CompiledExpr::value_ref(ValueCellId::new("Ineq", name), Type::dimensionless_scalar())
    }

    fn real_lit(v: f64) -> CompiledExpr {
        CompiledExpr::literal(
            Value::Scalar {
                si_value: v,
                dimension: DimensionVector::DIMENSIONLESS,
            },
            Type::dimensionless_scalar(),
        )
    }

    fn length_lit(v: f64) -> CompiledExpr {
        CompiledExpr::literal(
            Value::Scalar {
                si_value: v,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        )
    }

    fn cmp(op: BinOp, left: CompiledExpr, right: CompiledExpr) -> CompiledExpr {
        CompiledExpr::binop(op, left, right, Type::Bool)
    }

    fn and(left: CompiledExpr, right: CompiledExpr) -> CompiledExpr {
        CompiledExpr::binop(BinOp::And, left, right, Type::Bool)
    }

    fn operands(expr: &CompiledExpr) -> (&CompiledExpr, &CompiledExpr) {
        match &expr.kind {
            CompiledExprKind::BinOp { left, right, .. } => (left, right),
            _ => panic!("a comparison is a BinOp"),
        }
    }

    #[test]
    fn order_leaves_orient_greater_over_lesser_and_flag_strictness() {
        for (op, left_is_greater, strict) in [
            (BinOp::Ge, true, false),
            (BinOp::Gt, true, true),
            (BinOp::Le, false, false),
            (BinOp::Lt, false, true),
        ] {
            let expr = cmp(op, real_ref("a"), real_ref("b"));
            let (left, right) = operands(&expr);
            let leaf = InequalityLeaf::of(&expr).expect("an order comparison is a leaf");
            let (greater, lesser) = if left_is_greater {
                (left, right)
            } else {
                (right, left)
            };
            assert!(std::ptr::eq(leaf.greater, greater), "{op:?}: greater side");
            assert!(std::ptr::eq(leaf.lesser, lesser), "{op:?}: lesser side");
            assert_eq!(leaf.strict, strict, "{op:?}: strictness");
        }
    }

    #[test]
    fn non_order_expressions_are_not_inequality_leaves() {
        let a = || real_ref("a");
        let b = || real_ref("b");
        let ge = || cmp(BinOp::Ge, a(), b());
        let cases = [
            ("==", cmp(BinOp::Eq, a(), b())),
            ("!=", cmp(BinOp::Ne, a(), b())),
            ("and", and(ge(), ge())),
            ("or", CompiledExpr::binop(BinOp::Or, ge(), ge(), Type::Bool)),
            (
                "add",
                CompiledExpr::binop(BinOp::Add, a(), b(), Type::dimensionless_scalar()),
            ),
            ("literal", real_lit(1.0)),
            ("ref", a()),
        ];
        for (name, expr) in &cases {
            assert!(InequalityLeaf::of(expr).is_none(), "{name} is not a leaf");
        }
    }

    #[test]
    fn slack_is_greater_minus_lesser_typed_by_the_greater_operand() {
        let ge = cmp(BinOp::Ge, real_ref("x"), length_lit(1.0));
        let le = cmp(BinOp::Le, real_ref("x"), length_lit(1.0));
        for (expr, expected_type) in [(&ge, Type::dimensionless_scalar()), (&le, Type::length())] {
            let leaf = InequalityLeaf::of(expr).expect("an order comparison is a leaf");
            let expected = CompiledExpr::binop(
                BinOp::Sub,
                leaf.greater.clone(),
                leaf.lesser.clone(),
                leaf.greater.result_type.clone(),
            );
            let slack = leaf.slack();
            assert_eq!(slack.content_hash, expected.content_hash);
            assert_eq!(slack.result_type, expected_type);
            assert_eq!(*leaf.slack_type(), expected_type);
            match &slack.kind {
                CompiledExprKind::BinOp { op, left, right } => {
                    assert_eq!(*op, BinOp::Sub);
                    assert_eq!(left.content_hash, leaf.greater.content_hash);
                    assert_eq!(right.content_hash, leaf.lesser.content_hash);
                }
                _ => panic!("the slack is a subtraction"),
            }
        }
    }

    #[test]
    fn for_each_inequality_leaf_splits_and_only_and_skips_equalities_and_disjunctions() {
        let x_ge_1 = cmp(BinOp::Ge, real_ref("x"), real_lit(1.0));
        let x_eq_2 = cmp(BinOp::Eq, real_ref("x"), real_lit(2.0));
        let y_or = CompiledExpr::binop(
            BinOp::Or,
            cmp(BinOp::Lt, real_ref("y"), real_lit(3.0)),
            cmp(BinOp::Gt, real_ref("y"), real_lit(4.0)),
            Type::Bool,
        );
        let z_le_5 = cmp(BinOp::Le, real_ref("z"), real_lit(5.0));
        let expr = and(and(and(x_ge_1, x_eq_2), y_or), z_le_5);

        let mut seen = Vec::new();
        for_each_inequality_leaf(&expr, |leaf| {
            seen.push((
                leaf.greater.content_hash,
                leaf.lesser.content_hash,
                leaf.strict,
            ));
        });
        let expected = vec![
            (
                real_ref("x").content_hash,
                real_lit(1.0).content_hash,
                false,
            ),
            (
                real_lit(5.0).content_hash,
                real_ref("z").content_hash,
                false,
            ),
        ];
        assert_eq!(
            seen, expected,
            "x >= 1 then z <= 5; `==` and `or` yield nothing"
        );
    }

    /// The shared `And` walk: nested `And` flattens left to right, anything
    /// else is its own single leaf, and no `And` node reaches the callback.
    #[test]
    fn for_each_leaf_conjunct_flattens_nested_ands_and_yields_non_and_verbatim() {
        let leaf = cmp(BinOp::Ge, real_ref("q"), real_lit(1.0));
        let mut seen = 0usize;
        for_each_leaf_conjunct(&leaf, &mut |_| seen += 1);
        assert_eq!(seen, 1, "a non-`And` expression is its own single leaf");

        let a = cmp(BinOp::Ge, real_ref("q"), real_lit(1.0));
        let b = cmp(BinOp::Le, real_ref("q"), real_lit(4.0));
        let c = cmp(BinOp::Eq, real_ref("q"), real_lit(2.0));
        let nested = and(and(a, b), c);

        let mut ops = Vec::new();
        for_each_leaf_conjunct(&nested, &mut |leaf| match &leaf.kind {
            CompiledExprKind::BinOp { op, .. } => ops.push(*op),
            _ => panic!("every leaf here is a BinOp comparison"),
        });
        assert_eq!(
            ops,
            vec![BinOp::Ge, BinOp::Le, BinOp::Eq],
            "nested `And`s flatten left to right and no `And` node reaches the callback"
        );
    }
}
