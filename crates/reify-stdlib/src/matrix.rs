use nalgebra::{Complex, DMatrix};
use reify_core::{DimensionVector, Rational};
use reify_ir::Value;

use crate::helpers::{binary, sanitize_value, tensor_components_f64, unary};

/// Compute the determinant of a 3×3 row-major matrix using the Sarrus /
/// cofactor expansion along the first row:
/// det = a(ei−fh) − b(di−fg) + c(dh−eg).
///
/// Shared by the `determinant` builtin's `AffineMap` arm (matrix.rs) and
/// `affine_mat3_inv` in geometry.rs — single source of truth for the formula.
pub(crate) fn mat3_det(m: [[f64; 3]; 3]) -> f64 {
    let [[a, b, c], [d, e, f], [g, h, i]] = m;
    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
}

pub(crate) fn eval_matrix(name: &str, args: &[Value]) -> Option<Value> {
    Some(match name {
        // --- Advanced linear algebra: determinant, inverse, transpose, outer, trace, eigenvalues ---
        "determinant" => unary(args, |v| {
            // AffineMap: linear part is dimensionless (G6 contract) → Value::Real.
            if let Value::AffineMap { linear, .. } = v {
                return sanitize_value(Value::Real(mat3_det(*linear)));
            }
            let (n, ncols, data, dim) = match matrix_components_f64(v) {
                Some(c) => c,
                None => return Value::Undef,
            };
            if n != ncols {
                return Value::Undef; // must be square
            }
            let det = match n {
                1 => data[0],
                2 => data[0] * data[3] - data[1] * data[2],
                3 => {
                    // Sarrus / cofactor expansion along first row
                    let (a, b, c) = (data[0], data[1], data[2]);
                    let (d, e, f) = (data[3], data[4], data[5]);
                    let (g, h, i) = (data[6], data[7], data[8]);
                    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
                }
                // N≥4: LU-based determinant. Two subtle differences from the
                // closed forms above:
                //   1. Singular inputs yield ~0 (e.g. 1e-14) rather than exact 0.0,
                //      because LU pivoting accumulates floating-point error.
                //   2. The inverse arm uses try_inverse()'s exact-pivot test, which
                //      has a different (unrelated) threshold. For ill-conditioned
                //      matrices near singularity the two ops can disagree: det may
                //      be nonzero while try_inverse returns None (→ Undef), or vice
                //      versa. This is consistent with the existing 2×2/3×3 contract
                //      (singular→det≈0 value; singular→Undef for inverse).
                _ => DMatrix::from_row_slice(n, n, &data).determinant(),
            };
            let Some(result_dim) = i16::try_from(n)
                .ok()
                .and_then(|n| dim.checked_pow_rational(Rational::new(n, 1)))
            else {
                return Value::Undef;
            };
            if result_dim == DimensionVector::DIMENSIONLESS {
                sanitize_value(Value::Real(det))
            } else {
                sanitize_value(Value::Scalar {
                    si_value: det,
                    dimension: result_dim,
                })
            }
        }),

        "inverse" => unary(args, |v| {
            let (n, ncols, data, dim) = match matrix_components_f64(v) {
                Some(c) => c,
                None => return Value::Undef,
            };
            if n != ncols {
                return Value::Undef;
            }
            let Some(inv_dim) = DimensionVector::DIMENSIONLESS.checked_div(&dim) else {
                return Value::Undef;
            };
            match n {
                1 => {
                    if data[0] == 0.0 {
                        return Value::Undef;
                    }
                    build_matrix_value(1, 1, &[1.0 / data[0]], inv_dim)
                }
                2 => {
                    let det = data[0] * data[3] - data[1] * data[2];
                    if det == 0.0 {
                        return Value::Undef;
                    }
                    let inv_det = 1.0 / det;
                    let inv_data = [
                        data[3] * inv_det,
                        -data[1] * inv_det,
                        -data[2] * inv_det,
                        data[0] * inv_det,
                    ];
                    build_matrix_value(2, 2, &inv_data, inv_dim)
                }
                3 => {
                    let (a, b, c) = (data[0], data[1], data[2]);
                    let (d, e, f) = (data[3], data[4], data[5]);
                    let (g, h, i) = (data[6], data[7], data[8]);
                    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
                    if det == 0.0 {
                        return Value::Undef;
                    }
                    let inv_det = 1.0 / det;
                    // Cofactor matrix transposed (adjugate), divided by det
                    let inv_data = [
                        (e * i - f * h) * inv_det,
                        (c * h - b * i) * inv_det,
                        (b * f - c * e) * inv_det,
                        (f * g - d * i) * inv_det,
                        (a * i - c * g) * inv_det,
                        (c * d - a * f) * inv_det,
                        (d * h - e * g) * inv_det,
                        (b * g - a * h) * inv_det,
                        (a * e - b * d) * inv_det,
                    ];
                    build_matrix_value(3, 3, &inv_data, inv_dim)
                }
                _ => {
                    // Near-singular but non-exactly-singular matrices pass
                    // try_inverse()'s pivot threshold and return a large-valued
                    // inverse rather than Undef — consistent with the 2×2/3×3
                    // arms, which also only return Undef when det == 0.0 exactly.
                    let m = DMatrix::from_row_slice(n, n, &data);
                    match m.try_inverse() {
                        Some(inv) => {
                            let mut inv_data = Vec::with_capacity(n * n);
                            for i in 0..n {
                                for j in 0..n {
                                    inv_data.push(inv[(i, j)]);
                                }
                            }
                            build_matrix_value(n, n, &inv_data, inv_dim)
                        }
                        None => Value::Undef,
                    }
                }
            }
        }),

        "transpose" => unary(args, |v| {
            let (nrows, ncols, data, dim) = match matrix_components_f64(v) {
                Some(c) => c,
                None => return Value::Undef,
            };
            let mut transposed = vec![0.0; nrows * ncols];
            for r in 0..nrows {
                for c in 0..ncols {
                    transposed[c * nrows + r] = data[r * ncols + c];
                }
            }
            build_matrix_value(ncols, nrows, &transposed, dim)
        }),

        "outer" => binary(args, |a, b| {
            let (a_vals, a_dim) = match tensor_components_f64(a) {
                Some(v) => v,
                None => return Value::Undef,
            };
            let (b_vals, b_dim) = match tensor_components_f64(b) {
                Some(v) => v,
                None => return Value::Undef,
            };
            let nrows = a_vals.len();
            let ncols = b_vals.len();
            let Some(result_dim) = a_dim.checked_mul(&b_dim) else {
                return Value::Undef;
            };
            let mut data = Vec::with_capacity(nrows * ncols);
            for ai in &a_vals {
                for bj in &b_vals {
                    data.push(ai * bj);
                }
            }
            build_matrix_value(nrows, ncols, &data, result_dim)
        }),

        "trace" => unary(args, |v| {
            let (n, ncols, data, dim) = match matrix_components_f64(v) {
                Some(c) => c,
                None => return Value::Undef,
            };
            if n != ncols {
                return Value::Undef; // must be square
            }
            let tr: f64 = (0..n).map(|i| data[i * n + i]).sum();
            if dim == DimensionVector::DIMENSIONLESS {
                sanitize_value(Value::Real(tr))
            } else {
                sanitize_value(Value::Scalar {
                    si_value: tr,
                    dimension: dim,
                })
            }
        }),

        "eigenvalues" => unary(args, |v| {
            let (n, ncols, data, dim) = match matrix_components_f64(v) {
                Some(c) => c,
                None => return Value::Undef,
            };
            if n != ncols {
                return Value::Undef;
            }
            // INV-FEA-3 / task #6376 — FAIL CLOSED on non-finite INPUT.
            // The sibling "complex_eigenvalues" arm below carries the SAME
            // one-line input guard. It also keeps an OUTPUT guard, but that is
            // a different check answering a different question (it protects
            // the List<Complex<Q>> contract) — do not read it as covering the
            // input hazard.
            //
            // On the INPUT rather than the eigenvalue output, deliberately:
            //   - it covers the symmetric AND general branches in one place;
            //   - nalgebra is never handed a non-finite matrix. That is not
            //     merely tidy: under nalgebra 0.34.2,
            //     `DMatrix::complex_eigenvalues()` on a NaN-bearing matrix
            //     DOES NOT TERMINATE (`Schur::do_decompose` runs with
            //     `max_niter = 0` and its convergence comparisons are never
            //     true on NaN), so the general branch's call at the bottom of
            //     this arm would hang the evaluator rather than return;
            //   - it closes the ordering hazard where `sanitize_value` runs
            //     per element AFTER the sort, turning a NaN spectrum into
            //     List([Undef, ...]) instead of a single Undef.
            // It cannot live upstream: `rank2_components` validates shape and
            // dimension only, and `Value::as_f64` passes NaN/±Inf straight
            // through. Scoped to THIS arm — pushing it into
            // `matrix_components_f64`/`rank2_components` would silently change
            // determinant/inverse/transpose/outer/trace too.
            if data.iter().any(|x| !x.is_finite()) {
                return Value::Undef;
            }
            let make_val = |x: f64| -> Value {
                if dim == DimensionVector::DIMENSIONLESS {
                    sanitize_value(Value::Real(x))
                } else {
                    sanitize_value(Value::Scalar {
                        si_value: x,
                        dimension: dim,
                    })
                }
            };
            let m = DMatrix::from_row_slice(n, n, &data);
            // Exact symmetry check: data[i*n+j] == data[j*n+i] for all i<j.
            let is_symmetric = (0..n).all(|i| (i + 1..n).all(|j| data[i * n + j] == data[j * n + i]));
            if is_symmetric {
                // Symmetric tridiagonalization + QR: guaranteed-real, exact to ~1e-14.
                let mut eigs: Vec<f64> = m.symmetric_eigenvalues().iter().copied().collect();
                eigs.sort_by(|a, b| a.total_cmp(b));
                Value::List(eigs.into_iter().map(make_val).collect())
            } else {
                // General path: real-input Schur → complex eigenvalues.
                let complex_eigs: Vec<Complex<f64>> =
                    m.complex_eigenvalues().iter().copied().collect();
                // Per-eigenvalue threshold: |im| ≤ 1e-9·(|λ| + 1). The +1 absolute
                // floor prevents collapse toward zero for near-zero eigenvalues
                // (re~1e-16, im~2e-16) that would otherwise be misclassified as
                // complex. Using each eigenvalue's own modulus (not a global max_mag)
                // prevents a dominant real eigenvalue from inflating the threshold
                // enough to swallow a genuinely complex pair of much smaller magnitude.
                if complex_eigs.iter().all(|c| c.im.abs() <= 1e-9 * (c.re.hypot(c.im) + 1.0)) {
                    // Project to reals: imaginary parts are numerical noise.
                    let mut real_eigs: Vec<f64> = complex_eigs.iter().map(|c| c.re).collect();
                    real_eigs.sort_by(|a, b| a.total_cmp(b));
                    Value::List(real_eigs.into_iter().map(make_val).collect())
                } else {
                    // Genuinely complex spectrum: documented Undef (not silent).
                    Value::Undef
                }
            }
        }),

        "complex_eigenvalues" => unary(args, |v| {
            let (n, ncols, data, dim) = match matrix_components_f64(v) {
                Some(c) => c,
                None => return Value::Undef,
            };
            if n != ncols {
                return Value::Undef;
            }
            // INV-FEA-3 / task #6376 — FAIL CLOSED on non-finite INPUT, before
            // nalgebra sees it. Identical idiom and identical result (Undef)
            // to the "eigenvalues" arm above.
            //
            // The output guard below CANNOT stand in for this one: under
            // nalgebra 0.34.2, `complex_eigenvalues()` on a NaN-bearing matrix
            // never returns (`Schur::do_decompose` with `max_niter = 0`; NaN
            // convergence tests never fire), so the output guard is
            // unreachable and the evaluator hangs instead of degrading.
            // Measured on this tree: without this guard,
            // `complex_eigenvalues_non_finite_entry_returns_undef` is killed
            // by timeout rather than failing.
            if data.iter().any(|x| !x.is_finite()) {
                return Value::Undef;
            }
            let m = DMatrix::from_row_slice(n, n, &data);
            let raw_eigs: Vec<Complex<f64>> = m.complex_eigenvalues().iter().copied().collect();
            // Eigenvalues of a finite real matrix are always finite, and the
            // input guard above has already established finiteness; this stays
            // as defense-in-depth so the returned List never mixes Complex and
            // Undef variants (which would violate the List<Complex<Q>>
            // contract).
            if raw_eigs.iter().any(|c| !c.re.is_finite() || !c.im.is_finite()) {
                return Value::Undef;
            }
            let mut items: Vec<Value> = raw_eigs
                .iter()
                .map(|c| Value::Complex {
                    re: c.re,
                    im: c.im,
                    dimension: dim,
                })
                .collect();
            // Canonical sort (re asc, then im asc) for deterministic output.
            items.sort_by(|a, b| {
                let (ar, ai) = match a {
                    Value::Complex { re, im, .. } => (*re, *im),
                    _ => (f64::INFINITY, f64::INFINITY),
                };
                let (br, bi) = match b {
                    Value::Complex { re, im, .. } => (*re, *im),
                    _ => (f64::INFINITY, f64::INFINITY),
                };
                ar.partial_cmp(&br)
                    .unwrap_or(std::cmp::Ordering::Equal) // nan-safe:allow — never NaN: this arm early-returns Undef above on any non-finite re/im, and the non-Complex destructure fallback is (f64::INFINITY, f64::INFINITY), which is totally ordered
                    .then(ai.partial_cmp(&bi).unwrap_or(std::cmp::Ordering::Equal)) // nan-safe:allow — same early-return and same totally-ordered fallback as the line above
            });
            Value::List(items)
        }),

        _ => return None,
    })
}

