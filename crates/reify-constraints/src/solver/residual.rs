#[cfg(test)]
mod tests {
    use reify_ir::ValueMap;

    #[test]
    fn compute_violation_satisfied_constraint() {
        use super::compute_total_violation;
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // thickness > 2mm, thickness = 5mm → satisfied, violation = 0
        let thickness_ref =
            CompiledExpr::value_ref(ValueCellId::new("Bracket", "thickness"), Type::length());
        let two_mm = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.002,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let expr = CompiledExpr::binop(BinOp::Gt, thickness_ref, two_mm, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("Bracket", "thickness"),
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
        );

        let constraints = vec![(ConstraintNodeId::new("Bracket", 0), expr)];
        let violation = compute_total_violation(&constraints, &values, &[], None);
        assert!(
            violation.abs() < 1e-15,
            "satisfied constraint should have zero violation, got {}",
            violation
        );
    }

    #[test]
    fn compute_violation_violated_constraint() {
        use super::compute_total_violation;
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // thickness > 2mm, thickness = 1mm → violated
        let thickness_ref =
            CompiledExpr::value_ref(ValueCellId::new("Bracket", "thickness"), Type::length());
        let two_mm = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.002,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let expr = CompiledExpr::binop(BinOp::Gt, thickness_ref, two_mm, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("Bracket", "thickness"),
            Value::Scalar {
                si_value: 0.001,
                dimension: DimensionVector::LENGTH,
            },
        );

        let constraints = vec![(ConstraintNodeId::new("Bracket", 0), expr)];
        let violation = compute_total_violation(&constraints, &values, &[], None);
        assert!(
            violation > 0.0,
            "violated constraint should have positive violation"
        );
    }

    #[test]
    fn compute_violation_multiple_constraints() {
        use super::compute_total_violation;
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // constraint 1: thickness > 2mm (satisfied, thickness=5mm)
        let thickness_ref =
            CompiledExpr::value_ref(ValueCellId::new("Bracket", "thickness"), Type::length());
        let two_mm = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.002,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let expr1 = CompiledExpr::binop(BinOp::Gt, thickness_ref, two_mm, Type::Bool);

        // constraint 2: width > 100mm (violated, width=80mm)
        let width_ref =
            CompiledExpr::value_ref(ValueCellId::new("Bracket", "width"), Type::length());
        let hundred_mm = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.100,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let expr2 = CompiledExpr::binop(BinOp::Gt, width_ref, hundred_mm, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("Bracket", "thickness"),
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
        );
        values.insert(
            ValueCellId::new("Bracket", "width"),
            Value::Scalar {
                si_value: 0.080,
                dimension: DimensionVector::LENGTH,
            },
        );

        let constraints = vec![
            (ConstraintNodeId::new("Bracket", 0), expr1),
            (ConstraintNodeId::new("Bracket", 1), expr2),
        ];
        let violation = compute_total_violation(&constraints, &values, &[], None);
        // Only the violated constraint contributes
        assert!(
            violation > 0.0,
            "should have positive violation from width constraint"
        );
    }

    #[test]
    fn comparison_residual_gt_violated_small() {
        use super::comparison_residual;
        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // l=1.9999999, r=2.0: violated by 1e-7
        let l_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.9999999,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let r_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Gt, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert!(
            (res - 1e-7).abs() < 1e-12,
            "Gt violated by 1e-7 should have residual ~1e-7, got {:.2e}",
            res
        );
    }

    #[test]
    fn comparison_residual_ge_satisfied() {
        use super::comparison_residual;
        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let l_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let r_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Ge, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert_eq!(res, 0.0, "Ge with l==r should be satisfied (residual=0)");
    }

    #[test]
    fn comparison_residual_lt_violated() {
        use super::comparison_residual;
        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // l=0.010, r=0.005: Lt violated by 0.005
        let l_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.010,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let r_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Lt, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert!(
            (res - 0.005).abs() < 1e-15,
            "Lt violated by 0.005 should have residual 0.005, got {}",
            res
        );
    }

    #[test]
    fn comparison_residual_le_satisfied() {
        use super::comparison_residual;
        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let l_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.003,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let r_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 0.005,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Le, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert_eq!(res, 0.0, "Le with l<r should be satisfied");
    }

