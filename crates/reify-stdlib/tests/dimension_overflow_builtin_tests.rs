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