/// Row variants for [`rank2_components`]: shared by [`matrix_components_f64`]
/// (Matrix / Tensor containers) and [`list_matrix_components_f64`] (List-of-List).
enum Rows<'a> {
    Matrix(&'a [Vec<Value>]),
    Tensor(&'a [Value]),
    List(&'a [Value]),
}

/// Shared rank-2 guard/flatten core.
///
/// Validates shape (non-empty outer, every row non-empty with the same
/// column count), checks uniform element dimension, and flattens to a
/// row-major `Vec<f64>`. Called by both [`matrix_components_f64`] and
/// [`list_matrix_components_f64`] — shape/dimension/numeric guards live in
/// one place.
fn rank2_components(rows: Rows<'_>) -> Option<(usize, usize, Vec<f64>, DimensionVector)> {
    let (nrows, ncols) = match &rows {
        Rows::Matrix(r) => {
            let nc = r[0].len();
            if nc == 0 || r.iter().any(|row| row.len() != nc) {
                return None;
            }
            (r.len(), nc)
        }
        Rows::Tensor(items) => {
            let nc = match &items[0] {
                Value::Tensor(elems) => elems.len(),
                _ => return None,
            };
            if nc == 0
                || items.iter().any(|r| match r {
                    Value::Tensor(elems) => elems.len() != nc,
                    _ => true,
                })
            {
                return None;
            }
            (items.len(), nc)
        }
        Rows::List(items) => {
            let nc = match &items[0] {
                Value::List(elems) => elems.len(),
                _ => return None,
            };
            if nc == 0
                || items.iter().any(|r| match r {
                    Value::List(elems) => elems.len() != nc,
                    _ => true,
                })
            {
                return None;
            }
            (items.len(), nc)
        }
    };
    // Flatten and extract f64 values, checking uniform dimension.
    let first_elem = match &rows {
        Rows::Matrix(r) => &r[0][0],
        Rows::Tensor(items) => match &items[0] {
            Value::Tensor(elems) => &elems[0],
            _ => return None,
        },
        Rows::List(items) => match &items[0] {
            Value::List(elems) => &elems[0],
            _ => return None,
        },
    };
    let first_dim = first_elem.dimension();
    let mut data = Vec::with_capacity(nrows * ncols);
    let check_and_push = |elem: &Value, data: &mut Vec<f64>| -> bool {
        if elem.dimension() != first_dim {
            return false;
        }
        match elem.as_f64() {
            Some(x) => {
                data.push(x);
                true
            }
            None => false,
        }
    };
    match &rows {
        Rows::Matrix(r) => {
            for row in *r {
                for elem in row {
                    if !check_and_push(elem, &mut data) {
                        return None;
                    }
                }
            }
        }
        Rows::Tensor(items) => {
            for item in *items {
                if let Value::Tensor(elems) = item {
                    for elem in elems {
                        if !check_and_push(elem, &mut data) {
                            return None;
                        }
                    }
                } else {
                    return None;
                }
            }
        }
        Rows::List(items) => {
            for item in *items {
                if let Value::List(elems) = item {
                    for elem in elems {
                        if !check_and_push(elem, &mut data) {
                            return None;
                        }
                    }
                } else {
                    return None;
                }
            }
        }
    }
    Some((nrows, ncols, data, first_dim))
}

/// Extract a square or rectangular matrix from a `Value` into
/// `(nrows, ncols, flat_data, element_dim)`.
///
/// Handles `Value::Matrix(rows)` and nested `Value::Tensor` (rank-2 Tensor).
/// All elements must share the same dimension and be numeric.
/// Returns `None` for `Value::List` — use [`list_matrix_components_f64`] for
/// that container; its 10 callers (matrix builtins, geometry.rs, analysis.rs)
/// are unaffected.
pub(crate) fn matrix_components_f64(
    v: &Value,
) -> Option<(usize, usize, Vec<f64>, DimensionVector)> {
    let rows = match v {
        Value::Matrix(r) if !r.is_empty() => Rows::Matrix(r),
        // Non-empty guard stays here because rank2_components accesses items[0] directly.
        // Per-row Tensor validation is handled by rank2_components (Rows::Tensor arm).
        Value::Tensor(items) if !items.is_empty() => Rows::Tensor(items),
        _ => return None,
    };
    rank2_components(rows)
}

/// Extract a depth-2 `Value::List`-of-`Value::List` into
/// `(nrows, ncols, row_major_data, element_dim)`.
///
/// The `Value::List` container analogue of [`matrix_components_f64`]: both
/// delegate to [`rank2_components`] so the shape/dimension/numeric guards live
/// in one place. `matrix_components_f64` still rejects `Value::List`
/// (contract preserved; 10 callers unaffected). Used by `construct::eval_matrix`.
pub(crate) fn list_matrix_components_f64(
    v: &Value,
) -> Option<(usize, usize, Vec<f64>, DimensionVector)> {
    // Non-empty guard stays here because rank2_components accesses items[0] directly.
    // Per-row List validation is handled by rank2_components (Rows::List arm).
    let items = match v {
        Value::List(items) if !items.is_empty() => items,
        _ => return None,
    };
    rank2_components(Rows::List(items))
}

/// Build a nested `Value::Tensor` (rank-2) from flat f64 data.
fn build_matrix_value(nrows: usize, ncols: usize, data: &[f64], dim: DimensionVector) -> Value {
    let rows: Vec<Value> = (0..nrows)
        .map(|i| {
            let row: Vec<Value> = (0..ncols)
                .map(|j| {
                    let v = data[i * ncols + j];
                    if dim == DimensionVector::DIMENSIONLESS {
                        sanitize_value(Value::Real(v))
                    } else {
                        sanitize_value(Value::Scalar {
                            si_value: v,
                            dimension: dim,
                        })
                    }
                })
                .collect();
            Value::Tensor(row)
        })
        .collect();
    Value::Tensor(rows)
}

#[cfg(test)]
mod tests {
    use crate::eval_builtin;
    use reify_core::DimensionVector;
    use reify_ir::Value;

    use super::{list_matrix_components_f64, matrix_components_f64};

    fn make_matrix(rows: &[&[f64]]) -> Value {
        Value::Tensor(
            rows.iter()
                .map(|row| Value::Tensor(row.iter().map(|&v| Value::Real(v)).collect()))
                .collect(),
        )
    }

    /// Helper: build a Tensor matrix with all elements having a given dimension.
    fn make_dimensioned_matrix(rows: &[&[f64]], dim: DimensionVector) -> Value {
        Value::Tensor(
            rows.iter()
                .map(|row| {
                    Value::Tensor(
                        row.iter()
                            .map(|&v| Value::Scalar {
                                si_value: v,
                                dimension: dim,
                            })
                            .collect(),
                    )
                })
                .collect(),
        )
    }

    // --- determinant tests ---

    #[test]
    fn det_identity_2x2() {
        let m = make_matrix(&[&[1.0, 0.0], &[0.0, 1.0]]);
        assert_real_approx!(eval_builtin("determinant", &[m]), 1.0);
    }

    #[test]
    fn det_identity_3x3() {
        let m = make_matrix(&[&[1.0, 0.0, 0.0], &[0.0, 1.0, 0.0], &[0.0, 0.0, 1.0]]);
        assert_real_approx!(eval_builtin("determinant", &[m]), 1.0);
    }

    #[test]
    fn det_2_times_identity_3x3() {
        // det(2*I₃) = 2³ = 8
        let m = make_matrix(&[&[2.0, 0.0, 0.0], &[0.0, 2.0, 0.0], &[0.0, 0.0, 2.0]]);
        assert_real_approx!(eval_builtin("determinant", &[m]), 8.0);
    }

    #[test]
    fn det_singular_matrix() {
        // Singular: rows are linearly dependent
        let m = make_matrix(&[&[1.0, 2.0], &[2.0, 4.0]]);
        assert_real_approx!(eval_builtin("determinant", &[m]), 0.0);
    }

    #[test]
    fn det_dimensioned_3x3() {
        // det(Force_mat) has dimension Force³ for 3×3
        let force_dim = reify_core::dimension::FORCE;
        let m = make_dimensioned_matrix(
            &[&[1.0, 0.0, 0.0], &[0.0, 1.0, 0.0], &[0.0, 0.0, 1.0]],
            force_dim,
        );
        let result = eval_builtin("determinant", &[m]);
        let expected_dim = force_dim.pow(3);
        assert_scalar_approx!(result, 1.0, expected_dim);
    }

    #[test]
    fn det_1x1() {
        let m = make_matrix(&[&[42.0]]);
        assert_real_approx!(eval_builtin("determinant", &[m]), 42.0);
    }

    #[test]
    fn det_non_square_returns_undef() {
        let m = make_matrix(&[&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]]);
        assert!(eval_builtin("determinant", &[m]).is_undef());
    }

    // --- inverse tests ---

    #[test]
    fn inverse_2x2_identity() {
        let m = make_matrix(&[&[1.0, 0.0], &[0.0, 1.0]]);
        let inv = eval_builtin("inverse", std::slice::from_ref(&m));
        // inv(I) = I — check all four elements
        if let Value::Tensor(rows) = &inv {
            assert_eq!(rows.len(), 2);
            for (i, row) in rows.iter().enumerate() {
                if let Value::Tensor(elems) = row {
                    assert_eq!(elems.len(), 2);
                    for (j, elem) in elems.iter().enumerate() {
                        let expected = if i == j { 1.0 } else { 0.0 };
                        let val = elem.as_f64().unwrap();
                        assert!(
                            (val - expected).abs() < 1e-12,
                            "inv[{i}][{j}]: expected {expected}, got {val}"
                        );
                    }
                } else {
                    panic!("expected Tensor row");
                }
            }
        } else {
            panic!("expected Tensor, got {:?}", inv);
        }
    }

    #[test]
    fn inverse_times_original_approx_identity() {
        // A = [[1,2],[3,4]], verify inv(A)*A ≈ I via manual multiply
        let a = make_matrix(&[&[1.0, 2.0], &[3.0, 4.0]]);
        let inv = eval_builtin("inverse", std::slice::from_ref(&a));
        // Extract inv as flat
        let inv_data = matrix_components_f64(&inv).unwrap();
        let a_data = matrix_components_f64(&a).unwrap();
        // Manual 2×2 multiply: product = inv * a
        let (ai, ad) = (inv_data.2, a_data.2);
        let p00 = ai[0] * ad[0] + ai[1] * ad[2];
        let p01 = ai[0] * ad[1] + ai[1] * ad[3];
        let p10 = ai[2] * ad[0] + ai[3] * ad[2];
        let p11 = ai[2] * ad[1] + ai[3] * ad[3];
        assert!((p00 - 1.0).abs() < 1e-10, "p00={p00}");
        assert!((p01).abs() < 1e-10, "p01={p01}");
        assert!((p10).abs() < 1e-10, "p10={p10}");
        assert!((p11 - 1.0).abs() < 1e-10, "p11={p11}");
    }

    #[test]
    fn inverse_3x3() {
        let a = make_matrix(&[&[1.0, 2.0, 3.0], &[0.0, 1.0, 4.0], &[5.0, 6.0, 0.0]]);
        let inv = eval_builtin("inverse", std::slice::from_ref(&a));
        let inv_d = matrix_components_f64(&inv).unwrap();
        let a_d = matrix_components_f64(&a).unwrap();
        // 3×3 multiply to verify ≈ identity
        let (ai, ad) = (inv_d.2, a_d.2);
        for r in 0..3 {
            for c in 0..3 {
                let sum: f64 = (0..3).map(|k| ai[r * 3 + k] * ad[k * 3 + c]).sum();
                let expected = if r == c { 1.0 } else { 0.0 };
                assert!(
                    (sum - expected).abs() < 1e-10,
                    "product[{r}][{c}] = {sum}, expected {expected}"
                );
            }
        }
    }

    #[test]
    fn inverse_singular_returns_undef() {
        let m = make_matrix(&[&[1.0, 2.0], &[2.0, 4.0]]);
        assert!(
            eval_builtin("inverse", &[m]).is_undef(),
            "inverse of singular matrix should be Undef"
        );
    }

    // --- transpose tests ---

    #[test]
    fn transpose_symmetric_unchanged() {
        // Symmetric matrix: transpose should equal original
        let m = make_matrix(&[&[1.0, 2.0, 3.0], &[2.0, 5.0, 6.0], &[3.0, 6.0, 9.0]]);
        let t = eval_builtin("transpose", std::slice::from_ref(&m));
        let orig_d = matrix_components_f64(&m).unwrap();
        let t_d = matrix_components_f64(&t).unwrap();
        assert_eq!(orig_d.0, t_d.0);
        assert_eq!(orig_d.1, t_d.1);
        for (a, b) in orig_d.2.iter().zip(t_d.2.iter()) {
            assert!((a - b).abs() < 1e-12);
        }
    }

    #[test]
    fn transpose_2x3() {
        // [[1,2,3],[4,5,6]] → [[1,4],[2,5],[3,6]]
        let m = make_matrix(&[&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]]);
        let t = eval_builtin("transpose", &[m]);
        let t_d = matrix_components_f64(&t).unwrap();
        assert_eq!(t_d.0, 3); // rows
        assert_eq!(t_d.1, 2); // cols
        assert!((t_d.2[0] - 1.0).abs() < 1e-12);
        assert!((t_d.2[1] - 4.0).abs() < 1e-12);
        assert!((t_d.2[2] - 2.0).abs() < 1e-12);
        assert!((t_d.2[3] - 5.0).abs() < 1e-12);
        assert!((t_d.2[4] - 3.0).abs() < 1e-12);
        assert!((t_d.2[5] - 6.0).abs() < 1e-12);
    }

    // --- trace tests ---

    #[test]
    fn trace_identity_3x3() {
        let m = make_matrix(&[&[1.0, 0.0, 0.0], &[0.0, 1.0, 0.0], &[0.0, 0.0, 1.0]]);
        assert_real_approx!(eval_builtin("trace", &[m]), 3.0);
    }

    #[test]
    fn trace_general_2x2() {
        let m = make_matrix(&[&[5.0, 3.0], &[7.0, 2.0]]);
        assert_real_approx!(eval_builtin("trace", &[m]), 7.0);
    }

    #[test]
    fn trace_non_square_returns_undef() {
        let m = make_matrix(&[&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]]);
        assert!(eval_builtin("trace", &[m]).is_undef());
    }

    // --- outer product tests ---

    #[test]
    fn outer_two_vectors() {
        let a = Value::Tensor(vec![Value::Real(1.0), Value::Real(2.0)]);
        let b = Value::Tensor(vec![Value::Real(3.0), Value::Real(4.0), Value::Real(5.0)]);
        let result = eval_builtin("outer", &[a, b]);
        let d = matrix_components_f64(&result).unwrap();
        assert_eq!(d.0, 2);
        assert_eq!(d.1, 3);
        // [[3,4,5],[6,8,10]]
        let expected = [3.0, 4.0, 5.0, 6.0, 8.0, 10.0];
        for (got, exp) in d.2.iter().zip(expected.iter()) {
            assert!((got - exp).abs() < 1e-12);
        }
    }

    #[test]
    fn outer_dimensioned_vectors() {
        let length_dim = DimensionVector::LENGTH;
        let force_dim = reify_core::dimension::FORCE;
        let a = Value::Tensor(vec![
            Value::Scalar {
                si_value: 1.0,
                dimension: length_dim,
            },
            Value::Scalar {
                si_value: 2.0,
                dimension: length_dim,
            },
        ]);
        let b = Value::Tensor(vec![
            Value::Scalar {
                si_value: 3.0,
                dimension: force_dim,
            },
            Value::Scalar {
                si_value: 4.0,
                dimension: force_dim,
            },
        ]);
        let result = eval_builtin("outer", &[a, b]);
        let d = matrix_components_f64(&result).unwrap();
        assert_eq!(d.3, length_dim.mul(&force_dim));
    }

    // --- eigenvalues tests ---

    #[test]
    fn eigenvalues_diagonal_2x2() {
        let m = make_matrix(&[&[3.0, 0.0], &[0.0, 7.0]]);
        let result = eval_builtin("eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 2);
            // Sorted: [3, 7]
            assert!((items[0].as_f64().unwrap() - 3.0).abs() < 1e-10);
            assert!((items[1].as_f64().unwrap() - 7.0).abs() < 1e-10);
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    #[test]
    fn eigenvalues_diagonal_3x3() {
        let m = make_matrix(&[&[2.0, 0.0, 0.0], &[0.0, 5.0, 0.0], &[0.0, 0.0, 8.0]]);
        let result = eval_builtin("eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 3);
            // Sorted: [2, 5, 8]
            assert!((items[0].as_f64().unwrap() - 2.0).abs() < 1e-10);
            assert!((items[1].as_f64().unwrap() - 5.0).abs() < 1e-10);
            assert!((items[2].as_f64().unwrap() - 8.0).abs() < 1e-10);
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    #[test]
    fn eigenvalues_symmetric_3x3() {
        // Symmetric matrix always has real eigenvalues
        let m = make_matrix(&[&[2.0, 1.0, 0.0], &[1.0, 3.0, 1.0], &[0.0, 1.0, 2.0]]);
        let result = eval_builtin("eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 3);
            // Eigenvalues of this matrix: 1, 2, 4
            let eigs: Vec<f64> = items.iter().map(|v| v.as_f64().unwrap()).collect();
            assert!((eigs[0] - 1.0).abs() < 1e-10, "eig0={}", eigs[0]);
            assert!((eigs[1] - 2.0).abs() < 1e-10, "eig1={}", eigs[1]);
            assert!((eigs[2] - 4.0).abs() < 1e-10, "eig2={}", eigs[2]);
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    /// NaN on the DIAGONAL of an otherwise-symmetric matrix must yield
    /// `Value::Undef` itself, not `List([Undef, Undef, Undef])`.
    ///
    /// This is the exact hole: the symmetry test in the `eigenvalues` arm
    /// compares only strict off-diagonal pairs (`(i+1..n)`), so the DIAGONAL
    /// is never inspected and a NaN there reaches the symmetric branch's sort.
    /// `sanitize_value` runs AFTER that sort, per element, which is what
    /// produces the list-of-Undef instead of a single Undef.
    ///
    /// RED before the input guard lands (INV-FEA-3, task #6376).
    #[test]
    fn eigenvalues_nan_on_diagonal_symmetric_returns_undef() {
        let m = make_matrix(&[
            &[f64::NAN, 1.0, 2.0],
            &[1.0, f64::NAN, 3.0],
            &[2.0, 3.0, f64::NAN],
        ]);
        let result = eval_builtin("eigenvalues", &[m]);
        assert!(
            result.is_undef(),
            "eigenvalues(NaN-diagonal symmetric matrix) must be Undef itself, \
             not a List, got {:?}",
            result
        );
    }

    /// ±Inf entries must also fail closed, on BOTH branches.
    ///
    /// (b) is the adjacent narrow hole recorded in decision 9: the general
    /// branch's classification predicate reads
    /// `|im| <= 1e-9*(re.hypot(im) + 1.0)`, and `f64::NAN.hypot(f64::INFINITY)`
    /// is `inf`, so `inf <= inf` is true and a NaN real part can reach the
    /// sort. An INPUT guard closes it regardless of whether nalgebra can
    /// actually emit that pair.
    ///
    /// RED before the input guard lands (INV-FEA-3, task #6376).
    #[test]
    fn eigenvalues_non_finite_entry_returns_undef() {
        // (a) symmetric branch: +inf on the diagonal.
        let sym = make_matrix(&[
            &[f64::INFINITY, 1.0, 0.0],
            &[1.0, 2.0, 0.0],
            &[0.0, 0.0, 3.0],
        ]);
        let sym_result = eval_builtin("eigenvalues", &[sym]);
        assert!(
            sym_result.is_undef(),
            "eigenvalues(symmetric matrix with +inf) must be Undef, got {:?}",
            sym_result
        );

        // (b) general branch: NON-symmetric (data[0*3+1] != data[1*3+0])
        // carrying +inf.
        let general = make_matrix(&[
            &[1.0, 2.0, 0.0],
            &[7.0, f64::INFINITY, 0.0],
            &[0.0, 0.0, 3.0],
        ]);
        let general_result = eval_builtin("eigenvalues", &[general]);
        assert!(
            general_result.is_undef(),
            "eigenvalues(non-symmetric matrix with +inf) must be Undef, got {:?}",
            general_result
        );
    }

    /// Positive control: the input guard must not over-reject the happy path.
    ///
    /// Reuses the input from `eigenvalues_symmetric_3x3`; asserts the result
    /// is still a `List` of the expected length in ascending order.
    #[test]
    fn eigenvalues_finite_symmetric_still_returns_sorted_list() {
        let m = make_matrix(&[&[2.0, 1.0, 0.0], &[1.0, 3.0, 1.0], &[0.0, 1.0, 2.0]]);
        let result = eval_builtin("eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 3);
            let eigs: Vec<f64> = items.iter().map(|v| v.as_f64().unwrap()).collect();
            assert!(
                eigs[0] <= eigs[1] && eigs[1] <= eigs[2],
                "eigenvalues must be ascending, got {:?}",
                eigs
            );
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    #[test]
    fn eigenvalues_1x1() {
        let m = make_matrix(&[&[42.0]]);
        let result = eval_builtin("eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 1);
            assert!((items[0].as_f64().unwrap() - 42.0).abs() < 1e-12);
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    #[test]
    fn eigenvalues_identity_3x3() {
        let m = make_matrix(&[&[1.0, 0.0, 0.0], &[0.0, 1.0, 0.0], &[0.0, 0.0, 1.0]]);
        let result = eval_builtin("eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 3);
            for item in &items {
                assert!((item.as_f64().unwrap() - 1.0).abs() < 1e-10);
            }
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    // --- N≥4 eigenvalues tests (step-1 RED / step-2 GREEN) ---

    fn make_4x4_diag_dimensionless() -> Value {
        eval_builtin(
            "diag",
            &[Value::List(vec![
                Value::Real(3.0),
                Value::Real(5.0),
                Value::Real(7.0),
                Value::Real(9.0),
            ])],
        )
    }

    fn make_4x4_diag_length() -> Value {
        let l = |v: f64| Value::Scalar {
            si_value: v,
            dimension: DimensionVector::LENGTH,
        };
        eval_builtin(
            "diag",
            &[Value::List(vec![l(3.0), l(5.0), l(7.0), l(9.0)])],
        )
    }

    /// (a) 4×4 symmetric diagonal via `diag()` → [3,5,7,9] sorted ascending.
    /// Today returns Undef (N≥4 gap). After fix: nalgebra symmetric_eigenvalues.
    #[test]
    fn eigenvalues_4x4_symmetric_diag() {
        let m = make_4x4_diag_dimensionless();
        let result = eval_builtin("eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 4);
            let expected = [3.0, 5.0, 7.0, 9.0];
            for (i, (&exp, got)) in expected.iter().zip(items.iter()).enumerate() {
                let v = got.as_f64().unwrap_or_else(|| panic!("eigenvalue[{i}] not numeric"));
                assert!(
                    (v - exp).abs() < 1e-9,
                    "eigenvalue[{i}]: expected {exp}, got {v}"
                );
            }
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    /// (b) 4×4 non-symmetric upper-triangular via `matrix()` → [2,3,4,5].
    /// Today returns Undef (N≥4 gap). After fix: project-to-real path.
    #[test]
    fn eigenvalues_4x4_upper_triangular_real_spectrum() {
        let m = eval_builtin(
            "matrix",
            &[Value::List(vec![
                Value::List(vec![
                    Value::Real(2.0),
                    Value::Real(1.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(3.0),
                    Value::Real(1.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(4.0),
                    Value::Real(1.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(5.0),
                ]),
            ])],
        );
        let result = eval_builtin("eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 4);
            let expected = [2.0, 3.0, 4.0, 5.0];
            for (i, (&exp, got)) in expected.iter().zip(items.iter()).enumerate() {
                let v = got.as_f64().unwrap_or_else(|| panic!("eigenvalue[{i}] not numeric"));
                assert!(
                    (v - exp).abs() < 1e-9,
                    "eigenvalue[{i}]: expected {exp}, got {v}"
                );
            }
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    /// Non-symmetric, non-triangular 2×2 with a known all-real spectrum.
    /// [[3,1],[2,4]] has char poly λ²-7λ+10=0 → eigenvalues 2 and 5 (exact).
    /// This exercises the general (non-symmetric) → project-to-real branch and
    /// confirms the noise-tolerance threshold handles small imaginary residuals.
    #[test]
    fn eigenvalues_non_symmetric_non_triangular_real_spectrum() {
        let m = make_matrix(&[&[3.0, 1.0], &[2.0, 4.0]]);
        let result = eval_builtin("eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 2, "expected 2 eigenvalues");
            let expected = [2.0, 5.0];
            for (i, (&exp, got)) in expected.iter().zip(items.iter()).enumerate() {
                let v = got.as_f64().unwrap_or_else(|| panic!("eigenvalue[{i}] not numeric"));
                assert!(
                    (v - exp).abs() < 1e-9,
                    "eigenvalue[{i}]: expected {exp}, got {v}"
                );
            }
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    /// (c) 2×2 rotation matrix → Undef (complex spectrum ±i; documented, not silent).
    /// Regression lock: behavior must be Undef both before and after the rewrite.
    #[test]
    fn eigenvalues_rotation_2x2_complex_spectrum_returns_undef() {
        let m = make_matrix(&[&[0.0, -1.0], &[1.0, 0.0]]);
        assert!(
            eval_builtin("eigenvalues", &[m]).is_undef(),
            "eigenvalues of rotation matrix (complex spectrum ±i) must return Undef"
        );
    }

    /// (d) 4×4 LENGTH-dimensioned diagonal via `diag()` → List<Scalar<LENGTH>>.
    /// Today returns Undef (N≥4 gap). After fix: List with Scalar dimension rule.
    #[test]
    fn eigenvalues_4x4_dimensioned_length_diag() {
        let m = make_4x4_diag_length();
        let result = eval_builtin("eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 4);
            let expected_vals = [3.0, 5.0, 7.0, 9.0];
            for (i, (&exp, got)) in expected_vals.iter().zip(items.iter()).enumerate() {
                match got {
                    Value::Scalar { si_value, dimension } => {
                        assert!(
                            (si_value - exp).abs() < 1e-9,
                            "eigenvalue[{i}] si_value: expected {exp}, got {si_value}"
                        );
                        assert_eq!(
                            *dimension,
                            DimensionVector::LENGTH,
                            "eigenvalue[{i}] dimension should be LENGTH"
                        );
                    }
                    other => panic!("expected Scalar at [{i}], got {:?}", other),
                }
            }
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    /// N≥4 complex spectrum → Undef: block-diagonal 4×4 with a 2×2 rotation
    /// block plus two real diagonal entries.  Eigenvalues are ±i (complex) plus
    /// 3 and 5 (real), so the spectrum is not all-real → `eigenvalues` must
    /// return Undef, exercising the complex-spectrum Undef branch at N≥4.
    #[test]
    fn eigenvalues_4x4_complex_spectrum_returns_undef() {
        // [[0,-1, 0, 0],
        //  [1, 0, 0, 0],
        //  [0, 0, 3, 0],
        //  [0, 0, 0, 5]]
        // Eigenvalues: ±i (rotation block), 3, 5 (diagonal block).
        // |im| of ±i is 1.0; per-λ threshold 1e-9·|±i| = 1e-9 → 1.0 > 1e-9 → Undef.
        let m = eval_builtin(
            "matrix",
            &[Value::List(vec![
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(-1.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(1.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(3.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(5.0),
                ]),
            ])],
        );
        assert!(
            eval_builtin("eigenvalues", &[m]).is_undef(),
            "eigenvalues of 4×4 with complex-spectrum block (±i) must return Undef"
        );
    }

    #[test]
    fn inverse_non_square_returns_undef() {
        let m = make_matrix(&[&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]]);
        assert!(eval_builtin("inverse", &[m]).is_undef());
    }

    #[test]
    fn determinant_wrong_arg_count_returns_undef() {
        assert!(eval_builtin("determinant", &[]).is_undef());
    }

    #[test]
    fn inverse_wrong_arg_count_returns_undef() {
        assert!(eval_builtin("inverse", &[]).is_undef());
    }

    #[test]
    fn transpose_wrong_arg_count_returns_undef() {
        assert!(eval_builtin("transpose", &[]).is_undef());
    }

    #[test]
    fn trace_wrong_arg_count_returns_undef() {
        assert!(eval_builtin("trace", &[]).is_undef());
    }

    #[test]
    fn eigenvalues_wrong_arg_count_returns_undef() {
        assert!(eval_builtin("eigenvalues", &[]).is_undef());
    }

    #[test]
    fn outer_wrong_arg_count_returns_undef() {
        assert!(eval_builtin("outer", &[]).is_undef());
    }

    #[test]
    fn determinant_non_matrix_returns_undef() {
        assert!(eval_builtin("determinant", &[Value::Real(5.0)]).is_undef());
    }

    #[test]
    fn inverse_dimensioned_2x2() {
        // inverse of dimensioned matrix has inverse dimension
        let length_dim = DimensionVector::LENGTH;
        let m = make_dimensioned_matrix(&[&[1.0, 0.0], &[0.0, 2.0]], length_dim);
        let inv = eval_builtin("inverse", &[m]);
        let d = matrix_components_f64(&inv).unwrap();
        let expected_dim = DimensionVector::DIMENSIONLESS.div(&length_dim);
        assert_eq!(d.3, expected_dim);
        // Check values: inv of diag(1,2) = diag(1, 0.5)
        assert!((d.2[0] - 1.0).abs() < 1e-12);
        assert!((d.2[1]).abs() < 1e-12);
        assert!((d.2[2]).abs() < 1e-12);
        assert!((d.2[3] - 0.5).abs() < 1e-12);
    }

    #[test]
    fn matrix_value_form_works() {
        // Test that Value::Matrix is also accepted
        let m = Value::Matrix(vec![
            vec![Value::Real(1.0), Value::Real(0.0)],
            vec![Value::Real(0.0), Value::Real(1.0)],
        ]);
        assert_real_approx!(eval_builtin("determinant", &[m]), 1.0);
    }

    // --- determinant(AffineMap) tests (step-1 RED / step-2 GREEN) ---

    /// Build a `Value::AffineMap` directly (no constructor — the stdlib
    /// constructors validate inputs; we need full control for the singular case).
    fn make_affine_map(linear: [[f64; 3]; 3], translation: [f64; 3]) -> Value {
        Value::AffineMap {
            linear,
            translation,
        }
    }

    #[test]
    fn det_affine_diagonal_2_3_4() {
        // det(diag(2,3,4)) = 24 — exact product from Sarrus on a diagonal matrix.
        let a = make_affine_map(
            [[2.0, 0.0, 0.0], [0.0, 3.0, 0.0], [0.0, 0.0, 4.0]],
            [0.0, 0.0, 0.0],
        );
        assert_real_approx!(eval_builtin("determinant", &[a]), 24.0);
    }

    #[test]
    fn det_affine_shear_shape_is_1() {
        // Identity diagonal + one off-diagonal ⇒ det = 1 (volume-preserving shear).
        let a = make_affine_map(
            [[1.0, 0.5, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0, 0.0, 0.0],
        );
        assert_real_approx!(eval_builtin("determinant", &[a]), 1.0);
    }

    #[test]
    fn det_affine_singular_zero_row_is_0() {
        // A zero row ⇒ det = 0.
        let a = make_affine_map(
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.0]],
            [0.0, 0.0, 0.0],
        );
        assert_real_approx!(eval_builtin("determinant", &[a]), 0.0);
    }

    #[test]
    fn det_affine_general_linear_2_3_1_0_4() {
        // linear = [[2,0,0],[0,3,0],[1,0,4]], det = 2*(3*4-0*0) - 0*... + 0*... = 24.
        let a = make_affine_map(
            [[2.0, 0.0, 0.0], [0.0, 3.0, 0.0], [1.0, 0.0, 4.0]],
            [0.1, 0.2, 0.3],
        );
        assert_real_approx!(eval_builtin("determinant", &[a]), 24.0);
    }

    #[test]
    fn det_affine_result_is_dimensionless_real_not_scalar() {
        // The linear part is dimensionless (G6 contract), so the result must be
        // Value::Real (not Value::Scalar with a dimension).
        let a = make_affine_map(
            [[2.0, 0.0, 0.0], [0.0, 3.0, 0.0], [0.0, 0.0, 4.0]],
            [0.0, 0.0, 0.0],
        );
        let result = eval_builtin("determinant", &[a]);
        assert!(
            matches!(result, Value::Real(_)),
            "determinant(AffineMap) must return Value::Real (dimensionless), got {:?}",
            result
        );
    }

    // --- N≥4 determinant tests (step-1 RED / step-2 GREEN) ---

    /// Build the well-conditioned tridiagonal 4×4 [[2,1,0,0],[1,2,1,0],[0,1,2,1],[0,0,1,2]]
    /// via the REAL `matrix()` constructor (anti-fake-done: no synthetic Value::Tensor).
    /// Exact determinant = 5; condition number κ ≈ 9.47.
    fn make_4x4_tridiagonal_dimensionless() -> Value {
        eval_builtin(
            "matrix",
            &[Value::List(vec![
                Value::List(vec![
                    Value::Real(2.0),
                    Value::Real(1.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(1.0),
                    Value::Real(2.0),
                    Value::Real(1.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(1.0),
                    Value::Real(2.0),
                    Value::Real(1.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(1.0),
                    Value::Real(2.0),
                ]),
            ])],
        )
    }

    /// Build the tridiagonal 4×4 with LENGTH-dimensioned cells via the real `matrix()` constructor.
    fn make_4x4_tridiagonal_length() -> Value {
        let l = |v: f64| Value::Scalar {
            si_value: v,
            dimension: DimensionVector::LENGTH,
        };
        eval_builtin(
            "matrix",
            &[Value::List(vec![
                Value::List(vec![l(2.0), l(1.0), l(0.0), l(0.0)]),
                Value::List(vec![l(1.0), l(2.0), l(1.0), l(0.0)]),
                Value::List(vec![l(0.0), l(1.0), l(2.0), l(1.0)]),
                Value::List(vec![l(0.0), l(0.0), l(1.0), l(2.0)]),
            ])],
        )
    }

    /// (a) Happy path: det of well-conditioned 4×4 tridiagonal = 5 exactly.
    /// G6 1e-9 floor (κ≈9.47; LU residual ~2e-15; 1e-9 clears by 6 orders).
    #[test]
    fn det_4x4_tridiagonal_is_5() {
        let m = make_4x4_tridiagonal_dimensionless();
        let result = eval_builtin("determinant", &[m]);
        match result {
            Value::Real(v) => assert!(
                (v - 5.0).abs() < 1e-9,
                "det of 4×4 tridiagonal expected 5.0, got {v}"
            ),
            other => panic!("expected Real(5.0), got {:?}", other),
        }
    }

    /// (b) Singular 4×4 (zero last row): det ≈ 0 as Real, NOT Undef.
    /// Matches 2×2/3×3 semantics: singular det → ~0 value, not Undef.
    #[test]
    fn det_4x4_singular_returns_zero_real_not_undef() {
        let m = eval_builtin(
            "matrix",
            &[Value::List(vec![
                Value::List(vec![
                    Value::Real(1.0),
                    Value::Real(2.0),
                    Value::Real(3.0),
                    Value::Real(4.0),
                ]),
                Value::List(vec![
                    Value::Real(5.0),
                    Value::Real(6.0),
                    Value::Real(7.0),
                    Value::Real(8.0),
                ]),
                Value::List(vec![
                    Value::Real(9.0),
                    Value::Real(10.0),
                    Value::Real(11.0),
                    Value::Real(12.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                ]),
            ])],
        );
        match eval_builtin("determinant", &[m]) {
            Value::Real(v) => assert!(
                v.abs() < 1e-9,
                "det of singular 4×4 expected ≈0, got {v}"
            ),
            other => panic!("expected Real(≈0.0), got {:?}", other),
        }
    }

    /// (c) Dimensioned 4×4 tridiagonal (LENGTH cells) → det dim = LENGTH^4, si ≈ 5.0.
    #[test]
    fn det_4x4_dimensioned_length_cells() {
        let m = make_4x4_tridiagonal_length();
        let result = eval_builtin("determinant", &[m]);
        let expected_dim = DimensionVector::LENGTH.pow(4);
        match result {
            Value::Scalar {
                si_value,
                dimension,
            } => {
                assert!(
                    (si_value - 5.0).abs() < 1e-9,
                    "det si_value expected 5.0, got {si_value}"
                );
                assert_eq!(dimension, expected_dim, "det dimension mismatch");
            }
            other => panic!("expected Scalar{{si≈5.0, dim=LENGTH^4}}, got {:?}", other),
        }
    }

    // --- N≥4 inverse tests (step-3 RED / step-4 GREEN) ---

    /// Build a non-symmetric, well-conditioned upper-triangular 4×4:
    ///   [[2,1,0,0],[0,3,1,0],[0,0,4,1],[0,0,0,5]]  det=120, κ≈2.5
    ///
    /// Non-symmetry is deliberate: for a symmetric matrix A=A^T the identity
    /// A·A⁻¹≈I still holds even if the nalgebra extraction loop has i/j swapped
    /// (because (A⁻¹)^T = (A^T)⁻¹ = A⁻¹).  For a non-symmetric matrix an
    /// incorrect transpose in the read-back would give A·(A⁻¹)^T ≠ I, so the
    /// A·A⁻¹≈I assertion actually catches row-major vs column-major layout bugs.
    fn make_4x4_upper_triangular_dimensionless() -> Value {
        eval_builtin(
            "matrix",
            &[Value::List(vec![
                Value::List(vec![
                    Value::Real(2.0),
                    Value::Real(1.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(3.0),
                    Value::Real(1.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(4.0),
                    Value::Real(1.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(5.0),
                ]),
            ])],
        )
    }

    /// (a) Happy path: inv(A)·A ≈ I₄ — max residual < 1e-9.
    /// Uses the upper-triangular 4×4 (non-symmetric, det=120, κ≈2.5).
    /// Non-symmetric so a transposed extraction in the nalgebra read-back is
    /// actually caught by the A·A⁻¹≈I assertion (see make_4x4_upper_triangular_dimensionless).
    #[test]
    fn inverse_4x4_times_original_approx_identity() {
        let m = make_4x4_upper_triangular_dimensionless();
        let inv = eval_builtin("inverse", std::slice::from_ref(&m));

        // Must not be Undef
        assert!(
            !inv.is_undef(),
            "inverse of well-conditioned 4×4 should not be Undef, got {:?}",
            inv
        );

        // Extract flat data for both A and A⁻¹
        let (n_a, _, a_data, _) = matrix_components_f64(&m).expect("A must parse");
        let (n_inv, _, inv_data, _) = matrix_components_f64(&inv).expect("inv must parse");
        assert_eq!(n_a, 4);
        assert_eq!(n_inv, 4);

        // Compute A · A⁻¹ and assert ‖ · − I‖∞ < 1e-9
        for r in 0..4 {
            for c in 0..4 {
                let product: f64 = (0..4).map(|k| a_data[r * 4 + k] * inv_data[k * 4 + c]).sum();
                let expected = if r == c { 1.0 } else { 0.0 };
                assert!(
                    (product - expected).abs() < 1e-9,
                    "A·A⁻¹[{r}][{c}] = {product}, expected {expected}"
                );
            }
        }
    }

    /// (b) Singular 4×4 (zero last row) → inverse returns Undef.
    #[test]
    fn inverse_4x4_singular_returns_undef() {
        let m = eval_builtin(
            "matrix",
            &[Value::List(vec![
                Value::List(vec![
                    Value::Real(1.0),
                    Value::Real(2.0),
                    Value::Real(3.0),
                    Value::Real(4.0),
                ]),
                Value::List(vec![
                    Value::Real(5.0),
                    Value::Real(6.0),
                    Value::Real(7.0),
                    Value::Real(8.0),
                ]),
                Value::List(vec![
                    Value::Real(9.0),
                    Value::Real(10.0),
                    Value::Real(11.0),
                    Value::Real(12.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                ]),
            ])],
        );
        assert!(
            eval_builtin("inverse", &[m]).is_undef(),
            "inverse of singular 4×4 should be Undef"
        );
    }

    /// (c) Dimensioned 4×4 (LENGTH cells) → inverse dim = DIMENSIONLESS / LENGTH.
    #[test]
    fn inverse_4x4_dimensioned_length_cells() {
        let m = make_4x4_tridiagonal_length();
        let inv = eval_builtin("inverse", &[m]);

        assert!(
            !inv.is_undef(),
            "inverse of dimensioned 4×4 should not be Undef"
        );

        let (_, _, _, inv_dim) = matrix_components_f64(&inv).expect("inv must parse");
        let expected_dim = DimensionVector::DIMENSIONLESS.div(&DimensionVector::LENGTH);
        assert_eq!(
            inv_dim, expected_dim,
            "inverse dim expected DIMENSIONLESS/LENGTH, got {:?}",
            inv_dim
        );
    }

    // --- N>4 (5×5) tests: confirm the general dense path beyond the 4×4 boundary ---

    /// Non-symmetric upper-triangular 5×5 used for both det and inverse:
    ///   [[2,1,0,0,0],[0,3,1,0,0],[0,0,4,1,0],[0,0,0,5,1],[0,0,0,0,6]]
    ///   det = 2·3·4·5·6 = 720, κ ≈ product-of-ratio ≈ small.
    ///
    /// Non-symmetry matters: for a symmetric matrix A=A^T the nalgebra inverse
    /// extraction `inv[(i,j)]` gives correct A·A⁻¹≈I even if i/j are swapped
    /// (because (A⁻¹)^T=(A^T)⁻¹=A⁻¹).  For a non-symmetric matrix a transposed
    /// read-back produces A·(A⁻¹)^T≠I, so the residual check is layout-sensitive.
    fn make_5x5_upper_triangular() -> Value {
        eval_builtin(
            "matrix",
            &[Value::List(vec![
                Value::List(vec![
                    Value::Real(2.0),
                    Value::Real(1.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(3.0),
                    Value::Real(1.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(4.0),
                    Value::Real(1.0),
                    Value::Real(0.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(5.0),
                    Value::Real(1.0),
                ]),
                Value::List(vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(6.0),
                ]),
            ])],
        )
    }

    /// 5×5 determinant: upper-triangular matrix det = product of diagonal = 720.
    /// G6 1e-9 floor; LU residual on a near-diagonal 5×5 is ~1e-13.
    #[test]
    fn det_5x5_upper_triangular_is_720() {
        let m = make_5x5_upper_triangular();
        let result = eval_builtin("determinant", &[m]);
        match result {
            Value::Real(v) => assert!(
                (v - 720.0).abs() < 1e-9,
                "det of 5×5 upper triangular expected 720.0, got {v}"
            ),
            other => panic!("expected Real(720.0), got {:?}", other),
        }
    }

    /// Pin the behavioral contract from the determinant N≥4 comment: for a
    /// singular 4×4 matrix `determinant` returns Real (≈0, not Undef) while
    /// `inverse` returns Undef.  The two ops use independent singularity tests
    /// (LU det vs try_inverse pivot threshold) so asserting both on the same
    /// input ensures neither silently changes to Undef or diverges in the future.
    #[test]
    fn det_vs_inverse_singular_contract_4x4() {
        // Rank-1 matrix (all rows are multiples of [1,2,3,4]) — exactly singular.
        let m = eval_builtin(
            "matrix",
            &[Value::List(vec![
                Value::List(vec![
                    Value::Real(1.0),
                    Value::Real(2.0),
                    Value::Real(3.0),
                    Value::Real(4.0),
                ]),
                Value::List(vec![
                    Value::Real(2.0),
                    Value::Real(4.0),
                    Value::Real(6.0),
                    Value::Real(8.0),
                ]),
                Value::List(vec![
                    Value::Real(3.0),
                    Value::Real(6.0),
                    Value::Real(9.0),
                    Value::Real(12.0),
                ]),
                Value::List(vec![
                    Value::Real(4.0),
                    Value::Real(8.0),
                    Value::Real(12.0),
                    Value::Real(16.0),
                ]),
            ])],
        );
        // determinant: singular → Real (≈0), never Undef — LU path always yields a value.
        assert!(
            matches!(
                eval_builtin("determinant", std::slice::from_ref(&m)),
                Value::Real(_)
            ),
            "determinant of singular 4×4 must return Real (not Undef)"
        );
        // inverse: try_inverse() detects exact rank deficiency → Undef.
        assert!(
            eval_builtin("inverse", std::slice::from_ref(&m)).is_undef(),
            "inverse of singular 4×4 must return Undef"
        );
    }

    /// 5×5 inverse: A·A⁻¹ ≈ I₅ — max residual < 1e-9.
    /// Non-symmetric matrix so a transposed read-back in the nalgebra extraction
    /// is caught by the identity residual (see make_5x5_upper_triangular).
    #[test]
    fn inverse_5x5_times_original_approx_identity() {
        let m = make_5x5_upper_triangular();
        let inv = eval_builtin("inverse", std::slice::from_ref(&m));

        assert!(
            !inv.is_undef(),
            "inverse of well-conditioned 5×5 should not be Undef, got {:?}",
            inv
        );

        let (n_a, _, a_data, _) = matrix_components_f64(&m).expect("A must parse");
        let (n_inv, _, inv_data, _) = matrix_components_f64(&inv).expect("inv must parse");
        assert_eq!(n_a, 5);
        assert_eq!(n_inv, 5);

        // Compute A · A⁻¹ and assert ‖ · − I‖∞ < 1e-9
        for r in 0..5 {
            for c in 0..5 {
                let product: f64 =
                    (0..5).map(|k| a_data[r * 5 + k] * inv_data[k * 5 + c]).sum();
                let expected = if r == c { 1.0 } else { 0.0 };
                assert!(
                    (product - expected).abs() < 1e-9,
                    "A·A⁻¹[{r}][{c}] = {product}, expected {expected}"
                );
            }
        }
    }

    // --- complex_eigenvalues tests (step-3 RED / step-4 GREEN) ---

    /// (a) 2×2 rotation [[0,-1],[1,0]] → {0+1i, 0-1i} (set-membership, ±1e-9).
    /// Today the name is unknown → returns Undef. After fix: two Complex values.
    #[test]
    fn complex_eigenvalues_rotation_2x2() {
        let m = make_matrix(&[&[0.0, -1.0], &[1.0, 0.0]]);
        let result = eval_builtin("complex_eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 2, "expected 2 eigenvalues, got {:?}", items);
            let has_pos_i = items.iter().any(|v| {
                if let Value::Complex { re, im, dimension } = v {
                    re.abs() < 1e-9
                        && (im - 1.0).abs() < 1e-9
                        && *dimension == DimensionVector::DIMENSIONLESS
                } else {
                    false
                }
            });
            let has_neg_i = items.iter().any(|v| {
                if let Value::Complex { re, im, dimension } = v {
                    re.abs() < 1e-9
                        && (im + 1.0).abs() < 1e-9
                        && *dimension == DimensionVector::DIMENSIONLESS
                } else {
                    false
                }
            });
            assert!(has_pos_i, "expected 0+1i in {:?}", items);
            assert!(has_neg_i, "expected 0-1i in {:?}", items);
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    /// (b) Real-spectrum diagonal [[3,0],[0,5]] → {3+0i, 5+0i}.
    #[test]
    fn complex_eigenvalues_real_spectrum_diagonal() {
        let m = make_matrix(&[&[3.0, 0.0], &[0.0, 5.0]]);
        let result = eval_builtin("complex_eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 2, "expected 2 eigenvalues");
            // Both must be Complex with |im| < 1e-9
            for item in &items {
                if let Value::Complex { im, .. } = item {
                    assert!(im.abs() < 1e-9, "imaginary part should be ~0, got {im}");
                } else {
                    panic!("expected Complex, got {:?}", item);
                }
            }
            // Values should cover 3 and 5 (set-membership)
            let has_3 = items.iter().any(|v| {
                if let Value::Complex { re, .. } = v {
                    (re - 3.0).abs() < 1e-9
                } else {
                    false
                }
            });
            let has_5 = items.iter().any(|v| {
                if let Value::Complex { re, .. } = v {
                    (re - 5.0).abs() < 1e-9
                } else {
                    false
                }
            });
            assert!(has_3, "expected 3+0i in {:?}", items);
            assert!(has_5, "expected 5+0i in {:?}", items);
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    /// (c) Block-diagonal 3×3 [[0,-1,0],[1,0,0],[0,0,2]] → {i,-i,2+0i} all present.
    #[test]
    fn complex_eigenvalues_block_diagonal_3x3() {
        let m = make_matrix(&[&[0.0, -1.0, 0.0], &[1.0, 0.0, 0.0], &[0.0, 0.0, 2.0]]);
        let result = eval_builtin("complex_eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 3, "expected 3 eigenvalues, got {:?}", items);
            let has = |exp_re: f64, exp_im: f64| -> bool {
                items.iter().any(|v| {
                    if let Value::Complex { re, im, .. } = v {
                        (re - exp_re).abs() < 1e-9 && (im - exp_im).abs() < 1e-9
                    } else {
                        false
                    }
                })
            };
            assert!(has(0.0, 1.0), "expected 0+1i in {:?}", items);
            assert!(has(0.0, -1.0), "expected 0-1i in {:?}", items);
            assert!(has(2.0, 0.0), "expected 2+0i in {:?}", items);
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    /// (d) Dimensioned 2×2 of LENGTH scalars → Value::Complex{.., LENGTH}.
    #[test]
    fn complex_eigenvalues_dimensioned_2x2() {
        let length_dim = DimensionVector::LENGTH;
        let m = make_dimensioned_matrix(&[&[3.0, 0.0], &[0.0, 5.0]], length_dim);
        let result = eval_builtin("complex_eigenvalues", &[m]);
        if let Value::List(items) = result {
            assert_eq!(items.len(), 2, "expected 2 eigenvalues");
            for item in &items {
                if let Value::Complex { dimension, .. } = item {
                    assert_eq!(
                        *dimension,
                        length_dim,
                        "complex eigenvalue dimension should be LENGTH"
                    );
                } else {
                    panic!("expected Complex, got {:?}", item);
                }
            }
        } else {
            panic!("expected List, got {:?}", result);
        }
    }

    /// (e) Guard: zero args → Undef.
    #[test]
    fn complex_eigenvalues_wrong_arg_count_returns_undef() {
        assert!(eval_builtin("complex_eigenvalues", &[]).is_undef());
    }

    /// (e) Guard: non-square 2×3 → Undef.
    #[test]
    fn complex_eigenvalues_non_square_returns_undef() {
        let m = make_matrix(&[&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]]);
        assert!(eval_builtin("complex_eigenvalues", &[m]).is_undef());
    }

    /// (e) Guard: non-matrix Value::Real → Undef.
    #[test]
    fn complex_eigenvalues_non_matrix_returns_undef() {
        assert!(eval_builtin("complex_eigenvalues", &[Value::Real(5.0)]).is_undef());
    }

    /// (e) Guard: a non-finite ENTRY → Undef, on the `complex_eigenvalues`
    /// builtin itself (INV-FEA-3, task #6376 amendment).
    ///
    /// The arm's pre-existing guard inspects the OUTPUT of
    /// `DMatrix::complex_eigenvalues()`, which is unreachable for a NaN input:
    /// under nalgebra 0.34.2 that call DOES NOT TERMINATE on a NaN-bearing
    /// matrix (`Schur::do_decompose` runs with `max_niter = 0` and its
    /// convergence comparisons are never true on NaN), so the evaluator hangs
    /// instead of returning `Undef`. Only the INPUT guard closes it.
    ///
    /// NOTE FOR FUTURE EDITORS: deleting that input guard makes this test HANG
    /// rather than fail — a timeout/killed run here means the guard went
    /// missing, not that the harness is sick. The same is true of
    /// `eigenvalues_non_finite_entry_returns_undef`'s general-branch leg.
    #[test]
    fn complex_eigenvalues_non_finite_entry_returns_undef() {
        // (a) NaN — the hanging case.
        let nan = make_matrix(&[
            &[f64::NAN, 1.0, 2.0],
            &[3.0, 4.0, 5.0],
            &[6.0, 7.0, 8.0],
        ]);
        let nan_result = eval_builtin("complex_eigenvalues", &[nan]);
        assert!(
            nan_result.is_undef(),
            "complex_eigenvalues(NaN-bearing matrix) must be Undef, got {:?}",
            nan_result
        );

        // (b) ±Inf — same fail-closed contract.
        let inf = make_matrix(&[
            &[1.0, 2.0, 0.0],
            &[7.0, f64::NEG_INFINITY, 0.0],
            &[0.0, 0.0, 3.0],
        ]);
        let inf_result = eval_builtin("complex_eigenvalues", &[inf]);
        assert!(
            inf_result.is_undef(),
            "complex_eigenvalues(-inf-bearing matrix) must be Undef, got {:?}",
            inf_result
        );
    }

    // --- list_matrix_components_f64 characterization tests (step-1 RED / step-2 GREEN) ---

    /// Contract lock: the existing `matrix_components_f64` must still return None
    /// for a Value::List (parallel to helpers' tensor_components_f64_list_returns_none).
    #[test]
    fn matrix_components_f64_rejects_list_returns_none() {
        let list = Value::List(vec![
            Value::List(vec![Value::Real(1.0), Value::Real(2.0)]),
            Value::List(vec![Value::Real(3.0), Value::Real(4.0)]),
        ]);
        assert!(
            matrix_components_f64(&list).is_none(),
            "matrix_components_f64 must return None for Value::List (contract preserved)"
        );
    }

    /// (a-1) A 2×2 List-of-List extracts to the correct (nrows, ncols, data, dim).
    #[test]
    fn list_matrix_components_f64_2x2_dimensionless() {
        let input = Value::List(vec![
            Value::List(vec![Value::Real(1.0), Value::Real(2.0)]),
            Value::List(vec![Value::Real(3.0), Value::Real(4.0)]),
        ]);
        let (nrows, ncols, data, dim) = list_matrix_components_f64(&input)
            .expect("2×2 dimensionless list-of-list should return Some");
        assert_eq!(nrows, 2);
        assert_eq!(ncols, 2);
        assert_eq!(data, vec![1.0, 2.0, 3.0, 4.0]);
        assert_eq!(dim, DimensionVector::DIMENSIONLESS);
    }

    /// (a-2) A non-square 2×3 List-of-List extracts with the correct shape.
    #[test]
    fn list_matrix_components_f64_2x3_dimensionless() {
        let input = Value::List(vec![
            Value::List(vec![Value::Real(1.0), Value::Real(2.0), Value::Real(3.0)]),
            Value::List(vec![Value::Real(4.0), Value::Real(5.0), Value::Real(6.0)]),
        ]);
        let (nrows, ncols, data, dim) = list_matrix_components_f64(&input)
            .expect("2×3 dimensionless list-of-list should return Some");
        assert_eq!(nrows, 2);
        assert_eq!(ncols, 3);
        assert_eq!(data, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(dim, DimensionVector::DIMENSIONLESS);
    }

    /// (b) LENGTH-Scalar cells → element dim = LENGTH.
    #[test]
    fn list_matrix_components_f64_length_scalars() {
        let l = |v: f64| Value::Scalar {
            si_value: v,
            dimension: DimensionVector::LENGTH,
        };
        let input = Value::List(vec![
            Value::List(vec![l(1.0), l(2.0)]),
            Value::List(vec![l(3.0), l(4.0)]),
        ]);
        let (nrows, ncols, data, dim) = list_matrix_components_f64(&input)
            .expect("2×2 LENGTH list-of-list should return Some");
        assert_eq!(nrows, 2);
        assert_eq!(ncols, 2);
        assert_eq!(dim, DimensionVector::LENGTH);
        assert_eq!(data, vec![1.0, 2.0, 3.0, 4.0]);
    }

    /// (c-1) Rejection: empty outer list → None.
    #[test]
    fn list_matrix_components_f64_empty_outer_returns_none() {
        assert!(
            list_matrix_components_f64(&Value::List(vec![])).is_none(),
            "empty outer list should return None"
        );
    }

    /// (c-2) Rejection: empty row → None.
    #[test]
    fn list_matrix_components_f64_empty_row_returns_none() {
        let input = Value::List(vec![Value::List(vec![])]);
        assert!(
            list_matrix_components_f64(&input).is_none(),
            "empty row should return None"
        );
    }

    /// (c-3) Rejection: ragged rows → None.
    #[test]
    fn list_matrix_components_f64_ragged_rows_returns_none() {
        let input = Value::List(vec![
            Value::List(vec![Value::Real(1.0), Value::Real(2.0)]),
            Value::List(vec![Value::Real(3.0)]),
        ]);
        assert!(
            list_matrix_components_f64(&input).is_none(),
            "ragged rows should return None"
        );
    }

    /// (c-4) Rejection: non-list row → None.
    #[test]
    fn list_matrix_components_f64_non_list_row_returns_none() {
        let input = Value::List(vec![
            Value::List(vec![Value::Real(1.0)]),
            Value::Real(2.0),
        ]);
        assert!(
            list_matrix_components_f64(&input).is_none(),
            "non-list row should return None"
        );
    }

    /// (c-5) Rejection: mixed-dimension cells → None.
    #[test]
    fn list_matrix_components_f64_mixed_dimension_returns_none() {
        let input = Value::List(vec![Value::List(vec![
            Value::Real(1.0),
            Value::Scalar {
                si_value: 2.0,
                dimension: DimensionVector::LENGTH,
            },
        ])]);
        assert!(
            list_matrix_components_f64(&input).is_none(),
            "mixed-dimension cells should return None"
        );
    }

    /// (c-6) Rejection: non-numeric cell → None.
    #[test]
    fn list_matrix_components_f64_non_numeric_cell_returns_none() {
        let input =
            Value::List(vec![Value::List(vec![
                Value::Real(1.0),
                Value::String("x".to_string()),
            ])]);
        assert!(
            list_matrix_components_f64(&input).is_none(),
            "non-numeric cell should return None"
        );
    }
}