    #[test]
    fn comparison_residual_eq_difference() {
        use super::comparison_residual;
        use reify_core::{DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let l_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let r_expr = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.000001,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Eq, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert!(
            (res - 1e-6).abs() < 1e-12,
            "Eq with difference 1e-6 should have residual 1e-6, got {:.2e}",
            res
        );
    }

    #[test]
    fn constraint_residual_single_gt() {
        use super::constraint_residual;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // thickness > 2mm, thickness=1.9999999m (violated by 1e-7)
        let thickness_ref = CompiledExpr::value_ref(ValueCellId::new("B", "t"), Type::length());
        let two = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let expr = CompiledExpr::binop(BinOp::Gt, thickness_ref, two, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("B", "t"),
            Value::Scalar {
                si_value: 1.9999999,
                dimension: DimensionVector::LENGTH,
            },
        );

        let res = constraint_residual(&expr, &values, &[], None).magnitude;
        assert!(
            (res - 1e-7).abs() < 1e-12,
            "single Gt constraint_residual should delegate correctly, got {:.2e}",
            res
        );
    }

    #[test]
    fn constraint_residual_and_returns_max() {
        use super::constraint_residual;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // And(x > 2.0 [violated by 1e-7], y > 1.0 [violated by 1e-5])
        let x_ref = CompiledExpr::value_ref(ValueCellId::new("P", "x"), Type::length());
        let two = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let gt_x = CompiledExpr::binop(BinOp::Gt, x_ref, two, Type::Bool);

        let y_ref = CompiledExpr::value_ref(ValueCellId::new("P", "y"), Type::length());
        let one = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let gt_y = CompiledExpr::binop(BinOp::Gt, y_ref, one, Type::Bool);

        let and_expr = CompiledExpr::binop(BinOp::And, gt_x, gt_y, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("P", "x"),
            Value::Scalar {
                si_value: 1.9999999,
                dimension: DimensionVector::LENGTH,
            },
        );
        values.insert(
            ValueCellId::new("P", "y"),
            Value::Scalar {
                si_value: 0.99999,
                dimension: DimensionVector::LENGTH,
            },
        );

        let res = constraint_residual(&and_expr, &values, &[], None).magnitude;
        // max(1e-7, 1e-5) = 1e-5
        assert!(
            (res - 1e-5).abs() < 1e-10,
            "And should return max of sub-residuals, got {:.2e}",
            res
        );
    }

    #[test]
    fn constraint_residual_or_returns_min() {
        use super::constraint_residual;
        use reify_core::{DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // Or(x > 2.0 [violated by 1e-3], y > 1.0 [satisfied])
        let x_ref = CompiledExpr::value_ref(ValueCellId::new("P", "x"), Type::length());
        let two = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let gt_x = CompiledExpr::binop(BinOp::Gt, x_ref, two, Type::Bool);

        let y_ref = CompiledExpr::value_ref(ValueCellId::new("P", "y"), Type::length());
        let one = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let gt_y = CompiledExpr::binop(BinOp::Gt, y_ref, one, Type::Bool);

        let or_expr = CompiledExpr::binop(BinOp::Or, gt_x, gt_y, Type::Bool);

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("P", "x"),
            Value::Scalar {
                si_value: 1.999,
                dimension: DimensionVector::LENGTH,
            },
        );
        values.insert(
            ValueCellId::new("P", "y"),
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
        );

        let res = constraint_residual(&or_expr, &values, &[], None).magnitude;
        assert_eq!(res, 0.0, "Or with one satisfied should return 0.0");
    }

    #[test]
    fn max_constraint_residual_picks_worst() {
        use super::max_constraint_residual;
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        // Three constraints: satisfied, violated by 1e-7, violated by 1e-5
        let x_ref = CompiledExpr::value_ref(ValueCellId::new("P", "x"), Type::length());
        let one = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        // x > 1.0, x=2.0 → satisfied
        let c1 = CompiledExpr::binop(BinOp::Gt, x_ref.clone(), one, Type::Bool);

        let two = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.0000001,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        // x > 2.0000001, x=2.0 → violated by 1e-7
        let c2 = CompiledExpr::binop(BinOp::Gt, x_ref.clone(), two, Type::Bool);

        let three = CompiledExpr::literal(
            Value::Scalar {
                si_value: 2.00001,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        // x > 2.00001, x=2.0 → violated by 1e-5
        let c3 = CompiledExpr::binop(BinOp::Gt, x_ref, three, Type::Bool);

        let constraints = vec![
            (ConstraintNodeId::new("P", 0), c1),
            (ConstraintNodeId::new("P", 1), c2),
            (ConstraintNodeId::new("P", 2), c3),
        ];

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("P", "x"),
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
        );

        let res = max_constraint_residual(&constraints, &values, &[], None).magnitude;
        assert!(
            (res - 1e-5).abs() < 1e-10,
            "should return worst violation ~1e-5, got {:.2e}",
            res
        );
    }

    #[test]
    fn max_constraint_residual_all_satisfied() {
        use super::max_constraint_residual;
        use reify_core::{ConstraintNodeId, DimensionVector, Type, ValueCellId};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let x_ref = CompiledExpr::value_ref(ValueCellId::new("P", "x"), Type::length());
        let one = CompiledExpr::literal(
            Value::Scalar {
                si_value: 1.0,
                dimension: DimensionVector::LENGTH,
            },
            Type::length(),
        );
        let c1 = CompiledExpr::binop(BinOp::Gt, x_ref, one, Type::Bool);

        let constraints = vec![(ConstraintNodeId::new("P", 0), c1)];

        let mut values = ValueMap::new();
        values.insert(
            ValueCellId::new("P", "x"),
            Value::Scalar {
                si_value: 5.0,
                dimension: DimensionVector::LENGTH,
            },
        );

        let res = max_constraint_residual(&constraints, &values, &[], None).magnitude;
        assert_eq!(res, 0.0, "all satisfied should return 0.0");
    }

    #[test]
    fn max_constraint_residual_empty() {
        use super::max_constraint_residual;

        let constraints = vec![];
        let values = ValueMap::new();
        let res = max_constraint_residual(&constraints, &values, &[], None).magnitude;
        assert_eq!(res, 0.0, "empty constraints should return 0.0");
    }

    #[test]
    fn max_constraint_residual_keeps_a_nan_rejected_residual() {
        use super::max_constraint_residual;
        use reify_core::{ConstraintNodeId, DimensionVector, Type};
        use reify_ir::{BinOp, CompiledExpr, Value};

        let length = |si_value| {
            CompiledExpr::literal(
                Value::Scalar {
                    si_value,
                    dimension: DimensionVector::LENGTH,
                },
                Type::length(),
            )
        };
        let nan_equality = (
            ConstraintNodeId::new("Part", 0),
            CompiledExpr::binop(BinOp::Eq, length(f64::NAN), length(0.01), Type::Bool),
        );
        let false_row = (
            ConstraintNodeId::new("Part", 1),
            CompiledExpr::literal(Value::Bool(false), Type::Bool),
        );
        let values = ValueMap::new();
        for (label, constraints) in [
            ("NaN equality alone", vec![nan_equality.clone()]),
            (
                "NaN equality beside a rejected row",
                vec![nan_equality, false_row],
            ),
        ] {
            let res = max_constraint_residual(&constraints, &values, &[], None);
            assert!(
                res.rejected.is_some_and(f64::is_nan),
                "{label}: the rejected residual must stay NaN, got {res:?}"
            );
        }
    }

    #[test]
    fn constraint_residual_bool_literals() {
        use super::constraint_residual;
        use reify_core::Type;
        use reify_ir::{CompiledExpr, Value};

        let values = ValueMap::new();

        let t = CompiledExpr::literal(Value::Bool(true), Type::Bool);
        assert_eq!(constraint_residual(&t, &values, &[], None,).magnitude, 0.0);

        let f = CompiledExpr::literal(Value::Bool(false), Type::Bool);
        assert_eq!(constraint_residual(&f, &values, &[], None,).magnitude, 1.0);

        let u = CompiledExpr::literal(Value::Undef, Type::Bool);
        assert_eq!(constraint_residual(&u, &values, &[], None,).magnitude, 10.0);
    }

    #[test]
    fn comparison_residual_non_numeric_fallback() {
        use super::comparison_residual;
        use reify_core::Type;
        use reify_ir::{BinOp, CompiledExpr, Value};

        // Non-numeric (Undef) inputs should give fixed penalty 1.0
        let l_expr = CompiledExpr::literal(Value::Undef, Type::Bool);
        let r_expr = CompiledExpr::literal(Value::Undef, Type::Bool);
        let values = ValueMap::new();
        let res = comparison_residual(BinOp::Gt, &l_expr, &r_expr, &values, &[], None).magnitude;
        assert_eq!(res, 1.0, "Non-numeric inputs should give residual 1.0");
    }
}
