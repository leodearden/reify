//! Compile-time `E_DIMENSION_EXPONENT_OVERFLOW` guard for value-level `*`/`/`
//! (task 9236) and the math builtins whose result dimension is computed (task
//! 9796): a product, quotient or builtin call whose result dimension has an
//! exponent that does not fit `Rational` (i16/i16) is one located, coded
//! error, never a compiler panic.

use reify_core::{Diagnostic, DiagnosticCode};
use reify_test_support::{compile_source_with_stdlib, errors_only};

/// Compile `structure def P { <body> }`; return the source and its errors.
fn compile_errors(body: &str) -> (String, Vec<Diagnostic>) {
    let source = format!("structure def P {{ {body} }}");
    let module = compile_source_with_stdlib(&source);
    let errors = errors_only(&module).into_iter().cloned().collect();
    (source, errors)
}

/// Assert `body` compiles to exactly one error, coded
/// `DimensionExponentOverflow`, whose first label covers `labelled`.
#[track_caller]
fn assert_one_overflow_labelled(body: &str, labelled: &str) {
    let (source, errors) = compile_errors(body);
    assert_eq!(errors.len(), 1, "`{body}`: want one error, got {errors:?}");
    let error = &errors[0];
    assert_eq!(
        error.code,
        Some(DiagnosticCode::DimensionExponentOverflow),
        "`{body}`: {error:?}"
    );
    let span = error
        .labels
        .first()
        .unwrap_or_else(|| panic!("`{body}`: unlabelled {error:?}"))
        .span;
    assert_eq!(
        &source[span.start as usize..span.end as usize],
        labelled,
        "`{body}`: the label must cover the overflowing operator or call node"
    );
}

#[test]
fn product_whose_dimension_overflows_is_one_located_error() {
    assert_one_overflow_labelled(
        "let a = 1m^1/31 * 1m^1/37 * 1m^1/41",
        "1m^1/31 * 1m^1/37 * 1m^1/41",
    );
}

#[test]
fn quotient_whose_dimension_overflows_is_one_located_error() {
    assert_one_overflow_labelled(
        "let a = 1m^1/31 * 1m^1/37 / 1m^-1/41",
        "1m^1/31 * 1m^1/37 / 1m^-1/41",
    );
}

#[test]
fn overflow_through_bindings_is_labelled_at_the_combining_operator() {
    assert_one_overflow_labelled(
        "let x = 1m^1/31 * 1m^1/37  let y = 1m^1/41  let z = x * y",
        "x * y",
    );
}

#[test]
fn an_overflowed_binding_does_not_cascade() {
    let (_, errors) = compile_errors("let a = 1m^1/31 * 1m^1/37 * 1m^1/41  let w = a * 2");
    assert_eq!(errors.len(), 1, "want one error, got {errors:?}");
    assert_eq!(
        errors[0].code,
        Some(DiagnosticCode::DimensionExponentOverflow)
    );
}

#[test]
fn products_whose_dimension_fits_compile_cleanly() {
    for body in ["let a = 1m^1/31 * 1m^1/37", "let a = 1m^1/127 * 1m^1/126"] {
        let (_, errors) = compile_errors(body);
        assert!(errors.is_empty(), "`{body}`: {errors:?}");
    }
}

#[test]
fn builtin_sqrt_whose_dimension_overflows_is_one_located_error() {
    // Length^(253/16002) has a root of Length^(253/32004), whose root does not
    // fit.
    assert_one_overflow_labelled(
        "let a = sqrt(sqrt(1m^1/127 * 1m^1/126))",
        "sqrt(sqrt(1m^1/127 * 1m^1/126))",
    );
}

#[test]
fn builtin_dot_cross_outer_whose_dimension_overflows_are_located_errors() {
    for name in ["dot", "cross", "outer"] {
        let call = format!("{name}(vec3(x,x,x), vec3(y,y,y))");
        assert_one_overflow_labelled(
            &format!("let x = 1m^1/31 * 1m^1/37  let y = 1m^1/41  let r = {call}"),
            &call,
        );
    }
}

#[test]
fn builtin_determinant_whose_dimension_overflows_is_one_located_error() {
    // A 3×3 of Length^16129 has a determinant of Length^48387.
    assert_one_overflow_labelled(
        "let a = (1m^127)^127  let d = determinant(matrix([[a,a,a],[a,a,a],[a,a,a]]))",
        "determinant(matrix([[a,a,a],[a,a,a],[a,a,a]]))",
    );
}

#[test]
fn builtin_inverse_whose_dimension_overflows_is_one_located_error() {
    // z is Length^-32768 (i16::MIN), whose reciprocal does not fit.
    assert_one_overflow_labelled(
        "let a = (1m^-127)^127  \
         let z = a * a * 1m^-127 * 1m^-127 * 1m^-127 * 1m^-127 * 1m^-2  \
         let i = inverse(matrix([[z]]))",
        "inverse(matrix([[z]]))",
    );
}

#[test]
fn builtin_overflow_names_the_builtin_and_its_argument_types() {
    for (body, message) in [
        (
            "let s = sqrt(1m^1/127 * 1m^1/126)  let r = sqrt(s)",
            "the result dimension of `sqrt(Scalar[m^253/32004])` has an exponent out of range",
        ),
        (
            "let x = 1m^1/31 * 1m^1/37  let y = 1m^1/41  let r = dot(vec3(x,x,x), vec3(y,y,y))",
            "the result dimension of `dot(Vector3<Scalar[m^68/1147]>, Vector3<Scalar[m^1/41]>)` \
             has an exponent out of range",
        ),
    ] {
        let (_, errors) = compile_errors(body);
        assert_eq!(errors.len(), 1, "`{body}`: want one error, got {errors:?}");
        assert_eq!(errors[0].message, message, "`{body}`");
    }
}

#[test]
fn an_overflowed_builtin_does_not_cascade() {
    let (_, errors) = compile_errors("let s = sqrt(sqrt(1m^1/127 * 1m^1/126))  let w = s * 2");
    assert_eq!(errors.len(), 1, "want one error, got {errors:?}");
    assert_eq!(
        errors[0].code,
        Some(DiagnosticCode::DimensionExponentOverflow)
    );
}

#[test]
fn builtins_whose_dimension_fits_compile_cleanly() {
    for body in [
        "let a = sqrt(1m^1/127 * 1m^1/126)",
        "let p = 1m^1/127  let q = 1m^1/126  let d = dot(vec3(p,p,p), vec3(q,q,q))",
        "let a = (1m^127)^127  let d = determinant(matrix([[a,a],[a,a]]))",
    ] {
        let (_, errors) = compile_errors(body);
        assert!(errors.is_empty(), "`{body}`: {errors:?}");
    }
}
