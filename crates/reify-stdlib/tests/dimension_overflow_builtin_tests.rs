//! Pins the value-layer rule "a builtin whose result dimension overflows
//! `Rational` yields `Undef`, never a panic" for every stdlib builtin that
//! combines its arguments' dimensions.
//!
//! Every row drives only the public `reify_stdlib::eval_builtin` seam. Overflow
//! rows and in-range boundary rows live in separate `#[test]` fns, so a panic
//! in an overflow fn never hides the boundary fns that prove nothing is
//! over-rejected.

use reify_core::{DimensionVector, Rational};
use reify_ir::Value;
use reify_stdlib::eval_builtin;

// ── Fixtures ─────────────────────────────────────────────────────────────────

/// `LENGTH` to the rational power `num/den`, which must not overflow.
fn length_pow(num: i16, den: i16) -> DimensionVector {
    DimensionVector::LENGTH
        .checked_pow_rational(Rational::new(num, den))
        .expect("a small power of LENGTH does not overflow")
}

/// `LENGTH^(68/1147)`, the dimension of `1m^1/31 * 1m^1/37`. Combined with
/// `LENGTH^(±1/41)` its Length exponent needs denominator 47027.
fn a() -> DimensionVector {
    length_pow(68, 1147)
}

fn b() -> DimensionVector {
    length_pow(1, 41)
}

fn b_neg() -> DimensionVector {
    length_pow(-1, 41)
}

/// `LENGTH^(1/127)` combined with `LENGTH^(1/126)`: the widest Length
/// exponent two `^1/q` literals can reach, `253/16002`.
fn widest() -> DimensionVector {
    length_pow(253, 16002)
}

/// A Length slot of `i16::MIN`, whose reciprocal `0 - i16::MIN` does not fit.
fn length_min() -> DimensionVector {
    let mut dimension = DimensionVector::DIMENSIONLESS;
    dimension.0[0] = Rational::new(i16::MIN, 1);
    dimension
}

fn scalar(dimension: DimensionVector) -> Value {
    Value::Scalar {
        si_value: 2.0,
        dimension,
    }
}

/// A `Value::Vector` of `n` copies of `scalar(dimension)`.
fn vector(dimension: DimensionVector, n: usize) -> Value {
    Value::Vector(vec![scalar(dimension); n])
}

fn complex(dimension: DimensionVector) -> Value {
    Value::Complex {
        re: 3.0,
        im: 4.0,
        dimension,
    }
}

/// A `rows × cols` matrix of `Value::Tensor` rows: `2.0` on the diagonal and
/// `0.0` elsewhere, every element carrying `dimension`.
fn matrix(rows: usize, cols: usize, dimension: DimensionVector) -> Value {
    let element = |r: usize, c: usize| Value::Scalar {
        si_value: if r == c { 2.0 } else { 0.0 },
        dimension,
    };
    Value::Tensor(
        (0..rows)
            .map(|r| Value::Tensor((0..cols).map(|c| element(r, c)).collect()))
            .collect(),
    )
}

/// Assert `name(args)` evaluates to `expected`; the failure message names the
/// call.
#[track_caller]
fn assert_builtin(name: &str, args: &[Value], expected: Value) {
    assert_eq!(eval_builtin(name, args), expected, "{name}({args:?})");
}

/// Assert `name(args)` evaluates to a `Value::Complex` within `1e-12` of
/// `re + im·i` that carries exactly `dimension`.
#[track_caller]
fn assert_complex_builtin(
    name: &str,
    args: &[Value],
    re: f64,
    im: f64,
    dimension: DimensionVector,
) {
    const TOLERANCE: f64 = 1e-12;
    let actual = eval_builtin(name, args);
    let Value::Complex {
        re: actual_re,
        im: actual_im,
        dimension: actual_dimension,
    } = actual
    else {
        panic!("{name}({args:?}): expected Complex, got {actual:?}");
    };
    assert!(
        (actual_re - re).abs() < TOLERANCE && (actual_im - im).abs() < TOLERANCE,
        "{name}({args:?}): expected {re}+{im}i, got {actual_re}+{actual_im}i"
    );
    assert_eq!(actual_dimension, dimension, "{name}({args:?})");
}

// ── Overflow rows ────────────────────────────────────────────────────────────

#[test]
fn sqrt_whose_dimension_overflows_is_undef() {
    assert_builtin("sqrt", &[scalar(length_pow(253, 32004))], Value::Undef);
}

#[test]
fn dot_and_cross_whose_dimension_overflows_are_undef() {
    let operands = [vector(a(), 3), vector(b(), 3)];
    assert_builtin("dot", &operands, Value::Undef);
    assert_builtin("cross", &operands, Value::Undef);
}

#[test]
fn matrix_builtins_whose_dimension_overflows_are_undef() {
    assert_builtin("outer", &[vector(a(), 2), vector(b(), 2)], Value::Undef);
    // Length^(16129·3) = Length^48387.
    assert_builtin(
        "determinant",
        &[matrix(3, 3, length_pow(16129, 1))],
        Value::Undef,
    );
    assert_builtin("inverse", &[matrix(1, 1, length_min())], Value::Undef);
}

#[test]
fn stress_invariants_whose_dimension_overflows_is_undef() {
    // I3 needs Length^48387; I2 of the second needs Length^40000.
    for exponent in [16129, 20000] {
        assert_builtin(
            "stress_invariants",
            &[matrix(3, 3, length_pow(exponent, 1))],
            Value::Undef,
        );
    }
}

#[test]
fn complex_builtins_whose_dimension_overflows_are_undef() {
    assert_builtin("complex_mul", &[complex(a()), complex(b())], Value::Undef);
    assert_builtin(
        "complex_div",
        &[complex(a()), complex(b_neg())],
        Value::Undef,
    );
    // Length^(16129·3) = Length^48387.
    assert_builtin(
        "complex_pow",
        &[complex(length_pow(16129, 1)), Value::Int(3)],
        Value::Undef,
    );
    // The reciprocal `0 - i16::MIN` does not fit.
    assert_builtin(
        "complex_pow",
        &[complex(length_min()), Value::Int(-1)],
        Value::Undef,
    );
    // An exponent beyond i16 on a dimensioned base.
    assert_builtin(
        "complex_pow",
        &[complex(DimensionVector::LENGTH), Value::Int(40000)],
        Value::Undef,
    );
}

// ── Boundary rows ────────────────────────────────────────────────────────────

#[test]
fn sqrt_dot_cross_at_boundary_stay_defined() {
    assert_builtin(
        "sqrt",
        &[scalar(widest())],
        Value::Scalar {
            si_value: 2f64.sqrt(),
            dimension: length_pow(253, 32004),
        },
    );
    let operands = [vector(length_pow(1, 127), 3), vector(length_pow(1, 126), 3)];
    assert_builtin(
        "dot",
        &operands,
        Value::Scalar {
            si_value: 12.0,
            dimension: widest(),
        },
    );
    let zero = Value::Scalar {
        si_value: 0.0,
        dimension: widest(),
    };
    assert_builtin("cross", &operands, Value::Vector(vec![zero; 3]));
}

#[test]
fn matrix_builtins_at_boundary_stay_defined() {
    assert_builtin(
        "determinant",
        &[matrix(2, 2, length_pow(16129, 1))],
        Value::Scalar {
            si_value: 4.0,
            dimension: length_pow(32258, 1),
        },
    );
    assert_builtin(
        "inverse",
        &[matrix(1, 1, length_pow(-32767, 1))],
        Value::Tensor(vec![Value::Tensor(vec![Value::Scalar {
            si_value: 0.5,
            dimension: length_pow(32767, 1),
        }])]),
    );
    let element = Value::Scalar {
        si_value: 4.0,
        dimension: widest(),
    };
    let row = Value::Tensor(vec![element; 2]);
    assert_builtin(
        "outer",
        &[vector(length_pow(1, 127), 2), vector(length_pow(1, 126), 2)],
        Value::Tensor(vec![row; 2]),
    );
}

/// A 128×128 Length matrix has a determinant of `Length^128`: an order beyond
/// `i8` keeps its full power. Only the dimension is pinned, since the LU value
/// is not exact.
#[test]
fn determinant_of_order_beyond_i8_keeps_its_full_power() {
    let determinant = eval_builtin("determinant", &[matrix(128, 128, DimensionVector::LENGTH)]);
    let Value::Scalar { dimension, .. } = determinant else {
        panic!("expected a Scalar, got {determinant:?}");
    };
    assert_eq!(dimension, length_pow(128, 1));
}

#[test]
fn stress_invariants_at_boundary_stays_defined() {
    let invariants = eval_builtin("stress_invariants", &[matrix(3, 3, length_pow(10000, 1))]);
    let Value::StructureInstance(data) = &invariants else {
        panic!("expected a StressInvariants instance, got {invariants:?}");
    };
    assert_eq!(data.type_name, "StressInvariants");
    assert_eq!(
        data.fields.get("i3"),
        Some(&Value::Scalar {
            si_value: 8.0,
            dimension: length_pow(30000, 1),
        }),
    );
}

#[test]
fn complex_builtins_at_boundary_stay_defined() {
    assert_complex_builtin(
        "complex_mul",
        &[complex(length_pow(1, 127)), complex(length_pow(1, 126))],
        -7.0,
        24.0,
        widest(),
    );
    // (3+4i)^3 = -117+44i. Length^30000 fits, and no unused intermediate
    // dimension (such as Length^40000) is computed on the way.
    assert_complex_builtin(
        "complex_pow",
        &[complex(length_pow(10000, 1)), Value::Int(3)],
        -117.0,
        44.0,
        length_pow(30000, 1),
    );
    // A dimensionless base stays defined for any in-range |n|.
    let one = Value::Complex {
        re: 1.0,
        im: 0.0,
        dimension: DimensionVector::DIMENSIONLESS,
    };
    assert_complex_builtin(
        "complex_pow",
        &[one, Value::Int(40000)],
        1.0,
        0.0,
        DimensionVector::DIMENSIONLESS,
    );
}
